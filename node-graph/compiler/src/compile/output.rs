use super::slots::{InstancePathId, SlotCache};
use crate::content_hash::ContentHash;
use crate::ids::{DocumentId, NetworkLocation, NodeId};
use crate::ir::{ConstantId, IrBuilder, IrIdentifierId, IrNameId, IrNode, IrNodeId, IrType, IrTypeId, Parameter, ParameterId, ReflectedPath, ReflectionId};
use std::any::Any;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileErrorKind {
	MissingNode { node: NodeId },
	MissingNetwork,
	MissingValue,
	MissingOutput { output: u32 },
	MissingImport { index: u32 },
	MissingLink,
	UnresolvedScope,
	NoImplementation,
	AmbiguousImplementation,
	NoNullificationImplementation,
	NonConstantInput { index: u32 },
	ForbiddenContextRead,
	Cycle,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoweredProto {
	pub document: DocumentId,
	pub path: Box<[NodeId]>,
	pub call_argument: IrTypeId,
	pub inputs: Arc<[IrTypeId]>,
	pub output: IrTypeId,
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
	pub(crate) slots: Option<&'cache SlotCache>,
	pub exports: Vec<Option<IrNodeId>>,
	pub errors: Vec<CompileError>,
	pub warnings: Vec<CompileError>,
	pub lowered_nodes: usize,
	pub lowered_protos: Vec<LoweredProto>,
	pub arena_generation: u64,
}

impl CompiledGraph<'_> {
	#[must_use]
	pub fn instance_path(&self, instance: InstancePathId) -> Option<Vec<NodeId>> {
		match self.slots {
			Some(slots) => slots.path(instance),
			None => (instance == InstancePathId::ROOT).then(Vec::new),
		}
	}

	#[must_use]
	pub fn instance_at(&self, path: &[NodeId]) -> Option<InstancePathId> {
		match self.slots {
			Some(slots) => slots.instance_at(path),
			None => path.is_empty().then_some(InstancePathId::ROOT),
		}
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

	#[must_use]
	pub fn type_name(&self, id: IrNameId) -> &str {
		self.builder.interner().name(id)
	}

	#[must_use]
	pub fn ty(&self, id: IrTypeId) -> IrType {
		self.builder.interner().ty(id)
	}
}
