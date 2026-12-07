use crate::{Environment, GraphExecutor, GraphHandle, Graphs, HostValues, NodeErrorTrace, NodeKey};
use core_types::registry::Any;
use core_types::{Context, ContextFeatures, NodeError, Poll, SourceId};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::graphene_compiler::CompileError;
use graph_craft::proto::GraphErrors;
use graphene_compiler_executor::{DocumentHandle, GraphRuntime};
use interpreted_executor::dynamic_executor::ResolvedDocumentNodeTypesDelta;
use std::error::Error;
use std::sync::Arc;

/// The incremental compiler and its executor, created with the host values of the first compile.
#[derive(Default)]
pub struct GraphRuntimeExecutor {
	runtime: Option<GraphRuntime>,
	graphs: Graphs<RuntimeGraph>,
}

struct RuntimeGraph {
	environment: Environment,
	document: Option<DocumentHandle>,
}

impl GraphRuntimeExecutor {
	fn document(&self, graph: &GraphHandle) -> Option<(&GraphRuntime, &DocumentHandle)> {
		Some((self.runtime.as_ref()?, self.graphs.get(graph)?.document.as_ref()?))
	}
}

fn message(error: impl std::fmt::Debug) -> CompileError {
	CompileError::Message(format!("{error:?}"))
}

impl GraphExecutor for GraphRuntimeExecutor {
	fn add_graph(&mut self, environment: Environment) -> GraphHandle {
		self.graphs.release_dropped();
		self.graphs.add(RuntimeGraph { environment, document: None })
	}

	fn compile(&mut self, graph: &GraphHandle, network: NodeNetwork, host: &HostValues) -> Result<GraphErrors, CompileError> {
		self.graphs.release_dropped();
		let runtime = match &mut self.runtime {
			Some(runtime) => {
				runtime.set_host_values(host.clone()).map_err(message)?;
				runtime
			}
			None => self.runtime.insert(GraphRuntime::new(host.clone()).map_err(message)?),
		};
		let state = self
			.graphs
			.get_mut(graph)
			.ok_or_else(|| CompileError::Message("The graph was not added to this executor".to_string()))?;

		let document = match &state.document {
			Some(document) => document.clone(),
			None => state.document.insert(runtime.add_document(state.environment).map_err(message)?).clone(),
		};
		runtime.replace_document(&document, &network).map_err(message)?;
		runtime.update();

		match runtime.status(&document) {
			Some(Ok(_)) => Ok(GraphErrors::new()),
			Some(Err(error)) => Err(message(error)),
			None => Err(CompileError::Message("The graph was released".to_string())),
		}
	}

	fn is_compiled(&self, graph: &GraphHandle) -> bool {
		self.document(graph).is_some_and(|(runtime, document)| matches!(runtime.status(document), Some(Ok(_))))
	}

	fn execute(&self, graph: &GraphHandle, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		let (runtime, document) = self.document(graph).ok_or("The graph is not compiled")?;
		runtime.execute(document, &context).map_err(|error| format!("{error:?}").into())
	}

	fn resolve_errors(&self, _graph: &GraphHandle, error: &NodeError) -> Vec<(Arc<dyn Error + Send + Sync>, NodeErrorTrace)> {
		vec![(Arc::clone(error.error()), NodeErrorTrace::default())]
	}

	fn sources(&self) -> Vec<SourceId> {
		self.runtime.iter().flat_map(GraphRuntime::sources).copied().collect()
	}

	fn take_type_deltas(&mut self) -> Option<ResolvedDocumentNodeTypesDelta> {
		None
	}

	fn node_at(&self, _graph: &GraphHandle, _path: &[NodeId]) -> Option<NodeKey> {
		None
	}

	fn input_node(&self, _graph: &GraphHandle, _path: &[NodeId], _index: usize) -> Option<NodeKey> {
		None
	}

	fn output_node(&self, _graph: &GraphHandle, _network: &NodeNetwork, _path: &[NodeId]) -> Option<NodeKey> {
		None
	}

	fn last_context(&self, _graph: &GraphHandle, _node: NodeKey) -> Option<Context<'static>> {
		None
	}

	fn context_features(&self, _graph: &GraphHandle, _node: NodeKey) -> ContextFeatures {
		ContextFeatures::empty()
	}

	fn evaluate(&self, _graph: &GraphHandle, _node: NodeKey, _context: &Context<'static>) -> Option<Poll<Any>> {
		None
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}
}
