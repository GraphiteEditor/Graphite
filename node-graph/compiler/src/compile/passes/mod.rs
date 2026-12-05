mod coercion;
mod construction;
mod typing;

pub(crate) use coercion::CoercionCache;
pub(crate) use construction::IrConstruction;
pub(crate) use typing::{SelectionCache, Typing};

use super::output::{CompileError, CompileErrorKind};
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, NetworkLocation, NodeId, TypeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::IrNodeId;
use crate::store::Snapshot;

pub(crate) struct Passes<'a> {
	pub(crate) construction: IrConstruction<'a>,
	pub(crate) typing: Typing<'a>,
	pub(crate) errors: Vec<CompileError>,
}

impl Passes<'_> {
	pub(crate) fn report(&mut self, document: DocumentId, network: NetworkLocation, reading_node: Option<NodeId>, kind: CompileErrorKind) {
		self.errors.push(CompileError {
			document,
			network,
			reading_node,
			kind,
		});
	}

	pub(crate) fn build_value(&mut self, snapshot: Snapshot, document: DocumentId, slot: ValueSlot, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		let value_type = self.construction.translate_type(snapshot, value.ty);
		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), value_type);

		let builder = &mut *self.construction.builder;
		Ok(Some(match role {
			ValueRole::Parameter => builder.parameter(ty, document, cell),
			ValueRole::Constant => builder.constant(ty, value.payload.clone(), value.hash),
		}))
	}

	pub(crate) fn build_reflection(&mut self, snapshot: Snapshot, reflection: Reflection, ty: TypeId, path: Box<[NodeId]>) -> IrNodeId {
		let reflected_type = self.construction.translate_type(snapshot, ty);
		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), reflected_type);
		self.construction.builder.reflection(reflection, ty, path)
	}

	pub(crate) fn build_proto(&mut self, snapshot: Snapshot, identifier: IdentifierId, call_argument: TypeId, inputs: &[Option<IrNodeId>]) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let Some(inputs) = inputs.iter().copied().collect::<Option<Vec<IrNodeId>>>() else {
			return Ok(None);
		};

		let identifier = self.construction.translate_identifier(snapshot, identifier);
		let call_argument = self.construction.translate_type(snapshot, call_argument);
		let input_types: Vec<_> = inputs.iter().map(|&input| self.construction.node_type(input)).collect();
		let selection = self.typing.select(self.construction.interner_mut(), identifier, call_argument, &input_types)?;

		let builder = &mut *self.construction.builder;
		let adapted_inputs: Vec<IrNodeId> = inputs
			.iter()
			.zip(selection.input_adapters.iter())
			.map(|(&input, adapters)| {
				adapters
					.in_order()
					.fold(input, |adapted, adapter| builder.proto(adapter.identifier, adapter.implementation, adapter.node_type, &[adapted]))
			})
			.collect();
		Ok(Some(builder.proto(identifier, selection.implementation, selection.node_type, &adapted_inputs)))
	}
}
