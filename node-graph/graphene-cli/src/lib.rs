//! Opens, compiles, and renders Graphite documents without the editor. Documents open through `document-loader`, so every binary
//! built on it reads documents the way the current build writes them.

pub mod dump;
pub mod export;

use document_format::GsdV1;
use document_loader::{DocumentOrigin, LoadedDocument};
use graph_craft::application_io::{PlatformApplicationIo, PlatformEditorApi};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NetworkLocation, NodeId, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::proto::ProtoNetwork;
use graph_executor::{GraphExecutor, GraphHandle, GraphRuntimeExecutor, HostValues, LegacyGraphExecutor, Wrapping};
use graphene_std::application_io::ApplicationIo;
use graphene_std::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use graphene_std::variable_types::ResolvedVariables;
use graphene_std::{Context, Poll};
use interpreted_executor::layer_paths::write_layer_paths;
use interpreted_executor::util::wrap_network_with_render_node_in_scope;
use preprocessor::LegacyPreprocessorEnvironment;
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A document as the CLI loads it: the runtime network, plus the `.gsd` it came from, if any.
pub struct OpenedDocument {
	pub gsd: Option<GsdV1>,
	pub network: NodeNetwork,
	/// The path of every layer in `network`.
	pub layers: Vec<Vec<NodeId>>,
	/// What `dump` shows for each node and network, when asked for.
	pub names: Option<HashMap<Vec<NodeId>, String>>,
}

/// Open `path` with [`document_loader::open_document`]. `with_names` also collects its display names.
pub async fn open_document(path: &Path, with_names: bool) -> Result<OpenedDocument, Box<dyn Error>> {
	let LoadedDocument { network, layers, origin } = document_loader::open_document(path).await?;

	let (gsd, names) = match origin {
		DocumentOrigin::Legacy(document_string) => (None, with_names.then(|| dump::legacy_names(&document_string))),
		DocumentOrigin::Gsd { gsd, nodes, networks } => {
			let names = with_names.then(|| {
				let references: HashMap<_, _> = networks.into_iter().filter_map(|network| Some((network.network, network.reference?))).collect();
				let display_names: HashMap<_, _> = nodes.into_iter().filter_map(|node| Some(((node.network, node.local_id), node.display_name?))).collect();
				instance_names(&network, &references, &display_names)
			});
			(Some(*gsd), names)
		}
	};
	Ok(OpenedDocument { gsd, network, layers, names })
}

/// The name of each node, keyed by the path the dump visits it at.
/// This is its display name, or else the reference of the network it implements.
fn instance_names(network: &NodeNetwork, references: &HashMap<NetworkLocation, String>, display_names: &HashMap<(NetworkLocation, NodeId), String>) -> HashMap<Vec<NodeId>, String> {
	network
		.recursive_nodes()
		.filter_map(|(id, _, path)| {
			let containing = network.locate(&path)?;
			let node_path = [path.as_slice(), &[*id]].concat();
			let implemented = network.locate(&node_path);

			let display_name = display_names.get(&(containing, *id)).filter(|name| !name.is_empty());
			let reference = implemented.and_then(|location| references.get(&location)).filter(|name| !name.is_empty());
			Some((node_path, display_name.or(reference)?.clone()))
		})
		.collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphCompiler {
	/// The preprocessor, the proto network compiler and the interpreted executor.
	#[default]
	Legacy,
	/// The incremental compiler and its executor.
	New,
}

impl GraphCompiler {
	#[must_use]
	pub fn executor(self) -> Box<dyn GraphExecutor> {
		match self {
			GraphCompiler::Legacy => Box::new(LegacyGraphExecutor::default()),
			GraphCompiler::New => Box::new(GraphRuntimeExecutor::default()),
		}
	}
}

#[derive(Clone, Copy)]
pub struct GraphOutput<'a> {
	pub executor: &'a dyn GraphExecutor,
	pub graph: &'a GraphHandle,
}

