use super::coercion::{Coercion, CoercionCache, Coercions, Cost, InputAdapters, coercions_of};
use crate::compile::context::ContextUse;
use crate::compile::output::CompileErrorKind;
use crate::compile::registry::{Registry, Signature};
use crate::ir::{ImplementationId, IrIdentifierId};
use crate::types::{TypeHandle, TypeKind};
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Selection {
	pub(crate) implementation: ImplementationId,
	pub(crate) node_type: TypeHandle,
	pub(crate) input_types: Arc<[TypeHandle]>,
	pub(crate) input_adapters: Arc<[InputAdapters]>,
	pub(crate) has_secondary_inputs: bool,
	pub(crate) context_use: ContextUse,
}

impl Selection {
	pub(crate) fn needs_no_adapters(&self) -> bool {
		self.input_adapters.iter().all(|adapters| adapters.in_order().next().is_none())
	}
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct SelectionKey {
	identifier: IrIdentifierId,
	call_argument: TypeHandle,
	inputs: Box<[TypeHandle]>,
}

pub(crate) type SelectionCache = FxHashMap<SelectionKey, Result<Selection, CompileErrorKind>>;

pub(crate) struct Typing<'a> {
	pub(crate) registry: &'a Registry,
	pub(crate) selections: &'a mut SelectionCache,
	pub(crate) coercions: &'a mut CoercionCache,
}

struct Candidate {
	implementation: ImplementationId,
	call_argument: TypeHandle,
	output: TypeHandle,
	inputs: Vec<Coercion>,
	cost: Cost,
}

#[derive(Default)]
struct SignatureMatcher {
	bindings: Vec<(&'static str, TypeHandle)>,
}

impl Typing<'_> {
	pub(crate) fn select(&mut self, identifier: IrIdentifierId, call_argument: TypeHandle, inputs: &[TypeHandle]) -> Result<Selection, CompileErrorKind> {
		let key = SelectionKey {
			identifier,
			call_argument,
			inputs: inputs.into(),
		};
		if let Some(selection) = self.selections.get(&key) {
			return selection.clone();
		}

		let selection = self.resolve(identifier, call_argument, inputs);
		self.selections.insert(key, selection.clone());
		selection
	}

	fn resolve(&mut self, identifier: IrIdentifierId, call_argument: TypeHandle, inputs: &[TypeHandle]) -> Result<Selection, CompileErrorKind> {
		if let Some(selection) = self.exact_selection(identifier, call_argument, inputs) {
			return Ok(selection);
		}

		let input_coercions: Vec<Arc<Coercions>> = inputs.iter().map(|&provided| coercions_of(self.coercions, self.registry, provided)).collect();
		let candidates: Vec<Candidate> = self
			.registry
			.signatures(identifier)
			.iter()
			.filter_map(|signature| SignatureMatcher::default().candidate(signature, call_argument, &input_coercions))
			.collect();

		let chosen = choose(&candidates, self.registry.unit_type)?;
		let has_secondary_inputs = chosen
			.inputs
			.iter()
			.flat_map(|coercion| coercion.adapters.in_order())
			.any(|adapter| !self.registry.secondary_inputs(adapter).is_empty());
		Ok(Selection {
			implementation: chosen.implementation,
			node_type: TypeHandle::function(chosen.call_argument, chosen.output),
			input_types: chosen.inputs.iter().map(|coercion| coercion.node_type).collect(),
			input_adapters: chosen.inputs.iter().map(|coercion| coercion.adapters).collect(),
			has_secondary_inputs,
			context_use: self.registry.context_use(identifier),
		})
	}
}

impl Typing<'_> {
	fn exact_selection(&self, identifier: IrIdentifierId, call_argument: TypeHandle, inputs: &[TypeHandle]) -> Option<Selection> {
		let accepts_any_call_argument = matches!(call_argument.kind(), TypeKind::Generic(_));
		let mut matching = self
			.registry
			.exact_matches(identifier, inputs)?
			.filter(|signature| accepts_any_call_argument || signature.call_argument == call_argument);
		let signature = matching.next()?;
		if matching.next().is_some() {
			return None;
		}

		Some(Selection {
			implementation: signature.implementation,
			node_type: TypeHandle::function(signature.call_argument, signature.output),
			input_types: inputs.into(),
			input_adapters: inputs.iter().map(|_| InputAdapters::default()).collect(),
			has_secondary_inputs: false,
			context_use: self.registry.context_use(identifier),
		})
	}
}

