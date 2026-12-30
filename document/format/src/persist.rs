//! The per-edit persist path on the [`Gsd`] handle: stage/retire/commit, hot-log and history
//! append, registry snapshots, session-state and manifest writes, plus view-settings setters.
//! Synchronous and read-free (the manifest is cached on the handle); the container's `*_non_blocking`
//! surface absorbs durability.

use document_container::{AnyContainer, AsyncContainer};
use document_graph_storage::blob::{BlobBytes, NewBlobs};
#[cfg(feature = "conversion")]
use document_graph_storage::from_runtime::RuntimeConversion;
use document_graph_storage::{BlobHash, CrdtError, Delta, HistoryMetadata, HotOp, MetadataFact, PeerId, RegistryDelta, Rev, Sorted, Subject, TimeStamp, UserId, Value, WallStamp};
#[cfg(feature = "conversion")]
use document_graph_storage::{CommitError, NodeMetadataSource, Registry};
#[cfg(feature = "conversion")]
use graphene_resource::ResourceStorage;

use crate::SessionState;
use crate::error::Error;
use crate::layout::Layout;
use crate::manifest::Manifest;
use crate::{Gsd, MANIFEST_CODEC, METADATA_CODEC, RemoteChanges, encode_facts, io};

/// Written after every staged payload, so its presence means the whole rewrite is ready to move into place.
const STAGING_COMMITTED: &str = "committed";

/// Complete or discard a rewrite of every payload. Staged files with the marker move into place, which is safe to repeat if interrupted.
/// Without it the rewrite never finished, so they go and the document stays as it was, to be migrated again.
pub(crate) async fn finish_staged_rewrite<L: Layout>(working: &AnyContainer, layout: &L) -> Result<(), Error> {
	let staging = layout.staging_dir();
	let staged = working.list(staging).await?;
	if staged.is_empty() {
		return Ok(());
	}

	let marker = format!("{staging}/{STAGING_COMMITTED}");
	if staged.contains(&marker) {
		for path in staged.iter().filter(|path| **path != marker) {
			let Some(destination) = path.strip_prefix(&format!("{staging}/")).map(str::to_string) else {
				continue;
			};
			// Awaited, since a queued write only logs its failure and the marker has to outlive a failed move
			working.write(&destination, working.read(path).await?.as_slice()).await?;
		}
		working.remove(&marker).await?;
	}

	for path in staged.iter().filter(|path| **path != marker) {
		working.remove(path).await?;
	}
	Ok(())
}

impl<L: Layout> Gsd<L> {
	/// Move the undo cursor back one commit (silent-zone reflog undo) and persist the new cursor. Returns
	/// the undone `Rev`. The working registry is rewound in place by the reverse delta, so re-snapshot it
	/// (alongside `head`) or a reopen would read a `registry.bin` inconsistent with the persisted cursor.
	/// Records what the step named for [`take_remote_changes`](Self::take_remote_changes).
	pub fn undo(&mut self) -> Result<Rev, Error> {
		let rev = self.session.undo()?;
		self.remote_changes.touched.extend(self.session.touched_between(self.session.head_rev(), rev));
		self.persist_registry_snapshot()?;
		self.persist_session_state()?;
		Ok(rev)
	}

	/// Re-apply the most-recently-undone commit and persist the new cursor and re-snapshotted registry. Records what
	/// the step named like [`undo`](Self::undo).
	pub fn redo(&mut self) -> Result<Rev, Error> {
		let from = self.session.head_rev();
		let rev = self.session.redo()?;
		self.remote_changes.touched.extend(self.session.touched_between(from, rev));
		self.persist_registry_snapshot()?;
		self.persist_session_state()?;
		Ok(rev)
	}

	/// Forget the latest undone commit, so redo can't bring it back, and persist the cursor.
	pub fn forget_latest_undo(&mut self) -> Result<Option<Rev>, Error> {
		let forgotten = self.session.forget_latest_undo();
		if forgotten.is_some() {
			self.persist_session_state()?;
		}
		Ok(forgotten)
	}

