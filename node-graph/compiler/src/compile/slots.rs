use super::output::CompileErrorKind;
use crate::ids::{DocumentId, Generation, NetworkLocation, NodeId, StoreId};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstancePathId(u32);

impl InstancePathId {
	pub const ROOT: Self = Self(0);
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

struct Slot {
	outputs: Outputs,
	lowered_at: Generation,
}

struct InstanceImports {
	imports: Vec<Option<IrNodeId>>,
	changed_at: Generation,
}

struct LoweredStore {
	document: DocumentId,
	lowered_at: Generation,
}

#[derive(Default)]
pub(crate) struct SlotCache {
	paths: FxHashMap<(InstancePathId, NodeId), InstancePathId>,
	/// The parent of each instance path and the node it was entered through, which is left out of its document path if it sits in a network that collapses paths.
	parents: Vec<(InstancePathId, NodeId, bool)>,
	instances: FxHashMap<InstanceKey, InstanceImports>,
	slots: FxHashMap<SlotKey, Slot>,
	inputs: FxHashMap<SlotKey, Box<[Option<IrNodeId>]>>,
	lowered_stores: FxHashMap<StoreId, LoweredStore>,
	host: Option<DocumentId>,
}

impl SlotCache {
	pub(crate) fn clear(&mut self) {
		self.paths.clear();
		self.parents.clear();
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

	pub(crate) fn child_path(&mut self, parent: InstancePathId, node: NodeId, shown: bool) -> InstancePathId {
		let next = InstancePathId(u32::try_from(self.parents.len() + 1).expect("fewer than 2^32 instance paths"));
		*self.paths.entry((parent, node)).or_insert_with(|| {
			self.parents.push((parent, node, shown));
			next
		})
	}

	pub(crate) fn child(&self, parent: InstancePathId, node: NodeId) -> Option<InstancePathId> {
		self.paths.get(&(parent, node)).copied()
	}

	pub(crate) fn outputs(&self, key: SlotKey) -> Option<&Outputs> {
		self.slots.get(&key).map(|slot| &slot.outputs)
	}

	pub(crate) fn all_outputs(&self) -> impl Iterator<Item = (SlotKey, &Outputs)> {
		self.slots.iter().map(|(&key, slot)| (key, &slot.outputs))
	}

	pub(crate) fn record_inputs(&mut self, key: SlotKey, inputs: &[Option<IrNodeId>]) {
		if self.inputs.get(&key).is_none_or(|recorded| **recorded != *inputs) {
			self.inputs.insert(key, inputs.into());
		}
	}

	pub(crate) fn inputs(&self, key: SlotKey) -> Option<&[Option<IrNodeId>]> {
		self.inputs.get(&key).map(|inputs| &**inputs)
	}

	pub(crate) fn instance_at(&self, path: &[NodeId]) -> Option<InstancePathId> {
		path.iter().try_fold(InstancePathId::ROOT, |parent, &node| self.paths.get(&(parent, node)).copied())
	}

	pub(crate) fn path(&self, mut instance: InstancePathId) -> Option<Vec<NodeId>> {
		let mut path = Vec::new();
		while instance != InstancePathId::ROOT {
			let &(parent, node, shown) = self.parents.get(instance.0 as usize - 1)?;
			if shown {
				path.push(node);
			}
			instance = parent;
		}
		path.reverse();
		Some(path)
	}

	pub(crate) fn enter_instance(&mut self, instance: InstanceKey, document: DocumentId, imports: &[Option<IrNodeId>], generation: Generation) -> Generation {
		self.lowered_stores.insert(instance.store, LoweredStore { document, lowered_at: generation });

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

	pub(crate) fn valid_outputs(&self, key: SlotKey, unchanged_since: impl FnOnce(Generation) -> bool) -> Option<Outputs> {
		let slot = self.slots.get(&key)?;
		unchanged_since(slot.lowered_at).then(|| slot.outputs.clone())
	}

	pub(crate) fn store(&mut self, key: SlotKey, outputs: Outputs, generation: Generation) {
		self.slots.insert(key, Slot { outputs, lowered_at: generation });
	}

	pub(crate) fn remove(&mut self, key: SlotKey) {
		self.slots.remove(&key);
	}
}
