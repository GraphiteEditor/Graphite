use core_types::Poll;
use core_types::runtime::{AsyncRuntime, Spawn, Task};
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graphene_compiler::ids::{NetworkLocation, NodeId};
use graphene_compiler_adapter::value_input;
use graphene_compiler_executor::{DocumentHandle, Environment, GraphRuntime, HostValues};
use graphene_std::math_nodes::add;
use graphene_std::uuid::NodeId as DocumentNodeId;
use std::sync::Arc;

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn graph_runtime() -> GraphRuntime {
	let host = HostValues {
		editor_api: Arc::default(),
		runtime: AsyncRuntime::new(Arc::new(NoSpawner)).handle(),
		resources: ResourceTable::default(),
	};
	GraphRuntime::new(host).expect("the host values inject")
}

fn sum_of(first: f64, second: f64) -> NodeNetwork {
	let add = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(add::IDENTIFIER),
		inputs: vec![NodeInput::value(TaggedValue::Number(first), false), NodeInput::value(TaggedValue::Number(second), false)],
		..Default::default()
	};
	NodeNetwork {
		exports: vec![NodeInput::node(DocumentNodeId(0), 0)],
		nodes: [(DocumentNodeId(0), add)].into_iter().collect(),
		..Default::default()
	}
}

fn summing(graph: &mut GraphRuntime, first: f64, second: f64) -> DocumentHandle {
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &sum_of(first, second)).expect("the sum imports");
	document
}

fn result(graph: &GraphRuntime, document: &DocumentHandle) -> Poll<TaggedValue> {
	graph.execute(document, &None).expect("the document executes")
}

fn sum(value: f64) -> Poll<TaggedValue> {
	Poll::Final(TaggedValue::Number(value))
}

#[test]
fn documents_stay_executable_side_by_side() {
	let mut graph = graph_runtime();
	let first = summing(&mut graph, 2., 3.);
	let second = summing(&mut graph, 1., 1.);

	graph.update();

	assert_eq!((result(&graph, &first), result(&graph, &second)), (sum(5.), sum(2.)));
}

#[test]
fn replacing_a_document_changes_only_its_own_output() {
	let mut graph = graph_runtime();
	let first = summing(&mut graph, 2., 3.);
	let second = summing(&mut graph, 1., 1.);
	graph.update();

	graph.replace_document(&first, &sum_of(4., 4.)).expect("the sum imports");
	graph.update();

	assert_eq!((result(&graph, &first), result(&graph, &second)), (sum(8.), sum(2.)));
}

#[test]
fn an_edit_through_the_sink_reaches_the_output() {
	let mut graph = graph_runtime();
	let document = summing(&mut graph, 2., 3.);
	graph.update();

	graph
		.edit_document(&document, |sink| sink.set_input(NetworkLocation::Root, NodeId(0), 1, value_input(TaggedValue::Number(10.))))
		.expect("the input exists");
	graph.update();

	assert_eq!(result(&graph, &document), sum(12.));
}

#[test]
fn a_document_is_released_once_every_handle_to_it_is_dropped() {
	let mut graph = graph_runtime();
	let kept = summing(&mut graph, 2., 3.);
	let dropped = summing(&mut graph, 1., 1.);
	let copy = dropped.clone();
	graph.update();

	drop(dropped);
	graph.update();
	let alive_with_a_copy = graph.document_count();
	drop(copy);
	graph.update();

	assert_eq!((alive_with_a_copy, graph.document_count()), (2, 1));
	assert_eq!(result(&graph, &kept), sum(5.));
}
