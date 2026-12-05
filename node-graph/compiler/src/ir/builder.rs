use super::{ImplementationId, IrArena, IrIdentifierId, IrInterner, IrNodeId, IrNodeKind, IrTypeId};
use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{DocumentId, NodeId, ValueCell};
use std::any::Any;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct IrBuilder {
	interner: IrInterner,
	arena: IrArena,
}

impl IrBuilder {
	pub(crate) fn interner(&self) -> &IrInterner {
		&self.interner
	}

	pub(crate) fn interner_mut(&mut self) -> &mut IrInterner {
		&mut self.interner
	}

	pub(crate) fn arena(&self) -> &IrArena {
		&self.arena
	}

	pub(crate) fn node_count(&self) -> usize {
		self.arena.len()
	}

	pub(crate) fn clear_nodes(&mut self) {
		self.arena.clear();
	}

	pub(crate) fn parameter(&mut self, ty: IrTypeId, document: DocumentId, cell: ValueCell) -> IrNodeId {
		let content_hash = ContentHash::of(&("Parameter", self.interner.type_hash(ty), document, cell));
		self.arena.intern(IrNodeKind::Parameter { document, cell }, ty, &[], content_hash)
	}

	pub(crate) fn constant(&mut self, ty: IrTypeId, payload: Arc<dyn Any + Send + Sync>, value_hash: ContentHash) -> IrNodeId {
		let content_hash = ContentHash::of(&("Constant", self.interner.type_hash(ty), value_hash));
		self.arena.intern(IrNodeKind::Constant { payload }, ty, &[], content_hash)
	}

	pub(crate) fn reflection(&mut self, reflection: Reflection, ty: IrTypeId, path: Box<[NodeId]>) -> IrNodeId {
		let content_hash = ContentHash::of(&("Reflection", reflection, self.interner.type_hash(ty), &path));
		self.arena.intern(IrNodeKind::Reflection { reflection, path }, ty, &[], content_hash)
	}

	pub(crate) fn proto(&mut self, identifier: IrIdentifierId, implementation: ImplementationId, ty: IrTypeId, inputs: &[IrNodeId]) -> IrNodeId {
		let input_hashes: Vec<ContentHash> = inputs.iter().map(|&input| self.arena.node(input).content_hash).collect();
		let content_hash = ContentHash::of(&("Proto", self.interner.identifier_hash(identifier), implementation, self.interner.type_hash(ty), input_hashes));
		self.arena.intern(IrNodeKind::Proto { identifier, implementation }, ty, inputs, content_hash)
	}
}
