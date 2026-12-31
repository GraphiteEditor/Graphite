use core_types::runtime::{AsyncRuntime, Spawn, Task};
use graph_craft::application_io::resource::{ResourceHash, ResourceId, ResourceTable};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeId, NodeInput, NodeNetwork};
use graph_executor::{DocumentOverlay, GraphExecutor, GraphHandle, GraphRuntimeExecutor, HostValues, NodeKey, Wrapping};
use graphene_std::ProtoNodeIdentifier;
use graphene_std::math_nodes::add;
use graphene_std::raster_nodes::std_nodes::image;
use std::sync::Arc;

const NODE: NodeId = NodeId(0);
const RESOURCE: u64 = 7;

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn host() -> HostValues {
	HostValues {
		editor_api: Arc::default(),
		runtime: AsyncRuntime::new(Arc::new(NoSpawner)).handle(),
	}
}

fn network_of(identifier: ProtoNodeIdentifier, inputs: [TaggedValue; 2]) -> NodeNetwork {
	let node = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		inputs: inputs.map(|value| NodeInput::value(value, false)).to_vec(),
		..Default::default()
	};
	NodeNetwork {
		exports: vec![NodeInput::node(NODE, 0)],
		nodes: [(NODE, node)].into_iter().collect(),
		..Default::default()
	}
}

fn image_network() -> NodeNetwork {
	network_of(image::IDENTIFIER, [TaggedValue::None, TaggedValue::Resource(ResourceId::from(RESOURCE))])
}

fn number_network() -> NodeNetwork {
	network_of(add::IDENTIFIER, [TaggedValue::Number(1.), TaggedValue::Number(2.)])
}

fn table(content: u8) -> ResourceTable {
	[(ResourceId::from(RESOURCE), ResourceHash::from([content; 32]))].into_iter().collect()
}

fn compile_image(executor: &mut GraphRuntimeExecutor, graph: &GraphHandle, resources: ResourceTable, host: &HostValues) {
	let overlay = DocumentOverlay { resources, ..Default::default() };
	executor.compile_document(graph, image_network(), &overlay, host).expect("the image compiles");
}

fn image_key(executor: &GraphRuntimeExecutor, graph: &GraphHandle) -> NodeKey {
	executor.node_at(graph, &[NODE]).expect("the image is compiled")
}

#[test]
fn compiling_a_graph_without_resources_keeps_those_of_another_graph() {
	let (mut executor, host) = (GraphRuntimeExecutor::default(), host());
	let document = executor.register_graph(Wrapping::Render);
	compile_image(&mut executor, &document, table(1), &host);
	let original = image_key(&executor, &document);

	let graph_ui = executor.register_graph(Wrapping::Raw);
	executor.compile(&graph_ui, number_network(), &host).expect("the numbers compile");

	assert_eq!(image_key(&executor, &document), original);
}

#[test]
fn equal_graphs_resolve_their_own_resources() {
	let (mut executor, host) = (GraphRuntimeExecutor::default(), host());
	let first = executor.register_graph(Wrapping::Render);
	let second = executor.register_graph(Wrapping::Render);
	compile_image(&mut executor, &first, table(1), &host);
	let original = image_key(&executor, &first);

	compile_image(&mut executor, &second, table(2), &host);

	assert_eq!(image_key(&executor, &first), original);
	assert_ne!(image_key(&executor, &second), original);
}

#[test]
fn changed_resources_reach_an_unchanged_graph() {
	let (mut executor, host) = (GraphRuntimeExecutor::default(), host());
	let graph = executor.register_graph(Wrapping::Render);
	compile_image(&mut executor, &graph, table(1), &host);
	let original = image_key(&executor, &graph);

	let mut update = |resources| {
		let overlay = DocumentOverlay { resources, ..Default::default() };
		executor.apply_deltas(&graph, &[], &overlay, &host).expect("the image compiles");
		image_key(&executor, &graph)
	};

	assert_ne!(update(table(2)), original);
	assert_eq!(update(table(1)), original);
}