	/// Set the person using this device. `peer` must be unused, so the previous user keeps their steps. Refused while connected.
	pub fn set_user(&mut self, user: UserId, peer: PeerId) -> Result<(), Error> {
		if self.session.user() == user {
			return Ok(());
		}
		#[cfg(feature = "network")]
		if self.network.is_some() {
			return Err(Error::UserChangeWhileConnected);
		}
		let closing = self.session.set_user(user, peer)?;
		self.own_last_staged_ms = None;
		self.persist_staged(&closing, Vec::new())?;
		self.persist_session_state()
	}

	/// Edit the cached manifest and persist it. Always JSON, synchronous.
	pub fn update_manifest(&mut self, edit: impl FnOnce(&mut Manifest)) -> Result<(), Error> {
		edit(&mut self.manifest);
		io::write_single(&self.working, self.layout.manifest_basename(), MANIFEST_CODEC, &self.manifest)?;
		Ok(())
	}

	/// Continue in `working`, so later writes land there. Call it once the current container's writes have landed in `working`
	/// and before this handle is cloned, since clones keep the container they were made with.
	pub fn rebind_working(&mut self, working: AnyContainer) {
		self.working = working;
	}

	/// Stage a runtime snapshot as hot ops without retiring: diff the runtime against the working
	/// registry, append the hot frames (so a crash recovers the work), and persist proto-node
	/// declaration bytes. The working registry reflects the edit immediately, but nothing enters durable
	/// retired history until [`retire_pending_interaction`](Self::retire_pending_interaction). Staging on
	/// every edit while retiring only at interaction boundaries lets several edits coalesce into one retired
	/// interaction. Returns the decoded declarations the snapshot references, for the caller's cache.
	///
	/// # Errors
	/// [`Error::Commit`] if the runtime diff is rejected by the session. On an [`Error::Container`] /
	/// [`Error::Codec`] from persisting the hot frames, the session has already advanced past what the
	/// working copy reflects, so the caller should treat the document as needing re-persist.
	#[cfg(feature = "conversion")]
	pub fn stage_runtime_snapshot<M: NodeMetadataSource>(
		&mut self,
		network: &graph_craft::document::NodeNetwork,
		metadata: &M,
		resources: &graphene_resource::ResourceRegistry,
		variables: &variable_types::VariableValues,
		byte_store: &dyn ResourceStorage,
	) -> Result<document_graph_storage::Declarations, Error> {
		let RuntimeConversion {
			registry,
			blob_bytes,
			declaration_bytes,
			declarations,
			..
		} = Registry::convert_from_runtime(network, metadata, resources, variables, self.session.peer()).map_err(CommitError::from)?;

		// The converted registry already names its large values as blobs
		let ops = self.session.runtime_diff(&registry);
		let bases = self.registry().blob_bases(&ops);
		let hot_ops = self.session.stage_runtime_diff(ops, registry)?;
		self.persist_with_blobs(&hot_ops, NewBlobs { bytes: blob_bytes, bases })?;

		// Persist proto-node declaration content to the byte store (the global cache in the editor,
		// the working-copy container for standalone export). Content-addressed, so re-storing
		// identical bytes on every commit is an idempotent no-op.
		for bytes in declaration_bytes.values() {
			byte_store.store(bytes);
		}
		Ok(declarations)
	}

	/// Stage ops the caller built from what the editor recorded, rather than deriving them by converting
	/// the whole document and diffing it against the working registry.
	///
	/// Otherwise identical to [`stage_runtime_snapshot`](Self::stage_runtime_snapshot): each op becomes a
	/// hot frame, is broadcast to any session, and the proto-node declaration bytes go to the byte store.
	#[cfg(feature = "conversion")]
	pub fn stage_constructed_ops(
		&mut self,
		ops: Vec<document_graph_storage::RegistryDelta>,
		declaration_bytes: &document_graph_storage::from_runtime::DeclarationBytes,
		byte_store: &dyn ResourceStorage,
	) -> Result<Vec<HotOp>, Error> {
		let hot_ops = self.stage_ops(ops)?;
		for bytes in declaration_bytes.values() {
			byte_store.store(bytes);
		}
		Ok(hot_ops)
	}

