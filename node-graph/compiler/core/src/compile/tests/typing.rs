use super::*;
use crate::compile::{CompileError, CompileErrorKind};
use crate::ir::ImplementationId;
use crate::registry::{AdapterDescription, AdapterKind, NodeMetadataDescription};
use crate::types::TypeKind;

fn signature(identifier: &str, call_argument: &str, inputs: &[TypeHandle], output: TypeHandle) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete(call_argument),
		inputs: inputs.iter().map(|&input| context_function(input)).collect(),
		output,
	}
}

fn generic(name: &str) -> TypeHandle {
	TypeHandle::generic(name)
}

fn cache_with(signatures: Vec<SignatureDescription>) -> CompileCache {
	CompileCache::new(&RegistryDescription {
		context: concrete("Context"),
		signatures,
		nodes: Vec::new(),
		nullification: None,
		global_injections: Vec::new(),
	})
}

fn text(value: &str) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: concrete("String"),
		hash: ContentHash::of(&value),
		payload: Arc::new(value.to_string()),
		constant: None,
	})
}

fn store_reading(identifier: &str, inputs: Vec<InputDescription>) -> Store {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node(identifier, inputs)).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store
}

struct Typed {
	implementation: Option<ImplementationId>,
	output: Option<String>,
	errors: Vec<CompileError>,
}

fn typed(store: &mut Store, cache: &mut CompileCache) -> Typed {
	compiled_with(store, cache, |compiled| {
		let exported = compiled.exports[0].map(|id| compiled.node(id));
		let implementation = exported.and_then(|node| match node.kind {
			IrNodeKind::Proto { implementation, .. } => Some(implementation),
			_ => None,
		});
		let output = exported.and_then(|node| match node.ty.kind() {
			TypeKind::Concrete(name) => Some(name.to_string()),
			_ => None,
		});
		Typed {
			implementation,
			output,
			errors: compiled.errors.clone(),
		}
	})
}

fn reported_on_node_1(kind: CompileErrorKind) -> Vec<CompileError> {
	vec![CompileError {
		document: DOCUMENT,
		instance: root_instance(),
		network: ROOT,
		reading_node: Some(NodeId(1)),
		kind,
	}]
}

#[test]
fn a_node_selects_the_signature_matching_its_input_types() {
	let mut cache = cache_with(vec![
		signature("Scale", "Context", &[concrete("f64")], concrete("f64")),
		signature("Scale", "Context", &[concrete("String")], concrete("String")),
	]);

	let typed = typed(&mut store_reading("Scale", vec![text("wide")]), &mut cache);

	assert_eq!(typed.errors, []);
	assert_eq!(typed.implementation, Some(ImplementationId(1)));
	assert_eq!(typed.output.as_deref(), Some("String"));
}

#[test]
fn a_generic_output_takes_the_type_bound_by_an_input() {
	let mut cache = cache_with(vec![signature("Identity", "Context", &[generic("T")], generic("T"))]);

	let typed = typed(&mut store_reading("Identity", vec![number(1.)]), &mut cache);

	assert_eq!(typed.output.as_deref(), Some("f64"));
}

#[test]
fn conflicting_bindings_of_one_generic_do_not_match() {
	let mut cache = cache_with(vec![signature("Pair", "Context", &[generic("T"), generic("T")], generic("T"))]);

	let typed = typed(&mut store_reading("Pair", vec![number(1.), text("one")]), &mut cache);

	assert_eq!(typed.errors, reported_on_node_1(CompileErrorKind::NoImplementation));
}

#[test]
fn a_node_without_a_matching_signature_is_reported() {
	let mut cache = cache_with(vec![signature("Scale", "Context", &[concrete("f64")], concrete("f64"))]);

	let typed = typed(&mut store_reading("Scale", vec![text("wide")]), &mut cache);

	assert_eq!(typed.errors, reported_on_node_1(CompileErrorKind::NoImplementation));
}

#[test]
fn two_signatures_matching_alike_are_ambiguous() {
	let mut cache = cache_with(vec![
		signature("Scale", "Context", &[generic("T")], concrete("f64")),
		signature("Scale", "Context", &[concrete("f64")], concrete("f64")),
	]);

	let typed = typed(&mut store_reading("Scale", vec![number(1.)]), &mut cache);

	assert_eq!(typed.errors, reported_on_node_1(CompileErrorKind::AmbiguousImplementation));
}

