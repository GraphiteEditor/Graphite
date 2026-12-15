use super::*;
use crate::compile::{CompileError, CompileErrorKind};
use crate::description::Reflection;
use crate::registry::NodeMetadataDescription;

fn context_node(identifier: &str, compile_metadata: CompileMetadataDescription) -> NodeMetadataDescription {
	NodeMetadataDescription {
		identifier: identifier.to_string(),
		compile_metadata,
		adapter: None,
	}
}

fn footprint() -> Vec<String> {
	vec!["footprint".to_string()]
}

fn context_cache() -> CompileCache {
	let mut registry = test_registry();
	registry.nodes = vec![
		context_node(
			"Source",
			CompileMetadataDescription {
				reads: footprint(),
				..Default::default()
			},
		),
		context_node(
			"Offset",
			CompileMetadataDescription {
				binds: footprint(),
				..Default::default()
			},
		),
		context_node(
			"Monitor",
			CompileMetadataDescription {
				forbidden_reads: footprint(),
				..Default::default()
			},
		),
	];
	CompileCache::new(&registry)
}

fn monitor_reading(between: Option<&str>) -> Store {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	let monitored = match between {
		Some(identifier) => {
			store.add_node(ROOT, NodeId(2), proto_node(identifier, vec![reads(1)])).unwrap();
			2
		}
		None => 1,
	};
	store.add_node(ROOT, NodeId(3), proto_node("Monitor", vec![reads(monitored)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	store
}

fn forbidden_read_on_the_monitor() -> Vec<CompileError> {
	vec![CompileError {
		document: DOCUMENT,
		instance: root_instance(),
		network: ROOT,
		reading_node: Some(NodeId(3)),
		kind: CompileErrorKind::ForbiddenContextRead,
	}]
}

fn warnings(store: &mut Store, cache: &mut CompileCache) -> Vec<CompileError> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);
		compiled.warnings.clone()
	})
}

#[test]
fn a_node_forbidding_a_context_read_warns_about_its_input_reading_it() {
	let warnings = warnings(&mut monitor_reading(Some("Double")), &mut context_cache());

	assert_eq!(warnings, forbidden_read_on_the_monitor());
}

#[test]
fn a_feature_bound_upstream_is_no_forbidden_read() {
	let warnings = warnings(&mut monitor_reading(Some("Offset")), &mut context_cache());

	assert_eq!(warnings, []);
}

fn exported_analysis(store: &mut Store, cache: &mut CompileCache) -> (bool, usize) {
	let export = compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);
		compiled.exports[0].unwrap()
	});
	let analysis = cache.context_analysis.analysis(export);
	(analysis.supplies, cache.context_analysis.sources(analysis.dependencies.sources).len())
}

#[test]
fn only_a_node_binding_a_feature_its_inputs_read_supplies_it() {
	let mut cache = context_cache();
	let mut bound_over_a_reader = monitor_reading(None);
	bound_over_a_reader.add_node(ROOT, NodeId(4), proto_node("Offset", vec![reads(1)])).unwrap();
	bound_over_a_reader.set_export(ROOT, 0, Some(reads(4))).unwrap();
	let mut bound_over_nothing = Store::default();
	bound_over_nothing.add_node(ROOT, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
	bound_over_nothing.set_export(ROOT, 0, Some(reads(1))).unwrap();

	assert!(exported_analysis(&mut bound_over_a_reader, &mut cache).0);
	assert!(!exported_analysis(&mut bound_over_nothing, &mut cache).0);
}

#[test]
fn a_node_depends_on_every_source_upstream_of_it() {
	let source_id = || InputDescription::Reflection {
		reflection: Reflection::SourceId,
		ty: concrete("SourceId"),
	};
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("First", vec![source_id()])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Second", vec![source_id()])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1), reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("Double", vec![reads(3), reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();

	assert_eq!(exported_analysis(&mut store, &mut context_cache()).1, 2);
}

#[test]
fn a_forbidden_read_is_warned_about_again_on_recompile() {
	let mut cache = context_cache();
	let mut store = monitor_reading(None);
	warnings(&mut store, &mut cache);

	assert_eq!(warnings(&mut store, &mut cache), forbidden_read_on_the_monitor());
}

fn readers_of_the_monitor() -> Store {
	let mut store = monitor_reading(None);
	store.add_node(ROOT, NodeId(4), proto_node("Double", vec![reads(3)])).unwrap();
	store.add_node(ROOT, NodeId(5), proto_node("Double", vec![reads(4)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(5))).unwrap();
	store
}

#[test]
fn a_forbidden_read_is_warned_about_on_every_compile_while_its_readers_are_reused() {
	let mut cache = context_cache();
	let mut store = readers_of_the_monitor();
	let compile = |store: &mut Store, cache: &mut CompileCache| compiled_with(store, cache, |compiled| (compiled.warnings.clone(), compiled.lowered_nodes, compiled.exports[0]));

	let (first_warnings, first_lowered_nodes, first_export) = compile(&mut store, &mut cache);
	let (second_warnings, second_lowered_nodes, second_export) = compile(&mut store, &mut cache);

	assert_eq!(first_warnings, forbidden_read_on_the_monitor());
	assert_eq!(second_warnings, first_warnings);
	assert_eq!((first_lowered_nodes, second_lowered_nodes), (4, 1));
	assert!(first_export.is_some());
	assert_eq!(second_export, first_export);
}

#[test]
fn a_node_downstream_of_a_warning_is_found_by_a_lookup() {
	let mut cache = context_cache();
	let mut store = readers_of_the_monitor();
	let export = compiled_with(&mut store, &mut cache, |compiled| compiled.exports[0]);
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};

	let looked_up = cache.output_at(&document, DOCUMENT, DOCUMENT, &[NodeId(5)], 0);
	let read_by_the_reader = cache.input_at(&document, DOCUMENT, DOCUMENT, &[NodeId(5)], 0);

	assert!(export.is_some());
	assert_eq!(looked_up, export);
	assert_eq!(read_by_the_reader, cache.output_at(&document, DOCUMENT, DOCUMENT, &[NodeId(4)], 0));
	assert!(read_by_the_reader.is_some());
}
