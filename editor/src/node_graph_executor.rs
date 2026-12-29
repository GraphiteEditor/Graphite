use crate::messages::frontend::utility_types::{ExportBounds, EyedropperPreviewImage, FileType, RenderStatus};
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::node_graph::utility_types::{IncompleteCause, NodeEvaluationError};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::layers_in_view::LayersInView;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeNetworkInterface, RootNode};
use crate::messages::prelude::*;
use crate::messages::tool::tool_messages::eyedropper_tool::EyedropperTarget;
use glam::{DAffine2, DVec2, UVec2};
use graph_craft::application_io::resource::ResourceRegistry;
use graph_craft::document::value::{RenderOutput, RenderOutputType, TaggedValue};
use graph_craft::document::{DocumentNodeImplementation, NodeId, NodeInput, NodeNetwork};
use graph_craft::list;
use graph_craft::proto::GraphErrors;
use graph_executor::DocumentOverlay;
use graph_ui::GraphUiConfig;
use graph_ui::scene::{GraphUiScene, GraphUiSceneEdit};
use graphene_std::application_io::{ExportFormat, RenderConfig, TimingInformation};
use graphene_std::bounds::RenderBoundingBox;
use graphene_std::color::SRGBA8;
use graphene_std::list::{Item, List};
use graphene_std::math::quad::Quad;
use graphene_std::registry::NODE_METADATA;
use graphene_std::renderer::{RenderMetadata, graphic_list_bounding_box};
use graphene_std::transform::Footprint;
use graphene_std::vector::{Vector, VectorGeometry, graphic_types, no_paths, path, paths_from_list_row_attributes};
use graphene_std::{ATTR_TRANSFORM, Artboard, ContextFeature, ContextOverrides, Graphic, NodeParameter, WorkStopped};
use interpreted_executor::dynamic_executor::ResolvedDocumentNodeTypesDelta;
use interpreted_executor::layer_paths::layer_content;
use std::any::Any;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use variable_types::ResolvedVariables;

#[cfg(test)]
mod recompile_tests;
mod runtime;
pub use graph_executor::stopped_while_running;
pub use runtime::*;

#[derive(Debug, Clone)]
pub struct ExecutionRequest {
	execution_id: u64,
	render_config: RenderConfig,
	graph_ui_config: Option<GraphUiConfig>,
}

pub struct ExecutionResponse {
	execution_id: u64,
	result: ExecutionResult,
	responses: VecDeque<FrontendMessage>,
	/// The layers whose thumbnails the runtime let go of, which it renders anew if they have content to show again.
	dropped_thumbnails: Vec<NodeId>,
	/// The latest result of each observation.
	observations: HashMap<ObservationKey, InspectResult>,
	/// The progress of each source with work in progress, by the path of the node owning the source.
	progress: Vec<(Vec<NodeId>, f64)>,
	/// The canvas the frame was presented to
	#[cfg(all(target_family = "wasm", feature = "wasm"))]
	viewport_canvas_info: Option<ViewportCanvasInfo>,
}

#[cfg(all(target_family = "wasm", feature = "wasm"))]
struct ViewportCanvasInfo {
	id: u64,
	resolution: DVec2,
}

/// Names an observation so it can be changed or stopped without touching the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ObservationKey {
	/// The node the Data panel inspects.
	DataPanel,
	/// The content of a 'Path' node, which is the geometry the Pen and Path tools edit.
	PathContent(NodeId),
	// TODO: Eventually remove this document upgrade code
	/// The "Fill" node whose geometry a gradient migration measures.
	FillMeasurement,
}

#[derive(Debug)]
pub enum ExecutionResult {
	Pending,
	Value(TaggedValue),
	/// A value computed from provisional data, which is evaluated again once that data is final.
	Partial(TaggedValue),
	Fallback(TaggedValue, EvaluationErrors),
	Error(EvaluationErrors),
	Panic(Box<dyn Any + Send>),
	/// The graph failed to compile, so nothing was evaluated.
	Uncompiled,
}

#[derive(Debug)]
pub struct EvaluationErrors(Box<[(Arc<dyn std::error::Error + Send + Sync>, NodeErrorTrace)]>);
pub type NodeErrorTrace = Box<[NodePaths]>;
pub type NodePaths = Box<[Box<[NodeId]>]>;

impl EvaluationErrors {
	pub(crate) fn iter(&self) -> impl Iterator<Item = (&(dyn std::error::Error + Send + Sync + 'static), &NodeErrorTrace)> {
		self.0.iter().map(|(error, trace)| (&**error, trace))
	}
}

impl std::fmt::Display for EvaluationErrors {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		// The alternate form spells out an error's chain of causes
		let messages: Vec<_> = self.iter().map(|(error, _)| format!("{error:#}")).collect();
		write!(f, "{}", messages.join("\n"))
	}
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct CompilationResponse {
	result: Result<(), String>,
	resolved_types: ResolvedDocumentNodeTypesDelta,
	node_graph_errors: GraphErrors,
	node_graph_warnings: GraphErrors,
}

pub enum NodeGraphUpdate {
	ExecutionResponse(Box<ExecutionResponse>),
	CompilationResponse(CompilationResponse),
	/// The viewport artwork's pixels around a sampled one.
	ArtworkSample {
		image: EyedropperPreviewImage,
		/// The color of the document at the sampled pixel, which can be transparent, or `None` beyond its artboards.
		color: Option<SRGBA8>,
		sample: ArtworkSample,
	},
	Thumbnails {
		responses: VecDeque<FrontendMessage>,
		document_id: DocumentId,
	},
	/// The latest result of each observation, sent outside an execution after one of them changed.
	Observations(HashMap<ObservationKey, InspectResult>),
	Export {
		id: u64,
		result: Box<ExecutionResult>,
	},
}

#[derive(Debug)]
pub struct NodeGraphExecutor {
	sender: Sender<GraphRuntimeRequest>,

	receiver: Receiver<NodeGraphUpdate>,
	current_execution_id: u64,
	futures: VecDeque<(u64, ExecutionContext)>,
	pending: Option<(u64, ExecutionContext)>,

	current_export_id: u64,
	exports: HashMap<u64, ExportTarget>,

	/// The document graph the runtime was last sent, or `None` if it holds some other network.
	sent: Option<SentGraph>,
	/// The 'Text' node evaluated without its text while that's edited on the canvas, which leaves the document as it is.
	hidden_text: Option<NodeId>,
	graph_ui_scene: GraphUiScene,
	new_compiler: bool,
	/// Full path from the root document network to the node currently being inspected by the Data panel, or empty if nothing is selected.
	previous_node_to_inspect: Vec<NodeId>,
	/// The context overrides the Data panel evaluates its inspected node with, reset when another node is inspected.
	inspect_context_overrides: ContextOverrides,
	/// The progress of the active document's nodes with work in progress, by their full path from the root network.
	node_progress: Vec<(Vec<NodeId>, f64)>,
	/// The document the runtime last sent a render's result for, even if it failed.
	last_rendered_document: Option<DocumentId>,
	/// The document with a latest render that is waiting on async work, if any.
	work_in_progress: Option<DocumentId>,
	/// Evaluation errors of the last evaluation, used in tests
	#[cfg(test)]
	evaluation_errors: Option<EvaluationErrors>,
	// TODO: Eventually remove this document upgrade code
	/// In-progress one-time pre-pass that converts legacy bounding-box-relative gradients to absolute space, if any.
	gradient_migration: Option<GradientMigration>,
	// TODO: Eventually remove this document upgrade code
	/// Documents whose gradient migration pass already ran this session, so entries that failed to measure
	/// (kept pending for a retry on the next open) don't re-run the pass on every render request.
	gradient_migration_attempted: HashSet<DocumentId>,
}

#[derive(Debug)]
struct SentGraph {
	document: DocumentId,
	/// The hash of the network together with the resources it resolves.
	graph_hash: u64,
	network_hash: u64,
	feed_epoch: u64,
	hidden_text: Option<NodeId>,
}

#[derive(Debug)]
enum ExportTarget {
	/// Saved to a file, starting in the folder of the document's own file if it has one.
	File(ExportConfig, Option<PathBuf>),
	Clipboard(u64),
	/// The document as it was when exported, evaluated to find how large the export has to be.
	Measurement(DocumentId, Box<DocumentMessageHandler>, ExportConfig),
}

#[derive(Debug, Clone)]
struct ExecutionContext {
	document_id: DocumentId,
	/// The view the render was asked for, which the footprints it reports back are measured in.
	document_to_viewport: DAffine2,
	// TODO: Eventually remove this document upgrade code
	/// Set when this execution is a gradient-migration measurement run, carrying the "Fill" node (addressed by its enclosing
	/// network path) and its original relative gradient. The evaluated geometry is read back from the inspect result to size the
	/// gradient; such runs never touch the visible artwork. Carrying the entry keeps a stale re-dispatched response paired with the fill it measured.
	measure_fill: Option<(Vec<NodeId>, NodeId, graphic_types::migrations::legacy::LegacyGradient)>,
}

// TODO: Eventually remove this document upgrade code
/// State for the deferred legacy-gradient migration: a queue of "Fill" nodes (each addressed by its enclosing network path)
/// whose decomposed gradient still needs its transform baked, each paired with its original relative gradient and measured
/// one at a time by redirecting the document export so even hidden/orphaned/nested branches evaluate.
#[derive(Debug, Clone)]
struct GradientMigration {
	document_id: DocumentId,
	remaining: VecDeque<(Vec<NodeId>, NodeId, graphic_types::migrations::legacy::LegacyGradient)>,
	resolution: UVec2,
	scale: f64,
}

impl NodeGraphExecutor {
	pub(crate) fn new(editor_wake: Wake) -> (Self, NodeRuntime) {
		let (request_sender, request_receiver) = std::sync::mpsc::channel();
		let (response_sender, response_receiver) = std::sync::mpsc::channel();
		let node_runtime = NodeRuntime::new(request_receiver, response_sender, editor_wake);

		let node_executor = Self {
			sender: request_sender,
			receiver: response_receiver,
			futures: Default::default(),
			pending: None,
			current_execution_id: 0,
			current_export_id: 0,
			exports: HashMap::new(),
			sent: None,
			hidden_text: None,
			new_compiler: false,
			graph_ui_scene: GraphUiScene::default(),
			previous_node_to_inspect: Vec::new(),
			inspect_context_overrides: ContextOverrides::default(),
			last_rendered_document: None,
			node_progress: Vec::new(),
			work_in_progress: None,
			#[cfg(test)]
			evaluation_errors: None,
			gradient_migration: None,
			gradient_migration_attempted: HashSet::new(),
		};
		(node_executor, node_runtime)
	}

