use super::*;
use crate::compile::{CompileError, CompileErrorKind, InstancePathId};
use crate::description::ScopeInjection;
use crate::registry::{GlobalInjectionDescription, ImplicitInputDescription};

const PARENT_ID: NetworkId = NetworkId(8);
const PARENT: NetworkLocation = NetworkLocation::Definition(PARENT_ID);

fn global(key: &str, identifier: &str, scope_inputs: &[&str]) -> GlobalInjectionDescription {
	GlobalInjectionDescription {
		key: key.to_string(),
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs: scope_inputs.iter().map(|key| ImplicitInputDescription::Scope((*key).to_string())).collect(),
	}
}

fn cache_with_globals(globals: Vec<GlobalInjectionDescription>) -> CompileCache {
	let mut registry = test_registry();
	registry.global_injections = globals;
	CompileCache::new(&registry)
}

fn inject(store: &mut Store, location: NetworkLocation, key: &str, node: u64) {
	let injection = ScopeInjection::Node {
		node: NodeId(node),
		ty: concrete("f64"),
	};
	store.set_scope_injection(location, key.to_string(), Some(injection)).unwrap();
}

fn root_reader(key: &str) -> Store {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Reader", vec![scope(key)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store
}

fn read_chain(store: &mut Store, cache: &mut CompileCache) -> Vec<String> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let mut chain = Vec::new();
		let mut current = compiled.inputs(compiled.exports[0].unwrap()).first().copied();
		while let Some(id) = current {
			chain.push(proto_identifier(compiled, id).unwrap().to_string());
			current = compiled.inputs(id).first().copied();
		}
		chain
	})
}

#[test]
fn a_scope_without_an_injection_reads_the_global_injection() {
	let mut cache = cache_with_globals(vec![global("number", "Number", &[])]);

	assert_eq!(read_chain(&mut root_reader("number"), &mut cache), ["Number"]);
}

#[test]
fn an_injection_in_the_document_shadows_the_global_injection() {
	let mut cache = cache_with_globals(vec![global("number", "Number", &[])]);
	let mut store = root_reader("number");
	store.add_node(ROOT, NodeId(2), proto_node("RootNumber", vec![])).unwrap();
	inject(&mut store, ROOT, "number", 2);

	assert_eq!(read_chain(&mut store, &mut cache), ["RootNumber"]);
}

#[test]
fn a_global_injection_reads_the_root_injections_from_inside_an_instance() {
	let mut cache = cache_with_globals(vec![global("doubled", "Double", &["number"])]);
	let mut store = Store::default();
	store.add_network(PARENT_ID).unwrap();
	store.add_node(PARENT, NodeId(1), proto_node("Reader", vec![scope("doubled")])).unwrap();
	store.add_node(PARENT, NodeId(2), proto_node("ParentNumber", vec![])).unwrap();
	inject(&mut store, PARENT, "number", 2);
	store.set_export(PARENT, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(PARENT_ID, vec![])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("RootNumber", vec![])).unwrap();
	inject(&mut store, ROOT, "number", 4);
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();

	assert_eq!(read_chain(&mut store, &mut cache), ["Double", "RootNumber"]);
}

#[test]
fn a_global_injection_reads_a_value_injected_at_the_root() {
	let mut cache = cache_with_globals(vec![global("doubled", "Double", &["number"])]);
	let mut store = root_reader("doubled");
	let InputDescription::Value(value) = number(2.) else { unreachable!("a number is a value input") };
	store.set_scope_injection(ROOT, "number".to_string(), Some(ScopeInjection::Value(value))).unwrap();

	compiled_with(&mut store, &mut cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let doubled = compiled.inputs(compiled.exports[0].unwrap())[0];
		assert_eq!(proto_identifier(compiled, doubled), Some("Double"));
		assert!(matches!(compiled.node(compiled.inputs(doubled)[0]).kind, IrNodeKind::Constant(_)));
	});
}

#[test]
fn a_global_injection_reads_another_global_injection() {
	let mut cache = cache_with_globals(vec![global("doubled", "Double", &["number"]), global("number", "Number", &[])]);

	assert_eq!(read_chain(&mut root_reader("doubled"), &mut cache), ["Double", "Number"]);
}

#[test]
fn global_injections_reading_each_other_report_a_cycle_on_the_reader() {
	let mut cache = cache_with_globals(vec![global("first", "First", &["second"]), global("second", "Second", &["first"])]);

	let errors = compiled_with(&mut root_reader("first"), &mut cache, |compiled| compiled.errors.clone());

	assert_eq!(
		errors,
		[CompileError {
			document: DOCUMENT,
			instance: InstancePathId::ROOT,
			network: ROOT,
			reading_node: Some(NodeId(1)),
			kind: CompileErrorKind::Cycle,
		}]
	);
}

#[test]
fn a_root_injection_reading_a_global_lowers_after_the_injections_the_global_reads() {
	for reader_interns_its_key_first in [false, true] {
		let mut cache = cache_with_globals(vec![global("doubled", "Double", &["base"])]);
		let mut store = Store::default();
		let add_reader = |store: &mut Store| store.add_node(ROOT, NodeId(2), proto_node("Reader", vec![scope("doubled")])).unwrap();
		if reader_interns_its_key_first {
			add_reader(&mut store);
		}
		store.add_node(ROOT, NodeId(1), proto_node("Number", vec![])).unwrap();
		if !reader_interns_its_key_first {
			add_reader(&mut store);
		}
		store.add_node(ROOT, NodeId(3), proto_node("Offset", vec![scope("reader")])).unwrap();
		store.set_export(ROOT, 0, Some(reads(3))).unwrap();
		inject(&mut store, ROOT, "base", 1);
		inject(&mut store, ROOT, "reader", 2);

		assert_eq!(read_chain(&mut store, &mut cache), ["Reader", "Double", "Number"]);
	}
}
