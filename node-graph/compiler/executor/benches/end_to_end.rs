use core_types::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId as DocumentNodeId, NodeInput, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::runtime_delta::RuntimeDelta;
use graph_craft::util::DEMO_ART;
use graphene_compiler::ids::{NetworkLocation, NodeId};
use graphene_compiler_adapter::value_input;
use graphene_compiler_executor::{DocumentHandle, Environment, GraphRuntime, HostValues, registry_preprocessor};
use interpreted_executor::dynamic_executor::DynamicExecutor;
use interpreted_executor::util::wrap_network_with_render_node_in_scope;
use preprocessor::Preprocessor;
use std::hint::black_box;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use variable_nodes::ResolvedVariables;

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

#[derive(Clone, Copy)]
enum Edit {
	Value,
	Structural,
}

impl Edit {
	fn name(self) -> &'static str {
		match self {
			Edit::Value => "value",
			Edit::Structural => "structural",
		}
	}
}

fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}

#[derive(Clone, Copy)]
struct EditedInput {
	node: DocumentNodeId,
	index: usize,
}

fn number_inputs(document: &NodeNetwork) -> Vec<EditedInput> {
	let mut inputs: Vec<EditedInput> = document
		.nodes
		.iter()
		.filter_map(|(&node, document_node)| {
			let index = document_node
				.inputs
				.iter()
				.position(|input| matches!(input, NodeInput::Value { tagged_value, .. } if matches!(**tagged_value, TaggedValue::Number(_))))?;
			Some(EditedInput { node, index })
		})
		.collect();
	inputs.sort_by_key(|input| input.node.0);
	inputs
}

fn edit_new(graph: &mut GraphRuntime, handle: &DocumentHandle, edited: EditedInput, edit: Edit, run: u32) -> bool {
	let node = NodeId(edited.node.0);
	let index = u32::try_from(edited.index).expect("few inputs");
	graph
		.edit_document(handle, |sink| match edit {
			Edit::Value => sink.set_input(NetworkLocation::Root, node, index, value_input(TaggedValue::Number(f64::from(run)))),
			Edit::Structural => sink.set_visibility(NetworkLocation::Root, node, run.is_multiple_of(2)),
		})
		.expect("the node exists");
	graph.update();
	matches!(graph.status(handle), Some(Ok(_)))
}

fn edit_delta(graph: &mut GraphRuntime, handle: &DocumentHandle, edited: EditedInput, edit: Edit, run: u32) -> bool {
	let delta = match edit {
		Edit::Value => RuntimeDelta::SetInput {
			network: None,
			node_id: edited.node,
			input_index: edited.index,
			input: NodeInput::value(TaggedValue::Number(f64::from(run)), false),
		},
		Edit::Structural => RuntimeDelta::SetVisibility {
			network: None,
			node_id: edited.node,
			visible: run.is_multiple_of(2),
		},
	};
	graph.apply_deltas(handle, &[delta]).expect("the delta applies");
	graph.update();
	matches!(graph.status(handle), Some(Ok(_)))
}

fn edit_replace(graph: &mut GraphRuntime, handle: &DocumentHandle, document: &mut NodeNetwork, edited: EditedInput, edit: Edit, run: u32) -> bool {
	let node = document.nodes.get_mut(&edited.node).expect("the node exists");
	match edit {
		Edit::Value => node.inputs[edited.index] = NodeInput::value(TaggedValue::Number(f64::from(run)), false),
		Edit::Structural => node.visible = run.is_multiple_of(2),
	}

	graph.replace_document(handle, document).expect("the document imports");
	graph.update();
	matches!(graph.status(handle), Some(Ok(_)))
}

fn edit_legacy(
	executor: &mut DynamicExecutor,
	document: &mut NodeNetwork,
	edited: EditedInput,
	edit: Edit,
	run: u32,
	runtime: &RuntimeHandle,
	preprocessor: &Preprocessor,
) -> Result<DocumentNodeId, String> {
	let node = document.nodes.get_mut(&edited.node).expect("the node exists");
	match edit {
		Edit::Value => node.inputs[edited.index] = NodeInput::value(TaggedValue::Number(f64::from(run)), false),
		Edit::Structural => node.visible = run.is_multiple_of(2),
	}
	legacy_update(executor, document, runtime, preprocessor)
}

fn compiles_in_both(document: &NodeNetwork, edited: EditedInput, edit: Edit, runtime: &RuntimeHandle, preprocessor: &Preprocessor) -> bool {
	let mut graph = graph_runtime(runtime);
	let handle = compiled_document(&mut graph, document);
	let (mut legacy_document, mut executor) = (document.clone(), DynamicExecutor::default());

	(1..=2).all(|run| edit_new(&mut graph, &handle, edited, edit, run) && edit_legacy(&mut executor, &mut legacy_document, edited, edit, run, runtime, preprocessor).is_ok())
}

fn graph_runtime(runtime: &RuntimeHandle) -> GraphRuntime {
	let host = HostValues {
		editor_api: Arc::default(),
		runtime: runtime.clone(),
		resources: ResourceTable::default(),
		variables: ResolvedVariables::default(),
	};
	GraphRuntime::new(host, registry_preprocessor()).expect("the host values inject")
}

