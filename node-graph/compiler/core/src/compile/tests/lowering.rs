use super::*;
use crate::compile::{CompileError, CompileErrorKind, InstancePathId, PreparedRegistry};
use crate::description::Reflection;
use crate::ids::ValueCell;
use crate::types::TypeKind;

fn input_error(instance: InstancePathId, network: NetworkLocation, reading_node: u64, kind: CompileErrorKind) -> CompileError {
	CompileError {
		document: DOCUMENT,
		instance,
		network,
		reading_node: Some(NodeId(reading_node)),
		kind,
	}
}

#[test]
fn identical_nodes_lower_to_one_ir_node() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	store.set_export(ROOT, 1, Some(reads(3))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);
		assert_eq!(compiled.exports[0], compiled.exports[1]);
	});
}

#[test]
fn a_network_instance_binds_its_imports_to_its_inputs() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);

		let doubled = compiled.exports[0].unwrap();
		assert_eq!(proto_identifier(compiled, doubled), Some("Double"));
		assert_eq!(proto_identifier(compiled, compiled.inputs(doubled)[0]), Some("Source"));
	});
}

#[test]
fn nested_definitions_lower_through_every_level() {
	let inner_id = NetworkId(8);
	let inner = NetworkLocation::Definition(inner_id);
	let mut store = Store::default();
	store.add_network(inner_id, PathReporting::Own).unwrap();
	store.add_node(inner, NodeId(1), proto_node("Inner", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(inner, 0, Some(reads(1))).unwrap();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(2), network_node(inner_id, vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(2))).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(4), network_node(DEFINITION_ID, vec![reads(3)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);

		let inner_node = compiled.exports[0].unwrap();
		assert_eq!(proto_identifier(compiled, inner_node), Some("Inner"));
		assert_eq!(proto_identifier(compiled, compiled.inputs(inner_node)[0]), Some("Source"));
	});
}

#[test]
fn instances_of_one_definition_share_its_parameters() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(DEFINITION_ID, vec![])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	store.set_export(ROOT, 1, Some(reads(3))).unwrap();
	let expected_cell = ValueCell::Input {
		network: DEFINITION,
		node: NodeId(1),
		index: 0,
	};

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);
		assert_eq!(compiled.exports[0], compiled.exports[1]);

		let parameter = compiled.inputs(compiled.exports[0].unwrap())[0];
		assert!(matches!(compiled.node(parameter).kind, IrNodeKind::Parameter(id) if compiled.parameter(id).cell == expected_cell));
	});
}

#[test]
fn a_constant_input_lowers_to_a_constant() {
	let mut store = Store::default();
	let mut reader = proto_node("ReadVararg", vec![text_constant("radius")]);
	reader.compile_metadata.constant_inputs = 1;
	store.add_node(ROOT, NodeId(1), reader).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);

		let constant = compiled.inputs(compiled.exports[0].unwrap())[0];
		assert!(matches!(compiled.node(constant).kind, IrNodeKind::Constant(_)));
	});
}

#[test]
fn a_value_an_instance_passes_to_a_constant_input_lowers_to_a_constant() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	let mut reader = proto_node("ReadVararg", vec![InputDescription::Import { index: 0 }]);
	reader.compile_metadata.constant_inputs = 1;
	store.add_node(DEFINITION, NodeId(1), reader).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(DEFINITION_ID, vec![text_constant("radius")])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);

		let constant = compiled.inputs(compiled.exports[0].unwrap())[0];
		assert!(matches!(compiled.node(constant).kind, IrNodeKind::Constant(_)));
	});
}

#[test]
fn a_hidden_node_passes_its_first_input_through() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	let hidden = NodeDescription {
		visible: false,
		..proto_node("Double", vec![reads(1)])
	};
	store.add_node(ROOT, NodeId(2), hidden).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store.set_export(ROOT, 1, Some(reads(2))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);
		assert_eq!(compiled.exports[0], compiled.exports[1]);
	});
}

