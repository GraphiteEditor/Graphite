use criterion::BenchmarkGroup;
use criterion::measurement::Measurement;
use graph_craft::proto::ProtoNetwork;
use graph_craft::util::{DEMO_ART, compile};
use graphene_std::application_io::EditorApi;
use graphene_std::runtime::{AsyncRuntime, Spawn, Task};
use graphene_std::variable_types::ResolvedVariables;
use interpreted_executor::dynamic_executor::{DynamicExecutor, OutputHandle};
use interpreted_executor::util::wrap_network_with_render_node_in_scope;
use std::path::Path;

pub fn setup_network(name: &str) -> (DynamicExecutor, OutputHandle, ProtoNetwork) {
	let network = futures::executor::block_on(document_loader::open_document(Path::new(&format!("../../demo-artwork/{name}.graphite"))))
		.unwrap()
		.network;
	let editor_api = std::sync::Arc::new(EditorApi::default());
	let mut network = wrap_network_with_render_node_in_scope(network, editor_api, AsyncRuntime::new(std::sync::Arc::new(DummySpawner)).handle(), ResolvedVariables::default());
	let preprocessor = preprocessor::Preprocessor::new();
	preprocessor.preprocess(&mut network, &Default::default()).unwrap();
	let proto_network = compile(network);
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(proto_network.clone()).unwrap();
	(executor, output, proto_network)
}

#[allow(dead_code, reason = "shared by the bench targets, only some of which call it, and each compiles this module separately")]
pub fn bench_for_each_demo<M: Measurement, F>(group: &mut BenchmarkGroup<M>, f: F)
where
	F: Fn(&str, &mut BenchmarkGroup<M>),
{
	for name in DEMO_ART {
		f(name, group);
	}
}

// TODO: Consider replacing this with a real spawner and benchmarking async nodes
struct DummySpawner;
impl Spawn for DummySpawner {
	fn spawn(&self, _task: Task) {}
}
