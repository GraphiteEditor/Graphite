use crate::BlobRecord;
use document_graph_storage::{CrdtError, Delta, HeadMove, HistoryMetadata, HotOp, HotOpId, MergeOutcome, PeerId, Registry, ResourceHash, RetiredMarks, Rev, Session};
use std::collections::HashSet;

pub type TargetError = Box<dyn std::error::Error>;

/// The document state a `Replica` reads from and applies remote changes to.
pub trait SyncTarget {
	fn peer(&self) -> PeerId;
	fn document_id(&self) -> Option<u64> {
		None
	}
	/// Take on the host's document id after a sync, so this copy reconnects to the same room.
	fn adopt_document_id(&mut self, _document_id: u64) -> Result<(), TargetError> {
		Ok(())
	}
	fn head(&self) -> Option<Rev>;
	fn retired_registry(&self) -> Registry;
	fn hot_log(&self) -> Vec<HotOp>;
	fn known_revs(&self) -> Vec<Rev>;
	fn contains_rev(&self, rev: Rev) -> bool;
	fn deltas_unknown_to(&mut self, known: &[Rev]) -> Vec<Delta>;

	fn retired_marks(&self) -> RetiredMarks;
	fn absorb_retired_marks(&mut self, remote: &RetiredMarks) -> Result<(), TargetError>;

	/// Empty for a target that keeps none.
	fn metadata(&self) -> HistoryMetadata {
		HistoryMetadata::default()
	}
	/// Returns whether any of it was news.
	fn absorb_metadata(&mut self, _remote: &HistoryMetadata) -> Result<bool, TargetError> {
		Ok(false)
	}

	/// The Lamport counter this peer's next op continues from.
	fn clock_counter(&self) -> u64;
	/// Raise the Lamport counter to at least `counter`, so later ops outrank everything it covers.
	fn observe_clock(&mut self, counter: u64);
	/// Replace all state with the given retired state.
	fn load(&mut self, registry: Registry, history: Vec<Delta>, head: Option<Rev>) -> Result<(), TargetError>;
	/// Must be idempotent on structural ops, since a sync may already reflect a buffered op. Returns the ops whose
	/// referents have not arrived, for the caller to retry.
	fn apply_remote_hot_ops(&mut self, ops: Vec<HotOp>) -> Result<Vec<HotOp>, TargetError>;
	/// Take the host's deltas on and follow to `head`, or to the batch's last delta when `None`. See [`Session::follow`].
	fn merge_remote(&mut self, deltas: Vec<Delta>, retires: &[HotOpId], head: Option<Rev>) -> Result<(), TargetError>;
	/// Host only. Take a peer's deltas on, joining a diverged line with a merge delta rather than following it.
	/// Returns the absorbed deltas and the merge, for the room to follow.
	fn merge_divergent(&mut self, deltas: Vec<Delta>, retires: &[HotOpId]) -> Result<Vec<Delta>, TargetError>;
	fn retract_hot_ops(&mut self, ops: &[HotOpId]) -> Result<(), TargetError>;
	/// Host only. Drop a retired interaction out of the shared line. See [`Session::drop_interaction`].
	fn drop_interaction(&mut self, rev: Rev) -> Result<HeadMove, TargetError>;
	/// Host only. Mint a dropped interaction again on top of the line. See [`Session::restore_interaction`].
	fn restore_interaction(&mut self, rev: Rev) -> Result<Vec<Delta>, TargetError>;
	/// Host only. Move the shared head to an ancestor or a branch, leaving the line it was on as a branch. See [`Session::move_head_to`].
	fn move_head_to(&mut self, _rev: Rev) -> Result<HeadMove, TargetError> {
		Err("this target cannot move its head".into())
	}
	fn apply_head_move(&mut self, moved: &HeadMove) -> Result<(), TargetError>;
	/// Make everything applied since the last flush durable.
	fn flush(&mut self) -> Result<(), TargetError> {
		Ok(())
	}

	/// Referenced resources whose bytes are not available locally.
	fn missing_resources(&self) -> HashSet<ResourceHash> {
		HashSet::new()
	}
	/// `None` when the bytes can't be produced synchronously. The request then surfaces as an event.
	fn resource_bytes(&self, _hash: ResourceHash) -> Option<Vec<u8>> {
		None
	}
	fn store_resource(&mut self, _hash: ResourceHash, _bytes: &[u8]) -> Result<(), TargetError> {
		Ok(())
	}
	/// The record of every held blob, for a peer that syncs from this one. A base comes before the blobs that use it.
	fn blob_records(&self) -> Vec<BlobRecord> {
		Vec::new()
	}
	/// Hold the blobs of records from a peer. A record with a missing base is dropped and later fetched as a missing resource.
	fn absorb_blob_records(&mut self, _records: Vec<BlobRecord>) -> Result<(), TargetError> {
		Ok(())
	}
}

