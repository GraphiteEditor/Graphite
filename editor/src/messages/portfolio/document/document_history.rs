use std::collections::VecDeque;
use std::collections::{BTreeMap, HashSet};

use document_graph_storage::{Declarations, Value};
use graph_craft::application_io::resource::{ResourceHash, ResourceId, ResourceRegistry, ResourceStorage};

use super::utility_types::network_interface::NodeNetworkInterface;
use super::utility_types::network_interface::editor_delta::{EditorDelta, StagingError, construct_batch};
use super::utility_types::network_interface::storage_metadata::{StorageMetadataView, build_interface_from_storage, collect_network_view_settings};
use crate::messages::portfolio::history::utility_types::LineChange;

/// Per-document undo/redo state, kept in the `Gsd` working copy.
///
/// Not serialized: a clone shares the working-copy container by `Arc`, so it keeps reading the live working copy.
#[derive(derivative::Derivative)]
#[derivative(Clone, Debug, Default)]
pub struct DocumentHistory {
	/// The `Gsd` working copy: owns the CRDT `Session` and mirrors edits to disk. `None` until the mount
	/// future built by `load_document` resolves.
	#[derivative(Debug = "ignore")]
	storage: Option<document_format::GsdV1>,
	/// Decoded proto-node declarations for every registry state the cursor can reach, filled at mount
	/// and extended on each staging, so a cursor rebuild never touches the byte store.
	#[derivative(Debug = "ignore")]
	declarations: Declarations,
	/// Whether the next commit must convert the whole document rather than stage what the store recorded.
	///
	/// True when the working copy holds no baseline for a batch to apply to, and whenever the runtime has
	/// moved without recording it (an upgrade on open), since the recorded batch would then describe only
	/// part of the distance between the two.
	needs_whole_document_stage: bool,
	/// How storage undid each step that redo can bring back, latest last.
	undo_notes: VecDeque<UndoNote>,
	/// The History panel's head moves, newest last, for undo to take back.
	line_undo: Vec<LineMove>,
	/// How many steps have been made, which only grows, for telling how many to take back to get to where something began.
	steps_made: usize,
	/// Whether the step under way has changed anything, which is when it counts as one.
	is_step_made: bool,
}

#[derive(Clone, Copy, Debug)]
struct LineMove {
	from: document_graph_storage::Rev,
	to: document_graph_storage::Rev,
}

#[derive(Clone, Debug)]
enum UndoNote {
	/// The step was hot and got taken back.
	Retracted(Vec<document_graph_storage::RegistryDelta>),
	/// The step had retired and was dropped from the shared line.
	Dropped(document_graph_storage::Rev),
	/// The storage cursor moved back over the step.
	Cursor,
	/// A History panel change was taken back.
	LineMove(LineMove),
}

impl DocumentHistory {
	/// Forget the steps redo could bring back.
	pub fn clear_redo(&mut self) {
		self.undo_notes.clear();
	}

	/// Whether there's a step to undo, found the way [`undo`](Self::undo) finds one.
	pub fn can_undo(&self, in_session: bool) -> bool {
		let Some(storage) = self.storage.as_ref() else { return false };

		// This peer's edits still hot are taken back, and otherwise a History panel change or a retired step is undone
		if self.has_hot_edits() || self.latest_line_move().is_some() {
			return true;
		}
		if in_session {
			storage.can_change_line() && storage.session().latest_own_interaction().is_some()
		} else {
			storage.can_undo()
		}
	}

	/// Whether there's an undone step to redo, found the way [`redo`](Self::redo) finds one.
	pub fn can_redo(&self) -> bool {
		match self.undo_notes.back() {
			// Hot edits retire before the cursor moves, which leaves storage nothing to redo
			Some(UndoNote::Cursor) => self.storage.as_ref().is_some_and(|storage| storage.can_redo()) && !self.has_hot_edits(),
			Some(_) => true,
			None => false,
		}
	}

