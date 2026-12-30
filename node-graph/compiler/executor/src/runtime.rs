use crate::executor::RemovedNodes;
use crate::{BuildError, BuildKey, BuiltNodePool, ExecutionError, Executor, RuntimeRegistry, add_render_environment};
use core_types::registry::Any;
use core_types::runtime::RuntimeHandle;
use core_types::{Context, ContextFeatures, Poll, SourceId, Type};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId as DocumentNodeId, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graphene_compiler::compile::{CompileCache, CompileError, CompileErrorKind, CompiledGraph, LoweredProto, ProtoInstance, compile};
use graphene_compiler::ids::{DocumentId, Link, NetworkLocation, NodeId};
use graphene_compiler::ir::IrNodeId;
use graphene_compiler::preprocessor::Preprocessor;
use graphene_compiler::sink::{GraphSink, SinkError};
use graphene_compiler_adapter::{ImportedDocument, Overlay, context_features, value_injection};
use graphene_workspace::{Workspace, WorkspaceSnapshot};
use interpreted_executor::dynamic_executor::{NodeTypes, ResolvedDocumentNodeTypesDelta};
use rustc_hash::FxHashMap;
use std::sync::{Arc, Weak};
use variable_nodes::ResolvedVariables;

const HOST: DocumentId = DocumentId(0);

#[derive(Clone)]
pub struct HostValues {
	pub editor_api: Arc<PlatformEditorApi>,
	pub runtime: RuntimeHandle,
	pub resources: ResourceTable,
	pub variables: ResolvedVariables,
}

