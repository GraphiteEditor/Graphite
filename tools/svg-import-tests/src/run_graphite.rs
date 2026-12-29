//! Since the SVG imports happen in the editor currently, it is necessary to construct a whole editor instance.
//!
//! In future it is likely desirable to put imports in a new crate since the editor library's API isn't very easy to use.

use crate::images::Pixmap;
use glam::DAffine2;
use graph_craft::application_io::resource::{HashMapResourceStorage, ResourceTable};
use graph_craft::application_io::{ApplicationIo, PlatformApplicationIo};
use graph_craft::document::NodeInput;
use graph_craft::document::value::{RenderOutput, RenderOutputType, TaggedValue};
use graph_craft::{graphene_compiler::CompileError, proto::GraphErrors};
use graph_executor::HostValues;
use graphene_std::application_io::{ExportFormat, RenderConfig};
use graphene_std::core_types::runtime::AsyncRuntime;
use graphene_std::ops::ConvertAsync;
use graphene_std::platform_application_io::PlatformEditorApi;
use graphene_std::raster_types::Brushwork;
use graphene_std::transform::Footprint;
use graphite_editor::application::{Editor, Environment, Host, Platform};
use graphite_editor::builder::{Builder, EditorBuilder, RuntimeBuilder};
use graphite_editor::document_store::MemoryStore;
use graphite_editor::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use graphite_editor::messages::portfolio::document::utility_types::network_interface::InputConnector;
use graphite_editor::messages::portfolio::document_locks::MemoryLockManager;
use graphite_editor::messages::portfolio::ingest::utility_types::{IngestAction, TransferData};
use graphite_editor::messages::prelude::*;
use graphite_editor::node_graph_executor::NodeRuntime;
use graphite_editor::task::{Spawn, Task};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

#[derive(Debug, thiserror::Error)]
pub enum RunGraphiteError {
	#[error("no document")]
	NoDocument,
	#[error("no top level layer")]
	NoTopLevelLayers,
	#[error("multiple top lavel layers")]
	MultipleTopLevelLayers,
	#[error("no artboard")]
	NoArtboard,
	#[error("artboard has no bounding box")]
	NoBoundingBox,
	#[error("could not type check graph: {0:?}")]
	GraphErrors(GraphErrors),
	#[error("could not compile graph: {0}")]
	CompileError(CompileError),
	#[error("runtime error: {0}")]
	RuntimeError(Box<dyn std::error::Error>),
	#[error("node error: {0}")]
	NodeError(graphene_std::NodeError),
	#[error("graph was not finished running: {0:?}")]
	NotEval(graphene_std::Poll<TaggedValue>),
	#[error("cannot run resvg on graphite SVG output: {0}")]
	ReSVG(crate::run_resvg::RunResvgError),
	#[error("unknown type of graph output: {0:?}")]
	UnknownOutput(TaggedValue),
}

/// Polls `task` until it doesn't wake itself or it is ready. Note that this will drop tasks that wait for external events.
struct BlockingSpawner;

impl Spawn for BlockingSpawner {
	fn spawn(&self, mut task: Task) {
		struct WakeFlag(AtomicBool);

		impl std::task::Wake for WakeFlag {
			fn wake(self: Arc<Self>) {
				self.0.store(true, Ordering::Relaxed);
			}
		}

		let woken = Arc::new(WakeFlag(AtomicBool::new(true)));
		let waker = std::task::Waker::from(woken.clone());
		while woken.0.swap(false, Ordering::Relaxed) {
			if task.as_mut().poll(&mut std::task::Context::from_waker(&waker)).is_ready() {
				return;
			}
		}
	}
}

/// Creates application IO with a shared GPU executor
fn gpu_application_io() -> PlatformApplicationIo {
	static GPU_EXECUTOR: LazyLock<Option<<PlatformApplicationIo as ApplicationIo>::Executor>> = LazyLock::new(|| futures::executor::block_on(PlatformApplicationIo::new()).gpu_executor().cloned());
	let gpu_executor = GPU_EXECUTOR.clone().expect(
		"Import tests need a GPU adapter. Without a hardware GPU, install Mesa's lavapipe software Vulkan driver and point `VK_ADD_DRIVER_FILES` at its `lvp_icd.<arch>.json` (the Nix dev shell does this).",
	);
	PlatformApplicationIo::new_with_executor(gpu_executor)
}

/// Wrapper around the data for a graphite editor.
struct GraphiteRunnerContext {
	editor: Editor,
	runtime: NodeRuntime,
	woken: Arc<AtomicBool>,
}

impl GraphiteRunnerContext {
	fn new() -> Self {
		let woken = Arc::new(AtomicBool::new(false));
		let wake = woken.clone();
		let environment = Environment {
			platform: Platform::Desktop,
			host: Host::Linux,
			url: "",
		};

		let editor_wake = move || wake.store(true, Ordering::Relaxed);
		let (editor, runtime) = Builder::new()
			.with_editor(
				EditorBuilder::new()
					.with_wake(editor_wake.clone())
					.with_environment(environment)
					.with_resource_storage(Arc::new(HashMapResourceStorage::new()))
					.with_document_store(Arc::new(MemoryStore::default()))
					.with_document_locks(Arc::new(MemoryLockManager::default().window())),
			)
			.with_runtime(RuntimeBuilder::new().with_wake(|| {}).with_application_io(gpu_application_io()))
			.with_spawner(BlockingSpawner)
			.with_random_seed(0)
			.build();

		let mut runner = Self { editor, runtime, woken };
		runner.dispatch(PortfolioMessage::Init);
		runner
	}

