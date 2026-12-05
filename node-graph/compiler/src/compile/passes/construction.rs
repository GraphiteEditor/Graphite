use crate::compile::output::CompileErrorKind;
use crate::compile::translation::IdTranslation;
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, NodeId, StoreId, TypeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::{IrBuilder, IrNodeId};
use crate::store::Snapshot;
use rustc_hash::FxHashMap;

pub(crate) struct IrConstruction<'a> {
	pub(crate) builder: &'a mut IrBuilder,
	pub(crate) translations: &'a mut FxHashMap<StoreId, IdTranslation>,
}

impl IrConstruction<'_> {
	pub(crate) fn value(&mut self, snapshot: Snapshot, document: DocumentId, slot: ValueSlot, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		let translation = self.translations.entry(snapshot.store_id()).or_default();
		let ty = translation.ty(value.ty, snapshot, self.builder.interner_mut());

		Ok(Some(match role {
			ValueRole::Parameter => self.builder.parameter(ty, document, cell),
			ValueRole::Constant => self.builder.constant(ty, value.payload.clone(), value.hash),
		}))
	}

	pub(crate) fn reflection(&mut self, snapshot: Snapshot, reflection: Reflection, ty: TypeId, path: Box<[NodeId]>) -> IrNodeId {
		let translation = self.translations.entry(snapshot.store_id()).or_default();
		let ty = translation.ty(ty, snapshot, self.builder.interner_mut());
		self.builder.reflection(reflection, ty, path)
	}

	pub(crate) fn proto(&mut self, snapshot: Snapshot, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let inputs: Vec<IrNodeId> = inputs.iter().copied().collect::<Option<_>>()?;
		let translation = self.translations.entry(snapshot.store_id()).or_default();
		let identifier = translation.identifier(identifier, snapshot, self.builder.interner_mut());
		Some(self.builder.proto(identifier, &inputs))
	}
}