	/// Execute the network by flattening it and creating a borrow stack.
	fn queue_execution(&mut self, render_config: RenderConfig, graph_ui_config: Option<GraphUiConfig>) -> u64 {
		let execution_id = self.current_execution_id;
		self.current_execution_id += 1;
		let request = ExecutionRequest {
			execution_id,
			render_config,
			graph_ui_config,
		};
		self.sender.send(GraphRuntimeRequest::ExecutionRequest(request)).expect("Failed to send generation request");

		execution_id
	}

	/// The progress of the work of the node at this full path from the root network, if it has work in progress.
	pub fn node_progress(&self, node_path: &[NodeId]) -> Option<f64> {
		self.node_progress.iter().find(|(path, _)| path == node_path).map(|(_, progress)| *progress)
	}

	/// The full path from the root network of the first node reporting the progress of its work, along with that progress.
	pub fn first_node_progress(&self) -> Option<(&[NodeId], f64)> {
		self.node_progress.first().map(|(path, progress)| (path.as_slice(), *progress))
	}

	/// Whether the document's latest render is waiting on async work, so a more complete one is still to come.
	pub fn is_work_in_progress(&self, document_id: DocumentId) -> bool {
		self.work_in_progress == Some(document_id)
	}

	/// Cancels the work in progress of the node at this full path from the root network.
	pub fn cancel_node_work(&self, node_path: Vec<NodeId>) {
		self.sender.send(GraphRuntimeRequest::Cancel(node_path)).expect("Failed to send the cancellation");
	}

	fn queue_export(
		&mut self,
		network: NodeNetwork,
		overlay: DocumentOverlay,
		resources: ResourceRegistry,
		variables: ResolvedVariables,
		render_config: RenderConfig,
		target: ExportTarget,
	) -> Result<(), String> {
		let id = self.current_export_id;
		self.current_export_id += 1;
		let request = GraphRuntimeRequest::Export {
			id,
			render_config,
			network,
			overlay,
			resources,
			variables,
		};
		self.sender.send(request).map_err(|e| e.to_string())?;
		self.exports.insert(id, target);

		Ok(())
	}

	pub fn use_new_compiler(&mut self, enabled: bool) -> bool {
		if self.new_compiler == enabled {
			return false;
		}
		if let Err(error) = self.sender.send(GraphRuntimeRequest::UseNewCompiler(enabled)) {
			log::error!("Failed to switch the graph compiler: {error}");
			return false;
		}

		self.new_compiler = enabled;
		self.sent = None;
		true
	}

	pub fn submit_overlays(&self, context: crate::messages::portfolio::document::overlays::utility_types::OverlayContext) {
		if let Err(error) = self.sender.send(GraphRuntimeRequest::RenderOverlays(context)) {
			log::error!("Failed to send the overlays: {error}");
		}
	}

	/// Asks for some of the viewport's artwork for the Eyedropper tool, or with `None` stops previewing it.
	pub fn submit_artwork_sample(&self, sample: Option<ArtworkSample>) {
		if let Err(error) = self.sender.send(GraphRuntimeRequest::SampleArtwork(sample)) {
			log::error!("Failed to request a sample of the artwork: {error}");
		}
	}

	pub fn submit_inspect_context_overrides(&mut self, overrides: ContextOverrides) {
		self.inspect_context_overrides = overrides;
		let Some(observation) = self.data_panel_observation() else { return };

		self.sender
			.send(GraphRuntimeRequest::Observe {
				key: ObservationKey::DataPanel,
				observation: Some(observation),
			})
			.expect("Failed to send the context overrides");
	}

	pub fn submit_clipboard_svg(&mut self, document: &DocumentMessageHandler, id: u64, layers: &[LayerNodeIdentifier]) -> Message {
		let no_svg = ClipboardMessage::Rendered { id, svg: None }.into();
		let Some((network, [min, max])) = copied_layers(&document.network_interface, layers) else {
			return no_svg;
		};

		let viewport = Footprint {
			resolution: (max - min).round().as_uvec2(),
			transform: DAffine2::from_translation(-min),
			..Default::default()
		};
		let render_config = RenderConfig {
			viewport,
			scale: 1.,
			export_format: ExportFormat::Svg,
			for_export: true,
			..Default::default()
		};

		let interface = &document.network_interface;
		let nested_previews: Vec<_> = interface.previewed_nodes().into_iter().filter(|(network_path, _)| !network_path.is_empty()).collect();
		let overlay = document_overlay(&nested_previews, &interface.layer_paths());
		let variables = interface.variables().raw_values();

		match self.queue_export(network, overlay, document.resources.registry.clone(), variables, render_config, ExportTarget::Clipboard(id)) {
			Ok(()) => Message::NoOp,
			Err(_) => no_svg,
		}
	}

	pub fn submit_thumbnails_in_view(&self, document: &DocumentMessageHandler, document_id: DocumentId) {
		// The runtime renders thumbnails from the network it has, which may still be another document's
		if self.sent.as_ref().is_none_or(|sent| sent.document != document_id) {
			return;
		}

		let layers = document.layers_in_view.all_in_view();
		let layers_panel = document.layers_in_view.layers_panel().clone();
		self.sender
			.send(GraphRuntimeRequest::ThumbnailsInView { layers, layers_panel, document_id })
			.expect("Failed to send the thumbnails in view");
	}

	/// Sets which 'Text' node of the next submitted document is evaluated without its text, which exports still include.
	pub fn hide_text(&mut self, text_node: Option<NodeId>) {
		self.hidden_text = text_node;
	}

