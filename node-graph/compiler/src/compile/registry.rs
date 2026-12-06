use super::context::{ContextFeatureNames, ContextUse};
use crate::content_hash::ContentHash;
use crate::description::{Reflection, TypeDescription};
use crate::ir::{ImplementationId, IrIdentifierId, IrInterner, IrType, IrTypeId};
use crate::registry::{AdapterDescription, AdapterKind, GlobalInjectionDescription, ImplicitInputDescription, ModificationBuilder, RegistryDescription};
use rustc_hash::{FxHashMap, FxHashSet};
use std::any::Any;
use std::sync::Arc;

pub(crate) struct Signature {
	pub(crate) implementation: ImplementationId,
	pub(crate) call_argument: IrTypeId,
	pub(crate) inputs: Box<[IrTypeId]>,
	pub(crate) concrete_inputs: Box<[bool]>,
	pub(crate) output: IrTypeId,
}

pub(crate) enum ImplicitInput {
	Scope(Arc<str>),
	Value { ty: IrTypeId, hash: ContentHash, payload: Arc<dyn Any + Send + Sync> },
	Reflection { reflection: Reflection, ty: IrTypeId },
}

pub(crate) struct Adapter {
	pub(crate) kind: AdapterKind,
	pub(crate) secondary_inputs: Box<[ImplicitInput]>,
}

#[derive(Clone, Copy)]
pub(crate) struct AdapterIndex(u32);

#[derive(Clone, Copy)]
pub(crate) struct AdapterEdge {
	pub(crate) identifier: IrIdentifierId,
	pub(crate) kind: AdapterKind,
	pub(crate) lossy: bool,
	pub(crate) adapter: AdapterIndex,
	pub(crate) implementation: ImplementationId,
	pub(crate) output: IrTypeId,
	pub(crate) node_type: IrTypeId,
	pub(crate) context_use: ContextUse,
}

pub(crate) struct NullificationBuiltins {
	pub(crate) memoize: IrIdentifierId,
	pub(crate) context_modification: IrIdentifierId,
	pub(crate) modification: ModificationBuilder,
}

pub(crate) struct Registry {
	pub(crate) context: IrTypeId,
	pub(crate) unit_type: IrTypeId,
	pub(crate) feature_names: ContextFeatureNames,
	pub(crate) nullification: Option<NullificationBuiltins>,
	signatures: FxHashMap<IrIdentifierId, Vec<Signature>>,
	exact_matches: FxHashMap<IrIdentifierId, ExactMatches>,
	adapters: Vec<Adapter>,
	adapter_edges: FxHashMap<IrTypeId, Vec<AdapterEdge>>,
	context_uses: FxHashMap<IrIdentifierId, ContextUse>,
	forwarding: FxHashSet<IrIdentifierId>,
	global_injections: FxHashMap<Box<str>, GlobalInjection>,
}

pub(crate) struct GlobalInjection {
	pub(crate) identifier: IrIdentifierId,
	pub(crate) call_argument: IrTypeId,
	pub(crate) inputs: Box<[ImplicitInput]>,
}

type ExactMatches = FxHashMap<Box<[IrTypeId]>, Vec<usize>>;