	/// Stage raw registry ops as hot ops, without the runtime diff. Large input values become blobs.
	pub fn stage_ops(&mut self, ops: impl IntoIterator<Item = RegistryDelta>) -> Result<Vec<HotOp>, Error> {
		let mut ops: Vec<_> = ops.into_iter().collect();
		let mut blobs = BlobBytes::new();
		ops.iter_mut().for_each(|op| op.move_values_into_blobs(&mut blobs));
		let bases = self.registry().blob_bases(&ops);

		let hot_ops = self.session.stage_computed_ops(ops)?;
		self.persist_with_blobs(&hot_ops, NewBlobs { bytes: blobs, bases })?;
		Ok(hot_ops)
	}

	/// Hold new blobs, then persist the hot frames that name them and send both to peers.
	fn persist_with_blobs(&mut self, hot_ops: &[HotOp], blobs: NewBlobs) -> Result<(), Error> {
		let records = self.keep_blobs(blobs);
		self.persist_staged(hot_ops, records)
	}

	/// Append the frames of freshly staged hot ops, then broadcast them together with their new blob records.
	#[cfg_attr(not(feature = "network"), expect(unused_variables, reason = "only peers receive the blob records"))]
	fn persist_staged(&mut self, hot_ops: &[HotOp], blobs: Vec<(BlobHash, Vec<u8>)>) -> Result<(), Error> {
		if hot_ops.iter().any(|hot_op| !matches!(hot_op.op, RegistryDelta::Meta)) {
			self.own_staged_since_tick = true;
		}
		for hot_op in hot_ops {
			self.append_hot_frame(hot_op)?;
		}
		#[cfg(feature = "network")]
		if let Some(replica) = &mut self.network {
			let blobs = blobs.into_iter().map(|(hash, record)| peer_transport::BlobRecord { hash, record }).collect();
			replica.broadcast_hot_ops(hot_ops, blobs)?;
		}
		Ok(())
	}

	/// Commit a runtime snapshot as one complete interaction: stage it, then immediately retire it into
	/// durable history. Convenience for callers that produce a whole interaction atomically (tests, and any
	/// one-shot commit). Equivalent to [`stage_runtime_snapshot`](Self::stage_runtime_snapshot) followed
	/// by [`retire_pending_interaction`](Self::retire_pending_interaction).
	#[cfg(feature = "conversion")]
	pub fn commit_from_runtime<M: NodeMetadataSource>(
		&mut self,
		network: &graph_craft::document::NodeNetwork,
		metadata: &M,
		resources: &graphene_resource::ResourceRegistry,
		variables: &variable_types::VariableValues,
		byte_store: &dyn ResourceStorage,
	) -> Result<Vec<Rev>, Error> {
		self.stage_runtime_snapshot(network, metadata, resources, variables, byte_store)?;
		self.retire_pending_interaction()
	}

	/// Apply a hot op from the broadcast stream, appending one frame to the hot log.
	///
	/// # Errors
	/// Returns [`Error::Crdt`] if the op is rejected by the session, or an [`Error::Container`] /
	/// [`Error::Codec`] if persisting the hot frame fails. On a persist failure the session has already
	/// advanced past what the working copy reflects, so the caller should treat the document as needing
	/// re-persist (mirrors [`stage_runtime_snapshot`](Self::stage_runtime_snapshot)).
	pub fn apply_hot_op(&mut self, op: HotOp) -> Result<(), Error> {
		self.session.replay_hot_op(op.clone())?;
		self.append_hot_frame(&op)?;
		Ok(())
	}

	/// Persist freshly-staged hot ops and retire exactly them into durable history as one unit. Frames are
	/// appended first, so a crash before retirement still recovers the work. A peer that does not retire
	/// broadcasts the ops instead, and they stay hot.
	pub(crate) fn append_and_retire(&mut self, hot_ops: &[HotOp], interaction_end: bool) -> Result<Vec<Rev>, Error> {
		if hot_ops.is_empty() {
			return Ok(Vec::new());
		}
		for hot_op in hot_ops {
			self.append_hot_frame(hot_op)?;
		}
		if !self.retires_locally() {
			#[cfg(feature = "network")]
			if let Some(replica) = &mut self.network {
				replica.broadcast_hot_ops(hot_ops, Vec::new())?;
			}
			return Ok(Vec::new());
		}

		let ids: Vec<_> = hot_ops.iter().map(HotOp::id).collect();
		let revs = self.session.retire_hot_ops(&ids)?;
		// Marked before the history frames are written, so the boundary is on disk with them.
		if interaction_end && let Some(&last) = revs.last() {
			self.session.mark_interaction_end(last);
		}
		self.finish_retirement(&revs, &ids)?;
		Ok(revs)
	}

