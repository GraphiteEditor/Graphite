#[path = "../benches/support/mod.rs"]
mod support;

use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::link::NoLinks;
use graphene_compiler_adapter::import_document;
use support::demo_artwork::open_demo;
use support::real_preprocessor;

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