impl GraphOutput<'_> {
	pub fn execute(&self, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		self.executor.execute(self.graph, context)
	}
}

/// A document compiled against a GPU context, ready to turn into a [`Renderer`].
pub struct CompiledDocument {
	executor: Box<dyn GraphExecutor>,
	graph: GraphHandle,
	application_io: Arc<PlatformApplicationIo>,
	runtime: AsyncRuntime,
	spawner: Arc<TokioSpawner>,
}

pub async fn editor_api(gsd: Option<&GsdV1>) -> (Arc<PlatformApplicationIo>, Arc<PlatformEditorApi>) {
	log::info!("Creating GPU context");
	let mut application_io = PlatformApplicationIo::new().await;
	if let Some(gsd) = gsd {
		application_io.inject_resource_proxy(Box::new(gsd.resource_proxy()));
	}
	let application_io = Arc::new(application_io);
	if let Some(executor) = application_io.gpu_executor() {
		let info = executor.context().adapter.get_info();
		log::info!("Rendering on {} ({:?}, {:?}, driver {})", info.name, info.backend, info.device_type, info.driver);
	}

	let editor_api = Arc::new(PlatformEditorApi {
		application_io: Some(application_io.clone()),
	});
	(application_io, editor_api)
}

/// Compile `network`, writing the path of each of its `layers` onto what that layer renders.
pub fn compile_graph(mut network: NodeNetwork, layers: &[Vec<NodeId>], editor_api: Arc<PlatformEditorApi>, gsd: Option<&GsdV1>, runtime: RuntimeHandle) -> Result<ProtoNetwork, Box<dyn Error>> {
	write_layer_paths(&mut network, layers);
	let mut network = wrap_network_with_render_node_in_scope(network, editor_api, runtime, ResolvedVariables::default());

	let preprocessor = preprocessor::Preprocessor::new();
	let preprocessed = match gsd {
		Some(gsd) => preprocessor.preprocess(
			&mut network,
			&LegacyPreprocessorEnvironment {
				resolve_resource: &|resource_id| gsd.registry().resources.get(&resource_id).and_then(|resource| resource.hash),
				resolve_variable: &|variable_id| gsd.registry().variables.get(&document_graph_storage::VariableId(variable_id.0)).and_then(|entry| entry.tagged_value()),
			},
		),
		None => preprocessor.preprocess(&mut network, &LegacyPreprocessorEnvironment::default()),
	};
	preprocessed.map_err(|error| format!("Failed to expand network: {error:?}"))?;

	let compiled_network = Compiler {}.compile_single(network)?;
	for warning in &compiled_network.warnings {
		eprintln!("{warning:?}");
	}
	Ok(compiled_network.network)
}

pub async fn compile_proto_network(document: OpenedDocument) -> Result<ProtoNetwork, Box<dyn Error>> {
	let (_, editor_api) = editor_api(document.gsd.as_ref()).await;
	let runtime = AsyncRuntime::new(Arc::new(TokioSpawner::default()));
	compile_graph(document.network, &document.layers, editor_api, document.gsd.as_ref(), runtime.handle())
}

pub fn compile_into(
	executor: &mut dyn GraphExecutor,
	graph: &GraphHandle,
	mut network: NodeNetwork,
	layers: &[Vec<NodeId>],
	gsd: Option<&GsdV1>,
	editor_api: Arc<PlatformEditorApi>,
	runtime: RuntimeHandle,
) -> Result<(), Box<dyn Error>> {
	write_layer_paths(&mut network, layers);
	let resources = gsd
		.into_iter()
		.flat_map(|gsd| gsd.registry().resources.iter().filter_map(|(&id, resource)| Some((id, resource.hash?))))
		.collect();

	let variables = gsd.and_then(|gsd| gsd.registry().to_variable_values().ok()).map_or_default(|variables| variables.raw_values());

	let host = HostValues {
		editor_api,
		runtime,
		resources,
		variables,
	};
	let warnings = executor.compile(graph, network, &host)?;
	for warning in &warnings {
		eprintln!("{warning:?}");
	}
	Ok(())
}

