use core_types::registry::NODE_METADATA;
use core_types::{Context, concrete};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeInput, NodeNetwork};
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{InputDescription, TypeDescription, ValueDescription};
use graphene_compiler::ids::{DocumentId, NetworkLocation, NodeId};
use graphene_compiler::ir::IrNodeId;
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{import_document, registry_description};
use interpreted_executor::node_registry::NODE_REGISTRY;
use rustc_hash::FxHashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RUNS: u64 = 200;
const DOCUMENT: DocumentId = DocumentId(0);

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
		ty: TypeDescription::Item(Box::new(TypeDescription::Concrete("f64".to_string()))),
		hash: ContentHash([value, 0]),
		#[expect(clippy::cast_precision_loss, reason = "only distinct benchmark values are needed")]
		payload: Arc::new(value as f64),
		constant: None,
	})
}

fn is_number_value(input: &NodeInput) -> bool {
	matches!(input, NodeInput::Value { tagged_value, .. } if matches!(**tagged_value, TaggedValue::Number(_)))
}

fn main() {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	let registry = registry_description(&concrete!(Context), signatures, node_metadata.iter());
	drop(node_metadata);

	println!(
		"{:>26} {:>7} {:>14} {:>14} {:>16} {:>12} {:>10} {:>9} {:>7}",
		"document", "nodes", "import+refresh", "value edit", "structural edit", "cold compile", "recompile", "IR nodes", "errors"
	);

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
			.find_map(|(id, node)| (0..).zip(&node.inputs).find(|(_, input)| is_number_value(input)).map(|(index, _)| (id, index)))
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

		let document = SingleDocument {
			id: DOCUMENT,
			snapshot: store.snapshot(&NoLinks),
		};
		let cold_compile = median(
			(0..RUNS)
				.map(|_| {
					let mut cache = CompileCache::new(&registry);
					let start = Instant::now();
					std::hint::black_box(compile(DOCUMENT, &document, &mut cache).exports.len());
					start.elapsed()
				})
				.collect(),
		);

		let mut cache = CompileCache::new(&registry);
		compile(DOCUMENT, &document, &mut cache);
		let recompile = median(
			(0..RUNS)
				.map(|_| {
					let start = Instant::now();
					std::hint::black_box(compile(DOCUMENT, &document, &mut cache).exports.len());
					start.elapsed()
				})
				.collect(),
		);

		let compiled = compile(DOCUMENT, &document, &mut cache);
		let ir_node_count = reachable_node_count(&compiled);
		let error_count = compiled.errors.len();

		println!("{name:>26} {node_count:>7} {cold:>14.3?} {value_edit:>14.3?} {structural_edit:>16.3?} {cold_compile:>12.3?} {recompile:>10.3?} {ir_node_count:>9} {error_count:>7}");
		if let Some(error) = compiled.errors.first() {
			println!("{:>26} first error: {error:?}", "");
		}
	}
}

fn reachable_node_count(compiled: &CompiledGraph) -> usize {
	let mut visited = FxHashSet::default();
	let mut pending: Vec<IrNodeId> = compiled.exports.iter().flatten().copied().collect();
	while let Some(id) = pending.pop() {
		if visited.insert(id) {
			pending.extend_from_slice(compiled.inputs(id));
		}
	}
	visited.len()
}
