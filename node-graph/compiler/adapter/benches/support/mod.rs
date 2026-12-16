use core_types::registry::NODE_METADATA;
use core_types::{Context, NodeIOTypes, ProtoNodeIdentifier, concrete};
use graph_craft::document::NodeNetwork;
use graphene_compiler::Store;
use graphene_compiler::ids::DocumentId;
use graphene_compiler::link::NoLinks;
use graphene_compiler::preprocessor::{Preprocessor, PreprocessorBuilder};
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{add_registry_rules, import_document, registry_description};
use interpreted_executor::node_registry::NODE_REGISTRY;
use std::path::Path;

pub const DOCUMENT: DocumentId = DocumentId(0);

fn signatures<'a>() -> impl Iterator<Item = (&'a ProtoNodeIdentifier, &'a NodeIOTypes)> + Clone {
	NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)))
}

pub fn real_registry() -> RegistryDescription {
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	registry_description(&concrete!(Context), signatures(), node_metadata.iter())
}

pub fn import(preprocessor: &Preprocessor, sink: &mut impl GraphSink, document: &NodeNetwork) {
	import_document(sink, preprocessor, document).expect("the demo imports");
}

pub fn real_preprocessor() -> Preprocessor {
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	add_registry_rules(PreprocessorBuilder::default(), signatures(), node_metadata.iter()).build()
}

pub fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path)).expect("the demo opens").network
}

pub fn imported(document: &NodeNetwork, preprocessor: &Preprocessor) -> Store {
	let mut store = Store::default();
	import(preprocessor, &mut store, document);
	store.snapshot(&NoLinks);
	store
}
