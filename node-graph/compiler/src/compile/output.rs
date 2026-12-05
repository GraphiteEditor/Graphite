use crate::ids::{DocumentId, NetworkLocation, NodeId};
use crate::ir::{IrBuilder, IrIdentifierId, IrNameId, IrNode, IrNodeId, IrType, IrTypeId};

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
	Cycle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileError {
	pub document: DocumentId,
	pub network: NetworkLocation,
	pub reading_node: Option<NodeId>,
	pub kind: CompileErrorKind,
}

pub struct CompiledGraph<'cache> {
	pub(crate) builder: &'cache IrBuilder,
	pub exports: Vec<Option<IrNodeId>>,
	pub errors: Vec<CompileError>,
	pub lowered_nodes: usize,
}

impl CompiledGraph<'_> {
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
