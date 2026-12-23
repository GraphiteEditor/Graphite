#[path = "../benches/support/mod.rs"]
mod support;

use core_types::ContextFeatures;
use core_types::memo::MemoHash;
use core_types::registry::NODE_METADATA;
use graph_craft::document::value::TaggedValue;
use graphene_compiler::ids::NodeId;
use graphene_compiler::registry::ReflectedSource;
use graphene_compiler::types::TypeKind;
use support::real_registry;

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
	assert!(matches!(description.ty.kind(), TypeKind::Item(element) if matches!(element.kind(), TypeKind::Concrete(name) if name.ends_with("ContextModification"))));
}

fn is_unit(ty: graphene_compiler::types::TypeHandle) -> bool {
	matches!(ty.kind(), TypeKind::Concrete(name) if *name == *"()")
}

fn takes_only_unset_values(signature: &graphene_compiler::registry::SignatureDescription) -> bool {
	let unset = |ty: graphene_compiler::types::TypeHandle| matches!(ty.kind(), TypeKind::Function { output, .. } if is_unit(output));
	!signature.inputs.is_empty() && signature.inputs.iter().all(|&input| unset(input)) && is_unit(signature.output)
}

#[test]
fn generic_nodes_have_an_implementation_for_unset_inputs() {
	let registry = real_registry();
	let has_unset_row = |name: &str| registry.signatures.iter().any(|signature| signature.identifier.contains(name) && takes_only_unset_values(signature));

	assert!(has_unset_row("MapNode"));
	assert!(has_unset_row("ReverseNode"));
}

fn element_name(ty: graphene_compiler::types::TypeHandle) -> Option<&'static str> {
	match ty.kind() {
		TypeKind::Function { output, .. } => element_name(output),
		TypeKind::Item(element) | TypeKind::List(element) => element_name(element),
		TypeKind::Concrete(name) => Some(name),
		TypeKind::Generic(_) => None,
	}
}

#[test]
fn every_element_type_of_a_generic_input_converts_from_unset() {
	let registry = real_registry();
	let unset_nodes: Vec<&str> = registry
		.signatures
		.iter()
		.filter(|signature| takes_only_unset_values(signature) && !signature.identifier.ends_with("CacheNode"))
		.map(|signature| signature.identifier.as_str())
		.collect();

	let mut needed: Vec<&str> = registry
		.signatures
		.iter()
		.filter(|signature| unset_nodes.contains(&signature.identifier.as_str()) && !takes_only_unset_values(signature))
		.flat_map(|signature| signature.inputs.iter().filter_map(|&input| element_name(input)))
		.collect();
	needed.sort_unstable();
	needed.dedup();

	let mut converted: Vec<&str> = registry
		.signatures
		.iter()
		.filter(|signature| {
			(signature.identifier.contains("UnsetToItemNode") || signature.identifier.contains("UnsetToListNode")) && signature.inputs.first().is_some_and(|&input| element_name(input) == Some("()"))
		})
		.filter_map(|signature| element_name(signature.output))
		.collect();
	converted.sort_unstable();

	let without_unset_conversion = [
		"Vec2Components",
		"Vec2ComponentsMapped",
		"Channels",
		"ChannelsMapped",
		"PathEvaluation",
		"PathEvaluationMapped",
		"Brushwork",
	];
	let missing: Vec<&str> = needed
		.into_iter()
		.filter(|name| !converted.contains(name) && !without_unset_conversion.iter().any(|excluded| name.ends_with(excluded)))
		.collect();
	assert_eq!(missing, Vec::<&str>::new());
}
