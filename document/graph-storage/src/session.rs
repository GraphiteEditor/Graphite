#[cfg(any(feature = "conversion", test))]
use crate::NodeMetadataSource;
#[cfg(any(feature = "conversion", test))]
use crate::from_runtime;
use crate::{
	ApplyMode, Attributes, BlobHash, Delta, Document, History, HotOp, HotOpId, HotSequence, Implementation, LamportClock, NetworkId, NodeId, PaletteId, PeerId, Registry, RegistryDelta,
	RegistryTarget, ResourceEntry, RetiredMarks, Rev, TimeStamp, Touched, UserId, Value, VariableId, to_value,
};
use graphene_resource::{ResourceHash, ResourceId};
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};

/// A live editing session over a `Document`. Owns the document plus runtime collaboration
/// state that isn't persisted (currently just peer heartbeat tracking).
#[derive(Clone, Debug)]
pub struct Session {
	pub(crate) document: Document,
	/// Each peer's `retirement_tip` as reported by their most recent heartbeat. Drives
	/// leader-eligibility computation (lowest PeerId among peers whose tip matches the session max).
	#[expect(dead_code, reason = "Populated once heartbeat/leader-election transport lands; held now so the field and constructors are in place.")]
	remote_tips: HashMap<PeerId, Rev>,
	/// The base of local diffs, so peers' edits to the working registry aren't diffed away.
	runtime_base: Option<Registry>,
	/// The resources and blobs the ops this peer took back named. A retirement racing the take-back may still name them,
	/// redoing the ops needs them, and this peer may hold the only copy, so they stay garbage collection roots for the
	/// life of the session.
	taken_back_resources: HashSet<ResourceHash>,
	/// The name of this peer's open interaction, for its closing marker to carry.
	action: Option<String>,
}

impl Session {
	/// Mints a fresh `PeerId` from the process-wide UUID generator and wraps an empty `Document`.
	/// Two peers in the same process will collide (the generator is seeded once); use `with_peer`
	/// in tests where determinism matters.
	#[cfg(any(feature = "conversion", test))]
	pub fn new() -> Self {
		Self::with_peer(PeerId(core_types::uuid::generate_uuid()))
	}

	/// A session for `peer` standing for itself as a person, for tests and tools without a stored identity.
	pub fn with_peer(peer: PeerId) -> Self {
		Self::with_identity(peer, UserId(peer.0))
	}

	/// A session for device `peer` used by person `user`, whom its registration records.
	pub fn with_identity(peer: PeerId, user: UserId) -> Self {
		Self {
			document: Document::empty(peer, user),
			remote_tips: HashMap::new(),
			runtime_base: None,
			taken_back_resources: HashSet::new(),
			action: None,
		}
	}

	pub fn peer(&self) -> PeerId {
		self.document.peer
	}

	pub fn user(&self) -> UserId {
		self.document.user
	}

	/// Hand this device to `user` under `peer`, an unused id, so the old peer's ops keep their author.
	pub fn set_user(&mut self, user: UserId, peer: PeerId) -> Result<Vec<HotOp>, CrdtError> {
		let closing = self.end_interaction()?;
		let mut clock = LamportClock::new(peer);
		clock.counter = self.document.clock.counter;
		self.document.clock = clock;
		self.document.peer = peer;
		self.document.user = user;
		self.document.last_hot_sequence = HotSequence::NONE;
		self.document.redo_stack.clear();
		Ok(closing)
	}

	pub fn user_of(&self, peer: PeerId) -> Option<UserId> {
		let registered = || self.document.working_registry.peer_users.get(&peer).map(|registration| registration.user);
		(peer == self.document.peer).then_some(self.document.user).or_else(registered)
	}

	/// Whether `peer` is this device or another registered to the same user.
	pub fn is_mine(&self, peer: PeerId) -> bool {
		self.user_of(peer) == Some(self.document.user)
	}

	pub fn registry(&self) -> &Registry {
		&self.document.working_registry
	}

	/// The registry after applying retired history only, without the unretired hot tail. Persisted as the
	/// snapshot alongside `history` + hot log so a reopen restores the same retired-then-hot layering.
	pub fn retired_registry(&self) -> &Registry {
		&self.document.retired_snapshot
	}

	/// Diff the current registry against a fresh conversion of `network`, then commit each emitted
	/// op as its own `Delta` on the local chain. One `clock.tick()` per op (strictly causal within
	/// a commit). Returns the new `Rev`s in commit order (empty if nothing changed) plus the
	/// conversion, whose extracted declarations the caller persists and caches.
	///
	/// Stages the diff as hot ops rather than retired deltas: each op is applied to the registry and
	/// pushed onto the hot log. The caller persists the returned hot frames and then calls `retire`
	/// to promote them into durable history.
	///
	/// Only for tests because it does not store the blob bytes. `Gsd::stage_runtime_snapshot` does.
	#[cfg(test)]
	pub fn stage_from_runtime<M: NodeMetadataSource>(
		&mut self,
		network: &graph_craft::document::NodeNetwork,
		metadata: &M,
		resources: &graphene_resource::ResourceRegistry,
		variables: &variable_types::VariableValues,
	) -> Result<(Vec<HotOp>, from_runtime::RuntimeConversion), CommitError> {
		let conversion = Registry::convert_from_runtime(network, metadata, resources, variables, self.document.peer)?;
		let ops = self.runtime_diff(&conversion.registry);
		let hot_ops = self.stage_runtime_diff(ops, conversion.registry.clone())?;
		Ok((hot_ops, conversion))
	}

	/// The ops from the last staged runtime state to `registry`, a fresh conversion of the runtime network.
	///
	/// Document attributes are left out, since the runtime holds none and the editor writes each one to storage itself.
	pub fn runtime_diff(&self, registry: &Registry) -> Vec<RegistryDelta> {
		let deltas = match &self.runtime_base {
			Some(base) => crate::delta::compute_deltas(base, registry),
			None => crate::delta::compute_deltas(&self.document.working_registry.as_rendered(), registry),
		};
		deltas.into_iter().filter(|delta| !matches!(delta, RegistryDelta::ChangeDocumentAttribute { .. })).collect()
	}

	/// Stage the [`runtime_diff`](Self::runtime_diff) ops of `registry` and keep `registry` as the last runtime state.
	pub fn stage_runtime_diff(&mut self, ops: Vec<RegistryDelta>, registry: Registry) -> Result<Vec<HotOp>, CrdtError> {
		// Lenient since a peer's concurrent write may have reshaped what the diff names.
		let hot_ops = self.stage_ops_with(ops.into_iter().map(|op| (op, Attributes::new())), ApplyMode::Idempotent)?;
		self.runtime_base = Some(registry);
		Ok(hot_ops)
	}

	pub fn mark_runtime_current(&mut self) {
		self.runtime_base = Some(self.document.working_registry.as_rendered());
	}

	/// The stable [`NetworkId`] of each runtime network location for this document's peer, to key per-network view state in `session.json`.
	/// It depends only on the network structure, not on resources or declarations.
	#[cfg(any(feature = "conversion", test))]
	pub fn network_ids<M: NodeMetadataSource>(&self, network: &graph_craft::document::NodeNetwork, metadata: &M) -> Result<HashMap<graph_craft::document::NetworkLocation, NetworkId>, CommitError> {
		let resources = graphene_resource::ResourceRegistry::new();
		let variables = variable_types::VariableValues::default();
		let conversion = Registry::convert_from_runtime_inline(network, metadata, &resources, &variables, self.document.peer)?;
		Ok(conversion.network_ids)
	}

	/// Retire every pending hot op, without marking an interaction boundary. Convenience over
	/// [`Session::retire`] for callers that don't track hot-op timestamps themselves.
	pub fn retire_all(&mut self) -> Result<Vec<Rev>, CrdtError> {
		match self.document.hot_log.iter().map(|hot_op| hot_op.timestamp).max() {
			Some(up_to) => self.retire(up_to),
			None => Ok(Vec::new()),
		}
	}

	/// Mint a fresh peer-scoped `NodeId`.
	pub fn next_node_id(&mut self) -> NodeId {
		self.document.next_node_id()
	}

	/// Register a content-addressed resource as a single `DataSource::Embedded` source resolved to
	/// `hash`, staged as one `AddResource` hot op. The caller owns `id` allocation, persists the
	/// returned hot frame, retires, and persists the bytes into its byte store separately.
	pub fn stage_embedded_resource(&mut self, id: ResourceId, hash: ResourceHash) -> Result<Vec<HotOp>, CrdtError> {
		let entry = ResourceEntry::embedded(hash, self.document.peer, self.document.clock.tick());
		self.stage_ops([RegistryDelta::AddResource { id, entry }])
	}

	/// Commit an `AddSource(Embedded)` retired delta for each given resource, making it the highest-
	/// precedence fallback. Skips resources that already have an `Embedded` source or no longer exist.
	/// Used on a throwaway session clone at export time so the exported registry and history agree;
	/// callers must guarantee the bytes are available in the export's resource store.
	pub fn embed_resource_sources(&mut self, ids: impl IntoIterator<Item = ResourceId>) -> Result<Vec<Rev>, CrdtError> {
		let embedded = to_value(&graphene_resource::DataSource::Embedded).expect("DataSource::Embedded serializes");

		let mut ops = Vec::new();
		for id in ids {
			let Some(entry) = self.document.working_registry.resources.get(&id) else { continue };
			if entry.has_embedded_source() {
				continue;
			}
			let key = entry.highest_precedence_key(self.document.peer);
			ops.push(RegistryDelta::AddSource { id, key, source: embedded.clone() });
		}

		// These are retired deltas, so `commit_ops` advances the retired snapshot and history. The working
		// registry sits at `retired_snapshot + hot tail`, so mirror each committed delta onto it with its own
		// timestamp rather than cloning the snapshot over it, which would discard any unretired hot-zone edits.
		let revs = self.commit_ops(ops, false)?;
		for &rev in &revs {
			let Some(delta) = self.document.history.get(rev) else { continue };
			let (kind, timestamp) = (delta.kind.clone(), delta.timestamp);
			self.document.apply_op_idempotent(kind, timestamp)?;
		}
		Ok(revs)
	}

