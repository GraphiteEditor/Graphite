use crate::compile::output::CompileErrorKind;
use crate::compile::registry::{Registry, Signature};
use crate::ir::{ImplementationId, IrIdentifierId, IrInterner, IrNameId, IrType, IrTypeId};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy)]
pub(crate) struct Selection {
	pub(crate) implementation: ImplementationId,
	pub(crate) node_type: IrTypeId,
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
}

struct Candidate {
	implementation: ImplementationId,
	call_argument: IrTypeId,
	output: IrTypeId,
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
		if let Some(&selection) = self.selections.get(&key) {
			return selection;
		}

		let selection = self.resolve(interner, identifier, call_argument, inputs);
		self.selections.insert(key, selection);
		selection
	}

	fn resolve(&self, interner: &mut IrInterner, identifier: IrIdentifierId, call_argument: IrTypeId, inputs: &[IrTypeId]) -> Result<Selection, CompileErrorKind> {
		let candidates: Vec<Candidate> = self
			.registry
			.signatures(identifier)
			.iter()
			.filter_map(|signature| SignatureMatcher::new(interner).candidate(signature, call_argument, inputs))
			.collect();

		let chosen = choose(&candidates, self.registry.unit_type)?;
		Ok(Selection {
			implementation: chosen.implementation,
			node_type: interner.function(chosen.call_argument, chosen.output),
		})
	}
}

fn choose(candidates: &[Candidate], unit_type: IrTypeId) -> Result<&Candidate, CompileErrorKind> {
	match candidates {
		[] => Err(CompileErrorKind::NoImplementation),
		[only] => Ok(only),
		[first, second] if first.call_argument != second.call_argument => [first, second]
			.into_iter()
			.find(|candidate| candidate.call_argument == unit_type)
			.ok_or(CompileErrorKind::AmbiguousImplementation),
		_ => Err(CompileErrorKind::AmbiguousImplementation),
	}
}

impl<'a> SignatureMatcher<'a> {
	fn new(interner: &'a mut IrInterner) -> Self {
		Self { interner, bindings: Vec::new() }
	}

	fn candidate(mut self, signature: &Signature, call_argument: IrTypeId, inputs: &[IrTypeId]) -> Option<Candidate> {
		if !self.matches(signature, call_argument, inputs) {
			return None;
		}

		Some(Candidate {
			implementation: signature.implementation,
			call_argument: self.substitute(signature.call_argument).unwrap_or(signature.call_argument),
			output: self.substitute(signature.output)?,
		})
	}

	fn matches(&mut self, signature: &Signature, call_argument: IrTypeId, inputs: &[IrTypeId]) -> bool {
		signature.inputs.len() == inputs.len()
			&& self.accepts_call_argument(signature.call_argument, call_argument)
			&& signature.inputs.iter().zip(inputs).all(|(&expected, &provided)| self.unify(expected, provided))
	}

	fn accepts_call_argument(&mut self, signature_call_argument: IrTypeId, call_argument: IrTypeId) -> bool {
		matches!(self.interner.ty(call_argument), IrType::Generic(_)) || self.unify(signature_call_argument, call_argument)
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
