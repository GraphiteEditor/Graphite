#![warn(clippy::pedantic)]
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

mod environment;
mod runtime;

pub use environment::add_render_environment;
pub use runtime::{DocumentHandle, Environment, GraphRuntime, HostValues, LocatedError, UpdateError};

use core_types::list::NodeIdPath;
use core_types::memo::MemoHash;
use core_types::registry::{Any, NODE_METADATA, NodeConstructor, SharedNode, SharedNodeContainer};
use core_types::{Context, NodeIOTypes, Poll, ProtoNodeIdentifier, SourceId, WasmNotSend, concrete};
use graph_craft::document::NodeId as DocumentNodeId;
use graph_craft::document::value::{TaggedValue, UpcastNode};
use graphene_compiler::compile::CompiledGraph;
use graphene_compiler::content_hash::{ContentHash, ContentHasher};
use graphene_compiler::description::Reflection;
use graphene_compiler::ir::{IrNodeId, IrNodeKind, Parameter, ParameterId, ReflectedPath};
use graphene_compiler::link::DocumentSnapshots;
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler_adapter::{ImportRules, RuntimeTypes, reflected_source_id, registry_description};
use interpreted_executor::dynamic_executor::{ObservedNode, SharedObservedNode};
use interpreted_executor::node_registry::NODE_REGISTRY;
use rustc_hash::FxHashMap;
use std::hash::Hash;
use std::sync::{Arc, Weak};

pub struct RuntimeRegistry {
	pub description: RegistryDescription,
	pub types: RuntimeTypes,
	constructors: Arc<[NodeConstructor]>,
}

impl RuntimeRegistry {
	#[must_use]
	pub fn new() -> Self {
		let rows: Vec<(&ProtoNodeIdentifier, &NodeIOTypes, NodeConstructor)> = NODE_REGISTRY
			.iter()
			.flat_map(|(identifier, implementations)| implementations.iter().map(move |(types, &constructor)| (identifier, types, constructor)))
			.collect();
		let signatures = rows.iter().map(|&(identifier, types, _)| (identifier, types));
		let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

		Self {
			description: registry_description(&concrete!(Context), signatures, node_metadata.iter()),
			types: RuntimeTypes::new(rows.iter().map(|&(_, types, _)| types)),
			constructors: rows.iter().map(|&(_, _, constructor)| constructor).collect(),
		}
	}
}

impl Default for RuntimeRegistry {
	fn default() -> Self {
		Self::new()
	}
}

