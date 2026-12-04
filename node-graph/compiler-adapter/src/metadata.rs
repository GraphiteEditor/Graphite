use core_types::{ContextFeatures, NodeCompileMetadata};
use graphene_compiler::description::CompileMetadataDescription;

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