	/// Whether this peer has edits that haven't retired into history yet.
	fn has_hot_edits(&self) -> bool {
		let Some(session) = self.storage.as_ref().map(|storage| storage.session()) else { return false };

		session
			.hot_log()
			.iter()
			.any(|hot_op| hot_op.timestamp.peer == session.peer() && !matches!(hot_op.op, document_graph_storage::RegistryDelta::Meta))
	}

	// ===== Gsd working-copy cursor =====

	/// The `Gsd` working copy, `None` until the mount future resolves.
	pub fn storage(&self) -> Option<&document_format::GsdV1> {
		self.storage.as_ref()
	}

	/// Mutable access to the `Gsd` working copy.
	pub fn storage_mut(&mut self) -> Option<&mut document_format::GsdV1> {
		self.storage.as_mut()
	}

	pub fn declarations(&self) -> &Declarations {
		&self.declarations
	}

	/// Attach the `Gsd` working copy once the mount future resolves, with the declarations it references.
	pub fn set_storage(&mut self, storage: document_format::GsdV1, declarations: Declarations) {
		self.needs_whole_document_stage |= storage.registry().node_instances.is_empty();
		self.storage = Some(storage);
		self.declarations = declarations;
	}

	/// Marks the working copy as needing a whole-document stage on its next commit, for a change to the
	/// runtime that went unrecorded and so cannot be described by the recorded batch.
	pub fn require_whole_document_stage(&mut self) {
		self.needs_whole_document_stage = true;
	}

	pub fn steps_made(&self) -> usize {
		self.steps_made
	}

	pub fn end_storage_interaction(&mut self) {
		self.is_step_made = false;
		let Some(storage) = self.storage.as_mut() else { return };
		if let Err(error) = storage.end_interaction() {
			log::error!("Closing the storage interaction failed: {error}");
		}
	}

	/// Undoes the latest step in storage, so it can be redone. Returns whether a step was undone.
	pub fn undo(&mut self, in_session: bool) -> bool {
		let Some(note) = self.undo_step(in_session) else { return false };

		self.undo_notes.push_back(note);
		if self.undo_notes.len() > crate::consts::MAX_UNDO_HISTORY_LEN {
			self.undo_notes.pop_front();
		}
		true
	}

	/// Undoes the latest step in storage without a way to redo it. Returns whether a step was undone.
	pub fn discard_step(&mut self, in_session: bool) -> bool {
		let Some(note) = self.undo_step(in_session) else { return false };

		if matches!(note, UndoNote::Cursor)
			&& let Some(storage) = self.storage.as_mut()
			&& let Err(error) = storage.forget_latest_undo()
		{
			log::error!("Forgetting the discarded step failed: {error}");
		}
		true
	}

	/// Takes the latest step back. A hot step is retracted, a retired one is dropped from a session's shared line,
	/// and otherwise the cursor moves back over it.
	fn undo_step(&mut self, in_session: bool) -> Option<UndoNote> {
		// A failed retract may already have taken the step back, so no older step is undone after it
		let retracted = match self.retract_storage_interaction() {
			Ok(retracted) => retracted,
			Err(error) => {
				log::error!("Taking the storage interaction back failed: {error}");
				return None;
			}
		};
		if let Some(ops) = retracted {
			return Some(UndoNote::Retracted(ops));
		}
		if let Some(line_move) = self.undo_line_move() {
			return Some(UndoNote::LineMove(line_move));
		}
		// A session's history is shared, so its cursor never moves
		if in_session {
			return self.undo_retired_step().map(UndoNote::Dropped);
		}
		self.move_cursor(true).then_some(UndoNote::Cursor)
	}

	/// Brings back the latest undone step. Returns whether it was redone.
	pub fn redo(&mut self) -> bool {
		let Some(note) = self.undo_notes.pop_back() else { return false };

		let line_reachable = self.storage.as_ref().is_some_and(|storage| storage.can_change_line());
		let redone = match &note {
			UndoNote::Retracted(ops) => self.restage_ops(ops.clone()),
			UndoNote::Dropped(rev) => line_reachable && self.redo_retired_step(*rev),
			UndoNote::Cursor => self.move_cursor(false),
			UndoNote::LineMove(line_move) => self.redo_line_move(*line_move),
		};
		if !redone {
			self.undo_notes.push_back(note);
		}
		redone
	}

