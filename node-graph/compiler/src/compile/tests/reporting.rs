use super::*;
use crate::compile::LoweredProto;
use crate::types::{TypeHandle, TypeKind};

fn rendered(ty: TypeHandle) -> String {
	match ty.kind() {
		TypeKind::Generic(name) => format!("{name}?"),
		TypeKind::Concrete(name) => name.to_string(),
		TypeKind::Function { argument, output } => format!("{} -> {}", rendered(argument), rendered(output)),
		TypeKind::Item(element) => format!("Item<{}>", rendered(element)),
		TypeKind::List(element) => format!("List<{}>", rendered(element)),
	}
}

fn reported(compiled: &CompiledGraph) -> Vec<(Vec<u64>, String, Vec<String>, String)> {
	let mut reported: Vec<_> = compiled
		.lowered_protos
		.iter()
		.map(|proto: &LoweredProto| {
			(
				proto.path.iter().map(|node| node.0).collect(),
				rendered(proto.call_argument),
				proto.inputs.iter().map(|&input| rendered(input)).collect(),
				rendered(proto.output),
			)
		})
		.collect();
	reported.sort();
	reported
}

fn chain_in_a_definition() -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Offset", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(DEFINITION_ID, vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	store
}

#[test]
fn a_compile_reports_the_path_and_selected_types_of_each_lowered_proto() {
	let mut store = chain_in_a_definition();

	let reported = compiled(&mut store, reported);

	let number_function = "Context -> Number".to_string();
	assert_eq!(
		reported,
		[
			(vec![2], "Context".to_string(), vec!["Context -> f64".to_string()], "Number".to_string()),
			(vec![3, 1], "Context".to_string(), vec![number_function], "Number".to_string()),
		]
	);
}

#[test]
fn a_recompile_reports_only_the_protos_lowered_again() {
	let mut cache = test_cache();
	let mut store = chain_in_a_definition();
	compiled_with(&mut store, &mut cache, |_| ());

	let unchanged = compiled_with(&mut store, &mut cache, reported);
	store.set_input(DEFINITION, NodeId(1), 0, number(2.)).unwrap();
	let edited = compiled_with(&mut store, &mut cache, reported);

	assert_eq!(unchanged, []);
	assert_eq!(edited.iter().map(|(path, ..)| path.clone()).collect::<Vec<_>>(), [vec![3, 1]]);
}
