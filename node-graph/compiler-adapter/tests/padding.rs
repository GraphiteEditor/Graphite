use core_types::registry::NODE_METADATA;
use core_types::{Context, ProtoNodeIdentifier, concrete};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::DocumentId;
use graphene_compiler::ir::IrNodeKind;
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::preprocessor::PreprocessorBuilder;
use graphene_compiler_adapter::{add_registry_rules, import_document, registry_description};
use graphene_std::uuid::NodeId;
use graphene_std::vector::generator_nodes::{QRCodeErrorCorrectionLevel, qr_code};
use interpreted_executor::node_registry::NODE_REGISTRY;

const DOCUMENT: DocumentId = DocumentId(0);

fn exporting(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>) -> NodeNetwork {
	let node = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		inputs,
		..Default::default()
	};
	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(0), 0)],
		nodes: [(NodeId(0), node)].into_iter().collect(),
		..Default::default()
	}
}

fn exported_input_count(document: &NodeNetwork) -> usize {
	let signatures: Vec<_> = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)))
		.collect();
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	let registry = registry_description(&concrete!(Context), signatures.iter().copied(), node_metadata.iter());
	let preprocessor = add_registry_rules(PreprocessorBuilder::default(), signatures.iter().copied(), node_metadata.iter()).build();
	drop(node_metadata);

	let mut store = Store::default();
	import_document(&mut store, &preprocessor, document).expect("the document imports");
	let snapshot = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};
	let mut cache = CompileCache::new(&registry);
	let compiled: CompiledGraph = compile(DOCUMENT, &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);

	let export = compiled.exports[0].expect("the node is exported");
	assert!(matches!(compiled.node(export).kind, IrNodeKind::Proto { .. }));
	compiled.inputs(export).len()
}

#[test]
fn a_node_saved_before_some_of_its_inputs_existed_gets_their_defaults() {
	let saved_inputs = vec![
		NodeInput::value(TaggedValue::None, false),
		NodeInput::value(TaggedValue::String("https://graphite.art".to_string()), false),
		NodeInput::value(TaggedValue::Bool(false), false),
	];

	let declared_inputs = 6;
	assert_eq!(exported_input_count(&exporting(qr_code::IDENTIFIER, saved_inputs)), declared_inputs);
}

#[test]
fn a_node_saved_with_more_inputs_than_it_declares_drops_the_extra_ones() {
	let saved_inputs: Vec<NodeInput> = [
		TaggedValue::None,
		TaggedValue::String("https://graphite.art".to_string()),
		TaggedValue::Bool(false),
		TaggedValue::Number(10.),
		TaggedValue::QRCodeErrorCorrectionLevel(QRCodeErrorCorrectionLevel::Low),
		TaggedValue::Bool(false),
		TaggedValue::Bool(true),
	]
	.into_iter()
	.map(|value| NodeInput::value(value, false))
	.collect();

	let declared_inputs = 6;
	assert_eq!(saved_inputs.len(), declared_inputs + 1);
	assert_eq!(exported_input_count(&exporting(qr_code::IDENTIFIER, saved_inputs)), declared_inputs);
}
