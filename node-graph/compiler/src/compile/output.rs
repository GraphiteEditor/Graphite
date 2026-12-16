use super::instance_tree::{InstancePathId, InstanceSegment, InstanceTree};
use crate::content_hash::ContentHash;
use crate::ids::{DocumentId, NetworkLocation, NodeId};
use crate::ir::{ConstantId, IrBuilder, IrIdentifierId, IrNode, IrNodeId, Parameter, ParameterId, ReflectedPath, ReflectionId};
use crate::types::TypeHandle;
use std::any::Any;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompileErrorKind {
	#[error("Node {node} does not exist")]
	MissingNode { node: NodeId },
	#[error("The network does not exist")]
	MissingNetwork,
	#[error("The value is missing")]
	MissingValue,
	#[error("The node has no output {output}")]
	MissingOutput { output: u32 },
	#[error("The network has no import {index}")]
	MissingImport { index: u32 },
	#[error("The linked document is not available")]
	MissingLink,
	#[error("No scope injection provides the requested key")]
	UnresolvedScope,
	#[error("No implementation accepts the input types")]
	NoImplementation,
	#[error("Several implementations accept the input types equally well")]
	AmbiguousImplementation,
	#[error("An adapter of input {input} receives an implicit input of another type than it declares")]
	MismatchedAdapterInput { input: u32 },
	#[error("The registry has no implementation of the context nullification nodes")]
	NoNullificationImplementation,
	#[error("Input {index} must be a constant")]
	NonConstantInput { index: u32 },
	#[error("The node depends on context data it must not read")]
	ForbiddenContextRead,
	#[error("The node depends on its own output")]
	Cycle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoweredProto {
	pub document: DocumentId,
	pub instance: InstancePathId,
	pub node: NodeId,
	pub ir_node: IrNodeId,
	pub identifier: IrIdentifierId,
	pub inputs: Arc<[TypeHandle]>,
	pub output: TypeHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileError {
	pub document: DocumentId,
	pub instance: InstancePathId,
	pub network: NetworkLocation,
	pub reading_node: Option<NodeId>,
	pub kind: CompileErrorKind,
}

pub struct CompiledGraph<'cache> {
	pub(crate) builder: &'cache IrBuilder,
	pub(crate) instance_tree: &'cache InstanceTree,
	pub exports: Vec<Option<IrNodeId>>,
	pub errors: Vec<CompileError>,
	pub warnings: Vec<CompileError>,
	pub lowered_nodes: usize,
	pub lowered_protos: Vec<LoweredProto>,
	pub arena_generation: u64,
}

impl CompiledGraph<'_> {
	#[must_use]
	pub fn visible_path(&self, instance: InstancePathId, node: Option<NodeId>) -> Option<Vec<NodeId>> {
		self.instance_tree.visible_path(instance, node)
	}

	pub fn instance_ancestors(&self, instance: InstancePathId) -> impl Iterator<Item = InstanceSegment> + '_ {
		self.instance_tree.ancestors(instance)
	}

	#[must_use]
	pub fn node(&self, id: IrNodeId) -> &IrNode {
		self.builder.arena().node(id)
	}

	#[must_use]
	pub fn inputs(&self, id: IrNodeId) -> &[IrNodeId] {
		let arena = self.builder.arena();
		arena.inputs(arena.node(id))
	}

	#[must_use]
	pub fn content_hash(&self, id: IrNodeId) -> ContentHash {
		self.builder.arena().content_hash(id)
	}

	#[must_use]
	pub fn parameter(&self, id: ParameterId) -> Parameter {
		self.builder.arena().parameter(id)
	}

	#[must_use]
	pub fn constant(&self, id: ConstantId) -> &Arc<dyn Any + Send + Sync> {
		self.builder.arena().constant(id)
	}

	#[must_use]
	pub fn reflection(&self, id: ReflectionId) -> &ReflectedPath {
		self.builder.arena().reflection(id)
	}

	#[must_use]
	pub fn identifier(&self, id: IrIdentifierId) -> &str {
		self.builder.interner().identifier(id)
	}
}
