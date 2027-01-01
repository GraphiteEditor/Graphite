use crate::running::Running;
use crate::{DocumentOverlay, GraphExecutor, GraphHandle, Graphs, HostValues, NodeErrorTrace, NodeKey, NodePaths, Wrapping};
use core_types::registry::Any;
use core_types::{Context, ContextFeatures, NodeError, Poll, SourceId};
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::graphene_compiler::{CompileError, CompiledNetwork, Compiler};
use graph_craft::proto::GraphErrors;
use graph_craft::runtime_delta::RuntimeDelta;
use interpreted_executor::dynamic_executor::{BorrowTree, DynamicExecutor, OutputHandle, ResolvedDocumentNodeTypesDelta};
use interpreted_executor::util::{wrap_network_in_scope, wrap_network_with_render_node_in_scope};
use preprocessor::Preprocessor;
use std::error::Error;
use std::sync::Arc;

pub struct LegacyGraphExecutor {
	executor: DynamicExecutor,
	preprocessor: Preprocessor,
	graphs: Graphs<LegacyGraph>,
}

struct LegacyGraph {
	wrapping: Wrapping,
	current: Option<OutputHandle>,
	previous: Option<OutputHandle>,
	compiled_network: Option<NodeNetwork>,
	document: Option<NodeNetwork>,
}

impl Default for LegacyGraphExecutor {
	fn default() -> Self {
		Self {
			executor: DynamicExecutor::default(),
			preprocessor: Preprocessor::new(),
			graphs: Graphs::default(),
		}
	}
}

impl LegacyGraphExecutor {
	#[must_use]
	pub fn tree(&self) -> &BorrowTree {
		self.executor.tree()
	}

	#[must_use]
	pub fn output(&self, graph: &GraphHandle) -> Option<&OutputHandle> {
		self.graphs.get(graph)?.current.as_ref()
	}

	fn compile_with_resources(&mut self, graph: &GraphHandle, network: NodeNetwork, resources: &ResourceTable, host: &HostValues) -> Result<GraphErrors, CompileError> {
		self.graphs.release_dropped();
		let state = self
			.graphs
			.get_mut(graph)
			.ok_or_else(|| CompileError::Message("The graph was not added to this executor".to_string()))?;
		if let Some(current) = state.current.take() {
			state.previous = Some(current);
		}

		let document = network.clone();
		let mut network = match state.wrapping {
			Wrapping::Render => wrap_network_with_render_node_in_scope(network, host.editor_api.clone(), host.runtime.clone()),
			Wrapping::Raw => wrap_network_in_scope(network, host.editor_api.clone(), host.runtime.clone()),
		};
		self.preprocessor
			.preprocess(&mut network, &|resource_id| resources.hash(resource_id))
			.map_err(|error| CompileError::Message(error.to_string()))?;

		let CompiledNetwork { network, warnings } = Compiler {}.compile_single(network)?;
		state.current = Some(self.executor.insert(network).map_err(CompileError::Graph)?);
		state.compiled_network = Some(document);
		Ok(warnings)
	}
}

impl GraphExecutor for LegacyGraphExecutor {
	fn register_graph(&mut self, wrapping: Wrapping) -> GraphHandle {
		self.graphs.release_dropped();
		self.graphs.add(LegacyGraph {
			wrapping,
			current: None,
			previous: None,
			compiled_network: None,
			document: None,
		})
	}

	fn compile(&mut self, graph: &GraphHandle, network: NodeNetwork, host: &HostValues) -> Result<GraphErrors, CompileError> {
		self.compile_with_resources(graph, network, &ResourceTable::default(), host)
	}

	fn compile_document(&mut self, graph: &GraphHandle, network: NodeNetwork, overlay: &DocumentOverlay, host: &HostValues) -> Result<GraphErrors, CompileError> {
		let mut prepared = network.clone();
		overlay.prepare(&mut prepared);
		if let Some(state) = self.graphs.get_mut(graph) {
			state.document = Some(network);
		}

		self.compile_with_resources(graph, prepared, &overlay.resources, host)
	}

