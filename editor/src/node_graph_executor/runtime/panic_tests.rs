use super::*;
use crate::test_utils::test_prelude::*;
use graph_craft::proto::GraphErrors;
use graph_executor::NodeErrorTrace;
use graphene_std::registry::Any;
use graphene_std::{ContextFeatures, SourceId};
use interpreted_executor::dynamic_executor::ResolvedDocumentNodeTypesDelta;
use std::error::Error;
use std::sync::atomic::AtomicUsize;

/// Panics when compiling a graph or evaluating a node on its own, and otherwise acts as the executor it replaced.
struct PanickingExecutor {
	replaced: Box<dyn GraphExecutor>,
	evaluations: Arc<AtomicUsize>,
}

impl PanickingExecutor {
	/// Replaces the runtime's executor, giving back the count of its panics from evaluating a node.
	fn install(runtime: &mut NodeRuntime) -> Arc<AtomicUsize> {
		let evaluations = Arc::new(AtomicUsize::new(0));
		let replaced = std::mem::replace(&mut runtime.executor, new_executor(false));
		runtime.executor = Box::new(Self {
			replaced,
			evaluations: evaluations.clone(),
		});
		evaluations
	}
}

impl GraphExecutor for PanickingExecutor {
	fn compile(&mut self, _: &GraphHandle, _: NodeNetwork, _: &HostValues) -> Result<GraphErrors, CompileError> {
		panic!("compiling")
	}
	fn compile_document(&mut self, _: &GraphHandle, _: NodeNetwork, _: &DocumentOverlay, _: &HostValues) -> Result<GraphErrors, CompileError> {
		panic!("compiling a document")
	}
	fn apply_deltas(&mut self, _: &GraphHandle, _: &[RuntimeDelta], _: &DocumentOverlay, _: &HostValues) -> Result<GraphErrors, CompileError> {
		panic!("applying deltas")
	}
	fn evaluate(&self, _: &GraphHandle, _: NodeKey, _: &Context<'static>) -> Option<Poll<Any>> {
		self.evaluations.fetch_add(1, Ordering::Relaxed);
		panic!("evaluating a node")
	}

	fn register_graph(&mut self, wrapping: Wrapping) -> GraphHandle {
		self.replaced.register_graph(wrapping)
	}
	fn document(&self, graph: &GraphHandle) -> Option<&NodeNetwork> {
		self.replaced.document(graph)
	}
	fn is_compiled(&self, graph: &GraphHandle) -> bool {
		self.replaced.is_compiled(graph)
	}
	fn execute(&self, graph: &GraphHandle, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		self.replaced.execute(graph, context)
	}
	fn resolve_errors(&self, graph: &GraphHandle, error: &NodeError) -> Vec<(Arc<dyn Error + Send + Sync>, NodeErrorTrace)> {
		self.replaced.resolve_errors(graph, error)
	}
	fn sources(&self) -> Vec<SourceId> {
		self.replaced.sources()
	}
	fn source_paths(&self) -> Vec<(SourceId, Box<[NodeId]>)> {
		self.replaced.source_paths()
	}
	fn take_type_deltas(&mut self) -> Option<ResolvedDocumentNodeTypesDelta> {
		self.replaced.take_type_deltas()
	}
	fn node_at(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey> {
		self.replaced.node_at(graph, path)
	}
	fn input_node(&self, graph: &GraphHandle, path: &[NodeId], index: usize) -> Option<NodeKey> {
		self.replaced.input_node(graph, path, index)
	}
	fn output_node(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey> {
		self.replaced.output_node(graph, path)
	}
	fn last_context(&self, graph: &GraphHandle, node: NodeKey) -> Option<Context<'static>> {
		self.replaced.last_context(graph, node)
	}
	fn context_features(&self, graph: &GraphHandle, node: NodeKey) -> ContextFeatures {
		self.replaced.context_features(graph, node)
	}
	fn as_any(&self) -> &dyn std::any::Any {
		self.replaced.as_any()
	}
}

async fn editor_with_rectangle() -> (EditorTestUtils, NodeId) {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 10., 10.).await;
	let layer = editor.get_selected_layer().await.expect("The drawn rectangle should be selected").to_node();
	(editor, layer)
}

#[tokio::test]
async fn a_panic_while_evaluating_a_thumbnail_is_not_repeated() {
	let (mut editor, layer) = editor_with_rectangle().await;
	let evaluations = PanickingExecutor::install(&mut editor.runtime);

	editor.runtime.thumbnails.set_in_view([layer].into_iter().collect(), Default::default());
	editor.runtime.thumbnails.set_scale(2.);
	for _ in 0..2 {
		editor.runtime.update_thumbnails(&mut VecDeque::new()).await;
	}

	assert_eq!(evaluations.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_panic_while_evaluating_an_observation_is_not_repeated() {
	let (mut editor, layer) = editor_with_rectangle().await;
	let evaluations = PanickingExecutor::install(&mut editor.runtime);

	let mut observer = Observer::default();
	observer.set(
		(),
		Some(Observation {
			node_path: vec![layer],
			connector: ObservedConnector::Output,
			overrides: Default::default(),
		}),
	);
	for _ in 0..2 {
		let result = observer.evaluate(editor.runtime.executor.as_ref(), &editor.runtime.viewport).remove(&()).unwrap();
		assert!(result.data.is_none());
	}

	assert_eq!(evaluations.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_panic_while_compiling_is_an_error() {
	let (mut editor, _) = editor_with_rectangle().await;
	PanickingExecutor::install(&mut editor.runtime);

	let full = editor.runtime.update_network(GraphSource::Network(NodeNetwork::default()), &DocumentOverlay::default());
	assert_eq!(full, Err("Panicked while compiling: compiling a document".to_string()));

	let changes = editor.runtime.update_network(GraphSource::Deltas(Vec::new()), &DocumentOverlay::default());
	assert_eq!(changes, Err("Panicked while compiling: applying deltas".to_string()));
}
