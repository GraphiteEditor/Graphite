use crate::{BuildError, ExecutionError, Executor, InstanceKey, InstancePool, RuntimeRegistry, add_render_environment, registry_import_rules};
use core_types::registry::Any;
use core_types::runtime::RuntimeHandle;
use core_types::{Context, ContextFeatures, Poll, SourceId, Type};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId as DocumentNodeId, NodeInput, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graphene_compiler::compile::{CompileCache, CompileError, CompileErrorKind, CompiledGraph, compile};
use graphene_compiler::ids::{DocumentId, Link, NetworkLocation, NodeId};
use graphene_compiler::ir::IrNodeId;
use graphene_compiler::sink::{GraphSink, SinkError};
use graphene_compiler_adapter::{ImportRules, ImportedDocument, Overlay, context_features, value_injection};
use graphene_workspace::{Workspace, WorkspaceSnapshot};
use interpreted_executor::dynamic_executor::{NodeTypes, ResolvedDocumentNodeTypesDelta};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, Weak};

const HOST: DocumentId = DocumentId(0);

#[derive(Clone)]
pub struct HostValues {
	pub editor_api: Arc<PlatformEditorApi>,
	pub runtime: RuntimeHandle,
	pub resources: ResourceTable,
}

impl HostValues {
	fn same_as(&self, other: &Self) -> bool {
		Arc::ptr_eq(&self.editor_api, &other.editor_api) && self.runtime == other.runtime && self.resources == other.resources
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Environment {
	Render,
	Raw,
}

#[derive(Clone, Debug)]
pub struct DocumentHandle(Arc<DocumentId>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocatedError {
	pub path: Vec<NodeId>,
	pub identifier: Option<String>,
	pub kind: CompileErrorKind,
}

#[derive(Debug)]
pub enum ApplyError {
	/// The document was never imported, or was edited through its sink since, so there is no network the deltas follow on from.
	NotImported,
	/// Importing the document again after a delta failed to apply also failed.
	Reimport(SinkError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
	Compile(Vec<LocatedError>),
	Build(BuildError),
	NoOutput,
}

type TypedPath = Box<[DocumentNodeId]>;

struct OpenDocument {
	handle: Weak<DocumentId>,
	environment: Option<DocumentId>,
	changed: bool,
	/// Whether nodes may have left the document since its types were last recorded.
	nodes_may_be_gone: bool,
	/// The network last imported along with the deltas applied since, which is `None` once the store was edited some other way.
	imported: Option<ImportedDocument>,
	/// The overlay the document is compiled with, kept for when it is imported again.
	overlay: Overlay,
	executor: Executor,
	output: Result<IrNodeId, UpdateError>,
	warnings: Vec<LocatedError>,
	types: FxHashMap<TypedPath, NodeTypes>,
}

pub struct GraphRuntime {
	registry: RuntimeRegistry,
	rules: ImportRules,
	pool: InstancePool,
	workspace: Workspace,
	cache: CompileCache,
	documents: FxHashMap<DocumentId, OpenDocument>,
	next_document: u64,
	host: Option<HostValues>,
	type_changes: FxHashMap<TypedPath, Option<NodeTypes>>,
}

impl GraphRuntime {
	pub fn new(host: HostValues) -> Result<Self, SinkError> {
		let registry = RuntimeRegistry::new();
		let mut runtime = Self {
			cache: CompileCache::new(&registry.description),
			registry,
			rules: registry_import_rules(),
			pool: InstancePool::default(),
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

	pub fn set_host_values(&mut self, host: HostValues) -> Result<(), SinkError> {
		if self.host.as_ref().is_some_and(|current| current.same_as(&host)) {
			return Ok(());
		}
		self.host = Some(host.clone());

		let values = [
			("editor-api", TaggedValue::EditorApi(host.editor_api)),
			("runtime", TaggedValue::Runtime(host.runtime)),
			("resources", TaggedValue::ResourceTable(host.resources)),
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

	pub fn add_document(&mut self, environment: Environment) -> Result<DocumentHandle, SinkError> {
		let document = self.allocate_document();
		let environment = match environment {
			Environment::Render => {
				let id = self.allocate_document();
				let linked = Link {
					document,
					network: NetworkLocation::Root,
				};
				let rules = &self.rules;
				self.workspace.edit_document(id, |sink| add_render_environment(sink, rules, linked))?;
				Some(id)
			}
			Environment::Raw => None,
		};

		let handle = DocumentHandle(Arc::new(document));
		let open = OpenDocument {
			handle: Arc::downgrade(&handle.0),
			environment,
			changed: true,
			nodes_may_be_gone: false,
			imported: None,
			overlay: Overlay::default(),
			executor: Executor::new(&self.registry),
			output: Err(UpdateError::NoOutput),
			warnings: Vec::new(),
			types: FxHashMap::default(),
		};
		self.documents.insert(document, open);
		Ok(handle)
	}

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

		let rules = &self.rules;
		let imported = self.workspace.edit_document(id, |sink| ImportedDocument::import(sink, rules, network.clone(), overlay))?;
		self.changed_structure(id, imported, true);
		Ok(())
	}

	/// Applies the deltas written to the document since it was imported, importing it again from the network they lead to if one fails to apply.
	pub fn apply_deltas(&mut self, document: &DocumentHandle, deltas: &[RuntimeDelta]) -> Result<(), ApplyError> {
		let id = *document.0;
		let Some(mut imported) = self.documents.get_mut(&id).and_then(|open| open.imported.take()) else {
			return Err(ApplyError::NotImported);
		};

		let rules = &self.rules;
		let mut failure = None;
		let mut nodes_may_be_gone = false;
		self.workspace.edit_document(id, |sink| {
			for (position, delta) in deltas.iter().enumerate() {
				nodes_may_be_gone |= may_remove_nodes(delta, imported.network());

				if let Err(error) = imported.apply(sink, rules, delta) {
					failure = Some((position, error));
					break;
				}
			}
		});

		// The failed delta still reached the network, which only lacks the ones after it
		if let Some((position, error)) = failure {
			log::warn!("Importing the document again since {:?} failed to apply: {error}", deltas[position]);
			let mut network = imported.into_network();
			for delta in &deltas[position + 1..] {
				delta.apply_to(&mut network);
			}
			return self.replace_document(document, &network).map_err(ApplyError::Reimport);
		}

		self.changed_structure(id, imported, nodes_may_be_gone);
		Ok(())
	}

	/// Replaces the document with `network` compiled with `overlay` from now on.
	pub fn replace_document_with_overlay(&mut self, document: &DocumentHandle, network: &NodeNetwork, overlay: Overlay) -> Result<(), SinkError> {
		if let Some(open) = self.documents.get_mut(&*document.0) {
			open.overlay = overlay;
		}
		self.replace_document(document, network)
	}

	/// The network the document was last imported from with the deltas applied since, unless it was edited through its sink.
	#[must_use]
	pub fn document_network(&self, document: &DocumentHandle) -> Option<&NodeNetwork> {
		self.documents.get(&*document.0)?.imported.as_ref().map(ImportedDocument::network)
	}

	/// Compiles the document with `overlay` from now on, restating only what it changes if the document was imported.
	pub fn set_overlay(&mut self, document: &DocumentHandle, overlay: Overlay) -> Result<(), ApplyError> {
		let id = *document.0;
		let Some(open) = self.documents.get_mut(&id) else { return Ok(()) };
		if open.overlay == overlay {
			return Ok(());
		}
		open.overlay = overlay.clone();
		let Some(mut imported) = open.imported.take() else { return Ok(()) };

		let rules = &self.rules;
		if let Err(error) = self.workspace.edit_document(id, |sink| imported.set_overlay(sink, rules, overlay)) {
			log::warn!("Importing the document again since its overlay failed to apply: {error}");
			return self.replace_document(document, &imported.into_network()).map_err(ApplyError::Reimport);
		}

		self.changed_structure(id, imported, true);
		Ok(())
	}

	/// Edits the document through its sink, after which deltas no longer apply to it until it is replaced.
	pub fn edit_document<Output>(&mut self, document: &DocumentHandle, edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		let id = *document.0;
		if let Some(open) = self.documents.get_mut(&id) {
			open.imported = None;
		}
		let rules = &self.rules;
		let output = self.workspace.edit_document(id, |sink| rules.apply(sink, edit));
		self.mark_changed(id);
		output
	}

	pub fn update(&mut self) {
		self.release_dropped_documents();

		let snapshot = self.workspace.refresh();
		for (&id, document) in self.documents.iter_mut().filter(|(_, document)| document.changed) {
			let compiled = compile(document.environment.unwrap_or(id), &snapshot, &mut self.cache);
			document.changed = false;
			let located = |errors: &[CompileError]| errors.iter().map(|error| located_error(error, &compiled, &snapshot)).collect();
			document.warnings = located(&compiled.warnings);
			let reported = reported_types(&compiled, id, &self.registry, &document.overlay.writer);

			document.output = if compiled.errors.is_empty() {
				document
					.executor
					.update(&compiled, &snapshot, &mut self.pool)
					.map_err(UpdateError::Build)
					.and_then(|()| compiled.exports.first().copied().flatten().ok_or(UpdateError::NoOutput))
			} else {
				Err(UpdateError::Compile(located(&compiled.errors)))
			};

			let alive = std::mem::take(&mut document.nodes_may_be_gone).then(|| proto_paths(&self.cache, &snapshot, document.environment.unwrap_or(id), id));
			record_types(document, reported, alive, &mut self.type_changes);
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
	pub fn key(&self, document: &DocumentHandle, node: IrNodeId) -> Option<InstanceKey> {
		self.open(document).ok()?.executor.key(node)
	}

	#[must_use]
	pub fn users(&self, key: InstanceKey) -> u32 {
		self.pool.users(key)
	}

	#[must_use]
	pub fn node_with_key(&self, document: &DocumentHandle, key: InstanceKey) -> Option<IrNodeId> {
		self.open(document).ok()?.executor.node_with_key(key)
	}

	#[must_use]
	pub fn inputs(&self, node: IrNodeId) -> &[IrNodeId] {
		self.cache.inputs(node)
	}

	#[must_use]
	pub fn proto_paths(&self, document: &DocumentHandle) -> FxHashMap<IrNodeId, Vec<Box<[NodeId]>>> {
		let Some((root, id)) = self.lookup_root(document) else { return FxHashMap::default() };
		self.cache.proto_paths(&self.workspace.refreshed(), root, id)
	}

	#[must_use]
	pub fn context_features(&self, node: IrNodeId) -> ContextFeatures {
		self.cache.context_dependencies(node).map(context_features).unwrap_or_default()
	}

	pub fn last_context(&self, document: &DocumentHandle, node: IrNodeId) -> Result<Option<Context<'static>>, ExecutionError> {
		self.open(document)?.executor.last_context(node)
	}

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

	fn allocate_document(&mut self) -> DocumentId {
		let id = DocumentId(self.next_document);
		self.next_document += 1;
		id
	}

	/// Marks the document as changed, keeping `imported` to apply later deltas to.
	fn changed_structure(&mut self, id: DocumentId, imported: ImportedDocument, nodes_may_be_gone: bool) {
		if let Some(document) = self.documents.get_mut(&id) {
			document.changed = true;
			document.nodes_may_be_gone |= nodes_may_be_gone;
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
				document.executor.release_instances(&mut self.pool);
			}
			self.release_store(id);
			if let Some(environment) = environment {
				self.release_store(environment);
			}
		}
	}
}

/// The types of the protos lowered for `document`, leaving out the overlay's `writer`, which reports at the path of the node it wraps.
fn reported_types(compiled: &CompiledGraph, document: DocumentId, registry: &RuntimeRegistry, writer: &str) -> FxHashMap<TypedPath, NodeTypes> {
	let types = &registry.types;
	let context = types.runtime_type(registry.description.context);
	let evaluated = |ty| Type::Fn(Box::new(context.clone()), Box::new(types.runtime_type(ty)));

	let mut reported = FxHashMap::default();
	let reported_protos = compiled
		.lowered_protos
		.iter()
		.filter(|proto| proto.document == document && compiled.identifier(proto.identifier) != writer);
	for proto in reported_protos {
		let path: TypedPath = proto.path.iter().map(|node| DocumentNodeId(node.0)).collect();
		reported.entry(path).or_insert_with(|| NodeTypes {
			inputs: std::iter::once(context.clone()).chain(proto.inputs.iter().map(|&input| evaluated(input))).collect(),
			output: types.runtime_type(proto.output),
		});
	}
	reported
}

/// Records the types `reported` for the protos lowered this compile, dropping those of the protos outside `alive` when it is given.
/// A compile lowers only what changed, so whether a proto is gone is read from every proto still in the document instead.
fn record_types(document: &mut OpenDocument, reported: FxHashMap<TypedPath, NodeTypes>, alive: Option<FxHashSet<TypedPath>>, type_changes: &mut FxHashMap<TypedPath, Option<NodeTypes>>) {
	if let Some(alive) = alive {
		let removed: Vec<TypedPath> = document.types.keys().filter(|path| !alive.contains(*path)).cloned().collect();
		for path in removed {
			document.types.remove(&path);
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
	let mut path = compiled.instance_path(error.instance).unwrap_or_default();
	if !document.is_some_and(|document| document.collapses_paths(error.network)) {
		path.extend(error.reading_node);
	}
	let identifier = error.reading_node.and_then(|node| document?.proto_identifier(error.network, node)).map(str::to_string);

	LocatedError { path, identifier, kind: error.kind }
}

/// Whether `delta` can take proto nodes out of `document`, the network before it applies.
/// Only a value replacing a value leaves every node connected as it was.
fn may_remove_nodes(delta: &RuntimeDelta, document: &NodeNetwork) -> bool {
	match delta {
		RuntimeDelta::AddNetwork { .. } | RuntimeDelta::AddNode { .. } | RuntimeDelta::SetCallArgument { .. } => false,
		RuntimeDelta::SetInput { network, node_id, input_index, input } => {
			let previous = document.located_network(*network).and_then(|network| network.nodes.get(node_id)?.inputs.get(*input_index));
			!(matches!(input, NodeInput::Value { .. }) && matches!(previous, Some(NodeInput::Value { .. })))
		}
		_ => true,
	}
}

/// The paths of every proto node of the document `id` compiled within the document `root`.
fn proto_paths(cache: &CompileCache, snapshot: &WorkspaceSnapshot, root: DocumentId, id: DocumentId) -> FxHashSet<TypedPath> {
	let paths = cache.proto_paths(snapshot, root, id).into_values().flatten();
	paths.map(|path| path.iter().map(|node| DocumentNodeId(node.0)).collect()).collect()
}
