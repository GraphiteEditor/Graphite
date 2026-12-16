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
use super::registry::{AdapterEdge, ImplicitInput, Registry};
use crate::content_hash::ContentHash;
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, ValueCell, ValueRole, ValueSlot};
use crate::ir::{ImplementationId, IrIdentifierId, IrNodeId, IrNodeKind, ReflectedPath};
use crate::store::Snapshot;
use crate::types::TypeHandle;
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
		let builder = &mut *self.construction.builder;
		let node = match role {
			ValueRole::Parameter => builder.parameter(value.ty, document, cell),
			ValueRole::Constant => builder.constant(value.ty, value.payload.clone(), value.hash),
		};
		self.context.record_value(node);
		Ok(Some(node))
	}

	pub(crate) fn build_injected_value(&mut self, snapshot: Snapshot, slot: ValueSlot) -> Result<IrNodeId, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		Ok(self.build_adapter_constant(value.ty, value.hash, value.payload.clone()))
	}

	pub(crate) fn build_reflection(&mut self, reflected: ReflectedPath, reflected_type: TypeHandle) -> Result<IrNodeId, CompileErrorKind> {
		if reflected.reflection == Reflection::ContextDependencies {
			return self.build_output_dependencies(ContextUse::default(), &[]);
		}

		let visible_path_hash = self.construction.instance_tree.visible_path_hash(reflected.instance, reflected.node);
		let node = self.construction.builder.reflection(reflected, reflected_type, visible_path_hash);
		match reflected.reflection {
			Reflection::SourceId => self.context.record_source(node),
			Reflection::NodePath | Reflection::ContextDependencies => self.context.record_value(node),
		}
		Ok(node)
	}

	pub(crate) fn context_use(&mut self, snapshot: Snapshot, identifier: IdentifierId) -> ContextUse {
		let identifier = self.construction.translate_identifier(snapshot, identifier);
		self.typing.registry.context_use(identifier)
	}

	pub(crate) fn build_adapter_constant(&mut self, value_type: TypeHandle, hash: ContentHash, payload: Arc<dyn Any + Send + Sync>) -> IrNodeId {
		let node = self.construction.builder.constant(value_type, payload, hash);
		self.context.record_value(node);
		node
	}

	#[inline]
	pub(crate) fn plan_document_proto(&mut self, snapshot: Snapshot, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Result<Option<ProtoPlan>, CompileErrorKind> {
		let Some(inputs) = inputs.iter().copied().collect::<Option<Vec<IrNodeId>>>() else {
			return Ok(None);
		};

		let identifier = self.construction.translate_identifier(snapshot, identifier);
		self.plan_proto(identifier, inputs).map(Some)
	}

	#[inline]
	pub(crate) fn plan_proto(&mut self, identifier: IrIdentifierId, inputs: Vec<IrNodeId>) -> Result<ProtoPlan, CompileErrorKind> {
		let input_types: Vec<_> = inputs.iter().map(|&input| self.construction.node_type(input)).collect();
		let selection = self.typing.select(identifier, &input_types)?;

		Ok(ProtoPlan { identifier, selection, inputs })
	}

	#[inline]
	pub(crate) fn build_adapted_proto(&mut self, plan: &ProtoPlan, secondary_inputs: &[IrNodeId]) -> Result<IrNodeId, CompileErrorKind> {
		let registry = self.typing.registry;
		let mut unassigned = secondary_inputs;

		let mut adapted_inputs = Vec::with_capacity(plan.inputs.len());
		for ((input_index, &input), adapters) in (0..).zip(&plan.inputs).zip(plan.selection.input_adapters.iter()) {
			let mut adapted = input;
			for adapter in adapters.in_order() {
				let (own, rest) = unassigned.split_at(registry.secondary_inputs(adapter).len());
				unassigned = rest;
				if !self.accepts_secondary_inputs(adapter, own) {
					return Err(CompileErrorKind::MismatchedAdapterInput { input: input_index });
				}

				let mut inputs_of_adapter: Vec<IrNodeId> = std::iter::once(adapted).chain(own.iter().copied()).collect();
				adapted = self.build_proto(adapter.identifier, adapter.implementation, adapter.output, adapter.context_use, &mut inputs_of_adapter)?;
			}
			adapted_inputs.push(adapted);
		}
		let selection = &plan.selection;
		self.build_proto(plan.identifier, selection.implementation, selection.output, selection.context_use, &mut adapted_inputs)
	}

	fn accepts_secondary_inputs(&self, adapter: AdapterEdge, secondary_inputs: &[IrNodeId]) -> bool {
		if secondary_inputs.is_empty() {
			return true;
		}
		let Some(signature) = self.typing.registry.adapter_signature(adapter) else { return false };

		let declared_types = signature.inputs.iter().zip(&signature.concrete_inputs).skip(1);
		declared_types
			.zip(secondary_inputs)
			.all(|((&declared, &concrete), &provided)| !concrete || self.construction.node_type(provided) == declared)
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
		output: TypeHandle,
		context_use: ContextUse,
		inputs: &mut [IrNodeId],
	) -> Result<IrNodeId, CompileErrorKind> {
		let of_inputs = self.context.dependencies_of(inputs);
		self.nullify_inputs(inputs, context_use, of_inputs)?;

		let node = self.construction.builder.proto(identifier, implementation, output, inputs);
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
	pub(crate) fn identifier(&self) -> IrIdentifierId {
		self.identifier
	}

	pub(crate) fn has_secondary_inputs(&self) -> bool {
		self.selection.has_secondary_inputs
	}

	pub(crate) fn output(&self) -> TypeHandle {
		self.selection.output
	}

	pub(crate) fn input_types(&self) -> &Arc<[TypeHandle]> {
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
