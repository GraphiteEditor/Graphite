use crate::inputs::reflection;
use crate::metadata::compile_metadata_description;
use crate::nullification::nullification_description;
use crate::types::type_description;
use core_types::registry::{AdapterKind as RegistryAdapterKind, FieldMetadata, NodeMetadata, RegistryValueSource};
use core_types::{NodeCompileMetadata, NodeIOTypes, ProtoNodeIdentifier, Type};
use graph_craft::document::DocumentNodeMetadata;
use graphene_compiler::registry::{AdapterDescription, AdapterInputDescription, AdapterKind, NodeMetadataDescription, RegistryDescription, SignatureDescription};

pub fn registry_description<'a>(
	context: &Type,
	signatures: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)>,
	metadata: impl IntoIterator<Item = (&'a ProtoNodeIdentifier, &'a NodeMetadata)>,
) -> RegistryDescription {
	RegistryDescription {
		context: type_description(context),
		signatures: signatures.into_iter().map(|(identifier, types)| signature_description(identifier, types)).collect(),
		nodes: metadata.into_iter().map(|(identifier, metadata)| node_metadata_description(identifier, metadata)).collect(),
		nullification: Some(nullification_description()),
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

fn node_metadata_description(identifier: &ProtoNodeIdentifier, metadata: &NodeMetadata) -> NodeMetadataDescription {
	let compile_metadata = NodeCompileMetadata {
		footprint_invariant: metadata.flags.footprint_invariant,
		forwards_input: metadata.flags.forwards_input,
		..NodeCompileMetadata::from(metadata.context_features.as_slice())
	};

	NodeMetadataDescription {
		identifier: identifier.as_str().to_string(),
		compile_metadata: compile_metadata_description(Some(&compile_metadata)),
		adapter: metadata.flags.adapter.map(|kind| adapter_description(kind, &metadata.fields)),
	}
}

fn adapter_description(kind: RegistryAdapterKind, fields: &[FieldMetadata]) -> AdapterDescription {
	AdapterDescription {
		kind: match kind {
			RegistryAdapterKind::Conversion => AdapterKind::Conversion,
			RegistryAdapterKind::Rank => AdapterKind::Rank,
		},
		secondary_inputs: fields.iter().skip(1).filter_map(secondary_input_description).collect(),
	}
}

fn secondary_input_description(field: &FieldMetadata) -> Option<AdapterInputDescription> {
	match field.value_source {
		RegistryValueSource::Scope(key) => Some(AdapterInputDescription::Scope(key.to_string())),
		RegistryValueSource::SourceId => Some(reflection_input(&DocumentNodeMetadata::SourceId)),
		RegistryValueSource::NodePath => Some(reflection_input(&DocumentNodeMetadata::DocumentNodePath)),
		RegistryValueSource::None | RegistryValueSource::Default(_) => None,
	}
}

fn reflection_input(metadata: &DocumentNodeMetadata) -> AdapterInputDescription {
	AdapterInputDescription::Reflection {
		reflection: reflection(metadata),
		ty: type_description(&metadata.ty()),
	}
}
