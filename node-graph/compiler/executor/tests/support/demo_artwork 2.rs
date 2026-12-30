use graph_craft::document::NodeNetwork;
use std::path::Path;

pub fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}
