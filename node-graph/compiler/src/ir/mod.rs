mod builder;
mod interner;

pub(crate) use builder::IrBuilder;
pub(crate) use interner::IrInterner;

use crate::compile::InstancePathId;
use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{DocumentId, NodeId, ValueCell};
use crate::types::TypeHandle;
use rustc_hash::FxHashMap;
use std::any::Any;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IrNodeId(u32);

impl std::fmt::Display for IrNodeId {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		self.0.fmt(formatter)
	}
}

impl IrNodeId {
	pub(crate) fn index(self) -> usize {
		self.0 as usize
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IrIdentifierId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImplementationId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParameterId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ConstantId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReflectionId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrNodeKind {
	Proto { identifier: IrIdentifierId, implementation: ImplementationId },
	Parameter(ParameterId),
	Constant(ConstantId),
	Reflection(ReflectionId),
}

pub struct IrNode {
	pub kind: IrNodeKind,
	pub ty: TypeHandle,
	input_start: u32,
	input_count: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parameter {
	pub document: DocumentId,
	pub cell: ValueCell,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReflectedPath {
	pub reflection: Reflection,
	pub instance: InstancePathId,
	pub node: Option<NodeId>,
	pub adapted_input: Option<u32>,
}

#[derive(Default)]
pub(crate) struct IrArena {
	nodes: Vec<IrNode>,
	content_hashes: Vec<ContentHash>,
	inputs: Vec<IrNodeId>,
	parameters: Vec<Parameter>,
	constants: Vec<Arc<dyn Any + Send + Sync>>,
	reflections: Vec<ReflectedPath>,
	ids: FxHashMap<ContentHash, IrNodeId>,
}

impl IrArena {
	fn intern(&mut self, content_hash: ContentHash, ty: TypeHandle, inputs: &[IrNodeId], kind: impl FnOnce(&mut Self) -> IrNodeKind) -> IrNodeId {
		if let Some(&id) = self.ids.get(&content_hash) {
			return id;
		}

		let id = IrNodeId(index_u32(self.nodes.len()));
		debug_assert!(inputs.iter().all(|input| input.0 < id.0), "inputs come before the nodes reading them");

		let input_start = index_u32(self.inputs.len());
		self.inputs.extend_from_slice(inputs);
		let kind = kind(self);
		self.nodes.push(IrNode {
			kind,
			ty,
			input_start,
			input_count: index_u32(inputs.len()),
		});
		self.content_hashes.push(content_hash);
		self.ids.insert(content_hash, id);
		id
	}

	fn add_parameter(&mut self, parameter: Parameter) -> IrNodeKind {
		self.parameters.push(parameter);
		IrNodeKind::Parameter(ParameterId(index_u32(self.parameters.len() - 1)))
	}

	fn add_constant(&mut self, payload: Arc<dyn Any + Send + Sync>) -> IrNodeKind {
		self.constants.push(payload);
		IrNodeKind::Constant(ConstantId(index_u32(self.constants.len() - 1)))
	}

	fn add_reflection(&mut self, reflected: ReflectedPath) -> IrNodeKind {
		self.reflections.push(reflected);
		IrNodeKind::Reflection(ReflectionId(index_u32(self.reflections.len() - 1)))
	}

	pub(crate) fn node(&self, id: IrNodeId) -> &IrNode {
		&self.nodes[id.0 as usize]
	}

	pub(crate) fn get(&self, id: IrNodeId) -> Option<&IrNode> {
		self.nodes.get(id.0 as usize)
	}

	pub(crate) fn content_hash(&self, id: IrNodeId) -> ContentHash {
		self.content_hashes[id.0 as usize]
	}

	pub(crate) fn inputs(&self, node: &IrNode) -> &[IrNodeId] {
		let start = node.input_start as usize;
		&self.inputs[start..start + node.input_count as usize]
	}

	pub(crate) fn parameter(&self, id: ParameterId) -> Parameter {
		self.parameters[id.0 as usize]
	}

	pub(crate) fn constant(&self, id: ConstantId) -> &Arc<dyn Any + Send + Sync> {
		&self.constants[id.0 as usize]
	}

	pub(crate) fn reflection(&self, id: ReflectionId) -> &ReflectedPath {
		&self.reflections[id.0 as usize]
	}

	pub(crate) fn len(&self) -> usize {
		self.nodes.len()
	}

	fn reserve(&mut self, additional: usize) {
		self.nodes.reserve(additional);
		self.content_hashes.reserve(additional);
		self.inputs.reserve(additional * 2);
		self.ids.reserve(additional);
	}

	fn clear(&mut self) {
		self.nodes.clear();
		self.content_hashes.clear();
		self.inputs.clear();
		self.parameters.clear();
		self.constants.clear();
		self.reflections.clear();
		self.ids.clear();
	}
}

fn index_u32(index: usize) -> u32 {
	u32::try_from(index).expect("IR tables stay below 2^32 entries")
}
