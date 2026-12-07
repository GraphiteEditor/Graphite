//! Opens, compiles, and renders Graphite documents without the editor. Documents open through `document-loader`, so every binary
//! built on it reads documents the way the current build writes them.

pub mod dump;
pub mod export;

use document_format::GddV1;
use document_loader::{DocumentOrigin, LoadedDocument};
use graph_craft::application_io::{PlatformApplicationIo, PlatformEditorApi};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NetworkLocation, NodeId, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::proto::ProtoNetwork;
use graphene_compiler_executor::{DocumentHandle, Environment, GraphRuntime, HostValues};
use graphene_std::application_io::ApplicationIo;
use graphene_std::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use graphene_std::{Context, Poll, SourceId};
use interpreted_executor::dynamic_executor::{DynamicExecutor, OutputHandle};
use interpreted_executor::layer_paths::write_layer_paths;
use interpreted_executor::util::wrap_network_with_render_node_in_scope;
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A document as the CLI loads it: the runtime network, plus the `.gdd` it came from, if any.
pub struct OpenedDocument {
	pub gdd: Option<GddV1>,
	pub network: NodeNetwork,
	/// The path of every layer in `network`.
	pub layers: Vec<Vec<NodeId>>,
	/// What `dump` shows for each node and network, when asked for.
	pub names: Option<HashMap<Vec<NodeId>, String>>,
}

/// Open `path` with [`document_loader::open_document`]. `with_names` also collects its display names.
pub async fn open_document(path: &Path, with_names: bool) -> Result<OpenedDocument, Box<dyn Error>> {
	let LoadedDocument { network, layers, origin } = document_loader::open_document(path).await?;

	let (gdd, names) = match origin {
		DocumentOrigin::Legacy(document_string) => (None, with_names.then(|| dump::legacy_names(&document_string))),
		DocumentOrigin::Gdd { gdd, nodes, networks } => {
			let names = with_names.then(|| {
				let references: HashMap<_, _> = networks.into_iter().filter_map(|network| Some((network.network, network.reference?))).collect();
				let display_names: HashMap<_, _> = nodes.into_iter().filter_map(|node| Some(((node.network, node.local_id), node.display_name?))).collect();
				instance_names(&network, &references, &display_names)
			});
			(Some(*gdd), names)
		}
	};
	Ok(OpenedDocument { gdd, network, layers, names })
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

/// The compiler that turns a document into a runnable graph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum GraphCompiler {
	/// The preprocessor, the proto network compiler and the interpreted executor.
	#[default]
	Legacy,
	/// The incremental compiler and its executor.
	New,
}

/// A runnable graph that renders a document for a context.
pub trait GraphOutput {
	fn execute(&self, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>>;
	/// The async sources whose finished tasks should invalidate the caches reading them.
	fn sources(&self) -> Vec<SourceId>;
}

pub struct InterpretedOutput {
	executor: DynamicExecutor,
	output: OutputHandle,
}

impl InterpretedOutput {
	#[must_use]
	pub fn new(executor: DynamicExecutor, output: OutputHandle) -> Self {
		Self { executor, output }
	}
}

impl GraphOutput for InterpretedOutput {
	fn execute(&self, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		self.executor.execute(&self.output, context)
	}

	fn sources(&self) -> Vec<SourceId> {
		self.executor.sources().copied().collect()
	}
}

pub struct GraphRuntimeOutput {
	graph: GraphRuntime,
	document: DocumentHandle,
}

impl GraphOutput for GraphRuntimeOutput {
	fn execute(&self, context: Context<'static>) -> Result<Poll<TaggedValue>, Box<dyn Error>> {
		self.graph.execute(&self.document, &context).map_err(|error| format!("{error:?}").into())
	}