	/// Update the cached network if necessary.
	fn update_node_graph(&mut self, document: &mut DocumentMessageHandler, document_id: DocumentId, node_to_inspect: Vec<NodeId>, ignore_hash: bool) -> Result<(), String> {
		let inspected_node_changed = self.previous_node_to_inspect != node_to_inspect;
		if inspected_node_changed {
			self.previous_node_to_inspect = node_to_inspect;
			self.inspect_context_overrides = ContextOverrides::default();
		}

		let network_hash = document.network_interface.network_hash();
		let graph_hash = network_hash.wrapping_add(document.resources.resolved_hash());
		let sent = self.sent.as_ref().filter(|sent| sent.document == document_id);
		if sent.is_none_or(|sent| sent.graph_hash != graph_hash || sent.hidden_text != self.hidden_text) || ignore_hash {
			let interface = &mut document.network_interface;
			let layers = interface.layer_paths();
			let overlay = with_hidden_text(document_overlay(&interface.previewed_nodes(), &layers), self.hidden_text);
			let thumbnails = match overlay.previews.is_empty() {
				true => thumbnail_sources(interface.document_network(), &layers),
				false => {
					let mut previewed = interface.document_network().clone();
					overlay.apply_previews(&mut previewed);
					thumbnail_sources(&previewed, &layers)
				}
			};

			let feed_epoch = interface.runtime_feed_epoch();
			let deltas = interface.take_runtime_deltas();
			let follows_feed = sent.is_some_and(|sent| sent.feed_epoch == feed_epoch);
			let changed_unrecorded = deltas.is_empty() && sent.is_none_or(|sent| sent.network_hash != network_hash);
			let source = if follows_feed && !changed_unrecorded {
				GraphSource::Deltas(deltas)
			} else {
				GraphSource::Network(interface.document_network().clone())
			};

			self.sent = Some(SentGraph {
				document: document_id,
				graph_hash,
				network_hash,
				feed_epoch,
				hidden_text: self.hidden_text,
			});

			let resources = document.resources.registry.clone();
			let variables = document.network_interface.variables().raw_values();

			self.sender
				.send(GraphRuntimeRequest::GraphUpdate(GraphUpdate {
					source,
					overlay,
					resources,
					variables,
					thumbnails,
					observations: self.observations(&document.network_interface),
				}))
				.map_err(|e| e.to_string())?;
		} else if inspected_node_changed {
			let observation = self.data_panel_observation();
			self.sender
				.send(GraphRuntimeRequest::Observe {
					key: ObservationKey::DataPanel,
					observation,
				})
				.map_err(|e| e.to_string())?;
		}

		Ok(())
	}

	/// What the Data panel reads back, if it inspects a node.
	fn data_panel_observation(&self) -> Option<Observation> {
		(!self.previous_node_to_inspect.is_empty()).then(|| Observation {
			node_path: self.previous_node_to_inspect.clone(),
			connector: ObservedConnector::Output,
			overrides: self.inspect_context_overrides.clone(),
		})
	}

	/// Every observation a graph update of the document starts with.
	fn observations(&self, network_interface: &NodeNetworkInterface) -> HashMap<ObservationKey, Observation> {
		let data_panel = self.data_panel_observation().map(|observation| (ObservationKey::DataPanel, observation));
		data_panel.into_iter().chain(path_content_observations(network_interface)).collect()
	}

	/// Adds an evaluate request for whatever current network is cached.
	#[allow(clippy::too_many_arguments)]
	pub(crate) fn submit_current_node_graph_evaluation(
		&mut self,
		document: &mut DocumentMessageHandler,
		document_id: DocumentId,
		viewport_resolution: UVec2,
		viewport_scale: f64,
		time: TimingInformation,
		pointer: DVec2,
		graph_ui_config: Option<GraphUiConfig>,
	) -> Result<Message, String> {
		let viewport = Footprint {
			transform: document.metadata().document_to_viewport,
			resolution: viewport_resolution,
			..Default::default()
		};
		let render_config = RenderConfig {
			viewport,
			scale: viewport_scale,
			time,
			pointer,
			export_format: graphene_std::application_io::ExportFormat::Raster,
			render_mode: document.render_mode,
			for_export: false,
			text_as_outlines: false,
			metadata: None,
		};

		// Execute the node graph
		let execution_id = self.queue_execution(render_config, graph_ui_config);

		self.futures.push_back((
			execution_id,
			ExecutionContext {
				document_id,
				document_to_viewport: viewport.transform,
				measure_fill: None,
			},
		));

		Ok(DeferMessage::SetGraphSubmissionIndex { execution_id }.into())
	}

	/// Evaluates a node graph, computing the entire graph
	#[allow(clippy::too_many_arguments)]
	pub fn submit_node_graph_evaluation(
		&mut self,
		document: &mut DocumentMessageHandler,
		document_id: DocumentId,
		viewport_resolution: UVec2,
		viewport_scale: f64,
		time: TimingInformation,
		node_to_inspect: Vec<NodeId>,
		ignore_hash: bool,
		pointer: DVec2,
		graph_ui_config: Option<GraphUiConfig>,
	) -> Result<Message, String> {
		self.update_node_graph(document, document_id, node_to_inspect, ignore_hash)?;
		self.submit_current_node_graph_evaluation(document, document_id, viewport_resolution, viewport_scale, time, pointer, graph_ui_config)
	}

	/// Exports the document, sized to fit what it shows at the moment being exported.
	/// The canvas may show another moment, so artwork that changes is evaluated once to be measured before it's evaluated for the export.
	pub fn submit_document_export(&mut self, document: &DocumentMessageHandler, document_id: DocumentId, export_config: ExportConfig) -> Result<(), String> {
		let interface = &document.network_interface;
		if !changes_over_time(interface.document_network()) {
			return self.submit_sized_export(document, export_config);
		}

		// The bounds of the layers don't depend on how many pixels are rendered
		let viewport = Footprint {
			resolution: UVec2::ONE,
			transform: DAffine2::IDENTITY,
			..Default::default()
		};
		let render_config = RenderConfig {
			viewport,
			scale: 1.,
			time: export_config.time(),
			export_format: ExportFormat::Raster,
			for_export: true,
			..Default::default()
		};
		let network = interface.document_network().clone();
		let overlay = document_overlay(&interface.previewed_nodes(), &interface.layer_paths());
		let resources = document.resources.registry.clone();
		let variables = document.network_interface.variables().raw_values();
		let target = ExportTarget::Measurement(document_id, Box::new(document.clone()), export_config);
		self.queue_export(network, overlay, resources, variables, render_config, target)
	}

	/// Gives up on the exports of a closed document that are still being measured, each of which holds a copy of it.
	pub fn drop_measurements(&mut self, document_id: DocumentId) {
		self.exports.retain(|_, target| !matches!(target, ExportTarget::Measurement(id, ..) if *id == document_id));
	}

	/// Exports the document, sized to fit the bounds its layers are known to have.
	fn submit_sized_export(&mut self, document: &DocumentMessageHandler, export_config: ExportConfig) -> Result<(), String> {
		let network = document.network_interface.document_network().clone();

		let export_format = match export_config.file_type {
			FileType::Svg => graphene_std::application_io::ExportFormat::Svg,
			FileType::Pdf => graphene_std::application_io::ExportFormat::Pdf {
				artboards_as_pages: export_config.bounds == ExportBounds::AllArtboards,
			},
			_ => graphene_std::application_io::ExportFormat::Raster,
		};

		// Calculate the bounding box of the region to be exported (artboard bounds always contribute).
		// `AllArtwork` and `Selection` expand layer bounds by the rendered stroke width and effects reach so strokes
		// and shadows drawn at render-time (without a `Solidify Stroke`) aren't clipped at the export canvas edge.
		let bounds = match export_config.bounds {
			ExportBounds::AllArtwork | ExportBounds::AllArtboards => document.network_interface.document_bounds_document_space_with_stroke_and_effects(true),
			ExportBounds::Selection => document.network_interface.selected_bounds_document_space_with_stroke_and_effects(true, &[]),
			ExportBounds::Artboard(id) => document.metadata().bounding_box_document(id),
		}
		.ok_or_else(|| "No bounding box".to_string())?;

		// The render divides by the scale, so it can't be zero
		let scale = export_config.scale_factor.max(f64::EPSILON);

		let resolution_in_document_space = bounds[1] - bounds[0];
		let export_resolution = resolution_in_document_space * scale;
		// At least one pixel each way, since an empty image can't be encoded
		let resolution = export_resolution.round().max(DVec2::ONE).as_uvec2();
		let transform = DAffine2::from_translation(bounds[0]).inverse();
		let viewport = Footprint {
			resolution,
			transform,
			..Default::default()
		};

		let render_config = RenderConfig {
			viewport,
			scale,
			time: export_config.time(),
			pointer: DVec2::ZERO,
			export_format,
			render_mode: graphene_std::vector::style::RenderMode::Normal,
			for_export: true,
			text_as_outlines: export_config.text_as_outlines,
			metadata: Some(graphene_std::application_io::ExportMetadata {
				title: export_config.name.clone(),
				artboard_names: document.artboards_with_given_names().filter_map(|(layer, name)| Some((layer.to_node(), name?))).collect(),
				area: Some(bounds),
			}),
		};

		let interface = &document.network_interface;
		let overlay = document_overlay(&interface.previewed_nodes(), &interface.layer_paths());
		let resources = document.resources.registry.clone();
		let variables = interface.variables().raw_values();

		let folder = document.path.as_ref().and_then(|path| path.parent()).map(|parent| parent.to_path_buf());

		self.queue_export(network, overlay, resources, variables, render_config, ExportTarget::File(export_config, folder))
	}