	/// Encode the history deltas identified by `revs` and append them to the history file. `revs` comes
	/// from `Session::retire` in append order, which is a valid replay order, so a direct per-rev lookup
	/// preserves replay order without scanning the whole history.
	pub(crate) fn append_history_deltas(&mut self, revs: &[Rev]) -> Result<(), Error> {
		self.write_retired_blobs()?;

		let mut buffer = Vec::new();
		for &rev in revs {
			let Some(delta) = self.session.delta(rev) else {
				log::error!("Retired rev {rev:?} missing from history; skipping its history frame");
				continue;
			};
			self.manifest.codecs.history.append(&mut buffer, delta)?;
		}
		self.working.append_non_blocking(&io::path_for(self.layout.history_basename(), self.manifest.codecs.history), &buffer)?;
		Ok(())
	}

	/// Set a local annotation (e.g. a commit message) on an existing retired delta and re-persist it.
	/// Unlike the per-interaction marker written inline at retire, this targets an already-written delta, so
	/// the whole history file is rewritten in topological order. O(history), fine for occasional user
	/// labeling, not for per-interaction marking (which uses the inline path). No-op if `rev` is unknown.
	pub fn annotate_delta(&mut self, rev: Rev, key: &str, value: Value) -> Result<(), Error> {
		if self.session.annotate_delta(rev, key, value) {
			self.rewrite_history()?;
			// The annotation ticked the clock, which a reopen must not hand out again.
			self.persist_session_state()?;
		}
		Ok(())
	}

	pub fn metadata(&self) -> &HistoryMetadata {
		&self.metadata
	}

	/// State a fact at wall time `wall_ms`, taken on only once it is on disk, and tell the room. Returns whether it changed anything.
	pub fn record(&mut self, subject: Subject, key: &str, value: serde_json::Value, wall_ms: f64) -> Result<bool, Error> {
		let stamp = WallStamp {
			ms: wall_ms as u64,
			peer: self.session.peer(),
		};
		let Some(fact) = self.metadata.statement(subject, key, value, stamp) else { return Ok(false) };
		self.append_facts(std::slice::from_ref(&fact))?;
		self.metadata.absorb(fact);
		#[cfg(feature = "network")]
		if let Some(replica) = &mut self.network {
			replica.send_metadata(&self.metadata)?;
		}
		Ok(true)
	}

	/// Rewrite every payload and the manifest from memory, after opening changed what the files hold. All of it lands or none does,
	/// since a reopen after a partial rewrite would trust a registry and cursors that don't match the history. See [`finish_staged_rewrite`].
	pub(crate) async fn persist_all(&mut self) -> Result<(), Error> {
		let codecs = self.manifest.codecs;

		let mut history = Vec::new();
		for delta in self.session.history() {
			codecs.history.append(&mut history, delta)?;
		}
		let mut hot_log = Vec::new();
		for hot_op in self.session.hot_log() {
			codecs.hot_log.append(&mut hot_log, hot_op)?;
		}
		let mut metadata = Vec::new();
		for fact in self.metadata.facts() {
			METADATA_CODEC.append(&mut metadata, fact)?;
		}
		let payloads = [
			(io::path_for(self.layout.metadata_basename(), METADATA_CODEC), metadata),
			(io::path_for(self.layout.history_basename(), codecs.history), history),
			(io::path_for(self.layout.hot_log_basename(), codecs.hot_log), hot_log),
			(
				io::path_for(self.layout.registry_basename(), codecs.registry),
				codecs.registry.write_single(&Sorted(self.session.retired_registry()))?,
			),
			(
				io::path_for(self.layout.session_basename(), codecs.session),
				codecs.session.write_single(&Sorted(&self.session_state()))?,
			),
			(io::path_for(self.layout.manifest_basename(), MANIFEST_CODEC), MANIFEST_CODEC.write_single(&self.manifest)?),
		];

		let staging = self.layout.staging_dir();
		// Awaited, since a queued write only logs its failure and the marker must not follow a payload that didn't land
		for (path, bytes) in &payloads {
			self.working.write(&format!("{staging}/{path}"), bytes).await?;
		}
		self.working.write(&format!("{staging}/{STAGING_COMMITTED}"), &[]).await?;

		finish_staged_rewrite(&self.working, &self.layout).await
	}

