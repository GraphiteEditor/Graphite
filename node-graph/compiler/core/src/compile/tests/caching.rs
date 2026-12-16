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
fn rewiring_upstream_to_an_equal_shaped_node_lowers_the_consumers_with_unchanged_hashes_again() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("Double", vec![reads(3)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();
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

fn missing_source_error(instance: InstancePathId, network: NetworkLocation) -> CompileError {
	CompileError {
		document: DOCUMENT,
		instance,
		network,
		reading_node: Some(NodeId(1)),
		kind: CompileErrorKind::MissingNode { node: NodeId(2) },
	}
}

fn chain_reading_a_missing_source() -> Store {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("Double", vec![reads(3)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();
	store
}

fn errors_and_lowered_nodes(store: &mut Store, cache: &mut CompileCache) -> (Vec<CompileError>, usize) {
	recompiled(store, cache, |compiled| (compiled.errors.clone(), compiled.lowered_nodes))
}

fn innermost_identifier(store: &mut Store, cache: &mut CompileCache) -> Option<String> {
	recompiled(store, cache, |compiled| {
		let mut current = compiled.exports[0]?;
		while let Some(&input) = compiled.inputs(current).first() {
			current = input;
		}
		proto_identifier(compiled, current).map(str::to_string)
	})
}

#[test]
fn an_error_upstream_is_reported_on_every_compile_while_only_the_reporting_node_is_lowered_again() {
	let mut cache = test_cache();
	let mut store = chain_reading_a_missing_source();
	let expected = [missing_source_error(root_instance(), ROOT)];

	let (first_errors, first_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	let (second_errors, second_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	let (third_errors, third_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);

	assert_eq!(first_errors, expected);
	assert_eq!(second_errors, expected);
	assert_eq!(third_errors, expected);
	assert_eq!((first_lowered_nodes, second_lowered_nodes, third_lowered_nodes), (3, 1, 1));
}

#[test]
fn a_hidden_node_neither_lowers_nor_reports_the_nodes_that_feed_only_its_unused_inputs() {
	let mut cache = test_cache();
	let mut store = chain_reading_a_missing_source();
	store.add_node(ROOT, NodeId(5), proto_node("Source", vec![])).unwrap();
	let hidden = NodeDescription {
		visible: false,
		..proto_node("Double", vec![reads(5), reads(1)])
	};
	store.add_node(ROOT, NodeId(6), hidden).unwrap();
	store.set_export(ROOT, 0, Some(reads(6))).unwrap();

	let (first_errors, first_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	let (second_errors, second_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);

	assert_eq!(first_errors, []);
	assert_eq!(second_errors, first_errors);
	assert_eq!((first_lowered_nodes, second_lowered_nodes), (2, 0));
	assert_eq!(innermost_identifier(&mut store, &mut cache).as_deref(), Some("Source"));
}

#[test]
fn fixing_the_cause_of_an_error_removes_it_and_updates_the_downstream_result() {
	let mut cache = test_cache();
	let mut store = chain_reading_a_missing_source();
	errors_and_lowered_nodes(&mut store, &mut cache);
	errors_and_lowered_nodes(&mut store, &mut cache);

	store.add_node(ROOT, NodeId(2), proto_node("Source", vec![])).unwrap();
	let (errors, _) = errors_and_lowered_nodes(&mut store, &mut cache);

	assert_eq!(errors, []);
	assert_eq!(innermost_identifier(&mut store, &mut cache).as_deref(), Some("Source"));
}

#[test]
fn editing_a_clean_node_elsewhere_keeps_reporting_the_error_upstream_of_reused_nodes() {
	let mut cache = test_cache();
	let mut store = chain_reading_a_missing_source();
	store.add_node(ROOT, NodeId(5), proto_node("Unrelated", vec![])).unwrap();
	store.set_export(ROOT, 1, Some(reads(5))).unwrap();
	errors_and_lowered_nodes(&mut store, &mut cache);

	store.replace_node(ROOT, NodeId(5), proto_node("Triple", vec![])).unwrap();
	let (errors, lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);

	assert_eq!(errors, [missing_source_error(root_instance(), ROOT)]);
	assert_eq!(lowered_nodes, 2);
	assert_eq!(exported_identifier(&mut store, &mut cache, 1).as_deref(), Some("Triple"));
}

#[test]
fn an_error_inside_a_nested_network_is_reported_while_its_reader_in_the_parent_is_reused() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("Double", vec![reads(3)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(4))).unwrap();

	let (first_errors, first_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	let (second_errors, second_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	let instance = recompiled(&mut store, &mut cache, |compiled| instance_at(compiled, &[(3, DEFINITION_ID)])).unwrap();

	assert_eq!(first_errors, [missing_source_error(instance, DEFINITION)]);
	assert_eq!(second_errors, first_errors);
	assert_eq!((first_lowered_nodes, second_lowered_nodes), (3, 2));
}

#[test]
fn a_cycle_is_reported_on_every_compile_whichever_of_its_nodes_is_entered_first() {
	let mut cache = test_cache();
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	let cycle_kinds = |errors: Vec<CompileError>| errors.into_iter().map(|error| error.kind).collect::<Vec<_>>();

	let (first_errors, _) = errors_and_lowered_nodes(&mut store, &mut cache);
	store.set_export(ROOT, 1, Some(reads(2))).unwrap();
	let (second_errors, second_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);
	let (third_errors, third_lowered_nodes) = errors_and_lowered_nodes(&mut store, &mut cache);

	assert_eq!(cycle_kinds(first_errors), [CompileErrorKind::Cycle]);
	assert_eq!(cycle_kinds(second_errors.clone()), [CompileErrorKind::Cycle]);
	assert_eq!(third_errors, second_errors);
	assert_eq!((second_lowered_nodes, third_lowered_nodes), (3, 3));
}