	/// Move the cursor along the retired interaction chain, flushing any open interaction first. Returns whether it moved.
	fn move_cursor(&mut self, undo: bool) -> bool {
		self.retire_storage_interaction();
		let Some(storage) = self.storage.as_mut() else { return false };

		let moved = if undo {
			if !storage.can_undo() {
				return false;
			}
			storage.undo()
		} else {
			if !storage.can_redo() {
				return false;
			}
			storage.redo()
		};
		moved.inspect_err(|error| log::error!("Storage undo/redo cursor move failed: {error}")).is_ok()
	}

	fn retract_storage_interaction(&mut self) -> Result<Option<Vec<document_graph_storage::RegistryDelta>>, document_format::Error> {
		match self.storage.as_mut() {
			Some(storage) => storage.retract_interaction(),
			None => Ok(None),
		}
	}

	fn restage_ops(&mut self, ops: Vec<document_graph_storage::RegistryDelta>) -> bool {
		let Some(storage) = self.storage.as_mut() else { return false };
		storage.restage_ops(ops).inspect_err(|error| log::error!("Staging the redone step failed: {error}")).is_ok()
	}

	fn undo_retired_step(&mut self) -> Option<document_graph_storage::Rev> {
		self.storage.as_mut()?.undo_retired_step().unwrap_or_else(|error| {
			log::error!("Undoing the retired step failed: {error}");
			None
		})
	}

	pub fn resource_gc_roots(&self) -> HashSet<ResourceHash> {
		self.storage.as_ref().map(|storage| storage.resource_gc_roots()).unwrap_or_default()
	}

	pub fn redo_retired_step(&mut self, rev: document_graph_storage::Rev) -> bool {
		let Some(storage) = self.storage.as_mut() else { return false };
		storage.redo_retired_step(rev).inspect_err(|error| log::error!("Redoing the dropped step failed: {error}")).is_ok()
	}

	/// Returns whether storage made the change.
	pub fn change_line(&mut self, rev: document_graph_storage::Rev, change: LineChange) -> bool {
		let Some(storage) = self.storage.as_mut().filter(|storage| storage.can_change_line()) else {
			return false;
		};
		let from = storage.session().head_rev();
		let result = match change {
			LineChange::MoveHead => storage.move_head(rev),
			LineChange::Remove => storage.drop_step(rev),
			LineChange::Restore => storage.redo_retired_step(rev),
		};
		if result.inspect_err(|error| log::error!("Changing the history line with {change:?} failed: {error}")).is_err() {
			return false;
		}
		// A guest's change is made by the host, so its head has not moved yet
		if let (Some(from), Some(to)) = (from, storage.session().head_rev())
			&& from != to
		{
			self.line_undo.push(LineMove { from, to });
			self.line_undo.drain(..self.line_undo.len().saturating_sub(crate::consts::MAX_UNDO_HISTORY_LEN));
		}
		true
	}

	/// The newest History panel change, if the head is still where that change left it.
	fn latest_line_move(&self) -> Option<LineMove> {
		let storage = self.storage.as_ref().filter(|storage| storage.can_change_line())?;
		let line_move = *self.line_undo.last()?;

		(storage.session().head_rev() == Some(line_move.to)).then_some(line_move)
	}

	/// Moves the head back over the newest History panel change, if the head is still where that change left it.
	fn undo_line_move(&mut self) -> Option<LineMove> {
		let line_move = self.latest_line_move()?;
		let storage = self.storage.as_mut()?;
		if let Err(error) = storage.move_head(line_move.from) {
			log::error!("Taking the History panel change back failed: {error}");
			return None;
		}

		self.line_undo.pop();
		self.forget_unreachable_cursor_notes();
		Some(line_move)
	}

	/// Makes a History panel change taken back by [`undo_line_move`](Self::undo_line_move) again. Returns whether the head moved.
	fn redo_line_move(&mut self, line_move: LineMove) -> bool {
		let Some(storage) = self.storage.as_mut().filter(|storage| storage.can_change_line()) else {
			return false;
		};
		if storage.session().head_rev() != Some(line_move.from) {
			return false;
		}
		if let Err(error) = storage.move_head(line_move.to) {
			log::error!("Making the History panel change again failed: {error}");
			return false;
		}

		self.line_undo.push(line_move);
		true
	}