	/// Append facts to the metadata file. The lines start on a fresh one, so a tail a crash or failed write left
	/// unterminated is not joined to them. Reading skips the blank lines this leaves.
	pub(crate) fn append_facts(&mut self, facts: &[MetadataFact]) -> Result<(), Error> {
		let lines = [b"\n".as_slice(), &encode_facts(facts)?].concat();
		self.working.append_non_blocking(&io::path_for(self.layout.metadata_basename(), METADATA_CODEC), &lines)?;
		Ok(())
	}

	/// Rewrite the entire history file from the in-memory session. `history()` yields deltas in
	/// topological (append) order, which is a valid replay order, so no separate sort is needed.
	pub(crate) fn rewrite_history(&mut self) -> Result<(), Error> {
		self.write_retired_blobs()?;

		let mut buffer = Vec::new();
		for delta in self.session.history() {
			self.manifest.codecs.history.append(&mut buffer, delta)?;
		}
		self.working.write_non_blocking(&io::path_for(self.layout.history_basename(), self.manifest.codecs.history), &buffer)?;
		Ok(())
	}

	fn session_state(&self) -> SessionState {
		SessionState {
			peer_id: self.session.peer(),
			user_id: self.session.user(),
			head_rev: self.session.head_rev(),
			last_broadcast_rev: self.session.last_broadcast_rev(),
			redo_stack: self.session.redo_stack().to_vec(),
			next_node_counter: self.session.next_node_counter(),
			last_hot_sequence: self.session.last_hot_sequence(),
			retired_marks: self.session.retired_marks().clone(),
			clock_counter: self.session.clock_counter(),
			shared: self.shared,
			view_settings: self.view_settings.clone(),
			network_view_settings: self.network_view_settings.clone(),
		}
	}

	pub(crate) fn persist_session_state(&mut self) -> Result<(), Error> {
		io::write_single(&self.working, self.layout.session_basename(), self.manifest.codecs.session, &Sorted(&self.session_state()))?;
		Ok(())
	}

	/// Re-snapshot the retired registry to `registry.bin`. `Session::load` trusts it to match the persisted `head`
	/// and replays the hot log on top, so it must hold no hot op, and any cursor move must re-persist it.
	pub(crate) fn persist_registry_snapshot(&mut self) -> Result<(), Error> {
		io::write_single(&self.working, self.layout.registry_basename(), self.manifest.codecs.registry, &Sorted(self.session.retired_registry()))?;
		Ok(())
	}

	/// Replace the per-peer view settings and persist them to `session.json`. Called by the editor when
	/// the viewport or a document-level toggle changes; never enters the registry, history, or CRDT.
	pub fn set_view_settings(&mut self, view_settings: std::collections::BTreeMap<String, document_graph_storage::Value>) -> Result<(), Error> {
		self.view_settings = view_settings;
		self.persist_session_state()
	}

	/// Advance the published frontier to `rev` and persist it to `session.json`, so the silent/published
	/// undo boundary survives a reopen. Called by the (future) broadcast transport as commits are shared.
	pub fn publish_up_to(&mut self, rev: document_graph_storage::Rev) -> Result<(), Error> {
		self.session.publish_up_to(rev);
		self.persist_session_state()
	}

	/// Replace the per-network view settings and persist them to `session.json`. Per-peer, per-network; never
	/// enters the registry, history, or CRDT.
	pub fn set_network_view_settings(
		&mut self,
		network_view_settings: std::collections::BTreeMap<document_graph_storage::NetworkId, std::collections::BTreeMap<String, document_graph_storage::Value>>,
	) -> Result<(), Error> {
		self.network_view_settings = network_view_settings;
		self.persist_session_state()
	}

