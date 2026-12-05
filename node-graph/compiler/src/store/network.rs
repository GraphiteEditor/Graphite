use super::multimap::MultiMap;
use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{ContextNameId, Generation, IdentifierId, Link, NetworkId, NodeId, TypeId, ValueRole, ValueSlot};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Implementation {
	ProtoNode(IdentifierId),
	Network(NetworkId),
	Linked(Link),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
	Node { node: NodeId, output: u32 },
	Value(ValueSlot),
	Import { index: u32 },
	Scope(IdentifierId),
	Reflection { reflection: Reflection, ty: TypeId },
}

#[derive(Debug)]
pub(crate) struct NodeAttributes {
	pub(crate) call_argument: TypeId,
	pub(crate) visible: bool,
}

#[derive(Debug)]
pub(crate) struct CompileMetadata {
	pub(crate) reads: Box<[ContextNameId]>,
	pub(crate) binds: Box<[ContextNameId]>,
	pub(crate) forbidden_reads: Box<[ContextNameId]>,
	pub(crate) forwards_input: bool,
	pub(crate) constant_inputs: u64,
}

impl CompileMetadata {
	pub(crate) fn input_role(&self, index: u32) -> ValueRole {
		let is_constant = self.constant_inputs.checked_shr(index).is_some_and(|bits| bits & 1 == 1);
		if is_constant { ValueRole::Constant } else { ValueRole::Parameter }
	}
}

#[derive(Debug)]
pub(crate) struct Node {
	pub(crate) implementation: Implementation,
	pub(crate) inputs: Vec<Input>,
	pub(crate) attributes: NodeAttributes,
	pub(crate) compile_metadata: CompileMetadata,
	pub(crate) cone_hash: Option<ContentHash>,
	pub(crate) rehashed_at: Generation,
}

#[derive(Debug, Default)]
pub(crate) struct Network {
	pub(crate) nodes: FxHashMap<NodeId, Node>,
	pub(crate) exports: Vec<Input>,
	pub(crate) scope_injections: FxHashMap<IdentifierId, (NodeId, TypeId)>,
	pub(crate) consumers: MultiMap<NodeId, NodeId>,
	pub(crate) free_scope_keys: Vec<IdentifierId>,
	pub(crate) hash: Option<ContentHash>,
	pub(crate) rehashed_at: Generation,
}

impl Network {
	pub(crate) fn injects(&self, node: NodeId) -> bool {
		self.scope_injections.values().any(|&(injected, _)| injected == node)
	}
}

pub(crate) fn connect(consumers: &mut MultiMap<NodeId, NodeId>, consumer: NodeId, inputs: &[Input]) {
	for upstream in upstream_nodes(inputs) {
		consumers.insert(upstream, consumer);
	}
}

pub(crate) fn disconnect(consumers: &mut MultiMap<NodeId, NodeId>, consumer: NodeId, inputs: &[Input]) {
	for upstream in upstream_nodes(inputs) {
		consumers.remove(&upstream, &consumer);
	}
}

pub(crate) fn value_slots(inputs: &[Input]) -> impl Iterator<Item = ValueSlot> + '_ {
	inputs.iter().filter_map(|input| match *input {
		Input::Value(slot) => Some(slot),
		_ => None,
	})
}

pub(crate) fn scope_keys(inputs: &[Input]) -> impl Iterator<Item = IdentifierId> + '_ {
	inputs.iter().filter_map(|input| match *input {
		Input::Scope(key) => Some(key),
		_ => None,
	})
}

pub(crate) fn upstream_nodes(inputs: &[Input]) -> impl Iterator<Item = NodeId> + '_ {
	inputs.iter().filter_map(|input| match *input {
		Input::Node { node, .. } => Some(node),
		_ => None,
	})
}
