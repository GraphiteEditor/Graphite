use graph_craft::document::{NodeInput, NodeNetwork};
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{InputDescription, TypeDescription, ValueDescription};
use graphene_compiler::ids::{NetworkLocation, NodeId};
use graphene_compiler::link::NoLinks;
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::import_document;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RUNS: u64 = 200;

fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path)).expect("the demo opens").network
}

fn median(mut samples: Vec<Duration>) -> Duration {
	samples.sort();
	samples[samples.len() / 2]
}

fn number(value: u64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: TypeDescription::Concrete("f64".to_string()),
		hash: ContentHash([value, 0]),
		#[expect(clippy::cast_precision_loss, reason = "only distinct benchmark values are needed")]
		payload: Arc::new(value as f64),
		constant: None,
	})
}

fn main() {
	println!("{:>26} {:>7} {:>14} {:>14} {:>16}", "document", "nodes", "import+refresh", "value edit", "structural edit");

	for name in DEMO_ART {
		let document = open_demo(name);
		let node_count = document.nodes.len() + document.definitions.values().map(|definition| definition.nodes.len()).sum::<usize>();

		let cold = median(
			(0..RUNS)
				.map(|_| {
					let start = Instant::now();
					let mut store = Store::default();
					import_document(&mut store, &document).expect("the demo imports");
					std::hint::black_box(store.snapshot(&NoLinks).root_hash());
					start.elapsed()
				})
				.collect(),
		);

		let Some((&edited, input)) = document
			.nodes
			.iter()
			.find_map(|(id, node)| (0..).zip(&node.inputs).find(|(_, input)| matches!(input, NodeInput::Value { .. })).map(|(index, _)| (id, index)))
		else {
			continue;
		};
		let mut store = Store::default();
		import_document(&mut store, &document).expect("the demo imports");
		let _ = store.snapshot(&NoLinks).root_hash();

		let value_edit = median(
			(0..RUNS)
				.map(|run| {
					let start = Instant::now();
					store.set_input(NetworkLocation::Root, NodeId(edited.0), input, number(run)).expect("the input exists");
					std::hint::black_box(store.snapshot(&NoLinks).root_hash());
					start.elapsed()
				})
				.collect(),
		);

		let structural_edit = median(
			(0..RUNS)
				.map(|run| {
					let start = Instant::now();
					store.set_visibility(NetworkLocation::Root, NodeId(edited.0), run % 2 == 1).expect("the node exists");
					std::hint::black_box(store.snapshot(&NoLinks).root_hash());
					start.elapsed()
				})
				.collect(),
		);

		println!("{name:>26} {node_count:>7} {cold:>14.3?} {value_edit:>14.3?} {structural_edit:>16.3?}");
	}
}
