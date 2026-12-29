use super::*;
use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, RenderedLayers};
use crate::task::{Spawn, Spawner, Task};
pub use artwork_sampler::ArtworkSample;
use artwork_sampler::{ArtworkSampler, QueuedSample, SampledRegion, ViewportArtwork, center_pixel, sampled_color, transparent_preview};
use graph_craft::application_io::resource::ResourceRegistry;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::application_io::{PlatformApplicationIo, PlatformEditorApi};
use graph_craft::document::value::{RenderOutput, RenderOutputType, TaggedValue};
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::graphene_compiler::CompileError;
use graph_craft::proto::GraphErrors;
use graph_craft::runtime_delta::RuntimeDelta;
use graph_executor::{DocumentOverlay, GraphExecutor, GraphHandle, GraphRuntimeExecutor, HostValues, LegacyGraphExecutor, NodeKey, Wrapping};
use graph_ui::scene::{GraphUiScene, GraphUiSceneDelta};
use graphene_hash::CacheHash;
use graphene_std::application_io::{ApplicationIo, Texture};
use graphene_std::color::SRGBA8;
use graphene_std::ops::ConvertAsync;
#[cfg(all(target_family = "wasm", feature = "wasm"))]
use graphene_std::platform_application_io::canvas_utils::{Canvas, CanvasSurface, CanvasSurfaceHandle};
use graphene_std::raster_types::{Brushwork, Image};
use graphene_std::runtime::AsyncRuntime;
use graphene_std::{Context, NodeError, Poll};
use observer::Observer;
pub use observer::{InspectResult, InspectedContext, Observation, ObservedConnector, ObservedValue};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;
use thumbnails::Thumbnails;
use vello_gpu::peniko::ImageSampler;
use wgpu_executor::{DownloadError, VelloCanvas, VelloSceneBuilder};

mod artwork_sampler;
#[cfg(test)]
mod layer_path_tests;
mod observer;
#[cfg(test)]
mod panic_tests;
mod thumbnails;

/// Persistent data between graph executions. It's updated via message passing from the editor thread with [`GraphRuntimeRequest`]`.
/// Some of these fields are put into a [`PlatformEditorApi`] which is passed to the final compiled graph network upon each execution.
/// Once the implementation is finished, this will live in a separate thread. Right now it's part of the main JS thread, but its own separate JS stack frame independent from the editor.
pub struct NodeRuntime {
	#[cfg(test)]
	pub(super) executor: Box<dyn GraphExecutor>,
	#[cfg(not(test))]
	executor: Box<dyn GraphExecutor>,

	receiver: Receiver<GraphRuntimeRequest>,
	sender: Sender<NodeGraphUpdate>,

	editor_wake: Wake,
	dirty: Arc<AtomicBool>,

	#[cfg(test)]
	pub(super) viewport: GraphHandle,
	#[cfg(not(test))]
	viewport: GraphHandle,

	pending: Option<ExecutionRequest>,
	pending_thumbnails: Option<DocumentId>,
	#[cfg(test)]
	pub(super) delta_updates: usize,

	viewport_artwork: Option<ViewportArtwork>,
	artwork_sampler: ArtworkSampler,

	exports: Vec<(u64, RenderConfig, GraphHandle)>,

	async_runtime: Option<AsyncRuntime>,
	task_executor: Option<Arc<NodeTaskExecutor>>,
	editor_api: Arc<PlatformEditorApi>,
	resources: ResourceRegistry,
	variables: ResolvedVariables,

	node_graph_errors: GraphErrors,
	node_graph_warnings: GraphErrors,

	thumbnails: Thumbnails,
	observer: Observer<ObservationKey>,
	observations_changed: bool,

	/// The layers from the render of the viewport's latest artwork.
	rendered_layers: RenderedLayers,

	/// The latest overlays, rendered again over each new artwork.
	overlays: Option<OverlayContext>,
	/// Whether the overlays or the artwork changed since the overlays were last rendered.
	overlays_stale: bool,
	overlays_canvas: VelloCanvas,
	overlays_texture: Option<Texture>,
	overlays_redrawn: bool,

	graph_ui_scene: GraphUiScene,
	graph_ui_stale: bool,
	graph_ui: GraphHandle,
	graph_ui_network_hash: Option<u64>,
	graph_ui_texture: Option<Texture>,
	graph_ui_redrawn: bool,

	/// Cached surface for Wasm viewport rendering (reused across frames)
	#[cfg(all(target_family = "wasm", feature = "wasm"))]
	wasm_canvas_cache: CanvasSurfaceHandle,
}

/// Messages passed from the editor thread to the node runtime thread.
#[derive(Debug)]
pub enum GraphRuntimeRequest {
	GraphUpdate(GraphUpdate),
	ExecutionRequest(ExecutionRequest),
	Export {
		id: u64,
		render_config: RenderConfig,
		network: NodeNetwork,
		overlay: DocumentOverlay,
		resources: ResourceRegistry,
		variables: ResolvedVariables,
	},
	ThumbnailsInView {
		layers: HashSet<NodeId>,
		layers_panel: HashSet<NodeId>,
		document_id: DocumentId,
	},
	RenderOverlays(OverlayContext),
	/// Reads back some of the viewport's artwork for the Eyedropper tool, or with `None` stops previewing it.
	SampleArtwork(Option<ArtworkSample>),
	/// Cancels the work in progress of the sources within the node at this full path from the root network.
	Cancel(Vec<NodeId>),
	Observe {
		key: ObservationKey,
		observation: Option<Observation>,
	},
	GraphUi(GraphUiSceneDelta),
	UseNewCompiler(bool),
}

fn new_executor(new_compiler: bool) -> Box<dyn GraphExecutor> {
	match new_compiler {
		true => Box::new(GraphRuntimeExecutor::default()),
		false => Box::new(LegacyGraphExecutor::default()),
	}
}

#[derive(Debug)]
pub enum GraphSource {
	Network(NodeNetwork),
	Deltas(Vec<RuntimeDelta>),
}

#[derive(Debug)]
pub struct GraphUpdate {
	pub(super) source: GraphSource,
	pub(super) overlay: DocumentOverlay,
	pub(super) resources: ResourceRegistry,
	pub(super) variables: ResolvedVariables,
	pub(super) thumbnails: Vec<(NodeId, Vec<NodeId>)>,
	/// The connectors whose values are sent back after each evaluation, replacing those observed before.
	pub(super) observations: HashMap<ObservationKey, Observation>,
}

impl GraphUpdate {
	fn after(self, queued: GraphUpdate) -> GraphUpdate {
		let source = match (queued.source, self.source) {
			(_, GraphSource::Network(network)) => GraphSource::Network(network),
			(GraphSource::Network(mut network), GraphSource::Deltas(deltas)) => {
				for delta in &deltas {
					delta.apply_to(&mut network);
				}
				GraphSource::Network(network)
			}
			(GraphSource::Deltas(mut earlier), GraphSource::Deltas(later)) => {
				earlier.extend(later);
				GraphSource::Deltas(earlier)
			}
		};
		GraphUpdate { source, ..self }
	}
}

#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExportConfig {
	pub name: String,
	pub file_type: FileType,
	pub scale_factor: f64,
	pub bounds: ExportBounds,
	/// Exports text as the outlines of its glyphs, rather than as text that stays editable with its fonts embedded.
	pub text_as_outlines: bool,
	/// The moment of the animation to export, in seconds from its start.
	pub animation_time: f64,
	pub artboard_name: Option<String>,
	pub artboard_count: usize,
}

impl ExportConfig {
	pub fn time(&self) -> TimingInformation {
		TimingInformation {
			// A time past what a duration can hold is the longest one rather than an error
			animation_time: Duration::try_from_secs_f64(self.animation_time.max(0.)).unwrap_or(Duration::MAX),
			..Default::default()
		}
	}
}

impl NodeRuntime {
	pub fn new(receiver: Receiver<GraphRuntimeRequest>, sender: Sender<NodeGraphUpdate>, editor_wake: Wake) -> Self {
		let mut executor = new_executor(false);
		let viewport = executor.register_graph(Wrapping::Render);
		let graph_ui = executor.register_graph(Wrapping::Raw);

		Self {
			executor,

			receiver,
			sender,

			editor_wake,
			dirty: Default::default(),

			viewport,

			pending: None,
			pending_thumbnails: None,
			#[cfg(test)]
			delta_updates: 0,

			viewport_artwork: None,
			artwork_sampler: ArtworkSampler::default(),

			exports: Vec::new(),

			async_runtime: None,
			task_executor: None,
			editor_api: PlatformEditorApi {
				#[cfg(not(test))]
				application_io: None,

				#[cfg(test)]
				application_io: Some(PlatformApplicationIo::default().into()),
			}
			.into(),
			resources: ResourceRegistry::default(),
			variables: ResolvedVariables::default(),

			node_graph_errors: Vec::new(),
			node_graph_warnings: Vec::new(),

			thumbnails: Thumbnails::new(),
			observer: Observer::default(),
			observations_changed: false,

			rendered_layers: RenderedLayers::default(),

			overlays: None,
			overlays_stale: false,
			overlays_canvas: VelloCanvas::default(),
			overlays_texture: None,
			overlays_redrawn: false,

			graph_ui_scene: GraphUiScene::default(),
			graph_ui_stale: false,
			graph_ui,
			graph_ui_network_hash: None,
			graph_ui_texture: None,
			graph_ui_redrawn: false,

			#[cfg(all(target_family = "wasm", feature = "wasm"))]
			wasm_canvas_cache: CanvasSurfaceHandle::new(),
		}
	}

	fn replace_executor(&mut self, mut executor: Box<dyn GraphExecutor>) {
		for (id, _, _) in std::mem::take(&mut self.exports) {
			self.send_export(id, ExecutionResult::Uncompiled);
		}

		self.viewport = executor.register_graph(Wrapping::Render);
		self.graph_ui = executor.register_graph(Wrapping::Raw);
		self.graph_ui_network_hash = None;
		self.executor = executor;
	}