	/// Stages ops computed outside the session (an incremental runtime projection) as hot ops, the
	/// same way `stage_from_runtime` stages a diff's ops.
	pub fn stage_computed_ops(&mut self, ops: Vec<RegistryDelta>) -> Result<Vec<HotOp>, CrdtError> {
		self.stage_ops(ops)
	}

	/// Apply each op as a hot op with a freshly-ticked timestamp, returning the staged frames in
	/// order. Each tick is strictly later than the last, so the final frame carries the latest
	/// timestamp, which is what the caller passes to `retire`.
	///
	/// The peer's first contribution is preceded by a `RegisterPeer` op, so the device's
	/// `PeerId → UserId` mapping is established (and, under causal delivery, observed by other peers)
	/// before any of its edits. A no-op batch doesn't register, since registration rides a real edit.
	pub(crate) fn stage_ops(&mut self, ops: impl IntoIterator<Item = RegistryDelta>) -> Result<Vec<HotOp>, CrdtError> {
		self.stage_ops_with(ops.into_iter().map(|op| (op, Attributes::new())), ApplyMode::Strict)
	}

	fn stage_ops_with(&mut self, ops: impl IntoIterator<Item = (RegistryDelta, Attributes)>, mode: ApplyMode) -> Result<Vec<HotOp>, CrdtError> {
		// A batch is staged whole or not at all.
		let mut pending: Vec<(RegistryDelta, Attributes)> = ops.into_iter().collect();
		if pending.is_empty() {
			return Ok(Vec::new());
		}

		let (peer, user) = (self.document.peer, self.document.user);
		let carried = pending
			.iter()
			.any(|(op, _)| matches!(op, RegistryDelta::RegisterPeer { peer: named, user: naming } if *named == peer && *naming == user));
		if !carried && self.document.working_registry.peer_users.get(&peer).map(|registration| registration.user) != Some(user) {
			pending.insert(0, (RegistryDelta::RegisterPeer { peer, user }, Attributes::new()));
		}

		// A reused sequence would fall under the retired marks, so a batch running past the end is refused.
		if self.document.last_hot_sequence.0.checked_add(pending.len() as u64).is_none() {
			return Err(CrdtError::SequencesExhausted);
		}

		let sequence_before = self.document.last_hot_sequence;
		let mut staged = Vec::with_capacity(pending.len());
		for (op, attributes) in pending {
			let sequence = HotSequence(self.document.last_hot_sequence.0 + 1);
			let hot_op = HotOp {
				op,
				timestamp: self.document.clock.tick(),
				sequence,
				attributes,
			};
			if let Err(error) = self.document.stage_hot_op(hot_op.clone(), mode) {
				// The run continues where it was, so no sequence goes unused.
				self.document.last_hot_sequence = sequence_before;
				if !staged.is_empty() {
					let taken: HashSet<HotOpId> = staged.iter().map(HotOp::id).collect();
					self.document.hot_log.retain(|hot_op| !taken.contains(&hot_op.id()));
					self.document.resync_hot_timestamps();
					self.document.rebuild_working();
				}
				return Err(error);
			}
			self.document.last_hot_sequence = sequence;
			staged.push(hot_op);
		}
		self.advance_runtime_base(&staged);
		Ok(staged)
	}

	/// Keeps a later whole-document stage from restating a local batch.
	fn advance_runtime_base(&mut self, staged: &[HotOp]) {
		let Some(base) = self.runtime_base.take() else { return };
		let working = std::mem::replace(&mut self.document.working_registry, base);
		for hot_op in staged {
			let _ = self.document.apply_op_with(RegistryTarget::Working, hot_op.op.clone(), hot_op.timestamp, ApplyMode::Idempotent);
		}
		self.runtime_base = Some(std::mem::replace(&mut self.document.working_registry, working));
	}

	/// Wrap each op as a `Delta`, apply it, and chain it onto the local history. One tick per op.
	///
	/// Operates on the retired snapshot, so each `reverse` holds the true pre-op state; the working registry already
	/// reflects the ops, staged before retirement or equal to the snapshot when nothing is hot.
	///
	/// `idempotent`: pass `true` when the snapshot already reflects the op (retirement of an already-
	/// applied hot op) so duplicate structural inserts no-op rather than error.
	fn commit_ops(&mut self, ops: impl IntoIterator<Item = RegistryDelta>, idempotent: bool) -> Result<Vec<Rev>, CrdtError> {
		self.commit_ops_authored_at(ops.into_iter().map(|op| (op, None)), idempotent)
	}

	/// [`commit_ops`](Self::commit_ops) for ops paired with their authored stamp (`None` to mint one), which retirement keeps
	/// so LWW resolves as it did live.
	fn commit_ops_authored_at(&mut self, ops: impl IntoIterator<Item = (RegistryDelta, Option<TimeStamp>)>, idempotent: bool) -> Result<Vec<Rev>, CrdtError> {
		let target = RegistryTarget::Retired;
		let ops = ops.into_iter();
		let mut produced = Vec::with_capacity(ops.size_hint().0);

		for (op, authored_at) in ops {
			// A new edit abandons any undone-forward branch: those revs stay in the DAG but are no
			// longer reachable via redo. (Mirrors the legacy editor clearing its redo history on
			// commit.) Done on the first real op so a no-op commit doesn't silently disable redo.
			if produced.is_empty() {
				self.document.redo_stack.clear();
			}

			let reverse = crate::prior::capture(self.document.registry_ref(target), &op);
			let timestamp = authored_at.unwrap_or_else(|| self.document.clock.tick());
			let parent = self.document.head;
			let author = timestamp.peer;

			let delta = Delta::new(parent, author, timestamp, op, reverse);
			let rev = delta.id;

			// `parent` is `None` for the root commit; otherwise it must already be in history.
			if let Some(parent) = parent
				&& !self.document.history.contains(parent)
			{
				return Err(CrdtError::NotFoundInHistory(parent));
			}
			let mode = if idempotent { ApplyMode::Idempotent } else { ApplyMode::Strict };
			self.document.apply_op_with(target, delta.kind.clone(), delta.timestamp, mode)?;
			self.document.history.push(delta);
			self.document.head = Some(rev);
			produced.push(rev);
		}

		Ok(produced)
	}

	/// Wrap an already-materialized snapshot. Trusts `registry` to match `history`; advances the
	/// clock past every observed timestamp but does not re-apply ops. `history` is taken in on-disk
	/// (topological) order.
	pub fn load(peer: PeerId, user: UserId, registry: Registry, history: Vec<Delta>, head: Option<Rev>, redo_stack: Vec<Rev>, next_node_counter: u64) -> Self {
		let mut clock = LamportClock::new(peer);
		for delta in &history {
			clock.observe(delta.timestamp);
		}

		Self {
			document: Document {
				// The persisted snapshot is the retired state; hot ops (replayed by the caller after
				// `load`) build the working registry on top, leaving `retired_snapshot` at retired.
				retired_snapshot: registry.clone(),
				working_registry: registry,
				history: History::from_ordered(history),
				head,
				redo_stack,
				clock,
				next_node_counter,
				..Document::empty(peer, user)
			},
			remote_tips: HashMap::new(),
			runtime_base: None,
			taken_back_resources: HashSet::new(),
			action: None,
		}
	}

	/// Rebuild the registry from scratch by applying every delta in causal order.
	/// `deltas` must be in causal order (every parent before its children).
	pub fn replay_from_history(peer: PeerId, user: UserId, deltas: impl IntoIterator<Item = Delta>, next_node_counter: u64) -> Result<Self, CrdtError> {
		let mut session = Self::with_identity(peer, user);
		session.document.next_node_counter = next_node_counter;

		for delta in deltas {
			let rev = delta.id;
			session.document.apply_op_idempotent(delta.kind.clone(), delta.timestamp)?;
			session.document.history.push(delta);
			session.document.head = Some(rev);
		}

		// Pure retired-delta replay: no hot ops, so the working registry is fully retired.
		session.document.retired_snapshot = session.document.working_registry.clone();
		Ok(session)
	}

	/// Drop hot ops another peer retired, without retiring them here. Until their deltas arrive, the working registry
	/// shows the snapshot plus what is still hot.
	pub fn discard_hot_ops(&mut self, retired: &[HotOpId]) -> Touched {
		self.runtime_base = None;
		self.document.mark_retired(retired.iter().copied())
	}

	/// Take back this peer's latest interaction (its ops since the previous marker) while it is still hot, so it leaves
	/// no step in history. `None` when nothing is hot or the interaction already retired.
	pub fn retract_interaction(&mut self) -> Result<Option<Retraction>, CrdtError> {
		let peer = self.document.peer;
		let mut own: Vec<&HotOp> = self.document.hot_log.iter().filter(|hot_op| hot_op.timestamp.peer == peer).collect();
		own.sort_by_key(|hot_op| hot_op.sequence);
		let closed_before = match own.last() {
			Some(last) if last.ends_interaction() => own.len() - 1,
			Some(_) => own.len(),
			None => return Ok(None),
		};
		let start = own[..closed_before].iter().rposition(|hot_op| hot_op.ends_interaction()).map_or(0, |position| position + 1);
		if own[start..].iter().all(|hot_op| matches!(hot_op.op, RegistryDelta::Meta)) {
			return Ok(None);
		}
		let ids: Vec<HotOpId> = own[start..].iter().map(|hot_op| hot_op.id()).collect();
		let retired = &self.document.retired;
		// A later interaction that retired rather than was taken back is the latest, and undoes through history.
		if ids.iter().any(|&id| retired.covers(id)) || !retired.took_back_all(peer, own[own.len() - 1].sequence, self.document.last_hot_sequence) {
			return Ok(None);
		}
		self.runtime_base = None;
		// The name belongs to the open interaction being taken back
		if closed_before == own.len() {
			self.action = None;
		}
		let (touched, taken) = self.document.retract_hot_ops(&ids);
		self.taken_back_resources.extend(taken.iter().filter_map(|hot_op| hot_op.op.resource_hash()));
		self.taken_back_resources.extend(taken.iter().flat_map(|hot_op| hot_op.op.blob_hashes()).map(ResourceHash::from));
		let ops = taken.into_iter().map(|hot_op| hot_op.op).filter(|op| !matches!(op, RegistryDelta::Meta)).collect();
		Ok(Some(Retraction { ids, touched, ops }))
	}