	/// Moving the head clears storage's redo stack, so cursor steps can no longer be redone.
	fn forget_unreachable_cursor_notes(&mut self) {
		self.undo_notes.retain(|note| !matches!(note, UndoNote::Cursor));
	}

	pub fn retire_storage_interaction(&mut self) {
		let Some(storage) = self.storage.as_mut() else { return };
		if let Err(error) = storage.retire_pending_interaction() {
			log::error!("Storage interaction retirement failed: {error}");
		}
	}

	/// Stage a `CommitTransaction` into the `Gsd` working copy: the first commit writes the whole document,
	/// every later one stages the `deltas` the store recorded. No-op while unmounted. Proto-node declaration
	/// bytes go into `byte_store` (the app-global resource cache). The staged hot ops are closed into one
	/// interaction by [`end_storage_interaction`](Self::end_storage_interaction) at undo-step boundaries.
	pub fn stage_snapshot(&mut self, deltas: &[EditorDelta], interface: &NodeNetworkInterface, registry: &ResourceRegistry, view_settings: BTreeMap<String, Value>, byte_store: &dyn ResourceStorage) {
		if !self.stage_graph(deltas, interface, registry, byte_store) {
			return;
		}

		self.persist_view_state(interface, view_settings);
	}

	/// [`stage_snapshot`](Self::stage_snapshot) without the view state. Returns whether the working copy took the batch.
	pub fn stage_graph(&mut self, deltas: &[EditorDelta], interface: &NodeNetworkInterface, registry: &ResourceRegistry, byte_store: &dyn ResourceStorage) -> bool {
		let Some(storage) = self.storage.as_mut() else { return false };
		let staged_before = storage.session().last_hot_sequence();

		let staged = match self.needs_whole_document_stage {
			true => Self::stage_whole_document(storage, interface, registry, byte_store),
			// An autosave with nothing edited since the last commit still persists the view state below.
			false if deltas.is_empty() => Ok(Declarations::new()),
			// The batch is drained by the time it reaches here, so a failed staging would leave the working copy
			// permanently behind. Converting the whole document restages the same edit from whatever the working
			// copy holds, including a batch that failed partway through.
			false => Self::stage_recorded(storage, deltas, registry, byte_store).or_else(|error| {
				match error {
					StagingError::NeedsWholeDocument(_) => log::debug!("{error}"),
					_ => log::error!("Staging recorded deltas failed, falling back to a whole document snapshot: {error}"),
				}
				Self::stage_whole_document(storage, interface, registry, byte_store)
			}),
		};
		if !self.is_step_made && storage.session().last_hot_sequence() != staged_before {
			self.is_step_made = true;
			self.steps_made += 1;
		}
		match staged {
			Ok(declarations) => {
				self.declarations.extend(declarations);
				self.needs_whole_document_stage = false;
				true
			}
			Err(error) => {
				log::error!("Storage snapshot staging failed: {error}");
				false
			}
		}
	}

	/// Converts the whole document and stages the difference from what the working copy holds.
	///
	/// Stages without retiring: a tool drag fires several `CommitTransaction`s but is one legacy undo
	/// step, so the ops accumulate in the hot log and coalesce at the next undo-step boundary.
	fn stage_whole_document(storage: &mut document_format::GsdV1, interface: &NodeNetworkInterface, registry: &ResourceRegistry, byte_store: &dyn ResourceStorage) -> Result<Declarations, String> {
		let metadata_view = StorageMetadataView::new(interface);
		storage
			.stage_runtime_snapshot(interface.document_network(), &metadata_view, registry, byte_store)
			.map_err(|error| error.to_string())
	}