#[test]
fn equal_selections_are_resolved_once() {
	let mut cache = cache_with(vec![signature("Scale", "Context", &[concrete("f64")], concrete("f64"))]);
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Scale", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Scale", vec![number(2.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store.set_export(ROOT, 1, Some(reads(2))).unwrap();

	compiled_with(&mut store, &mut cache, |compiled| assert_eq!(compiled.errors, []));

	assert_eq!(cache.selections.len(), 1);
}

fn list_of(element: &str) -> TypeHandle {
	TypeHandle::list(concrete(element))
}

fn adapter(identifier: &str, kind: AdapterKind) -> NodeMetadataDescription {
	NodeMetadataDescription {
		identifier: identifier.to_string(),
		compile_metadata: CompileMetadataDescription::default(),
		adapter: Some(AdapterDescription { kind, secondary_inputs: Vec::new() }),
	}
}

fn cache_with_adapters(signatures: Vec<SignatureDescription>) -> CompileCache {
	cache_with_extra_adapters(signatures, &[])
}

fn cache_with_extra_adapters(mut signatures: Vec<SignatureDescription>, extra_adapters: &[(&str, AdapterKind)]) -> CompileCache {
	signatures.extend([
		signature("Parse", "Context", &[concrete("String")], concrete("f64")),
		signature("Truncate", "Context", &[concrete("f64")], concrete("i64")),
		signature("Raise", "Context", &[concrete("f64")], list_of("f64")),
	]);
	let mut nodes = vec![
		adapter("Parse", AdapterKind::Conversion),
		adapter("Truncate", AdapterKind::Conversion),
		adapter("Raise", AdapterKind::Rank),
	];
	nodes.extend(extra_adapters.iter().map(|&(identifier, kind)| adapter(identifier, kind)));

	CompileCache::new(&RegistryDescription {
		context: concrete("Context"),
		signatures,
		nodes,
		nullification: None,
		global_injections: Vec::new(),
	})
}

fn exported_input_chain(store: &mut Store, cache: &mut CompileCache) -> Vec<String> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let mut chain = Vec::new();
		let mut current = compiled.exports[0];
		while let Some(id) = current {
			let IrNodeKind::Proto { identifier, .. } = compiled.node(id).kind else { break };
			chain.push(compiled.identifier(identifier).to_string());
			current = compiled.inputs(id).first().copied();
		}
		chain
	})
}

#[test]
fn an_exact_match_needs_no_adapter() {
	let mut cache = cache_with_adapters(vec![
		signature("Scale", "Context", &[concrete("f64")], concrete("f64")),
		signature("Scale", "Context", &[concrete("String")], concrete("String")),
	]);

	let chain = exported_input_chain(&mut store_reading("Scale", vec![text("wide")]), &mut cache);

	assert_eq!(chain, ["Scale"]);
}

#[test]
fn a_conversion_is_inserted_where_no_signature_matches_exactly() {
	let mut cache = cache_with_adapters(vec![signature("Scale", "Context", &[concrete("f64")], concrete("f64"))]);

	let chain = exported_input_chain(&mut store_reading("Scale", vec![text("2")]), &mut cache);

	assert_eq!(chain, ["Scale", "Parse"]);
}

#[test]
fn a_rank_adapter_is_preferred_over_a_conversion() {
	let mut cache = cache_with_adapters(vec![
		signature("Sum", "Context", &[concrete("i64")], concrete("i64")),
		signature("Sum", "Context", &[list_of("f64")], concrete("f64")),
	]);

	let chain = exported_input_chain(&mut store_reading("Sum", vec![number(1.)]), &mut cache);

	assert_eq!(chain, ["Sum", "Raise"]);
}

#[test]
fn a_conversion_and_a_rank_adapter_combine_on_one_edge() {
	let mut cache = cache_with_adapters(vec![signature("Sum", "Context", &[list_of("f64")], concrete("f64"))]);

	let chain = exported_input_chain(&mut store_reading("Sum", vec![text("1")]), &mut cache);

	assert_eq!(chain, ["Sum", "Raise", "Parse"]);
}

#[test]
fn a_one_way_conversion_is_preferred_over_a_two_way_one() {
	let mut cache = cache_with_extra_adapters(
		vec![
			signature("Widen", "Context", &[concrete("i64")], concrete("f64")),
			signature("Tint", "Context", &[concrete("f64")], concrete("Color")),
			signature("Show", "Context", &[concrete("i64")], concrete("i64")),
			signature("Show", "Context", &[concrete("Color")], concrete("Color")),
		],
		&[("Widen", AdapterKind::Conversion), ("Tint", AdapterKind::Conversion)],
	);

	let chain = exported_input_chain(&mut store_reading("Show", vec![number(1.)]), &mut cache);

	assert_eq!(chain, ["Show", "Tint"]);
}

