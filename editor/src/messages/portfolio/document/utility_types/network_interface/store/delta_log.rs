use super::EditorDelta;
use graph_craft::runtime_delta::RuntimeDelta;
use std::sync::atomic::{AtomicU64, Ordering};

static REVISION: AtomicU64 = AtomicU64::new(0);
static NEXT_RUNTIME_EPOCH: AtomicU64 = AtomicU64::new(0);

/// More graph changes than the runtime takes one by one, past which it takes the whole network instead.
const RUNTIME_FEED_LIMIT: usize = 10_000;

#[derive(Debug, Default)]
pub(crate) struct DeltaLog {
	written: Vec<EditorDelta>,
	runtime: RuntimeFeed,
}

/// The graph changes written since the runtime last took them, apart from the log storage drains, truncates and discards, since all of them change the network the runtime compiles.
#[derive(Debug)]
struct RuntimeFeed {
	/// Unique to each feed, so a runtime that followed another interface, or this one before the feed was invalidated, starts over from the whole network.
	epoch: u64,
	deltas: Vec<RuntimeDelta>,
}

impl Default for RuntimeFeed {
	fn default() -> Self {
		Self {
			epoch: NEXT_RUNTIME_EPOCH.fetch_add(1, Ordering::Relaxed),
			deltas: Vec::new(),
		}
	}
}

impl DeltaLog {
	pub(crate) fn push(&mut self, delta: EditorDelta) {
		REVISION.fetch_add(1, Ordering::Relaxed);

		if let EditorDelta::Graph(graph_delta) = &delta {
			if self.runtime.deltas.len() < RUNTIME_FEED_LIMIT {
				self.runtime.deltas.push(graph_delta.clone());
			} else {
				self.invalidate_runtime_feed();
			}
		}
		self.written.push(delta);
	}

	pub(crate) fn truncate(&mut self, length: usize) {
		self.written.truncate(length);
	}

	pub(crate) fn clear(&mut self) {
		self.written.clear();
	}

	pub(crate) fn take(&mut self) -> Vec<EditorDelta> {
		std::mem::take(&mut self.written)
	}

	pub(crate) fn runtime_epoch(&self) -> u64 {
		self.runtime.epoch
	}

	pub(crate) fn take_runtime_deltas(&mut self) -> Vec<RuntimeDelta> {
		std::mem::take(&mut self.runtime.deltas)
	}

	pub(crate) fn invalidate_runtime_feed(&mut self) {
		self.runtime = RuntimeFeed::default();
	}
}

impl std::ops::Deref for DeltaLog {
	type Target = [EditorDelta];

	fn deref(&self) -> &[EditorDelta] {
		&self.written
	}
}

pub(crate) fn revision() -> u64 {
	REVISION.load(Ordering::Relaxed)
}
