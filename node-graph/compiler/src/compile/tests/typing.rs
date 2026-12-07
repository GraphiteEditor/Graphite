use super::*;
use crate::compile::{CompileError, CompileErrorKind, InstancePathId};
use crate::ir::{ImplementationId, IrType};
use crate::registry::{AdapterDescription, AdapterKind, NodeMetadataDescription};

fn signature(identifier: &str, call_argument: &str, inputs: &[TypeDescription], output: TypeDescription) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete(call_argument),
		inputs: inputs.iter().map(|input| context_function(clone_type(input))).collect(),
		output,
	}
}

fn clone_type(ty: &TypeDescription) -> TypeDescription {
	match ty {
		TypeDescription::Generic(name) => TypeDescription::Generic(name.clone()),
		TypeDescription::Concrete(name) => TypeDescription::Concrete(name.clone()),
		TypeDescription::Function { argument, output } => TypeDescription::Function {
			argument: Box::new(clone_type(argument)),
			output: Box::new(clone_type(output)),
		},
		TypeDescription::Item(element) => TypeDescription::Item(Box::new(clone_type(element))),
		TypeDescription::List(element) => TypeDescription::List(Box::new(clone_type(element))),
	}
}

fn generic(name: &str) -> TypeDescription {
	TypeDescription::Generic(name.to_string())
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
		let output = exported.and_then(|node| match compiled.ty(node.ty) {
			IrType::Function { output, .. } => match compiled.ty(output) {
				IrType::Concrete(name) => Some(compiled.type_name(name).to_string()),
				_ => None,
			},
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
		instance: InstancePathId::ROOT,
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
fn of_two_call_arguments_the_unit_type_wins() {
	let mut cache = cache_with(vec![signature("Source", "Context", &[], concrete("f64")), signature("Source", "()", &[], concrete("f64"))]);
	let mut store = Store::default();
	let mut source = proto_node("Source", vec![]);
	source.call_argument = generic("T");
	store.add_node(ROOT, NodeId(1), source).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let typed = typed(&mut store, &mut cache);

	assert_eq!(typed.errors, []);
	assert_eq!(typed.implementation, Some(ImplementationId(1)));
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

fn list_of(element: &str) -> TypeDescription {
	TypeDescription::List(Box::new(concrete(element)))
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
fn a_purity_losing_conversion_is_preferred_over_a_lossy_one() {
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
fn two_conversions_are_never_chained() {
	let mut cache = cache_with_adapters(vec![signature("Count", "Context", &[concrete("i64")], concrete("i64"))]);

	let typed = typed(&mut store_reading("Count", vec![text("1")]), &mut cache);

	assert_eq!(typed.errors, reported_on_node_1(CompileErrorKind::NoImplementation));
}
