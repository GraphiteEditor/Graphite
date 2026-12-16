use crate::compile::instance_tree::InstanceTree;
use crate::compile::translation::IdTranslation;
use crate::ids::{IdentifierId, StoreId};
use crate::ir::{IrBuilder, IrIdentifierId, IrNodeId};
use crate::store::Snapshot;
use crate::types::TypeHandle;
use rustc_hash::FxHashMap;

pub(crate) struct IrConstruction<'a> {
	pub(crate) builder: &'a mut IrBuilder,
	pub(crate) translations: &'a mut FxHashMap<StoreId, IdTranslation>,
	pub(crate) instance_tree: &'a mut InstanceTree,
}

impl IrConstruction<'_> {
	pub(crate) fn translate_identifier(&mut self, snapshot: Snapshot, identifier: IdentifierId) -> IrIdentifierId {
		let translation = self.translations.entry(snapshot.store_id()).or_default();
		translation.identifier(identifier, snapshot, self.builder.interner_mut())
	}

	pub(crate) fn node_type(&self, node: IrNodeId) -> TypeHandle {
		self.builder.arena().node(node).ty
	}
}
