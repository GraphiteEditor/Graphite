#![warn(clippy::pedantic)]
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

mod graph_runtime;
mod legacy;
mod overlay;

pub use graph_runtime::GraphRuntimeExecutor;
pub use graphene_compiler_executor::{Environment, HostValues};
pub use legacy::LegacyGraphExecutor;
pub use overlay::DocumentOverlay;

use core_types::registry::Any;
use core_types::{Context, ContextFeatures, NodeError, Poll, SourceId};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::graphene_compiler::CompileError;
use graph_craft::proto::GraphErrors;
use graph_craft::runtime_delta::RuntimeDelta;
use interpreted_executor::dynamic_executor::ResolvedDocumentNodeTypesDelta;
use rustc_hash::FxHashMap;
use std::error::Error;
use std::sync::{Arc, Weak};

/// The document paths a node of the compiled graph was lowered from.
pub type NodePaths = Box<[Box<[NodeId]>]>;
/// The paths of every node an error passed on its way to the output.
pub type NodeErrorTrace = Box<[NodePaths]>;

/// A compiled graph, freed by its executor once every copy of the handle is dropped.
#[derive(Clone, Debug)]
pub struct GraphHandle(Arc<u64>);

/// A node of a compiled graph, which changes whenever what the node outputs may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeKey(pub u64);

pub trait GraphExecutor: Send {
	fn add_graph(&mut self, environment: Environment) -> GraphHandle;
	/// Compiles `network` into `graph`, giving back the warnings. A graph that fails keeps its last compiled version alive without executing it.
	fn compile(&mut self, graph: &GraphHandle, network: NodeNetwork, host: &HostValues) -> Result<GraphErrors, CompileError>;
	/// Compiles the document `network` into `graph` with `overlay`, keeping the network for later deltas to follow on from.
	fn compile_document(&mut self, graph: &GraphHandle, network: NodeNetwork, overlay: &DocumentOverlay, host: &HostValues) -> Result<GraphErrors, CompileError>;
	/// Applies `deltas` to the document `graph` was last given and compiles the result with `overlay`.
	fn apply_deltas(&mut self, graph: &GraphHandle, deltas: &[RuntimeDelta], overlay: &DocumentOverlay, host: &HostValues) -> Result<GraphErrors, CompileError>;
	/// The document `graph` was last given with the deltas applied since.
	fn document(&self, graph: &GraphHandle) -> Option<&NodeNetwork>;
	fn is_compiled(&self, graph: &GraphHandle) -> bool;
	fn execute(&self, graph: &GraphHandle, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>>;
	fn resolve_errors(&self, graph: &GraphHandle, error: &NodeError) -> Vec<(Arc<dyn Error + Send + Sync>, NodeErrorTrace)>;

	fn sources(&self) -> Vec<SourceId>;
	fn take_type_deltas(&mut self) -> Option<ResolvedDocumentNodeTypesDelta>;

	fn node_at(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey>;
	fn input_node(&self, graph: &GraphHandle, path: &[NodeId], index: usize) -> Option<NodeKey>;
	fn output_node(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey>;
	fn last_context(&self, graph: &GraphHandle, node: NodeKey) -> Option<Context<'static>>;
	fn context_features(&self, graph: &GraphHandle, node: NodeKey) -> ContextFeatures;
	fn evaluate(&self, graph: &GraphHandle, node: NodeKey, context: &Context<'static>) -> Option<Poll<Any>>;

	fn as_any(&self) -> &dyn std::any::Any;
}

struct Graphs<State> {
	graphs: FxHashMap<u64, (Weak<u64>, State)>,
	next_graph: u64,
}

impl<State> Default for Graphs<State> {
	fn default() -> Self {
		Self {
			graphs: FxHashMap::default(),
			next_graph: 0,
		}
	}
}

impl<State> Graphs<State> {
	fn add(&mut self, state: State) -> GraphHandle {
		let handle = GraphHandle(Arc::new(self.next_graph));
		self.graphs.insert(self.next_graph, (Arc::downgrade(&handle.0), state));
		self.next_graph += 1;
		handle
	}

	fn get(&self, graph: &GraphHandle) -> Option<&State> {
		self.graphs.get(&*graph.0).map(|(_, state)| state)
	}

	fn get_mut(&mut self, graph: &GraphHandle) -> Option<&mut State> {
		self.graphs.get_mut(&*graph.0).map(|(_, state)| state)
	}

	fn release_dropped(&mut self) {
		self.graphs.retain(|_, (handle, _)| handle.strong_count() > 0);
	}
}
