use crate::content_hash::ContentHash;
use crate::description::{Reflection, TypeDescription};
use crate::ir::{ImplementationId, IrIdentifierId, IrInterner, IrType, IrTypeId};
use crate::registry::{AdapterDescription, AdapterInputDescription, AdapterKind, RegistryDescription};
use rustc_hash::FxHashMap;
use std::any::Any;
use std::sync::Arc;

pub(crate) struct Signature {
	pub(crate) implementation: ImplementationId,
	pub(crate) call_argument: IrTypeId,
	pub(crate) inputs: Box<[IrTypeId]>,
	pub(crate) output: IrTypeId,
}

pub(crate) enum AdapterInput {
	Scope(Arc<str>),
	Value { ty: IrTypeId, hash: ContentHash, payload: Arc<dyn Any + Send + Sync> },
	Reflection { reflection: Reflection, ty: IrTypeId },
}

pub(crate) struct Adapter {
	pub(crate) kind: AdapterKind,
	pub(crate) secondary_inputs: Box<[AdapterInput]>,
}

#[derive(Clone, Copy)]
pub(crate) struct AdapterIndex(u32);

#[derive(Clone, Copy)]
pub(crate) struct AdapterEdge {
	pub(crate) identifier: IrIdentifierId,
	pub(crate) kind: AdapterKind,
	pub(crate) adapter: AdapterIndex,
	pub(crate) implementation: ImplementationId,
	pub(crate) output: IrTypeId,
	pub(crate) node_type: IrTypeId,
}

pub(crate) struct Registry {
	pub(crate) context: IrTypeId,
	pub(crate) unit_type: IrTypeId,
	signatures: FxHashMap<IrIdentifierId, Vec<Signature>>,
	adapters: Vec<Adapter>,
	adapter_edges: FxHashMap<IrTypeId, Vec<AdapterEdge>>,
}

impl Registry {
	pub(crate) fn new(description: &RegistryDescription, interner: &mut IrInterner) -> Self {
		let mut signatures: FxHashMap<IrIdentifierId, Vec<Signature>> = FxHashMap::default();
		for (index, signature) in (0..).zip(&description.signatures) {
			let identifier = interner.intern_identifier(&signature.identifier);
			signatures.entry(identifier).or_default().push(Signature {
				implementation: ImplementationId(index),
				call_argument: interner.intern_description(&signature.call_argument),
				inputs: signature.inputs.iter().map(|input| interner.intern_description(input)).collect(),
				output: interner.intern_description(&signature.output),
			});
		}

		let (adapter_identifiers, adapters): (Vec<IrIdentifierId>, Vec<Adapter>) = description
			.nodes
			.iter()
			.filter_map(|node| Some((interner.intern_identifier(&node.identifier), intern_adapter(node.adapter.as_ref()?, interner))))
			.unzip();
		let adapter_edges = index_adapter_edges(&signatures, &adapter_identifiers, &adapters, interner);

		Self {
			context: interner.intern_description(&description.context),
			unit_type: interner.intern_description(&TypeDescription::Concrete("()".to_string())),
			signatures,
			adapters,
			adapter_edges,
		}
	}

	pub(crate) fn value_node_type(&self, interner: &mut IrInterner, value_type: IrTypeId) -> IrTypeId {
		interner.function(self.context, value_type)
	}

	pub(crate) fn signatures(&self, identifier: IrIdentifierId) -> &[Signature] {
		self.signatures.get(&identifier).map_or(&[], Vec::as_slice)
	}

	pub(crate) fn secondary_inputs(&self, edge: AdapterEdge) -> &[AdapterInput] {
		&self.adapters[edge.adapter.0 as usize].secondary_inputs
	}

	pub(crate) fn adapter_edges_from(&self, wire: IrTypeId) -> &[AdapterEdge] {
		self.adapter_edges.get(&wire).map_or(&[], Vec::as_slice)
	}
}

fn intern_adapter(description: &AdapterDescription, interner: &mut IrInterner) -> Adapter {
	let secondary_inputs = description
		.secondary_inputs
		.iter()
		.map(|input| match input {
			AdapterInputDescription::Scope(key) => AdapterInput::Scope(key.as_str().into()),
			AdapterInputDescription::Value(value) => AdapterInput::Value {
				ty: interner.intern_description(&value.ty),
				hash: value.hash,
				payload: value.payload.clone(),
			},
			AdapterInputDescription::Reflection { reflection, ty } => AdapterInput::Reflection {
				reflection: *reflection,
				ty: interner.intern_description(ty),
			},
		})
		.collect();

	Adapter {
		kind: description.kind,
		secondary_inputs,
	}
}

fn index_adapter_edges(
	signatures: &FxHashMap<IrIdentifierId, Vec<Signature>>,
	adapter_identifiers: &[IrIdentifierId],
	adapters: &[Adapter],
	interner: &mut IrInterner,
) -> FxHashMap<IrTypeId, Vec<AdapterEdge>> {
	let mut edges: FxHashMap<IrTypeId, Vec<AdapterEdge>> = FxHashMap::default();

	for (index, (&identifier, adapter)) in (0..).zip(adapter_identifiers.iter().zip(adapters)) {
		for signature in signatures.get(&identifier).into_iter().flatten() {
			let Some((&adapted_input, secondary_inputs)) = signature.inputs.split_first() else { continue };
			if secondary_inputs.len() != adapter.secondary_inputs.len() {
				continue;
			}
			let IrType::Function { output: adapted_wire, .. } = interner.ty(adapted_input) else { continue };
			if adapted_wire == signature.output {
				continue;
			}

			edges.entry(adapted_wire).or_default().push(AdapterEdge {
				identifier,
				kind: adapter.kind,
				adapter: AdapterIndex(index),
				implementation: signature.implementation,
				output: signature.output,
				node_type: interner.function(signature.call_argument, signature.output),
			});
		}
	}

	for wire_edges in edges.values_mut() {
		wire_edges.sort_unstable_by_key(|edge| edge.implementation.0);
	}
	edges
}