	pub(crate) fn last_rendered_document(&self) -> Option<DocumentId> {
		self.last_rendered_document
	}

	/// Applies the graph runtime's responses to the active document, giving back the layers whose thumbnails the runtime dropped meanwhile.
	pub fn poll_node_graph_evaluation(&mut self, document: &mut DocumentMessageHandler, document_id: DocumentId, responses: &mut VecDeque<Message>) -> Vec<NodeId> {
		// TODO: Eventually remove this document upgrade code
		// A gradient migration belongs to one document; if the active document changed away from it, cancel so its stale in-flight response is ignored and revisiting restarts a fresh pass
		if self.gradient_migration.as_ref().is_some_and(|migration| migration.document_id != document_id) {
			self.cancel_gradient_migration();
		}

		let mut all_dropped_thumbnails = Vec::new();
		let results = self.receiver.try_iter().collect::<Vec<_>>();
		for response in results {
			match response {
				NodeGraphUpdate::ExecutionResponse(execution_response) => {
					let ExecutionResponse {
						execution_id,
						result,
						responses: existing_responses,
						dropped_thumbnails,
						mut observations,
						progress,
						#[cfg(all(target_family = "wasm", feature = "wasm"))]
						viewport_canvas_info,
					} = *execution_response;
					all_dropped_thumbnails.extend(dropped_thumbnails.iter().copied());

					while let Some(&(queued_execution_id, _)) = self.futures.front() {
						if queued_execution_id < execution_id {
							self.futures.pop_front();
						} else {
							break;
						}
					}

					let execution_context = if self.futures.front().is_some_and(|&(queued_execution_id, _)| queued_execution_id == execution_id) {
						let (_, execution_context) = self.futures.pop_front().expect("the front was just checked");
						if execution_context.measure_fill.is_none() {
							self.pending = Some((execution_id, execution_context.clone()));
						}
						execution_context
					} else if let Some((rendered_execution_id, execution_context)) = &self.pending
						&& *rendered_execution_id == execution_id
					{
						execution_context.clone()
					} else {
						continue;
					};

					if execution_context.document_id != document_id {
						continue;
					}
					document.layers_in_view.forget_thumbnails(&dropped_thumbnails, responses);

					// TODO: Eventually remove this document upgrade code
					// Gradient-migration measurement runs only read back the fill's evaluated geometry; they never render to the artwork.
					// Apply only to the active document's in-progress migration, dropping responses left over from a document switch.
					if let Some(bake_target) = execution_context.measure_fill {
						if self.gradient_migration.as_ref().is_some_and(|migration| migration.document_id == document_id) {
							let measured = observations.remove(&ObservationKey::FillMeasurement);
							let inspect_result = matches!(result, ExecutionResult::Value(_) | ExecutionResult::Partial(_) | ExecutionResult::Fallback(..))
								.then_some(measured)
								.flatten();
							self.handle_gradient_measurement(document, document_id, bake_target, inspect_result, responses);
						}
						continue;
					}
					if !matches!(result, ExecutionResult::Pending) {
						self.last_rendered_document = Some(document_id);
					}

					#[cfg(all(target_family = "wasm", feature = "wasm"))]
					if let Some(canvas) = viewport_canvas_info {
						let placeholder = format!(
							r#"<foreignObject width="{}" height="{}"><div data-canvas-placeholder="{}" data-is-viewport="true"></div></foreignObject>"#,
							canvas.resolution.x, canvas.resolution.y, canvas.id,
						);
						let svg = format!("<svg>{placeholder}</svg>");
						responses.add(FrontendMessage::UpdateDocumentArtwork { svg });
					}

					responses.add(OverlaysMessage::Draw);

					// The deepest document node containing each source shows its progress
					let node_progress: Vec<_> = progress
						.into_iter()
						.filter_map(|(path, progress)| {
							let node_path = (1..=path.len()).rev().map(|length| &path[..length]).find(|path| is_document_node(document, path))?;
							Some((node_path.to_vec(), progress))
						})
						.collect();
					self.update_node_progress(node_progress, responses);
					self.work_in_progress = matches!(result, ExecutionResult::Pending | ExecutionResult::Partial(_)).then_some(document_id);

					// A pending graph keeps the last frame, and the errors shown with it; a provisional frame keeps the errors
					if !matches!(result, ExecutionResult::Pending | ExecutionResult::Partial(_)) {
						let errors = match &result {
							ExecutionResult::Fallback(_, errors) | ExecutionResult::Error(errors) => {
								let in_document = |path: &&[NodeId]| is_document_node(document, path);
								errors
									.iter()
									.flat_map(|(error, trace)| {
										let paths = trace
											.iter()
											.rev()
											.map(|paths| paths.iter().map(|path| &**path).filter(in_document).collect::<Vec<_>>())
											.find(|paths| !paths.is_empty())
											.unwrap_or_default();
										paths.into_iter().map(|node_path| NodeEvaluationError {
											node_path: node_path.to_vec(),
											message: error.to_string(),
											cause: if error.is::<WorkStopped>() { IncompleteCause::Stopped } else { IncompleteCause::Failed },
										})
									})
									.collect()
							}
							ExecutionResult::Pending | ExecutionResult::Value(_) | ExecutionResult::Partial(_) | ExecutionResult::Panic(_) | ExecutionResult::Uncompiled => Vec::new(),
						};
						responses.add(NodeGraphMessage::UpdateEvaluationErrors { errors });
					}
					responses.add(PortfolioMessage::RequestStatusBarInfoLayout);

					#[cfg(test)]
					{
						self.evaluation_errors = None;
					}
					let node_graph_output = match result {
						ExecutionResult::Pending => Ok(None),
						ExecutionResult::Value(value) | ExecutionResult::Partial(value) => Ok(Some(value)),
						ExecutionResult::Fallback(value, _errors) => {
							#[cfg(test)]
							{
								self.evaluation_errors = Some(_errors);
							}
							Ok(Some(value))
						}
						ExecutionResult::Error(errors) => {
							let message = errors.to_string();
							#[cfg(test)]
							{
								self.evaluation_errors = Some(errors);
							}
							Err(Some(message))
						}
						ExecutionResult::Panic(payload) => Err(Some(format!("Panicked: {}", runtime::panic_message(payload.as_ref())))),
						// The compile response already reported why
						ExecutionResult::Uncompiled => Err(None),
					};
					let node_graph_output = match node_graph_output {
						Ok(output) => output,
						Err(message) => {
							// Clear the click targets while the graph is in an un-renderable state
							document.network_interface.update_click_targets(HashMap::new(), HashSet::new());
							document.network_interface.update_outlines(HashMap::new());
							document.network_interface.update_vector_modify(HashMap::new());
							if let Some(message) = &message {
								log::error!("Node graph evaluation failed:\n{message}");
							}

							responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
							continue;
						}
					};

					// Thumbnails reach the frontend only for the layers it shows in view
					for response in existing_responses {
						match LayersInView::thumbnail_layer(&response) {
							Some(layer) => document.layers_in_view.receive_thumbnail(layer, response, responses),
							None => responses.add(response),
						}
					}
					document.network_interface.update_vector_modify(path_contents(&observations));

					if let Some(node_graph_output) = node_graph_output {
						self.process_node_graph_output(node_graph_output, execution_context.document_to_viewport, responses);
					}
					responses.add(DeferMessage::TriggerGraphRun {
						execution_id,
						document_id: execution_context.document_id,
					});

					// Update the Data panel on the frontend using the value of the inspect result.
					let inspect_result = observations.remove(&ObservationKey::DataPanel);
					if let Some(inspect_result) = (!self.previous_node_to_inspect.is_empty()).then_some(inspect_result).flatten() {
						// A render that began before another node was selected still has the previous one's data
						if inspect_result.node_path == self.previous_node_to_inspect {
							responses.add(DataPanelMessage::UpdateLayout {
								inspect_result: Box::new(inspect_result),
							});
						}
					} else {
						responses.add(DataPanelMessage::ClearLayout);
					}
				}
				NodeGraphUpdate::CompilationResponse(execution_response) => {
					let CompilationResponse {
						node_graph_errors,
						node_graph_warnings,
						result,
						resolved_types,
					} = execution_response;

					// TODO: Eventually remove this document upgrade code
					// The migration's temporary redirected-export compilations must not push types or a graph view to the frontend
					if self.gradient_migration.is_some() {
						if let Err(e) = &result {
							log::trace!("Gradient migration measurement compile: {e}");
						}
						continue;
					}

					if let Err(e) = &result {
						// Clear the click targets while the graph is in an un-renderable state

						document.network_interface.update_click_targets(HashMap::new(), HashSet::new());
						document.network_interface.update_outlines(HashMap::new());
						document.network_interface.update_vector_modify(HashMap::new());
						self.update_node_progress(Vec::new(), responses);
						self.work_in_progress = None;

						// The graph only shows errors tied to nodes, so the console gets the others
						#[cfg(not(test))]
						let error_to_console = node_graph_errors.is_empty();
						// For tests it is useful to put all errors in the stderr stream
						#[cfg(test)]
						let error_to_console = true;
						if error_to_console {
							log::error!("The node graph failed to compile:\n{e}");
						} else {
							log::trace!("{e}");
						}
					}

					responses.add(NodeGraphMessage::UpdateTypes {
						resolved_types,
						node_graph_errors,
						node_graph_warnings,
					});
					responses.add(PortfolioMessage::RequestStatusBarInfoLayout);

					if result.is_err() {
						responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
					}
				}
				NodeGraphUpdate::ArtworkSample {
					image: EyedropperPreviewImage { data, width, height },
					color,
					sample: ArtworkSample { target, pick, .. },
				} => {
					let data = data.into_vec();
					responses.add(match target {
						EyedropperTarget::ColorPicker => Message::from(ColorPickerMessage::EyedropperSample { data, width, height, color, pick }),
						EyedropperTarget::Primary | EyedropperTarget::Secondary => EyedropperToolMessage::PreviewImage {
							data,
							width,
							height,
							color,
							set_color_choice: pick.then_some(target),
						}
						.into(),
					});
				}
				NodeGraphUpdate::Observations(mut observations) => {
					if let Some(inspect_result) = observations.remove(&ObservationKey::DataPanel)
						&& inspect_result.node_path == self.previous_node_to_inspect
					{
						responses.add(DataPanelMessage::UpdateLayout {
							inspect_result: Box::new(inspect_result),
						});
					}
				}
				NodeGraphUpdate::Thumbnails {
					responses: thumbnails,
					document_id: thumbnails_document,
				} => {
					if thumbnails_document == document_id {
						Self::receive_thumbnails(document, thumbnails, responses);
					}
				}
				NodeGraphUpdate::Export { id: export_id, result } => self.receive_export(export_id, *result, responses),
			}
		}

		all_dropped_thumbnails
	}