	fn apply_deltas(&mut self, graph: &GraphHandle, deltas: &[RuntimeDelta], overlay: &DocumentOverlay, host: &HostValues) -> Result<GraphErrors, CompileError> {
		let Some(document) = self.graphs.get_mut(graph).and_then(|state| state.document.as_mut()) else {
			return Err(CompileError::Message("The graph was never given a document".to_string()));
		};
		for delta in deltas {
			delta.apply_to(document);
		}

		let mut prepared = document.clone();
		overlay.prepare(&mut prepared);
		self.compile_with_resources(graph, prepared, &overlay.resources, host)
	}

	fn document(&self, graph: &GraphHandle) -> Option<&NodeNetwork> {
		self.graphs.get(graph)?.document.as_ref()
	}

	fn is_compiled(&self, graph: &GraphHandle) -> bool {
		self.output(graph).is_some()
	}

	fn execute(&self, graph: &GraphHandle, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		let output = self.output(graph).ok_or("The graph is not compiled")?;
		let _running = Running::start();
		self.executor.execute(output, context)
	}

	fn resolve_errors(&self, graph: &GraphHandle, error: &NodeError) -> Vec<(Arc<dyn Error + Send + Sync>, NodeErrorTrace)> {
		let Some(output) = self.output(graph) else { return Vec::new() };
		let source_map = self.executor.tree().source_map();
		let paths = |node: NodeId| -> NodePaths {
			let mut paths: Vec<_> = source_map.iter().filter(|(_, (id, _))| *id == node).map(|(path, _)| path.clone()).collect();
			paths.sort_unstable();
			paths.into()
		};

		let mut errors = Vec::new();
		let output = output.node();
		let mut pending = vec![(vec![paths(output)], output, error)];
		while let Some((mut trace, node, error)) = pending.pop() {
			let passed = self.executor.trace_error(node, error);
			let origin = passed.last().copied().unwrap_or(node);
			trace.extend(passed.into_iter().map(&paths));
			pending.extend(error.upstream().iter().rev().map(|upstream| (trace.clone(), origin, upstream)));
			errors.push((Arc::clone(error.error()), trace.into()));
		}
		errors
	}

	fn sources(&self) -> Vec<SourceId> {
		self.executor.sources().copied().collect()
	}

	fn source_paths(&self) -> Vec<(SourceId, Box<[NodeId]>)> {
		self.executor.source_paths().map(|(source, path)| (source, path.into())).collect()
	}

	fn take_type_deltas(&mut self) -> Option<ResolvedDocumentNodeTypesDelta> {
		self.executor.take_type_deltas()
	}

	fn node_at(&self, _graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey> {
		self.tree().source_map().get(path).map(|(node, _)| NodeKey(node.0))
	}

	fn input_node(&self, _graph: &GraphHandle, path: &[NodeId], index: usize) -> Option<NodeKey> {
		self.tree().input_node(path, index).ok().map(|node| NodeKey(node.0))
	}

	fn output_node(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey> {
		let network = self.graphs.get(graph)?.compiled_network.as_ref()?;
		self.tree().output_node(network, path).map(|node| NodeKey(node.0))
	}

	fn last_context(&self, _graph: &GraphHandle, node: NodeKey) -> Option<Context<'static>> {
		self.tree().last_context(NodeId(node.0)).ok().flatten()
	}

	fn context_features(&self, _graph: &GraphHandle, node: NodeKey) -> ContextFeatures {
		self.tree().context_features(NodeId(node.0))
	}

	fn evaluate(&self, _graph: &GraphHandle, node: NodeKey, context: &Context<'static>) -> Option<Poll<Any>> {
		let _running = Running::start();
		self.tree().evaluate(NodeId(node.0), context).ok()
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}
}