#[must_use]
pub fn registry_import_rules() -> ImportRules {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	ImportRules::new(signatures, node_metadata.iter())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildError {
	MissingConstructor(IrNodeId),
	MissingValue(IrNodeId),
	UnsupportedValue(IrNodeId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionError {
	Uncompiled,
	NotBuilt(IrNodeId),
	UntaggedOutput(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceKey(pub u64);

#[derive(Default)]
pub struct InstancePool {
	instances: FxHashMap<InstanceKey, Weak<ObservedNode>>,
}

impl InstancePool {
	fn get(&self, key: InstanceKey) -> Option<SharedObservedNode> {
		self.instances.get(&key)?.upgrade()
	}

	fn insert(&mut self, key: InstanceKey, instance: &SharedObservedNode) {
		self.instances.insert(key, Arc::downgrade(instance));
	}

	fn release_dropped(&mut self) {
		self.instances.retain(|_, instance| instance.strong_count() > 0);
	}
}

pub struct Executor {
	constructors: Arc<[NodeConstructor]>,
	instances: Vec<SharedObservedNode>,
	keys: Vec<InstanceKey>,
	positions: FxHashMap<IrNodeId, usize>,
	nodes_by_key: FxHashMap<InstanceKey, IrNodeId>,
	sources: Vec<SourceId>,
}

impl Executor {
	#[must_use]
	pub fn new(registry: &RuntimeRegistry) -> Self {
		Self {
			constructors: Arc::clone(&registry.constructors),
			instances: Vec::new(),
			keys: Vec::new(),
			positions: FxHashMap::default(),
			nodes_by_key: FxHashMap::default(),
			sources: Vec::new(),
		}
	}

	#[must_use]
	pub fn key(&self, node: IrNodeId) -> Option<InstanceKey> {
		self.positions.get(&node).map(|&position| self.keys[position])
	}

	#[must_use]
	pub fn node_with_key(&self, key: InstanceKey) -> Option<IrNodeId> {
		self.nodes_by_key.get(&key).copied()
	}

	pub fn rebuild(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut InstancePool) -> Result<(), BuildError> {
		let previous = std::mem::take(&mut self.instances);
		self.clear();

		let built = self.build(compiled, documents, pool);
		drop_newest_first(previous);
		pool.release_dropped();
		built
	}

	fn build(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut InstancePool) -> Result<(), BuildError> {
		let mut pending: Vec<(IrNodeId, bool)> = compiled.exports.iter().flatten().map(|&export| (export, false)).collect();
		while let Some((node, inputs_built)) = pending.pop() {
			if self.positions.contains_key(&node) {
				continue;
			}
			if !inputs_built {
				pending.push((node, true));
				pending.extend(compiled.inputs(node).iter().map(|&input| (input, false)));
				continue;
			}

			let key = self.instance_key(compiled, documents, node)?;
			self.sources.extend(reflected_source(compiled, node));
			let instance = if let Some(instance) = pool.get(key) {
				instance
			} else {
				let instance = self.instance(compiled, documents, node)?;
				pool.insert(key, &instance);
				instance
			};

			self.positions.insert(node, self.instances.len());
			self.nodes_by_key.insert(key, node);
			self.instances.push(instance);
			self.keys.push(key);
		}
		Ok(())
	}

	pub fn evaluate<Input: 'static + WasmNotSend>(&self, output: IrNodeId, input: &Input) -> Result<Poll<Any>, ExecutionError> {
		Ok(self.built(output)?.eval(input))
	}

	pub fn evaluate_unrecorded(&self, node: IrNodeId, context: &Context<'static>) -> Result<Poll<Any>, ExecutionError> {
		Ok(self.built(node)?.eval_unrecorded(context))
	}

	pub fn last_context(&self, node: IrNodeId) -> Result<Option<Context<'static>>, ExecutionError> {
		Ok(self.built(node)?.last_context())
	}

	fn built(&self, node: IrNodeId) -> Result<&ObservedNode, ExecutionError> {
		self.positions.get(&node).map(|&position| &*self.instances[position]).ok_or(ExecutionError::NotBuilt(node))
	}

	pub fn execute<Input: 'static + WasmNotSend>(&self, output: IrNodeId, input: &Input) -> Result<Poll<TaggedValue>, ExecutionError> {
		let tagged = |value| TaggedValue::try_from_any(value).map_err(ExecutionError::UntaggedOutput);

		Ok(match self.evaluate(output, input)? {
			Poll::Pending => Poll::Pending,
			Poll::Final(value) => Poll::Final(tagged(value)?),
			Poll::Partial(value) => Poll::Partial(tagged(value)?),
			Poll::Fallback(fallback) => {
				let (value, error) = *fallback;
				Poll::Fallback(Box::new((tagged(value)?, error)))
			}
			Poll::Error(error) => Poll::Error(error),
		})
	}

	#[must_use]
	pub fn sources(&self) -> &[SourceId] {
		&self.sources
	}

	fn instance(&self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId) -> Result<SharedObservedNode, BuildError> {
		match compiled.node(node).kind {
			IrNodeKind::Proto { implementation, .. } => {
				let constructor = self.constructors.get(implementation.0 as usize).ok_or(BuildError::MissingConstructor(node))?;
				let inputs = compiled
					.inputs(node)
					.iter()
					.map(|input| Arc::clone(&self.instances[self.positions[input]]) as SharedNodeContainer)
					.collect();
				Ok(ObservedNode::new(constructor(inputs)))
			}
			IrNodeKind::Parameter(parameter) => Ok(upcast(parameter_value(compiled, documents, node, parameter)?.clone())),
			IrNodeKind::Constant(constant) => Ok(upcast(memo_value(compiled.constant(constant), node)?.clone())),
			IrNodeKind::Reflection(reflection) => {
				let ReflectedPath { reflection, path, adapted_input } = compiled.reflection(reflection);
				let value = match reflection {
					Reflection::NodePath => TaggedValue::NodeIdPath(NodeIdPath::from(path.iter().map(|id| DocumentNodeId(id.0)).collect::<Vec<_>>())),
					Reflection::SourceId => TaggedValue::SourceId(reflected_source_id(path, *adapted_input)),
					Reflection::ContextDependencies => return Err(BuildError::UnsupportedValue(node)),
				};
				Ok(upcast(MemoHash::new(value)))
			}
		}
	}

	fn instance_key(&self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId) -> Result<InstanceKey, BuildError> {
		let ir_node = compiled.node(node);
		if let IrNodeKind::Parameter(parameter) = ir_node.kind {
			let value = parameter_value(compiled, documents, node, parameter)?;
			return Ok(InstanceKey(ContentHash::of(&("Parameter", ir_node.ty, value.hash_code())).0[0]));
		}
		Ok(self.key_from_inputs(compiled, node))
	}

	fn key_from_inputs(&self, compiled: &CompiledGraph, node: IrNodeId) -> InstanceKey {
		let mut hasher = ContentHasher::default();
		let ir_node = compiled.node(node);
		match ir_node.kind {
			IrNodeKind::Proto { implementation, .. } => ("Proto", implementation, ir_node.ty).hash(&mut hasher),
			IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => compiled.content_hash(node).hash(&mut hasher),
		}
		for input in compiled.inputs(node) {
			self.keys[self.positions[input]].hash(&mut hasher);
		}
		InstanceKey(hasher.finish_content().0[0])
	}

	fn clear(&mut self) {
		self.sources.clear();
		self.positions.clear();
		self.nodes_by_key.clear();
		self.keys.clear();
		drop_newest_first(std::mem::take(&mut self.instances));
	}
}

fn drop_newest_first(mut instances: Vec<SharedObservedNode>) {
	while instances.pop().is_some() {}
}

fn parameter_value<'documents>(
	compiled: &CompiledGraph,
	documents: &'documents impl DocumentSnapshots,
	node: IrNodeId,
	parameter: ParameterId,
) -> Result<&'documents MemoHash<TaggedValue>, BuildError> {
	let Parameter { document, cell } = compiled.parameter(parameter);
	let payload = documents.snapshot(document).and_then(|snapshot| snapshot.cell_value(cell)).ok_or(BuildError::MissingValue(node))?;
	memo_value(payload, node)
}

fn reflected_source(compiled: &CompiledGraph, node: IrNodeId) -> Option<SourceId> {
	let IrNodeKind::Reflection(reflection) = compiled.node(node).kind else { return None };
	let ReflectedPath { reflection, path, adapted_input } = compiled.reflection(reflection);
	(*reflection == Reflection::SourceId).then(|| reflected_source_id(path, *adapted_input))
}

impl Drop for Executor {
	fn drop(&mut self) {
		self.clear();
	}
}

fn memo_value(payload: &Arc<dyn std::any::Any + Send + Sync>, node: IrNodeId) -> Result<&MemoHash<TaggedValue>, BuildError> {
	payload.downcast_ref::<MemoHash<TaggedValue>>().ok_or(BuildError::UnsupportedValue(node))
}

fn upcast(value: MemoHash<TaggedValue>) -> SharedObservedNode {
	ObservedNode::new(Box::new(UpcastNode::new(value)))
}
