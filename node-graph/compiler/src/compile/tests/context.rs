use super::*;
use crate::compile::{CompileError, CompileErrorKind};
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

#[test]
fn a_forbidden_read_is_warned_about_again_on_recompile() {
	let mut cache = context_cache();
	let mut store = monitor_reading(None);
	warnings(&mut store, &mut cache);

	assert_eq!(warnings(&mut store, &mut cache), forbidden_read_on_the_monitor());
}
