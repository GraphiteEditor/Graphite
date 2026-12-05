use crate::compile::translation::IdTranslation;
use crate::ids::{IdentifierId, StoreId, TypeId};
use crate::ir::{IrBuilder, IrIdentifierId, IrInterner, IrNodeId, IrTypeId};
use crate::store::Snapshot;
use rustc_hash::FxHashMap;

pub(crate) struct IrConstruction<'a> {
	pub(crate) builder: &'a mut IrBuilder,
	pub(crate) translations: &'a mut FxHashMap<StoreId, IdTranslation>,
}

impl IrConstruction<'_> {
	pub(crate) fn translate_type(&mut self, snapshot: Snapshot, ty: TypeId) -> IrTypeId {
		let translation = self.translations.entry(snapshot.store_id()).or_default();
		translation.ty(ty, snapshot, self.builder.interner_mut())
	}

	pub(crate) fn translate_identifier(&mut self, snapshot: Snapshot, identifier: IdentifierId) -> IrIdentifierId {
		let translation = self.translations.entry(snapshot.store_id()).or_default();
		translation.identifier(identifier, snapshot, self.builder.interner_mut())
	}

	pub(crate) fn node_type(&self, node: IrNodeId) -> IrTypeId {
		self.builder.arena().node(node).ty
	}

	pub(crate) fn interner_mut(&mut self) -> &mut IrInterner {
		self.builder.interner_mut()
	}
}
