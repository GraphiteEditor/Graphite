use graph_craft::document::NodeNetwork;
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::link::NoLinks;
use graphene_compiler_adapter::import_document;
use std::path::Path;

fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}

#[test]
fn every_demo_imports_with_a_reproducible_root_hash() {
	for name in DEMO_ART {
		let document = open_demo(name);

		let mut first = Store::default();
		import_document(&mut first, &document).unwrap_or_else(|error| panic!("{name}: {error}"));
		let mut second = Store::default();
		import_document(&mut second, &document).unwrap_or_else(|error| panic!("{name}: {error}"));

		assert_eq!(first.snapshot(&NoLinks).root_hash(), second.snapshot(&NoLinks).root_hash(), "{name}");
	}
}
