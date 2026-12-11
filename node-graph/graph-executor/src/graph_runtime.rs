use crate::{DocumentOverlay, Environment, GraphExecutor, GraphHandle, Graphs, HostValues, NodeErrorTrace, NodeKey, NodePaths};
use core_types::registry::Any;
use core_types::{Context, ContextFeatures, NodeError, Poll, SourceId};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::graphene_compiler::CompileError;
use graph_craft::proto::{GraphError, GraphErrorType, GraphErrors};
use graph_craft::runtime_delta::RuntimeDelta;
use graphene_compiler::compile::CompileErrorKind;
use graphene_compiler::ids::NodeId as CompilerNodeId;
use graphene_compiler::ir::IrNodeId;
use graphene_compiler_executor::{DocumentHandle, GraphRuntime, InstanceKey, LocatedError, UpdateError};
use interpreted_executor::dynamic_executor::ResolvedDocumentNodeTypesDelta;
use std::borrow::Cow;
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
	fn compiled_document(&self, graph: &GraphHandle) -> Option<(&GraphRuntime, &DocumentHandle)> {
		Some((self.runtime.as_ref()?, self.graphs.get(graph)?.document.as_ref()?))
	}

	fn node(&self, graph: &GraphHandle, node: NodeKey) -> Option<(&GraphRuntime, &DocumentHandle, IrNodeId)> {
		let (runtime, document) = self.compiled_document(graph)?;
		let node = runtime.node_with_key(document, InstanceKey(node.0))?;
		Some((runtime, document, node))
	}
}

impl GraphRuntimeExecutor {
	/// The runtime with `host`'s values and the document compiled into `graph`, creating either on first use.
	fn runtime_document(&mut self, graph: &GraphHandle, host: &HostValues) -> Result<(&mut GraphRuntime, DocumentHandle), CompileError> {
		self.graphs.release_dropped();
		let runtime = match &mut self.runtime {
			Some(runtime) => runtime,
			empty => empty.insert(GraphRuntime::new(host.clone()).map_err(message)?),
		};
		// A runtime just created with these host values already has them
		runtime.set_host_values(host.clone()).map_err(message)?;

		let state = self
			.graphs
			.get_mut(graph)
			.ok_or_else(|| CompileError::Message("The graph was not added to this executor".to_string()))?;

		let document = match &state.document {
			Some(document) => document.clone(),
			None => state.document.insert(runtime.add_document(state.environment).map_err(message)?).clone(),
		};
		Ok((runtime, document))
	}
}

/// Compiles what changed in the runtime's documents, giving back the warnings of `document` or why it failed.
fn compiled(runtime: &mut GraphRuntime, document: &DocumentHandle) -> Result<GraphErrors, CompileError> {
	runtime.update();

	match runtime.status(document) {
		Some(Ok(_)) => Ok(runtime.warnings(document).iter().map(graph_error).collect()),
		Some(Err(UpdateError::Compile(errors))) => Err(CompileError::Graph(errors.iter().map(graph_error).collect())),
		Some(Err(error)) => Err(message(error)),
		None => Err(CompileError::Message("The graph was released".to_string())),
	}
}

fn traced_inputs(runtime: &GraphRuntime, mut node: IrNodeId, error: &NodeError) -> Vec<IrNodeId> {
	let mut passed = Vec::new();
	for &index in error.trace().iter().rev() {
		let Some(&input) = runtime.inputs(node).get(index) else { break };
		node = input;
		passed.push(node);
	}
	passed
}

fn compiler_path(path: &[NodeId]) -> Vec<CompilerNodeId> {
	path.iter().map(|node| CompilerNodeId(node.0)).collect()
}

fn node_key(runtime: &GraphRuntime, document: &DocumentHandle, node: IrNodeId) -> Option<NodeKey> {
	runtime.key(document, node).map(|key| NodeKey(key.0))
}

fn message(error: impl std::fmt::Debug) -> CompileError {
	CompileError::Message(format!("{error:?}"))
}

fn graph_error(error: &LocatedError) -> GraphError {
	GraphError {
		node_path: error.path.iter().map(|node| NodeId(node.0)).collect(),
		identifier: Cow::Owned(error.identifier.clone().unwrap_or_default()),
		error: graph_error_type(error.kind),
	}
}

fn graph_error_type(kind: CompileErrorKind) -> GraphErrorType {
	let message = |text: &str| GraphErrorType::Message(text.to_string());
	match kind {
		CompileErrorKind::MissingNode { node } => GraphErrorType::NodeNotFound(NodeId(node.0)),
		CompileErrorKind::NoImplementation => GraphErrorType::NoImplementations,
		CompileErrorKind::AmbiguousImplementation => GraphErrorType::MultipleImplementations {
			inputs: String::new(),
			valid: Vec::new(),
		},
		CompileErrorKind::NonConstantInput { index } => GraphErrorType::NonConstantInput { index: index as usize },
		CompileErrorKind::ForbiddenContextRead => GraphErrorType::FootprintDependentInput,
		CompileErrorKind::MissingNetwork => message("The network implementing this node is missing"),
		CompileErrorKind::MissingValue => message("An input value of this node is missing"),
		CompileErrorKind::MissingOutput { output } => GraphErrorType::Message(format!("The connected node has no output {}", output + 1)),
		CompileErrorKind::MissingImport { index } => GraphErrorType::Message(format!("The network has no import {}", index + 1)),
		CompileErrorKind::MissingLink => message("The linked document is missing"),
		CompileErrorKind::UnresolvedScope => message("No surrounding network provides this input"),
		CompileErrorKind::NoNullificationImplementation => message("The output of this node can't be cached"),
		CompileErrorKind::Cycle => message("This node depends on its own output"),
	}
}