	/// Stores the active document's node progress and refreshes the Properties panel when it changed.
	fn update_node_progress(&mut self, node_progress: Vec<(Vec<NodeId>, f64)>, responses: &mut VecDeque<Message>) {
		if self.node_progress != node_progress {
			self.node_progress = node_progress;
			responses.add(InspectorMessage::Refresh);
		}
	}

	fn receive_thumbnails(document: &mut DocumentMessageHandler, thumbnails: VecDeque<FrontendMessage>, responses: &mut VecDeque<Message>) {
		for thumbnail in thumbnails {
			match LayersInView::thumbnail_layer(&thumbnail) {
				Some(layer) => document.layers_in_view.receive_thumbnail(layer, thumbnail, responses),
				None => responses.add(thumbnail),
			}
		}
	}

	// TODO: Eventually remove this document upgrade code
	/// Kick off the one-time pre-pass converting legacy bounding-box gradients to absolute space, or no-op if already running.
	/// Returns false when the render should proceed normally instead: the pass already ran this session, so any entries still
	/// pending are unmeasurable ones kept to retry on the next open.
	pub(crate) fn drive_gradient_migration(&mut self, document: &mut DocumentMessageHandler, document_id: DocumentId, resolution: UVec2, scale: f64, responses: &mut VecDeque<Message>) -> bool {
		if self.gradient_migration_attempted.contains(&document_id) {
			return false;
		}

		match &self.gradient_migration {
			// Already running for this document
			Some(migration) if migration.document_id == document_id => return true,
			// A different document's migration is in progress; cancel it so this one can run (the other restarts when revisited)
			Some(_) => self.gradient_migration = None,
			None => {}
		}

		// Snapshot the queue but leave `pending_gradient_bbox_bake` populated, so subsequent render requests keep deferring here (and hit the guard above); each entry is removed from the document as its bake lands.
		let remaining: VecDeque<(Vec<NodeId>, NodeId, graphic_types::migrations::legacy::LegacyGradient)> = document.pending_gradient_bbox_bake.iter().cloned().collect();
		let Some((first_network_path, first_fill, first_gradient)) = remaining.front().cloned() else {
			return false;
		};

		self.gradient_migration = Some(GradientMigration {
			document_id,
			remaining,
			resolution,
			scale,
		});
		self.dispatch_gradient_measurement(document, document_id, first_network_path, first_fill, first_gradient, resolution, scale, responses);

		true
	}

	pub fn update_graph_ui(&mut self, change: impl FnOnce(&mut GraphUiSceneEdit)) -> bool {
		let mut edit = std::mem::take(&mut self.graph_ui_scene).edit();
		change(&mut edit);
		let (scene, delta) = edit.finish();
		self.graph_ui_scene = scene;

		let changed = !delta.is_empty();
		if changed {
			self.sender.send(GraphRuntimeRequest::GraphUi(delta)).expect("Failed to send the graph UI delta");
		}
		changed
	}

	// TODO: Eventually remove this document upgrade code
	/// Run the graph with its export chain redirected down to the (possibly nested) Fill at `network_path`/`fill_node_id`
	/// (so its branch evaluates even when hidden or orphaned) and that node inspected, so its evaluated geometry returns
	/// in the execution response without touching the visible artwork.
	#[allow(clippy::too_many_arguments)]
	fn dispatch_gradient_measurement(
		&mut self,
		document: &mut DocumentMessageHandler,
		document_id: DocumentId,
		network_path: Vec<NodeId>,
		fill_node_id: NodeId,
		gradient: graphic_types::migrations::legacy::LegacyGradient,
		resolution: UVec2,
		scale: f64,
		responses: &mut VecDeque<Message>,
	) {
		let mut network = document.network_interface.document_network().clone();

		// On this throwaway clone, redirect each level's export down to the Fill, un-hiding the Fill and its enclosing subnetworks so it's measured as a real Fill rather than a passthrough.
		// But upstream generators keep their visibility, so a hidden one intentionally contributes no geometry.
		let full_path: Vec<NodeId> = network_path.iter().copied().chain(std::iter::once(fill_node_id)).collect();
		if let Err(error) = network.inline_definitions() {
			log::error!("Gradient migration: could not inline the document's network definitions: {error}; dropping the pending gradient bake of fill node {fill_node_id:?}");
			remove_pending_gradient_bake(document, &network_path, fill_node_id);
			self.advance_gradient_migration(document, document_id, responses);
			return;
		}
		if !redirect_export_chain(&mut network, &full_path, 0) {
			// The fill was deleted or is otherwise unreachable, so drop its stale entry instead of retrying it on every open
			log::warn!("Gradient migration: could not redirect the document network's export chain to fill node {fill_node_id:?}; dropping its pending gradient bake");
			remove_pending_gradient_bake(document, &network_path, fill_node_id);
			self.advance_gradient_migration(document, document_id, responses);
			return;
		}

		let layers = document.network_interface.layer_paths();
		let thumbnails = thumbnail_sources(&network, &layers);
		let overlay = document_overlay(&[], &layers);
		self.sent = None;

		let resources = document.resources.registry.clone();
		let fill_measurement = Observation {
			node_path: full_path,
			connector: ObservedConnector::Output,
			overrides: ContextOverrides::default(),
		};
		let variables = document.network_interface.variables().raw_values();
		if self
			.sender
			.send(GraphRuntimeRequest::GraphUpdate(GraphUpdate {
				source: GraphSource::Network(network),
				overlay,
				resources,
				thumbnails,
				variables,
				observations: HashMap::from([(ObservationKey::FillMeasurement, fill_measurement)]),
			}))
			.is_err()
		{
			log::error!("Gradient migration: failed to send measurement graph update");
			self.advance_gradient_migration(document, document_id, responses);
			return;
		}

		let viewport = Footprint {
			transform: document.metadata().document_to_viewport,
			resolution,
			..Default::default()
		};
		let render_config = RenderConfig {
			viewport,
			scale,
			time: Default::default(),
			pointer: DVec2::ZERO,
			export_format: ExportFormat::Svg,
			render_mode: document.render_mode,
			for_export: false,
			text_as_outlines: false,
			metadata: None,
		};
		let execution_id = self.queue_execution(render_config, None);
		self.futures.push_back((
			execution_id,
			ExecutionContext {
				document_id,
				document_to_viewport: viewport.transform,
				measure_fill: Some((network_path, fill_node_id, gradient)),
			},
		));
	}

