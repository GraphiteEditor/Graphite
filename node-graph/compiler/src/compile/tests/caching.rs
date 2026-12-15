use super::*;
use crate::compile::{CompileError, CompileErrorKind};
use crate::ids::ValueCell;

fn recompiled<Result>(store: &mut Store, cache: &mut CompileCache, inspect: impl FnOnce(&CompiledGraph) -> Result) -> Result {
	compiled_with(store, cache, inspect)
}

fn lowered_nodes(store: &mut Store, cache: &mut CompileCache) -> usize {
	recompiled(store, cache, |compiled| compiled.lowered_nodes)
}

fn exported_identifier(store: &mut Store, cache: &mut CompileCache, export: usize) -> Option<String> {
	recompiled(store, cache, |compiled| proto_identifier(compiled, compiled.exports[export]?).map(str::to_string))
}

fn parameter_cell_read_by_export(store: &mut Store, cache: &mut CompileCache) -> Option<ValueCell> {
	recompiled(store, cache, |compiled| {
		let mut current = compiled.exports[0]?;
		loop {
			match compiled.node(current).kind {
				IrNodeKind::Parameter(parameter) => return Some(compiled.parameter(parameter).cell),
				_ => current = *compiled.inputs(current).first()?,
			}
		}
	})
}

fn offset_cell(network: NetworkLocation, node: u64) -> ValueCell {
	ValueCell::Input {
		network,
		node: NodeId(node),
		index: 0,
	}
}

#[test]
fn recompiling_an_unchanged_store_lowers_nothing() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	assert_eq!(lowered_nodes(&mut store, &mut cache), 2);
	assert_eq!(lowered_nodes(&mut store, &mut cache), 0);
	assert_eq!(exported_identifier(&mut store, &mut cache, 0).as_deref(), Some("Double"));
}

#[test]
fn an_edit_lowers_only_the_edited_node_and_its_consumers() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("Unrelated", vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	store.set_export(ROOT, 1, Some(reads(4))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	store.set_visibility(ROOT, NodeId(2), false).unwrap();

	assert_eq!(lowered_nodes(&mut store, &mut cache), 2);
}

#[test]
fn a_parameter_value_edit_lowers_nothing() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();

	assert_eq!(lowered_nodes(&mut store, &mut cache), 0);
}

#[test]
fn rewiring_to_an_equal_shaped_node_reads_its_cell() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	store.set_input(ROOT, NodeId(3), 0, reads(2)).unwrap();

	assert_eq!(parameter_cell_read_by_export(&mut store, &mut cache), Some(offset_cell(ROOT, 2)));
}

#[test]
fn changed_imports_lower_the_instance_again() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(4), network_node(DEFINITION_ID, vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	store.set_input(ROOT, NodeId(4), 0, reads(3)).unwrap();

	assert_eq!(parameter_cell_read_by_export(&mut store, &mut cache), Some(offset_cell(ROOT, 3)));
}

#[test]
fn an_unchanged_instance_is_reused_whole_and_keeps_its_cached_outputs() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.add_node(DEFINITION, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(2))).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(4), network_node(DEFINITION_ID, vec![reads(3)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();
	lowered_nodes(&mut store, &mut cache);
	let reused = lowered_nodes(&mut store, &mut cache);

	store.set_visibility(DEFINITION, NodeId(2), false).unwrap();

	assert_eq!(reused, 0);
	assert_eq!(lowered_nodes(&mut store, &mut cache), 2);
}

#[test]
fn an_edit_inside_a_definition_reaches_every_instance() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(4), network_node(DEFINITION_ID, vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	store.set_export(ROOT, 1, Some(reads(4))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	store.replace_node(DEFINITION, NodeId(1), proto_node("Triple", vec![InputDescription::Import { index: 0 }])).unwrap();

	assert_eq!(exported_identifier(&mut store, &mut cache, 0).as_deref(), Some("Triple"));
	assert_eq!(exported_identifier(&mut store, &mut cache, 1).as_deref(), Some("Triple"));
}

#[test]
fn a_node_edited_while_unreached_is_lowered_again() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store.replace_node(ROOT, NodeId(2), proto_node("Triple", vec![reads(1)])).unwrap();
	lowered_nodes(&mut store, &mut cache);
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	assert_eq!(exported_identifier(&mut store, &mut cache, 0).as_deref(), Some("Triple"));
}

#[test]
fn errors_are_reported_again_on_recompile() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	let expected = [CompileError {
		document: DOCUMENT,
		instance: root_instance(),
		network: ROOT,
		reading_node: Some(NodeId(1)),
		kind: CompileErrorKind::MissingNode { node: NodeId(2) },
	}];

	let first = recompiled(&mut store, &mut cache, |compiled| compiled.errors.clone());
	let second = recompiled(&mut store, &mut cache, |compiled| compiled.errors.clone());

	assert_eq!(first, expected);
	assert_eq!(second, expected);
}

#[test]
fn a_full_arena_is_flushed_before_compiling() {
	let mut cache = CompileCache::new(&test_registry()).with_flush_threshold(1);
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	lowered_nodes(&mut store, &mut cache);

	assert_eq!(lowered_nodes(&mut store, &mut cache), 2);
	assert_eq!(exported_identifier(&mut store, &mut cache, 0).as_deref(), Some("Double"));
}

#[test]
fn a_node_of_a_flushed_arena_has_no_inputs() {
	let mut cache = CompileCache::new(&test_registry()).with_flush_threshold(1);
	let mut flushed = Store::default();
	flushed.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	flushed.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	flushed.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(2)])).unwrap();
	flushed.set_export(ROOT, 0, Some(reads(3))).unwrap();
	let mut smaller = Store::default();
	smaller.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	smaller.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let (stale_export, stale_generation) = recompiled(&mut flushed, &mut cache, |compiled| (compiled.exports[0], compiled.arena_generation));
	let stale_export = stale_export.unwrap();

	let generation = recompiled(&mut smaller, &mut cache, |compiled| compiled.arena_generation);

	assert_ne!(generation, stale_generation);
	assert_eq!(cache.inputs(stale_export), []);
	assert!(cache.context_dependencies(stale_export).is_none());
}
