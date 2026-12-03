use crate::description::Reflection;
use crate::ids::{IdentifierId, NetworkId, NodeId, TypeId, ValueSlot};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Implementation {
	ProtoNode(IdentifierId),
	Network(NetworkId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
	Node { node: NodeId, output: u32 },
	Value(ValueSlot),
	Import { index: u32 },
	Scope(IdentifierId),
	Reflection(Reflection),
}

#[derive(Debug)]
pub(crate) struct Node {
	pub(crate) implementation: Implementation,
	pub(crate) inputs: Vec<Input>,
	pub(crate) call_argument: TypeId,
	pub(crate) visible: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Network {
	pub(crate) nodes: FxHashMap<NodeId, Node>,
	pub(crate) exports: Vec<Input>,
}
