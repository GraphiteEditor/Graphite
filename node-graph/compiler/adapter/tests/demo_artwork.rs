use core_types::registry::NODE_METADATA;
use graph_craft::document::NodeNetwork;
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::link::NoLinks;
use graphene_compiler::preprocessor::{Preprocessor, PreprocessorBuilder};
use graphene_compiler_adapter::{add_registry_rules, import_document};
use interpreted_executor::node_registry::NODE_REGISTRY;
use std::path::Path;

fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}

fn real_preprocessor() -> Preprocessor {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	add_registry_rules(PreprocessorBuilder::default(), signatures, node_metadata.iter()).build()
}

#[test]
fn every_demo_imports_with_a_reproducible_root_hash() {
	let preprocessor = real_preprocessor();
	for name in DEMO_ART {
		let document = open_demo(name);

		let mut first = Store::default();
		import_document(&mut first, &preprocessor, &document).unwrap_or_else(|error| panic!("{name}: {error}"));
		let mut second = Store::default();
		import_document(&mut second, &preprocessor, &document).unwrap_or_else(|error| panic!("{name}: {error}"));

		assert_eq!(first.snapshot(&NoLinks).root_hash(), second.snapshot(&NoLinks).root_hash(), "{name}");
	}
}
