use super::output::CompileErrorKind;
use crate::ids::{Generation, NetworkLocation, NodeId, StoreId};
use crate::ir::IrNodeId;
use rustc_hash::FxHashMap;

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
	Network(Vec<Option<IrNodeId>>),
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

struct Slot {
	outputs: Outputs,
	lowered_at: Generation,
}

struct InstanceImports {
	imports: Vec<Option<IrNodeId>>,
	changed_at: Generation,
}

#[derive(Default)]
pub(crate) struct SlotCache {
	paths: FxHashMap<(InstancePathId, NodeId), InstancePathId>,
	instances: FxHashMap<InstanceKey, InstanceImports>,
	slots: FxHashMap<SlotKey, Slot>,
}

impl SlotCache {
	pub(crate) fn clear(&mut self) {
		self.paths.clear();
		self.instances.clear();
		self.slots.clear();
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

	pub(crate) fn enter_instance(&mut self, instance: InstanceKey, imports: &[Option<IrNodeId>], generation: Generation) -> Generation {
		let record = self.instances.entry(instance).or_insert_with(|| InstanceImports {
			imports: imports.to_vec(),
			changed_at: generation,
		});

		if record.imports != imports {
			record.imports = imports.to_vec();
			record.changed_at = generation;
		}
		record.changed_at
	}

	pub(crate) fn valid_outputs(&self, slot: SlotKey, unchanged_since: impl FnOnce(Generation) -> bool) -> Option<Outputs> {
		let slot = self.slots.get(&slot)?;
		unchanged_since(slot.lowered_at).then(|| slot.outputs.clone())
	}

	pub(crate) fn store(&mut self, slot: SlotKey, outputs: Outputs, generation: Generation) {
		self.slots.insert(slot, Slot { outputs, lowered_at: generation });
	}

	pub(crate) fn remove(&mut self, slot: SlotKey) {
		self.slots.remove(&slot);
	}
}