	// TODO: Eventually remove this document upgrade code
	/// Bake the just-measured fill's gradient transform into absolute space using its evaluated geometry, then advance the queue.
	fn handle_gradient_measurement(
		&mut self,
		document: &mut DocumentMessageHandler,
		document_id: DocumentId,
		bake_target: (Vec<NodeId>, NodeId, graphic_types::migrations::legacy::LegacyGradient),
		inspect_result: Option<InspectResult>,
		responses: &mut VecDeque<Message>,
	) {
		let (network_path, fill_node_id, gradient) = bake_target;

		// Ignore a stale response whose fill is no longer the one being measured (a re-dispatch after a document switch can leave two measurements in flight for the same entry)
		let is_current = self
			.gradient_migration
			.as_ref()
			.and_then(|migration| migration.remaining.front())
			.is_some_and(|(front_path, front_fill, _)| *front_fill == fill_node_id && *front_path == network_path);
		if !is_current {
			return;
		}

		match inspect_result.and_then(|result| result.data).and_then(|data| measure_fill_geometry(&data)) {
			Some((bounding_box, item_transform)) => {
				// Skip the bake if the user already placed this gradient themselves, but drop the now-superseded entry either way
				if fill_transform_unbaked(document, &network_path, fill_node_id) {
					let absolute_gradient = gradient.to_absolute(bounding_box, item_transform);
					let gradient_transform = absolute_gradient.transform * absolute_gradient.to_transform();
					let has_transform_input = InputConnector::node(fill_node_id, graphene_std::vector::fill::HasTransformInput);
					let transform_input = InputConnector::node(fill_node_id, graphene_std::vector::fill::TransformInput);
					document
						.network_interface
						.set_input(&has_transform_input, NodeInput::value(TaggedValue::Bool(true), false), &network_path);
					document
						.network_interface
						.set_input(&transform_input, NodeInput::value(TaggedValue::DAffine2(gradient_transform), false), &network_path);
				}

				// The transform is settled, so its entry no longer needs to persist for a retry on the next open
				remove_pending_gradient_bake(document, &network_path, fill_node_id);
			}
			// Leave the entry pending so the next open retries it
			None => log::warn!("Gradient migration could not measure geometry for fill node {fill_node_id:?}; leaving its transform unbaked and pending a retry on the next open"),
		}

		self.advance_gradient_migration(document, document_id, responses);
	}

	// TODO: Eventually remove this document upgrade code
	/// Move to the next queued fill, or finish the migration and trigger a normal render once the queue is empty.
	fn advance_gradient_migration(&mut self, document: &mut DocumentMessageHandler, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let next = self.gradient_migration.as_mut().and_then(|migration| {
			migration.remaining.pop_front();
			migration.remaining.front().cloned()
		});

		if let Some((next_network_path, next_fill, next_gradient)) = next {
			let (resolution, scale) = self.gradient_migration.as_ref().map(|migration| (migration.resolution, migration.scale)).unwrap_or((UVec2::ONE, 1.));
			self.dispatch_gradient_measurement(document, document_id, next_network_path, next_fill, next_gradient, resolution, scale, responses);
		} else {
			// Entries still pending failed to measure; they stay persisted for the next open while this marker stops re-runs this session
			self.cancel_gradient_migration();
			self.gradient_migration_attempted.insert(document_id);
			responses.add(NodeGraphMessage::RunDocumentGraph);
		}
	}

	// TODO: Eventually remove this document upgrade code
	/// Tear down the in-progress migration and clear the hash so the next normal render recompiles the real network.
	fn cancel_gradient_migration(&mut self) {
		self.gradient_migration = None;
		self.sent = None;
	}

	fn process_node_graph_output(&mut self, node_graph_output: TaggedValue, document_to_viewport: DAffine2, responses: &mut VecDeque<Message>) {
		let TaggedValue::RenderOutput(render_output) = node_graph_output else {
			log::error!("Invalid node graph output type: {node_graph_output:#?}");
			responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
			return;
		};

		match render_output.data {
			RenderOutputType::Svg { .. } => {
				log::error!("Invalid node graph output type: an SVG");
				responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
				return;
			}
			RenderOutputType::Texture { .. } => {}
			RenderOutputType::Buffer { width, height, .. } => {
				log::error!("Invalid node graph output type: a {width}×{height} pixel buffer");
				responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
				return;
			}
			RenderOutputType::Pdf { data } => {
				log::error!("Invalid node graph output type: a PDF document of {} bytes", data.len());
				responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error });
				return;
			}
		}

		let RenderMetadata {
			upstream_footprints,
			local_transforms,
			first_element_source_id,
			click_targets,
			outlines,
			group_layers,
			text_frames,
			clip_targets,
			vector_data,
			appearance_attributes,
			effects_reach,
			effects_frames,
			backgrounds: _,
		} = render_output.metadata;

		// Run these update state messages immediately
		responses.add(DocumentMessage::UpdateUpstreamTransforms {
			upstream_footprints,
			local_transforms,
			first_element_source_id,
			document_to_viewport,
		});
		responses.add(DocumentMessage::UpdateClickTargets { click_targets, group_layers });
		responses.add(DocumentMessage::UpdateOutlines { outlines });
		responses.add(DocumentMessage::UpdateTextFrames { text_frames });
		responses.add(DocumentMessage::UpdateClipTargets { clip_targets });
		responses.add(DocumentMessage::UpdateVectorData { vector_data });
		responses.add(DocumentMessage::UpdateAppearanceAttributes { appearance_attributes });
		responses.add(DocumentMessage::UpdateEffectsReach { effects_reach, effects_frames });
		responses.add(DocumentMessage::RenderScrollbars);
		responses.add(DocumentMessage::RenderRulers);
		responses.add(OverlaysMessage::Draw);

