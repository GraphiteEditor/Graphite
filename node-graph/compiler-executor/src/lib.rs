#![warn(clippy::pedantic)]
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

mod environment;
mod runtime;

pub use environment::add_render_environment;
pub use runtime::{DocumentHandle, Environment, GraphRuntime, HostValues, LocatedError, UpdateError};

use core_types::list::NodeIdPath;
use core_types::memo::MemoHash;
use core_types::registry::{Any, NODE_METADATA, NodeConstructor, NodeContainer, SharedNodeContainer, TypeErasedBox};
use core_types::{Context, NodeIOTypes, Poll, ProtoNodeIdentifier, SourceId, WasmNotSend, concrete};
use graph_craft::document::NodeId as DocumentNodeId;
use graph_craft::document::value::{TaggedValue, UpcastNode};
use graphene_compiler::compile::CompiledGraph;
use graphene_compiler::description::Reflection;
use graphene_compiler::ir::{IrNodeId, IrNodeKind, Parameter, ReflectedPath};
use graphene_compiler::link::DocumentSnapshots;
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler_adapter::{RegistryAnnotation, RegistryExpansion, reflected_source_id, registry_description};
use interpreted_executor::node_registry::NODE_REGISTRY;
use rustc_hash::FxHashMap;
use std::sync::Arc;

pub struct RuntimeRegistry {
	pub description: RegistryDescription,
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
pub fn registry_import_rules() -> (RegistryExpansion, RegistryAnnotation) {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	(RegistryExpansion::new(signatures, node_metadata.iter()), RegistryAnnotation::new(node_metadata.iter()))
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

pub struct Executor {
	constructors: Arc<[NodeConstructor]>,
	instances: Vec<Arc<NodeContainer>>,
	positions: FxHashMap<IrNodeId, usize>,
	sources: Vec<SourceId>,
}

impl Executor {
	#[must_use]
	pub fn new(registry: &RuntimeRegistry) -> Self {
		Self {
			constructors: Arc::clone(&registry.constructors),
			instances: Vec::new(),
			positions: FxHashMap::default(),
			sources: Vec::new(),
		}
	}

	pub fn rebuild(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots) -> Result<(), BuildError> {
		self.clear();

		let mut pending: Vec<(IrNodeId, bool)> = compiled.exports.iter().flatten().map(|&export| (export, false)).collect();
		while let Some((node, inputs_built)) = pending.pop() {
			if self.positions.contains_key(&node) {
				continue;
			}

			if inputs_built {
				let instance = self.instance(compiled, documents, node)?;
				self.positions.insert(node, self.instances.len());
				self.instances.push(instance);
			} else {
				pending.push((node, true));
				pending.extend(compiled.inputs(node).iter().map(|&input| (input, false)));
			}
		}
		Ok(())
	}

	pub fn evaluate<Input: 'static + WasmNotSend>(&self, output: IrNodeId, input: &Input) -> Result<Poll<Any>, ExecutionError> {
		let instance = self.positions.get(&output).map(|&position| &self.instances[position]).ok_or(ExecutionError::NotBuilt(output))?;
		Ok(instance.eval(input))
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

	fn instance(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId) -> Result<Arc<NodeContainer>, BuildError> {
		match compiled.node(node).kind {
			IrNodeKind::Proto { implementation, .. } => {
				let constructor = self.constructors.get(implementation.0 as usize).ok_or(BuildError::MissingConstructor(node))?;
				let inputs = compiled
					.inputs(node)
					.iter()
					.map(|input| Arc::clone(&self.instances[self.positions[input]]) as SharedNodeContainer)
					.collect();
				Ok(container(constructor(inputs)))
			}
			IrNodeKind::Parameter(parameter) => {
				let Parameter { document, cell } = compiled.parameter(parameter);
				let payload = documents.snapshot(document).and_then(|snapshot| snapshot.cell_value(cell)).ok_or(BuildError::MissingValue(node))?;
				value_instance(payload, node)
			}
			IrNodeKind::Constant(constant) => value_instance(compiled.constant(constant), node),
			IrNodeKind::Reflection(reflection) => {
				let ReflectedPath { reflection, path, adapted_input } = compiled.reflection(reflection);
				let value = match reflection {
					Reflection::NodePath => TaggedValue::NodeIdPath(NodeIdPath::from(path.iter().map(|id| DocumentNodeId(id.0)).collect::<Vec<_>>())),
					Reflection::SourceId => {
						let source = reflected_source_id(path, *adapted_input);
						self.sources.push(source);
						TaggedValue::SourceId(source)
					}
					Reflection::ContextDependencies => return Err(BuildError::UnsupportedValue(node)),
				};
				Ok(upcast(MemoHash::new(value)))
			}
		}
	}

	fn clear(&mut self) {
		self.sources.clear();
		self.positions.clear();
		while self.instances.pop().is_some() {}
	}
}

impl Drop for Executor {
	fn drop(&mut self) {
		self.clear();
	}
}

fn value_instance(payload: &Arc<dyn std::any::Any + Send + Sync>, node: IrNodeId) -> Result<Arc<NodeContainer>, BuildError> {
	let value = payload.downcast_ref::<MemoHash<TaggedValue>>().ok_or(BuildError::UnsupportedValue(node))?;
	Ok(upcast(value.clone()))
}

fn upcast(value: MemoHash<TaggedValue>) -> Arc<NodeContainer> {
	container(Box::new(UpcastNode::new(value)))
}

fn container(node: TypeErasedBox<'static>) -> Arc<NodeContainer> {
	Arc::new(NodeContainer::new(node))
}