	pub fn update(&mut self) {
		let mut graph_update = None;

		while let Ok(request) = self.receiver.try_recv() {
			match request {
				GraphRuntimeRequest::GraphUpdate(mut update) => {
					self.observer.replace_all(std::mem::take(&mut update.observations));
					graph_update = Some(match graph_update.take() {
						Some(queued) => update.after(queued),
						None => update,
					});
				}
				GraphRuntimeRequest::ExecutionRequest(request) => {
					self.pending = Some(request);
					self.dirty.store(true, Ordering::Release);
				}
				GraphRuntimeRequest::Export {
					id,
					render_config,
					network,
					overlay,
					resources,
					variables,
				} => {
					let export = self.executor.register_graph(Wrapping::Render);
					let host = self.host_values(ResourceTable::from(&resources), variables);
					let compiled = compile_catching_panics(|| self.executor.compile_document(&export, network, &overlay, &host));
					if let Err(CompileError::Message(message)) = &compiled {
						log::error!("Failed to compile the export: {message}");
					}
					self.async_runtime().update_sources(&self.executor.sources());
					if compiled.is_ok() {
						self.exports.push((id, render_config, export));
						self.dirty.store(true, Ordering::Release);
					} else {
						self.send_export(id, ExecutionResult::Uncompiled);
					}
				}
				GraphRuntimeRequest::ThumbnailsInView { layers, layers_panel, document_id } => {
					self.thumbnails.set_in_view(layers, layers_panel);
					self.pending_thumbnails = Some(document_id);
				}
				GraphRuntimeRequest::Observe { key, observation } => {
					self.observer.set(key, observation);
					self.observations_changed = true;
				}
				GraphRuntimeRequest::RenderOverlays(context) => {
					self.overlays = Some(context);
					self.overlays_stale = true;
				}
				GraphRuntimeRequest::SampleArtwork(Some(sample)) => self.artwork_sampler.request(sample, self.viewport_artwork.clone()),
				GraphRuntimeRequest::SampleArtwork(None) => self.artwork_sampler.stop_previewing(),
				GraphRuntimeRequest::Cancel(node_path) => {
					let mut canceled = false;
					for (source, _) in self.executor.source_paths().iter().filter(|(_, path)| path.starts_with(&node_path)) {
						canceled |= self.async_runtime().cancel(*source);
					}
					if canceled {
						self.dirty.store(true, Ordering::Release);
					}
				}
				GraphRuntimeRequest::GraphUi(delta) => self.graph_ui_scene.apply(delta),
				GraphRuntimeRequest::UseNewCompiler(enabled) => {
					self.replace_executor(new_executor(enabled));
					graph_update = None;
				}
			}
		}

		let Some(GraphUpdate {
			source,
			overlay,
			resources,
			thumbnails,
			variables,
			..
		}) = graph_update
		else {
			return;
		};

		self.resources = resources;
		self.variables = variables;

		self.node_graph_errors.clear();
		self.node_graph_warnings.clear();
		let result = self.update_network(source, &overlay);
		if result.is_ok() {
			self.thumbnails.update_sources(&thumbnails, self.executor.as_ref(), &self.viewport);
		}

		let node_graph_errors = self.node_graph_errors.clone();
		let node_graph_warnings = self.node_graph_warnings.clone();
		let resolved_types = self.executor.take_type_deltas().unwrap_or_default();

		self.sender
			.send(NodeGraphUpdate::CompilationResponse(CompilationResponse {
				result,
				resolved_types,
				node_graph_errors,
				node_graph_warnings,
			}))
			.expect("Failed to send response");
	}

	pub async fn run(&mut self) -> Option<Texture> {
		let dirty = self.dirty.swap(false, Ordering::Acquire);

		if dirty {
			for (id, render_config, output) in std::mem::take(&mut self.exports) {
				self.run_export(id, render_config, output).await;
			}
		}

		let viewport = if dirty { self.pending.clone() } else { None };

		if let Some(document_id) = self.pending_thumbnails.take()
			&& viewport.is_none()
			&& self.executor.is_compiled(&self.viewport)
		{
			let mut responses = VecDeque::new();
			let rendered = self.thumbnails.render_stale(self.executor.as_ref(), &self.viewport, &self.editor_api, &mut responses).await;
			self.graph_ui_stale |= rendered;
			if !responses.is_empty() {
				self.sender.send(NodeGraphUpdate::Thumbnails { responses, document_id }).expect("Failed to send response");
			}
		}

		if std::mem::take(&mut self.observations_changed) && viewport.is_none() {
			let observations = self.observer.evaluate(self.executor.as_ref(), &self.viewport);
			self.sender.send(NodeGraphUpdate::Observations(observations)).expect("Failed to send response");
		}

		// Before rendering new artwork, which can take a while, so the sample is of what's still displayed
		self.sample_artwork();

		if let Some(viewport) = viewport {
			self.run_viewport(viewport).await;
			self.sample_artwork();
		}

		if let Some(request) = self.pending.clone() {
			self.draw_overlays(&request);
			self.draw_graph_ui(&request);
		}

		let texture = self.composite_viewport_frame();

		(self.editor_wake)();
		texture
	}

	async fn run_viewport(&mut self, request: ExecutionRequest) {
		self.thumbnails.set_scale(request.render_config.scale);

		let viewport = self.viewport.clone();
		let result = match self.executor.is_compiled(&viewport) {
			true => self.evaluate(&viewport, request.clone()),
			false => Some(ExecutionResult::Uncompiled),
		};
		let Some(mut result) = result else { return };
		let observations = self.observer.evaluate(self.executor.as_ref(), &self.viewport);

		if let Some(RenderOutput { data, metadata, without_background }) = result.render_output() {
			let content = match data {
				RenderOutputType::Texture(texture) => Some(ViewportArtwork {
					displayed: texture.clone(),
					without_background: without_background.clone(),
				}),
				_ => None,
			};
			if content.is_some() {
				self.viewport_artwork = content;
				self.artwork_sampler.artwork_changed(self.viewport_artwork.clone());
				let path_contents = path_contents(&observations);
				self.rendered_layers = RenderedLayers::new(metadata, &path_contents, self.executor.document(&self.viewport));
			}
		}

		self.respond(request, result, observations).await;

		self.overlays_stale = true;
		self.graph_ui_stale = true;
	}

	fn draw_overlays(&mut self, request: &ExecutionRequest) {
		if !std::mem::take(&mut self.overlays_stale) {
			return;
		}
		self.overlays_redrawn = true;
		if request.graph_ui_config.is_some() {
			self.overlays_texture = None;
			return;
		}

		let Some(overlays) = &self.overlays else { return };
		let executor = self.editor_api.application_io.as_ref().and_then(|application_io| application_io.gpu_executor());
		if let Some(executor) = executor {
			self.overlays_texture = Some(executor.render_vello_scene_on_canvas(&mut self.overlays_canvas, overlays.render(&self.rendered_layers)));
		}
	}

