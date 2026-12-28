use core_types::registry::{NODE_METADATA, NodeConstructor};
use core_types::{Context, NodeIOTypes, ProtoNodeIdentifier, concrete};
use graphene_compiler::preprocessor::{Preprocessor, PreprocessorBuilder};
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler_adapter::{RuntimeTypes, add_registry_rules, registry_description};
use interpreted_executor::node_registry::NODE_REGISTRY;
use std::sync::Arc;

pub struct RuntimeRegistry {
	pub description: RegistryDescription,
	pub types: RuntimeTypes,
	pub(crate) constructors: Arc<[NodeConstructor]>,
}

impl RuntimeRegistry {
	#[must_use]
	pub fn new() -> Self {
		let rows: Vec<(&ProtoNodeIdentifier, &NodeIOTypes, NodeConstructor)> = NODE_REGISTRY
			.iter()
			.flat_map(|(identifier, implementations)| implementations.iter().map(move |(types, &constructor)| (identifier, types, constructor)))
			.collect();
		let signatures = rows.iter().map(|&(identifier, types, _)| (identifier, types));
		let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

		Self {
			description: registry_description(&concrete!(Context), signatures, node_metadata.iter()),
			types: RuntimeTypes::new(rows.iter().map(|&(_, types, _)| types)),
			constructors: rows.iter().map(|&(_, _, constructor)| constructor).collect(),
		}
	}
}

impl Default for RuntimeRegistry {
	fn default() -> Self {
		Self::new()
	}
}

#[must_use]
pub fn registry_preprocessor() -> Preprocessor {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	add_registry_rules(PreprocessorBuilder::default(), signatures, node_metadata.iter()).build()
}