impl Registry {
	pub(crate) fn new(description: &RegistryDescription, interner: &mut IrInterner) -> Self {
		let mut signatures: FxHashMap<IrIdentifierId, Vec<Signature>> = FxHashMap::default();
		for (index, signature) in (0..).zip(&description.signatures) {
			let identifier = interner.intern_identifier(&signature.identifier);
			let inputs: Box<[IrTypeId]> = signature.inputs.iter().map(|input| interner.intern_description(input)).collect();
			signatures.entry(identifier).or_default().push(Signature {
				implementation: ImplementationId(index),
				call_argument: interner.intern_description(&signature.call_argument),
				concrete_inputs: inputs.iter().map(|&input| !contains_generic(interner, input)).collect(),
				inputs,
				output: interner.intern_description(&signature.output),
			});
		}

		let (adapter_identifiers, adapters): (Vec<IrIdentifierId>, Vec<Adapter>) = description
			.nodes
			.iter()
			.filter_map(|node| Some((interner.intern_identifier(&node.identifier), intern_adapter(node.adapter.as_ref()?, interner))))
			.unzip();
		let feature_names = ContextFeatureNames::new(description.nodes.iter().map(|node| &node.compile_metadata));
		let context_uses: FxHashMap<IrIdentifierId, ContextUse> = description
			.nodes
			.iter()
			.map(|node| (interner.intern_identifier(&node.identifier), feature_names.context_use(&node.compile_metadata)))
			.collect();
		let forwarding = description
			.nodes
			.iter()
			.filter(|node| node.compile_metadata.forwards_input)
			.map(|node| interner.intern_identifier(&node.identifier))
			.collect();
		let adapter_edges = index_adapter_edges(&signatures, &adapter_identifiers, &adapters, &context_uses, interner);
		let nullification = description.nullification.as_ref().map(|nullification| NullificationBuiltins {
			memoize: interner.intern_identifier(&nullification.memoize),
			context_modification: interner.intern_identifier(&nullification.context_modification),
			modification: nullification.modification.clone(),
		});
		let exact_matches = index_exact_matches(&signatures, interner);
		let global_injections = description.global_injections.iter().map(|injection| intern_global_injection(injection, interner)).collect();

		Self {
			context: interner.intern_description(&description.context),
			unit_type: interner.intern_description(&TypeDescription::Concrete("()".to_string())),
			feature_names,
			nullification,
			signatures,
			exact_matches,
			adapters,
			adapter_edges,
			context_uses,
			forwarding,
			global_injections,
		}
	}

	pub(crate) fn forwards_input(&self, identifier: IrIdentifierId) -> bool {
		self.forwarding.contains(&identifier)
	}

	pub(crate) fn context_use(&self, identifier: IrIdentifierId) -> ContextUse {
		self.context_uses.get(&identifier).copied().unwrap_or_default()
	}

	pub(crate) fn value_node_type(&self, interner: &mut IrInterner, value_type: IrTypeId) -> IrTypeId {
		interner.function(self.context, value_type)
	}

	pub(crate) fn signatures(&self, identifier: IrIdentifierId) -> &[Signature] {
		self.signatures.get(&identifier).map_or(&[], Vec::as_slice)
	}

	pub(crate) fn exact_matches(&self, identifier: IrIdentifierId, inputs: &[IrTypeId]) -> Option<impl Iterator<Item = &Signature>> {
		let matching = self.exact_matches.get(&identifier)?.get(inputs)?;
		let signatures = self.signatures(identifier);
		Some(matching.iter().map(|&index| &signatures[index]))
	}

	pub(crate) fn global_injection(&self, key: &str) -> Option<&GlobalInjection> {
		self.global_injections.get(key)
	}

	pub(crate) fn secondary_inputs(&self, edge: AdapterEdge) -> &[ImplicitInput] {
		&self.adapters[edge.adapter.0 as usize].secondary_inputs
	}

	pub(crate) fn adapter_edges_from(&self, wire: IrTypeId) -> &[AdapterEdge] {
		self.adapter_edges.get(&wire).map_or(&[], Vec::as_slice)
	}
}

fn index_exact_matches(signatures: &FxHashMap<IrIdentifierId, Vec<Signature>>, interner: &IrInterner) -> FxHashMap<IrIdentifierId, ExactMatches> {
	let fully_concrete =
		|signature: &Signature| signature.concrete_inputs.iter().all(|&concrete| concrete) && !contains_generic(interner, signature.call_argument) && !contains_generic(interner, signature.output);

	signatures
		.iter()
		.filter(|(_, signatures)| signatures.iter().all(fully_concrete))
		.map(|(&identifier, signatures)| {
			let mut by_inputs = ExactMatches::default();
			for (index, signature) in signatures.iter().enumerate() {
				by_inputs.entry(signature.inputs.clone()).or_default().push(index);
			}
			(identifier, by_inputs)
		})
		.collect()
}

