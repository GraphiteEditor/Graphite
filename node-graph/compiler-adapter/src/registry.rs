use crate::types::type_description;
use core_types::{NodeIOTypes, ProtoNodeIdentifier, Type};
use graphene_compiler::registry::{RegistryDescription, SignatureDescription};

pub fn registry_description<'a>(context: &Type, signatures: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)>) -> RegistryDescription {
	RegistryDescription {
		context: type_description(context),
		signatures: signatures.into_iter().map(|(identifier, types)| signature_description(identifier, types)).collect(),
	}
}

fn signature_description(identifier: &ProtoNodeIdentifier, types: &NodeIOTypes) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.as_str().to_string(),
		call_argument: type_description(&types.call_argument),
		inputs: types.inputs.iter().map(type_description).collect(),
		output: type_description(&types.return_value),
	}
}