	fn dispatch(&mut self, message: impl Into<Message>) -> Vec<FrontendMessage> {
		let mut responses = self.editor.handle_message(message);
		while self.woken.swap(false, Ordering::Relaxed) {
			responses.extend(self.editor.handle_message(Message::Wake));
		}
		responses
	}

	async fn eval_graph(&mut self) {
		self.runtime.update();
		self.runtime.run().await;
		self.dispatch(Message::Wake);
	}

	fn document(&self) -> Result<&DocumentMessageHandler, RunGraphiteError> {
		self.editor.dispatcher.message_handlers.portfolio_message_handler.active_document().ok_or(RunGraphiteError::NoDocument)
	}

	async fn import_svg(&mut self, content: &str) {
		self.dispatch(IngestMessage::Ingest {
			content: TransferData::Svg(content.to_string()).into(),
			action: IngestAction::Open,
		});

		// The ingest message requires a couple of graph runs to complete
		self.eval_graph().await;
		self.eval_graph().await;

		// Make artboards transparent to match resvg
		if let Ok(document) = self.document() {
			for artboard in document.network_interface.all_artboards() {
				self.dispatch(NodeGraphMessage::SetInput {
					input_connector: InputConnector::node_at_index(artboard.to_node(), 4),
					input: NodeInput::value(TaggedValue::Color(graphene_std::color::Color::TRANSPARENT), false),
				});
			}
		}
	}

	async fn get_raw_pixmap(&self, via_svg: bool) -> Result<Pixmap, RunGraphiteError> {
		let export_format = if via_svg { ExportFormat::Svg } else { ExportFormat::Raster };
		let document = self.document()?;

		// Get the artboard bounds
		let mut top_level_layers = LayerNodeIdentifier::ROOT_PARENT.children(document.metadata());
		let Some(artboard) = top_level_layers.next() else {
			return Err(RunGraphiteError::NoTopLevelLayers);
		};
		let None = top_level_layers.next() else { return Err(RunGraphiteError::MultipleTopLevelLayers) };
		if !document.network_interface.is_artboard(&artboard.to_node(), &[]) {
			return Err(RunGraphiteError::NoArtboard);
		}
		let bounds = document.metadata().bounding_box_document(artboard).ok_or(RunGraphiteError::NoBoundingBox)?;

		let viewport = Footprint {
			resolution: (bounds[1] - bounds[0]).round().as_uvec2(),
			transform: DAffine2::from_translation(bounds[0]).inverse(),
			..Default::default()
		};

		// Execute the graph in a new executor
		use graph_executor::GraphExecutor;
		let mut executor = graph_executor::GraphRuntimeExecutor::default();
		let config = RenderConfig {
			viewport,
			scale: 1.,
			export_format,
			for_export: true,
			..Default::default()
		};

		let graph = executor.register_graph(graph_executor::Wrapping::Render);
		let application_io: Arc<_> = gpu_application_io().into();
		let host = HostValues {
			editor_api: PlatformEditorApi {
				application_io: Some(application_io.clone()),
			}
			.into(),
			runtime: AsyncRuntime::new(Arc::new(BlockingSpawner)).handle(),
			resources: ResourceTable::default(),
		};
		let network = document.network_interface.document_network().clone();
		let type_check_errors = executor.compile(&graph, network, &host).map_err(RunGraphiteError::CompileError)?;
		if !type_check_errors.is_empty() {
			return Err(RunGraphiteError::GraphErrors(type_check_errors));
		}
		let node_graph_output = match executor.execute(&graph, config.into_context()).map_err(RunGraphiteError::RuntimeError)? {
			graphene_std::Poll::Final(output) => output,
			graphene_std::Poll::Error(node_error) => return Err(RunGraphiteError::NodeError(*node_error)),
			poll => return Err(RunGraphiteError::NotEval(poll)),
		};

		// Extract the result
		match node_graph_output {
			TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Svg { svg, .. },
				..
			}) => crate::run_resvg::run(&svg).map_err(RunGraphiteError::ReSVG),
			TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Buffer { data, width, height },
				..
			}) => Ok(Pixmap { data, width, height }),
			TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Texture(texture),
				..
			}) => {
				let executor = application_io.gpu_executor().expect("GPU executor should be available when we receive a texture");
				let (data, width, height) = Brushwork::new(texture).convert(executor.clone()).await.to_flat_u8();
				Ok(Pixmap { data, width, height })
			}
			value => Err(RunGraphiteError::UnknownOutput(value)),
		}
	}

	async fn run(&mut self, content: &str, via_svg: bool) -> Result<Pixmap, RunGraphiteError> {
		self.import_svg(content).await;
		let pixmap = self.get_raw_pixmap(via_svg).await?;
		Ok(pixmap)
	}
}

pub async fn run(content: &str, via_svg: bool) -> Result<Pixmap, RunGraphiteError> {
	GraphiteRunnerContext::new().run(content, via_svg).await
}