	fn draw_graph_ui(&mut self, request: &ExecutionRequest) {
		if !std::mem::take(&mut self.graph_ui_stale) {
			return;
		}
		self.graph_ui_redrawn = true;

		let Some(mut config) = request.graph_ui_config.clone() else {
			self.graph_ui_texture = None;
			self.graph_ui_network_hash = None;
			self.graph_ui = self.executor.register_graph(Wrapping::Raw);
			return;
		};
		if self.viewport_artwork.is_none() {
			config.fade_artwork = 1.;
		}

		let scene = self.graph_ui_scene.clone();
		let thumbnails = self.thumbnails.graphics();
		let graph_ui_network = graph_ui::network(&scene, &config, &thumbnails);
		let hash = graph_ui_network.current_hash();
		if self.graph_ui_network_hash != Some(hash) {
			let host = self.host_values(ResourceTable::default(), ResolvedVariables::default());
			self.graph_ui_network_hash = Some(hash);
			if let Err(error) = compile_catching_panics(|| self.executor.compile(&self.graph_ui, graph_ui_network, &host)) {
				log::error!("Failed to compile the node graph: {error}");
				self.graph_ui_texture = None;
				return;
			}
			self.async_runtime().update_sources(&self.executor.sources());
		}

		let context = graph_ui::render_config(&config, request.render_config.clone()).into_context();
		self.graph_ui_texture = match catch_panic(|| self.executor.execute(&self.graph_ui, context)) {
			Ok(Ok(Poll::Final(TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Texture(frame),
				..
			})))) => Some(frame),
			Ok(Ok(Poll::Error(error))) => {
				log::error!("Failed to draw the node graph: {}", error.error());
				None
			}
			Ok(Ok(_)) => None,
			Ok(Err(error)) => {
				log::error!("Failed to draw the node graph: {error}");
				None
			}
			Err(payload) => {
				log::error!("Panicked while drawing the node graph: {}", panic_message(payload.as_ref()));
				None
			}
		};
	}

	fn composite_viewport_frame(&mut self) -> Option<Texture> {
		let graph_ui_redrawn = std::mem::take(&mut self.graph_ui_redrawn);
		let overlays_redrawn = std::mem::take(&mut self.overlays_redrawn);
		if !graph_ui_redrawn && !overlays_redrawn {
			return None;
		}
		if self.viewport_artwork.is_none() && self.graph_ui_texture.is_none() {
			return None;
		}
		let executor = self.editor_api.application_io.as_ref().and_then(|application_io| application_io.gpu_executor())?;

		let artwork = self.viewport_artwork.as_ref().map(|artwork| &artwork.displayed);
		let frame = match (artwork, self.graph_ui_texture.as_ref(), self.overlays_texture.as_ref()) {
			(None, None, None) => return None,
			(Some(frame), None, None) | (None, Some(frame), None) | (None, None, Some(frame)) => frame.clone(),
			(artwork, graph_ui, overlays) => {
				// The node graph is drawn at the viewport's size, which artwork from before a resize doesn't have
				let base = graph_ui.or(artwork).or(overlays)?;
				let (width, height) = (base.width(), base.height());
				let max_texture_size = executor.context().device.limits().max_texture_dimension_2d;

				let mut scene = VelloSceneBuilder::new(width as u16, height as u16, kurbo::Affine::IDENTITY, max_texture_size);
				for layer in [artwork, graph_ui].into_iter().flatten() {
					scene.draw_texture(layer.clone(), ImageSampler::new(), kurbo::Affine::IDENTITY);
				}
				if let Some(overlays) = overlays {
					let overlays_to_frame = kurbo::Affine::scale_non_uniform(width as f64 / overlays.width() as f64, height as f64 / overlays.height() as f64);
					scene.draw_texture(overlays.clone(), ImageSampler::new(), overlays_to_frame);
				}

				executor.render_vello_scene_on_canvas(&mut self.overlays_canvas, scene)
			}
		};

		#[cfg(all(target_family = "wasm", feature = "wasm"))]
		self.wasm_canvas_cache.present(&frame, executor);

		Some(frame)
	}

	async fn run_export(&mut self, id: u64, render_config: RenderConfig, output: GraphHandle) {
		let mut result = self.execute(&output, render_config.clone());
		if matches!(result, ExecutionResult::Pending | ExecutionResult::Partial(_)) {
			self.exports.push((id, render_config, output));
			return;
		}

		if let Some(RenderOutput { data, .. }) = result.render_output()
			&& let RenderOutputType::Texture(texture) = data
		{
			let (buffer, width, height) = self.read_back(texture.clone()).await.to_flat_u8();
			*data = RenderOutputType::Buffer { data: buffer, width, height };
		}
		self.send_export(id, result);
	}

	#[cfg(test)]
	pub(crate) fn is_sampling_artwork(&self) -> bool {
		self.artwork_sampler.is_busy()
	}

	/// Starts reading back the next queued sample of the viewport's artwork, unless one is still in flight.
	fn sample_artwork(&mut self) {
		let Some(task_executor) = &self.task_executor else { return };
		let Some((QueuedSample { sample, artwork }, in_flight)) = self.artwork_sampler.start_next() else {
			return;
		};

		let executor = self.editor_api.application_io.as_ref().and_then(|application_io| application_io.gpu_executor());
		let download = artwork.zip(executor).and_then(|(artwork, executor)| {
			let ViewportArtwork { displayed, without_background } = artwork;
			let size = |texture: &Texture| UVec2::new(texture.width(), texture.height());

			let region = SampledRegion::around(sample.pixel, size(&displayed))?;
			let artwork_alone = without_background.unwrap_or_else(|| displayed.clone());
			let has_pixel = sample.pixel.cmplt(size(&artwork_alone)).all();
			let artwork_pixel = has_pixel.then(|| executor.download_region(artwork_alone, sample.pixel, UVec2::ONE));

			Some((region, executor.download_region(displayed, region.origin, region.size), artwork_pixel))
		});

		let sender = self.sender.clone();
		let editor_wake = self.editor_wake.clone();
		let runtime_wake = task_executor.wake.clone();
		task_executor.spawner.spawn(Box::pin(async move {
			let mut image = transparent_preview();
			let downloaded = async {
				let Some((region, displayed, artwork_pixel)) = download else { return Ok(None) };
				region.copy_into(&mut image, &displayed.await?.to_flat_u8().0);

				let Some(artwork_pixel) = artwork_pixel else { return Ok(None) };
				let artwork_pixel = artwork_pixel.await?.to_flat_u8().0;
				Ok(artwork_pixel.first_chunk().and_then(|&pixel| sampled_color(pixel, center_pixel(&image))))
			};
			let downloaded: Result<Option<SRGBA8>, DownloadError> = downloaded.await;

			match downloaded {
				Ok(color) => {
					let _ = sender.send(NodeGraphUpdate::ArtworkSample { image, color, sample });
					editor_wake();
				}
				Err(error) => log::error!("Failed to sample the artwork: {error}"),
			}

			// The runtime starts on the latest sample requested in the meantime
			drop(in_flight);
			runtime_wake();
		}));
	}

	fn evaluate(&mut self, output: &GraphHandle, request: ExecutionRequest) -> Option<ExecutionResult> {
		let ExecutionRequest { execution_id, render_config, .. } = request;

		match self.execute(output, render_config) {
			ExecutionResult::Panic(payload) => {
				self.send_result(execution_id, ExecutionResult::Panic(payload));
				None
			}
			result => Some(result),
		}
	}

	fn execute(&mut self, output: &GraphHandle, render_config: RenderConfig) -> ExecutionResult {
		let context = render_config.into_context_with_generations(self.async_runtime().snapshot());
		match catch_panic(|| self.executor.execute(output, context)) {
			Ok(Ok(Poll::Pending)) => ExecutionResult::Pending,
			Ok(Ok(Poll::Partial(value))) => ExecutionResult::Partial(value),
			Ok(Ok(Poll::Final(value))) => ExecutionResult::Value(value),
			Ok(Ok(Poll::Fallback(boxed))) => {
				let (value, error) = *boxed;
				ExecutionResult::Fallback(value, self.resolve_errors(output, &error))
			}
			Ok(Ok(Poll::Error(error))) => ExecutionResult::Error(self.resolve_errors(output, &error)),
			Ok(Err(error)) => ExecutionResult::Error(EvaluationErrors(Box::new([(Arc::clone(NodeError::new(error.to_string()).error()), NodeErrorTrace::default())]))),
			Err(payload) => ExecutionResult::Panic(payload),
		}
	}

	fn send_result(&self, execution_id: u64, result: ExecutionResult) {
		let response = ExecutionResponse {
			execution_id,
			result,
			responses: VecDeque::new(),
			dropped_thumbnails: Vec::new(),
			observations: HashMap::new(),
			progress: Vec::new(),
			#[cfg(all(target_family = "wasm", feature = "wasm"))]
			viewport_canvas_info: None,
		};
		self.sender.send(NodeGraphUpdate::ExecutionResponse(Box::new(response))).expect("Failed to send response");
	}

	fn send_export(&self, id: u64, result: ExecutionResult) {
		self.sender.send(NodeGraphUpdate::Export { id, result: Box::new(result) }).expect("Failed to send response");
	}

	async fn respond(&mut self, request: ExecutionRequest, result: ExecutionResult, observations: HashMap<ObservationKey, InspectResult>) {
		let mut responses = VecDeque::new();

		// While the graph fails to compile, thumbnails stay stale to render once it compiles, not from the last network that did
		let dropped_thumbnails = if self.executor.is_compiled(&self.viewport) {
			self.update_thumbnails(&mut responses).await
		} else {
			Vec::new()
		};

		#[cfg(all(target_family = "wasm", feature = "wasm"))]
		let mut result = result;
		#[cfg(all(target_family = "wasm", feature = "wasm"))]
		let viewport_canvas_info = (!request.render_config.for_export
			&& match result.render_output() {
				Some(RenderOutput { data, .. }) => match data {
					RenderOutputType::Texture(_) => true,
					RenderOutputType::Svg { .. } | RenderOutputType::Buffer { .. } | RenderOutputType::Pdf { .. } => false,
				},
				None => request.graph_ui_config.is_some(),
			})
		.then(|| ViewportCanvasInfo {
			id: self.wasm_canvas_cache.id(),
			resolution: request.render_config.viewport.resolution.as_dvec2() / request.render_config.scale,
		});

		let source_paths = self.executor.source_paths();
		let progress = self
			.async_runtime()
			.progress()
			.into_iter()
			.filter_map(|(source, progress)| {
				let (_, path) = source_paths.iter().find(|(candidate, _)| *candidate == source)?;
				Some((path.to_vec(), progress))
			})
			.collect();

		let response = ExecutionResponse {
			execution_id: request.execution_id,
			result,
			responses,
			dropped_thumbnails,
			observations,
			progress,
			#[cfg(all(target_family = "wasm", feature = "wasm"))]
			viewport_canvas_info,
		};
		self.sender.send(NodeGraphUpdate::ExecutionResponse(Box::new(response))).expect("Failed to send response");
	}

	async fn read_back(&self, texture: Texture) -> Image {
		let application_io = self.editor_api.application_io.as_ref().unwrap();
		let executor = application_io.gpu_executor().expect("GPU executor should be available when we receive a texture");
		Brushwork::new(texture).convert(executor.clone()).await
	}

	#[cfg(test)]
	pub(super) fn compiled_keys(&self, graph: &GraphHandle, network: &NodeNetwork) -> HashMap<Vec<NodeId>, NodeKey> {
		network
			.recursive_nodes()
			.map(|(&id, _, mut path)| {
				path.push(id);
				path
			})
			.filter_map(|path| Some((path.clone(), self.executor.node_at(graph, &path)?)))
			.collect()
	}

	fn host_values(&self, resources: ResourceTable, variables: ResolvedVariables) -> HostValues {
		HostValues {
			editor_api: self.editor_api.clone(),
			runtime: self.async_runtime().handle(),
			resources,
			variables,
		}
	}

	fn update_network(&mut self, source: GraphSource, overlay: &DocumentOverlay) -> Result<(), String> {
		let host = self.host_values(ResourceTable::from(&self.resources), self.variables.clone());
		let compiled = match source {
			GraphSource::Network(network) => compile_catching_panics(|| self.executor.compile_document(&self.viewport, network, overlay, &host)),
			GraphSource::Deltas(deltas) => {
				#[cfg(test)]
				{
					self.delta_updates += 1;
				}
				compile_catching_panics(|| self.executor.apply_deltas(&self.viewport, &deltas, overlay, &host))
			}
		};
		self.async_runtime().update_sources(&self.executor.sources());

		match compiled {
			Ok(warnings) => {
				self.node_graph_warnings = warnings;
				Ok(())
			}
			Err(CompileError::Graph(errors)) => {
				let message = format!("{errors:?}");
				self.node_graph_errors = errors;
				Err(message)
			}
			Err(CompileError::Message(message)) => Err(message),
		}
	}

	fn resolve_errors(&self, output: &GraphHandle, error: &NodeError) -> EvaluationErrors {
		EvaluationErrors(self.executor.resolve_errors(output, error).into())
	}

	/// Renders the stale thumbnails, giving back the layers whose thumbnails were dropped because they no longer have content to show.
	async fn update_thumbnails(&mut self, responses: &mut VecDeque<FrontendMessage>) -> Vec<NodeId> {
		let dropped_thumbnails = self.thumbnails.drop_sourceless();
		self.thumbnails.render_stale(self.executor.as_ref(), &self.viewport, &self.editor_api, responses).await;

		dropped_thumbnails
	}

	/// Reads one observation from the last evaluation, apart from the observations the runtime keeps.
	#[cfg(test)]
	pub(crate) fn observe(&self, observation: Observation) -> Option<ObservedValue> {
		let mut observer = Observer::default();
		observer.set((), Some(observation));
		observer.evaluate(self.executor.as_ref(), &self.viewport).remove(&())?.data
	}
}

impl ExecutionResult {
	pub(super) fn render_output(&mut self) -> Option<&mut RenderOutput> {
		let (Self::Value(value) | Self::Partial(value) | Self::Fallback(value, _)) = self else {
			return None;
		};
		let TaggedValue::RenderOutput(output) = value else { return None };
		Some(output)
	}
}

/// Calls into the graph, giving back the payload of a panic instead of ending the runtime's thread. Panics can't be caught in Wasm, where they abort.
fn catch_panic<T>(run: impl FnOnce() -> T) -> std::thread::Result<T> {
	std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
}

pub(super) fn panic_message(payload: &(dyn Any + Send)) -> &str {
	payload
		.downcast_ref::<&str>()
		.copied()
		.or_else(|| payload.downcast_ref::<String>().map(String::as_str))
		.unwrap_or("no message")
}

