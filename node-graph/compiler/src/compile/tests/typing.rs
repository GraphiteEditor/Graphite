use super::*;
use crate::compile::{CompileError, CompileErrorKind};
use crate::ir::{ImplementationId, IrType};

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
