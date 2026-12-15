use crate::inputs::input_description;
use crate::metadata::{compile_metadata_description, registry_compile_metadata};
use crate::types::type_handle;
use core_types::registry::{DestructureMetadata, FieldMetadata, NodeMetadata, RegistryValueSource};
use core_types::{Context, NodeIOTypes, ProtoNodeIdentifier, Type, concrete, generic};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeMetadata, NodeInput};
use graphene_compiler::description::InputDescription;
use graphene_compiler::ids::ValueRole;
use graphene_compiler::preprocessor::{PreprocessorBuilder, Subnetwork};
use graphene_core::memo::memoize;
use graphene_core::ops::passthrough;
use rustc_hash::FxHashMap;

#[must_use]
pub fn add_registry_rules<'a>(
	mut builder: PreprocessorBuilder,
	signatures: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)>,
	metadata: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeMetadata)>,
) -> PreprocessorBuilder {
	let mut signatures_by_identifier: FxHashMap<&str, Vec<&NodeIOTypes>> = FxHashMap::default();
	for (identifier, types) in signatures {
		signatures_by_identifier.entry(identifier.as_str()).or_default().push(types);
	}

	for (identifier, metadata) in metadata {
		let identifier = identifier.as_str();
		builder.compile_metadata(identifier, compile_metadata_description(Some(&registry_compile_metadata(metadata))));

		let Some(signatures) = signatures_by_identifier.get(identifier) else { continue };
		let Some(first_signature) = signatures.first() else { continue };

		let declared_inputs = metadata
			.fields
			.iter()
			.enumerate()
			.map(|(index, field)| input_description(&declared_input(field, first_signature.inputs.get(index)), ValueRole::Parameter))
			.collect();
		builder.declared_inputs(identifier, declared_inputs);

		if (metadata.flags.memoize || metadata.output_fields.is_some())
			&& let Ok(input_count) = u32::try_from(metadata.fields.len())
		{
			builder.substitute(identifier, memoized(identifier, input_count, &call_argument(signatures), metadata.output_fields.as_ref()));
		}
	}

	builder.substitute(passthrough::IDENTIFIER.as_str(), Subnetwork::build(|network| [network.import(0)]));
	builder
}

fn memoized(identifier: &str, input_count: u32, call_argument: &Type, outputs: Option<&DestructureMetadata>) -> Subnetwork {
	let context = type_handle(&concrete!(Context));

	Subnetwork::build(|network| {
		let wrapped = network.node(identifier, type_handle(call_argument), network.imports(input_count));
		let cached = network.node(memoize::IDENTIFIER.as_str(), context, [wrapped.into()]);

		let primary: Option<InputDescription> = outputs.is_none_or(DestructureMetadata::hidden_primary_output).then_some(cached.into());
		let fields = outputs.iter().flat_map(|outputs| &outputs.fields);
		let extracted: Vec<InputDescription> = fields.map(|field| network.node(field.extractor.as_str(), context, [cached.into()]).into()).collect();
		primary.into_iter().chain(extracted)
	})
}

fn call_argument(signatures: &[&NodeIOTypes]) -> Type {
	match signatures {
		[first, rest @ ..] if rest.iter().all(|types| types.call_argument == first.call_argument) => first.call_argument.clone(),
		_ => generic!(D),
	}
}

fn declared_input(field: &FieldMetadata, signature_input: Option<&Type>) -> NodeInput {
	let default = match &field.value_source {
		RegistryValueSource::Scope(key) => return NodeInput::scope(*key),
		RegistryValueSource::SourceId => return NodeInput::Reflection(DocumentNodeMetadata::SourceId),
		RegistryValueSource::NodePath => return NodeInput::Reflection(DocumentNodeMetadata::DocumentNodePath),
		RegistryValueSource::Default(default) => Some(*default),
		RegistryValueSource::None => None,
	};

	let Some(ty) = field.default_type.as_ref().or(signature_input) else {
		return NodeInput::value(TaggedValue::None, false);
	};
	let ty = ty.clone().normalize_rank();

	let element_default = || match &ty {
		Type::Item(element) => TaggedValue::from_type(element),
		_ => None,
	};
	let value = default
		.and_then(|default| TaggedValue::from_primitive_string(default, &ty))
		.or_else(element_default)
		.or_else(|| TaggedValue::from_type(&ty))
		.unwrap_or(TaggedValue::None);
	NodeInput::value(value, false)
}