		responses.add(FrontendMessage::UpdateRenderStatus { status: RenderStatus::Rendering });
	}

	fn receive_export(&mut self, export_id: u64, result: ExecutionResult, responses: &mut VecDeque<Message>) {
		let Some(target) = self.exports.remove(&export_id) else { return };

		let failure = match (result, &target) {
			(ExecutionResult::Value(value) | ExecutionResult::Fallback(value, _), _) => {
				return match target {
					ExportTarget::File(export_config, folder) => self.process_export(value, export_config, folder, responses),
					ExportTarget::Clipboard(id) => {
						let svg = match value {
							TaggedValue::RenderOutput(RenderOutput {
								data: RenderOutputType::Svg { svg, .. },
								..
							}) => Some(svg),
							_ => None,
						};
						responses.add(ClipboardMessage::Rendered { id, svg });
					}
					ExportTarget::Measurement(_, mut measured, export_config) => {
						let sized = match value {
							TaggedValue::RenderOutput(RenderOutput { metadata, .. }) => {
								measured.network_interface.load_bounds_from_document_render(metadata);
								self.submit_sized_export(&measured, export_config)
							}
							_ => Err("The artwork could not be measured.".to_string()),
						};
						if let Err(description) = sized {
							let title = "Unable to export document".to_string();
							responses.add(DialogMessage::DisplayDialogError { title, description });
						}
					}
				};
			}
			(ExecutionResult::Error(errors), _) => Some(errors.to_string()),
			(ExecutionResult::Panic(payload), _) => Some(format!("Panicked: {}", runtime::panic_message(payload.as_ref()))),
			(ExecutionResult::Pending | ExecutionResult::Partial(_) | ExecutionResult::Uncompiled, _) => None,
		};
		if let Some(message) = &failure {
			log::error!("Node graph evaluation failed:\n{message}");
		}

		match target {
			ExportTarget::File(..) | ExportTarget::Measurement(..) => responses.add(DialogMessage::DisplayDialogError {
				title: "Unable to export document".to_string(),
				description: failure.unwrap_or_else(|| "The node graph has errors that prevent it from rendering.".to_string()),
			}),
			ExportTarget::Clipboard(id) => {
				responses.add(ClipboardMessage::Rendered { id, svg: None });
				if let Some(description) = failure {
					let title = "Unable to copy as SVG".to_string();
					responses.add(DialogMessage::DisplayDialogError { title, description });
				}
			}
		}
	}

	fn process_export(&self, node_graph_output: TaggedValue, export_config: ExportConfig, folder: Option<PathBuf>, responses: &mut VecDeque<Message>) {
		let ExportConfig {
			file_type,
			name,
			artboard_name,
			artboard_count,
			..
		} = export_config;

		let base_name = match (artboard_name, artboard_count) {
			(Some(artboard_name), count) if count > 1 => format!("{name} - {artboard_name}"),
			_ => name,
		};
		let name = format!("{base_name}.{}", file_type.extension());
		let filters = vec![file_type.file_filter()];

		match node_graph_output {
			TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Svg { svg, .. },
				..
			}) if file_type == FileType::Svg => {
				responses.add(FrontendMessage::TriggerSaveFile {
					name,
					folder,
					filters,
					content: svg.into_bytes().into(),
				});
			}
			TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Pdf { data }, ..
			}) if file_type == FileType::Pdf => {
				responses.add(FrontendMessage::TriggerSaveFile {
					name,
					folder,
					filters,
					content: data.into(),
				});
			}
			TaggedValue::RenderOutput(RenderOutput {
				data: RenderOutputType::Buffer { data, width, height },
				..
			}) if !file_type.is_vector() => {
				let content = match file_type.encode(width, height, data) {
					Ok(content) => content.into(),
					Err(description) => {
						responses.add(DialogMessage::DisplayDialogError {
							title: "Unable to export document".to_string(),
							description,
						});
						return;
					}
				};
				responses.add(FrontendMessage::TriggerSaveFile { name, folder, filters, content });
			}
			_ => {
				log::error!("Incorrect render type for exporting to {file_type:?}: {node_graph_output}");
			}
		}
	}
}

/// Whether the node at this full path from the root network exists in the document.
fn is_document_node(document: &DocumentMessageHandler, path: &[NodeId]) -> bool {
	path.split_last()
		.is_some_and(|(node, network)| document.network_interface.view(network).and_then(|view| view.node(node)).is_ok())
}

// TODO: Eventually remove this document upgrade code
/// Whether the fill node's `_has_transform` is still `false`, meaning its gradient placement has not yet been baked
/// (or set by the user), so a measured bake may safely be written.
fn fill_transform_unbaked(document: &DocumentMessageHandler, network_path: &[NodeId], fill_node_id: NodeId) -> bool {
	let Some(network) = document.network_interface.document_network().nested_network(network_path) else {
		return false;
	};
	let Some(node) = network.nodes.get(&fill_node_id) else { return false };
	matches!(
		node.input(graphene_std::vector::fill::HasTransformInput).and_then(|input| input.as_value()),
		Some(TaggedValue::Bool(false))
	)
}

// TODO: Eventually remove this document upgrade code
/// Remove a fill's entry from the document's persisted pending-bake list, either because its bake landed or because it is stale.
fn remove_pending_gradient_bake(document: &mut DocumentMessageHandler, network_path: &[NodeId], fill_node_id: NodeId) {
	if let Some(index) = document
		.pending_gradient_bbox_bake
		.iter()
		.position(|(path, node_id, _)| *node_id == fill_node_id && path == network_path)
	{
		document.pending_gradient_bbox_bake.remove(index);
	}
}

// TODO: Eventually remove this document upgrade code
/// Redirect the primary export at each level of `network` down through the subnetwork nodes named by `full_path` to the innermost node's `output_index`,
/// un-hiding each so its branch evaluates. Returns false if any step is missing or not a subnetwork.
pub(crate) fn redirect_export_chain(network: &mut NodeNetwork, full_path: &[NodeId], output_index: usize) -> bool {
	let Some((node_id, deeper_path)) = full_path.split_first() else { return true };

	let Some(export) = network.exports.first_mut() else { return false };
	*export = NodeInput::node(*node_id, if deeper_path.is_empty() { output_index } else { 0 });

	let Some(node) = network.nodes.get_mut(node_id) else { return false };
	node.visible = true;

	if deeper_path.is_empty() {
		return true;
	}
	match &mut node.implementation {
		DocumentNodeImplementation::Network(nested) => redirect_export_chain(nested, deeper_path, output_index),
		_ => false,
	}
}

pub(crate) fn document_overlay(previewed: &[(Vec<NodeId>, RootNode)], layers: &[Vec<NodeId>]) -> DocumentOverlay {
	DocumentOverlay {
		layers: layers.to_vec(),
		previews: previewed
			.iter()
			.map(|(network_path, root)| (network_path.clone(), NodeInput::node(root.node_id, root.output_index)))
			.collect(),
		..Default::default()
	}
}

fn with_hidden_text(mut overlay: DocumentOverlay, text_node: Option<NodeId>) -> DocumentOverlay {
	let no_text = || NodeInput::value(TaggedValue::String(String::new()), false);
	overlay
		.replaced_inputs
		.extend(text_node.map(|node_id| (node_id, graphene_std::text::text::TextInput::INDEX, no_text())));
	overlay
}

/// The node giving the content each layer's thumbnail shows, which is only what the layer adds if it extends the stack below it.
fn thumbnail_sources(network: &NodeNetwork, layers: &[Vec<NodeId>]) -> Vec<(NodeId, Vec<NodeId>)> {
	// O(layers * depth)
	let source = |layer: &Vec<NodeId>| Some((*layer.last()?, layer_content(layer, network)?.source(network)?));

	layers.iter().filter_map(source).collect()
}

/// Whether the network reads the time or the pointer's position, which differ between the canvas and an export.
fn changes_over_time(network: &NodeNetwork) -> bool {
	let node_metadata = NODE_METADATA.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
	let reads_change = |feature: &ContextFeature| matches!(feature, ContextFeature::ExtractRealTime | ContextFeature::ExtractAnimationTime | ContextFeature::ExtractPointerPosition);

	network.recursive_nodes().any(|(_, node, _)| {
		// Compiling the network puts a node that reads the time ahead of each input with an animation curve
		let is_animated = node.inputs.iter().any(|input| matches!(input.as_value(), Some(TaggedValue::AnimationCurve(_))));
		let reads_change = match &node.implementation {
			DocumentNodeImplementation::ProtoNode(identifier) => node_metadata.get(identifier).is_some_and(|metadata| metadata.context_features.iter().any(reads_change)),
			_ => false,
		};
		is_animated || reads_change
	})
}

fn copied_layers(interface: &NodeNetworkInterface, layers: &[LayerNodeIdentifier]) -> Option<(NodeNetwork, [DVec2; 2])> {
	let metadata = interface.document_metadata();
	let is_artboard = |layer: &LayerNodeIdentifier| interface.is_artboard(&layer.to_node(), &[]);
	let stack = match layers.iter().filter(|layer| is_artboard(layer)).count() {
		0 if layers.iter().all(|layer| interface.is_merge(&layer.to_node(), &[])) => list!(Graphic),
		artboards if artboards == layers.len() => list!(Artboard),
		_ => return None,
	};

	let mut network = interface.document_network().clone();
	let mut below = NodeInput::type_default(stack, true);
	let mut bounds = None;
	for &layer in layers {
		let mut node = network.nodes.get(&layer.to_node())?.clone();
		*node.inputs.first_mut()? = below;
		let copy = NodeId::new();
		network.nodes.insert(copy, node);
		below = NodeInput::node(copy, 0);

		let from_document = match metadata.upstream_footprints.contains_key(&layer.to_node()) {
			true => metadata.downstream_transform_to_document(layer).inverse(),
			false => DAffine2::IDENTITY,
		};
		let in_document = metadata.bounding_box_document_with_stroke_and_effects(layer);
		let own = in_document.map(|bounds| (from_document * Quad::from_box(bounds)).bounding_box());
		bounds = [bounds, own].into_iter().flatten().reduce(Quad::combine_bounds);
	}
	network.exports = vec![below];

	Some((network, bounds?))
}