#[test]
fn a_conversion_registered_only_for_lists_applies_after_raising_the_rank() {
	let mut cache = cache_with_extra_adapters(
		vec![
			signature("TruncateList", "Context", &[list_of("f64")], list_of("i64")),
			signature("Count", "Context", &[list_of("i64")], concrete("i64")),
		],
		&[("TruncateList", AdapterKind::Conversion)],
	);

	let chain = exported_input_chain(&mut store_reading("Count", vec![number(1.)]), &mut cache);

	assert_eq!(chain, ["Count", "TruncateList", "Raise"]);
}

#[test]
fn of_two_equal_orders_the_conversion_applies_before_raising_the_rank() {
	let mut cache = cache_with_extra_adapters(
		vec![
			signature("TruncateList", "Context", &[list_of("f64")], list_of("i64")),
			signature("RaiseInteger", "Context", &[concrete("i64")], list_of("i64")),
			signature("Count", "Context", &[list_of("i64")], concrete("i64")),
		],
		&[("TruncateList", AdapterKind::Conversion), ("RaiseInteger", AdapterKind::Rank)],
	);

	let chain = exported_input_chain(&mut store_reading("Count", vec![number(1.)]), &mut cache);

	assert_eq!(chain, ["Count", "RaiseInteger", "Truncate"]);
}

#[test]
fn a_generic_that_one_input_reaches_through_a_conversion_matches_in_either_input_order() {
	let mut cache = cache_with_adapters(vec![signature("Pair", "Context", &[generic("T"), generic("T")], generic("T"))]);

	let number_first = typed(&mut store_reading("Pair", vec![number(1.), text("2")]), &mut cache);
	let text_first = typed(&mut store_reading("Pair", vec![text("2"), number(1.)]), &mut cache);

	assert_eq!(number_first.errors, []);
	assert_eq!(number_first.output.as_deref(), Some("f64"));
	assert_eq!(text_first.errors, number_first.errors);
	assert_eq!(text_first.output, number_first.output);
}

fn value_of(type_name: &str) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: concrete(type_name),
		hash: ContentHash::of(&type_name),
		payload: Arc::new(type_name.to_string()),
		constant: None,
	})
}

#[test]
fn an_adapter_reading_the_context_is_avoided_even_when_the_other_plan_needs_more_conversions() {
	let signatures = vec![
		signature("Rasterize", "Context", &[concrete("f64")], concrete("Color")),
		signature("Embed", "Context", &[concrete("f64")], concrete("Graphic")),
		signature("Embed", "Context", &[concrete("Color")], concrete("Graphic")),
		signature("Join", "Context", &[generic("T"), generic("T")], generic("T")),
	];
	let rasterize = NodeMetadataDescription {
		identifier: "Rasterize".to_string(),
		compile_metadata: CompileMetadataDescription {
			reads: vec!["footprint".to_string()],
			..CompileMetadataDescription::default()
		},
		adapter: Some(AdapterDescription {
			kind: AdapterKind::Conversion,
			secondary_inputs: Vec::new(),
		}),
	};
	let mut nodes = vec![rasterize, adapter("Embed", AdapterKind::Conversion)];
	nodes.extend(["Parse", "Truncate"].map(|identifier| adapter(identifier, AdapterKind::Conversion)));
	let mut cache = CompileCache::new(&RegistryDescription {
		context: concrete("Context"),
		signatures,
		nodes,
		nullification: None,
		global_injections: Vec::new(),
	});

	let joined = typed(&mut store_reading("Join", vec![number(1.), value_of("Color")]), &mut cache);

	assert_eq!(joined.errors, []);
	assert_eq!(joined.output.as_deref(), Some("Graphic"));
}

fn cache_with_two_way_conversions(mut signatures: Vec<SignatureDescription>) -> CompileCache {
	signatures.push(signature("Widen", "Context", &[concrete("i64")], concrete("f64")));
	cache_with_extra_adapters(signatures, &[("Widen", AdapterKind::Conversion)])
}

fn exported_input_adapters(store: &mut Store, cache: &mut CompileCache) -> Vec<Option<String>> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let Some(exported) = compiled.exports[0] else { return Vec::new() };
		compiled.inputs(exported).iter().map(|&input| proto_identifier(compiled, input).map(str::to_string)).collect()
	})
}

