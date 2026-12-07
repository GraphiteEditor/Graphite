use core_types::memo::MemoHash;
use core_types::registry::NODE_METADATA;
use core_types::{Context, ContextFeatures, concrete};
use graph_craft::document::value::TaggedValue;
use graphene_compiler::description::TypeDescription;
use graphene_compiler::ids::NodeId;
use graphene_compiler::registry::{ReflectedSource, RegistryDescription};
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

#[test]
fn every_scope_injecting_node_is_a_global_injection() {
	let mut keys: Vec<String> = real_registry().global_injections.into_iter().map(|global| global.key).collect();
	keys.sort_unstable();

	let mut expected: Vec<String> = NODE_METADATA
		.lock()
		.expect("the node metadata is not poisoned")
		.iter()
		.filter(|(_, metadata)| metadata.flags.inject_scope)
		.map(|(identifier, _)| identifier.as_str().to_string())
		.collect();
	expected.sort_unstable();

	assert_ne!(expected, Vec::<String>::new());
	assert_eq!(keys, expected);
}

#[test]
fn the_modification_keeps_the_named_features_and_one_generation_per_source() {
	let registry = real_registry();
	let nullification = registry.nullification.expect("the bridge describes nullification");
	let path = [NodeId(4), NodeId(2)];
	let sources = [ReflectedSource { path: &path, adapted_input: None }, ReflectedSource { path: &path, adapted_input: Some(0) }];

	let description = (nullification.modification)(&["footprint", "index"], &sources);

	let TaggedValue::ContextModification(modification) = &**description.payload.downcast_ref::<MemoHash<TaggedValue>>().expect("the payload is a tagged value") else {
		panic!("the payload is a context modification")
	};
	assert_eq!(modification.features, ContextFeatures::FOOTPRINT | ContextFeatures::INDEX);
	assert_eq!(modification.sources.len(), 2);
	assert!(matches!(description.ty, TypeDescription::Item(element) if matches!(*element, TypeDescription::Concrete(ref name) if name.ends_with("ContextModification"))));
}