	/// Take back hot ops another peer retracted. See [`retract_interaction`](Self::retract_interaction).
	pub fn retract_hot_ops(&mut self, ids: &[HotOpId]) -> Touched {
		self.runtime_base = None;
		self.document.retract_hot_ops(ids).0
	}

	/// Drop the [incomplete hot ops](Self::incomplete_hot_ops), and return whether there were any. If the document `is_shared`, they're only
	/// forgotten, so whoever else holds them can send them again in full. Otherwise, this peer's own are taken back for good.
	pub fn drop_incomplete_hot_ops(&mut self, is_shared: bool, lacks_content: impl Fn(&RegistryDelta) -> bool) -> bool {
		let mut dropped_any = false;
		let mut gone_for_good = HashSet::new();

		// Dropping one peer's ops can leave another's wired to a node that's now missing
		loop {
			let incomplete = self.incomplete_hot_ops(&gone_for_good, &lacks_content);
			if incomplete.is_empty() {
				return dropped_any;
			}
			dropped_any = true;

			let (taken_back, forgotten): (Vec<_>, Vec<_>) = incomplete.into_iter().partition(|id| !is_shared && id.peer == self.document.peer);
			self.runtime_base = None;
			let (_, taken) = self.document.retract_hot_ops(&taken_back);
			gone_for_good.extend(taken.iter().filter_map(|hot_op| match hot_op.op {
				RegistryDelta::AddNode { id, .. } => Some(id),
				_ => None,
			}));
			self.document.forget_hot_ops(&forgotten);
		}
	}

	/// Each peer's first interaction that's only stored in part, along with every hot op of theirs after it began, since those can build on it.
	/// Part is missing if an op `lacks_content` or wires up a node that was never added. Another peer's node may only be on its way,
	/// so unless it's `gone_for_good`, their wire is kept if it left a placeholder, without which the document couldn't be read.
	fn incomplete_hot_ops(&self, gone_for_good: &HashSet<NodeId>, lacks_content: impl Fn(&RegistryDelta) -> bool) -> Vec<HotOpId> {
		let registry = &self.document.working_registry;
		let never_added = crate::repair::never_added_nodes(registry);
		let may_arrive = |id: &NodeId| registry.removed_nodes.contains_key(id) && !gone_for_good.contains(id);
		let never_arriving = never_added.iter().copied().filter(|id| !may_arrive(id)).collect();
		let missing_for = |hot_op: &HotOp| if hot_op.timestamp.peer == self.document.peer { &never_added } else { &never_arriving };
		let is_incomplete = |hot_op: &HotOp| lacks_content(&hot_op.op) || crate::repair::names_any(&hot_op.op, missing_for(hot_op));

		let mut by_author: HashMap<PeerId, Vec<&HotOp>> = HashMap::new();
		for hot_op in &self.document.hot_log {
			by_author.entry(hot_op.timestamp.peer).or_default().push(hot_op);
		}

		let incomplete_of_author = |mut hot_ops: Vec<&HotOp>| {
			hot_ops.sort_by_key(|hot_op| hot_op.sequence);
			let incomplete = hot_ops.iter().position(|hot_op| is_incomplete(hot_op))?;
			let start = hot_ops[..incomplete].iter().rposition(|hot_op| hot_op.ends_interaction()).map_or(0, |end| end + 1);
			Some(hot_ops[start..].iter().map(|hot_op| hot_op.id()).collect::<Vec<_>>())
		};
		by_author.into_values().filter_map(incomplete_of_author).flatten().collect()
	}

	/// The last delta of this person's latest retired interaction on the head's line, authored on any of their peers.
	pub fn latest_own_interaction(&self) -> Option<Rev> {
		let mut current = self.document.head?;
		loop {
			let delta = self.document.history.get(current)?;
			if delta.is_interaction_end() && self.is_mine(delta.author) {
				return Some(current);
			}
			current = delta.parent?;
		}
	}

	/// Drop a retired interaction out of the shared line. The head moves to its parent and the later steps are minted
	/// again there with the same author, stamp and kind, so every follower derives identical revs. The originals stay
	/// as a branch. Returns the move to broadcast and what the dropped ops named.
	pub fn drop_interaction(&mut self, undone: Rev) -> Result<(HeadMove, Touched), CrdtError> {
		let from = self.document.head;
		let base = self.interaction_start_parent(undone, false).ok_or(CrdtError::NotUndoable(undone))?;

		let mut newest_first = Vec::new();
		let mut current = from;
		while current != Some(base) {
			let rev = current.ok_or(CrdtError::NotFoundInHistory(undone))?;
			let delta = self.document.history.get(rev).ok_or(CrdtError::NotFoundInHistory(rev))?.clone();
			if matches!(delta.kind, RegistryDelta::Merge { .. }) {
				return Err(CrdtError::NotUndoable(undone));
			}
			current = delta.parent;
			newest_first.push(delta);
		}
		let position = newest_first.iter().position(|delta| delta.id == undone).ok_or(CrdtError::NotFoundInHistory(undone))?;

		// Minted on a scratch fold first, so a failing copy changes nothing. Each copied interaction ends with the
		// repairs it needs on the changed line.
		let mut scratch = self.fold_scratch_at(Some(base))?;
		let mut copies = Vec::with_capacity(position);
		// Per copy, the delta it carries attributes from, and the repair now closing that delta's interaction
		let mut sources: Vec<(Option<&Delta>, Option<Rev>)> = Vec::with_capacity(position);
		let mut parent = Some(base);
		let mut replayed = Vec::new();
		let known = self.known_inputs();

		// What the later steps build on stays, ahead of them
		let dropped: Vec<&Delta> = newest_first[position..].iter().rev().collect();
		let later_authors: HashSet<PeerId> = newest_first[..position].iter().map(|delta| delta.author).collect();
		let (kept, kept_nodes) = match position {
			0 => Default::default(),
			_ => crate::repair::still_needed(&self.document.retired_snapshot, &dropped.iter().map(|delta| delta.kind.clone()).collect::<Vec<_>>(), &later_authors),
		};
		for original in kept.into_iter().map(|index| dropped[index]) {
			let reverse = crate::prior::capture(&scratch.working_registry, &original.kind);
			scratch.apply_op_with(RegistryTarget::Working, original.kind.clone(), original.timestamp, ApplyMode::Idempotent)?;
			let copy = Delta::new(parent, original.timestamp.peer, original.timestamp, original.kind.clone(), reverse);
			parent = Some(copy.id);
			copies.push(copy);
			sources.push((None, None));
		}
		let mut before = scratch.working_registry.clone();

		// What the removed step added must not come back through a later step writing to it
		let gone: HashSet<NodeId> = dropped
			.iter()
			.filter_map(|delta| match &delta.kind {
				RegistryDelta::AddNode { id, .. } => Some(*id),
				_ => None,
			})
			.filter(|id| !kept_nodes.contains(id))
			.collect();
		for original in newest_first[..position].iter().rev() {
			let reverse = crate::prior::capture(&scratch.working_registry, &original.kind);
			scratch.apply_op_with(RegistryTarget::Working, original.kind.clone(), original.timestamp, ApplyMode::Idempotent)?;
			let copy = Delta::new(parent, original.timestamp.peer, original.timestamp, original.kind.clone(), reverse);
			parent = Some(copy.id);
			copies.push(copy);
			sources.push((Some(original), None));
			replayed.push(original.kind.clone());
			if !original.is_interaction_end() {
				continue;
			}
			let closing_index = sources.len() - 1;
			for op in crate::repair::repair_ops(
				&before,
				&scratch.working_registry,
				&self.fold_scratch_at(Some(original.id))?.working_registry,
				&std::mem::take(&mut replayed),
				&gone,
				&known,
			) {
				let reverse = crate::prior::capture(&scratch.working_registry, &op);
				let timestamp = self.document.clock.tick();
				scratch.apply_op_with(RegistryTarget::Working, op.clone(), timestamp, ApplyMode::Strict)?;
				let repair = Delta::new(parent, original.author, timestamp, op, reverse);
				parent = Some(repair.id);
				sources[closing_index].1 = Some(repair.id);
				copies.push(repair);
				sources.push((None, None));
			}
			before = scratch.working_registry.clone();
		}

		let mut touched = Touched::default();
		newest_first[position..].iter().for_each(|delta| touched.record(&delta.kind));
		for (copy, _) in copies.iter().zip(&sources).filter(|(_, (original, _))| original.is_none()) {
			touched.record(&copy.kind);
		}
		// A kept op minted on its own parent is the original, attributes and all
		for copy in &copies {
			if !self.document.history.contains(copy.id) {
				self.document.history.push(copy.clone());
			}
		}
		for (&(original, closing), copy) in sources.iter().zip(&copies) {
			if let Some(original) = original {
				self.carry_attributes(original, copy.id, closing);
			}
		}
		for copy in &mut copies {
			if let Some(carried) = self.document.history.get(copy.id) {
				*copy = carried.clone();
			}
		}
		self.document.head = parent;
		self.document.retired_snapshot = scratch.working_registry;
		self.document.history.canonical_sort();

		self.document.redo_stack.clear();
		self.document.rebuild_working();
		self.runtime_base = None;
		Ok((
			HeadMove {
				from,
				head: self.document.head,
				copies,
			},
			touched,
		))
	}

