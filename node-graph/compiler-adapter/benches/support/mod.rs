use core_types::registry::NODE_METADATA;
use core_types::{Context, NodeIOTypes, ProtoNodeIdentifier, concrete};
use graph_craft::document::NodeNetwork;
use graphene_compiler::Store;
use graphene_compiler::ids::DocumentId;
use graphene_compiler::link::NoLinks;
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{import_document, registry_description};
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

pub struct ImportRules(graphene_compiler_adapter::ImportRules);

impl ImportRules {
	pub fn import(&self, sink: &mut impl GraphSink, document: &NodeNetwork) {
		import_document(sink, &self.0, document).expect("the demo imports");
	}
}

pub fn real_import_rules() -> ImportRules {
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	ImportRules(graphene_compiler_adapter::ImportRules::new(signatures(), node_metadata.iter()))
}

pub fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path)).expect("the demo opens").network
}

pub fn imported(document: &NodeNetwork, rules: &ImportRules) -> Store {
	let mut store = Store::default();
	rules.import(&mut store, document);
	store.snapshot(&NoLinks);
	store
}