#[test]
fn two_generics_each_bound_through_a_conversion_on_a_different_input_match_in_either_input_order() {
	let mut cache = cache_with_adapters(vec![signature("Join", "Context", &[generic("T"), generic("T"), generic("U"), generic("U")], generic("U"))]);

	let converted_first = exported_input_adapters(&mut store_reading("Join", vec![text("1"), number(1.), value_of("i64"), number(2.)]), &mut cache);
	let converted_second = exported_input_adapters(&mut store_reading("Join", vec![number(1.), text("1"), number(2.), value_of("i64")]), &mut cache);
	let typed = typed(&mut store_reading("Join", vec![number(1.), text("1"), number(2.), value_of("i64")]), &mut cache);

	assert_eq!(converted_first, [Some("Parse".to_string()), None, None, Some("Truncate".to_string())]);
	assert_eq!(converted_second, [None, Some("Parse".to_string()), Some("Truncate".to_string()), None]);
	assert_eq!(typed.output.as_deref(), Some("i64"));
}

#[test]
fn a_generic_reached_equally_through_either_direction_of_a_two_way_conversion_is_ambiguous_in_either_input_order() {
	let mut cache = cache_with_two_way_conversions(vec![signature("Pair", "Context", &[generic("T"), generic("T")], generic("T"))]);

	let number_first = typed(&mut store_reading("Pair", vec![number(1.), value_of("i64")]), &mut cache);
	let integer_first = typed(&mut store_reading("Pair", vec![value_of("i64"), number(1.)]), &mut cache);

	assert_eq!(number_first.errors, reported_on_node_1(CompileErrorKind::AmbiguousImplementation));
	assert_eq!(integer_first.errors, reported_on_node_1(CompileErrorKind::AmbiguousImplementation));
}

#[test]
fn the_binding_needing_fewer_conversions_is_chosen_in_every_input_order() {
	let mut cache = cache_with_two_way_conversions(vec![signature("Triple", "Context", &[generic("T"), generic("T"), generic("T")], generic("T"))]);
	let input_orders = [
		vec![value_of("i64"), number(1.), number(2.)],
		vec![number(1.), value_of("i64"), number(2.)],
		vec![number(1.), number(2.), value_of("i64")],
	];

	for (integer_position, inputs) in input_orders.into_iter().enumerate() {
		let typed = typed(&mut store_reading("Triple", inputs.clone()), &mut cache);
		let adapters = exported_input_adapters(&mut store_reading("Triple", inputs), &mut cache);

		let mut expected_adapters = vec![None; 3];
		expected_adapters[integer_position] = Some("Widen".to_string());
		assert_eq!(typed.output.as_deref(), Some("f64"));
		assert_eq!(adapters, expected_adapters);
	}
}

#[test]
fn a_generic_matched_exactly_by_every_input_needs_no_adapter() {
	let mut cache = cache_with_two_way_conversions(vec![signature("Pair", "Context", &[generic("T"), generic("T")], generic("T"))]);

	let typed = typed(&mut store_reading("Pair", vec![number(1.), number(2.)]), &mut cache);
	let adapters = exported_input_adapters(&mut store_reading("Pair", vec![number(1.), number(2.)]), &mut cache);

	assert_eq!(typed.errors, []);
	assert_eq!(typed.output.as_deref(), Some("f64"));
	assert_eq!(adapters, [None, None]);
}

#[test]
fn a_list_of_a_generic_raises_the_rank_of_an_item_of_the_same_element_in_either_parameter_order() {
	let mut cache = cache_with_adapters(vec![
		signature("Extend", "Context", &[list_of_generic("T"), generic("T")], generic("T")),
		signature("Prepend", "Context", &[generic("T"), list_of_generic("T")], generic("T")),
	]);

	let extended = exported_input_adapters(&mut store_reading("Extend", vec![number(1.), number(2.)]), &mut cache);
	let prepended = exported_input_adapters(&mut store_reading("Prepend", vec![number(1.), number(2.)]), &mut cache);
	let parsed_and_extended = exported_input_adapters(&mut store_reading("Extend", vec![text("1"), number(2.)]), &mut cache);
	let typed = typed(&mut store_reading("Extend", vec![number(1.), number(2.)]), &mut cache);

	assert_eq!(extended, [Some("Raise".to_string()), None]);
	assert_eq!(prepended, [None, Some("Raise".to_string())]);
	assert_eq!(parsed_and_extended, [Some("Raise".to_string()), None]);
	assert_eq!(typed.output.as_deref(), Some("f64"));
}

fn list_of_generic(name: &str) -> TypeHandle {
	TypeHandle::list(generic(name))
}

#[test]
fn two_conversions_are_never_chained() {
	let mut cache = cache_with_adapters(vec![signature("Count", "Context", &[concrete("i64")], concrete("i64"))]);

	let typed = typed(&mut store_reading("Count", vec![text("1")]), &mut cache);

	assert_eq!(typed.errors, reported_on_node_1(CompileErrorKind::NoImplementation));
}