fn compile_catching_panics(compile: impl FnOnce() -> Result<GraphErrors, CompileError>) -> Result<GraphErrors, CompileError> {
	catch_panic(compile).unwrap_or_else(|payload| Err(CompileError::Message(format!("Panicked while compiling: {}", panic_message(payload.as_ref())))))
}

struct NodePanicked;

/// Evaluates one node apart from a run of the whole graph. After a panic this shouldn't be tried again with the same node and context, which would only panic again.
fn evaluate_node(executor: &dyn GraphExecutor, graph: &GraphHandle, node: NodeKey, context: &Context<'static>) -> Result<Option<graphene_std::registry::Any>, NodePanicked> {
	match catch_panic(|| executor.evaluate(graph, node, context)) {
		Ok(poll) => Ok(poll.and_then(evaluated_output)),
		Err(payload) => {
			log::error!("Panicked while evaluating a node: {}", panic_message(payload.as_ref()));
			Err(NodePanicked)
		}
	}
}

fn evaluated_output(poll: Poll<graphene_std::registry::Any>) -> Option<graphene_std::registry::Any> {
	match poll {
		Poll::Final(output) | Poll::Partial(output) => Some(output),
		Poll::Fallback(boxed) => Some(boxed.0),
		Poll::Pending | Poll::Error(_) => None,
	}
}

fn context_hash(context: &Context) -> u64 {
	let mut hasher = std::hash::DefaultHasher::new();
	context.cache_hash(&mut hasher);
	std::hash::Hasher::finish(&hasher)
}

impl NodeRuntime {
	pub(crate) fn replace_application_io(&mut self, application_io: PlatformApplicationIo) {
		self.editor_api = PlatformEditorApi {
			application_io: Some(application_io.into()),
		}
		.into();
	}

	pub(crate) fn replace_task_executor(&mut self, spawner: Spawner, wake: Wake) {
		let spawn = NodeTaskExecutor {
			spawner,
			dirty: self.dirty.clone(),
			wake,
		};
		let task_executor = Arc::new(spawn);
		self.async_runtime = Some(AsyncRuntime::new(task_executor.clone()));
		self.task_executor = Some(task_executor);
	}

	fn async_runtime(&self) -> &AsyncRuntime {
		self.async_runtime.as_ref().expect("the task executor is installed before the first graph update")
	}
}

struct NodeTaskExecutor {
	spawner: Spawner,
	dirty: Arc<AtomicBool>,
	wake: Wake,
}

impl Spawn for NodeTaskExecutor {
	fn spawn(&self, task: Task) {
		let dirty = self.dirty.clone();
		let wake = self.wake.clone();
		self.spawner.spawn(Box::pin(async move {
			task.await;
			dirty.store(true, Ordering::Release);
			wake();
		}));
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::consts::RENDER_STATUS_DELAY_MILLISECONDS;
	use crate::messages::frontend::utility_types::RenderStatus;
	use crate::messages::layout::utility_types::layout_widget::LayoutTarget;
	use crate::messages::portfolio::document::node_graph::utility_types::IncompleteCause;
	use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
	use crate::test_utils::EditorTestUtils;
	use glam::{DVec2, UVec2};
	use graph_craft::document::DocumentNode;
	use graphene_std::SourceId;
	use graphene_std::runtime::Runtime;
	use graphene_std::vector::style::RenderMode;

	const SOURCE: SourceId = SourceId(1);

	async fn editor() -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		editor.runtime.async_runtime().update_sources(&[SOURCE]);
		editor
	}

	/// Sends a network update and a request to evaluate it, as the editor does for a change to the graph.
	fn send_update(editor: &mut EditorTestUtils) {
		send_update_at(editor, UVec2::ONE);
	}

	/// Sends a network update and a request to evaluate it at a viewport of `resolution` pixels.
	fn send_update_at(editor: &mut EditorTestUtils, resolution: UVec2) {
		send_update_with_graph_ui(editor, resolution, None);
	}

	fn send_update_with_graph_ui(editor: &mut EditorTestUtils, resolution: UVec2, graph_ui_config: Option<GraphUiConfig>) {
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let (executor, documents) = (&mut portfolio.executor, &mut portfolio.documents);
		let document = documents.get_mut(&document_id).unwrap();
		executor
			.submit_node_graph_evaluation(document, document_id, resolution, 1., Default::default(), Vec::new(), true, DVec2::ZERO, graph_ui_config)
			.unwrap();
	}

	/// Sends a request to export the document, as the editor does for an export.
	fn send_export(editor: &mut EditorTestUtils, file_type: FileType) {
		send_export_of(editor, file_type, ExportBounds::AllArtwork);
	}

	fn send_export_of(editor: &mut EditorTestUtils, file_type: FileType, bounds: ExportBounds) {
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let (executor, documents) = (&mut portfolio.executor, &mut portfolio.documents);
		let document = documents.get_mut(&document_id).unwrap();
		let export_config = ExportConfig {
			name: "export".to_string(),
			file_type,
			scale_factor: 1.,
			bounds,
			..Default::default()
		};
		executor.submit_document_export(document, document_id, export_config).unwrap();
	}

	/// Whether the runtime evaluated the graph since this was last called.
	fn evaluated(editor: &mut EditorTestUtils) -> bool {
		drawn(&editor.dispatch(Message::Wake))
	}

	/// Whether the runtime finished an export since this was last called.
	fn exported(editor: &mut EditorTestUtils) -> bool {
		editor.dispatch(Message::Wake).iter().any(|message| matches!(message, FrontendMessage::TriggerSaveFile { .. }))
	}

	/// Adds a layer tracing an image of noise, which an export has to wait on over several evaluations. Returns the Vectorize node.
	async fn add_traced_noise_layer(editor: &mut EditorTestUtils) -> NodeId {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, OutputConnector};
		use graphene_std::raster::PixelGrid;
		use graphene_std::raster::color::Color;

		// Pseudo-random grays from an xorshift sequence, so the trace finds many small regions
		let mut noise = PixelGrid::new(64, 64, Color::BLACK);
		let mut state = 0x2545_f491_u32;
		for pixel in &mut noise.data {
			state ^= state << 13;
			state ^= state >> 17;
			state ^= state << 5;
			let gray = (state % 256) as f32 / 255.;
			*pixel = Color::from_rgbaf32_unchecked(gray, gray, gray, 1.);
		}
		editor.create_raster_image(noise, None).await;

		// Trace the image between the layer and the nodes feeding it
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		let content = InputConnector::node_at_index(layer.to_node(), 1);
		let image = editor
			.active_document()
			.network_interface
			.upstream_output_connector(&content, &[])
			.expect("the image layer has content");