pub async fn compile_document(document: OpenedDocument, compiler: GraphCompiler) -> Result<CompiledDocument, Box<dyn Error>> {
	let (application_io, editor_api) = editor_api(document.gsd.as_ref()).await;
	let spawner = Arc::new(TokioSpawner::default());
	let runtime = AsyncRuntime::new(spawner.clone());

	let mut executor = compiler.executor();
	let graph = executor.register_graph(Wrapping::Render);
	compile_into(executor.as_mut(), &graph, document.network, &document.layers, document.gsd.as_ref(), editor_api, runtime.handle())?;

	Ok(CompiledDocument {
		executor,
		graph,
		application_io,
		runtime,
		spawner,
	})
}

impl CompiledDocument {
	pub fn into_renderer(self) -> Result<Renderer, Box<dyn Error>> {
		self.runtime.update_sources(&self.executor.sources());

		let device = self.application_io.gpu_executor().ok_or("No GPU executor is available")?.context().device.clone();
		let polling = Arc::new(AtomicBool::new(true));
		let still_polling = polling.clone();
		std::thread::spawn(move || {
			while still_polling.load(Ordering::Relaxed) {
				std::thread::sleep(std::time::Duration::from_nanos(10));
				if let Err(error) = device.poll(wgpu::PollType::Poll) {
					log::error!("Polling the GPU device failed: {error}");
				}
			}
		});

		Ok(Renderer {
			executor: self.executor,
			graph: self.graph,
			application_io: self.application_io,
			runtime: self.runtime,
			spawner: self.spawner,
			polling,
		})
	}
}

/// Executes a compiled document, polling its GPU device until dropped.
pub struct Renderer {
	executor: Box<dyn GraphExecutor>,
	graph: GraphHandle,
	pub runtime: AsyncRuntime,
	pub spawner: Arc<TokioSpawner>,
	application_io: Arc<PlatformApplicationIo>,
	polling: Arc<AtomicBool>,
}

impl Renderer {
	pub fn wgpu_executor(&self) -> &wgpu_executor::WgpuExecutor {
		self.application_io.gpu_executor().expect("a renderer is only built with a GPU executor")
	}

	#[must_use]
	pub fn output(&self) -> GraphOutput<'_> {
		GraphOutput {
			executor: self.executor.as_ref(),
			graph: &self.graph,
		}
	}

	/// Fit `settings` to the artwork, unless they give a size.
	pub async fn frame(&self, settings: export::ExportSettings) -> Result<export::ExportSettings, Box<dyn Error>> {
		settings.framed(self.output(), &self.runtime, &self.spawner).await
	}

	/// Render one frame at `animation_time`.
	pub async fn render(&self, settings: export::ExportSettings, animation_time: std::time::Duration) -> Result<export::RenderedFrame, Box<dyn Error>> {
		export::render_frame(self.output(), self.wgpu_executor(), settings, animation_time, &self.runtime, &self.spawner).await
	}
}

impl Drop for Renderer {
	fn drop(&mut self) {
		self.polling.store(false, Ordering::Relaxed);
	}
}

/// Runs the tasks nodes spawn on tokio, so an export can wait for them to settle.
#[derive(Default)]
pub struct TokioSpawner(Mutex<Vec<tokio::task::JoinHandle<()>>>);

impl Spawn for TokioSpawner {
	fn spawn(&self, task: Task) {
		self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(tokio::spawn(task));
	}
}

impl TokioSpawner {
	/// Wait for every spawned task. Returns whether there were any.
	pub(crate) async fn join(&self) -> bool {
		let tasks = std::mem::take(&mut *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
		let pending = !tasks.is_empty();
		for task in tasks {
			let _ = task.await;
		}
		pending
	}
}
