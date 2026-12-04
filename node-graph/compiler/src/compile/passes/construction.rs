use crate::compile::output::CompileErrorKind;
use crate::compile::translation::IdTranslation;
use crate::description::Reflection;
use crate::ids::{IdentifierId, NodeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::{IrBuilder, IrNodeId};
use crate::store::Snapshot;

pub(crate) struct IrConstruction<'a> {
	pub(crate) builder: &'a mut IrBuilder,
	pub(crate) translation: &'a mut IdTranslation,
}

impl IrConstruction<'_> {
	pub(crate) fn value(&mut self, snapshot: &Snapshot, slot: ValueSlot, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		let ty = self.translation.ty(value.ty, snapshot, self.builder.interner_mut());

		Ok(Some(match role {
			ValueRole::Parameter => self.builder.parameter(ty, cell),
			ValueRole::Constant => self.builder.constant(ty, value.payload.clone(), value.hash),
		}))
	}

	pub(crate) fn reflection(&mut self, reflection: Reflection, path: Box<[NodeId]>) -> IrNodeId {
		self.builder.reflection(reflection, path)
	}

	pub(crate) fn proto(&mut self, snapshot: &Snapshot, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let inputs: Vec<IrNodeId> = inputs.iter().copied().collect::<Option<_>>()?;
		let identifier = self.translation.identifier(identifier, snapshot, self.builder.interner_mut());
		Some(self.builder.proto(identifier, &inputs))
	}
}
