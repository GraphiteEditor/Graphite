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
pub(crate) struct LoweringKey {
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

pub(crate) struct CachedOutputs {
	pub(crate) outputs: Outputs,
	pub(crate) diagnostics_upstream: bool,
}

struct LoweredNode {
	outputs: Outputs,
	lowered_at: Generation,
	versions: InstanceVersions,
	diagnostics_upstream: bool,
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
pub(crate) struct LoweringCache {
	instances: FxHashMap<InstanceKey, InstanceRecord>,
	cached_nodes: FxHashMap<LoweringKey, LoweredNode>,
	inputs: FxHashMap<LoweringKey, Box<[Option<IrNodeId>]>>,
	lowered_stores: FxHashMap<StoreId, LoweredStore>,
	scope_host: Option<DocumentId>,
}

impl LoweringCache {
	pub(crate) fn clear(&mut self) {
		self.instances.clear();
		self.cached_nodes.clear();
		self.inputs.clear();
		self.lowered_stores.clear();
	}

	pub(crate) fn is_empty(&self) -> bool {
		self.cached_nodes.is_empty()
	}

	pub(crate) fn reserve(&mut self, node_count: usize) {
		self.cached_nodes.reserve(node_count);
	}

	pub(crate) fn reset_if_injections_changed(&mut self, documents: &impl DocumentSnapshots) {
		if self.injections_changed(documents) {
			self.clear();
			self.scope_host = documents.scope_host();
		}
	}

	fn injections_changed(&self, documents: &impl DocumentSnapshots) -> bool {
		self.scope_host != documents.scope_host()
			|| self.lowered_stores.iter().any(|(&store, lowered)| {
				documents
					.snapshot(lowered.document)
					.is_none_or(|snapshot| snapshot.store_id() != store || snapshot.injections_changed_at() > lowered.lowered_at)
			})
	}

	pub(crate) fn outputs(&self, key: LoweringKey) -> Option<&Outputs> {
		self.cached_nodes.get(&key).map(|lowered| &lowered.outputs)
	}

	pub(crate) fn record_inputs(&mut self, key: LoweringKey, inputs: &[Option<IrNodeId>]) {
		if self.inputs.get(&key).is_none_or(|recorded| **recorded != *inputs) {
			self.inputs.insert(key, inputs.into());
		}
	}

	pub(crate) fn inputs(&self, key: LoweringKey) -> Option<&[Option<IrNodeId>]> {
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

	pub(crate) fn fresh_outputs(&self, key: LoweringKey, versions: InstanceVersions, unchanged_since: impl FnOnce(Generation) -> bool) -> Option<CachedOutputs> {
		let lowered = self.cached_nodes.get(&key)?;
		(lowered.versions == versions && unchanged_since(lowered.lowered_at)).then(|| CachedOutputs {
			outputs: lowered.outputs.clone(),
			diagnostics_upstream: lowered.diagnostics_upstream,
		})
	}

	pub(crate) fn record(&mut self, key: LoweringKey, outputs: Outputs, generation: Generation, versions: InstanceVersions, diagnostics_upstream: bool) {
		self.cached_nodes.insert(
			key,
			LoweredNode {
				outputs,
				lowered_at: generation,
				versions,
				diagnostics_upstream,
			},
		);
	}

	pub(crate) fn remove(&mut self, key: LoweringKey) {
		self.cached_nodes.remove(&key);
	}
}
