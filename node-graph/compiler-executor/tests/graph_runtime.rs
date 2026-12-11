use core_types::runtime::{AsyncRuntime, Spawn, Task};
use core_types::{Context, OwnedContextImpl, Poll, ProtoNodeIdentifier};
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graphene_compiler::compile::CompileErrorKind;
use graphene_compiler::description::InputDescription;
use graphene_compiler::ids::{NetworkLocation, NodeId};
use graphene_compiler_adapter::value_input;
use graphene_compiler_executor::{ApplyError, DocumentHandle, Environment, GraphRuntime, HostValues, InstanceKey, UpdateError};
use graphene_std::math_nodes::add;
use graphene_std::memo::memoize;
use graphene_std::ops::passthrough;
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

fn same_context(first: &Context<'static>, second: &Context<'static>) -> bool {
	match (first, second) {
		(Some(first), Some(second)) => Arc::ptr_eq(first, second),
		_ => false,
	}
}

#[test]
fn a_node_keeps_the_last_context_it_was_executed_with_but_not_an_unrecorded_one() {
	let mut graph = graph_runtime();
	let document = summing(&mut graph, 2., 3.);
	graph.update();
	let add = graph.output_at(&document, &[NodeId(0)], 0).expect("the add node is compiled");
	let executed = OwnedContextImpl::default().with_real_time(1.).into_context();
	let inspected = OwnedContextImpl::default().with_real_time(2.).into_context();

	graph.execute(&document, &executed).expect("the document executes");
	let unrecorded = graph.evaluate_unrecorded(&document, add, &inspected).expect("the add node is built");
	let last_context = graph.last_context(&document, add).expect("the add node is built");

	assert!(matches!(unrecorded, Poll::Final(_)));
	assert!(last_context.is_some_and(|last| same_context(&last, &executed)));
}

#[test]
fn a_passthrough_node_forwards_its_input() {
	let passthrough = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(passthrough::IDENTIFIER),
		inputs: vec![NodeInput::node(DocumentNodeId(0), 0)],
		..Default::default()
	};
	let mut network = sum_of(2., 3.);
	network.nodes.insert(DocumentNodeId(1), passthrough);
	network.exports = vec![NodeInput::node(DocumentNodeId(1), 0)];

	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &network).expect("the document imports");
	graph.update();

	assert_eq!(result(&graph, &document), sum(5.));
	assert_eq!(graph.output_at(&document, &[NodeId(1)], 0), graph.output_at(&document, &[NodeId(0)], 0));
}

fn two_sums() -> NodeNetwork {
	let mut network = sum_of(2., 3.);
	let second = sum_of(1., 1.).nodes.remove(&DocumentNodeId(0)).expect("the sum has an add node");
	network.nodes.insert(DocumentNodeId(1), second);
	network.exports.push(NodeInput::node(DocumentNodeId(1), 0));
	network
}

fn keys(graph: &GraphRuntime, document: &DocumentHandle) -> [Option<InstanceKey>; 2] {
	[0, 1].map(|node| graph.output_at(document, &[NodeId(node)], 0).and_then(|output| graph.key(document, output)))
}

fn set_first_value(graph: &mut GraphRuntime, document: &DocumentHandle, value: f64) {
	graph
		.edit_document(document, |sink| sink.set_input(NetworkLocation::Root, NodeId(0), 1, value_input(TaggedValue::Number(value))))
		.expect("the input exists");
	graph.update();
}

#[test]
fn a_value_edit_changes_the_keys_downstream_of_it_only() {
	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &two_sums()).expect("the document imports");
	graph.update();
	let [first_before, second_before] = keys(&graph, &document);

	set_first_value(&mut graph, &document, 10.);
	let [first_after, second_after] = keys(&graph, &document);

	assert!(first_before.is_some() && second_before.is_some());
	assert_ne!(first_after, first_before);
	assert_eq!(second_after, second_before);
}

fn context_at(graph: &GraphRuntime, document: &DocumentHandle, node: u64) -> Option<Context<'static>> {
	let output = graph.output_at(document, &[NodeId(node)], 0)?;
	graph.last_context(document, output).ok().flatten()
}

#[test]
fn a_value_edit_keeps_the_instances_it_does_not_reach() {
	let mut network = two_sums();
	network.nodes.get_mut(&DocumentNodeId(0)).expect("the sum has an add node").inputs[0] = NodeInput::node(DocumentNodeId(1), 0);
	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &network).expect("the document imports");
	graph.update();
	let context = OwnedContextImpl::default().with_real_time(1.).into_context();
	graph.execute(&document, &context).expect("the document executes");

	set_first_value(&mut graph, &document, 10.);

	assert!(context_at(&graph, &document, 1).is_some_and(|kept| same_context(&kept, &context)));
}

