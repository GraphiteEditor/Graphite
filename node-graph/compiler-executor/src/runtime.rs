use crate::{BuildError, ExecutionError, Executor, InstanceKey, RuntimeRegistry, add_render_environment, registry_import_rules};
use core_types::registry::Any;
use core_types::runtime::RuntimeHandle;
use core_types::{Context, ContextFeatures, Poll, SourceId};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId as DocumentNodeId, NodeNetwork};
use graphene_compiler::compile::{CompileCache, CompileError, CompileErrorKind, CompiledGraph, compile};
use graphene_compiler::ids::{DocumentId, Link, NetworkLocation, NodeId};
use graphene_compiler::ir::IrNodeId;
use graphene_compiler::sink::{GraphSink, SinkError};
use graphene_compiler_adapter::{Annotating, Expanding, RegistryAnnotation, RegistryExpansion, RuntimeTypes, context_features, import_document, value_injection};
use graphene_workspace::{Workspace, WorkspaceSnapshot};
use interpreted_executor::dynamic_executor::{NodeTypes, ResolvedDocumentNodeTypesDelta};
use rustc_hash::FxHashMap;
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
	replaced: bool,
	executor: Executor,
	output: Result<IrNodeId, UpdateError>,
	warnings: Vec<LocatedError>,
	types: FxHashMap<TypedPath, NodeTypes>,
}

pub struct GraphRuntime {
	registry: RuntimeRegistry,
	expansion: RegistryExpansion,
	annotation: RegistryAnnotation,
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
		let (expansion, annotation) = registry_import_rules();
		let mut runtime = Self {
			cache: CompileCache::new(&registry.description),
			registry,
			expansion,
			annotation,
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
				let (expansion, annotation) = (&self.expansion, &self.annotation);
				self.workspace.edit_document(id, |sink| add_render_environment(sink, expansion, annotation, linked))?;
				Some(id)
			}
			Environment::Raw => None,
		};

		let handle = DocumentHandle(Arc::new(document));
		let open = OpenDocument {
			handle: Arc::downgrade(&handle.0),
			environment,
			changed: true,
			replaced: false,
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

		let (expansion, annotation) = (&self.expansion, &self.annotation);
		self.workspace.edit_document(id, |sink| import_document(sink, expansion, annotation, network))?;
		self.mark_changed(id);
		if let Some(open) = self.documents.get_mut(&id) {
			open.replaced = true;
		}
		Ok(())
	}

	pub fn edit_document<Output>(&mut self, document: &DocumentHandle, edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		let id = *document.0;
		let (expansion, annotation) = (&self.expansion, &self.annotation);
		let output = self.workspace.edit_document(id, |sink| {
			let mut annotating = Annotating::new(sink, annotation);
			edit(&mut Expanding::new(&mut annotating, expansion))
		});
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
			record_types(document, reported_types(&compiled, id, &self.registry.types), &mut self.type_changes);

			document.output = if compiled.errors.is_empty() {
				document
					.executor
					.rebuild(&compiled, &snapshot)
					.map_err(UpdateError::Build)
					.and_then(|()| compiled.exports.first().copied().flatten().ok_or(UpdateError::NoOutput))
			} else {
				Err(UpdateError::Compile(located(&compiled.errors)))
			};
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
			self.documents.remove(&id);
			self.release_store(id);
			if let Some(environment) = environment {
				self.release_store(environment);
			}
		}
	}
}

fn reported_types(compiled: &CompiledGraph, document: DocumentId, types: &RuntimeTypes) -> FxHashMap<TypedPath, NodeTypes> {
	let mut reported = FxHashMap::default();
	for proto in compiled.lowered_protos.iter().filter(|proto| proto.document == document) {
		let path: TypedPath = proto.path.iter().map(|node| DocumentNodeId(node.0)).collect();
		reported.entry(path).or_insert_with(|| {
			let inputs = std::iter::once(proto.call_argument).chain(proto.inputs.iter().copied());
			NodeTypes {
				inputs: inputs.map(|ty| types.runtime_type(compiled, ty)).collect(),
				output: types.runtime_type(compiled, proto.output),
			}
		});
	}
	reported
}

fn record_types(document: &mut OpenDocument, reported: FxHashMap<TypedPath, NodeTypes>, type_changes: &mut FxHashMap<TypedPath, Option<NodeTypes>>) {
	if std::mem::take(&mut document.replaced) {
		let removed: Vec<TypedPath> = document.types.keys().filter(|path| !reported.contains_key(*path)).cloned().collect();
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
