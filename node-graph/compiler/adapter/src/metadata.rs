use core_types::registry::{FieldMetadata, NodeMetadata};
use core_types::{ContextFeatures, NodeCompileMetadata};
use graphene_compiler::description::CompileMetadataDescription;

pub(crate) fn registry_compile_metadata(metadata: &NodeMetadata) -> NodeCompileMetadata {
	NodeCompileMetadata {
		footprint_invariant: metadata.flags.footprint_invariant,
		forwards_input: metadata.flags.forwards_input,
		constant_inputs: constant_inputs(&metadata.fields),
		..NodeCompileMetadata::from(metadata.context_features.as_slice())
	}
}

fn constant_inputs(fields: &[FieldMetadata]) -> u64 {
	(0..u64::BITS).zip(fields).filter(|(_, field)| field.constant).fold(0, |mask, (index, _)| mask | 1 << index)
}

pub(crate) fn compile_metadata_description(metadata: Option<&NodeCompileMetadata>) -> CompileMetadataDescription {
	let Some(metadata) = metadata else { return CompileMetadataDescription::default() };

	let footprint = if metadata.footprint_invariant { ContextFeatures::FOOTPRINT } else { ContextFeatures::empty() };
	CompileMetadataDescription {
		reads: context_names(metadata.extract),
		binds: context_names(metadata.inject),
		forbidden_reads: context_names(footprint),
		forwards_input: metadata.forwards_input,
		constant_inputs: metadata.constant_inputs,
	}
}

fn context_names(features: ContextFeatures) -> Vec<String> {
	features.iter_names().map(|(name, _)| name.to_lowercase()).collect()
}