fn chained_sums(first: f64, second: f64, wired: bool) -> NodeNetwork {
	let mut network = two_sums();
	let inputs = &mut network.nodes.get_mut(&DocumentNodeId(1)).expect("the second sum has an add node").inputs;
	inputs[0] = NodeInput::value(TaggedValue::Number(first), false);
	inputs[1] = NodeInput::value(TaggedValue::Number(second), false);
	if wired {
		network.nodes.get_mut(&DocumentNodeId(0)).expect("the first sum has an add node").inputs[0] = NodeInput::node(DocumentNodeId(1), 0);
	}
	network
}

#[test]
fn edits_through_the_sink_reach_the_same_instances_as_a_fresh_build() {
	let mut graph = graph_runtime();
	let edited = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&edited, &chained_sums(1., 1., false)).expect("the document imports");
	graph.update();

	graph
		.edit_document(&edited, |sink| {
			sink.set_input(NetworkLocation::Root, NodeId(1), 0, value_input(TaggedValue::Number(4.)))?;
			sink.set_input(NetworkLocation::Root, NodeId(0), 0, InputDescription::Node { node: NodeId(1), output: 0 })
		})
		.expect("the inputs exist");
	graph.update();

	let mut fresh_graph = graph_runtime();
	let fresh = fresh_graph.add_document(Environment::Raw).expect("the document is added");
	fresh_graph.replace_document(&fresh, &chained_sums(4., 1., true)).expect("the document imports");
	fresh_graph.update();

	let keys = |graph: &GraphRuntime, document: &DocumentHandle| [0, 1].map(|node| graph.output_at(document, &[NodeId(node)], 0).and_then(|output| graph.key(document, output)));
	assert_eq!(keys(&graph, &edited), keys(&fresh_graph, &fresh));
	assert_eq!(result(&graph, &edited), result(&fresh_graph, &fresh));
}

#[test]
fn documents_with_equal_nodes_and_values_share_their_instances() {
	let mut graph = graph_runtime();
	let [executed, other] = [summing(&mut graph, 2., 3.), summing(&mut graph, 2., 3.)];
	graph.update();
	let context = OwnedContextImpl::default().with_real_time(1.).into_context();

	graph.execute(&executed, &context).expect("the document executes");

	assert!(context_at(&graph, &other, 0).is_some_and(|shared| same_context(&shared, &context)));
}

#[test]
fn documents_with_equal_nodes_and_values_share_their_keys() {
	let mut graph = graph_runtime();
	let documents = [summing(&mut graph, 2., 3.), summing(&mut graph, 2., 3.), summing(&mut graph, 1., 1.)];
	graph.update();

	let [first, same, other] = documents.map(|document| graph.output_at(&document, &[NodeId(0)], 0).and_then(|output| graph.key(&document, output)));

	assert!(first.is_some());
	assert_eq!(first, same);
	assert_ne!(first, other);
}

#[test]
fn a_value_edit_reaches_the_output_through_a_memoize() {
	let memoize = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(memoize::IDENTIFIER),
		inputs: vec![NodeInput::node(DocumentNodeId(0), 0)],
		..Default::default()
	};
	let mut network = sum_of(2., 3.);
	network.nodes.insert(DocumentNodeId(1), memoize);
	network.exports = vec![NodeInput::node(DocumentNodeId(1), 0)];
	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &network).expect("the document imports");
	graph.update();
	let before = result(&graph, &document);

	set_first_value(&mut graph, &document, 10.);

	assert_eq!((before, result(&graph, &document)), (sum(5.), sum(12.)));
}

#[test]
fn a_shared_instance_counts_one_user_per_document_using_it() {
	let mut graph = graph_runtime();
	let [kept, dropped] = [summing(&mut graph, 2., 3.), summing(&mut graph, 2., 3.)];
	graph.update();
	let [key, _] = keys(&graph, &kept);
	let key = key.expect("the add node is built");
	let shared_users = graph.users(key);

	drop(dropped);
	graph.update();

	assert_eq!((shared_users, graph.users(key)), (2, 1));
}

#[test]
fn an_edit_back_to_the_old_value_restores_the_old_key() {
	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &two_sums()).expect("the document imports");
	graph.update();
	let [before, _] = keys(&graph, &document);

	set_first_value(&mut graph, &document, 10.);
	set_first_value(&mut graph, &document, 3.);
	let [restored, _] = keys(&graph, &document);

	assert_eq!(restored, before);
	assert_eq!(restored.and_then(|key| graph.node_with_key(&document, key)), graph.output_at(&document, &[NodeId(0)], 0));
}

fn unknown_node() -> DocumentNode {
	DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("Unknown")),
		..Default::default()
	}
}

