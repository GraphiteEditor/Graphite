use core_types::registry::NODE_METADATA;
use core_types::{Context, concrete};
use graph_craft::document::NodeNetwork;
use graphene_compiler::Store;
use graphene_compiler::ids::DocumentId;
use graphene_compiler::link::NoLinks;
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler_adapter::{import_document, registry_description};
use interpreted_executor::node_registry::NODE_REGISTRY;
use std::path::Path;

pub const DOCUMENT: DocumentId = DocumentId(0);

pub fn real_registry() -> RegistryDescription {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	registry_description(&concrete!(Context), signatures, node_metadata.iter())
}

pub fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path)).expect("the demo opens").network
}

pub fn imported(document: &NodeNetwork) -> Store {
	let mut store = Store::default();
	import_document(&mut store, document).expect("the demo imports");
	store.snapshot(&NoLinks);
	store
}