impl GraphExecutor for GraphRuntimeExecutor {
	fn add_graph(&mut self, environment: Environment) -> GraphHandle {
		self.graphs.release_dropped();
		self.graphs.add(RuntimeGraph { environment, document: None })
	}

	fn compile(&mut self, graph: &GraphHandle, network: NodeNetwork, host: &HostValues) -> Result<GraphErrors, CompileError> {
		let (runtime, document) = self.runtime_document(graph, host)?;
		runtime.replace_document(&document, &network).map_err(message)?;
		compiled(runtime, &document)
	}

	fn compile_document(&mut self, graph: &GraphHandle, network: NodeNetwork, overlay: &DocumentOverlay, host: &HostValues) -> Result<GraphErrors, CompileError> {
		let (runtime, document) = self.runtime_document(graph, host)?;
		runtime.replace_document_with_overlay(&document, &network, overlay.compiler_overlay(&network)).map_err(message)?;
		compiled(runtime, &document)
	}

	fn apply_deltas(&mut self, graph: &GraphHandle, deltas: &[RuntimeDelta], overlay: &DocumentOverlay, host: &HostValues) -> Result<GraphErrors, CompileError> {
		let (runtime, document) = self.runtime_document(graph, host)?;
		runtime.apply_deltas(&document, deltas).map_err(message)?;

		// Which nodes the writers wrap depends on the whole network, so it's worked out again once the deltas are in
		let network = runtime.document_network(&document).ok_or_else(|| CompileError::Message("The document was not imported".to_string()))?;
		let compiler_overlay = overlay.compiler_overlay(network);
		runtime.set_overlay(&document, compiler_overlay).map_err(message)?;
		compiled(runtime, &document)
	}

	fn document(&self, graph: &GraphHandle) -> Option<&NodeNetwork> {
		let (runtime, document) = self.compiled_document(graph)?;
		runtime.document_network(document)
	}

	fn is_compiled(&self, graph: &GraphHandle) -> bool {
		self.compiled_document(graph).is_some_and(|(runtime, document)| matches!(runtime.status(document), Some(Ok(_))))
	}

	fn execute(&self, graph: &GraphHandle, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		let (runtime, document) = self.compiled_document(graph).ok_or("The graph is not compiled")?;
		runtime.execute(document, &context).map_err(|error| format!("{error:?}").into())
	}

	fn resolve_errors(&self, graph: &GraphHandle, error: &NodeError) -> Vec<(Arc<dyn Error + Send + Sync>, NodeErrorTrace)> {
		let Some((runtime, document)) = self.compiled_document(graph) else { return Vec::new() };
		let Some(Ok(output)) = runtime.status(document) else { return Vec::new() };
		let proto_paths = runtime.proto_paths(document);
		let paths = |node: IrNodeId| -> NodePaths {
			let mut paths: Vec<Box<[NodeId]>> = proto_paths.get(&node).into_iter().flatten().map(|path| path.iter().map(|node| NodeId(node.0)).collect()).collect();
			paths.sort_unstable();
			paths.into()
		};

		let mut errors = Vec::new();
		let mut pending = vec![(vec![paths(output)], output, error)];
		while let Some((mut trace, node, error)) = pending.pop() {
			let passed = traced_inputs(runtime, node, error);
			let origin = passed.last().copied().unwrap_or(node);
			trace.extend(passed.into_iter().map(&paths));
			pending.extend(error.upstream().iter().rev().map(|upstream| (trace.clone(), origin, upstream)));
			errors.push((Arc::clone(error.error()), trace.into()));
		}
		errors
	}

	fn sources(&self) -> Vec<SourceId> {
		self.runtime.iter().flat_map(GraphRuntime::sources).copied().collect()
	}

	fn take_type_deltas(&mut self) -> Option<ResolvedDocumentNodeTypesDelta> {
		self.runtime.as_mut()?.take_type_deltas()
	}

	fn node_at(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey> {
		self.output_node(graph, path)
	}

	fn input_node(&self, graph: &GraphHandle, path: &[NodeId], index: usize) -> Option<NodeKey> {
		let (runtime, document) = self.compiled_document(graph)?;
		let node = runtime.input_at(document, &compiler_path(path), u32::try_from(index).ok()?)?;
		node_key(runtime, document, node)
	}

	fn output_node(&self, graph: &GraphHandle, path: &[NodeId]) -> Option<NodeKey> {
		let (runtime, document) = self.compiled_document(graph)?;
		let node = runtime.output_at(document, &compiler_path(path), 0)?;
		node_key(runtime, document, node)
	}

	fn last_context(&self, graph: &GraphHandle, node: NodeKey) -> Option<Context<'static>> {
		let (runtime, document, node) = self.node(graph, node)?;
		runtime.last_context(document, node).ok().flatten()
	}

	fn context_features(&self, graph: &GraphHandle, node: NodeKey) -> ContextFeatures {
		self.node(graph, node).map(|(runtime, _, node)| runtime.context_features(node)).unwrap_or_default()
	}

	fn evaluate(&self, graph: &GraphHandle, node: NodeKey, context: &Context<'static>) -> Option<Poll<Any>> {
		let (runtime, document, node) = self.node(graph, node)?;
		runtime.evaluate_unrecorded(document, node, context).ok()
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}
}