#[test]
fn compile_errors_name_the_document_path_and_identifier_of_their_node() {
	let nested = NodeNetwork {
		exports: vec![NodeInput::node(DocumentNodeId(4), 0)],
		nodes: [(DocumentNodeId(4), unknown_node())].into_iter().collect(),
		..Default::default()
	};
	let network_node = DocumentNode {
		implementation: DocumentNodeImplementation::Network(nested),
		..Default::default()
	};
	let document = NodeNetwork {
		exports: vec![NodeInput::node(DocumentNodeId(1), 0), NodeInput::node(DocumentNodeId(2), 0)],
		nodes: [(DocumentNodeId(1), unknown_node()), (DocumentNodeId(2), network_node)].into_iter().collect(),
		..Default::default()
	};

	let mut graph = graph_runtime();
	let handle = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&handle, &document).expect("the document imports");
	graph.update();

	let Some(Err(UpdateError::Compile(errors))) = graph.status(&handle) else {
		panic!("the unknown nodes fail to compile")
	};
	let mut located: Vec<_> = errors.iter().map(|error| (error.path.clone(), error.identifier.clone(), error.kind)).collect();
	located.sort_by_key(|(path, ..)| path.len());

	let unknown = Some("Unknown".to_string());
	assert_eq!(
		located,
		[
			(vec![NodeId(1)], unknown.clone(), CompileErrorKind::NoImplementation),
			(vec![NodeId(2), NodeId(4)], unknown, CompileErrorKind::NoImplementation)
		]
	);
}

fn set_input(node: u64, input_index: usize, input: NodeInput) -> RuntimeDelta {
	RuntimeDelta::SetInput {
		network: None,
		node_id: DocumentNodeId(node),
		input_index,
		input,
	}
}

fn number(value: f64) -> NodeInput {
	NodeInput::value(TaggedValue::Number(value), false)
}

#[test]
fn deltas_reach_the_same_instances_as_a_fresh_build() {
	let mut graph = graph_runtime();
	let edited = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&edited, &chained_sums(1., 1., false)).expect("the document imports");
	graph.update();

	let deltas = [set_input(1, 0, number(4.)), set_input(0, 0, NodeInput::node(DocumentNodeId(1), 0))];
	graph.apply_deltas(&edited, &deltas).expect("the document was imported");
	graph.update();

	let mut fresh_graph = graph_runtime();
	let fresh = fresh_graph.add_document(Environment::Raw).expect("the document is added");
	fresh_graph.replace_document(&fresh, &chained_sums(4., 1., true)).expect("the document imports");
	fresh_graph.update();

	assert_eq!(keys(&graph, &edited), keys(&fresh_graph, &fresh));
	assert_eq!(result(&graph, &edited), result(&fresh_graph, &fresh));
}

#[test]
fn a_value_delta_keeps_the_instances_it_does_not_reach() {
	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &two_sums()).expect("the document imports");
	graph.update();
	let [first_before, second_before] = keys(&graph, &document);

	graph.apply_deltas(&document, &[set_input(0, 1, number(10.))]).expect("the document was imported");
	graph.update();
	let [first_after, second_after] = keys(&graph, &document);

	assert_ne!(first_after, first_before);
	assert_eq!(second_after, second_before);
}

#[test]
fn a_delta_that_fails_to_apply_leaves_the_document_the_deltas_lead_to() {
	let mut graph = graph_runtime();
	let document = summing(&mut graph, 2., 3.);
	graph.update();

	let missing_node = set_input(7, 0, number(1.));
	graph.apply_deltas(&document, &[missing_node, set_input(0, 1, number(10.))]).expect("the document imports again");
	graph.update();

	assert_eq!(result(&graph, &document), sum(12.));
}

#[test]
fn deltas_no_longer_apply_once_the_document_is_edited_through_its_sink() {
	let mut graph = graph_runtime();
	let document = summing(&mut graph, 2., 3.);
	set_first_value(&mut graph, &document, 10.);

	let applied = graph.apply_deltas(&document, &[set_input(0, 1, number(1.))]);

	assert!(matches!(applied, Err(ApplyError::NotImported)));
}

#[test]
fn a_removed_node_has_its_types_removed() {
	let mut graph = graph_runtime();
	let document = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&document, &two_sums()).expect("the document imports");
	graph.update();
	graph.take_type_deltas();

	let deltas = [
		RuntimeDelta::SetExport {
			network: None,
			export_index: 1,
			input: None,
		},
		RuntimeDelta::RemoveNode {
			network: None,
			node_id: DocumentNodeId(1),
		},
	];
	graph.apply_deltas(&document, &deltas).expect("the document was imported");
	graph.update();

	let removed = graph.take_type_deltas().map(|delta| delta.remove).unwrap_or_default();
	assert_eq!(removed, [vec![DocumentNodeId(1)].into_boxed_slice()]);
}