	/// Stages what the store recorded since the last drain.
	///
	/// This and the whole-document conversion produce the same registry for the same edit. They differ in
	/// what they cost and in what they can miss: a conversion sees every change however it was made,
	/// while this sees only what went through the store, so a write that bypasses it is not persisted.
	fn stage_recorded(storage: &mut document_format::GsdV1, deltas: &[EditorDelta], registry: &ResourceRegistry, byte_store: &dyn ResourceStorage) -> Result<Declarations, StagingError> {
		let peer = storage.session().peer();
		let constructed = construct_batch(deltas, storage.registry(), registry, peer)?;

		storage
			.stage_constructed_ops(constructed.ops, &constructed.declarations.bytes, byte_store)
			.map_err(|error| StagingError::Storage(error.to_string()))?;
		Ok(constructed.declarations.decoded)
	}

	/// The parts of a commit that are not the graph: the per-peer and per-network view settings.
	fn persist_view_state(&mut self, interface: &NodeNetworkInterface, view_settings: BTreeMap<String, Value>) {
		let Some(storage) = self.storage.as_mut() else { return };

		let network_view_settings = storage
			.network_ids(interface.document_network(), &StorageMetadataView::new(interface))
			.ok()
			.map(|network_ids| collect_network_view_settings(interface, &network_ids));

		if let Err(error) = storage.set_view_settings(view_settings) {
			log::error!("Persisting view settings failed: {error}");
		}

		if let Some(network_view_settings) = network_view_settings
			&& let Err(error) = storage.set_network_view_settings(network_view_settings)
		{
			log::error!("Persisting per-network view settings failed: {error}");
		}
	}

	/// Build a new interface from the working registry and cached declarations. `None` when it doesn't convert.
	pub fn rebuild_interface(&self) -> Option<NodeNetworkInterface> {
		self.interface_from(self.storage.as_ref()?.registry())
	}

	/// Build an interface showing the document once `rev` was done, as history folds it, along with the registry it was built from. `None` when it doesn't convert.
	pub fn interface_at(&self, rev: document_graph_storage::Rev) -> Option<(NodeNetworkInterface, document_graph_storage::Registry)> {
		let registry = self
			.storage
			.as_ref()?
			.session()
			.registry_at(rev)
			.inspect_err(|error| log::error!("Folding history at {rev:?} failed: {error}"))
			.ok()?;
		Some((self.interface_from(&registry)?, registry))
	}

	fn interface_from(&self, registry: &document_graph_storage::Registry) -> Option<NodeNetworkInterface> {
		let storage = self.storage.as_ref()?;

		registry
			.to_runtime_with_full_metadata(&self.declarations, storage.blobs())
			.map_err(|error| error.to_string())
			.map(|(network, node_entries, network_entries)| build_interface_from_storage(network, node_entries, network_entries))
			.inspect_err(|error| log::error!("Storage interface rebuild failed: {error}"))
			.ok()
	}

	pub fn undecoded_declaration_hashes(&self) -> Vec<ResourceHash> {
		let Some(storage) = self.storage.as_ref() else { return Vec::new() };

		let mut hashes: Vec<ResourceHash> = storage
			.session()
			.all_declaration_resources()
			.into_iter()
			.filter_map(|(id, hash)| hash.filter(|_| !self.declarations.contains_key(&id)))
			.collect();
		hashes.sort_unstable();
		hashes.dedup();
		hashes
	}

	/// Cache a peer's resource as a declaration if one names its hash. Returns false when the bytes don't decode.
	pub fn cache_declaration_bytes(&mut self, hash: ResourceHash, bytes: &[u8]) -> bool {
		let Some(storage) = self.storage.as_ref() else { return true };

		let referencing: Vec<ResourceId> = storage
			.session()
			.all_declaration_resources()
			.into_iter()
			.filter_map(|(id, declaration_hash)| (declaration_hash == Some(hash)).then_some(id))
			.collect();
		if referencing.is_empty() {
			return true;
		}

		match document_graph_storage::decode_declaration(bytes) {
			Ok(declaration) => {
				self.declarations.extend(referencing.into_iter().map(|id| (id, declaration.clone())));
				true
			}
			Err(error) => {
				log::error!("Failed to deserialize a received ProtoNode declaration: {error}");
				false
			}
		}
	}
}