// TODO: Eventually remove this document upgrade code
/// Turn a measured fill node's evaluated geometry into a `[0,1]² -> bounding box` affine plus the geometry's item transform.
fn measure_fill_geometry(data: &Arc<dyn Any + Send + Sync>) -> Option<(DAffine2, DAffine2)> {
	if let Some(list) = data.downcast_ref::<List<Vector>>() {
		let vector = list.element(0)?;
		let item_transform: DAffine2 = list.attribute_cloned_or_default(ATTR_TRANSFORM, 0);
		let paths = paths_from_list_row_attributes(list, 0).unwrap_or_else(|| no_paths());
		let bounds = vector.nonzero_bounding_box(paths);
		let bounding_box_affine = DAffine2::from_scale_angle_translation(bounds[1] - bounds[0], 0., bounds[0]);
		return Some((bounding_box_affine, item_transform));
	}
	if let Some(list) = data.downcast_ref::<List<Graphic>>() {
		let RenderBoundingBox::Rectangle(bounds) = graphic_list_bounding_box(list, DAffine2::IDENTITY) else {
			return None;
		};
		let bounding_box_affine = DAffine2::from_scale_angle_translation(bounds[1] - bounds[0], 0., bounds[0]);
		return Some((bounding_box_affine, DAffine2::IDENTITY));
	}
	None
}

fn path_content_observations(network_interface: &NodeNetworkInterface) -> impl Iterator<Item = (ObservationKey, Observation)> {
	let path_nodes = network_interface.node_paths_with_reference(&DefinitionIdentifier::ProtoNode(path::IDENTIFIER));

	path_nodes.into_iter().filter_map(|node_path| {
		let key = ObservationKey::PathContent(*node_path.last()?);
		let observation = Observation {
			node_path,
			connector: ObservedConnector::Input(path::ContentInput::INDEX),
			overrides: ContextOverrides::default(),
		};
		Some((key, observation))
	})
}

/// The incoming geometry of each 'Path' node, read from its observed content.
fn path_contents(observations: &HashMap<ObservationKey, InspectResult>) -> HashMap<NodeId, VectorGeometry> {
	observations
		.iter()
		.filter_map(|(key, result)| {
			let ObservationKey::PathContent(path_node) = *key else { return None };
			let value = result.data.as_ref()?;

			let geometry = match value.downcast_ref::<List<Vector>>() {
				Some(list) => VectorGeometry::new(list.element(0).cloned().unwrap_or_default(), paths_from_list_row_attributes(list, 0).cloned().unwrap_or_default()),
				None => VectorGeometry::from_item(value.downcast_ref::<Item<Vector>>()?),
			};
			Some((path_node, geometry))
		})
		.collect()
}

// Re-export for usage by tests in other modules
#[cfg(test)]
pub use test::Instrumented;

#[cfg(test)]
mod test {
	use super::*;
	use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
	use crate::test_utils::test_prelude::{self, NodeGraphLayer};
	use graph_craft::ProtoNodeIdentifier;
	use graph_craft::document::NodeNetwork;
	use graphene_std::NodeParameter;
	use graphene_std::list::Item;
	use test_prelude::LayerNodeIdentifier;

	impl NodeGraphExecutor {
		/// Allows the test runner to see if any more executions have been queued.
		pub fn current_execution_id(&self) -> u64 {
			self.current_execution_id
		}

		/// Allows the test runner to access last executions evaluation errors.
		pub fn take_evaluation_errors(&mut self) -> Option<EvaluationErrors> {
			self.evaluation_errors.take()
		}

		pub fn graph_ui_scene(&self) -> &GraphUiScene {
			&self.graph_ui_scene
		}

		/// Updates the network, giving back the paths of its proto nodes so tests can read what their inputs received.
		pub(crate) fn update_node_graph_instrumented(&mut self, document: &mut DocumentMessageHandler) -> Result<Instrumented, String> {
			self.sent = None;
			let mut network = document.network_interface.document_network().clone();
			network.inline_definitions().map_err(|error| error.to_string())?;
			let instrumented = Instrumented::new(&network);

			let layers = document.network_interface.layer_paths();
			let thumbnails = thumbnail_sources(&network, &layers);
			let overlay = with_hidden_text(document_overlay(&[], &layers), self.hidden_text);

			let resources = document.resources.registry.clone();
			let variables = document.network_interface.variables().raw_values();

			self.sender
				.send(GraphRuntimeRequest::GraphUpdate(GraphUpdate {
					source: GraphSource::Network(network),
					overlay,
					resources,
					variables,
					thumbnails,
					observations: self.observations(&document.network_interface),
				}))
				.map_err(|e| e.to_string())?;
			Ok(instrumented)
		}
	}

	/// The path of each proto node in an evaluated graph, by which tests read the values its inputs received.
	#[derive(Default)]
	pub struct Instrumented {
		protonodes_by_name: HashMap<ProtoNodeIdentifier, Vec<Vec<NodeId>>>,
	}

	impl Instrumented {
		/// Records the path of each proto node in the network and the networks nested in it.
		fn add(&mut self, network: &NodeNetwork, path: &mut Vec<NodeId>) {
			for (id, node) in &network.nodes {
				path.push(*id);
				match &node.implementation {
					DocumentNodeImplementation::Network(nested) => self.add(nested, path),
					DocumentNodeImplementation::ProtoNode(identifier) => self.protonodes_by_name.entry(identifier.clone()).or_default().push(path.clone()),
					_ => {}
				}
				path.pop();
			}
		}

		pub fn new(network: &NodeNetwork) -> Self {
			let mut instrumented = Self::default();
			instrumented.add(network, &mut Vec::new());
			instrumented
		}

		/// Reads the value an input of the proto node at this path received, if it has the `Output` type.
		/// Only the value types the Data panel can show come through.
		fn grab_input<Output: Clone + 'static>(path: &[NodeId], input_index: usize, runtime: &NodeRuntime) -> Option<Output> {
			let observation = Observation {
				node_path: path.to_vec(),
				connector: ObservedConnector::Input(input_index),
				overrides: ContextOverrides::default(),
			};
			runtime.observe(observation)?.downcast_ref::<Output>().cloned()
		}

		/// Grab all of the values of the input every time it occurs in the graph, downcast to the received `Output` type.
		/// A value whose type does not match `Output` is skipped, so a wrong `Output` yields an empty iterator rather than an error.
		pub fn grab_all_input<'a, Input: NodeParameter + 'a, Output: Clone + 'static>(&'a self, runtime: &'a NodeRuntime) -> impl Iterator<Item = Output> + 'a {
			self.protonodes_by_name
				.get(&Input::NODE_IDENTIFIER)
				.map_or([].as_slice(), |paths| paths.as_slice())
				.iter()
				.filter_map(|path| Self::grab_input::<Output>(path, Input::INDEX, runtime))
		}

		pub fn grab_protonode_input<Input: NodeParameter, Output: Clone + 'static>(&self, path: &[NodeId], runtime: &NodeRuntime) -> Option<Output> {
			Self::grab_input::<Output>(path, Input::INDEX, runtime)
		}

		/// Grabs a ranked input's received value as its bare element `Element`.
		/// A stored value materializes as an `Item<Element>` wire, so the input receives the whole cell and this unwraps its element.
		pub fn grab_ranked_input<Input: NodeParameter, Element: Clone + 'static>(&self, path: &[NodeId], runtime: &NodeRuntime) -> Option<Element> {
			Self::grab_input::<Item<Element>>(path, Input::INDEX, runtime).map(Item::into_element)
		}

		pub fn grab_input_from_layer<Input: NodeParameter, Output: Clone + 'static>(
			&self,
			layer: LayerNodeIdentifier,
			network_interface: &NodeNetworkInterface,
			runtime: &NodeRuntime,
		) -> Option<Output> {
			let node_graph_layer = NodeGraphLayer::new(layer, network_interface);
			let node = node_graph_layer.upstream_node_id_from_protonode(Input::NODE_IDENTIFIER)?;
			self.grab_protonode_input::<Input, Output>(&[node], runtime)
		}
	}

	#[tokio::test]
	async fn a_late_render_of_another_document_leaves_the_active_one_alone() {
		let mut editor = test_prelude::EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		editor.render_without_applying().await;
		let mut responses = editor.dispatch(PortfolioMessage::NewDocumentWithName { name: "Second".into() });
		responses.extend(editor.dispatch(Message::Wake));

		let status_updates = responses.iter().filter(|message| matches!(message, FrontendMessage::UpdateRenderStatus { .. })).count();
		assert_eq!(status_updates, 0, "the first document's render reported its status for the second");
	}
}