	fn sources(&self) -> Vec<SourceId> {
		self.graph.sources().copied().collect()
	}
}

/// A document compiled by one of the [`GraphCompiler`]s.
pub enum CompiledNetwork {
	Proto(ProtoNetwork),
	GraphRuntime(Box<GraphRuntimeOutput>),
}

/// A document compiled against a GPU context, ready to turn into a [`Renderer`].
pub struct CompiledDocument {
	pub network: CompiledNetwork,
	application_io: Arc<PlatformApplicationIo>,
	runtime: AsyncRuntime,
	spawner: Arc<TokioSpawner>,
}

pub async fn editor_api(gdd: Option<&GddV1>) -> (Arc<PlatformApplicationIo>, Arc<PlatformEditorApi>) {
	log::info!("Creating GPU context");
	let mut application_io = PlatformApplicationIo::new().await;
	if let Some(gdd) = gdd {
		application_io.inject_resource_proxy(Box::new(gdd.resource_proxy()));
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
pub fn compile_graph(mut network: NodeNetwork, layers: &[Vec<NodeId>], editor_api: Arc<PlatformEditorApi>, gdd: Option<&GddV1>, runtime: RuntimeHandle) -> Result<ProtoNetwork, Box<dyn Error>> {
	write_layer_paths(&mut network, layers);
	let mut network = wrap_network_with_render_node_in_scope(network, editor_api, runtime);

	let preprocessor = preprocessor::Preprocessor::new();
	let preprocessed = match gdd {
		Some(gdd) => preprocessor.preprocess(&mut network, &|resource_id| gdd.registry().resources.get(&resource_id).and_then(|resource| resource.hash)),
		None => preprocessor.preprocess(&mut network, &|_| None),
	};
	preprocessed.map_err(|error| format!("Failed to expand network: {error:?}"))?;

	let compiled_network = Compiler {}.compile_single(network)?;
	for warning in &compiled_network.warnings {
		eprintln!("{warning:?}");
	}
	Ok(compiled_network.network)
}

/// Compile `network` with the new compiler inside a render environment, writing the path of each of its `layers` onto what that layer renders.
pub fn compile_graph_with_graph_runtime(
	mut network: NodeNetwork,
	layers: &[Vec<NodeId>],
	editor_api: Arc<PlatformEditorApi>,
	gdd: Option<&GddV1>,
	runtime: RuntimeHandle,
) -> Result<GraphRuntimeOutput, Box<dyn Error>> {
	write_layer_paths(&mut network, layers);
	let resources = gdd
		.into_iter()
		.flat_map(|gdd| gdd.registry().resources.iter().filter_map(|(&id, resource)| Some((id, resource.hash?))))
		.collect();

	let mut graph = GraphRuntime::new(HostValues { editor_api, runtime, resources })?;
	let document = graph.add_document(Environment::Render)?;
	graph.replace_document(&document, &network)?;
	graph.update();

	for warning in graph.warnings(&document) {
		eprintln!("{warning:?}");
	}
	if let Some(Err(error)) = graph.status(&document) {
		return Err(format!("{error:?}").into());
	}
	Ok(GraphRuntimeOutput { graph, document })
}

pub async fn compile_document(document: OpenedDocument, compiler: GraphCompiler) -> Result<CompiledDocument, Box<dyn Error>> {
	let (application_io, editor_api) = editor_api(document.gdd.as_ref()).await;
	let spawner = Arc::new(TokioSpawner::default());
	let runtime = AsyncRuntime::new(spawner.clone());
	let (network, layers, gdd) = (document.network, &document.layers, document.gdd.as_ref());
	let network = match compiler {
		GraphCompiler::Legacy => CompiledNetwork::Proto(compile_graph(network, layers, editor_api, gdd, runtime.handle())?),
		GraphCompiler::New => CompiledNetwork::GraphRuntime(Box::new(compile_graph_with_graph_runtime(network, layers, editor_api, gdd, runtime.handle())?)),
	};

	Ok(CompiledDocument {
		network,
		application_io,
		runtime,
		spawner,
	})
}

impl CompiledDocument {
	pub fn into_renderer(self) -> Result<Renderer, Box<dyn Error>> {
		let graph: Box<dyn GraphOutput> = match self.network {
			CompiledNetwork::Proto(proto_network) => {
				let mut executor = DynamicExecutor::default();
				let output = executor.insert(proto_network).map_err(|errors| {
					let messages: Vec<String> = errors.iter().map(|error| format!("{error:?}")).collect();
					messages.join("\n")
				})?;
				Box::new(InterpretedOutput { executor, output })
			}
			CompiledNetwork::GraphRuntime(output) => output,
		};
		self.runtime.update_sources(&graph.sources());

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
			graph,
			application_io: self.application_io,
			runtime: self.runtime,
			spawner: self.spawner,
			polling,
		})
	}
}

/// Executes a compiled document, polling its GPU device until dropped.
pub struct Renderer {
	pub graph: Box<dyn GraphOutput>,
	pub runtime: AsyncRuntime,
	pub spawner: Arc<TokioSpawner>,
	application_io: Arc<PlatformApplicationIo>,
	polling: Arc<AtomicBool>,
}

impl Renderer {
	pub fn wgpu_executor(&self) -> &wgpu_executor::WgpuExecutor {
		self.application_io.gpu_executor().expect("a renderer is only built with a GPU executor")
	}

	/// Fit `settings` to the artwork, unless they give a size.
	pub async fn frame(&self, settings: export::ExportSettings) -> Result<export::ExportSettings, Box<dyn Error>> {
		settings.framed(self.graph.as_ref(), &self.runtime, &self.spawner).await
	}

	/// Render one frame at `animation_time`.
	pub async fn render(&self, settings: export::ExportSettings, animation_time: std::time::Duration) -> Result<export::RenderedFrame, Box<dyn Error>> {
		export::render_frame(self.graph.as_ref(), self.wgpu_executor(), settings, animation_time, &self.runtime, &self.spawner).await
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