impl HostValues {
	fn same_as(&self, other: &Self) -> bool {
		Arc::ptr_eq(&self.editor_api, &other.editor_api) && self.runtime == other.runtime && self.resources == other.resources && self.variables == other.variables
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wrapping {
	Render,
	Raw,
}

#[derive(Clone, Debug)]
pub struct DocumentHandle(Arc<DocumentId>);

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{kind} at node path {}{}", node_path(.path), identifier_suffix(.identifier.as_deref()))]
pub struct LocatedError {
	pub path: Vec<NodeId>,
	pub identifier: Option<String>,
	pub kind: CompileErrorKind,
}

fn node_path(path: &[NodeId]) -> String {
	let segments: Vec<String> = path.iter().map(ToString::to_string).collect();
	segments.join("/")
}

fn identifier_suffix(identifier: Option<&str>) -> String {
	identifier.map_or_default(|identifier| format!(" ({identifier})"))
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
	#[error("The document was not imported")]
	NotImported,
	#[error("Importing the document again failed: {0}")]
	Reimport(#[source] SinkError),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
	#[error("Compiling the graph failed with {} errors", .0.len())]
	Compile(Vec<LocatedError>),
	#[error("Building the graph failed: {0}")]
	Build(#[source] BuildError),
	#[error("The graph has no output")]
	NoOutput,
}

type TypedPath = Box<[DocumentNodeId]>;

struct OpenDocument {
	handle: Weak<DocumentId>,
	environment: Option<DocumentId>,
	changed: bool,
	imported: Option<ImportedDocument>,
	overlay: Overlay,
	executor: Executor,
	output: Result<IrNodeId, UpdateError>,
	warnings: Vec<LocatedError>,
	types: FxHashMap<TypedPath, NodeTypes>,
	paths_by_node: FxHashMap<IrNodeId, Vec<TypedPath>>,
}

pub struct GraphRuntime {
	registry: RuntimeRegistry,
	preprocessor: Preprocessor,
	pool: BuiltNodePool,
	workspace: Workspace,
	cache: CompileCache,
	documents: FxHashMap<DocumentId, OpenDocument>,
	next_document: u64,
	host: Option<HostValues>,
	type_changes: FxHashMap<TypedPath, Option<NodeTypes>>,
}

impl GraphRuntime {
	/// Creates a runtime that provides `host` to every document and rewrites imported graphs with `preprocessor`.
	///
	/// # Errors
	/// Never in practice, since writing the host values only needs the host document's root network.
	pub fn new(host: HostValues, preprocessor: Preprocessor) -> Result<Self, SinkError> {
		let registry = RuntimeRegistry::new();
		let mut runtime = Self {
			cache: CompileCache::new(&registry.description),
			registry,
			preprocessor,
			pool: BuiltNodePool::default(),
			workspace: Workspace::default(),
			documents: FxHashMap::default(),
			next_document: HOST.0 + 1,
			host: None,
			type_changes: FxHashMap::default(),
		};

		runtime.workspace.set_host(Some(HOST));
		runtime.set_host_values(host)?;
		Ok(runtime)
	}

	#[must_use]
	pub fn with_flush_threshold(self, flush_threshold: usize) -> Self {
		Self {
			cache: self.cache.with_flush_threshold(flush_threshold),
			..self
		}
	}

	/// Replaces the values the host provides to every document, recompiling all documents if they changed.
	///
	/// # Errors
	/// Never in practice, since writing the host values only needs the host document's root network.
	pub fn set_host_values(&mut self, host: HostValues) -> Result<(), SinkError> {
		if self.host.as_ref().is_some_and(|current| current.same_as(&host)) {
			return Ok(());
		}
		self.host = Some(host.clone());

		let values = [
			("editor-api", TaggedValue::EditorApi(host.editor_api)),
			("runtime", TaggedValue::Runtime(host.runtime)),
			("resources", TaggedValue::ResourceTable(host.resources)),
			("variables", TaggedValue::ResolvedVariables(host.variables)),
		];
		self.workspace.edit_document(HOST, |sink| {
			values
				.into_iter()
				.try_for_each(|(key, value)| sink.set_scope_injection(NetworkLocation::Root, key.to_string(), Some(value_injection(value))))
		})?;

		for document in self.documents.values_mut() {
			document.changed = true;
		}
		Ok(())
	}

	/// Opens an empty document, linked into the render pipeline for [`Wrapping::Render`]. The next update after its last handle is dropped closes it.
	///
	/// # Errors
	/// Never in practice, since the render pipeline is written into a new, empty store.
	pub fn add_document(&mut self, wrapping: Wrapping) -> Result<DocumentHandle, SinkError> {
		let document = self.allocate_document();
		let environment = match wrapping {
			Wrapping::Render => {
				let id = self.allocate_document();
				let linked = Link {
					document,
					network: NetworkLocation::Root,
				};
				let preprocessor = &self.preprocessor;
				self.workspace.edit_document(id, |sink| add_render_environment(sink, preprocessor, linked))?;
				Some(id)
			}
			Wrapping::Raw => None,
		};

		let handle = DocumentHandle(Arc::new(document));
		let open = OpenDocument {
			handle: Arc::downgrade(&handle.0),
			environment,
			changed: true,
			imported: None,
			overlay: Overlay::default(),
			executor: Executor::new(&self.registry),
			output: Err(UpdateError::NoOutput),
			warnings: Vec::new(),
			types: FxHashMap::default(),
			paths_by_node: FxHashMap::default(),
		};
		self.documents.insert(document, open);
		Ok(handle)
	}

	/// Imports `network` as the whole content of `document`, keeping its overlay.
	///
	/// # Errors
	/// The [`SinkError`] of the first sink call that fails while importing.
	pub fn replace_document(&mut self, document: &DocumentHandle, network: &NodeNetwork) -> Result<(), SinkError> {
		let id = *document.0;
		self.release_store(id);

		let overlay = match self.documents.get_mut(&id) {
			Some(open) => {
				open.imported = None;
				open.overlay.clone()
			}
			None => Overlay::default(),
		};

		let preprocessor = &self.preprocessor;
		let imported = self.workspace.edit_document(id, |sink| ImportedDocument::import(sink, preprocessor, network.clone(), overlay))?;
		self.changed_structure(id, imported);
		Ok(())
	}

	/// Applies `deltas` to the imported network of `document`, importing the whole network again if a delta fails to apply.
	///
	/// # Errors
	/// [`ApplyError::NotImported`] if the document holds no imported network, or [`ApplyError::Reimport`] if importing it again fails.
	pub fn apply_deltas(&mut self, document: &DocumentHandle, deltas: &[RuntimeDelta]) -> Result<(), ApplyError> {
		let id = *document.0;
		let Some(mut imported) = self.documents.get_mut(&id).and_then(|open| open.imported.take()) else {
			return Err(ApplyError::NotImported);
		};

		let preprocessor = &self.preprocessor;
		let mut failure = None;
		self.workspace.edit_document(id, |sink| {
			for (position, delta) in deltas.iter().enumerate() {
				if let Err(error) = imported.apply(sink, preprocessor, delta) {
					failure = Some((position, error));
					break;
				}
			}
		});

		if let Some((position, error)) = failure {
			log::warn!("Importing the document again since {:?} failed to apply: {error}", deltas[position]);
			let mut network = imported.into_network();
			for delta in &deltas[position + 1..] {
				delta.apply_to(&mut network);
			}
			return self.replace_document(document, &network).map_err(ApplyError::Reimport);
		}

		self.changed_structure(id, imported);
		Ok(())
	}

	/// Imports `network` as the whole content of `document` with a new `overlay`.
	///
	/// # Errors
	/// The [`SinkError`] of the first sink call that fails while importing.
	pub fn replace_document_with_overlay(&mut self, document: &DocumentHandle, network: &NodeNetwork, overlay: Overlay) -> Result<(), SinkError> {
		if let Some(open) = self.documents.get_mut(&*document.0) {
			open.overlay = overlay;
		}
		self.replace_document(document, network)
	}

	#[must_use]
	pub fn document_network(&self, document: &DocumentHandle) -> Option<&NodeNetwork> {
		self.documents.get(&*document.0)?.imported.as_ref().map(ImportedDocument::network)
	}

	/// Replaces the overlay of `document`, importing its network again if the new overlay fails to apply.
	///
	/// # Errors
	/// [`ApplyError::Reimport`] if importing the network again fails.
	pub fn set_overlay(&mut self, document: &DocumentHandle, overlay: Overlay) -> Result<(), ApplyError> {
		let id = *document.0;
		let Some(open) = self.documents.get_mut(&id) else { return Ok(()) };
		if open.overlay == overlay {
			return Ok(());
		}
		open.overlay = overlay.clone();
		let Some(mut imported) = open.imported.take() else { return Ok(()) };

		let preprocessor = &self.preprocessor;
		if let Err(error) = self.workspace.edit_document(id, |sink| imported.set_overlay(sink, preprocessor, overlay)) {
			log::warn!("Importing the document again since its overlay failed to apply: {error}");
			return self.replace_document(document, &imported.into_network()).map_err(ApplyError::Reimport);
		}

		self.changed_structure(id, imported);
		Ok(())
	}

	pub fn edit_document<Output>(&mut self, document: &DocumentHandle, edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		let id = *document.0;
		if let Some(open) = self.documents.get_mut(&id) {
			open.imported = None;
		}
		let preprocessor = &self.preprocessor;
		let output = self.workspace.edit_document(id, |sink| preprocessor.apply(sink, edit));
		self.mark_changed(id);
		output
	}

	pub fn update(&mut self) {
		self.release_dropped_documents();

		let arena_generation = self.cache.arena_generation();
		self.compile_changed_documents();

		if self.cache.arena_generation() != arena_generation {
			for document in self.documents.values_mut() {
				document.changed = true;
			}
			self.compile_changed_documents();
		}
	}

	fn compile_changed_documents(&mut self) {
		let snapshot = self.workspace.refresh();
		for (&id, document) in self.documents.iter_mut().filter(|(_, document)| document.changed) {
			let compiled = compile(document.environment.unwrap_or(id), &snapshot, &mut self.cache);
			document.changed = false;
			let located = |errors: &[CompileError]| errors.iter().map(|error| located_error(error, &compiled, &snapshot)).collect();
			document.warnings = located(&compiled.warnings);
			let lowered = lowered_paths(&compiled, id);
			let reported = reported_types(&compiled, &lowered, &self.registry, &document.overlay.writer);
			let lowered: Vec<(IrNodeId, TypedPath)> = lowered.into_iter().map(|(proto, path)| (proto.ir_node, path)).collect();
			let built = compiled.errors.is_empty();

			document.output = if compiled.errors.is_empty() {
				document
					.executor
					.update(&compiled, &snapshot, &mut self.pool)
					.map_err(UpdateError::Build)
					.and_then(|()| compiled.exports.first().copied().flatten().ok_or(UpdateError::NoOutput))
			} else {
				Err(UpdateError::Compile(located(&compiled.errors)))
			};

			let root = document.environment.unwrap_or(id);
			let candidates = if built { prune_candidates(document, &self.cache, &snapshot, root, id) } else { Vec::new() };
			remember_paths(&mut document.paths_by_node, lowered);

			let gone = |path: &TypedPath| !reported.contains_key(path) && !self.cache.has_proto_at(&snapshot, root, id, &compiler_path(path));
			let removed: Vec<TypedPath> = candidates.into_iter().filter(gone).collect();
			record_types(document, reported, removed, &mut self.type_changes);
		}
	}

	pub fn take_type_deltas(&mut self) -> Option<ResolvedDocumentNodeTypesDelta> {
		if self.type_changes.is_empty() {
			return None;
		}

		let mut delta = ResolvedDocumentNodeTypesDelta::default();
		for (path, types) in self.type_changes.drain() {
			match types {
				Some(types) => delta.add.push((path, types)),
				None => delta.remove.push(path),
			}
		}
		Some(delta)
	}

	/// Evaluates the output of `document` with `context`.
	///
	/// # Errors
	/// [`ExecutionError::Uncompiled`] if the document isn't open or its last update failed, otherwise as [`Executor::execute`].
	pub fn execute(&self, document: &DocumentHandle, context: &Context<'static>) -> Result<Poll<TaggedValue>, ExecutionError> {
		let open = self.open(document)?;
		let output = *open.output.as_ref().map_err(|_| ExecutionError::Uncompiled)?;
		open.executor.execute(output, context)
	}

	#[must_use]
	pub fn output_at(&self, document: &DocumentHandle, path: &[NodeId], output: u32) -> Option<IrNodeId> {
		let (root, id) = self.lookup_root(document)?;
		self.cache.output_at(&self.workspace.refreshed(), root, id, path, output)
	}

	#[must_use]
	pub fn input_at(&self, document: &DocumentHandle, path: &[NodeId], index: u32) -> Option<IrNodeId> {
		let (root, id) = self.lookup_root(document)?;
		self.cache.input_at(&self.workspace.refreshed(), root, id, path, index)
	}

	#[must_use]
	pub fn key(&self, document: &DocumentHandle, node: IrNodeId) -> Option<BuildKey> {
		self.open(document).ok()?.executor.key(node)
	}

	#[must_use]
	pub fn users(&self, key: BuildKey) -> u32 {
		self.pool.users(key)
	}

	#[must_use]
	pub fn node_with_key(&self, document: &DocumentHandle, key: BuildKey) -> Option<IrNodeId> {
		self.open(document).ok()?.executor.node_with_key(key)
	}

	#[must_use]
	pub fn inputs(&self, node: IrNodeId) -> &[IrNodeId] {
		self.cache.inputs(node)
	}

	#[must_use]
	pub fn proto_paths(&self, document: &DocumentHandle) -> FxHashMap<IrNodeId, Vec<Box<[NodeId]>>> {
		let Some((root, id)) = self.lookup_root(document) else { return FxHashMap::default() };
		let protos = self.cache.proto_instances(&self.workspace.refreshed(), root, id);
		let visible_path = |proto: &ProtoInstance| Some(self.cache.visible_path(proto.instance, Some(proto.node))?.into_boxed_slice());
		protos.into_iter().map(|(output, protos)| (output, protos.iter().filter_map(visible_path).collect())).collect()
	}

	#[must_use]
	pub fn context_features(&self, node: IrNodeId) -> ContextFeatures {
		self.cache.context_dependencies(node).map_or_default(context_features)
	}

	/// The context `node` of `document` was last evaluated with.
	///
	/// # Errors
	/// [`ExecutionError::Uncompiled`] if the document isn't open, otherwise as [`Executor::last_context`].
	pub fn last_context(&self, document: &DocumentHandle, node: IrNodeId) -> Result<Option<Context<'static>>, ExecutionError> {
		self.open(document)?.executor.last_context(node)
	}

	/// Evaluates `node` of `document` without recording `context` as its last context.
	///
	/// # Errors
	/// [`ExecutionError::Uncompiled`] if the document isn't open, otherwise as [`Executor::evaluate_unrecorded`].
	pub fn evaluate_unrecorded(&self, document: &DocumentHandle, node: IrNodeId, context: &Context<'static>) -> Result<Poll<Any>, ExecutionError> {
		self.open(document)?.executor.evaluate_unrecorded(node, context)
	}

	fn open(&self, document: &DocumentHandle) -> Result<&OpenDocument, ExecutionError> {
		self.documents.get(&*document.0).ok_or(ExecutionError::Uncompiled)
	}

	fn lookup_root(&self, document: &DocumentHandle) -> Option<(DocumentId, DocumentId)> {
		let id = *document.0;
		let open = self.documents.get(&id)?;
		Some((open.environment.unwrap_or(id), id))
	}

	#[must_use]
	pub fn status(&self, document: &DocumentHandle) -> Option<Result<IrNodeId, &UpdateError>> {
		self.documents.get(&*document.0).map(|open| open.output.as_ref().copied())
	}

	#[must_use]
	pub fn warnings(&self, document: &DocumentHandle) -> &[LocatedError] {
		self.documents.get(&*document.0).map_or(&[], |open| &open.warnings)
	}

	#[must_use]
	pub fn document_count(&self) -> usize {
		self.documents.len()
	}

	pub fn sources(&self) -> impl Iterator<Item = &SourceId> {
		self.documents.values().flat_map(|open| open.executor.sources())
	}

	pub fn source_paths(&self) -> impl Iterator<Item = (SourceId, &[DocumentNodeId])> {
		self.documents.values().flat_map(|open| open.executor.source_paths())
	}

	fn allocate_document(&mut self) -> DocumentId {
		let id = DocumentId(self.next_document);
		self.next_document += 1;
		id
	}

	fn changed_structure(&mut self, id: DocumentId, imported: ImportedDocument) {
		if let Some(document) = self.documents.get_mut(&id) {
			document.changed = true;
			document.imported = Some(imported);
		}
	}

	fn mark_changed(&mut self, id: DocumentId) {
		if let Some(document) = self.documents.get_mut(&id) {
			document.changed = true;
		}
	}

	fn release_store(&mut self, id: DocumentId) {
		if let Some(store) = self.workspace.remove_document(id) {
			self.cache.release(&store);
		}
	}

	fn release_dropped_documents(&mut self) {
		let dropped: Vec<(DocumentId, Option<DocumentId>)> = self
			.documents
			.iter()
			.filter(|(_, document)| document.handle.strong_count() == 0)
			.map(|(&id, document)| (id, document.environment))
			.collect();

		for (id, environment) in dropped {
			if let Some(mut document) = self.documents.remove(&id) {
				document.executor.release_built_nodes(&mut self.pool);
			}
			self.release_store(id);
			if let Some(environment) = environment {
				self.release_store(environment);
			}
		}
	}
}

fn lowered_paths<'a>(compiled: &'a CompiledGraph, document: DocumentId) -> Vec<(&'a LoweredProto, TypedPath)> {
	let document_protos = compiled.lowered_protos.iter().filter(|proto| proto.document == document);
	document_protos
		.filter_map(|proto| Some((proto, typed_path(&compiled.visible_path(proto.instance, Some(proto.node))?))))
		.collect()
}

fn reported_types(compiled: &CompiledGraph, lowered: &[(&LoweredProto, TypedPath)], registry: &RuntimeRegistry, writer: &str) -> FxHashMap<TypedPath, NodeTypes> {
	let types = &registry.types;
	let context = types.runtime_type(registry.description.context);
	let evaluated = |ty| Type::Fn(Box::new(context.clone()), Box::new(types.runtime_type(ty)));

	let mut reported = FxHashMap::default();
	let reported_protos = lowered.iter().filter(|(proto, _)| compiled.identifier(proto.identifier) != writer);
	for (proto, path) in reported_protos {
		reported.entry(path.clone()).or_insert_with(|| NodeTypes {
			inputs: std::iter::once(context.clone()).chain(proto.inputs.iter().map(|&input| evaluated(input))).collect(),
			output: types.runtime_type(proto.output),
		});
	}
	reported
}

fn record_types(document: &mut OpenDocument, reported: FxHashMap<TypedPath, NodeTypes>, removed: Vec<TypedPath>, type_changes: &mut FxHashMap<TypedPath, Option<NodeTypes>>) {
	for path in removed {
		if document.types.remove(&path).is_some() {
			type_changes.insert(path, None);
		}
	}

	for (path, types) in reported {
		if document.types.get(&path) != Some(&types) {
			type_changes.insert(path.clone(), Some(types.clone()));
			document.types.insert(path, types);
		}
	}
}

fn located_error(error: &CompileError, compiled: &CompiledGraph, snapshot: &WorkspaceSnapshot) -> LocatedError {
	let document = snapshot.document(error.document);
	let path = compiled.visible_path(error.instance, error.reading_node).unwrap_or_default();
	let identifier = error.reading_node.and_then(|node| document?.proto_identifier(error.network, node)).map(str::to_string);

	LocatedError { path, identifier, kind: error.kind }
}

fn prune_candidates(document: &mut OpenDocument, cache: &CompileCache, snapshot: &WorkspaceSnapshot, root: DocumentId, id: DocumentId) -> Vec<TypedPath> {
	match document.executor.removed_nodes() {
		RemovedNodes::Nodes(nodes) => nodes.iter().filter_map(|node| document.paths_by_node.remove(node)).flatten().collect(),
		RemovedNodes::All => {
			let visible_path = |proto: &ProtoInstance| Some(typed_path(&cache.visible_path(proto.instance, Some(proto.node))?));
			document.paths_by_node = cache
				.proto_instances(snapshot, root, id)
				.into_iter()
				.map(|(node, protos)| (node, protos.iter().filter_map(visible_path).collect()))
				.collect();
			document.types.keys().cloned().collect()
		}
	}
}

fn remember_paths(paths_by_node: &mut FxHashMap<IrNodeId, Vec<TypedPath>>, lowered: Vec<(IrNodeId, TypedPath)>) {
	for (node, path) in lowered {
		let paths = paths_by_node.entry(node).or_default();
		if !paths.contains(&path) {
			paths.push(path);
		}
	}
}

fn typed_path(path: &[NodeId]) -> TypedPath {
	path.iter().map(|node| DocumentNodeId(node.0)).collect()
}

fn compiler_path(path: &[DocumentNodeId]) -> Vec<NodeId> {
	path.iter().map(|node| NodeId(node.0)).collect()
}