fn contains_generic(interner: &IrInterner, ty: IrTypeId) -> bool {
	match interner.ty(ty) {
		IrType::Generic(_) => true,
		IrType::Concrete(_) => false,
		IrType::Function { argument, output } => contains_generic(interner, argument) || contains_generic(interner, output),
		IrType::Item(element) | IrType::List(element) => contains_generic(interner, element),
	}
}

fn intern_adapter(description: &AdapterDescription, interner: &mut IrInterner) -> Adapter {
	Adapter {
		kind: description.kind,
		secondary_inputs: description.secondary_inputs.iter().map(|input| intern_implicit_input(input, interner)).collect(),
	}
}

fn intern_global_injection(description: &GlobalInjectionDescription, interner: &mut IrInterner) -> (Box<str>, GlobalInjection) {
	let injection = GlobalInjection {
		identifier: interner.intern_identifier(&description.identifier),
		call_argument: interner.intern_description(&description.call_argument),
		inputs: description.inputs.iter().map(|input| intern_implicit_input(input, interner)).collect(),
	};
	(description.key.as_str().into(), injection)
}

fn intern_implicit_input(description: &ImplicitInputDescription, interner: &mut IrInterner) -> ImplicitInput {
	match description {
		ImplicitInputDescription::Scope(key) => ImplicitInput::Scope(key.as_str().into()),
		ImplicitInputDescription::Value(value) => ImplicitInput::Value {
			ty: interner.intern_description(&value.ty),
			hash: value.hash,
			payload: value.payload.clone(),
		},
		ImplicitInputDescription::Reflection { reflection, ty } => ImplicitInput::Reflection {
			reflection: *reflection,
			ty: interner.intern_description(ty),
		},
	}
}

fn index_adapter_edges(
	signatures: &FxHashMap<IrIdentifierId, Vec<Signature>>,
	adapter_identifiers: &[IrIdentifierId],
	adapters: &[Adapter],
	context_uses: &FxHashMap<IrIdentifierId, ContextUse>,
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
				lossy: false,
				adapter: AdapterIndex(index),
				implementation: signature.implementation,
				output: signature.output,
				node_type: interner.function(signature.call_argument, signature.output),
				context_use: context_uses.get(&identifier).copied().unwrap_or_default(),
			});
		}
	}

	for wire_edges in edges.values_mut() {
		wire_edges.sort_unstable_by_key(|edge| edge.implementation.0);
	}
	mark_lossy_conversions(&mut edges);
	edges
}

fn mark_lossy_conversions(edges: &mut FxHashMap<IrTypeId, Vec<AdapterEdge>>) {
	let converted_wires: FxHashMap<IrTypeId, Vec<IrTypeId>> = edges
		.iter()
		.map(|(&wire, wire_edges)| (wire, wire_edges.iter().filter(|edge| edge.kind == AdapterKind::Conversion).map(|edge| edge.output).collect()))
		.collect();

	for (&wire, wire_edges) in edges.iter_mut() {
		for edge in wire_edges.iter_mut().filter(|edge| edge.kind == AdapterKind::Conversion) {
			edge.lossy = converts_into(&converted_wires, edge.output, wire);
		}
	}
}

fn converts_into(converted_wires: &FxHashMap<IrTypeId, Vec<IrTypeId>>, from: IrTypeId, target: IrTypeId) -> bool {
	let mut visited = FxHashSet::default();
	let mut pending = vec![from];

	while let Some(wire) = pending.pop() {
		if wire == target {
			return true;
		}
		if visited.insert(wire) {
			pending.extend(converted_wires.get(&wire).into_iter().flatten().copied());
		}
	}
	false
}
