use crate::ids::{NetworkLocation, NodeId};
use crate::ir::IrNodeId;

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

pub struct CompiledGraph {
	pub exports: Vec<Option<IrNodeId>>,
	pub errors: Vec<CompileError>,
}