#[test]
fn a_hidden_network_node_passes_its_first_input_through() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Source", vec![])).unwrap();
	let hidden = NodeDescription {
		visible: false,
		..network_node(DEFINITION_ID, vec![reads(2)])
	};
	store.add_node(ROOT, NodeId(3), hidden).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	store.set_export(ROOT, 1, Some(reads(3))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);
		assert_eq!(compiled.exports[0], compiled.exports[1]);
	});
}

#[test]
fn reading_an_absent_node_reports_it_on_the_reader() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let errors = compiled(&mut store, |compiled| compiled.errors.clone());

	assert_eq!(errors, [input_error(root_instance(), ROOT, 1, CompileErrorKind::MissingNode { node: NodeId(2) })]);
}

#[test]
fn mutually_dependent_nodes_report_a_cycle() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let errors = compiled(&mut store, |compiled| compiled.errors.clone());

	assert_eq!(errors, [input_error(root_instance(), ROOT, 2, CompileErrorKind::Cycle)]);
}

#[test]
fn a_network_containing_itself_reports_a_cycle() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), network_node(DEFINITION_ID, vec![])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(DEFINITION_ID, vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let (errors, instance) = compiled(&mut store, |compiled| (compiled.errors.clone(), instance_at(compiled, &[(2, DEFINITION_ID)])));

	assert_eq!(errors, [input_error(instance.unwrap(), DEFINITION, 1, CompileErrorKind::Cycle)]);
}

