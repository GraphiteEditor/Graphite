use super::translation::IdTranslation;
use super::{CompileCache, CompileErrorKind, compile};
use crate::Store;
use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription, ValueDescription};
use crate::ids::{NetworkId, NetworkLocation, NodeId, ValueCell};
use crate::ir::{IrInterner, IrNodeKind, IrTypeId};
use crate::link::NoLinks;
use crate::sink::GraphSink;
use std::sync::Arc;

const ROOT: NetworkLocation = NetworkLocation::Root;
const DEFINITION: NetworkLocation = NetworkLocation::Definition(NetworkId(7));

fn list_of(element: &str) -> TypeDescription {
	TypeDescription::List(Box::new(TypeDescription::Concrete(element.to_string())))
}

fn node(implementation: ImplementationDescription, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs,
		call_argument: TypeDescription::Concrete("Context".to_string()),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn proto_node(identifier: &str, inputs: Vec<InputDescription>) -> NodeDescription {
	node(ImplementationDescription::ProtoNode(identifier.to_string()), inputs)
}

fn node_with_call_argument(call_argument: TypeDescription) -> NodeDescription {
	NodeDescription {
		call_argument,
		..proto_node("Node", Vec::new())
	}
}

fn number(value: f64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: TypeDescription::Concrete("f64".to_string()),
		hash: ContentHash([value.to_bits(), 0]),
		payload: Arc::new(value),
		constant: None,
	})
}

fn reads(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}

fn translated_call_argument(store: &mut Store, node: u64, translation: &mut IdTranslation, interner: &mut IrInterner) -> IrTypeId {
	let snapshot = store.snapshot(&NoLinks);
	let call_argument = snapshot.node(ROOT, NodeId(node)).unwrap().attributes.call_argument;
	translation.ty(call_argument, &snapshot, interner)
}

fn error_kinds(store: &mut Store) -> Vec<CompileErrorKind> {
	let snapshot = store.snapshot(&NoLinks);
	let mut cache = CompileCache::default();
	compile(&snapshot, &mut cache).errors.into_iter().map(|error| error.kind).collect()
}

#[test]
fn equal_types_from_different_stores_translate_to_one_ir_type() {
	let mut interner = IrInterner::default();

	let mut first = Store::default();
	first.add_node(ROOT, NodeId(1), node_with_call_argument(list_of("f64"))).unwrap();
	let mut second = Store::default();
	second.add_node(ROOT, NodeId(1), node_with_call_argument(list_of("Color"))).unwrap();
	second.add_node(ROOT, NodeId(2), node_with_call_argument(list_of("f64"))).unwrap();

	let from_first = translated_call_argument(&mut first, 1, &mut IdTranslation::default(), &mut interner);
	let from_second = translated_call_argument(&mut second, 2, &mut IdTranslation::default(), &mut interner);

	assert_eq!(from_first, from_second);
}

#[test]
fn identical_nodes_lower_to_one_ir_node() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	store.set_export(ROOT, 1, Some(reads(3))).unwrap();
	let snapshot = store.snapshot(&NoLinks);
	let mut cache = CompileCache::default();

	let compiled = compile(&snapshot, &mut cache);

	assert_eq!(compiled.errors, []);
	assert_eq!(compiled.exports[0], compiled.exports[1]);
}

#[test]
fn a_network_instance_binds_its_imports_to_its_inputs() {
	let mut store = Store::default();
	store.add_network(NetworkId(7)).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(3), node(ImplementationDescription::Network(NetworkId(7)), vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	let snapshot = store.snapshot(&NoLinks);
	let mut cache = CompileCache::default();

	let compiled = compile(&snapshot, &mut cache);

	let doubled = compiled.exports[0].unwrap();
	let source = compiled.inputs(doubled)[0];
	assert_eq!(compiled.errors, []);
	assert!(matches!(compiled.node(source).kind, IrNodeKind::Proto { .. }));
	assert_eq!(compiled.inputs(source), []);
}

#[test]
fn instances_of_one_definition_share_its_parameters() {
	let mut store = Store::default();
	store.add_network(NetworkId(7)).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Constant", vec![number(1.)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), node(ImplementationDescription::Network(NetworkId(7)), vec![])).unwrap();
	store.add_node(ROOT, NodeId(3), node(ImplementationDescription::Network(NetworkId(7)), vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	store.set_export(ROOT, 1, Some(reads(3))).unwrap();
	let snapshot = store.snapshot(&NoLinks);
	let mut cache = CompileCache::default();

	let compiled = compile(&snapshot, &mut cache);

	let parameter = compiled.inputs(compiled.exports[0].unwrap())[0];
	let expected_cell = ValueCell::Input {
		network: DEFINITION,
		node: NodeId(1),
		index: 0,
	};
	assert_eq!(compiled.exports[0], compiled.exports[1]);
	assert!(matches!(compiled.node(parameter).kind, IrNodeKind::Parameter { cell, .. } if cell == expected_cell));
}

#[test]
fn a_hidden_node_passes_its_first_input_through() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	let hidden = NodeDescription {
		visible: false,
		..proto_node("Double", vec![reads(1)])
	};
	store.add_node(ROOT, NodeId(2), hidden).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store.set_export(ROOT, 1, Some(reads(2))).unwrap();
	let snapshot = store.snapshot(&NoLinks);
	let mut cache = CompileCache::default();

	let compiled = compile(&snapshot, &mut cache);

	assert_eq!(compiled.exports[0], compiled.exports[1]);
}

#[test]
fn a_missing_node_is_reported() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	assert_eq!(error_kinds(&mut store), [CompileErrorKind::MissingNode { node: NodeId(2) }]);
}

#[test]
fn a_network_containing_itself_is_reported_as_a_cycle() {
	let mut store = Store::default();
	store.add_network(NetworkId(7)).unwrap();
	store.add_node(DEFINITION, NodeId(1), node(ImplementationDescription::Network(NetworkId(7)), vec![])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), node(ImplementationDescription::Network(NetworkId(7)), vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	assert_eq!(error_kinds(&mut store), [CompileErrorKind::Cycle]);
}

#[test]
fn one_cache_compiles_several_stores_correctly() {
	let mut cache = CompileCache::default();
	let mut first = Store::default();
	first.add_node(ROOT, NodeId(1), proto_node("First", vec![])).unwrap();
	first.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let mut second = Store::default();
	second.add_node(ROOT, NodeId(1), proto_node("Second", vec![])).unwrap();
	second.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let first_hash = exported_content_hash(&mut first, &mut cache);
	let second_hash = exported_content_hash(&mut second, &mut cache);

	assert_ne!(first_hash, second_hash);
}

fn exported_content_hash(store: &mut Store, cache: &mut CompileCache) -> ContentHash {
	let compiled = compile(&store.snapshot(&NoLinks), cache);
	compiled.node(compiled.exports[0].unwrap()).content_hash
}

#[test]
fn a_cycle_is_reported() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Double", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	assert_eq!(error_kinds(&mut store), [CompileErrorKind::Cycle]);
}
