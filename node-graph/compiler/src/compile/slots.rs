use super::output::CompileErrorKind;
use crate::ids::{Generation, NetworkLocation, NodeId, StoreId};
use crate::ir::IrNodeId;
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct InstancePathId(u32);

impl InstancePathId {
	pub(crate) const ROOT: Self = Self(0);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct InstanceKey {
	pub(crate) store: StoreId,
	pub(crate) path: InstancePathId,
	pub(crate) location: NetworkLocation,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct SlotKey {
	pub(crate) instance: InstanceKey,
	pub(crate) node: NodeId,
}

#[derive(Clone)]
pub(crate) enum Outputs {
	Single(Option<IrNodeId>),
	Network(Arc<[Option<IrNodeId>]>),
}

impl Outputs {
	pub(crate) fn get(&self, output: u32) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let missing = CompileErrorKind::MissingOutput { output };
		match self {
			Outputs::Single(lowered) if output == 0 => Ok(*lowered),
			Outputs::Single(_) => Err(missing),
			Outputs::Network(exports) => exports.get(output as usize).copied().ok_or(missing),
		}
	}
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ScopeRead {
	pub(crate) key: Arc<str>,
	pub(crate) binding: Option<IrNodeId>,
}

pub(crate) type ScopeReads = Option<Arc<[ScopeRead]>>;

struct Slot {
	outputs: Outputs,
	lowered_at: Generation,
}

struct InstanceBindings {
	bindings: Vec<Option<IrNodeId>>,
	changed_at: Generation,
}

#[derive(Default)]
pub(crate) struct SlotCache {
	paths: FxHashMap<(InstancePathId, NodeId), InstancePathId>,
	instances: FxHashMap<InstanceKey, InstanceBindings>,
	slots: FxHashMap<SlotKey, Slot>,
	scope_reads: FxHashMap<SlotKey, Arc<[ScopeRead]>>,
}

impl SlotCache {
	pub(crate) fn clear(&mut self) {
		self.paths.clear();
		self.instances.clear();
		self.slots.clear();
		self.scope_reads.clear();
	}

	pub(crate) fn is_empty(&self) -> bool {
		self.slots.is_empty()
	}

	pub(crate) fn reserve(&mut self, slot_count: usize) {
		self.slots.reserve(slot_count);
	}

	pub(crate) fn child_path(&mut self, parent: InstancePathId, node: NodeId) -> InstancePathId {
		let next = InstancePathId(u32::try_from(self.paths.len() + 1).expect("fewer than 2^32 instance paths"));
		*self.paths.entry((parent, node)).or_insert(next)
	}

	pub(crate) fn enter_instance(&mut self, instance: InstanceKey, bindings: &[Option<IrNodeId>], generation: Generation) -> Generation {
		let record = self.instances.entry(instance).or_insert_with(|| InstanceBindings {
			bindings: bindings.to_vec(),
			changed_at: generation,
		});

		if record.bindings != bindings {
			record.bindings = bindings.to_vec();
			record.changed_at = generation;
		}
		record.changed_at
	}

	pub(crate) fn valid_outputs(&self, key: SlotKey, unchanged_since: impl FnOnce(Generation) -> bool) -> Option<(Outputs, ScopeReads)> {
		let slot = self.slots.get(&key)?;
		if !unchanged_since(slot.lowered_at) {
			return None;
		}

		let scope_reads = if self.scope_reads.is_empty() { None } else { self.scope_reads.get(&key).cloned() };
		Some((slot.outputs.clone(), scope_reads))
	}

	pub(crate) fn store(&mut self, key: SlotKey, outputs: Outputs, scope_reads: ScopeReads, generation: Generation) {
		self.slots.insert(key, Slot { outputs, lowered_at: generation });
		match scope_reads {
			Some(scope_reads) => self.scope_reads.insert(key, scope_reads),
			None if self.scope_reads.is_empty() => None,
			None => self.scope_reads.remove(&key),
		};
	}

	pub(crate) fn remove(&mut self, key: SlotKey) {
		self.slots.remove(&key);
		if !self.scope_reads.is_empty() {
			self.scope_reads.remove(&key);
		}
	}
}