	pub(crate) fn append_hot_frame(&mut self, op: &HotOp) -> Result<(), Error> {
		let mut buffer = Vec::new();
		self.manifest.codecs.hot_log.append(&mut buffer, op)?;
		self.working.append_non_blocking(&io::path_for(self.layout.hot_log_basename(), self.manifest.codecs.hot_log), &buffer)?;
		Ok(())
	}

	/// How many closed interactions wait before they retire. Retiring later merges more of a gesture into one delta.
	pub const RETIRE_AFTER_INTERACTIONS: usize = 10;
	/// Gives every peer time to see the whole interaction.
	pub const RETIRE_MIN_AGE_MS: f64 = 2_000.0;
	/// The longest anything waits, so quiet sessions and interactions with gaps still retire.
	pub const RETIRE_MAX_AGE_MS: f64 = 60_000.0;

	/// Close this peer's open interaction, if any, with a marker staged like any other hot op.
	pub fn end_interaction(&mut self) -> Result<(), Error> {
		let staged = self.session.end_interaction()?;
		self.persist_staged(&staged, Vec::new())?;
		Ok(())
	}

	/// Names this peer's open interaction. Closing it takes the name along.
	pub fn name_interaction(&mut self, action: &str) {
		self.session.name_interaction(action);
	}

	/// Undo this peer's latest hot interaction, here and on peers. `None` if it already retired.
	pub fn retract_interaction(&mut self) -> Result<Option<Vec<RegistryDelta>>, Error> {
		let Some(retraction) = self.session.retract_interaction()? else {
			return Ok(None);
		};
		self.own_last_staged_ms = None;
		self.rewrite_hot_log()?;
		self.persist_registry_snapshot()?;
		self.persist_session_state()?;
		self.remote_changes.touched.extend(retraction.touched);
		#[cfg(feature = "network")]
		if let Some(replica) = &mut self.network {
			replica.broadcast_retraction(&retraction.ids)?;
		}
		Ok(Some(retraction.ops))
	}

	pub fn take_remote_changes(&mut self) -> RemoteChanges {
		std::mem::take(&mut self.remote_changes)
	}

	pub fn undo_retired_step(&mut self) -> Result<Option<Rev>, Error> {
		if !self.can_change_line() {
			return Ok(None);
		}
		let Some(rev) = self.session.latest_own_interaction() else {
			return Ok(None);
		};
		// A peer promoted to host drops the step itself, so an unanswered request no longer blocks it
		let asked = (!self.retires_locally()).then_some((rev, self.session.head_rev()));
		if asked.is_some() && self.undo_requested == asked {
			return Ok(None);
		}
		self.drop_step(rev)?;
		self.undo_requested = asked;
		Ok(Some(rev))
	}

	pub fn can_change_line(&self) -> bool {
		#[cfg(feature = "network")]
		if self.network.as_ref().is_some_and(|replica| replica.has_host()) {
			return true;
		}
		self.retires_locally()
	}

	/// Drop a retired interaction from the line. A non-retiring peer asks the retirer.
	pub fn drop_step(&mut self, rev: Rev) -> Result<(), Error> {
		if !self.retires_locally() {
			#[cfg(feature = "network")]
			if let Some(replica) = &mut self.network {
				replica.request_undo(rev, false)?;
			}
			return Ok(());
		}

		let (moved, touched) = self.session.drop_interaction(rev)?;
		self.remote_changes.touched.extend(touched);
		#[cfg(feature = "network")]
		self.publish_head_move(&moved);
		self.persist_rewritten_line()?;
		#[cfg(feature = "network")]
		if let Some(replica) = &mut self.network {
			replica.broadcast_head_move(moved)?;
		}
		#[cfg(not(feature = "network"))]
		let _ = moved;
		Ok(())
	}

	/// Move the head to an ancestor or a branch, keeping the line it was on as a branch. A non-retiring peer asks the retirer.
	#[cfg(feature = "network")]
	pub fn move_head(&mut self, rev: Rev) -> Result<(), Error> {
		if self.retires_locally() {
			let (moved, touched) = self.session.move_head_to(rev)?;
			self.remote_changes.touched.extend(touched);
			self.publish_head_move(&moved);
			self.persist_registry_snapshot()?;
			self.persist_session_state()?;
			if let Some(replica) = &mut self.network {
				replica.broadcast_head_move(moved)?;
			}
		} else if let Some(replica) = &mut self.network {
			replica.request_move(rev)?;
		}
		Ok(())
	}

