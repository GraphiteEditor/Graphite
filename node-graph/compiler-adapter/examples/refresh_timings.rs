use core_types::registry::NODE_METADATA;
use core_types::{Context, ProtoNodeIdentifier, concrete};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeInput, NodeNetwork};
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{InputDescription, TypeDescription, ValueDescription};
use graphene_compiler::ids::{DocumentId, NetworkLocation, NodeId};
use graphene_compiler::ir::{IrNodeId, IrNodeKind, IrType, IrTypeId};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{import_document, registry_description};
use interpreted_executor::node_registry::NODE_REGISTRY;
use rustc_hash::FxHashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RUNS: u64 = 200;
const PROFILED_COMPILES: usize = 20_000;
const CONTEXT_MODIFICATION: ProtoNodeIdentifier = graphene_core::context_modification::context_modification::IDENTIFIER;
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

	let mut arguments = std::env::args().skip(1);
	if let (Some(name), Some(mode)) = (arguments.next(), arguments.next()) {
		profile(&name, &mode, &registry);
		return;
	}

	let registry_build = median((0..10).map(|_| time(|| CompileCache::new(&registry))).collect());
	println!("registry build: {registry_build:.3?}");

	println!(
		"{:>26} {:>7} {:>14} {:>14} {:>16} {:>12} {:>10} {:>10} {:>9} {:>7} {:>8} {:>11} {:>16}",
		"document", "nodes", "import+refresh", "value edit", "structural edit", "cold compile", "flushed", "recompile", "IR nodes", "errors", "warnings", "nullified", "selections"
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

		let mut flushing_cache = CompileCache::with_flush_threshold(&registry, 1);
		compile(DOCUMENT, &document, &mut flushing_cache);
		let flushed_compile = median(
			(0..RUNS)
				.map(|_| {
					let start = Instant::now();
					std::hint::black_box(compile(DOCUMENT, &document, &mut flushing_cache).exports.len());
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
		let warning_count = compiled.warnings.len();
		let selections = selection_fingerprint(&compiled);
		let nullifications = reachable_nodes(&compiled)
			.into_iter()
			.filter(|&id| matches!(compiled.node(id).kind, IrNodeKind::Proto { identifier, .. } if compiled.identifier(identifier) == CONTEXT_MODIFICATION.as_str()))
			.count();

		println!(
			"{name:>26} {node_count:>7} {cold:>14.3?} {value_edit:>14.3?} {structural_edit:>16.3?} {cold_compile:>12.3?} {flushed_compile:>10.3?} {recompile:>10.3?} {ir_node_count:>9} {error_count:>7} {warning_count:>8} {nullifications:>11} {selections:016x}"
		);
		if let Some(error) = compiled.errors.first() {
			println!("{:>26} first error: {error:?}", "");
		}
	}
}

fn profile(name: &str, mode: &str, registry: &RegistryDescription) {
	let mut store = Store::default();
	import_document(&mut store, &open_demo(name)).expect("the demo imports");
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};

	let mut flushing_cache = CompileCache::with_flush_threshold(registry, 1);
	for _ in 0..PROFILED_COMPILES {
		let mut fresh_cache;
		let cache = match mode {
			"cold" => {
				fresh_cache = CompileCache::new(registry);
				&mut fresh_cache
			}
			_ => &mut flushing_cache,
		};
		std::hint::black_box(compile(DOCUMENT, &document, cache).exports.len());
	}
}

fn time<Output>(work: impl FnOnce() -> Output) -> Duration {
	let start = Instant::now();
	std::hint::black_box(work());
	start.elapsed()
}

fn reachable_nodes(compiled: &CompiledGraph) -> FxHashSet<IrNodeId> {
	let mut visited = FxHashSet::default();
	let mut pending: Vec<IrNodeId> = compiled.exports.iter().flatten().copied().collect();
	while let Some(id) = pending.pop() {
		if visited.insert(id) {
			pending.extend_from_slice(compiled.inputs(id));
		}
	}
	visited
}

fn reachable_node_count(compiled: &CompiledGraph) -> usize {
	reachable_nodes(compiled).len()
}

fn selection_fingerprint(compiled: &CompiledGraph) -> u64 {
	let mut selections: Vec<String> = reachable_nodes(compiled)
		.into_iter()
		.filter_map(|id| {
			let node = compiled.node(id);
			let IrNodeKind::Proto { identifier, .. } = node.kind else { return None };
			Some(format!("{}: {}", compiled.identifier(identifier), type_name(compiled, node.ty)))
		})
		.collect();
	selections.sort();
	ContentHash::of(&selections).0[0]
}

fn type_name(compiled: &CompiledGraph, ty: IrTypeId) -> String {
	match compiled.ty(ty) {
		IrType::Generic(name) => format!("'{}", compiled.type_name(name)),
		IrType::Concrete(name) => compiled.type_name(name).to_string(),
		IrType::Function { argument, output } => format!("{} -> {}", type_name(compiled, argument), type_name(compiled, output)),
		IrType::Item(element) => format!("Item<{}>", type_name(compiled, element)),
		IrType::List(element) => format!("List<{}>", type_name(compiled, element)),
	}
}
