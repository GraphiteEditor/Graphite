mod builder;
mod interner;

pub use interner::IrType;

pub(crate) use builder::IrBuilder;
pub(crate) use interner::IrInterner;

use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{DocumentId, NodeId, ValueCell};
use rustc_hash::FxHashMap;
use std::any::Any;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IrNodeId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IrTypeId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IrNameId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IrIdentifierId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImplementationId(pub u32);

pub enum IrNodeKind {
	Proto { identifier: IrIdentifierId, implementation: ImplementationId },
	Parameter { document: DocumentId, cell: ValueCell },
	Constant { payload: Arc<dyn Any + Send + Sync> },
	Reflection { reflection: Reflection, path: Box<[NodeId]> },
}

pub struct IrNode {
	pub kind: IrNodeKind,
	pub ty: IrTypeId,
	pub content_hash: ContentHash,
	inputs: Range<u32>,
}

#[derive(Default)]
pub(crate) struct IrArena {
	nodes: Vec<IrNode>,
	inputs: Vec<IrNodeId>,
	ids: FxHashMap<ContentHash, IrNodeId>,
}

impl IrArena {
	fn intern(&mut self, kind: IrNodeKind, ty: IrTypeId, inputs: &[IrNodeId], content_hash: ContentHash) -> IrNodeId {
		if let Some(&id) = self.ids.get(&content_hash) {
			return id;
		}

		let id = IrNodeId(u32::try_from(self.nodes.len()).expect("fewer than 2^32 IR nodes"));
		debug_assert!(inputs.iter().all(|input| input.0 < id.0), "inputs come before the nodes reading them");

		let start = self.input_count();
		self.inputs.extend_from_slice(inputs);
		self.nodes.push(IrNode {
			kind,
			ty,
			content_hash,
			inputs: start..self.input_count(),
		});
		self.ids.insert(content_hash, id);
		id
	}

	pub(crate) fn node(&self, id: IrNodeId) -> &IrNode {
		&self.nodes[id.0 as usize]
	}

	pub(crate) fn inputs(&self, node: &IrNode) -> &[IrNodeId] {
		&self.inputs[node.inputs.start as usize..node.inputs.end as usize]
	}

	pub(crate) fn len(&self) -> usize {
		self.nodes.len()
	}

	fn reserve(&mut self, additional: usize) {
		self.nodes.reserve(additional);
		self.inputs.reserve(additional * 2);
		self.ids.reserve(additional);
	}

	fn clear(&mut self) {
		self.nodes.clear();
		self.inputs.clear();
		self.ids.clear();
	}

	fn input_count(&self) -> u32 {
		u32::try_from(self.inputs.len()).expect("fewer than 2^32 IR inputs")
	}
}
