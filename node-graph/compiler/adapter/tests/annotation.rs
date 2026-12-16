use core_types::registry::NODE_METADATA;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graphene_compiler::Store;
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::link::NoLinks;
use graphene_compiler::preprocessor::PreprocessorBuilder;
use graphene_compiler_adapter::{add_registry_rules, import_document};
use graphene_std::graphic::read_attribute_number;
use graphene_std::uuid::NodeId;
use interpreted_executor::node_registry::NODE_REGISTRY;

fn reading_attribute(name: &str) -> NodeNetwork {
	let reader = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(read_attribute_number::IDENTIFIER),
		inputs: vec![NodeInput::value(TaggedValue::None, false), NodeInput::value(TaggedValue::String(name.to_string()), false)],
		..Default::default()
	};
	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(0), 0)],
		nodes: [(NodeId(0), reader)].into_iter().collect(),
		..Default::default()
	}
}

fn root_hash(document: &NodeNetwork) -> ContentHash {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	let preprocessor = add_registry_rules(PreprocessorBuilder::default(), signatures, node_metadata.iter()).build();
	drop(node_metadata);

	let mut store = Store::default();
	import_document(&mut store, &preprocessor, document).expect("the document imports");
	store.snapshot(&NoLinks).root_hash()
}

#[test]
fn a_value_on_a_constant_input_of_the_registry_is_part_of_the_root_hash() {
	assert_ne!(root_hash(&reading_attribute("radius")), root_hash(&reading_attribute("width")));
}