#[test]
fn reading_a_missing_import_is_reported() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 1 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(DEFINITION_ID, vec![number(1.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let (errors, instance) = compiled(&mut store, |compiled| (compiled.errors.clone(), instance_at(compiled, &[(2, DEFINITION_ID)])));

	assert_eq!(errors, [input_error(instance.unwrap(), DEFINITION, 1, CompileErrorKind::MissingImport { index: 1 })]);
}

#[test]
fn each_instance_of_a_failing_definition_reports_its_own_path() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 1 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(DEFINITION_ID, vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![number(2.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	store.set_export(ROOT, 1, Some(reads(3))).unwrap();

	let instance_path = |compiled: &CompiledGraph, error: &CompileError| compiled.visible_path(error.instance, None).map(|path| path.iter().map(|node| node.0).collect::<Vec<_>>());
	let mut paths = compiled(&mut store, |compiled| compiled.errors.iter().map(|error| instance_path(compiled, error)).collect::<Vec<_>>());
	paths.sort();

	assert_eq!(paths, [Some(vec![2]), Some(vec![3])]);
}

#[test]
fn reading_a_missing_output_is_reported() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads_output(1, 1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let errors = compiled(&mut store, |compiled| compiled.errors.clone());

	assert_eq!(errors, [input_error(root_instance(), ROOT, 2, CompileErrorKind::MissingOutput { output: 1 })]);
}

#[test]
fn a_scope_input_without_an_injection_is_reported_as_unresolved() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Render", vec![scope("editor-api")])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let errors = compiled(&mut store, |compiled| compiled.errors.clone());

	assert_eq!(errors, [input_error(root_instance(), ROOT, 1, CompileErrorKind::UnresolvedScope)]);
}

fn reflected_path(compiled: &CompiledGraph, export: usize) -> Option<(Reflection, String, Vec<NodeId>)> {
	let reader = compiled.exports[export]?;
	let reflected = compiled.node(compiled.inputs(reader)[0]);
	let IrNodeKind::Reflection(reflection) = reflected.kind else { return None };
	let TypeKind::Concrete(name) = reflected.ty.kind() else { return None };
	let reflected_path = compiled.reflection(reflection);
	Some((reflected_path.reflection, name.to_string(), compiled.visible_path(reflected_path.instance, reflected_path.node)?))
}

#[test]
fn a_reflection_input_lowers_to_the_document_path_of_its_reader() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	let node_path = InputDescription::Reflection {
		reflection: Reflection::NodePath,
		ty: concrete("NodeIdPath"),
	};
	store.add_node(DEFINITION, NodeId(1), proto_node("Monitor", vec![node_path])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(10), network_node(DEFINITION_ID, vec![])).unwrap();
	store.add_node(ROOT, NodeId(11), network_node(DEFINITION_ID, vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(10))).unwrap();
	store.set_export(ROOT, 1, Some(reads(11))).unwrap();

	compiled(&mut store, |compiled| {
		assert_eq!(compiled.errors, []);
		let path_of = |instance| Some((Reflection::NodePath, "NodeIdPath".to_string(), vec![NodeId(instance), NodeId(1)]));
		assert_eq!(reflected_path(compiled, 0), path_of(10));
		assert_eq!(reflected_path(compiled, 1), path_of(11));
		assert_ne!(compiled.exports[0], compiled.exports[1]);
	});
}

#[test]
fn one_cache_compiles_several_stores_correctly() {
	let mut cache = test_cache();
	let mut first = Store::default();
	first.add_node(ROOT, NodeId(1), proto_node("First", vec![])).unwrap();
	first.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let mut second = Store::default();
	second.add_node(ROOT, NodeId(1), proto_node("Second", vec![])).unwrap();
	second.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let first_hash = exported_content_hash(&mut first, &mut cache);
	let second_hash = exported_content_hash(&mut second, &mut cache);

	assert_ne!(first_hash, second_hash);
}

#[test]
fn caches_prepared_from_one_registry_compile_independently() {
	let prepared = PreparedRegistry::new(&test_registry());
	let mut first = Store::default();
	first.add_node(ROOT, NodeId(1), proto_node("First", vec![])).unwrap();
	first.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let mut second = Store::default();
	second.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	second.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	second.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let exported = |store: &mut Store| {
		compiled_with(store, &mut CompileCache::from_prepared(&prepared), |compiled| {
			assert_eq!(compiled.errors, []);
			proto_identifier(compiled, compiled.exports[0].unwrap()).map(str::to_string)
		})
	};

	assert_eq!(exported(&mut first).as_deref(), Some("First"));
	assert_eq!(exported(&mut second).as_deref(), Some("Double"));
}

#[test]
fn equal_parameters_of_different_documents_stay_distinct() {
	let mut cache = test_cache();
	let mut first = Store::default();
	let mut second = Store::default();
	for store in [&mut first, &mut second] {
		store.add_node(ROOT, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
		store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	}

	let first_hash = document_content_hash(&mut first, DocumentId(1), &mut cache);
	let second_hash = document_content_hash(&mut second, DocumentId(2), &mut cache);

	assert_ne!(first_hash, second_hash);
}

#[test]
fn recompiling_with_one_cache_gives_the_same_result() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let first_hash = exported_content_hash(&mut store, &mut cache);
	let second_hash = exported_content_hash(&mut store, &mut cache);

	assert_eq!(first_hash, second_hash);
}

fn exported_content_hash(store: &mut Store, cache: &mut CompileCache) -> ContentHash {
	document_content_hash(store, DOCUMENT, cache)
}

fn document_content_hash(store: &mut Store, id: DocumentId, cache: &mut CompileCache) -> ContentHash {
	let document = SingleDocument {
		id,
		snapshot: store.snapshot(&NoLinks),
	};
	let compiled = compile(id, &document, cache);
	compiled.content_hash(compiled.exports[0].unwrap())
}

#[test]
fn an_error_inside_a_collapsed_network_is_reported_at_the_node_holding_it() {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Collapsed).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 1 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(DEFINITION_ID, vec![number(1.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let paths = compiled(&mut store, |compiled| {
		compiled.errors.iter().map(|error| compiled.visible_path(error.instance, error.reading_node)).collect::<Vec<_>>()
	});

	assert_eq!(paths, [Some(vec![NodeId(2)])]);
}
