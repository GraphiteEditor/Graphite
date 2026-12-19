use super::*;
use crate::compile::{CompileError, CompileErrorKind};
use crate::description::ScopeInjection;

const PARENT_ID: NetworkId = NetworkId(8);
const PARENT: NetworkLocation = NetworkLocation::Definition(PARENT_ID);

fn inject(store: &mut Store, location: NetworkLocation, node: u64) {
	let injection = ScopeInjection::Node {
		node: NodeId(node),
		ty: concrete("f64"),
	};
	store.set_scope_injection(location, "number".to_string(), Some(injection)).unwrap();
}

fn read_scope(store: &mut Store, cache: &mut CompileCache) -> Option<String> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let reader = compiled.exports[0]?;
		proto_identifier(compiled, *compiled.inputs(reader).first()?).map(str::to_string)
	})
}

fn store_with_reader_inside_parent() -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Reader", vec![scope("number")])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();

	store.add_network(PARENT_ID, PathReporting::Own).unwrap();
	store.add_node(PARENT, NodeId(2), network_node(DEFINITION_ID, vec![])).unwrap();
	store.add_node(PARENT, NodeId(3), proto_node("ParentNumber", vec![])).unwrap();
	store.set_export(PARENT, 0, Some(reads(2))).unwrap();

	store.add_node(ROOT, NodeId(4), network_node(PARENT_ID, vec![])).unwrap();
	store.add_node(ROOT, NodeId(5), proto_node("RootNumber", vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();
	inject(&mut store, ROOT, 5);
	store
}

#[test]
fn a_scope_input_reads_the_node_its_network_injects() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Number", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Reader", vec![scope("number")])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	inject(&mut store, ROOT, 1);

	assert_eq!(read_scope(&mut store, &mut test_cache()).as_deref(), Some("Number"));
}

#[test]
fn a_reader_inside_nested_instances_binds_the_root_injection() {
	let mut store = store_with_reader_inside_parent();

	assert_eq!(read_scope(&mut store, &mut test_cache()).as_deref(), Some("RootNumber"));
}

#[test]
fn a_reader_binds_the_closest_injection() {
	let mut store = store_with_reader_inside_parent();
	inject(&mut store, PARENT, 3);

	assert_eq!(read_scope(&mut store, &mut test_cache()).as_deref(), Some("ParentNumber"));
}

#[test]
fn adding_and_removing_a_closer_injection_rebinds_on_recompile() {
	let mut cache = test_cache();
	let mut store = store_with_reader_inside_parent();
	read_scope(&mut store, &mut cache);

	inject(&mut store, PARENT, 3);
	let with_parent_injection = read_scope(&mut store, &mut cache);
	store.set_scope_injection(PARENT, "number".to_string(), None).unwrap();
	let without_parent_injection = read_scope(&mut store, &mut cache);

	assert_eq!(with_parent_injection.as_deref(), Some("ParentNumber"));
	assert_eq!(without_parent_injection.as_deref(), Some("RootNumber"));
}

#[test]
fn an_injected_node_reading_another_injection_lowers_after_it() {
	for reader_interns_its_key_first in [false, true] {
		let (outer_key, inner_key) = ("number", "base");
		let mut store = Store::default();
		let add_reader = |store: &mut Store| store.add_node(ROOT, NodeId(3), proto_node("Reader", vec![scope(outer_key)])).unwrap();
		if reader_interns_its_key_first {
			add_reader(&mut store);
		}
		store.add_node(ROOT, NodeId(1), proto_node("Number", vec![])).unwrap();
		store.add_node(ROOT, NodeId(2), proto_node("Double", vec![scope(inner_key)])).unwrap();
		if !reader_interns_its_key_first {
			add_reader(&mut store);
		}
		store.set_export(ROOT, 0, Some(reads(3))).unwrap();
		for (key, node) in [(inner_key, 1), (outer_key, 2)] {
			let injection = ScopeInjection::Node {
				node: NodeId(node),
				ty: concrete("f64"),
			};
			store.set_scope_injection(ROOT, key.to_string(), Some(injection)).unwrap();
		}

		compiled(&mut store, |compiled| {
			assert_eq!(compiled.errors, []);

			let double = compiled.inputs(compiled.exports[0].unwrap())[0];
			assert_eq!(proto_identifier(compiled, compiled.inputs(double)[0]), Some("Number"));
		});
	}
}

#[test]
fn removing_the_injected_node_is_reported_on_recompile() {
	let mut cache = test_cache();
	let mut store = store_with_reader_inside_parent();
	read_scope(&mut store, &mut cache);

	store.remove_node(ROOT, NodeId(5)).unwrap();

	let (errors, instance) = compiled_with(&mut store, &mut cache, |compiled| {
		(compiled.errors.clone(), instance_at(compiled, &[(4, PARENT_ID), (2, DEFINITION_ID)]))
	});
	assert_eq!(
		errors,
		[CompileError {
			document: DOCUMENT,
			instance: instance.unwrap(),
			network: DEFINITION,
			reading_node: Some(NodeId(1)),
			kind: CompileErrorKind::MissingNode { node: NodeId(5) },
		}]
	);
}