	/// Move the shared head to `target`, back to an ancestor or over to a branch, leaving the line it was on as a
	/// branch. Returns the move to broadcast and what the steps between the two lines named. Only the retirer does
	/// this; a guest asks it to.
	pub fn move_head_to(&mut self, target: Rev) -> Result<(HeadMove, Touched), CrdtError> {
		let from = self.document.head;
		if from == Some(target) {
			return Err(CrdtError::NothingToUndo);
		}
		let touched = self.touched_between_lines(Some(target))?;
		let snapshot = self.fold_at(Some(target))?;

		self.document.head = Some(target);
		self.document.retired_snapshot = snapshot;
		self.document.redo_stack.clear();
		self.document.rebuild_working();
		self.runtime_base = None;
		Ok((
			HeadMove {
				from,
				head: Some(target),
				copies: Vec::new(),
			},
			touched,
		))
	}

	/// Follow a peer's [`HeadMove`], returning what the walked-over ops named. Changes nothing when the head is not
	/// where the move started, since this peer has then diverged, or when the copies don't chain from a known rev to the
	/// move's head.
	pub fn apply_head_move(&mut self, moved: &HeadMove) -> Result<Touched, CrdtError> {
		if self.document.head != moved.from {
			return Err(CrdtError::CursorMismatch {
				expected: moved.from,
				found: self.document.head,
			});
		}
		let base = moved.copies.first().map_or(moved.head, |copy| copy.parent);
		// Copies are minted again on the line being left, so they start from one of its steps
		let copies_off_the_line = !moved.copies.is_empty() && base.is_some_and(|base| !self.document.history.ancestors(moved.from).contains(&base));
		if copies_off_the_line {
			return Err(CrdtError::MalformedHeadMove);
		}
		let touched = self.touched_between_lines(base)?;
		let mut tip = base;
		for copy in &moved.copies {
			if copy.parent != tip || matches!(copy.kind, RegistryDelta::Merge { .. }) {
				return Err(CrdtError::MalformedHeadMove);
			}
			tip = Some(copy.id);
		}
		if tip != moved.head {
			return Err(CrdtError::MalformedHeadMove);
		}

		// Like `follow`, a failed fold leaves only the copies behind in history.
		for copy in &moved.copies {
			self.document.clock.observe(copy.timestamp);
			self.document.history.push(copy.clone());
		}
		let snapshot = self.fold_at(moved.head)?;
		self.document.head = moved.head;
		self.document.retired_snapshot = snapshot;
		if !moved.copies.is_empty() {
			self.document.history.canonical_sort();
		}
		self.document.redo_stack.clear();
		self.document.rebuild_working();
		self.runtime_base = None;
		if let Some(head) = moved.head {
			self.publish_up_to(head);
		}
		Ok(touched)
	}

	/// What the deltas from `tip` back along its parents to `base` named, without `base` itself.
	pub fn touched_between(&self, base: Option<Rev>, tip: Rev) -> Touched {
		let mut touched = Touched::default();
		let mut cursor = Some(tip);
		while cursor != base {
			let Some(delta) = cursor.and_then(|rev| self.document.history.get(rev)) else { break };
			touched.record(&delta.kind);
			cursor = delta.parent;
		}
		touched
	}

	/// What the deltas on just one of the head's and `other`'s lines named, merged branches included.
	fn touched_between_lines(&self, other: Option<Rev>) -> Result<Touched, CrdtError> {
		let history = &self.document.history;
		if let Some(other) = other
			&& !history.contains(other)
		{
			return Err(CrdtError::NotFoundInHistory(other));
		}
		let line = history.ancestors(self.document.head);
		let other_line = history.ancestors(other);
		let mut touched = Touched::default();
		for delta in history.iter().filter(|delta| line.contains(&delta.id) != other_line.contains(&delta.id)) {
			touched.record(&delta.kind);
		}
		Ok(touched)
	}

	/// Mint a dropped interaction's deltas again on top of the line as one interaction. They keep their
	/// original stamps, so a field someone wrote since keeps the newer value, and the graph is repaired where that
	/// left it broken (see [`repair_ops`](crate::repair::repair_ops)). Returns the new revs.
	pub fn restore_interaction(&mut self, dropped: Rev) -> Result<Vec<Rev>, CrdtError> {
		let base = self.interaction_start_parent(dropped, false).ok_or(CrdtError::NotUndoable(dropped))?;
		let mut originals = Vec::new();
		let mut current = Some(dropped);
		while current != Some(base) {
			let rev = current.ok_or(CrdtError::NothingToRedo)?;
			let delta = self.document.history.get(rev).ok_or(CrdtError::NotFoundInHistory(rev))?.clone();
			current = delta.parent;
			originals.push(delta);
		}
		originals.reverse();
		let before = self.document.retired_snapshot.clone();
		let mut revs = self.commit_ops_authored_at(originals.iter().map(|delta| (delta.kind.clone(), Some(delta.timestamp))), true)?;
		let replayed: Vec<RegistryDelta> = originals.iter().map(|delta| delta.kind.clone()).collect();
		let deleted: HashSet<NodeId> = replayed
			.iter()
			.filter_map(|op| match op {
				RegistryDelta::RemoveNode { id, .. } => Some(*id),
				_ => None,
			})
			.collect();
		let repairs = crate::repair::repair_ops(
			&before,
			&self.document.retired_snapshot,
			&self.fold_scratch_at(Some(dropped))?.working_registry,
			&replayed,
			&deleted,
			&self.known_inputs(),
		);
		let author = originals.last().map_or(self.document.peer, |delta| delta.author);
		let repaired = self.commit_repairs(repairs, author)?;
		let closing = repaired.last().copied();
		for (original, &rev) in originals.iter().zip(&revs) {
			let closes = original.id == dropped;
			self.carry_attributes(original, rev, closing.filter(|_| closes));
		}
		revs.extend(repaired);
		if let Some(&last) = revs.last() {
			self.mark_interaction_end(last);
		}
		self.document.history.canonical_sort();
		self.document.rebuild_working();
		self.runtime_base = None;
		Ok(revs)
	}

	/// Which hot ops are done with, for a peer catching up and for persisting. See [`RetiredMarks`].
	pub fn retired_marks(&self) -> &RetiredMarks {
		&self.document.retired
	}

	/// Take on a peer's marks, or this peer's persisted ones, dropping the hot ops they cover. Returns what those named.
	pub fn absorb_retired_marks(&mut self, remote: &RetiredMarks) -> Touched {
		let touched = self.document.absorb_retired_marks(remote);
		if !touched.is_empty() {
			self.runtime_base = None;
		}
		touched
	}

	/// Replay a persisted hot op. Idempotent on structural ops, suitable for crash recovery
	/// where the registry may already reflect the op's effect from a prior retired snapshot.
	pub fn replay_hot_op(&mut self, hot_op: HotOp) -> Result<(), CrdtError> {
		self.document.replay_hot_op(hot_op)
	}

	/// The retired snapshot as history alone gives it: the fold of `head`'s ancestry, leaving out undone deltas kept for redo.
	pub fn snapshot_from_history(&self) -> Result<Registry, CrdtError> {
		self.fold_at(self.document.head)
	}

	fn fold_at(&self, head: Option<Rev>) -> Result<Registry, CrdtError> {
		Ok(self.fold_scratch_at(head)?.working_registry)
	}

	/// A scratch document whose working registry is the fold of `head`'s ancestry.
	fn fold_scratch_at(&self, head: Option<Rev>) -> Result<Document, CrdtError> {
		let reachable = self.document.history.ancestors(head);
		let mut scratch = Document::empty(self.document.peer, self.document.user);
		for delta in self.document.history.iter().filter(|delta| reachable.contains(&delta.id)) {
			scratch.apply_op_with(RegistryTarget::Working, delta.kind.clone(), delta.timestamp, ApplyMode::Idempotent)?;
		}
		Ok(scratch)
	}

	/// The document as it was once `rev` was done, folded from history.
	pub fn registry_at(&self, rev: Rev) -> Result<Registry, CrdtError> {
		Ok(self.fold_scratch_at(Some(rev))?.working_registry)
	}

	pub fn history_len(&self) -> usize {
		self.document.history.len()
	}

	/// Closes this peer's open interaction with a flagged [`RegistryDelta::Meta`] op. Returns the staged ops, a
	/// re-registration possibly before the marker; empty when nothing is open.
	pub fn end_interaction(&mut self) -> Result<Vec<HotOp>, CrdtError> {
		let action = self.action.take();
		let peer = self.document.peer;
		let open = self
			.document
			.hot_log
			.iter()
			.rev()
			.find(|hot_op| hot_op.timestamp.peer == peer)
			.is_some_and(|hot_op| !hot_op.ends_interaction());
		if !open {
			return Ok(Vec::new());
		}
		let mut closing = Attributes::new();
		closing.set(crate::attr::delta::INTERACTION_END, Value::Bool(true), TimeStamp::ORIGIN);
		if let Some(action) = action {
			closing.set(crate::attr::delta::ACTION, Value::Str(action), TimeStamp::ORIGIN);
		}
		self.stage_ops_with([(RegistryDelta::Meta, closing)], ApplyMode::Strict)
	}

	/// Names this peer's open interaction, replacing an earlier name. Closing it takes the name along.
	pub fn name_interaction(&mut self, action: &str) {
		self.action = Some(action.to_string());
	}

	/// The name this peer's open interaction will close with.
	pub fn pending_action(&self) -> Option<&str> {
		self.action.as_deref()
	}

	/// Every author's closed interactions in the hot log, the earliest closed first.
	pub fn closed_interactions(&self) -> Vec<ClosedInteraction> {
		let mut by_author: HashMap<PeerId, Vec<&HotOp>> = HashMap::new();
		for hot_op in &self.document.hot_log {
			by_author.entry(hot_op.timestamp.peer).or_default().push(hot_op);
		}

		let mut closed = Vec::new();
		for (author, mut ops) in by_author {
			ops.sort_by_key(|hot_op| hot_op.sequence);
			let mut expected = self.document.retired.retired_up_to.get(&author).copied().unwrap_or(HotSequence::NONE).next();
			let mut current = Vec::new();
			let mut contiguous = true;
			for hot_op in ops {
				// Retired past a gap: not in the log, but not missing either.
				while expected < hot_op.sequence && self.document.retired.covers(HotOpId { peer: author, sequence: expected }) {
					expected = expected.next();
				}
				contiguous &= hot_op.sequence == expected;
				expected = hot_op.sequence.next();
				current.push(hot_op.id());
				if hot_op.ends_interaction() {
					closed.push(ClosedInteraction {
						author,
						ops: std::mem::take(&mut current),
						closed_at: hot_op.timestamp,
						contiguous,
					});
				}
			}
		}
		closed.sort_by_key(|interaction| interaction.closed_at);
		closed
	}