fn compiled_document(graph: &mut GraphRuntime, document: &NodeNetwork) -> DocumentHandle {
	let handle = graph.add_document(Environment::Render).expect("the render environment builds");
	graph.replace_document(&handle, document).expect("the demo imports");
	graph.update();
	handle
}

fn legacy_update(executor: &mut DynamicExecutor, document: &NodeNetwork, runtime: &RuntimeHandle, preprocessor: &Preprocessor) -> Result<DocumentNodeId, String> {
	let mut network = wrap_network_with_render_node_in_scope(document.clone(), Arc::default(), runtime.clone(), ResolvedVariables::default());
	preprocessor.preprocess(&mut network, &|_| None).map_err(|error| error.to_string())?;
	let proto_network = Compiler {}.compile_single(network).map_err(|error| error.to_string())?.network;
	executor.insert(proto_network).map(|output| output.node()).map_err(|errors| format!("{errors:?}"))
}

fn cold_benches(criterion: &mut Criterion, demos: &[(&str, NodeNetwork)], runtime: &RuntimeHandle, preprocessor: &Preprocessor) {
	let mut group = criterion.benchmark_group("end to end cold compile");
	for (name, document) in demos {
		group.bench_function(format!("{name}/new"), |bencher| {
			bencher.iter_batched_ref(|| graph_runtime(runtime), |graph| black_box(compiled_document(graph, document)), BatchSize::LargeInput);
		});
		group.bench_function(format!("{name}/legacy"), |bencher| {
			bencher.iter_batched_ref(
				DynamicExecutor::default,
				|executor| black_box(legacy_update(executor, document, runtime, preprocessor).expect("the demo compiles")),
				BatchSize::LargeInput,
			);
		});
	}
	group.finish();
}

fn warm_graph_runtime(demos: &[(&str, NodeNetwork)], runtime: &RuntimeHandle) -> GraphRuntime {
	let mut graph = graph_runtime(runtime);
	for (_, document) in demos {
		drop(compiled_document(&mut graph, document));
	}
	graph.update();
	graph
}

fn warm_benches(criterion: &mut Criterion, demos: &[(&str, NodeNetwork)], runtime: &RuntimeHandle) {
	let mut group = criterion.benchmark_group("end to end warm compile");
	let mut graph = warm_graph_runtime(demos, runtime);
	for (name, document) in demos {
		group.bench_function(format!("{name}/new"), |bencher| {
			bencher.iter_custom(|iterations| {
				let mut elapsed = Duration::ZERO;
				for _ in 0..iterations {
					let start = Instant::now();
					let handle = black_box(compiled_document(&mut graph, document));
					elapsed += start.elapsed();

					drop(handle);
					graph.update();
				}
				elapsed
			});
		});
	}
	group.finish();
}

fn edit_benches(criterion: &mut Criterion, demos: &[(&str, NodeNetwork)], runtime: &RuntimeHandle, preprocessor: &Preprocessor) {
	let mut group = criterion.benchmark_group("end to end edit");
	for (name, document) in demos {
		for edit in [Edit::Value, Edit::Structural] {
			let Some(edited) = number_inputs(document).into_iter().find(|&edited| compiles_in_both(document, edited, edit, runtime, preprocessor)) else {
				println!("{name} has no {} edit both compilers accept", edit.name());
				continue;
			};

			let mut graph = graph_runtime(runtime);
			let handle = compiled_document(&mut graph, document);
			let mut run = 0_u32;
			group.bench_function(format!("{name}/{}/new", edit.name()), |bencher| {
				bencher.iter(|| {
					run += 1;
					assert!(edit_new(&mut graph, &handle, edited, edit, run), "the edited document compiles");
				});
			});

			let mut graph = graph_runtime(runtime);
			let handle = compiled_document(&mut graph, document);
			group.bench_function(format!("{name}/{}/deltas", edit.name()), |bencher| {
				bencher.iter(|| {
					run += 1;
					assert!(edit_delta(&mut graph, &handle, edited, edit, run), "the edited document compiles");
				});
			});

			let mut graph = graph_runtime(runtime);
			let handle = compiled_document(&mut graph, document);
			let mut replaced_document = document.clone();
			group.bench_function(format!("{name}/{}/replace", edit.name()), |bencher| {
				bencher.iter(|| {
					run += 1;
					assert!(edit_replace(&mut graph, &handle, &mut replaced_document, edited, edit, run), "the edited document compiles");
				});
			});

			let mut legacy_document = document.clone();
			let mut executor = DynamicExecutor::default();
			legacy_update(&mut executor, &legacy_document, runtime, preprocessor).expect("the demo compiles");
			group.bench_function(format!("{name}/{}/legacy", edit.name()), |bencher| {
				bencher.iter(|| {
					run += 1;
					black_box(edit_legacy(&mut executor, &mut legacy_document, edited, edit, run, runtime, preprocessor).expect("the edited document compiles"))
				});
			});
		}
	}
	group.finish();
}

fn end_to_end(criterion: &mut Criterion) {
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();
	let preprocessor = Preprocessor::new();
	let demos: Vec<(&str, NodeNetwork)> = DEMO_ART.iter().map(|&name| (name, open_demo(name))).collect();

	cold_benches(criterion, &demos, &runtime, &preprocessor);
	warm_benches(criterion, &demos, &runtime);
	edit_benches(criterion, &demos, &runtime, &preprocessor);
}

criterion_group!(benches, end_to_end);
criterion_main!(benches);
