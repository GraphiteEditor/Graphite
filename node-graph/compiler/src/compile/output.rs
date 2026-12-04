use crate::ids::{NetworkLocation, NodeId};
use crate::ir::{IrArena, IrNode, IrNodeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileErrorKind {
	MissingNode,
	MissingNetwork,
	MissingValue,
	MissingOutput { output: u32 },
	MissingImport { index: u32 },
	Cycle,
	Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompileError {
	pub network: NetworkLocation,
	pub node: Option<NodeId>,
	pub kind: CompileErrorKind,
}

pub struct CompiledGraph<'cache> {
	pub(crate) arena: &'cache IrArena,
	pub exports: Vec<Option<IrNodeId>>,
	pub errors: Vec<CompileError>,
}

impl CompiledGraph<'_> {
	#[must_use]
	pub fn node(&self, id: IrNodeId) -> &IrNode {
		self.arena.node(id)
	}

	#[must_use]
	pub fn inputs(&self, id: IrNodeId) -> &[IrNodeId] {
		self.arena.inputs(self.arena.node(id))
	}
}