#[test]
fn an_error_of_an_injection_read_by_a_reused_nested_reader_is_reported_until_fixed() {
	let mut cache = test_cache();
	let mut store = store_with_reader_inside_parent();
	store.replace_node(ROOT, NodeId(5), proto_node("RootNumber", vec![reads(9)])).unwrap();
	let expected = [CompileError {
		document: DOCUMENT,
		instance: root_instance(),
		network: ROOT,
		reading_node: Some(NodeId(5)),
		kind: CompileErrorKind::MissingNode { node: NodeId(9) },
	}];
	let errors_and_lowered_nodes = |store: &mut Store, cache: &mut CompileCache| compiled_with(store, cache, |compiled| (compiled.errors.clone(), compiled.lowered_nodes));

	let (first_errors, _) = errors_and_lowered_nodes(&mut store, &mut cache);
	let (second_errors, second_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	store.add_node(ROOT, NodeId(9), proto_node("Source", vec![])).unwrap();

	assert_eq!(first_errors, expected);
	assert_eq!(second_errors, expected);
	assert_eq!(second_lowered_nodes, 1);
	assert_eq!(read_scope(&mut store, &mut cache).as_deref(), Some("RootNumber"));
}

#[test]
fn editing_the_injected_node_reaches_nested_readers_on_recompile() {
	let mut cache = test_cache();
	let mut store = store_with_reader_inside_parent();
	read_scope(&mut store, &mut cache);

	store.replace_node(ROOT, NodeId(5), proto_node("EditedNumber", vec![])).unwrap();

	assert_eq!(read_scope(&mut store, &mut cache).as_deref(), Some("EditedNumber"));
}

fn inject_value(store: &mut Store, location: NetworkLocation, value: f64) {
	let InputDescription::Value(value) = number(value) else {
		unreachable!("a number is a value input")
	};
	store.set_scope_injection(location, "number".to_string(), Some(ScopeInjection::Value(value))).unwrap();
}

fn injected_constant(store: &mut Store, cache: &mut CompileCache) -> Option<f64> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let reader = compiled.exports[0]?;
		let IrNodeKind::Constant(constant) = compiled.node(compiled.inputs(reader)[0]).kind else {
			return None;
		};
		compiled.constant(constant).downcast_ref::<f64>().copied()
	})
}

#[test]
fn a_reader_inside_nested_instances_reads_an_injected_value() {
	let mut store = store_with_reader_inside_parent();
	inject_value(&mut store, ROOT, 2.);

	assert_eq!(injected_constant(&mut store, &mut test_cache()), Some(2.));
}

#[test]
fn changing_an_injected_value_reaches_a_reused_reader_on_recompile() {
	let mut cache = test_cache();
	let mut store = store_with_reader_inside_parent();
	inject_value(&mut store, ROOT, 1.);
	injected_constant(&mut store, &mut cache);

	inject_value(&mut store, ROOT, 3.);

	assert_eq!(injected_constant(&mut store, &mut cache), Some(3.));
}

fn store_with_injected_node_reading_an_import() -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Reader", vec![scope("number")])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();

	store.add_network(PARENT_ID, PathReporting::Own).unwrap();
	store.add_node(PARENT, NodeId(2), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.add_node(PARENT, NodeId(3), network_node(DEFINITION_ID, vec![])).unwrap();
	store.set_export(PARENT, 0, Some(reads(3))).unwrap();
	inject(&mut store, PARENT, 2);

	store.add_node(ROOT, NodeId(4), proto_node("First", vec![])).unwrap();
	store.add_node(ROOT, NodeId(5), proto_node("Second", vec![])).unwrap();
	store.add_node(ROOT, NodeId(6), network_node(PARENT_ID, vec![reads(4)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(6))).unwrap();
	store.set_export(ROOT, 1, Some(reads(5))).unwrap();
	store
}

fn import_read_through_the_scope(store: &mut Store, cache: &mut CompileCache) -> Option<String> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let reader = compiled.exports[0]?;
		let injected = *compiled.inputs(reader).first()?;
		proto_identifier(compiled, *compiled.inputs(injected).first()?).map(str::to_string)
	})
}

#[test]
fn a_nested_reader_rebinds_when_the_imports_of_the_injecting_instance_change() {
	let mut cache = test_cache();
	let mut store = store_with_injected_node_reading_an_import();
	let original = import_read_through_the_scope(&mut store, &mut cache);

	store.set_input(ROOT, NodeId(6), 0, reads(5)).unwrap();

	assert_eq!(original.as_deref(), Some("First"));
	assert_eq!(import_read_through_the_scope(&mut store, &mut cache).as_deref(), Some("Second"));
}

#[test]
fn nested_lowered_nodes_are_reused_while_their_imports_and_bindings_are_unchanged() {
	let mut cache = test_cache();
	let mut store = store_with_injected_node_reading_an_import();
	store.add_node(ROOT, NodeId(7), proto_node("RootNumber", vec![])).unwrap();
	inject(&mut store, ROOT, 7);
	store.set_scope_injection(PARENT, "number".to_string(), None).unwrap();
	let lowered_nodes = |store: &mut Store, cache: &mut CompileCache| compiled_with(store, cache, |compiled| compiled.lowered_nodes);
	lowered_nodes(&mut store, &mut cache);
	let unchanged = lowered_nodes(&mut store, &mut cache);

	store.set_input(ROOT, NodeId(6), 0, reads(5)).unwrap();

	assert_eq!(unchanged, 0);
	assert_eq!(lowered_nodes(&mut store, &mut cache), 2);
}
