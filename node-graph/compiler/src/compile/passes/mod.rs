mod coercion;
mod construction;
mod context;
mod nullification;
mod typing;

pub(crate) use coercion::CoercionCache;
pub(crate) use construction::IrConstruction;
pub(crate) use context::ContextAnalysis;
pub(crate) use nullification::ModificationConstants;
pub(crate) use typing::{SelectionCache, Typing};

use super::context::ContextUse;
use super::output::{CompileError, CompileErrorKind};
use super::registry::{ImplicitInput, Registry};
use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, NodeId, TypeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::{ImplementationId, IrIdentifierId, IrNodeId, IrNodeKind, IrTypeId};
use crate::store::Snapshot;
use std::any::Any;
use std::sync::Arc;
use typing::Selection;

pub(crate) struct Passes<'a> {
	pub(crate) construction: IrConstruction<'a>,
	pub(crate) typing: Typing<'a>,
	pub(crate) context: &'a mut ContextAnalysis,
	pub(crate) modification_constants: &'a mut ModificationConstants,
	pub(crate) errors: Vec<CompileError>,
	pub(crate) warnings: Vec<CompileError>,
}

impl Passes<'_> {
	pub(crate) fn build_value(&mut self, snapshot: Snapshot, document: DocumentId, slot: ValueSlot, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		let value_type = self.construction.translate_type(snapshot, value.ty);
		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), value_type);

		let builder = &mut *self.construction.builder;
		let node = match role {
			ValueRole::Parameter => builder.parameter(ty, document, cell),
			ValueRole::Constant => builder.constant(ty, value.payload.clone(), value.hash),
		};
		self.context.record_value(node);
		Ok(Some(node))
	}

	pub(crate) fn build_injected_value(&mut self, snapshot: Snapshot, slot: ValueSlot) -> Result<IrNodeId, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		let value_type = self.construction.translate_type(snapshot, value.ty);
		Ok(self.build_adapter_constant(value_type, value.hash, value.payload.clone()))
	}

	pub(crate) fn build_reflection(&mut self, snapshot: Snapshot, reflection: Reflection, ty: TypeId, path: Box<[NodeId]>) -> Result<IrNodeId, CompileErrorKind> {
		let reflected_type = self.construction.translate_type(snapshot, ty);
		self.build_adapter_reflection(reflection, reflected_type, path, None)
	}

	pub(crate) fn build_adapter_reflection(&mut self, reflection: Reflection, reflected_type: IrTypeId, path: Box<[NodeId]>, adapted_input: Option<u32>) -> Result<IrNodeId, CompileErrorKind> {
		if reflection == Reflection::ContextDependencies {
			return self.build_output_dependencies(ContextUse::default(), &[]);
		}

		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), reflected_type);
		let node = self.construction.builder.reflection(reflection, ty, path, adapted_input);
		match reflection {
			Reflection::SourceId => self.context.record_source(node),
			Reflection::NodePath | Reflection::ContextDependencies => self.context.record_value(node),
		}
		Ok(node)
	}

	pub(crate) fn context_use(&mut self, snapshot: Snapshot, identifier: IdentifierId) -> ContextUse {
		let identifier = self.construction.translate_identifier(snapshot, identifier);
		self.typing.registry.context_use(identifier)
	}

	pub(crate) fn build_adapter_constant(&mut self, value_type: IrTypeId, hash: ContentHash, payload: Arc<dyn Any + Send + Sync>) -> IrNodeId {
		let ty = self.typing.registry.value_node_type(self.construction.interner_mut(), value_type);
		let node = self.construction.builder.constant(ty, payload, hash);
		self.context.record_value(node);
		node
	}

	#[inline]
	pub(crate) fn plan_proto(&mut self, snapshot: Snapshot, identifier: IdentifierId, call_argument: TypeId, inputs: &[Option<IrNodeId>]) -> Result<Option<ProtoPlan>, CompileErrorKind> {
		let Some(inputs) = inputs.iter().copied().collect::<Option<Vec<IrNodeId>>>() else {
			return Ok(None);
		};

		let identifier = self.construction.translate_identifier(snapshot, identifier);
		let call_argument = self.construction.translate_type(snapshot, call_argument);
		self.plan_ir(identifier, call_argument, inputs).map(Some)
	}

	#[inline]
	pub(crate) fn plan_ir(&mut self, identifier: IrIdentifierId, call_argument: IrTypeId, inputs: Vec<IrNodeId>) -> Result<ProtoPlan, CompileErrorKind> {
		let input_types: Vec<_> = inputs.iter().map(|&input| self.construction.node_type(input)).collect();
		let selection = self.typing.select(self.construction.interner_mut(), identifier, call_argument, &input_types)?;

		Ok(ProtoPlan { identifier, selection, inputs })
	}

	#[inline]
	pub(crate) fn build_planned(&mut self, plan: &ProtoPlan, secondary_inputs: &[IrNodeId]) -> Result<IrNodeId, CompileErrorKind> {
		let registry = self.typing.registry;
		let mut unassigned = secondary_inputs;

		let mut adapted_inputs = Vec::with_capacity(plan.inputs.len());
		for (&input, adapters) in plan.inputs.iter().zip(plan.selection.input_adapters.iter()) {
			let mut adapted = input;
			for adapter in adapters.in_order() {
				let (own, rest) = unassigned.split_at(registry.secondary_inputs(adapter).len());
				unassigned = rest;
				let mut inputs_of_adapter: Vec<IrNodeId> = std::iter::once(adapted).chain(own.iter().copied()).collect();
				adapted = self.build_proto(adapter.identifier, adapter.implementation, adapter.node_type, adapter.context_use, &mut inputs_of_adapter)?;
			}
			adapted_inputs.push(adapted);
		}
		let selection = &plan.selection;
		self.build_proto(plan.identifier, selection.implementation, selection.node_type, selection.context_use, &mut adapted_inputs)
	}

	pub(crate) fn is_compile_time_constant(&self, mut node: IrNodeId) -> bool {
		let arena = self.construction.builder.arena();
		loop {
			let ir_node = arena.node(node);
			match ir_node.kind {
				IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => return true,
				IrNodeKind::Parameter(_) => return false,
				IrNodeKind::Proto { identifier, .. } => {
					let Some(&forwarded) = arena.inputs(ir_node).first().filter(|_| self.typing.registry.forwards_input(identifier)) else {
						return false;
					};
					node = forwarded;
				}
			}
		}
	}

	pub(crate) fn reads_forbidden_context(&self, plan: &ProtoPlan, node: IrNodeId) -> bool {
		let forbidden_reads = plan.selection.context_use.forbidden_reads;
		!self.context.analysis(node).dependencies.features.intersection(forbidden_reads).is_empty()
	}

	#[inline]
	fn build_proto(
		&mut self,
		identifier: IrIdentifierId,
		implementation: ImplementationId,
		node_type: IrTypeId,
		context_use: ContextUse,
		inputs: &mut [IrNodeId],
	) -> Result<IrNodeId, CompileErrorKind> {
		let of_inputs = self.context.dependencies_of(inputs);
		self.nullify_inputs(inputs, context_use, of_inputs)?;

		let node = self.construction.builder.proto(identifier, implementation, node_type, inputs);
		self.context.record_proto(node, context_use, of_inputs);
		Ok(node)
	}
}

pub(crate) struct ProtoPlan {
	identifier: IrIdentifierId,
	selection: Selection,
	inputs: Vec<IrNodeId>,
}

impl ProtoPlan {
	pub(crate) fn has_secondary_inputs(&self) -> bool {
		self.selection.has_secondary_inputs
	}

	pub(crate) fn node_type(&self) -> IrTypeId {
		self.selection.node_type
	}

	pub(crate) fn input_types(&self) -> &Arc<[IrTypeId]> {
		&self.selection.input_types
	}

	pub(crate) fn secondary_inputs<'plan>(&'plan self, registry: &'plan Registry) -> impl Iterator<Item = (u32, &'plan ImplicitInput)> + 'plan {
		(0..).zip(self.selection.input_adapters.iter()).flat_map(move |(input_index, adapters)| {
			adapters
				.in_order()
				.flat_map(move |adapter| registry.secondary_inputs(adapter).iter().map(move |input| (input_index, input)))
		})
	}
}
