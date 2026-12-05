mod coercion;
mod construction;
mod typing;

pub(crate) use coercion::CoercionCache;
pub(crate) use construction::IrConstruction;
pub(crate) use typing::{SelectionCache, Typing};

use super::output::{CompileError, CompileErrorKind};
use super::registry::{AdapterInput, Registry};
use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, NetworkLocation, NodeId, TypeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::{IrIdentifierId, IrNodeId, IrTypeId};
use crate::store::Snapshot;
use std::any::Any;
use std::sync::Arc;
use typing::Selection;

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
		self.build_adapter_reflection(reflection, reflected_type, path, None)
	}

	pub(crate) fn build_adapter_reflection(&mut self, reflection: Reflection, reflected_type: IrTypeId, path: Box<[NodeId]>, adapted_input: Option<u32>) -> IrNodeId {
		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), reflected_type);
		self.construction.builder.reflection(reflection, ty, path, adapted_input)
	}

	pub(crate) fn build_adapter_constant(&mut self, value_type: IrTypeId, hash: ContentHash, payload: Arc<dyn Any + Send + Sync>) -> IrNodeId {
		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), value_type);
		self.construction.builder.constant(ty, payload, hash)
	}

	#[inline]
	pub(crate) fn plan_proto(&mut self, snapshot: Snapshot, identifier: IdentifierId, call_argument: TypeId, inputs: &[Option<IrNodeId>]) -> Result<Option<ProtoPlan>, CompileErrorKind> {
		let Some(inputs) = inputs.iter().copied().collect::<Option<Vec<IrNodeId>>>() else {
			return Ok(None);
		};

		let identifier = self.construction.translate_identifier(snapshot, identifier);
		let call_argument = self.construction.translate_type(snapshot, call_argument);
		let input_types: Vec<_> = inputs.iter().map(|&input| self.construction.node_type(input)).collect();
		let selection = self.typing.select(self.construction.interner_mut(), identifier, call_argument, &input_types)?;

		Ok(Some(ProtoPlan { identifier, selection, inputs }))
	}

	#[inline]
	pub(crate) fn build_planned(&mut self, plan: &ProtoPlan, adapter_secondary_inputs: &[Vec<IrNodeId>]) -> IrNodeId {
		let builder = &mut *self.construction.builder;
		let mut secondary_inputs = adapter_secondary_inputs.iter();

		let adapted_inputs: Vec<IrNodeId> = plan
			.inputs
			.iter()
			.zip(plan.selection.input_adapters.iter())
			.map(|(&input, adapters)| {
				adapters.in_order().fold(input, |adapted, adapter| {
					let adapter_inputs: Vec<IrNodeId> = std::iter::once(adapted).chain(secondary_inputs.next().into_iter().flatten().copied()).collect();
					builder.proto(adapter.identifier, adapter.implementation, adapter.node_type, &adapter_inputs)
				})
			})
			.collect();
		builder.proto(plan.identifier, plan.selection.implementation, plan.selection.node_type, &adapted_inputs)
	}
}

impl<'a> Passes<'a> {
	#[inline]
	pub(crate) fn planned_adapter_inputs(&self, plan: &ProtoPlan) -> Vec<(u32, &'a [AdapterInput])> {
		let registry: &'a Registry = self.typing.registry;
		let requests = || {
			(0..)
				.zip(plan.selection.input_adapters.iter())
				.flat_map(|(input_index, adapters)| adapters.in_order().map(move |adapter| (input_index, adapter)))
				.map(|(input_index, adapter)| (input_index, registry.adapter(adapter.identifier).map_or(&[][..], |adapter| &adapter.secondary_inputs[..])))
		};

		if !requests().any(|(_, inputs)| !inputs.is_empty()) {
			return Vec::new();
		}
		requests().collect()
	}
}

pub(crate) struct ProtoPlan {
	identifier: IrIdentifierId,
	selection: Selection,
	inputs: Vec<IrNodeId>,
}

impl ProtoPlan {
	pub(crate) fn needs_adapter_inputs(&self) -> bool {
		self.selection.needs_adapter_inputs
	}
}