	/// Counts a head move the room is about to be sent as published, so the session state persisted with it keeps the frontier.
	#[cfg(feature = "network")]
	fn publish_head_move(&mut self, moved: &document_graph_storage::HeadMove) {
		if self.network.is_some()
			&& let Some(head) = moved.head
		{
			self.session.publish_up_to(head);
		}
	}

	/// Redo a dropped step as a copy on top of the line. A non-retiring peer asks the retirer.
	pub fn redo_retired_step(&mut self, rev: Rev) -> Result<(), Error> {
		if !self.retires_locally() {
			#[cfg(feature = "network")]
			if let Some(replica) = &mut self.network {
				replica.request_undo(rev, true)?;
			}
			return Ok(());
		}

		let deltas = self.restore_dropped_interaction(rev)?;
		self.persist_rewritten_line()?;
		#[cfg(feature = "network")]
		if let Some(replica) = &mut self.network {
			replica.broadcast_retired(&deltas, &[])?;
		}
		#[cfg(not(feature = "network"))]
		let _ = deltas;
		Ok(())
	}

	/// Restore a dropped interaction and record what it named in the remote changes. Returns the new deltas.
	pub(crate) fn restore_dropped_interaction(&mut self, rev: Rev) -> Result<Vec<Delta>, CrdtError> {
		let revs = self.session.restore_interaction(rev)?;
		let deltas: Vec<Delta> = revs.iter().filter_map(|&rev| self.session.delta(rev).cloned()).collect();
		for delta in &deltas {
			self.remote_changes.touched.record(&delta.kind);
		}
		// Only the deltas peers will see are published, so a local redo stays silently undoable
		#[cfg(feature = "network")]
		if self.network.is_some()
			&& let Some(&last) = revs.last()
		{
			self.session.publish_up_to(last);
		}
		Ok(deltas)
	}

	fn persist_rewritten_line(&mut self) -> Result<(), Error> {
		self.rewrite_history()?;
		self.persist_registry_snapshot()?;
		self.persist_session_state()
	}

	/// Stage retracted ops as a new interaction. They count as remote changes.
	pub fn restage_ops(&mut self, ops: Vec<RegistryDelta>) -> Result<(), Error> {
		for op in &ops {
			self.remote_changes.touched.record(op);
		}
		self.stage_ops(ops)?;
		self.end_interaction()
	}

	/// Retire what is due at `now_ms`. Open interactions never retire. `idle` means the editor is between steps.
	pub fn retire_due(&mut self, now_ms: f64, idle: bool) -> Result<Vec<Rev>, Error> {
		self.wall_clock_ms = Some(now_ms);
		// Close a quiet interaction only between steps, so a pause doesn't split a gesture
		if self.own_staged_since_tick {
			self.own_staged_since_tick = false;
			self.own_last_staged_ms = Some(now_ms);
		} else if idle && self.own_last_staged_ms.is_some_and(|last| now_ms - last >= Self::RETIRE_MIN_AGE_MS) {
			self.end_interaction()?;
			self.own_last_staged_ms = None;
		}
		if !self.retires_locally() {
			return Ok(Vec::new());
		}

		let closed = self.session.closed_interactions();
		let mut seen = std::mem::take(&mut self.interactions_seen);
		let mut due = Vec::new();
		let mut oldest_age: f64 = 0.0;
		for interaction in &closed {
			let Some(&marker) = interaction.ops.last() else { continue };
			let age = now_ms - *seen.entry(marker).or_insert(now_ms);
			if age >= Self::RETIRE_MIN_AGE_MS && (interaction.contiguous || age >= Self::RETIRE_MAX_AGE_MS) {
				due.push(interaction.clone());
				oldest_age = oldest_age.max(age);
			}
		}
		seen.retain(|marker, _| closed.iter().any(|interaction| interaction.ops.last() == Some(marker)));
		self.interactions_seen = seen;

		if due.len() >= Self::RETIRE_AFTER_INTERACTIONS || oldest_age >= Self::RETIRE_MAX_AGE_MS {
			self.retire_interactions(&due)
		} else {
			Ok(Vec::new())
		}
	}