fn choose(candidates: &[Candidate], unit_type: TypeHandle) -> Result<&Candidate, CompileErrorKind> {
	let Some(lowest_cost) = candidates.iter().map(|candidate| candidate.cost).min() else {
		return Err(CompileErrorKind::NoImplementation);
	};
	let cheapest: Vec<&Candidate> = candidates.iter().filter(|candidate| candidate.cost == lowest_cost).collect();

	match cheapest.as_slice() {
		[only] => Ok(only),
		[first, second] if first.call_argument != second.call_argument => cheapest
			.iter()
			.find(|candidate| candidate.call_argument == unit_type)
			.copied()
			.ok_or(CompileErrorKind::AmbiguousImplementation),
		_ => Err(CompileErrorKind::AmbiguousImplementation),
	}
}

impl SignatureMatcher {
	fn candidate(mut self, signature: &Signature, call_argument: TypeHandle, input_coercions: &[Arc<Coercions>]) -> Option<Candidate> {
		if signature.inputs.len() != input_coercions.len() || !self.accepts_call_argument(signature.call_argument, call_argument) {
			return None;
		}

		let inputs: Vec<Coercion> = signature
			.inputs
			.iter()
			.zip(&signature.concrete_inputs)
			.zip(input_coercions)
			.map(|((&expected, &concrete), coercions)| if concrete { coercions.to(expected) } else { self.first_unifying(expected, coercions) })
			.collect::<Option<_>>()?;
		Some(Candidate {
			implementation: signature.implementation,
			call_argument: self.substitute(signature.call_argument).unwrap_or(signature.call_argument),
			output: self.substitute(signature.output)?,
			cost: Cost::total(&inputs),
			inputs,
		})
	}

	fn accepts_call_argument(&mut self, signature_call_argument: TypeHandle, call_argument: TypeHandle) -> bool {
		matches!(call_argument.kind(), TypeKind::Generic(_)) || self.unify(signature_call_argument, call_argument)
	}

	fn first_unifying(&mut self, expected: TypeHandle, coercions: &Coercions) -> Option<Coercion> {
		coercions.cheapest_first().iter().find(|coercion| self.unify_or_roll_back(expected, coercion.node_type)).copied()
	}

	fn unify_or_roll_back(&mut self, expected: TypeHandle, provided: TypeHandle) -> bool {
		let bound_before = self.bindings.len();
		let unified = self.unify(expected, provided);
		if !unified {
			self.bindings.truncate(bound_before);
		}
		unified
	}

	fn unify(&mut self, signature_type: TypeHandle, provided: TypeHandle) -> bool {
		match (signature_type.kind(), provided.kind()) {
			(_, TypeKind::Generic(_)) => false,
			(TypeKind::Generic(name), _) => self.bind_consistently(name, provided),
			(TypeKind::Concrete(_), TypeKind::Concrete(_)) => signature_type == provided,
			(
				TypeKind::Function { argument, output },
				TypeKind::Function {
					argument: provided_argument,
					output: provided_output,
				},
			) => self.unify(argument, provided_argument) && self.unify(output, provided_output),
			(TypeKind::Item(element), TypeKind::Item(provided_element)) | (TypeKind::List(element), TypeKind::List(provided_element)) => self.unify(element, provided_element),
			_ => false,
		}
	}

	fn substitute(&self, ty: TypeHandle) -> Option<TypeHandle> {
		match ty.kind() {
			TypeKind::Generic(name) => self.binding(name),
			TypeKind::Concrete(_) => Some(ty),
			TypeKind::Function { argument, output } => Some(TypeHandle::function(self.substitute(argument)?, self.substitute(output)?)),
			TypeKind::Item(element) => Some(TypeHandle::item(self.substitute(element)?)),
			TypeKind::List(element) => Some(TypeHandle::list(self.substitute(element)?)),
		}
	}

	fn bind_consistently(&mut self, name: &'static str, ty: TypeHandle) -> bool {
		if let Some(bound) = self.binding(name) {
			return bound == ty;
		}

		self.bindings.push((name, ty));
		true
	}

	fn binding(&self, name: &'static str) -> Option<TypeHandle> {
		self.bindings.iter().find(|&&(bound, _)| bound == name).map(|&(_, ty)| ty)
	}
}
