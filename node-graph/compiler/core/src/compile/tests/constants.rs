use super::*;
use crate::compile::{CompileError, CompileErrorKind, InstancePathId};
use crate::registry::NodeMetadataDescription;

fn constant_reader(input: InputDescription) -> NodeDescription {
	let mut reader = proto_node("ReadVararg", vec![input]);
	reader.compile_metadata.constant_inputs = 1;
	reader
}

fn forwarding(input: InputDescription) -> NodeDescription {
	let mut forwarding = proto_node("Node", vec![input]);
	forwarding.compile_metadata.forwards_input = true;
	forwarding
}

fn cache_where_node_forwards(forwards_input: bool) -> CompileCache {
	let mut registry = test_registry();
	registry.nodes = vec![NodeMetadataDescription {
		identifier: "Node".to_string(),
		compile_metadata: CompileMetadataDescription { forwards_input, ..Default::default() },
		adapter: None,
	}];
	CompileCache::new(&registry)
}

fn errors(store: &mut Store, cache: &mut CompileCache) -> Vec<CompileError> {
	compiled_with(store, cache, |compiled| compiled.errors.clone())
}

fn non_constant_input_of(instance: InstancePathId, network: NetworkLocation, reader: u64) -> Vec<CompileError> {
	vec![CompileError {
		document: DOCUMENT,
		instance,
		network,
		reading_node: Some(NodeId(reader)),
		kind: CompileErrorKind::NonConstantInput { index: 0 },
	}]
}

#[test]
fn a_constant_input_computed_by_a_node_is_reported() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), constant_reader(reads(1))).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	assert_eq!(errors(&mut store, &mut cache_where_node_forwards(true)), non_constant_input_of(root_instance(), ROOT, 2));
}

fn instance_forwarding_a_value_to_a_constant_input() -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), forwarding(InputDescription::Import { index: 0 })).unwrap();
	store.add_node(DEFINITION, NodeId(2), constant_reader(reads(1))).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(2))).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![text_constant("radius")])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	store
}

#[test]
fn a_constant_reaching_a_constant_input_through_imports_and_forwarding_nodes_is_accepted() {
	let mut store = instance_forwarding_a_value_to_a_constant_input();

	assert_eq!(errors(&mut store, &mut cache_where_node_forwards(true)), []);
}

#[test]
fn an_unreachable_constant_reader_leaves_its_import_a_parameter() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), forwarding(InputDescription::Import { index: 0 })).unwrap();
	store.add_node(DEFINITION, NodeId(2), constant_reader(InputDescription::Import { index: 0 })).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![text_constant("radius")])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();

	let imported = compiled_with(&mut store, &mut cache_where_node_forwards(true), |compiled| {
		let forwarded = compiled.exports[0].expect("the instance lowers");
		compiled.node(compiled.inputs(forwarded)[0]).kind
	});

	assert!(matches!(imported, IrNodeKind::Parameter(_)));
}

#[test]
fn a_node_the_registry_does_not_mark_as_forwarding_hides_the_constant() {
	let mut store = instance_forwarding_a_value_to_a_constant_input();

	let (errors, instance) = compiled_with(&mut store, &mut cache_where_node_forwards(false), |compiled| {
		(compiled.errors.clone(), instance_at(compiled, &[(3, DEFINITION_ID)]))
	});

	assert_eq!(errors, non_constant_input_of(instance.unwrap(), DEFINITION, 2));
}