	/// Close this peer's open interaction and retire every closed one with no ops still on their way, whoever authored
	/// it. A peer that does not retire only closes its own.
	pub fn retire_pending_interaction(&mut self) -> Result<Vec<Rev>, Error> {
		self.end_interaction()?;
		self.own_last_staged_ms = None;
		let closed = self.contiguous_interactions();
		self.retire_interactions(&closed)
	}

	/// Closed interactions safe to publish. One past a gap would go out before the ops it follows arrive.
	pub(crate) fn contiguous_interactions(&self) -> Vec<document_graph_storage::ClosedInteraction> {
		self.session.closed_interactions().into_iter().filter(|interaction| interaction.contiguous).collect()
	}

	/// Retire the given closed interactions in one history append and one broadcast. A no-op on a peer that does not retire.
	pub(crate) fn retire_interactions(&mut self, interactions: &[document_graph_storage::ClosedInteraction]) -> Result<Vec<Rev>, Error> {
		if !self.retires_locally() || interactions.is_empty() {
			return Ok(Vec::new());
		}
		let mut revs = Vec::new();
		let mut retired_hot_ops = Vec::new();
		for interaction in interactions {
			revs.extend(self.session.retire_interaction(interaction)?);
			retired_hot_ops.extend(interaction.ops.iter().copied());
		}
		self.finish_retirement(&revs, &retired_hot_ops)?;
		Ok(revs)
	}

	/// Checkpoint the working copy by retiring every hot op stamped at or before `up_to`, whatever its author or interaction state.
	pub fn retire(&mut self, up_to: TimeStamp) -> Result<Vec<Rev>, Error> {
		if !self.retires_locally() {
			return Ok(Vec::new());
		}
		let retired_hot_ops = self.session.hot_ops_up_to(up_to);
		let revs = self.session.retire(up_to)?;
		self.finish_retirement(&revs, &retired_hot_ops)?;
		Ok(revs)
	}

	fn finish_retirement(&mut self, new_revs: &[Rev], retired_hot_ops: &[document_graph_storage::HotOpId]) -> Result<(), Error> {
		if let Some(wall_ms) = self.wall_clock_ms {
			self.session.stamp_retired_at(new_revs, wall_ms as u64);
		}
		// Deltas peers hold are published, so undo past them moves the shared head instead of rewinding.
		#[cfg(feature = "network")]
		if self.network.is_some()
			&& let Some(&last) = new_revs.last()
		{
			self.session.publish_up_to(last);
		}

		if !new_revs.is_empty() {
			self.append_history_deltas(new_revs)?;
		}
		self.rewrite_hot_log()?;
		self.forget_unnamed_blobs();
		self.persist_registry_snapshot()?;
		self.persist_session_state()?;

		#[cfg(feature = "network")]
		if let Some(replica) = &mut self.network {
			let deltas: Vec<_> = new_revs.iter().filter_map(|&rev| self.session.delta(rev).cloned()).collect();
			replica.broadcast_retired(&deltas, retired_hot_ops)?;
		}
		#[cfg(not(feature = "network"))]
		let _ = retired_hot_ops;

		Ok(())
	}

	/// Guests leave retirement to the host and keep their hot ops until its retired deltas arrive.
	fn retires_locally(&self) -> bool {
		#[cfg(feature = "network")]
		{
			self.network.as_ref().is_none_or(|replica| replica.role() == peer_transport::Role::Host)
		}
		#[cfg(not(feature = "network"))]
		true
	}

	pub(crate) fn rewrite_hot_log(&mut self) -> Result<(), Error> {
		let mut buffer = Vec::new();
		for hot_op in self.session.hot_log() {
			self.manifest.codecs.hot_log.append(&mut buffer, hot_op)?;
		}
		self.working.write_non_blocking(&io::path_for(self.layout.hot_log_basename(), self.manifest.codecs.hot_log), &buffer)?;
		Ok(())
	}
}
