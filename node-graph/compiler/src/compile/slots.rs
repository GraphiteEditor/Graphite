use super::instance_tree::InstancePathId;
use super::output::CompileErrorKind;
use crate::ids::{DocumentId, Generation, NetworkLocation, NodeId, StoreId};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use rustc_hash::FxHashMap;
use std::sync::Arc;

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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct InstanceVersions {
	pub(crate) imports: u64,
	pub(crate) bindings: u64,
}

struct Slot {
	outputs: Outputs,
	lowered_at: Generation,
	versions: InstanceVersions,
}

struct InstanceRecord {
	imports: Vec<Option<IrNodeId>>,
	versions: InstanceVersions,
	parent_bindings: Option<u64>,
}

struct LoweredStore {
	document: DocumentId,
	lowered_at: Generation,
}

#[derive(Default)]
pub(crate) struct SlotCache {
	instances: FxHashMap<InstanceKey, InstanceRecord>,
	slots: FxHashMap<SlotKey, Slot>,
	inputs: FxHashMap<SlotKey, Box<[Option<IrNodeId>]>>,
	lowered_stores: FxHashMap<StoreId, LoweredStore>,
	host: Option<DocumentId>,
}

impl SlotCache {
	pub(crate) fn clear(&mut self) {
		self.instances.clear();
		self.slots.clear();
		self.inputs.clear();
		self.lowered_stores.clear();
	}

	pub(crate) fn is_empty(&self) -> bool {
		self.slots.is_empty()
	}

	pub(crate) fn reserve(&mut self, slot_count: usize) {
		self.slots.reserve(slot_count);
	}

	pub(crate) fn injections_changed(&self, documents: &impl DocumentSnapshots) -> bool {
		self.host != documents.host()
			|| self.lowered_stores.iter().any(|(&store, lowered)| {
				documents
					.snapshot(lowered.document)
					.is_none_or(|snapshot| snapshot.store_id() != store || snapshot.injections_changed_at() > lowered.lowered_at)
			})
	}

	pub(crate) fn lower_with_host(&mut self, host: Option<DocumentId>) {
		self.host = host;
	}

	pub(crate) fn outputs(&self, key: SlotKey) -> Option<&Outputs> {
		self.slots.get(&key).map(|slot| &slot.outputs)
	}

	pub(crate) fn record_inputs(&mut self, key: SlotKey, inputs: &[Option<IrNodeId>]) {
		if self.inputs.get(&key).is_none_or(|recorded| **recorded != *inputs) {
			self.inputs.insert(key, inputs.into());
		}
	}

	pub(crate) fn inputs(&self, key: SlotKey) -> Option<&[Option<IrNodeId>]> {
		self.inputs.get(&key).map(|inputs| &**inputs)
	}

	pub(crate) fn enter_instance(
		&mut self,
		instance: InstanceKey,
		document: DocumentId,
		imports: &[Option<IrNodeId>],
		generation: Generation,
		parent_bindings: Option<u64>,
		injects_nodes: bool,
	) -> InstanceVersions {
		self.lowered_stores.insert(instance.store, LoweredStore { document, lowered_at: generation });

		let record = self.instances.entry(instance).or_insert_with(|| InstanceRecord {
			imports: imports.to_vec(),
			versions: InstanceVersions::default(),
			parent_bindings,
		});

		let imports_changed = record.imports != imports;
		if imports_changed {
			record.imports = imports.to_vec();
			record.versions.imports += 1;
		}

		let parent_bindings_changed = record.parent_bindings != parent_bindings;
		if parent_bindings_changed || (injects_nodes && imports_changed) {
			record.parent_bindings = parent_bindings;
			record.versions.bindings += 1;
		}
		record.versions
	}

	pub(crate) fn valid_outputs(&self, key: SlotKey, versions: InstanceVersions, unchanged_since: impl FnOnce(Generation) -> bool) -> Option<Outputs> {
		let slot = self.slots.get(&key)?;
		(slot.versions == versions && unchanged_since(slot.lowered_at)).then(|| slot.outputs.clone())
	}

	pub(crate) fn store(&mut self, key: SlotKey, outputs: Outputs, generation: Generation, versions: InstanceVersions) {
		self.slots.insert(
			key,
			Slot {
				outputs,
				lowered_at: generation,
				versions,
			},
		);
	}

	pub(crate) fn remove(&mut self, key: SlotKey) {
		self.slots.remove(&key);
	}
}