	/// Takes a retirer's deltas and moves the head to `head` (by default the batch's last delta) without minting a
	/// merge. A batch not extending this head refolds the snapshot, leaving the old tip as a branch.
	pub fn follow(&mut self, incoming: Vec<Delta>, head: Option<Rev>) -> Result<MergeOutcome, CrdtError> {
		let before = self.document.head;
		let length_before = self.document.history.len();
		let named = head.is_some();
		let head = head.or_else(|| incoming.last().map(|delta| delta.id)).or(before);
		if let Some(head) = head
			&& !self.document.history.contains(head)
			&& !incoming.iter().any(|delta| delta.id == head)
		{
			return Err(CrdtError::NotFoundInHistory(head));
		}

		for delta in incoming {
			if self.document.history.contains(delta.id) {
				continue;
			}
			if let Some(parent) = delta.all_parents().find(|&parent| !self.document.history.contains(parent)) {
				return Err(CrdtError::NotFoundInHistory(parent));
			}
			self.document.history.push(delta);
		}
		// A late copy of a line this head is already past changes nothing unless the head is named.
		let stale = |head: Rev| !named && before.is_some_and(|before| self.document.history.is_ancestor(head, before));
		if self.document.history.len() == length_before && (head == before || head.is_some_and(stale)) {
			return Ok(MergeOutcome::NoOp);
		}

		let mut chain = Vec::new();
		let mut current = head;
		let extends = loop {
			if current == before {
				break true;
			}
			let Some(rev) = current else { break false };
			let Some(delta) = self.document.history.get(rev) else { break false };
			if self.document.history.position(rev).is_some_and(|position| position < length_before) {
				break false;
			}
			// A merge may join a branch abandoned here, so the snapshot is refolded from the whole ancestry.
			if delta.all_parents().count() > 1 {
				break false;
			}
			chain.push(delta.clone());
			current = delta.parent;
		};

		self.document.head = head;
		if extends {
			for delta in chain.into_iter().rev() {
				self.document.apply_retired_op_idempotent(delta.kind, delta.timestamp)?;
			}
		} else {
			self.document.retired_snapshot = self.snapshot_from_history()?;
			self.document.rebuild_working();
			self.runtime_base = None;
		}
		if !self.document.history.extends_canonically(length_before) {
			self.document.history.canonical_sort();
		}
		self.document.redo_stack.clear();
		if let Some(head) = head {
			self.publish_up_to(head);
		}
		Ok(head.map_or(MergeOutcome::NoOp, MergeOutcome::FastForward))
	}

	/// Integrates another peer's retired deltas, in causal order: fast-forwards when they extend `head`, otherwise
	/// joins `head` and the incoming tips with a [`RegistryDelta::Merge`].
	pub fn merge(&mut self, incoming: impl IntoIterator<Item = Delta>) -> Result<MergeOutcome, CrdtError> {
		let length_before = self.document.history.len();
		let head_before = self.document.head;

		// Applied to both registries, since working is the snapshot plus the hot log.
		let mut absorbed_ids = HashSet::new();
		for delta in incoming {
			if self.document.history.contains(delta.id) {
				continue;
			}
			self.document.apply_retired_op_idempotent(delta.kind.clone(), delta.timestamp)?;
			absorbed_ids.insert(delta.id);
			self.document.history.push(delta);
		}
		if absorbed_ids.is_empty() {
			return Ok(MergeOutcome::NoOp);
		}

		let extends = self.document.history.extends_canonically(length_before);
		if !extends {
			self.document.history.canonical_sort();
		}

		let history = &self.document.history;
		let last_before = length_before.checked_sub(1).and_then(|position| history.at(position)).map(|delta| delta.id);
		let parents: Vec<Rev> = if extends && self.document.head == last_before {
			// The chain hangs off `head`, so its end is the only tip.
			vec![history.at(history.len() - 1).expect("the batch is non-empty").id]
		} else {
			let mut candidates: Vec<Rev> = history.tips().into_iter().filter(|tip| absorbed_ids.contains(tip)).collect();
			candidates.extend(self.document.head);
			let is_dominated = |candidate: Rev| candidates.iter().any(|&other| other != candidate && history.is_ancestor(candidate, other));
			candidates.iter().copied().filter(|&candidate| !is_dominated(candidate)).collect()
		};

		let outcome = match parents.as_slice() {
			[tip] => MergeOutcome::FastForward(*tip),
			_ => {
				let timestamp = self.document.clock.tick();
				let merge = Delta::merge(parents, self.document.peer, timestamp);
				let merge_rev = merge.id;
				// Its parents are tips, so `push` keeps the canonical order without a re-sort.
				self.document.history.push(merge);
				MergeOutcome::Merged(merge_rev)
			}
		};
		self.document.head = outcome.head();
		// The line moved past what was undone, and a peer holds everything up to here.
		self.document.redo_stack.clear();
		if let Some(head) = self.document.head {
			self.publish_up_to(head);
		}

		// A merge, or a batch sorted in ahead of the tail, may bring in effects that applying it did not.
		let mut refold = !extends || matches!(outcome, MergeOutcome::Merged(_));
		if !refold && let MergeOutcome::FastForward(tip) = outcome {
			refold = !self.fold_in_skipped(tip, head_before, &absorbed_ids)?;
		}
		if refold {
			self.document.retired_snapshot = self.snapshot_from_history()?;
			self.document.rebuild_working();
			self.runtime_base = None;
		}

		Ok(outcome)
	}

	/// Folds in the deltas between `from` and `tip` that the batch did not bring, such as steps undone here. `false`
	/// when the walk meets a merge or misses `from`.
	fn fold_in_skipped(&mut self, tip: Rev, from: Option<Rev>, absorbed: &HashSet<Rev>) -> Result<bool, CrdtError> {
		let mut skipped = Vec::new();
		let mut current = Some(tip);
		while current != from {
			let Some(delta) = current.and_then(|rev| self.document.history.get(rev)) else { return Ok(false) };
			if matches!(delta.kind, RegistryDelta::Merge { .. }) {
				return Ok(false);
			}
			if !absorbed.contains(&delta.id) {
				skipped.push(delta.clone());
			}
			current = delta.parent;
		}
		for delta in skipped.into_iter().rev() {
			self.document.apply_retired_op_idempotent(delta.kind, delta.timestamp)?;
		}
		Ok(true)
	}

	/// Retire one closed interaction, coarsened, marking its last delta as the interaction's end. Every op is retired,
	/// the ones coarsening drops included. Returns the new revs.
	pub fn retire_interaction(&mut self, interaction: &ClosedInteraction) -> Result<Vec<Rev>, CrdtError> {
		let marker = interaction.ops.last().and_then(|&id| self.document.hot_log.iter().find(|hot_op| hot_op.id() == id));
		let action = marker.and_then(|hot_op| hot_op.attributes.get(crate::attr::delta::ACTION)).cloned();
		let revs = self.retire_hot_ops_with(&interaction.ops, true)?;
		if let Some(&last) = revs.last() {
			self.mark_interaction_end(last);
			if let Some(action) = action {
				self.document.history.annotate(last, crate::attr::delta::ACTION, action.value, action.timestamp);
			}
		}
		Ok(revs)
	}

	/// The hot ops stamped at or before `up_to`, which [`retire`](Self::retire) drains.
	pub fn hot_ops_up_to(&self, up_to: TimeStamp) -> Vec<HotOpId> {
		self.document.hot_log.iter().filter(|hot_op| hot_op.timestamp <= up_to).map(HotOp::id).collect()
	}

	/// Promote the given hot ops into retired deltas in hot-log order, each keeping its authored stamp.
	///
	/// One retired delta per hot op, except a `Meta` op, which commits nothing.
	pub fn retire_hot_ops(&mut self, ids: &[HotOpId]) -> Result<Vec<Rev>, CrdtError> {
		self.retire_hot_ops_with(ids, false)
	}

	fn retire_hot_ops_with(&mut self, ids: &[HotOpId], coarsened: bool) -> Result<Vec<Rev>, CrdtError> {
		let wanted: HashSet<HotOpId> = ids.iter().copied().collect();
		let (drained, kept): (Vec<HotOp>, Vec<HotOp>) = self.document.hot_log.drain(..).partition(|hot_op| wanted.contains(&hot_op.id()));
		self.document.hot_log = kept;
		self.document.resync_hot_timestamps();
		self.document.retired.extend(drained.iter().map(HotOp::id));

		let drained = if coarsened { coarsen(drained) } else { drained };
		let ops = drained
			.into_iter()
			.filter(|hot_op| !matches!(hot_op.op, RegistryDelta::Meta))
			.map(|hot_op| (hot_op.op, Some(hot_op.timestamp)));
		self.commit_ops_authored_at(ops, true)
	}

	/// Promote every hot op stamped at or before `up_to`, whatever its author and whether or not its interaction is closed.
	pub fn retire(&mut self, up_to: TimeStamp) -> Result<Vec<Rev>, CrdtError> {
		let ids = self.hot_ops_up_to(up_to);
		self.retire_hot_ops(&ids)
	}
	/// Mark a retired delta as the end of a user interaction, so the undo cursor treats it as a checkpoint.
	/// Called once per interaction by the editor-facing commit path (not by resource/internal commits).
	pub fn mark_interaction_end(&mut self, rev: Rev) {
		let timestamp = self.document.clock.tick();
		self.document.history.mark_interaction_end(rev, timestamp);
	}

	/// Record the retirer's clock for these deltas. Not part of their revs and never used for ordering.
	pub fn stamp_retired_at(&mut self, revs: &[Rev], wall_ms: u64) {
		for &rev in revs {
			self.document.history.set_retired_at(rev, wall_ms);
		}
	}

