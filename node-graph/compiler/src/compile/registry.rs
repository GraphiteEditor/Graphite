use crate::description::TypeDescription;
use crate::ir::{ImplementationId, IrIdentifierId, IrInterner, IrTypeId};
use crate::registry::RegistryDescription;
use rustc_hash::FxHashMap;

pub(crate) struct Signature {
	pub(crate) implementation: ImplementationId,
	pub(crate) call_argument: IrTypeId,
	pub(crate) inputs: Box<[IrTypeId]>,
	pub(crate) output: IrTypeId,
}

pub(crate) struct Registry {
	pub(crate) context: IrTypeId,
	pub(crate) unit_type: IrTypeId,
	signatures: FxHashMap<IrIdentifierId, Vec<Signature>>,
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

		Self {
			context: interner.intern_description(&description.context),
			unit_type: interner.intern_description(&TypeDescription::Concrete("()".to_string())),
			signatures,
		}
	}

	pub(crate) fn value_node_type(&self, interner: &mut IrInterner, value_type: IrTypeId) -> IrTypeId {
		interner.function(self.context, value_type)
	}

	pub(crate) fn signatures(&self, identifier: IrIdentifierId) -> &[Signature] {
		self.signatures.get(&identifier).map_or(&[], Vec::as_slice)
	}
}
