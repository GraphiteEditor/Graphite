use super::{ImplementationId, IrArena, IrIdentifierId, IrInterner, IrNodeId, IrNodeKind, Parameter, ReflectedPath};
use crate::content_hash::{ContentHash, ContentHasher};
use crate::description::Reflection;
use crate::ids::{DocumentId, NodeId, ValueCell};
use crate::types::TypeHandle;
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

	pub(crate) fn parameter(&mut self, ty: TypeHandle, document: DocumentId, cell: ValueCell) -> IrNodeId {
		let content_hash = ContentHash::of(&("Parameter", ty.content_hash(), document, cell));
		self.arena.intern(content_hash, ty, &[], |arena| arena.add_parameter(Parameter { document, cell }))
	}

	pub(crate) fn constant(&mut self, ty: TypeHandle, payload: Arc<dyn Any + Send + Sync>, value_hash: ContentHash) -> IrNodeId {
		let content_hash = ContentHash::of(&("Constant", ty.content_hash(), value_hash));
		self.arena.intern(content_hash, ty, &[], |arena| arena.add_constant(payload))
	}

	pub(crate) fn reflection(&mut self, reflection: Reflection, ty: TypeHandle, path: Box<[NodeId]>, adapted_input: Option<u32>) -> IrNodeId {
		let content_hash = ContentHash::of(&("Reflection", reflection, ty.content_hash(), &path, adapted_input));
		self.arena
			.intern(content_hash, ty, &[], |arena| arena.add_reflection(ReflectedPath { reflection, path, adapted_input }))
	}

	pub(crate) fn proto(&mut self, identifier: IrIdentifierId, implementation: ImplementationId, ty: TypeHandle, inputs: &[IrNodeId]) -> IrNodeId {
		let mut hasher = ContentHasher::default();
		("Proto", self.interner.identifier_hash(identifier), implementation, ty.content_hash(), inputs.len()).hash(&mut hasher);
		for &input in inputs {
			self.arena.content_hash(input).hash(&mut hasher);
		}
		let content_hash = hasher.finish_content();
		self.arena.intern(content_hash, ty, inputs, |_| IrNodeKind::Proto { identifier, implementation })
	}
}