	/// Give a minted copy the attributes and retirement time of its original. The interaction end and action move to
	/// `closing` when repairs after the copy now end the interaction.
	fn carry_attributes(&mut self, original: &Delta, copy: Rev, closing: Option<Rev>) {
		use crate::attr::delta::{ACTION, INTERACTION_END};

		for rev in std::iter::once(copy).chain(closing) {
			if let Some(wall_ms) = original.retired_at() {
				self.document.history.set_retired_at(rev, wall_ms);
			}
		}
		for (key, value) in original.attributes.live() {
			let moved = closing.filter(|_| key == INTERACTION_END || key == ACTION);
			self.document.history.annotate(moved.unwrap_or(copy), key, value.value.clone(), value.timestamp);
		}
	}

	/// Each node's network and newest primary input, and each input's newest value, anywhere in history, branches included.
	fn known_inputs(&self) -> crate::repair::KnownInputs {
		let mut networks: HashMap<NodeId, (TimeStamp, NetworkId)> = HashMap::new();
		let mut primary: HashMap<NodeId, (TimeStamp, Option<crate::NodeInput>)> = HashMap::new();
		let mut values: HashMap<(NodeId, u32), (TimeStamp, crate::NodeInput)> = HashMap::new();
		for delta in self.document.history.iter() {
			let whole_list = |slots: &[crate::InputSlot]| -> Vec<(u32, crate::NodeInput)> { slots.iter().enumerate().map(|(index, slot)| (index as u32, slot.input.clone())).collect() };
			// The inputs the delta writes, and whether it writes the whole list, so an empty one ends the primary input
			let (id, written, whole) = match &delta.kind {
				RegistryDelta::AddNode { id, node } | RegistryDelta::RemoveNode { id, snapshot: node } => {
					if networks.get(id).is_none_or(|(newest, _)| *newest < delta.timestamp) {
						networks.insert(*id, (delta.timestamp, node.network));
					}
					(*id, whole_list(&node.inputs), true)
				}
				RegistryDelta::ChangeNodeInput { id, index, new_input } => (*id, vec![(*index, new_input.clone())], false),
				RegistryDelta::SetNodeInputs { id, inputs } => (*id, whole_list(inputs), true),
				_ => continue,
			};
			let newer = |newest: &TimeStamp| *newest < delta.timestamp;

			let first = written.iter().find(|(index, _)| *index == 0).map(|(_, input)| input.clone());
			if (whole || first.is_some()) && primary.get(&id).is_none_or(|(newest, _)| newer(newest)) {
				primary.insert(id, (delta.timestamp, first));
			}
			for (index, input) in written {
				if !matches!(input, crate::NodeInput::Node { .. }) && values.get(&(id, index)).is_none_or(|(newest, _)| newer(newest)) {
					values.insert((id, index), (delta.timestamp, input));
				}
			}
		}

		crate::repair::KnownInputs {
			primary: primary.into_iter().filter_map(|(id, (_, input))| Some((id, (networks.get(&id)?.1, input?)))).collect(),
			values: values.into_iter().map(|(slot, (_, input))| (slot, input)).collect(),
		}
	}

	/// Commit repair ops on top of the line, authored by whoever made the interaction they finish.
	fn commit_repairs(&mut self, ops: Vec<RegistryDelta>, author: PeerId) -> Result<Vec<Rev>, CrdtError> {
		let mut revs = Vec::with_capacity(ops.len());
		for op in ops {
			let reverse = crate::prior::capture(&self.document.retired_snapshot, &op);
			let delta = Delta::new(self.document.head, author, self.document.clock.tick(), op, reverse);
			self.document.apply_op_with(RegistryTarget::Retired, delta.kind.clone(), delta.timestamp, ApplyMode::Strict)?;
			self.document.head = Some(delta.id);
			revs.push(delta.id);
			self.document.history.push(delta);
		}
		Ok(revs)
	}

	/// Low-level: set a local annotation attribute (e.g. a commit message) on a retired delta in place.
	/// Excluded from the delta's content-addressed `Rev`, so identity is unchanged. Returns whether the
	/// delta was found. The `Gsd` layer re-persists the affected history frame after calling this.
	pub fn annotate_delta(&mut self, rev: Rev, key: &str, value: Value) -> bool {
		let timestamp = self.document.clock.tick();
		self.document.history.annotate(rev, key, value, timestamp)
	}

	/// Whether the interaction at `head` undoes silently: this user's own, no merge, nothing a peer holds. The document's
	/// first interaction is not undoable, as opening a document starts with an empty undo history.
	pub fn can_undo(&self) -> bool {
		self.document.head.is_some_and(|head| self.interaction_start_parent(head, true).is_some())
	}

	/// Where the cursor rests once the interaction ending at `end` is undone: the previous interaction's end, a merge, or
	/// another user's delta. `None` for a merge, the first interaction, and for a `silent` undo of another's or a published one.
	fn interaction_start_parent(&self, end: Rev, silent: bool) -> Option<Rev> {
		let history = &self.document.history;
		let mut current = history.get(end)?;
		let user = self.user_of(current.author);
		if matches!(current.kind, RegistryDelta::Merge { .. }) || (silent && user != Some(self.document.user)) {
			return None;
		}
		let boundary = |delta: &Delta| delta.is_interaction_end() || matches!(delta.kind, RegistryDelta::Merge { .. }) || self.user_of(delta.author) != user;
		loop {
			if silent && self.document.last_broadcast_rev == Some(current.id) {
				return None;
			}
			let parent = history.get(current.parent?)?;
			if boundary(parent) {
				return Some(parent.id);
			}
			current = parent;
		}
	}

	/// Forget the latest undone interaction, so redo can't bring it back.
	pub fn forget_latest_undo(&mut self) -> Option<Rev> {
		self.document.redo_stack.pop()
	}

	pub fn can_redo(&self) -> bool {
		!self.document.redo_stack.is_empty()
	}

	/// Silent-zone undo of one interaction: put back what its deltas overwrote, newest first, until `head` rests where it
	/// began (see [`can_undo`](Self::can_undo)). Its `head` rev goes on the redo stack; the DAG is not rewritten.
	pub fn undo(&mut self) -> Result<Rev, CrdtError> {
		let checkpoint = self.document.head.ok_or(CrdtError::NothingToUndo)?;
		let base = self.interaction_start_parent(checkpoint, true).ok_or(CrdtError::NothingToUndo)?;
		self.runtime_base = None;

		while let Some(rev) = self.document.head.filter(|&rev| rev != base) {
			let delta = self.document.history.get(rev).ok_or(CrdtError::NotFoundInHistory(rev))?.clone();
			self.document.revert_delta(&delta);
			self.document.head = delta.parent;
		}

		// With ops hot, working is the rewound snapshot plus them.
		if !self.document.hot_log.is_empty() {
			self.document.rebuild_working();
		}
		self.document.redo_stack.push(checkpoint);
		Ok(checkpoint)
	}

	/// Redo the most-recently-undone interaction: re-apply every delta from the current `head` forward to
	/// (and including) the checkpoint rev, advancing `head` to it. Collects the forward span by walking
	/// parents back from the checkpoint to `head` (the chain is linear in the silent solo zone).
	pub fn redo(&mut self) -> Result<Rev, CrdtError> {
		let checkpoint = self.document.redo_stack.pop().ok_or(CrdtError::NothingToRedo)?;
		self.runtime_base = None;

		let mut forward = Vec::new();
		let mut cursor = Some(checkpoint);
		while cursor != self.document.head {
			let Some(rev) = cursor else { break };
			let delta = self.document.history.get(rev).ok_or(CrdtError::NotFoundInHistory(rev))?.clone();
			cursor = delta.parent;
			forward.push(delta);
		}

		// The snapshot is the fold up to `head`, so applying the deltas as retirement did folds them in again.
		let hot = !self.document.hot_log.is_empty();
		for delta in forward.into_iter().rev() {
			self.document.apply_op_with(RegistryTarget::Retired, delta.kind.clone(), delta.timestamp, ApplyMode::Idempotent)?;
			if !hot {
				self.document.apply_op_with(RegistryTarget::Working, delta.kind, delta.timestamp, ApplyMode::Idempotent)?;
			}
		}
		if hot {
			self.document.rebuild_working();
		}
		self.document.head = Some(checkpoint);

		Ok(checkpoint)
	}

	/// Build a synthetic linear history whose replay reproduces `registry`. Each op gets a
	/// freshly-ticked clock timestamp and chains to the previous op's `Rev`.
	pub fn bootstrap_from_registry(peer: PeerId, user: UserId, registry: Registry) -> Result<Self, CrdtError> {
		let ops = crate::delta::compute_deltas(&Registry::default(), &registry);
		let mut session = Self::with_identity(peer, user);
		let revs = session.commit_ops(ops, false)?;

		// All of it is one step that undo can land on, with the first edit after it undoable as its own
		if let Some(last) = revs.last() {
			session.mark_interaction_end(*last);
		}

		// No hot ops on this path, so the working registry must mirror the freshly-built snapshot.
		session.document.working_registry = session.document.retired_snapshot.clone();
		Ok(session)
	}

