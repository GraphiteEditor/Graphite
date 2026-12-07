use super::coercion::{Coercion, CoercionCache, Coercions, Cost, InputAdapters, coercions_of};
use crate::compile::context::ContextUse;
use crate::compile::output::CompileErrorKind;
use crate::compile::registry::{Registry, Signature};
use crate::ir::{ImplementationId, IrIdentifierId, IrInterner, IrNameId, IrType, IrTypeId};
use rustc_hash::FxHashMap;
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Selection {
	pub(crate) implementation: ImplementationId,
	pub(crate) node_type: IrTypeId,
	pub(crate) input_types: Arc<[IrTypeId]>,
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
	call_argument: IrTypeId,
	inputs: Box<[IrTypeId]>,
}

pub(crate) type SelectionCache = FxHashMap<SelectionKey, Result<Selection, CompileErrorKind>>;

pub(crate) struct Typing<'a> {
	pub(crate) registry: &'a Registry,
	pub(crate) selections: &'a mut SelectionCache,
	pub(crate) coercions: &'a mut CoercionCache,
}

struct Candidate {
	implementation: ImplementationId,
	call_argument: IrTypeId,
	output: IrTypeId,
	inputs: Vec<Coercion>,
	cost: Cost,
}

struct SignatureMatcher<'a> {
	interner: &'a mut IrInterner,
	bindings: Vec<(IrNameId, IrTypeId)>,
}

impl Typing<'_> {
	pub(crate) fn select(&mut self, interner: &mut IrInterner, identifier: IrIdentifierId, call_argument: IrTypeId, inputs: &[IrTypeId]) -> Result<Selection, CompileErrorKind> {
		let key = SelectionKey {
			identifier,
			call_argument,
			inputs: inputs.into(),
		};
		if let Some(selection) = self.selections.get(&key) {
			return selection.clone();
		}

		let selection = self.resolve(interner, identifier, call_argument, inputs);
		self.selections.insert(key, selection.clone());
		selection
	}

	fn resolve(&mut self, interner: &mut IrInterner, identifier: IrIdentifierId, call_argument: IrTypeId, inputs: &[IrTypeId]) -> Result<Selection, CompileErrorKind> {
		if let Some(selection) = self.exact_selection(interner, identifier, call_argument, inputs) {
			return Ok(selection);
		}

		let input_coercions: Vec<Arc<Coercions>> = inputs.iter().map(|&provided| coercions_of(self.coercions, self.registry, interner, provided)).collect();
		let candidates: Vec<Candidate> = self
			.registry
			.signatures(identifier)
			.iter()
			.filter_map(|signature| SignatureMatcher::new(interner).candidate(signature, call_argument, &input_coercions))
			.collect();

		let chosen = choose(&candidates, self.registry.unit_type)?;
		let has_secondary_inputs = chosen
			.inputs
			.iter()
			.flat_map(|coercion| coercion.adapters.in_order())
			.any(|adapter| !self.registry.secondary_inputs(adapter).is_empty());
		Ok(Selection {
			implementation: chosen.implementation,
			node_type: interner.function(chosen.call_argument, chosen.output),
			input_types: chosen.inputs.iter().map(|coercion| coercion.node_type).collect(),
			input_adapters: chosen.inputs.iter().map(|coercion| coercion.adapters).collect(),
			has_secondary_inputs,
			context_use: self.registry.context_use(identifier),
		})
	}
}

impl Typing<'_> {
	fn exact_selection(&self, interner: &mut IrInterner, identifier: IrIdentifierId, call_argument: IrTypeId, inputs: &[IrTypeId]) -> Option<Selection> {
		let accepts_any_call_argument = matches!(interner.ty(call_argument), IrType::Generic(_));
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
			node_type: interner.function(signature.call_argument, signature.output),
			input_types: inputs.into(),
			input_adapters: inputs.iter().map(|_| InputAdapters::default()).collect(),
			has_secondary_inputs: false,
			context_use: self.registry.context_use(identifier),
		})
	}
}

fn choose(candidates: &[Candidate], unit_type: IrTypeId) -> Result<&Candidate, CompileErrorKind> {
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

impl<'a> SignatureMatcher<'a> {
	fn new(interner: &'a mut IrInterner) -> Self {
		Self { interner, bindings: Vec::new() }
	}

	fn candidate(mut self, signature: &Signature, call_argument: IrTypeId, input_coercions: &[Arc<Coercions>]) -> Option<Candidate> {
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

	fn accepts_call_argument(&mut self, signature_call_argument: IrTypeId, call_argument: IrTypeId) -> bool {
		matches!(self.interner.ty(call_argument), IrType::Generic(_)) || self.unify(signature_call_argument, call_argument)
	}

	fn first_unifying(&mut self, expected: IrTypeId, coercions: &Coercions) -> Option<Coercion> {
		coercions.cheapest_first().iter().find(|coercion| self.unify_or_roll_back(expected, coercion.node_type)).copied()
	}

	fn unify_or_roll_back(&mut self, expected: IrTypeId, provided: IrTypeId) -> bool {
		let bound_before = self.bindings.len();
		let unified = self.unify(expected, provided);
		if !unified {
			self.bindings.truncate(bound_before);
		}
		unified
	}

	fn unify(&mut self, signature_type: IrTypeId, provided: IrTypeId) -> bool {
		match (self.interner.ty(signature_type), self.interner.ty(provided)) {
			(_, IrType::Generic(_)) => false,
			(IrType::Generic(name), _) => self.bind_consistently(name, provided),
			(IrType::Concrete(signature_name), IrType::Concrete(provided_name)) => signature_name == provided_name,
			(
				IrType::Function { argument, output },
				IrType::Function {
					argument: provided_argument,
					output: provided_output,
				},
			) => self.unify(argument, provided_argument) && self.unify(output, provided_output),
			(IrType::Item(element), IrType::Item(provided_element)) | (IrType::List(element), IrType::List(provided_element)) => self.unify(element, provided_element),
			_ => false,
		}
	}

	fn substitute(&mut self, ty: IrTypeId) -> Option<IrTypeId> {
		let substituted = match self.interner.ty(ty) {
			IrType::Generic(name) => return self.binding(name),
			IrType::Concrete(_) => return Some(ty),
			IrType::Function { argument, output } => IrType::Function {
				argument: self.substitute(argument)?,
				output: self.substitute(output)?,
			},
			IrType::Item(element) => IrType::Item(self.substitute(element)?),
			IrType::List(element) => IrType::List(self.substitute(element)?),
		};
		Some(self.interner.intern_type(substituted))
	}

	fn bind_consistently(&mut self, name: IrNameId, ty: IrTypeId) -> bool {
		if let Some(bound) = self.binding(name) {
			return bound == ty;
		}

		self.bindings.push((name, ty));
		true
	}

	fn binding(&self, name: IrNameId) -> Option<IrTypeId> {
		self.bindings.iter().find(|&&(bound, _)| bound == name).map(|&(_, ty)| ty)
	}
}
