use super::multimap::MultiMap;
use crate::content_hash::ContentHash;
use crate::description::{PathReporting, Reflection};
use crate::ids::{ContextNameId, Generation, IdentifierId, Link, NetworkId, NodeId, ValueRole, ValueSlot};
use crate::types::TypeHandle;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Implementation {
	ProtoNode(IdentifierId),
	Network(NetworkId),
	Linked { link: Link, transparent: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Input {
	Node { node: NodeId, output: u32 },
	Value(ValueSlot),
	Import { index: u32 },
	Scope(IdentifierId),
	Reflection { reflection: Reflection, ty: TypeHandle },
}

#[derive(Debug)]
pub(crate) struct NodeAttributes {
	pub(crate) call_argument: TypeHandle,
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

pub(crate) fn role_in(constant_inputs: u64, index: u32) -> ValueRole {
	let is_constant = constant_inputs.checked_shr(index).is_some_and(|bits| bits & 1 == 1);
	if is_constant { ValueRole::Constant } else { ValueRole::Parameter }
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

impl Node {
	pub(crate) fn read_inputs(&self) -> &[Input] {
		if self.attributes.visible { &self.inputs } else { self.inputs.get(..1).unwrap_or_default() }
	}
}

#[derive(Debug, Default)]
pub(crate) struct Network {
	pub(crate) nodes: FxHashMap<NodeId, Node>,
	pub(crate) exports: Vec<Input>,
	pub(crate) scope_injections: FxHashMap<IdentifierId, Injection>,
	pub(crate) consumers: MultiMap<NodeId, NodeId>,
	pub(crate) constant_imports: u64,
	pub(crate) path_reporting: PathReporting,
	pub(crate) hash: Option<ContentHash>,
	pub(crate) rehashed_at: Generation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Injection {
	Node { node: NodeId, ty: TypeHandle },
	Value(ValueSlot),
}

impl Injection {
	pub(crate) fn node(self) -> Option<NodeId> {
		match self {
			Injection::Node { node, .. } => Some(node),
			Injection::Value(_) => None,
		}
	}
}

impl Network {
	pub(crate) fn injects(&self, node: NodeId) -> bool {
		self.injected_nodes().any(|injected| injected == node)
	}

	pub(crate) fn injected_nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
		self.scope_injections.values().filter_map(|injection| injection.node())
	}

	pub(crate) fn injected_values(&self) -> impl Iterator<Item = ValueSlot> + '_ {
		self.scope_injections.values().filter_map(|injection| match *injection {
			Injection::Value(slot) => Some(slot),
			Injection::Node { .. } => None,
		})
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

pub(crate) fn upstream_nodes(inputs: &[Input]) -> impl Iterator<Item = NodeId> + '_ {
	inputs.iter().filter_map(|input| match *input {
		Input::Node { node, .. } => Some(node),
		_ => None,
	})
}