	/// Retired deltas in append order, which is a valid replay order (parents before children).
	pub fn history(&self) -> impl Iterator<Item = &Delta> + '_ {
		self.document.history.iter()
	}

	/// A sample of `head`'s ancestry, for a peer to work out what this session lacks.
	pub fn known_revs(&self) -> Vec<Rev> {
		self.document.head.map(|head| self.document.history.sample_chain(head)).unwrap_or_default()
	}

	/// The deltas on `head`'s ancestry not reachable from `known`. Abandoned branches stay local, since merging one
	/// would bring an undone step back. The head counts as published from then on.
	pub fn deltas_unknown_to(&mut self, known: impl IntoIterator<Item = Rev>) -> Vec<Delta> {
		let reachable = self.document.history.ancestors(self.document.head);
		let deltas: Vec<Delta> = self
			.document
			.history
			.deltas_unknown_to(known)
			.into_iter()
			.filter(|delta| reachable.contains(&delta.id))
			.cloned()
			.collect();
		if let Some(head) = self.document.head.filter(|_| !deltas.is_empty()) {
			self.publish_up_to(head);
		}
		deltas
	}

	/// The retired delta for `rev`, or `None` if it isn't in history. O(1) lookup, for callers that
	/// already hold the revs they want (e.g. persisting a freshly-retired batch) and don't need a scan.
	pub fn delta(&self, rev: Rev) -> Option<&Delta> {
		self.document.history.get(rev)
	}

	/// Verify the retired history loaded from an untrusted source: content-addressed ids match their
	/// recomputed hashes, and the deltas are topologically ordered. See [`History::verify`].
	pub fn verify_history(&self) -> Result<(), CrdtError> {
		self.document.history.verify()
	}

	/// Every resource hash referenced by the current registry, the hot log, or anywhere in history. Undo removes a
	/// interaction's `AddResource` from the working registry, so a redoable (or re-undoable) interaction's
	/// resources no longer appear in `registry().resources` even though redo still needs them. Resource GC
	/// must keep this whole set alive, not just the current head's, or undo then redo loses declaration
	/// bytes. Walks current resources plus each delta's `AddResource`/`RemoveResource` snapshot and `SetResourceHash`.
	pub fn all_referenced_resource_hashes(&self) -> HashSet<ResourceHash> {
		let mut hashes: HashSet<ResourceHash> = self.document.working_registry.resources.values().filter_map(|entry| entry.hash).collect();
		hashes.extend(self.document.history.resource_hashes());
		hashes.extend(self.document.hot_log.iter().filter_map(|hot_op| hot_op.op.resource_hash()));
		hashes
	}

	/// Every blob that the registry, its tombstones, the history or the hot log names.
	pub fn all_blob_hashes(&self) -> HashSet<BlobHash> {
		self.blob_hashes().collect()
	}

	/// Whether the registry, its tombstones, the history or the hot log names `hash`.
	pub fn names_blob(&self, hash: BlobHash) -> bool {
		self.blob_hashes().any(|named| named == hash)
	}

	fn blob_hashes(&self) -> impl Iterator<Item = BlobHash> + '_ {
		let history = self.document.history.blob_hashes().iter().copied();
		let hot_log = self.document.hot_log.iter().flat_map(|hot_op| hot_op.op.blob_hashes());
		self.document.working_registry.blob_hashes().chain(history).chain(hot_log)
	}

	/// The blobs that history names, its priors included.
	pub fn retired_blob_hashes(&self) -> &HashSet<BlobHash> {
		self.document.history.blob_hashes()
	}

	/// The blobs that hot ops or the ops this peer took back name.
	pub fn unretired_blob_hashes(&self) -> HashSet<BlobHash> {
		let hot_log = self.document.hot_log.iter().flat_map(|hot_op| hot_op.op.blob_hashes());
		let taken_back = self.taken_back_resources.iter().map(|&hash| BlobHash(hash));
		hot_log.chain(taken_back).collect()
	}

	/// Every referenced resource hash plus what the ops this peer took back named. Garbage collection must keep these.
	pub fn resource_gc_roots(&self) -> HashSet<ResourceHash> {
		let mut roots = self.all_referenced_resource_hashes();
		roots.extend(&self.taken_back_resources);
		roots
	}

	/// Every proto-node declaration resource referenced by the current registry or anywhere in history,
	/// with its content hash, or `None` where the hash never resolved.
	pub fn all_declaration_resources(&self) -> HashMap<ResourceId, Option<ResourceHash>> {
		let registry = &self.document.working_registry;

		let mut hashes: HashMap<ResourceId, ResourceHash> = registry.resources.iter().filter_map(|(id, entry)| Some((*id, entry.hash?))).collect();
		for delta in self.document.history.iter() {
			match &delta.kind {
				RegistryDelta::AddResource { id, entry } => hashes.extend(entry.hash.map(|hash| (*id, hash))),
				RegistryDelta::RemoveResource { id, snapshot } => hashes.extend(snapshot.hash.map(|hash| (*id, hash))),
				RegistryDelta::SetResourceHash { id, hash: Some(hash) } => {
					hashes.insert(*id, *hash);
				}
				_ => {}
			}
		}

		let current = registry.node_instances.values().map(|node| node.implementation());
		let historic = self.document.history.iter().filter_map(|delta| match &delta.kind {
			RegistryDelta::AddNode { node, .. } => Some(node.implementation()),
			RegistryDelta::RemoveNode { snapshot, .. } => Some(snapshot.implementation()),
			RegistryDelta::SetNodeImplementation { implementation, .. } => Some(implementation),
			_ => None,
		});

		current
			.chain(historic)
			.filter_map(|implementation| match implementation {
				Implementation::ProtoNode(id) => Some(*id),
				Implementation::Network(_) => None,
			})
			.map(|id| (id, hashes.get(&id).copied()))
			.collect()
	}

	pub fn hot_log(&self) -> &[HotOp] {
		&self.document.hot_log
	}

	pub fn head_rev(&self) -> Option<Rev> {
		self.document.head
	}

	/// The latest retired commit broadcast to at least one peer. Commits after it are silently
	/// rewritable; commits at or before it are published. `None` until broadcast transport lands.
	pub fn last_broadcast_rev(&self) -> Option<Rev> {
		self.document.last_broadcast_rev
	}

	/// Advance the published frontier to `rev` as commits are broadcast. The frontier is monotonic, so
	/// this only moves it forward (never back to `None`). Set by the (future) broadcast transport;
	/// persisted in `session.json` so the silent/published boundary survives a reopen.
	pub fn publish_up_to(&mut self, rev: Rev) {
		self.document.last_broadcast_rev = Some(rev);
	}

	/// Test-only: every retired delta, cloned, for feeding one session's branch into another's `merge`.
	#[cfg(test)]
	pub(crate) fn cloned_deltas(&self) -> Vec<Delta> {
		self.document.history.iter().cloned().collect()
	}

	/// Test-only: commit a single op as a retired delta on the local chain, returning the result so a
	/// test can observe a failure (e.g. `NotFoundInHistory`).
	#[cfg(test)]
	pub(crate) fn commit_op_for_test(&mut self, op: RegistryDelta) -> Result<(), CrdtError> {
		self.commit_ops(std::iter::once(op), false).map(|_| ())
	}

	pub fn redo_stack(&self) -> &[Rev] {
		&self.document.redo_stack
	}

	pub fn next_node_counter(&self) -> u64 {
		self.document.next_node_counter
	}

	/// The last hot op sequence this peer authored, carried across a reload so none is spent twice.
	pub fn last_hot_sequence(&self) -> HotSequence {
		self.document.last_hot_sequence
	}

	/// The Lamport counter, persisted so a reopen never mints a spent stamp, even one nothing carries any more.
	pub fn clock_counter(&self) -> u64 {
		self.document.clock.counter
	}

	/// Continue the Lamport clock after a load. Raises only, like observing an op.
	pub fn restore_clock_counter(&mut self, counter: u64) {
		self.document.clock.counter = self.document.clock.counter.max(counter);
	}

	/// Raise the node counter to a persisted value, so new node IDs can't repeat ones the document already holds.
	pub fn restore_next_node_counter(&mut self, counter: u64) {
		self.document.next_node_counter = self.document.next_node_counter.max(counter);
	}

	/// Restore the hot op sequence after a load. Raises only, as replaying the hot log may already have.
	pub fn restore_hot_sequence(&mut self, sequence: HotSequence) {
		self.document.last_hot_sequence = self.document.last_hot_sequence.max(sequence);
	}

	/// What the ops this peer took back named. See [`resource_gc_roots`](Self::resource_gc_roots).
	pub fn taken_back_resources(&self) -> &HashSet<ResourceHash> {
		&self.taken_back_resources
	}

	/// Restore [`taken_back_resources`](Self::taken_back_resources) into a session that replaced this one.
	pub fn restore_taken_back_resources(&mut self, hashes: HashSet<ResourceHash>) {
		self.taken_back_resources.extend(hashes);
	}
}