/// Reject deltas from a peer whose stored `id` is not their own hash, since history dedups on `id`.
fn verify_remote_ids(deltas: &[Delta]) -> Result<(), TargetError> {
	let Some(delta) = deltas.iter().find(|delta| !delta.has_valid_id()) else { return Ok(()) };
	Err(CrdtError::RevMismatch {
		stored: delta.id,
		expected: delta.recomputed_id(),
	}
	.into())
}

impl SyncTarget for Session {
	fn peer(&self) -> PeerId {
		Session::peer(self)
	}

	fn head(&self) -> Option<Rev> {
		self.head_rev()
	}

	fn retired_registry(&self) -> Registry {
		Session::retired_registry(self).clone()
	}

	fn hot_log(&self) -> Vec<HotOp> {
		Session::hot_log(self).to_vec()
	}

	fn known_revs(&self) -> Vec<Rev> {
		Session::known_revs(self)
	}

	fn contains_rev(&self, rev: Rev) -> bool {
		self.delta(rev).is_some()
	}

	fn deltas_unknown_to(&mut self, known: &[Rev]) -> Vec<Delta> {
		Session::deltas_unknown_to(self, known.iter().copied())
	}

	fn clock_counter(&self) -> u64 {
		Session::clock_counter(self)
	}

	fn observe_clock(&mut self, counter: u64) {
		self.restore_clock_counter(counter);
	}

	fn load(&mut self, registry: Registry, history: Vec<Delta>, head: Option<Rev>) -> Result<(), TargetError> {
		verify_remote_ids(&history)?;
		// A spent sequence coming round again would make a new op of this peer's look retired. A spent stamp could name a
		// new op like one taken back. The bytes of a step taken back keep their GC root.
		let spent = self.last_hot_sequence();
		let clock = self.clock_counter();
		let taken_back = self.taken_back_resources().clone();
		*self = Session::load(self.peer(), self.user(), registry, history, head, Vec::new(), self.next_node_counter());
		self.restore_hot_sequence(spent);
		self.restore_clock_counter(clock);
		self.restore_taken_back_resources(taken_back);
		Ok(())
	}

	fn apply_remote_hot_ops(&mut self, ops: Vec<HotOp>) -> Result<Vec<HotOp>, TargetError> {
		// A failure usually means a referent has not arrived.
		Ok(ops.into_iter().filter(|hot_op| self.replay_hot_op(hot_op.clone()).is_err()).collect())
	}

	fn merge_remote(&mut self, deltas: Vec<Delta>, retires: &[HotOpId], head: Option<Rev>) -> Result<(), TargetError> {
		verify_remote_ids(&deltas)?;
		self.follow(deltas, head)?;
		self.discard_hot_ops(retires);
		Ok(())
	}

	fn merge_divergent(&mut self, deltas: Vec<Delta>, retires: &[HotOpId]) -> Result<Vec<Delta>, TargetError> {
		verify_remote_ids(&deltas)?;
		let mut absorbed: Vec<Delta> = deltas.iter().filter(|delta| !self.contains_rev(delta.id)).cloned().collect();
		let outcome = self.merge(deltas)?;
		self.discard_hot_ops(retires);
		if let MergeOutcome::Merged(rev) = outcome {
			absorbed.extend(self.delta(rev).cloned());
		}
		Ok(absorbed)
	}

	fn retired_marks(&self) -> RetiredMarks {
		Session::retired_marks(self).clone()
	}

	fn absorb_retired_marks(&mut self, remote: &RetiredMarks) -> Result<(), TargetError> {
		Session::absorb_retired_marks(self, remote);
		Ok(())
	}

	fn retract_hot_ops(&mut self, ops: &[HotOpId]) -> Result<(), TargetError> {
		Session::retract_hot_ops(self, ops);
		Ok(())
	}

	fn drop_interaction(&mut self, rev: Rev) -> Result<HeadMove, TargetError> {
		let (moved, _) = Session::drop_interaction(self, rev)?;
		Ok(moved)
	}

	fn restore_interaction(&mut self, rev: Rev) -> Result<Vec<Delta>, TargetError> {
		let revs = Session::restore_interaction(self, rev)?;
		Ok(revs.into_iter().filter_map(|rev| self.delta(rev).cloned()).collect())
	}

	fn apply_head_move(&mut self, moved: &HeadMove) -> Result<(), TargetError> {
		verify_remote_ids(&moved.copies)?;
		Session::apply_head_move(self, moved)?;
		Ok(())
	}

	fn move_head_to(&mut self, rev: Rev) -> Result<HeadMove, TargetError> {
		Ok(Session::move_head_to(self, rev)?.0)
	}
}
