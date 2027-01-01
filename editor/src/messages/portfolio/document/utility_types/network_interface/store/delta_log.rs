use super::EditorDelta;
use graph_craft::document::{NetworkLocation, NodeId, NodeInput};
use graph_craft::runtime_delta::RuntimeDelta;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

static REVISION: AtomicU64 = AtomicU64::new(0);
static NEXT_RUNTIME_EPOCH: AtomicU64 = AtomicU64::new(0);

const RUNTIME_FEED_LIMIT: usize = 10_000;

#[derive(Debug, Default)]
pub(crate) struct DeltaLog {
	written: Vec<EditorDelta>,
	/// Which of the deltas written gave each input its value, for another value to replace it there rather than add to a drag's whole path at every move.
	replaceable_values: HashMap<(NetworkLocation, NodeId, usize), usize>,
	runtime: RuntimeFeed,
}

#[derive(Debug)]
struct RuntimeFeed {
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
		match &delta {
			EditorDelta::Graph(RuntimeDelta::SetInput { network, node_id, input_index, input }) => {
				let slot = (*network, *node_id, *input_index);
				if !matches!(input, NodeInput::Value { .. }) {
					self.replaceable_values.remove(&slot);
				} else if let Some(&index) = self.replaceable_values.get(&slot) {
					self.written[index] = delta;
					return;
				} else {
					self.replaceable_values.insert(slot, self.written.len());
				}
			}
			// Nodes and slots can come and go in these, so what's set before and after them is kept apart
			EditorDelta::Graph(_) => self.replaceable_values.clear(),
			EditorDelta::NodeMetadataSnapshot { .. } | EditorDelta::NodeMetadata { .. } | EditorDelta::NetworkMetadata { .. } => {}
		}
		self.written.push(delta);
	}

	/// Keeps what's written so far from being replaced by later values, and gives how much that is.
	pub(crate) fn seal(&mut self) -> usize {
		self.replaceable_values.clear();
		self.written.len()
	}

	pub(crate) fn truncate(&mut self, length: usize) {
		self.replaceable_values.clear();
		self.written.truncate(length);
	}

	pub(crate) fn clear(&mut self) {
		self.truncate(0);
	}

	pub(crate) fn take(&mut self) -> Vec<EditorDelta> {
		self.replaceable_values.clear();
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