/// Errors from `Session::commit_from_runtime`.
#[cfg(any(feature = "conversion", test))]
#[derive(Debug, thiserror::Error)]
pub enum CommitError {
	#[error("Failed to convert runtime network: {0}")]
	Conversion(#[from] from_runtime::ConversionError),
	#[error("Failed to apply commit: {0}")]
	Crdt(#[from] CrdtError),
}

#[cfg(any(feature = "conversion", test))]
impl Default for Session {
	fn default() -> Self {
		Self::new()
	}
}

impl HotOp {
	pub fn ends_interaction(&self) -> bool {
		self.attributes.get_or(crate::attr::delta::INTERACTION_END, false)
	}

	/// Identifies the op in the retired marks, which track a contiguous prefix per author.
	pub fn id(&self) -> HotOpId {
		HotOpId {
			peer: self.timestamp.peer,
			sequence: self.sequence,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedInteraction {
	pub author: PeerId,
	/// In the author's order, the marker last.
	pub ops: Vec<HotOpId>,
	/// The marker's stamp.
	pub closed_at: TimeStamp,
	/// No gap in the author's sequence since its retired frontier.
	pub contiguous: bool,
}

impl HotSequence {
	/// Before this author has written anything, covering no op.
	pub const NONE: Self = Self(0);

	/// The position after this one, for adjacency. Saturates: a run ending at the last position has no successor.
	pub fn next(self) -> Self {
		Self(self.0.saturating_add(1))
	}
}

/// Sort and coalesce runs, joining any that touch or abut.
fn coalesce(runs: &mut Vec<(HotSequence, HotSequence)>) {
	runs.sort_unstable();
	runs.dedup_by(|(start, end), (_, last_end)| {
		let joins = *start <= last_end.next();
		if joins {
			*last_end = (*last_end).max(*end);
		}
		joins
	});
}

impl RetiredMarks {
	pub fn is_empty(&self) -> bool {
		self.retired_up_to.is_empty() && self.retired_runs.is_empty()
	}

	/// Whether this hot op is retired or taken back.
	pub fn covers(&self, id: HotOpId) -> bool {
		self.retired_up_to.get(&id.peer).is_some_and(|&through| id.sequence <= through)
			|| self
				.retired_runs
				.get(&id.peer)
				.is_some_and(|runs| runs.iter().any(|&(start, end)| (start..=end).contains(&id.sequence)))
	}

	/// Take on `remote`'s coverage as well as this one's.
	pub(crate) fn absorb(&mut self, remote: &Self) {
		for (&peer, &remote_through) in &remote.retired_up_to {
			let through = self.retired_up_to.entry(peer).or_default();
			*through = (*through).max(remote_through);
		}
		for (&peer, runs) in &remote.retired_runs {
			self.retired_runs.entry(peer).or_default().extend(runs.iter().copied());
		}
		for (&peer, runs) in &remote.taken_back {
			let taken_back = self.taken_back.entry(peer).or_default();
			taken_back.extend(runs.iter().copied());
			coalesce(taken_back);
		}
		self.compact();
	}

	pub(crate) fn take_back(&mut self, ids: &[HotOpId]) {
		for id in ids {
			let runs = self.taken_back.entry(id.peer).or_default();
			runs.push((id.sequence, id.sequence));
			coalesce(runs);
		}
		self.extend(ids.iter().copied());
	}

	/// Whether `peer` took back every op it authored after `after`, through `through`.
	pub(crate) fn took_back_all(&self, peer: PeerId, after: HotSequence, through: HotSequence) -> bool {
		after >= through || self.taken_back.get(&peer).is_some_and(|runs| runs.iter().any(|&(start, end)| start <= after.next() && through <= end))
	}

	/// Record newly retired ops.
	pub fn extend(&mut self, retired: impl IntoIterator<Item = HotOpId>) {
		for id in retired {
			self.retired_runs.entry(id.peer).or_default().push((id.sequence, id.sequence));
		}
		self.compact();
	}

	/// Fold runs that continue their author's prefix into `retired_up_to`, leaving only those past a gap.
	fn compact(&mut self) {
		for (&peer, runs) in &mut self.retired_runs {
			coalesce(runs);
			let mut through = self.retired_up_to.get(&peer).copied().unwrap_or(HotSequence::NONE);
			let joined = runs.iter().take_while(|&&(start, end)| {
				let joins = start <= through.next();
				if joins {
					through = through.max(end);
				}
				joins
			});
			let joined = joined.count();
			runs.drain(..joined);
			if through != HotSequence::NONE {
				self.retired_up_to.insert(peer, through);
			}
		}
		self.retired_runs.retain(|_, runs| !runs.is_empty());
	}
}

#[derive(Debug, thiserror::Error)]
pub enum CrdtError {
	#[error("This peer has authored every hot op sequence there is")]
	SequencesExhausted,
	#[error("Target node {0} does not exist")]
	TargetNodeDoesNotExist(NodeId),
	#[error("Network {0} does not exist")]
	NetworkDoesNotExist(NetworkId),
	#[error("Variable {0} does not exist")]
	VariableDoesNotExist(VariableId),
	#[error("Variable palette {0} does not exist")]
	VariablePaletteDoesNotExist(PaletteId),
	#[error("Input index {0} out of bounds")]
	InputIndexOutOfBounds(usize),
	#[error("Export slot index {0} out of bounds")]
	ExportSlotOutOfBounds(u32),
	#[error("Delta {0} not found in history")]
	NotFoundInHistory(Rev),
	#[error("Nothing to undo")]
	NothingToUndo,
	#[error("Nothing to redo")]
	NothingToRedo,
	#[error("Interaction {0} cannot be dropped: it is the first or spans a merge")]
	NotUndoable(Rev),
	#[error("Cursor is at {found:?}, the move expected {expected:?}")]
	CursorMismatch { expected: Option<Rev>, found: Option<Rev> },
	#[error("Head move copies do not chain from its base to its head")]
	MalformedHeadMove,
	#[error("Node {0} already exists")]
	NodeAlreadyExists(NodeId),
	#[error("Network {0} already exists")]
	NetworkAlreadyExists(NetworkId),
	#[error("Delta stored under {stored} hashes to {expected}")]
	RevMismatch { stored: Rev, expected: Rev },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HeadMove {
	pub from: Option<Rev>,
	pub head: Option<Rev>,
	/// Steps minted again on top of the line's new end.
	pub copies: Vec<Delta>,
}

/// How [`Session::merge`] or [`Session::follow`] moved the head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
	NoOp,
	FastForward(Rev),
	Merged(Rev),
}

impl MergeOutcome {
	/// `None` when nothing changed.
	pub fn head(self) -> Option<Rev> {
		match self {
			Self::NoOp => None,
			Self::FastForward(rev) | Self::Merged(rev) => Some(rev),
		}
	}
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum FieldKey {
	NodeInput(NodeId, u32),
	NodeInputAttribute(NodeId, u32, String),
	NodeAttribute(NodeId, String),
	NodeImplementation(NodeId),
	NodeInputs(NodeId),
	NetworkExport(NetworkId, u32),
	NetworkAttribute(NetworkId, String),
	ResourceHash(ResourceId),
	Source(ResourceId, crate::SourceKey),
	DocumentAttribute(String),
	VariableValue(VariableId),
	VariableAttribute(VariableId, String),
	PaletteAttribute(PaletteId, String),
}

/// The field a write lands on, `None` for an op that is not a plain field write.
fn field_of(op: &RegistryDelta) -> Option<FieldKey> {
	Some(match op {
		RegistryDelta::ChangeNodeInput { id, index, .. } => FieldKey::NodeInput(*id, *index),
		RegistryDelta::ChangeNodeInputAttribute { id, index, delta } => FieldKey::NodeInputAttribute(*id, *index, delta.key.clone()),
		RegistryDelta::ChangeNodeAttribute { id, delta } => FieldKey::NodeAttribute(*id, delta.key.clone()),
		RegistryDelta::SetNodeImplementation { id, .. } => FieldKey::NodeImplementation(*id),
		RegistryDelta::SetNodeInputs { id, .. } => FieldKey::NodeInputs(*id),
		RegistryDelta::SetNetworkExport { id, index, .. } => FieldKey::NetworkExport(*id, *index),
		RegistryDelta::ChangeNetworkAttribute { id, delta } => FieldKey::NetworkAttribute(*id, delta.key.clone()),
		RegistryDelta::SetResourceHash { id, .. } => FieldKey::ResourceHash(*id),
		RegistryDelta::AddSource { id, key, .. } | RegistryDelta::RemoveSource { id, key } => FieldKey::Source(*id, *key),
		RegistryDelta::ChangeDocumentAttribute { delta } => FieldKey::DocumentAttribute(delta.key.clone()),
		RegistryDelta::SetVariableValue { id, .. } => FieldKey::VariableValue(*id),
		RegistryDelta::ChangeVariableAttribute { id, delta } => FieldKey::VariableAttribute(*id, delta.key.clone()),
		RegistryDelta::ChangeVariablePaletteAttribute { id, delta } => FieldKey::PaletteAttribute(*id, delta.key.clone()),
		_ => return None,
	})
}

/// The nodes or networks a write refers to beyond its own field. A reference is evidence the target exists at the
/// write's stamp, so a write that carries one only drops when the write superseding it carries the same.
fn references_of(op: &RegistryDelta) -> Vec<u64> {
	let of_input = |input: &crate::NodeInput| match input {
		crate::NodeInput::Node { id, .. } => Some(id.0),
		_ => None,
	};
	match op {
		RegistryDelta::ChangeNodeInput { new_input, .. } => of_input(new_input).into_iter().collect(),
		RegistryDelta::SetNodeInputs { inputs, .. } => inputs.iter().filter_map(|slot| of_input(&slot.input)).collect(),
		RegistryDelta::SetNetworkExport { export, .. } => export.as_ref().and_then(of_input).into_iter().collect(),
		RegistryDelta::SetNodeImplementation {
			implementation: Implementation::Network(network),
			..
		} => vec![network.0],
		_ => Vec::new(),
	}
}

/// Coarsens one interaction's ops. A field write that a later write in it supersedes has no effect on the fold and
/// is dropped, unless it refers to something the later write does not. A whole-list input write supersedes every
/// earlier input write on its node. Structural ops stay.
pub fn coarsen<T: Borrow<HotOp>>(mut ops: Vec<T>) -> Vec<T> {
	// The author's order. The hot log holds arrival order, which a re-announcement after a lapsed link scrambles.
	ops.sort_by_key(|hot_op| hot_op.borrow().timestamp);
	let mut keep = vec![true; ops.len()];
	let mut latest: HashMap<FieldKey, usize> = HashMap::new();
	for (index, hot_op) in ops.iter().enumerate() {
		let op = &hot_op.borrow().op;
		let Some(field) = field_of(op) else { continue };
		let references = references_of(op);
		let supersedes = |earlier: &T| references_of(&earlier.borrow().op).iter().all(|reference| references.contains(reference));

		if let FieldKey::NodeInputs(id) = field {
			latest.retain(|key, &mut earlier| {
				let same_node = matches!(key, FieldKey::NodeInput(node, _) | FieldKey::NodeInputAttribute(node, _, _) | FieldKey::NodeInputs(node) if *node == id);
				let superseded = same_node && supersedes(&ops[earlier]);
				keep[earlier] &= !superseded;
				!superseded
			});
		} else if let Some(&earlier) = latest.get(&field)
			&& supersedes(&ops[earlier])
		{
			keep[earlier] = false;
		}
		latest.insert(field, index);
	}
	ops.into_iter().zip(keep).filter_map(|(hot_op, keep)| keep.then_some(hot_op)).collect()
}

#[derive(Clone, Debug)]
pub struct Retraction {
	/// The ids every peer drops.
	pub ids: Vec<HotOpId>,
	pub touched: Touched,
	/// The ops, marker aside, for a redo to stage afresh.
	pub ops: Vec<RegistryDelta>,
}