		let vectorize = NodeId::new();
		editor.dispatch(NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(vectorize),
			node_type: DefinitionIdentifier::ProtoNode(graphene_std::vectorize_nodes::vectorize::IDENTIFIER),
			xy: None,
			add_transaction: true,
		});
		editor.dispatch(NodeGraphMessage::CreateWire {
			output_connector: image,
			input_connector: InputConnector::node_at_index(vectorize, 0),
		});
		editor.dispatch(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(vectorize),
			input_connector: content,
		});
		vectorize
	}

	fn send_request(editor: &mut EditorTestUtils) {
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let document = portfolio.documents.get_mut(&document_id).unwrap();
		portfolio
			.executor
			.submit_current_node_graph_evaluation(document, document_id, UVec2::ONE, 1., Default::default(), DVec2::ZERO, None)
			.unwrap();
	}

	async fn run(editor: &mut EditorTestUtils) -> Option<Texture> {
		editor.runtime.update();
		editor.runtime.run().await
	}

	/// The ID of the viewport request the runtime evaluates, which only changes once it has read a newer one.
	fn last_request(editor: &EditorTestUtils) -> Option<u64> {
		editor.runtime.pending.as_ref().map(|request| request.execution_id)
	}

	fn respond_to_last_request(editor: &mut EditorTestUtils, result: ExecutionResult) -> Vec<FrontendMessage> {
		let response = ExecutionResponse {
			execution_id: last_request(editor).unwrap(),
			result,
			responses: VecDeque::new(),
			dropped_thumbnails: Vec::new(),
			observations: HashMap::new(),
			progress: Vec::new(),
		};
		editor.runtime.sender.send(NodeGraphUpdate::ExecutionResponse(Box::new(response))).unwrap();
		editor.dispatch(Message::Wake)
	}

	fn failed(messages: &[FrontendMessage]) -> bool {
		messages.iter().any(|message| matches!(message, FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error }))
	}

	fn drawn(messages: &[FrontendMessage]) -> bool {
		messages
			.iter()
			.any(|message| matches!(message, FrontendMessage::UpdateRenderStatus { status: RenderStatus::Rendering }))
	}

	fn shows_the_layer(editor: &EditorTestUtils) -> bool {
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.active_document().metadata().click_targets(layer).is_some()
	}

	fn empty_svg() -> RenderOutputType {
		RenderOutputType::Svg {
			svg: String::new(),
			image_data: Vec::new(),
		}
	}

	fn rendered(data: RenderOutputType) -> TaggedValue {
		TaggedValue::RenderOutput(RenderOutput {
			data,
			metadata: Default::default(),
			without_background: None,
		})
	}

	#[tokio::test]
	async fn only_update_reads_the_channel() {
		let mut editor = editor().await;
		send_update(&mut editor);

		editor.runtime.run().await;
		assert!(!evaluated(&mut editor), "run read the request");

		editor.runtime.update();
		editor.runtime.run().await;
		assert!(evaluated(&mut editor));
	}

	/// Asks for a render of the unchanged graph at this device pixel ratio, as a pan or zoom does.
	fn send_render(editor: &mut EditorTestUtils, scale: f64) {
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let (executor, documents) = (&mut portfolio.executor, &mut portfolio.documents);
		let document = documents.get_mut(&document_id).unwrap();
		let message = executor
			.submit_current_node_graph_evaluation(document, document_id, UVec2::ONE, scale, Default::default(), DVec2::ZERO, None)
			.unwrap();
		editor.dispatch(message);
	}

	/// Wires the rectangle into a 'Read Attribute' node's name, which must be a fixed value, so the graph fails to compile.
	/// Gives back the layer's content input and the value that restores it.
	fn break_compile(editor: &mut EditorTestUtils) -> (InputConnector, NodeInput) {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_proto_node_type};
		use graphene_std::graphic::read_attribute;
		use graphene_std::vector::generator_nodes::rectangle;

		let rectangle_reference = DefinitionIdentifier::ProtoNode(rectangle::IDENTIFIER);
		let interface = &editor.active_document().network_interface;
		let rectangle_node = interface
			.document_network()
			.nodes
			.keys()
			.copied()
			.find(|node_id| interface.reference(node_id, &[]) == Some(rectangle_reference.clone()))
			.unwrap();
		let layer_content = InputConnector::node_at_index(editor.active_document().metadata().all_layers().next().unwrap().to_node(), 1);
		let original_content = editor.active_document().network_interface.input_from_connector(&layer_content, &[]).unwrap().clone();

		let read_node = NodeId::new();
		let template = resolve_proto_node_type(read_attribute::IDENTIFIER).unwrap().default_node_template();
		let network_interface = &mut editor.active_document_mut().network_interface;
		network_interface.insert_node(read_node, template, &[]);
		network_interface.set_input(&InputConnector::node(read_node, read_attribute::NameInput), NodeInput::node(rectangle_node, 0), &[]);
		network_interface.set_input(&layer_content, NodeInput::node(read_node, 0), &[]);

		(layer_content, original_content)
	}

	#[tokio::test]
	async fn a_graph_that_fails_to_compile_keeps_its_error_up_until_it_compiles() {
		use crate::messages::frontend::utility_types::RenderStatus;

		/// Lets the runtime handle what was sent and gives back whether the editor drew artwork and whether it shows the error.
		async fn drawn_and_errored(editor: &mut EditorTestUtils) -> (bool, bool) {
			editor.runtime.update();
			editor.runtime.run().await;
			let messages = editor.dispatch(Message::Wake);
			let drawn = drawn(&messages);
			let errored = messages.contains(&FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
			(drawn, errored)
		}

		let mut editor = editor().await;
		send_update(&mut editor);
		assert_eq!(drawn_and_errored(&mut editor).await, (true, false));

		let (layer_content, original_content) = break_compile(&mut editor);
		send_update(&mut editor);
		assert_eq!(drawn_and_errored(&mut editor).await, (false, true));

		send_render(&mut editor, 1.);
		assert_eq!(
			drawn_and_errored(&mut editor).await,
			(false, true),
			"the last graph that compiled shouldn't be drawn in place of the error"
		);

		editor.active_document_mut().network_interface.set_input(&layer_content, original_content, &[]);
		send_update(&mut editor);
		assert_eq!(drawn_and_errored(&mut editor).await, (true, false));
	}

	#[tokio::test]
	async fn thumbnails_wait_for_a_graph_that_fails_to_compile() {
		/// Lets the runtime handle what was sent and gives back whether the layer's thumbnail is left to render.
		async fn thumbnail_stale(editor: &mut EditorTestUtils, layer: NodeId) -> bool {
			editor.runtime.update();
			editor.runtime.run().await;
			editor.dispatch(Message::Wake);
			editor.runtime.thumbnails.is_stale(layer)
		}

		let mut editor = editor().await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap().to_node();
		editor.runtime.thumbnails.set_in_view(HashSet::from([layer]), HashSet::from([layer]));
		send_update(&mut editor);
		assert!(!thumbnail_stale(&mut editor, layer).await);

		// A new device pixel ratio makes the thumbnail stale, but the network to render it from has yet to compile
		let (layer_content, original_content) = break_compile(&mut editor);
		send_update(&mut editor);
		thumbnail_stale(&mut editor, layer).await;
		send_render(&mut editor, 2.);
		assert!(thumbnail_stale(&mut editor, layer).await, "the thumbnail shouldn't render from the last network that compiled");

		editor.active_document_mut().network_interface.set_input(&layer_content, original_content, &[]);
		send_update(&mut editor);
		assert!(!thumbnail_stale(&mut editor, layer).await, "the thumbnail should render once the graph compiles");
	}

	#[tokio::test]
	async fn a_resource_that_loads_recompiles_the_unchanged_network() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
		use crate::messages::portfolio::document::utility_types::network_interface::OutputConnector;
		use crate::test_utils::test_prelude::{Color, PixelGrid};
		use graph_craft::application_io::resource::{DataSource, ResourceHash, ResourceId};
		use graphene_std::raster_nodes::std_nodes::image;

		/// Handles the message, lets the runtime compile and evaluate whatever it queued, and gives back whether it drew an image.
		async fn image_drawn_after(editor: &mut EditorTestUtils, message: impl Into<Message>) -> bool {
			editor.dispatch(message);
			editor.runtime.update();
			editor.runtime.run().await;
			let messages = editor.dispatch(Message::Wake);
			messages.contains(&FrontendMessage::UpdateRenderStatus { status: RenderStatus::Rendering })
		}

		let mut editor = editor().await;
		let document_id = editor.portfolio_message_handler().active_document_id.unwrap();
		editor.dispatch(ViewportMessage::Update {
			x: 0.,
			y: 0.,
			width: 100.,
			height: 100.,
			scale: 1.,
			inset: (0., 0.),
		});

		// The layer shows an 'Image' node whose image is known only by where to load it from
		let resource_id = ResourceId::new();
		let source = DataSource::Url("https://example.com/image.png".parse().unwrap());
		editor.active_document_mut().resources.registry.push_source_back(&resource_id, source.clone());
		let image_node = NodeId::new();
		let input = NodeInput::value(TaggedValue::Resource(resource_id), false);
		let template = resolve_proto_node_type(image::IDENTIFIER).unwrap().node_template_input_override([None, Some(input)]);
		editor.active_document_mut().network_interface.insert_node(image_node, template, &[]);
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.dispatch(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(image_node),
			input_connector: InputConnector::node_at_index(layer.to_node(), 1),
		});

		// Failing to load sends the network while the image has no data
		let failed = ResourceMessage::ResolveFailed { resource_id }.into();
		image_drawn_after(&mut editor, PortfolioMessage::DocumentPassMessage { document_id, message: failed }).await;

		let data: Arc<[u8]> = PixelGrid::new(2, 2, Color::BLACK).to_png().into();
		let hash = ResourceHash::from(data.as_ref());
		editor.dispatch(ResourceStorageMessage::Store { data });
		let resolved = ResourceMessage::Resolved { resource_id, source, hash }.into();
		assert!(image_drawn_after(&mut editor, PortfolioMessage::DocumentPassMessage { document_id, message: resolved }).await);
	}

	/// Feeds the document's layer from an 'Image' node with a missing resource and evaluates the graph. Returns the node.
	async fn evaluate_missing_image(editor: &mut EditorTestUtils) -> NodeId {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
		use crate::messages::portfolio::document::utility_types::network_interface::OutputConnector;
		use graph_craft::application_io::resource::ResourceId;
		use graphene_std::raster_nodes::std_nodes::image;

		let image_node = NodeId::new();
		let missing_image = NodeInput::value(TaggedValue::Resource(ResourceId::new()), false);
		let template = resolve_proto_node_type(image::IDENTIFIER).unwrap().node_template_input_override([None, Some(missing_image)]);
		editor.active_document_mut().network_interface.insert_node(image_node, template, &[]);
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.dispatch(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(image_node),
			input_connector: InputConnector::node_at_index(layer.to_node(), 1),
		});

		send_update(editor);
		editor.runtime.update();
		editor.runtime.run().await;
		assert!(evaluated(editor));

		image_node
	}

	async fn assert_missing_resource_error(new_compiler: bool, is_expected: impl Fn(&(dyn std::error::Error + Send + Sync + 'static)) -> bool) {
		use crate::messages::preferences::PreferencesMessage;

		let mut editor = editor().await;
		editor.dispatch(PreferencesMessage::NewCompiler { enabled: new_compiler });
		let image_node = evaluate_missing_image(&mut editor).await;

		let errors = editor.portfolio_message_handler_mut().executor.take_evaluation_errors().unwrap();
		let traced_through_image = errors.iter().any(|(error, trace)| is_expected(error) && trace.iter().flatten().any(|path| **path == [image_node]));
		assert!(traced_through_image, "{errors:?}");
	}

	/// The text and progress shown at the right end of the status bar.
	fn status_bar_info(editor: &EditorTestUtils) -> String {
		format!("{:?}", editor.editor.dispatcher.message_handlers.layout_message_handler.layout(LayoutTarget::StatusBarInfo))
	}

	#[tokio::test]
	async fn a_failed_node_shows_in_the_status_bar_and_is_found_in_the_graph() {
		let mut editor = editor().await;
		assert!(!status_bar_info(&editor).contains("Failed"));

		let image_node = evaluate_missing_image(&mut editor).await;
		assert!(status_bar_info(&editor).contains("1 Node Failed"));

		editor.dispatch(DocumentMessage::ShowIncompleteNodesInGraph { cause: IncompleteCause::Failed });
		let document = editor.active_document();
		assert!(document.is_graph_overlay_open());
		assert_eq!(document.network_interface.selected_nodes().selected_nodes_ref(), &[image_node]);
	}

	/// The Layers panel selects within the document's network while the graph can be showing a nested one.
	#[tokio::test]
	async fn a_failed_node_is_selected_in_the_network_already_shown_while_the_layers_panel_is_active() {
		use crate::messages::portfolio::utility_types::PanelType;

		let mut editor = editor().await;
		evaluate_missing_image(&mut editor).await;
		editor.dispatch(DocumentMessage::ShowIncompleteNodesInGraph { cause: IncompleteCause::Failed });
		editor.dispatch(NodeGraphMessage::MergeSelectedNodes);
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		editor.dispatch(DocumentMessage::ShowIncompleteNodesInGraph { cause: IncompleteCause::Failed });
		let network_path = editor.active_document().breadcrumb_network_path().to_vec();
		assert_eq!(network_path.len(), 1, "the graph should show the subgraph holding the failed node");

		editor.dispatch(DocumentMessage::SetActivePanel { active_panel: PanelType::Layers });
		assert!(editor.active_document().selection_network_path().is_empty());
		editor.dispatch(DocumentMessage::ShowIncompleteNodesInGraph { cause: IncompleteCause::Failed });
		assert_eq!(editor.active_document().selection_network_path(), network_path);
		assert_eq!(
			editor
				.active_document()
				.network_interface
				.selected_nodes_in_nested_network(&network_path)
				.map(|nodes| nodes.selected_nodes_ref().len()),
			Some(1)
		);
	}

	#[tokio::test]
	async fn a_missing_resource_renders_with_an_error_traced_through_its_node() {
		use graphene_std::platform_application_io::MissingResourceError;

		assert_missing_resource_error(false, |error| error.is::<MissingResourceError>()).await;
	}

	#[tokio::test]
	async fn the_new_compiler_resolves_a_missing_resource_to_an_error_traced_through_its_node() {
		use graphene_std::platform_application_io::ResolveResourceError;

		assert_missing_resource_error(true, |error| matches!(error.downcast_ref::<ResolveResourceError>(), Some(ResolveResourceError::Missing(_)))).await;
	}

	#[tokio::test]
	async fn a_raster_export_shows_the_artwork_whatever_the_render_mode() {
		use crate::test_utils::test_prelude::{Color, PixelGrid};

		for render_mode in [RenderMode::Normal, RenderMode::Outline, RenderMode::SvgPreview] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			editor.handle_message(DocumentMessage::SetRenderMode { render_mode }).await;
			editor.draw_rect(0., 0., 100., 100.).await;

			send_export(&mut editor, FileType::Png);
			editor.runtime.update();
			editor.runtime.run().await;

			let png = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerSaveFile { content, .. } => Some(content),
				_ => None,
			});
			let Some(png) = png else { panic!("the export in {render_mode:?} should save a PNG") };

			let image = PixelGrid::from_encoded(&png).expect("the export should be a valid PNG");
			let center = image.data[(image.height / 2 * image.width + image.width / 2) as usize];
			assert_eq!(center, Color::WHITE, "the export in {render_mode:?} should show the rectangle's fill");
		}
	}

	#[tokio::test]
	async fn a_pdf_export_saves_a_pdf_document() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		send_export(&mut editor, FileType::Pdf);
		editor.runtime.update();
		editor.runtime.run().await;

		let saved = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
			FrontendMessage::TriggerSaveFile { name, content, .. } => Some((name, content)),
			_ => None,
		});
		let Some((name, content)) = saved else { panic!("the export should save a file") };

		assert!(name.ends_with(".pdf"), "the file should be named as a PDF: {name}");
		assert!(content.starts_with(b"%PDF-"), "the file should hold a PDF document");
	}

	#[tokio::test]
	async fn a_pdf_export_of_all_artboards_gives_each_artboard_its_own_page() {
		use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
		use crate::messages::tool::utility_types::ToolType;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Two differently sized artboards, named for their pages' bookmarks
		for (index, [left, top, right, bottom]) in [[200., 0., 400., 100.], [500., 50., 600., 300.]].into_iter().enumerate() {
			editor.drag_tool(ToolType::Artboard, left, top, right, bottom, ModifierKeys::empty()).await;
			let artboard = editor.get_selected_layer().await.expect("the drawn artboard should be selected");
			editor
				.handle_message(NodeGraphMessage::SetDisplayName {
					node_id: artboard.to_node(),
					network_path: Vec::new(),
					alias: format!("Page {}", index + 1),
					skip_adding_history_step: false,
				})
				.await;
		}

		// Pages follow the artboards from the top of the Layers panel down, so the last one drawn comes first
		let document = editor.active_document();
		let pages: Vec<_> = (document.artboard_names().into_iter())
			.map(|(layer, name)| {
				let [min, max] = document.metadata().bounding_box_document(layer).unwrap();
				(name, (max - min) * 0.75)
			})
			.collect();
		assert_eq!(pages.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["Page 2", "Page 1"]);

		let media_boxes_of_export = async |editor: &mut EditorTestUtils, bounds| {
			send_export_of(editor, FileType::Pdf, bounds);
			editor.runtime.update();
			editor.runtime.run().await;
			let content = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerSaveFile { content, .. } => Some(String::from_utf8_lossy(&content).into_owned()),
				_ => None,
			});
			let content = content.expect("the export should save a file");
			let media_boxes: Vec<String> = content.split("/MediaBox[").skip(1).map(|rest| rest.split(']').next().unwrap_or_default().to_string()).collect();
			(media_boxes, content)
		};

		let (media_boxes, content) = media_boxes_of_export(&mut editor, ExportBounds::AllArtboards).await;
		let expected_media_boxes: Vec<String> = pages.iter().map(|(_, size)| format!("0 0 {} {}", size.x, size.y)).collect();
		assert_eq!(media_boxes, expected_media_boxes);
		for (name, _) in &pages {
			assert!(content.contains(&format!("/Title({name})")), "{name} should be bookmarked");
		}

		// All the artwork goes on one page
		let (media_boxes, _) = media_boxes_of_export(&mut editor, ExportBounds::AllArtwork).await;
		assert_eq!(media_boxes.len(), 1);
	}

	#[tokio::test]
	async fn a_pdf_export_draws_effects_as_images_the_gpu_renders() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use graphene_std::blending_nodes::effects::drop_shadow;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		let node_type = DefinitionIdentifier::ProtoNode(drop_shadow::IDENTIFIER);
		editor.handle_message(NodeGraphMessage::CreateNodeInLayerWithTransaction { node_type, layer }).await;

		// The export waits for the render node to read the image of the shadowed rectangle back into the PDF
		send_export(&mut editor, FileType::Pdf);
		let mut saved = None;
		for _ in 0..100 {
			editor.runtime.update();
			editor.runtime.run().await;
			saved = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerSaveFile { content, .. } => Some(content),
				_ => None,
			});
			if saved.is_some() {
				break;
			}
		}
		let Some(saved) = saved else { panic!("the export never finished") };

		assert!(saved.starts_with(b"%PDF-"), "the file should hold a PDF document");
		let embeds_image = saved.windows(b"/Subtype/Image".len()).any(|window| window == b"/Subtype/Image");
		assert!(embeds_image, "the shadowed rectangle should be an image the GPU rendered");
	}

	#[tokio::test]
	async fn an_svg_export_draws_effects_svg_filters_cannot_carry_out_as_images_the_gpu_renders() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use graphene_std::blending_nodes::effects::drop_shadow;
		use graphene_std::raster_nodes::adjustments::black_and_white;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		// Following a shadow, Black & White can't fold into the paints, and no SVG filter mixes the channels as it does, so the rectangle is drawn as an image the GPU renders of it
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		for node in [drop_shadow::IDENTIFIER, black_and_white::IDENTIFIER] {
			let node_type = DefinitionIdentifier::ProtoNode(node);
			editor.handle_message(NodeGraphMessage::CreateNodeInLayerWithTransaction { node_type, layer }).await;
		}

		// The export waits for the render node to read the image back into the SVG
		send_export(&mut editor, FileType::Svg);
		let mut saved = None;
		for _ in 0..100 {
			editor.runtime.update();
			editor.runtime.run().await;
			saved = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerSaveFile { content, .. } => Some(content),
				_ => None,
			});
			if saved.is_some() {
				break;
			}
		}
		let Some(saved) = saved else { panic!("the export never finished") };

		let svg = String::from_utf8(saved.into_vec()).expect("the export should be SVG text");
		assert!(svg.contains("data:image/png;base64,"), "the image should be embedded: {svg}");
		assert!(!svg.contains("deferred-image"), "the markup standing in for the image should be replaced: {svg}");
	}

	#[tokio::test]
	async fn an_svg_export_of_a_generator_settles_once_its_image_is_read_back() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, OutputConnector};
		use graphene_std::raster::PixelGrid;
		use graphene_std::raster::color::Color;

		// A Mandelbrot layer, made from an image layer by feeding the fractal into its content instead, over a rectangle framing the export
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 64., 64.).await;
		editor.create_raster_image(PixelGrid::new(1, 1, Color::BLACK), None).await;
		let layer = editor.get_selected_layer().await.expect("the pasted image should be selected").to_node();
		let mandelbrot = NodeId::new();
		editor.dispatch(NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(mandelbrot),
			node_type: DefinitionIdentifier::ProtoNode(graphene_std::raster_nodes::std_nodes::mandelbrot::IDENTIFIER),
			xy: None,
			add_transaction: true,
		});
		editor.dispatch(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(mandelbrot),
			input_connector: InputConnector::node_at_index(layer, 1),
		});
		editor.eval_graph_until_finished().await.expect("the graph evaluates");

		// The evaluation the readback wakes draws the same placeholders again, so the image it read back fills them and the export finishes
		send_export(&mut editor, FileType::Svg);
		let mut saved = None;
		for _ in 0..100 {
			editor.runtime.update();
			editor.runtime.run().await;
			saved = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerSaveFile { content, .. } => Some(content),
				_ => None,
			});
			if saved.is_some() {
				break;
			}
		}
		let Some(saved) = saved else { panic!("the export never finished") };

		let svg = String::from_utf8(saved.into_vec()).expect("the export should be SVG text");
		assert!(!svg.contains("deferred-image"), "the fractal's image should fill its placeholder: {svg}");

		// The embedded image is the fractal's render rather than the 1x1 image it replaced
		use base64::Engine;
		let Some(encoded) = svg.split("data:image/png;base64,").nth(1).and_then(|rest| rest.split('"').next()) else {
			panic!("the fractal's image should be embedded: {svg}")
		};
		let png = base64::engine::general_purpose::STANDARD.decode(encoded).expect("the embedded image should be base64");
		let image = image::load_from_memory(&png).expect("the embedded image should be a PNG");
		assert!(image.width() > 1 && image.height() > 1, "the embedded image is {}x{}", image.width(), image.height());
	}

	#[tokio::test]
	async fn exporting_a_graph_that_fails_to_compile_says_it_failed() {
		let mut editor = editor().await;
		break_compile(&mut editor);

		send_export(&mut editor, FileType::Png);
		editor.runtime.update();
		editor.runtime.run().await;

		let messages = editor.dispatch(Message::Wake);
		let shows_dialog = messages.iter().any(|message| matches!(message, FrontendMessage::DisplayDialog { .. }));
		assert!(shows_dialog, "the export should show why it saved nothing");
	}

	fn rectangle_node(editor: &EditorTestUtils) -> NodeId {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use graphene_std::vector::generator_nodes::rectangle;

		let interface = &editor.active_document().network_interface;
		let nodes = interface.document_network().nodes.keys().copied();
		let reference = Some(DefinitionIdentifier::ProtoNode(rectangle::IDENTIFIER));
		nodes.into_iter().find(|node_id| interface.reference(node_id, &[]) == reference).unwrap()
	}

	fn set_layer_visible(editor: &mut EditorTestUtils, visible: bool) {
		let layer = editor.active_document().metadata().all_layers().next().unwrap().to_node();
		editor.active_document_mut().network_interface.set_visibility(&layer, &[], visible);
	}

	fn compiled_nodes(editor: &EditorTestUtils, graph: &GraphHandle) -> HashMap<Vec<NodeId>, NodeKey> {
		let network = editor.active_document().network_interface.document_network().clone();
		editor.runtime.compiled_keys(graph, &network)
	}

	fn first_export(editor: &EditorTestUtils) -> GraphHandle {
		let (_, _, graph) = editor.runtime.exports.first().expect("the export's network should be inserted");
		graph.clone()
	}

	#[tokio::test]
	async fn an_export_shows_the_network_it_was_sent_with_whatever_was_sent_after_it() {
		let mut editor = editor().await;

		set_layer_visible(&mut editor, false);
		send_export(&mut editor, FileType::Svg);
		set_layer_visible(&mut editor, true);
		send_update(&mut editor);

		editor.runtime.update();
		editor.runtime.run().await;
		let messages = editor.dispatch(Message::Wake);
		let exported = messages.iter().find_map(|message| match message {
			FrontendMessage::TriggerSaveFile { content, .. } => Some(String::from_utf8(content.clone().into_vec()).unwrap()),
			_ => None,
		});
		assert!(exported.is_some_and(|svg| !svg.contains("<path")), "the export should leave out the rectangle hidden when it was sent");
		assert!(drawn(&messages) && shows_the_layer(&editor), "the update sent after the export should be drawn");
	}

	#[tokio::test]
	async fn an_export_is_sized_for_the_moment_exported_rather_than_the_one_on_the_canvas() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_proto_node_type};
		use graphene_std::animation::animation_time;
		use graphene_std::vector::generator_nodes::rectangle;

		// The rectangle is as many units wide as the animation is seconds in
		let mut editor = editor().await;
		let interface = &mut editor.active_document_mut().network_interface;
		let rectangle_reference = Some(DefinitionIdentifier::ProtoNode(rectangle::IDENTIFIER));
		let rectangle_node = interface
			.document_network()
			.nodes
			.keys()
			.copied()
			.find(|node_id| interface.reference(node_id, &[]) == rectangle_reference)
			.unwrap();
		let time_node = NodeId::new();
		let template = resolve_proto_node_type(animation_time::IDENTIFIER).unwrap().default_node_template();
		interface.insert_node(time_node, template, &[]);
		interface.set_input(&InputConnector::node(rectangle_node, rectangle::WidthInput), NodeInput::node(time_node, 0), &[]);

		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		let mut exported_width = async |animation_time: f64| {
			let portfolio = editor.portfolio_message_handler_mut();
			let document_id = portfolio.active_document_id.unwrap();
			let document = &portfolio.documents[&document_id];
			let export_config = ExportConfig {
				name: "export".to_string(),
				file_type: FileType::Svg,
				scale_factor: 1.,
				animation_time,
				..Default::default()
			};
			portfolio.executor.submit_document_export(document, document_id, export_config).unwrap();

			// The artwork is measured first, then exported
			let mut saved = None;
			for _ in 0..100 {
				run(&mut editor).await;
				saved = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
					FrontendMessage::TriggerSaveFile { content, .. } => Some(String::from_utf8(content.into_vec()).unwrap()),
					_ => None,
				});
				if saved.is_some() {
					break;
				}
			}
			let svg = saved.expect("the export should save a file");
			let width = svg.split_once(" width=\"").and_then(|(_, rest)| rest.split_once('"')).unwrap().0;
			width.parse::<f64>().unwrap()
		};

		let (early, late) = (exported_width(100.).await, exported_width(400.).await);
		assert!((late - early - 300.).abs() < 1.5, "{early} units wide after 100 seconds and {late} after 400");
	}

	#[tokio::test]
	async fn an_export_leaves_what_the_viewport_shows_as_it_is() {
		let mut editor = editor().await;
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		set_layer_visible(&mut editor, false);
		send_export(&mut editor, FileType::Svg);
		send_request(&mut editor);
		run(&mut editor).await;
		let messages = editor.dispatch(Message::Wake);
		let exported = messages.iter().find_map(|message| match message {
			FrontendMessage::TriggerSaveFile { content, .. } => Some(String::from_utf8(content.clone().into_vec()).unwrap()),
			_ => None,
		});
		assert!(exported.is_some_and(|svg| !svg.contains("<path")), "the export should show the document as the editor has it");
		assert!(drawn(&messages) && shows_the_layer(&editor), "the export changed the network the viewport shows");
	}

	#[tokio::test]
	async fn an_export_shows_the_node_previewed_in_the_document() {
		let mut editor = editor().await;
		let below = editor.active_document().metadata().all_layers().next().unwrap().to_node();
		editor.draw_ellipse(0., 0., 100., 100.).await;
		editor.active_document_mut().network_interface.toggle_preview(below, &[]);

		send_export(&mut editor, FileType::Svg);
		run(&mut editor).await;
		let exported = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
			FrontendMessage::TriggerSaveFile { content, .. } => Some(String::from_utf8(content.into_vec()).unwrap()),
			_ => None,
		});
		assert!(
			exported.is_some_and(|svg| svg.matches("<path").count() == 1),
			"the export should show the previewed layer without the one above it"
		);
	}

	#[tokio::test]
	async fn an_export_runs_the_nodes_the_viewport_runs_for_the_same_document() {
		let mut editor = editor().await;
		send_update(&mut editor);
		run(&mut editor).await;
		let compiled = compiled_nodes(&editor, &editor.runtime.viewport);

		send_export(&mut editor, FileType::Svg);
		editor.runtime.update();
		let exported = compiled_nodes(&editor, &first_export(&editor));
		assert!(!compiled.is_empty());
		assert_eq!(exported, compiled, "the export compiled a node of the document differently");
	}

	#[tokio::test]
	async fn a_node_an_export_inserted_before_its_network_update_still_gets_its_types() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
		use graphene_std::vector::bounding_box;

		let mut editor = editor().await;
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		let rectangle = rectangle_node(&editor);
		let content = InputConnector::node_at_index(editor.active_document().metadata().all_layers().next().unwrap().to_node(), 1);
		let node = NodeId::new();
		let template = resolve_proto_node_type(bounding_box::IDENTIFIER).unwrap().default_node_template();
		let network_interface = &mut editor.active_document_mut().network_interface;
		network_interface.insert_node(node, template, &[]);
		network_interface.set_input(&InputConnector::node_at_index(node, 0), NodeInput::node(rectangle, 0), &[]);
		network_interface.set_input(&content, NodeInput::node(node, 0), &[]);

		send_export(&mut editor, FileType::Svg);
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);
		assert!(editor.active_document().network_interface.resolved_types.types.contains_key([node].as_slice()));
	}

	#[tokio::test]
	async fn a_copied_group_runs_the_nodes_the_viewport_runs_for_the_layers_in_it() {
		use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;

		let mut editor = editor().await;
		let group_folder_type = GroupFolderType::Layer;
		editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);
		let compiled = compiled_nodes(&editor, &editor.runtime.viewport);

		editor.dispatch(ClipboardMessage::CopyLayers);
		editor.runtime.update();
		let copied = compiled_nodes(&editor, &first_export(&editor));
		assert!(!copied.is_empty(), "the copy should compile nodes of the document");
		assert!(copied.iter().all(|(path, key)| compiled.get(path) == Some(key)), "the copy compiled a node of the document differently");
	}

	async fn copied_svg(editor: &mut EditorTestUtils) -> Option<String> {
		use crate::messages::portfolio::ingest::utility_types::TransferData;

		editor.dispatch(ClipboardMessage::CopyLayers);
		let mut runs = 0;
		loop {
			run(editor).await;
			let written = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerClipboardWrite { content } => Some(content),
				_ => None,
			});
			if let Some(content) = written {
				return content.0.into_iter().find_map(|item| match item.data {
					TransferData::Svg(svg) => Some(svg),
					_ => None,
				});
			}
			runs += 1;
			assert!(runs < 100_000, "the copied layers never reached the clipboard");
		}
	}

	#[tokio::test]
	async fn a_copy_shows_the_copied_layers_while_another_node_is_previewed() {
		let mut editor = editor().await;
		let below = editor.active_document().metadata().all_layers().next().unwrap().to_node();
		editor.draw_ellipse(200., 200., 300., 300.).await;
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		let unpreviewed = copied_svg(&mut editor).await;
		editor.active_document_mut().network_interface.toggle_preview(below, &[]);
		let previewed = copied_svg(&mut editor).await;
		assert!(unpreviewed.as_ref().is_some_and(|svg| svg.contains("<path")));
		assert_eq!(previewed, unpreviewed, "the preview replaced what the copy shows");
	}

	#[tokio::test]
	async fn a_parked_export_holds_back_nothing_sent_after_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		add_traced_noise_layer(&mut editor).await;

		send_export(&mut editor, FileType::Svg);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);
		assert!(!editor.runtime.exports.is_empty(), "the export took a single evaluation");

		let last = last_request(&editor);
		set_layer_visible(&mut editor, false);
		send_update(&mut editor);
		run(&mut editor).await;
		assert_ne!(last_request(&editor), last, "the parked export held back the request sent after it");
		assert!(evaluated(&mut editor), "the request sent after the parked export was not evaluated");
	}

	#[tokio::test]
	async fn an_export_that_finishes_after_what_was_sent_after_it_is_still_saved() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		add_traced_noise_layer(&mut editor).await;

		send_export(&mut editor, FileType::Svg);
		editor.runtime.update();
		editor.runtime.run().await;
		assert!(!editor.runtime.exports.is_empty(), "the export took a single evaluation");

		send_update(&mut editor);
		let mut saved = false;
		let mut runs = 0;
		while !editor.runtime.exports.is_empty() {
			editor.runtime.update();
			editor.runtime.run().await;
			saved |= exported(&mut editor);
			runs += 1;
			assert!(runs < 100_000, "the export never finished");
		}
		assert!(saved, "the export was lost");
	}

	#[tokio::test]
	async fn two_exports_sent_together_are_both_saved() {
		let mut editor = editor().await;
		send_export(&mut editor, FileType::Svg);
		send_export(&mut editor, FileType::Svg);
		run(&mut editor).await;

		let messages = editor.dispatch(Message::Wake);
		let saved = messages.iter().filter(|message| matches!(message, FrontendMessage::TriggerSaveFile { .. }));
		assert_eq!(saved.count(), 2);
	}

	#[tokio::test]
	async fn a_failed_export_leaves_the_frame_that_follows_it_shown() {
		let mut editor = editor().await;
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		send_export(&mut editor, FileType::Svg);
		let id = *editor.portfolio_message_handler().executor.exports.keys().next().unwrap();
		let result = Box::new(ExecutionResult::Error(EvaluationErrors(Box::new([]))));
		editor.runtime.sender.send(NodeGraphUpdate::Export { id, result }).unwrap();
		let frame = RenderOutputType::Texture(crate::test_utils::gpu_executor().request_texture(UVec2::ONE));
		let messages = respond_to_last_request(&mut editor, ExecutionResult::Value(rendered(frame)));
		let shows_dialog = messages.iter().any(|message| matches!(message, FrontendMessage::DisplayDialog { .. }));
		assert!(shows_dialog, "the export should say it failed");
		assert!(!failed(&messages), "the failed export marked the viewport's render as failed");
		assert!(drawn(&messages), "the frame that followed the failed export was dropped");
	}

	#[tokio::test]
	async fn an_export_answered_behind_a_failed_frame_is_still_saved() {
		let mut editor = editor().await;
		send_update(&mut editor);
		run(&mut editor).await;
		editor.dispatch(Message::Wake);

		send_export(&mut editor, FileType::Svg);
		let failed_frame = ExecutionResponse {
			execution_id: last_request(&editor).unwrap(),
			result: ExecutionResult::Error(EvaluationErrors(Box::new([]))),
			responses: VecDeque::new(),
			dropped_thumbnails: Vec::new(),
			observations: HashMap::new(),
			progress: Vec::new(),
		};
		editor.runtime.sender.send(NodeGraphUpdate::ExecutionResponse(Box::new(failed_frame))).unwrap();
		let id = *editor.portfolio_message_handler().executor.exports.keys().next().unwrap();
		let result = Box::new(ExecutionResult::Value(rendered(empty_svg())));
		editor.runtime.sender.send(NodeGraphUpdate::Export { id, result }).unwrap();

		let messages = editor.dispatch(Message::Wake);
		let saved = messages.iter().any(|message| matches!(message, FrontendMessage::TriggerSaveFile { .. }));
		assert!(failed(&messages), "the frame should be reported as failed");
		assert!(saved, "the export answered behind the failed frame was dropped");
	}

	#[tokio::test]
	async fn cutting_a_layer_still_being_traced_writes_its_svg_once_the_trace_is_done() {
		use crate::messages::portfolio::ingest::utility_types::TransferData;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		add_traced_noise_layer(&mut editor).await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		send_update(&mut editor);
		let mut runs = 0;
		while editor.active_document().metadata().bounding_box_document(layer).is_none() {
			run(&mut editor).await;
			editor.dispatch(Message::Wake);
			runs += 1;
			assert!(runs < 100_000, "the trace never drew a shape");
		}

		editor.dispatch(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });
		editor.dispatch(ClipboardMessage::CutLayers);
		assert_eq!(editor.active_document().metadata().all_layers().count(), 0, "the layer should be cut");
		run(&mut editor).await;
		assert!(!editor.runtime.exports.is_empty(), "the copy took a single evaluation");

		let mut written = None;
		runs = 0;
		while written.is_none() {
			run(&mut editor).await;
			written = editor.dispatch(Message::Wake).into_iter().find_map(|message| match message {
				FrontendMessage::TriggerClipboardWrite { content } => Some(content),
				_ => None,
			});
			runs += 1;
			assert!(runs < 100_000, "the cut layer never reached the clipboard");
		}
		let svg = written.iter().flat_map(|content| &content.0).find_map(|item| match &item.data {
			TransferData::Svg(svg) => Some(svg.as_str()),
			_ => None,
		});
		assert!(svg.is_some_and(|svg| svg.contains("<path")), "the SVG should hold the shapes traced from the cut layer");
	}

	#[tokio::test]
	async fn a_layer_copied_out_of_an_artboard_is_framed_in_the_space_the_artboard_gives_it() {
		use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
		use crate::messages::tool::utility_types::ToolType;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Artboard, 100., 50., 300., 250., ModifierKeys::empty()).await;
		editor.draw_rect(120., 80., 160., 130.).await;
		let layer = editor.get_selected_layer().await.expect("the drawn rectangle should be selected");

		let document = editor.active_document();
		let metadata = document.metadata();
		let artboard = layer.parent(metadata).expect("the rectangle should be in the artboard");
		assert!(document.network_interface.is_artboard(&artboard.to_node(), &[]));
		let [artboard_min, _] = metadata.bounding_box_document(artboard).expect("the artboard has bounds");
		let [min, max] = metadata.bounding_box_document_with_stroke_and_effects(layer).expect("the rectangle has bounds");
		assert!(artboard_min.length() > 1., "the artboard should be away from the origin");

		let (_, [framed_min, framed_max]) = copied_layers(&document.network_interface, &[layer]).expect("the rectangle should be copied");
		assert!(framed_min.abs_diff_eq(min - artboard_min, 1e-6), "{framed_min} should leave out where the artboard is");
		assert!(framed_max.abs_diff_eq(max - artboard_min, 1e-6), "{framed_max} should leave out where the artboard is");
	}

	/// Feeds the rectangle into an 'Add' node, which takes numbers, so the graph compiles but fails to type check.
	fn break_type_check(editor: &mut EditorTestUtils) {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
		use graphene_std::math_nodes::add;

		let rectangle = rectangle_node(editor);
		let content = InputConnector::node_at_index(editor.active_document().metadata().all_layers().next().unwrap().to_node(), 1);
		let add_node = NodeId::new();
		let template = resolve_proto_node_type(add::IDENTIFIER).unwrap().default_node_template();
		let network_interface = &mut editor.active_document_mut().network_interface;
		network_interface.insert_node(add_node, template, &[]);
		network_interface.set_input(&InputConnector::node_at_index(add_node, 0), NodeInput::node(rectangle, 0), &[]);
		network_interface.set_input(&content, NodeInput::node(add_node, 0), &[]);
	}

	#[tokio::test]
	async fn a_network_that_fails_to_type_check_leaves_no_output_and_keeps_the_last_one_that_did() {
		let mut editor = editor().await;
		send_update(&mut editor);
		run(&mut editor).await;
		let rectangle = [rectangle_node(&editor)];
		let compiled = editor.runtime.executor.node_at(&editor.runtime.viewport, &rectangle).expect("the network should compile");

		break_type_check(&mut editor);
		send_update(&mut editor);
		run(&mut editor).await;
		assert!(!editor.runtime.executor.is_compiled(&editor.runtime.viewport), "a rectangle should not type check as a number");
		let kept = editor.runtime.executor.node_at(&editor.runtime.viewport, &rectangle);
		assert_eq!(kept, Some(compiled), "the last network that compiled should stay alive");
	}

	#[tokio::test]
	async fn a_layer_hidden_and_shown_again_finds_its_nodes_again() {
		let mut editor = editor().await;
		let rectangle = [rectangle_node(&editor)];
		let compiled = |editor: &EditorTestUtils| editor.runtime.executor.node_at(&editor.runtime.viewport, &rectangle);
		send_update(&mut editor);
		run(&mut editor).await;
		let before = compiled(&editor).expect("the rectangle should be compiled");

		for visible in [false, true] {
			set_layer_visible(&mut editor, visible);
			send_update(&mut editor);
			run(&mut editor).await;
		}
		assert_eq!(compiled(&editor), Some(before), "the rectangle should be found as the same node again");
	}

	#[tokio::test]
	async fn a_graph_settles_while_network_updates_keep_arriving() {
		let mut editor = editor().await;
		send_update(&mut editor);
		editor.runtime.update();
		editor.runtime.run().await;
		assert!(evaluated(&mut editor));

		let last = last_request(&editor);
		for _ in 0..3 {
			send_update(&mut editor);
			editor.runtime.async_runtime().spawn(SOURCE, Box::pin(async {}));
			editor.runtime.run().await;
			assert!(evaluated(&mut editor), "the finished task didn't evaluate the graph again");
			assert_eq!(last_request(&editor), last, "run read the request");
		}

		editor.runtime.update();
		assert_ne!(last_request(&editor), last);
		assert!(editor.runtime.receiver.try_recv().is_err(), "update left a request in the channel");
		editor.runtime.run().await;
		assert!(evaluated(&mut editor));
	}

	#[tokio::test]
	async fn several_network_updates_evaluate_once() {
		let mut editor = editor().await;
		for _ in 0..3 {
			send_update(&mut editor);
		}

		editor.runtime.update();
		editor.runtime.run().await;
		assert!(evaluated(&mut editor));

		editor.runtime.run().await;
		assert!(!evaluated(&mut editor), "the requests of the older network updates evaluated again");
	}

	/// A trace renders partial frames and shows its progress on its node until it is canceled, which keeps the shapes traced so far.
	#[tokio::test]
	async fn a_trace_shows_its_progress_until_it_is_canceled() {
		const START: u64 = 1000;

		let mut editor = EditorTestUtils::create();
		editor.dispatch_animation_frame(START);
		editor.new_document().await;
		let vectorize = add_traced_noise_layer(&mut editor).await;

		send_update_at(&mut editor, UVec2::splat(512));
		editor.runtime.update();
		editor.runtime.run().await;
		editor.dispatch(Message::Wake);
		assert!(editor.portfolio_message_handler_mut().executor.node_progress(&[vectorize]).is_some(), "the trace shows no progress");

		// The status bar leaves out work until it has gone on for a while
		assert!(!status_bar_info(&editor).contains("ProgressBar"), "the status bar shows brief work");
		editor.dispatch_animation_frame(START + RENDER_STATUS_DELAY_MILLISECONDS);
		assert!(status_bar_info(&editor).contains("Vectorize"), "the status bar doesn't show the trace");

		editor.dispatch(PortfolioMessage::CancelNodeWork { node_path: vec![vectorize] });
		editor.runtime.update();
		editor.runtime.run().await;
		editor.dispatch(Message::Wake);
		assert!(!status_bar_info(&editor).contains("ProgressBar"), "the status bar still shows the canceled trace");
		assert!(status_bar_info(&editor).contains("1 Node Stopped"), "the status bar doesn't show that the trace was stopped");
		assert!(!status_bar_info(&editor).contains("Failed"), "stopping the trace counts as a failure");
		assert!(
			editor.portfolio_message_handler_mut().executor.node_progress(&[vectorize]).is_none(),
			"the canceled trace still shows progress"
		);
	}

	#[test]
	fn a_preview_replaces_the_export_of_the_graph_being_compiled() {
		let previewed_node = NodeId(1);
		let exported_node = NodeId(2);
		let mut network = NodeNetwork {
			exports: vec![NodeInput::node(exported_node, 0)],
			nodes: [(previewed_node, DocumentNode::default()), (exported_node, DocumentNode::default())].into_iter().collect(),
			..Default::default()
		};

		document_overlay(
			&[(
				Vec::new(),
				RootNode {
					node_id: previewed_node,
					output_index: 0,
				},
			)],
			&[],
		)
		.prepare(&mut network);

		assert_eq!(network.exports.first().and_then(|export| export.as_node()), Some(previewed_node));
	}
}
