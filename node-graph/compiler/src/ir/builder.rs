use super::{ImplementationId, IrArena, IrIdentifierId, IrInterner, IrNodeId, IrNodeKind, IrTypeId, Parameter, ReflectedPath};
use crate::content_hash::{ContentHash, ContentHasher};
use crate::description::Reflection;
use crate::ids::{DocumentId, NodeId, ValueCell};
use std::any::Any;
use std::hash::Hash;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct IrBuilder {
	interner: IrInterner,
	arena: IrArena,
}

impl IrBuilder {
	pub(crate) fn with_interner(interner: IrInterner) -> Self {
		Self { interner, arena: IrArena::default() }
	}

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

	pub(crate) fn reserve_nodes(&mut self, additional: usize) {
		self.arena.reserve(additional);
	}

	pub(crate) fn clear_nodes(&mut self) {
		self.arena.clear();
	}

	pub(crate) fn parameter(&mut self, ty: IrTypeId, document: DocumentId, cell: ValueCell) -> IrNodeId {
		let content_hash = ContentHash::of(&("Parameter", self.interner.type_hash(ty), document, cell));
		self.arena.intern(content_hash, ty, &[], |arena| arena.add_parameter(Parameter { document, cell }))
	}

	pub(crate) fn constant(&mut self, ty: IrTypeId, payload: Arc<dyn Any + Send + Sync>, value_hash: ContentHash) -> IrNodeId {
		let content_hash = ContentHash::of(&("Constant", self.interner.type_hash(ty), value_hash));
		self.arena.intern(content_hash, ty, &[], |arena| arena.add_constant(payload))
	}

	pub(crate) fn reflection(&mut self, reflection: Reflection, ty: IrTypeId, path: Box<[NodeId]>, adapted_input: Option<u32>) -> IrNodeId {
		let content_hash = ContentHash::of(&("Reflection", reflection, self.interner.type_hash(ty), &path, adapted_input));
		self.arena
			.intern(content_hash, ty, &[], |arena| arena.add_reflection(ReflectedPath { reflection, path, adapted_input }))
	}

	pub(crate) fn proto(&mut self, identifier: IrIdentifierId, implementation: ImplementationId, ty: IrTypeId, inputs: &[IrNodeId]) -> IrNodeId {
		let mut hasher = ContentHasher::default();
		("Proto", self.interner.identifier_hash(identifier), implementation, self.interner.type_hash(ty), inputs.len()).hash(&mut hasher);
		for &input in inputs {
			self.arena.content_hash(input).hash(&mut hasher);
		}
		let content_hash = hasher.finish_content();
		self.arena.intern(content_hash, ty, inputs, |_| IrNodeKind::Proto { identifier, implementation })
	}
}
