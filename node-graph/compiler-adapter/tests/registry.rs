use core_types::registry::NODE_METADATA;
use core_types::{Context, concrete};
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler_adapter::registry_description;
use interpreted_executor::node_registry::NODE_REGISTRY;

fn real_registry() -> RegistryDescription {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	registry_description(&concrete!(Context), signatures, node_metadata.iter())
}

#[test]
fn every_adapter_has_a_signature_taking_its_secondary_inputs() {
	let registry = real_registry();
	let adapters: Vec<_> = registry.nodes.iter().filter_map(|node| Some((node.identifier.as_str(), node.adapter.as_ref()?))).collect();

	let mut unusable: Vec<&str> = adapters
		.iter()
		.filter(|(identifier, adapter)| {
			!registry
				.signatures
				.iter()
				.any(|signature| signature.identifier == *identifier && signature.inputs.len() == 1 + adapter.secondary_inputs.len())
		})
		.map(|&(identifier, _)| identifier)
		.collect();
	unusable.sort_unstable();

	assert!(!adapters.is_empty());
	assert_eq!(unusable, Vec::<&str>::new());
}
