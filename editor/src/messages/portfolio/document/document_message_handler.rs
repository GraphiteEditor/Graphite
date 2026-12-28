use super::DocumentHistory;
use super::guides::utility_types::Guide;
use super::guides::{guides_changed, stored_guides};
use super::node_graph::graph_ui::GraphUiPart;
use super::node_graph::{context_menus, document_node_definitions, node_inspector};
use super::rulers::{FrontendRuler, Ruler, ruler_interval};
use super::utility_types::error::EditorError;
use super::utility_types::layers_in_view::LayersInView;
use super::utility_types::misc::{ANGLE_STEP_MAX, ANGLE_STEP_MIN, GUIDE_SNAPPING_OPTION, GroupFolderType, SNAPPING_OPTION_GROUPS, SnappingOptionRow, SnappingState};
use super::utility_types::network_interface::{self, NodeNetworkInterface, TransactionStatus};
use super::utility_types::nodes::{CollapsedLayers, LayerStructureEntry, SelectedNodes};
use crate::application::{Environment, GRAPHITE_GIT_COMMIT_HASH, generate_uuid};
use crate::consts::{
	ASYMPTOTIC_EFFECT, BLEND_COUNT_PER_LAYER, COLOR_OVERLAY_GRAY, COLOR_OVERLAY_WHITE, CURVATURE_COMB_DEFAULT_SCALE, CURVATURE_COMB_MAX_SCALE, CURVATURE_COMB_MIN_SCALE, DEFAULT_DOCUMENT_NAME,
	FILE_EXTENSION, LAYER_INDENT_OFFSET, LEGACY_FILE_EXTENSION, NODE_CHAIN_WIDTH, SCALE_EFFECT, SCROLLBAR_SPACING,
};
use crate::messages::frontend::utility_types::FileFilter;
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::data_panel::{DataPanelMessageContext, DataPanelMessageHandler};
use crate::messages::portfolio::document::graph_operation::utility_types::{ModifyInputsContext, TransformIn};
use crate::messages::portfolio::document::inspector::inspector_message_handler::InspectorMessageContext;
use crate::messages::portfolio::document::node_graph::NodeGraphMessageContext;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::grid_overlays::{grid_overlay, overlay_options};
use crate::messages::portfolio::document::overlays::utility_functions::{WIREFRAME_OPACITY, layer_wireframes};
use crate::messages::portfolio::document::overlays::utility_types::{OverlaysType, OverlaysVisibilitySettings, Pivot};
use crate::messages::portfolio::document::utility_types::document_metadata::{DocumentMetadata, LayerNodeIdentifier};
use crate::messages::portfolio::document::utility_types::misc::{AlignAggregate, AlignAxis, FlipAxis, PTZ};
use crate::messages::portfolio::document::utility_types::network_interface::{
	ChainInsertionPoint, ChainNodeCopy, FlowType, InputConnector, NavigationMetadata, NodeTemplate, OutputConnector, ReconcileError, Reconciled,
};
use crate::messages::portfolio::history::utility_types::LineChange;
use crate::messages::portfolio::history::{Place, place};
use crate::messages::portfolio::utility_types::PanelType;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::edit_target::EditTarget;
use crate::messages::tool::common_functionality::graph_modification_utils::{self, get_blend_mode, get_clip_mode, get_fill, get_opacity};
use crate::messages::tool::common_functionality::snap_session::nudge_translation;
use crate::messages::tool::common_functionality::utility_functions::nudge_resize_bounds;
use crate::messages::tool::tool_messages::select_tool::SelectToolPointerKeys;
use crate::messages::tool::tool_messages::tool_prelude::Key;
use crate::messages::tool::utility_types::ToolType;
use crate::node_graph_executor::NodeGraphExecutor;
use document_container::AnyContainer;
use document_graph_storage::{Declarations, Registry, Rev};
use glam::{DAffine2, DVec2};
use graph_craft::application_io::resource::{ResourceHash, ResourceId, ResourceStorage};
use graph_craft::document::value::{TaggedValue, deserialize_replacing_null_floats_with_zero};
use graph_craft::document::{NodeId, NodeInput, NodeNetwork, OldNodeNetwork};
use graph_craft::list;
use graphene_std::Cover;
use graphene_std::color::SRGBA8;
use graphene_std::math::quad::Quad;
use graphene_std::path_bool_nodes::boolean_intersect;
use graphene_std::raster::{BlendMode, Color};
use graphene_std::vector::click_target::{ClickTarget, TargetArea};
use graphene_std::vector::graphic_types;
use graphene_std::vector::misc::dvec2_to_point;
use graphene_std::vector::style::{FillChoice, GradientStops, RenderMode};
use kurbo::{Affine, BezPath, Line, PathSeg};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The document attribute holding its name, shared so renames reach peers.
pub const DOCUMENT_NAME_ATTRIBUTE: &str = "name";

#[derive(ExtractField)]
pub struct DocumentMessageContext<'a> {
	pub document_id: DocumentId,
	pub environment: Environment,
	pub ipp: &'a InputPreprocessorMessageHandler,
	pub executor: &'a mut NodeGraphExecutor,
	pub current_tool: &'a ToolType,
	pub tool_edit_target: &'a EditTarget,
	pub active_tools: Option<&'a ToolMessageHandler>,
	pub preferences: &'a PreferencesMessageHandler,
	pub data_panel_open: bool,
	pub layers_panel_open: bool,
	pub inspector_open: bool,
	pub viewport: &'a ViewportMessageHandler,
	pub resource_storage: &'a ResourceStorageMessageHandler,
	pub fonts: &'a FontsMessageHandler,
}

/// The selection split by how it's duplicated and copied.
pub struct SelectionParts {
	/// The shallowest selected layers in the layer structure, which bring their content along.
	pub layers: Vec<LayerNodeIdentifier>,
	/// The selected reorderable nodes of other layers' chains, in the Layers panel's order.
	pub chain_nodes: Vec<NodeId>,
	/// Every other selected node, outside the content of the layers above.
	pub other_nodes: Vec<NodeId>,
}

/// How a person has the document shown, which is stored with it but doesn't count as changing it.
#[derive(Clone, Debug, PartialEq)]
struct StoredView {
	settings: std::collections::BTreeMap<String, document_graph_storage::Value>,
	/// How the network open in the node graph is shown.
	node_graph: Option<NavigationMetadata>,
}

#[derive(derivative::Derivative, serde::Serialize, serde::Deserialize, ExtractField)]
#[derivative(Clone, Debug)]
#[serde(default)]
pub struct DocumentMessageHandler {
	// ======================
	// Child message handlers
	// ======================
	//
	#[serde(skip)]
	pub navigation_handler: NavigationMessageHandler,
	#[serde(skip)]
	pub node_graph_handler: NodeGraphMessageHandler,
	#[serde(skip)]
	pub overlays_message_handler: OverlaysMessageHandler,
	#[serde(skip)]
	pub inspector_message_handler: InspectorMessageHandler,
	#[serde(skip)]
	pub data_panel_message_handler: DataPanelMessageHandler,

	// ============================================
	// Fields that are saved in the document format
	// ============================================
	//
	// Contains the NodeNetwork and acts as an interface to manipulate the NodeNetwork with custom setters in order to keep NetworkMetadata in sync
	pub network_interface: NodeNetworkInterface,
	/// Resources embedded in the document.
	#[serde(default, skip_serializing_if = "ResourceMessageHandler::is_empty")]
	pub resources: ResourceMessageHandler,
	/// Tracks which layer occurrences are collapsed in the Layers panel, keyed by tree path.
	#[serde(deserialize_with = "deserialize_collapsed_layers", default)]
	pub collapsed: CollapsedLayers,
	/// The node IDs whose section is collapsed in the Inspector.
	#[serde(default, alias = "properties_panel_collapsed_sections")]
	pub inspector_collapsed_sections: Vec<NodeId>,
	/// The input (if any) whose feeding chain a node's Inspector section shows within it, for each node where that differs from the default of a layer's chain input.
	#[serde(default)]
	pub inspector_expanded_input_chains: Vec<(NodeId, Option<usize>)>,
	/// The layer node IDs whose chain is expanded into a row per node in the Layers panel.
	#[serde(default)]
	pub layers_panel_expanded_chains: Vec<NodeId>,
	/// The full Git commit hash of the Graphite repository that was used to build the editor.
	/// We save this to provide a hint about which version of the editor was used to create the document.
	#[serde(skip_deserializing, default)]
	pub commit_hash: String,
	/// The current pan, tilt, and zoom state of the viewport's view of the document canvas.
	pub document_ptz: PTZ,
	/// The current mode that the user has set for rendering the document within the viewport.
	/// This is usually "Normal" but can be set to "Outline" or "Pixels" to see the canvas differently.
	pub render_mode: RenderMode,
	/// Sets whether or not all the viewport overlays should be drawn on top of the artwork.
	/// This includes tool interaction visualizations (like the transform cage and path anchors/handles), the grid, and more.
	pub overlays_visibility_settings: OverlaysVisibilitySettings,
	/// Sets whether or not the rulers should be drawn along the top and left edges of the viewport area.
	pub rulers_visible: bool,
	/// The current user choices for snapping behavior, including whether snapping is enabled at all.
	pub snapping_state: SnappingState,
	/// Sets whether or not the node graph is drawn (as an overlay) on top of the viewport area, or otherwise if it's hidden.
	pub graph_view_overlay_open: bool,
	/// The current opacity of the faded node graph background that covers up the artwork.
	pub graph_fade_artwork_percentage: f64,
	// TODO: Eventually remove this document upgrade code
	/// Fill nodes whose decomposed legacy gradient still awaits its bounding box measurement, each recorded as its enclosing
	/// network path, the node itself, and its original relative gradient. The deferred migration removes each entry as its bake lands.
	/// Transient migration state, but persisted in the saved document so unfinished bakes retry on the next open instead of losing placement.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub(crate) pending_gradient_bbox_bake: Vec<(Vec<NodeId>, NodeId, graphic_types::migrations::legacy::LegacyGradient)>,

	// =============================================
	// Fields omitted from the saved document format
	// =============================================
	//
	/// The name of the document, which is displayed in the tab and title bar of the editor.
	#[serde(skip)]
	pub name: String,
	/// The path of the to the document file.
	#[serde(skip)]
	pub(crate) path: Option<PathBuf>,
	/// Path to network currently viewed in the node graph overlay. This will eventually be stored in each panel, so that multiple panels can refer to different networks
	#[serde(skip)]
	breadcrumb_network_path: Vec<NodeId>,
	/// Path to network that is currently selected. Updated based on the most recently clicked panel.
	#[serde(skip)]
	selection_network_path: Vec<NodeId>,
	/// Undo/redo state over the `Gsd` working copy.
	#[serde(skip)]
	history: DocumentHistory,
	/// How many steps of history had been made as the last transaction started.
	#[serde(skip)]
	pub steps_before_transaction: usize,
	/// A past step shown in place of the current state, which it keeps to return to.
	#[serde(skip)]
	history_preview: Option<HistoryPreview>,
	/// The document's container in the document store. `None` for a document created this session until its store entry opens.
	#[serde(skip)]
	#[derivative(Debug = "ignore")]
	pub(crate) container: Option<AnyContainer>,
	/// Peer changes not yet applied, held until their declarations are cached.
	#[serde(skip)]
	pub(crate) pending_remote: document_format::RemoteChanges,
	/// Hash of the document snapshot that was most recently saved to disk by the user.
	#[serde(skip)]
	saved_hash: Option<u64>,
	/// The save underway, at most one at a time so an older save can't overwrite the file of a newer one.
	#[serde(skip)]
	#[derivative(Debug = "ignore")]
	save_underway: Option<SaveUnderway>,
	/// The save requests that wait for the save underway, each saving the document as it is by its turn.
	#[serde(skip)]
	waiting_saves: VecDeque<DocumentMessage>,
	/// Hash of the document snapshot that was most recently auto-saved to the IndexedDB storage that will reopen when the editor is reloaded.
	#[serde(skip)]
	auto_saved_hash: Option<u64>,
	/// Hash of all that the last autosave wrote, with node metadata included, and the view it stored. It's forgotten once anything else changes what's stored.
	#[serde(skip)]
	auto_saved_contents: Option<(u64, StoredView)>,
	/// The view when an autosave was last considered.
	#[serde(skip)]
	last_view: Option<StoredView>,
	/// The ID of the layer at the start of a range selection in the Layers panel.
	/// If the user clicks or Ctrl-clicks one layer, it becomes the start of the range selection and then Shift-clicking another layer selects all layers between the start and end.
	#[serde(skip)]
	layer_range_selection_reference: Option<LayerNodeIdentifier>,
	/// The ID of the chain node at the start of a range selection among a layer's chain node icons in the Layers panel, working like `layer_range_selection_reference`.
	#[serde(skip)]
	chain_node_range_selection_reference: Option<NodeId>,
	/// The layer under the pointer in the Layers panel, which gets a hover outline in the viewport.
	#[serde(skip)]
	layers_panel_hovered_layer: Option<LayerNodeIdentifier>,
	/// The layers in view in the Layers panel or the node graph, the only ones thumbnails are rendered for.
	#[serde(skip)]
	pub layers_in_view: LayersInView,
	/// The guide lines dragged out of the rulers, as last read from the document's storage.
	#[serde(skip)]
	pub guides: GuideMessageHandler,
	/// The zero coordinate of the rulers in document space, as dragged out of the corner where they meet. Kept with the view settings.
	#[serde(skip)]
	pub ruler_origin: DVec2,
	/// Where the zero coordinate of the rulers is shown while it's dragged, ahead of being set there.
	#[serde(skip)]
	ruler_origin_preview: Option<DVec2>,
	/// Whether or not the editor has executed the network to render the document yet. If this is opened as an inactive tab, it won't be loaded initially because the active tab is prioritized.
	#[serde(skip)]
	pub is_loaded: bool,
}

/// What a save's file holds, to tell whether the document was edited since.
#[derive(Clone)]
struct SaveUnderway {
	registry: Option<Registry>,
	/// Compared for a document without storage, though it misses some edits, like layer names.
	hash: u64,
	name: String,
	then_close: bool,
	/// Whether its file holds the whole document.
	is_whole: bool,
}

#[derive(Clone, Debug)]
struct HistoryPreview {
	rev: Rev,
	current: NodeNetworkInterface,
	current_guides: Vec<Guide>,
}

impl Default for DocumentMessageHandler {
	fn default() -> Self {
		Self {
			// ======================
			// Child message handlers
			// ======================
			navigation_handler: NavigationMessageHandler::default(),
			node_graph_handler: NodeGraphMessageHandler::default(),
			overlays_message_handler: OverlaysMessageHandler::default(),
			inspector_message_handler: InspectorMessageHandler::default(),
			data_panel_message_handler: DataPanelMessageHandler::default(),
			// ============================================
			// Fields that are saved in the document format
			// ============================================
			network_interface: default_document_network_interface(),
			resources: ResourceMessageHandler::default(),
			collapsed: CollapsedLayers::default(),
			inspector_collapsed_sections: Vec::new(),
			inspector_expanded_input_chains: Vec::new(),
			layers_panel_expanded_chains: Vec::new(),
			commit_hash: GRAPHITE_GIT_COMMIT_HASH.to_string(),
			document_ptz: PTZ::default(),
			render_mode: RenderMode::default(),
			overlays_visibility_settings: OverlaysVisibilitySettings::default(),
			rulers_visible: true,
			graph_view_overlay_open: false,
			snapping_state: SnappingState::default(),
			graph_fade_artwork_percentage: 80.,
			// TODO: Eventually remove this document upgrade code
			pending_gradient_bbox_bake: Vec::new(),
			// =============================================
			// Fields omitted from the saved document format
			// =============================================
			name: DEFAULT_DOCUMENT_NAME.to_string(),
			path: None,
			breadcrumb_network_path: Vec::new(),
			selection_network_path: Vec::new(),
			history: DocumentHistory::default(),
			steps_before_transaction: 0,
			history_preview: None,
			container: None,
			pending_remote: Default::default(),
			saved_hash: None,
			save_underway: None,
			waiting_saves: VecDeque::new(),
			auto_saved_hash: None,
			auto_saved_contents: None,
			last_view: None,
			layer_range_selection_reference: None,
			chain_node_range_selection_reference: None,
			layers_panel_hovered_layer: None,
			layers_in_view: LayersInView::default(),
			guides: GuideMessageHandler::default(),
			ruler_origin: DVec2::ZERO,
			ruler_origin_preview: None,
			is_loaded: false,
		}
	}
}

#[message_handler_data]
impl MessageHandler<DocumentMessage, DocumentMessageContext<'_>> for DocumentMessageHandler {
	fn process_message(&mut self, message: DocumentMessage, responses: &mut VecDeque<Message>, context: DocumentMessageContext) {
		let DocumentMessageContext {
			document_id,
			environment,
			ipp,
			executor,
			viewport,
			current_tool,
			tool_edit_target,
			active_tools,
			preferences,
			data_panel_open,
			layers_panel_open,
			inspector_open,
			resource_storage,
			fonts,
		} = context;

		let typing_text = active_tools.is_some_and(|tools| tools.tool_state.tool_data.active_tool().uncommitted_text().is_some());

		match message {
			// Sub-messages
			DocumentMessage::Guide(message) => {
				let context = GuideMessageContext {
					document_to_viewport: self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz),
					overlays_shown: self.guides_drawn(),
				};

				let settings_before = self.guides.settings.clone();
				self.guides.process_message(message, responses, context);
				if self.guides.settings != settings_before {
					self.view_settings_changed();
				}
			}
			DocumentMessage::Navigation(message) => {
				let context = NavigationMessageContext {
					environment,
					network_interface: &mut self.network_interface,
					breadcrumb_network_path: &self.breadcrumb_network_path,
					ipp,
					document_ptz: &mut self.document_ptz,
					graph_view_overlay_open: self.graph_view_overlay_open,
					preferences,
					viewport,
				};

				self.navigation_handler.process_message(message, responses, context);
			}
			DocumentMessage::Overlays(message) => {
				let visibility_settings = self.overlays_visibility_settings;

				// Send the overlays message to the overlays message handler
				self.overlays_message_handler.process_message(
					message,
					responses,
					OverlaysMessageContext {
						visibility_settings,
						viewport,
						graph_open: self.graph_view_overlay_open,
					},
				);
			}
			DocumentMessage::Inspector(message) => {
				let context = InspectorMessageContext {
					editing_text: active_tools.and_then(|tools| tools.tool_state.tool_data.active_tool().uncommitted_text()),
					executor,
					document_id,
					network_interface: &mut self.network_interface,
					resources: &self.resources,
					selection_network_path: &self.selection_network_path,
					fonts,
					inspector_open,
					inspector_collapsed_sections: &self.inspector_collapsed_sections,
					inspector_expanded_input_chains: &self.inspector_expanded_input_chains,
				};
				self.inspector_message_handler.process_message(message, responses, context);
			}
			DocumentMessage::DataPanel(message) => {
				self.data_panel_message_handler.process_message(
					message,
					responses,
					DataPanelMessageContext {
						network_interface: &mut self.network_interface,
						selection_network_path: &self.selection_network_path,
						data_panel_open,
					},
				);
			}
			DocumentMessage::NodeGraph(message) => {
				self.node_graph_handler.process_message(
					message,
					responses,
					NodeGraphMessageContext {
						network_interface: &mut self.network_interface,
						selection_network_path: &self.selection_network_path,
						breadcrumb_network_path: &self.breadcrumb_network_path,
						document_id,
						collapsed: &mut self.collapsed,
						inspector_collapsed_sections: &mut self.inspector_collapsed_sections,
						inspector_expanded_input_chains: &mut self.inspector_expanded_input_chains,
						layers_panel_expanded_chains: &mut self.layers_panel_expanded_chains,
						layers_in_view: &mut self.layers_in_view,
						ipp,
						graph_view_overlay_open: self.graph_view_overlay_open,
						graph_fade_artwork_percentage: self.graph_fade_artwork_percentage,
						navigation_handler: &self.navigation_handler,
						layers_panel_open,
						tool_edit_target,
						viewport,
					},
				);
			}
			DocumentMessage::GraphOperation(message) => {
				let context = GraphOperationMessageContext {
					network_interface: &mut self.network_interface,
					collapsed: &mut self.collapsed,
					node_graph: &mut self.node_graph_handler,
				};
				let mut graph_operation_message_handler = GraphOperationMessageHandler {};
				graph_operation_message_handler.process_message(message, responses, context);
			}
			DocumentMessage::Resource(message) => {
				let context = ResourceMessageContext { document_id, fonts, resource_storage };
				let resolved = self.resources.resolved_hash();
				self.resources.process_message(message, responses, context);
				if self.resources.resolved_hash() != resolved {
					self.auto_saved_contents = None;
				}
			}
			DocumentMessage::AlignSelectedLayers { axis, aggregate } => {
				let axis = match axis {
					AlignAxis::X => DVec2::X,
					AlignAxis::Y => DVec2::Y,
				};
				// Locked layers stay put but still count toward the bounds the others align to
				let selected_nodes = self.network_interface.selected_nodes();
				let Some(combined_box) = selected_nodes
					.selected_visible_layers(&self.network_interface)
					.filter_map(|layer| self.metadata().bounding_box_viewport(layer))
					.reduce(Quad::combine_bounds)
				else {
					return;
				};

				let aggregated = match aggregate {
					AlignAggregate::Min => combined_box[0],
					AlignAggregate::Max => combined_box[1],
					AlignAggregate::Center => (combined_box[0] + combined_box[1]) / 2.,
				};

				let mut added_transaction = false;
				for layer in selected_nodes.selected_visible_and_unlocked_layers(&self.network_interface) {
					let Some(bbox) = self.metadata().bounding_box_viewport(layer) else {
						continue;
					};
					let center = match aggregate {
						AlignAggregate::Min => bbox[0],
						AlignAggregate::Max => bbox[1],
						_ => (bbox[0] + bbox[1]) / 2.,
					};
					let translation = (aggregated - center) * axis;
					if !added_transaction {
						responses.add(DocumentMessage::AddTransaction);
						added_transaction = true;
					}
					responses.add(GraphOperationMessage::TransformChange {
						layer,
						transform: DAffine2::from_translation(translation),
						transform_in: TransformIn::Viewport,
						skip_rerender: false,
					});
				}
			}
			DocumentMessage::RemoveArtboards => {
				responses.add(GraphOperationMessage::RemoveArtboards);
			}
			DocumentMessage::ClearLayersPanel => {
				// Send an empty layer list
				if layers_panel_open {
					let layer_structure = Self::default().build_layer_structure();
					responses.add(FrontendMessage::UpdateDocumentLayerStructure { layer_structure });
				}

				// Clear the control bar
				responses.add(LayoutMessage::SendLayout {
					layout: Layout::default(),
					layout_target: LayoutTarget::LayersPanelControlLeftBar,
				});

				// Clear the bottom bar
				responses.add(LayoutMessage::SendLayout {
					layout: Layout::default(),
					layout_target: LayoutTarget::LayersPanelBottomLeftBar,
				});
				responses.add(LayoutMessage::SendLayout {
					layout: Layout::default(),
					layout_target: LayoutTarget::LayersPanelBottomRightBar,
				});
			}
			DocumentMessage::CreateEmptyFolder => {
				if !self.selection_network_path.is_empty() {
					log::error!("Creating an empty folder is only supported for the Document Network");
					return;
				}

				let selected_nodes = self.network_interface.selected_nodes();
				let id = NodeId::new();

				let parent = self
					.network_interface
					.deepest_common_ancestor(&selected_nodes, &self.selection_network_path, true)
					.unwrap_or(LayerNodeIdentifier::ROOT_PARENT);

				let insert_index = DocumentMessageHandler::get_calculated_insert_index(self.metadata(), &self.network_interface.selected_nodes(), parent);
				responses.add(DocumentMessage::AddTransaction);
				responses.add(GraphOperationMessage::NewCustomLayer {
					id,
					nodes: Vec::new(),
					parent,
					insert_index,
				});
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![id] });
			}
			DocumentMessage::DeleteNode { node_id } => {
				responses.add(DocumentMessage::StartTransaction);

				responses.add(NodeGraphMessage::DeleteNodes {
					node_ids: vec![node_id],
					delete_children: true,
				});
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SelectedNodesUpdated);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(DocumentMessage::EndTransaction);
			}
			DocumentMessage::DeleteSelectedLayers => {
				responses.add(NodeGraphMessage::DeleteSelectedNodes { delete_children: true });
			}
			DocumentMessage::DeselectAllLayers => {
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![] });
				self.layer_range_selection_reference = None;
				self.chain_node_range_selection_reference = None;
			}
			DocumentMessage::DocumentHistoryBackward => {
				self.stage_edits_outside_transaction(&resource_storage.resources_mut());
				self.undo_with_history(document_id, responses);
				self.resolve_unresolved_resources(document_id, responses);
			}
			DocumentMessage::DocumentHistoryForward => {
				self.redo_with_history(document_id, responses);
				self.resolve_unresolved_resources(document_id, responses);
			}
			// The text being typed is made a step of its own first, so these act on the document with it
			DocumentMessage::Undo | DocumentMessage::Redo | DocumentMessage::ChangeHistoryLine { .. } if typing_text => {
				responses.add(TextToolMessage::FinishEditing);
				responses.add(message);
			}
			// Pointing at a step in the History panel doesn't interrupt typing
			DocumentMessage::PreviewHistoryStep { rev: Some(_) } if typing_text => {}
			DocumentMessage::ChangeHistoryLine { rev, change } => {
				self.change_history_line(document_id, rev, change, viewport, &resource_storage.resources_mut(), responses);
				self.resolve_unresolved_resources(document_id, responses);
			}
			DocumentMessage::PreviewHistoryStep { rev: Some(rev) } => self.preview_history_step(rev, viewport, &resource_storage.resources_mut(), responses),
			DocumentMessage::PreviewHistoryStep { rev: None } => {
				self.end_history_preview(viewport, responses);
			}
			DocumentMessage::NameInteraction { action } => {
				if let Some(storage) = self.history.storage_mut() {
					storage.name_interaction(&action);
				}
			}
			DocumentMessage::DocumentStructureChanged => {
				if layers_panel_open {
					self.network_interface.load_structure();
					let layer_structure = self.build_layer_structure();

					self.update_layers_panel_control_bar_widgets(layers_panel_open, responses);
					self.update_layers_panel_bottom_bar_widgets(layers_panel_open, responses);

					responses.add(FrontendMessage::UpdateDocumentLayerStructure { layer_structure });
				}
			}
			DocumentMessage::DrawArtboardOverlays { context: overlay_context } => {
				if !overlay_context.visibility_settings.artboard_name() {
					return;
				}

				for layer in self.metadata().all_layers() {
					if !self.network_interface.is_artboard(&layer.to_node(), &[]) {
						continue;
					}
					// The as-rendered transform keeps the label on its artboard while the view changes before the next render reports back
					let Some(bounds) = self.metadata().bounding_box_with_transform(layer, self.metadata().transform_to_document_as_rendered(layer)) else {
						continue;
					};
					let min = bounds[0].min(bounds[1]);
					let max = bounds[0].max(bounds[1]);

					let name = self.network_interface.display_name(&layer.to_node(), &[]);

					// Calculate position of the text
					let corner_pos = if !self.document_ptz.flip {
						// Use the top-left corner
						min
					} else {
						// Use the top-right corner, which appears to be the top-left due to being flipped
						DVec2::new(max.x, min.y)
					};

					// When the canvas is flipped, mirror the text so it appears correctly
					let scale = if !self.document_ptz.flip { DVec2::ONE } else { DVec2::new(-1., 1.) };

					// Create a transform that puts the text at the true top-left regardless of flip
					let transform = self.metadata().document_to_viewport
						* DAffine2::from_translation(corner_pos)
						* DAffine2::from_scale(DVec2::splat(self.document_ptz.zoom().recip()))
						* DAffine2::from_translation(-DVec2::Y * 4.)
						* DAffine2::from_scale(scale);

					overlay_context.text(&name, COLOR_OVERLAY_GRAY, None, transform, 0., [Pivot::Start, Pivot::End]);
				}
			}
			DocumentMessage::DuplicateSelectedLayers => {
				let SelectionParts { layers, chain_nodes, other_nodes } = self.partition_selection();
				if layers.is_empty() && chain_nodes.is_empty() && other_nodes.is_empty() {
					return;
				}

				responses.add(DocumentMessage::AddTransaction);

				// Layers in the layer structure are copied with their content into the stack beside their originals
				let copies = self.duplicate_layers(layers, responses);
				let nodes = copies.iter().map(|layer| layer.to_node()).collect();
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes });

				// Each chain node goes beside itself in its chain, as if duplicated one at a time
				for node_id in chain_nodes {
					responses.add(NodeGraphMessage::DuplicateChainNodes {
						node_ids: vec![node_id],
						destination: None,
						select_copies: true,
					});
				}

				// The other nodes go into their primary flow, or loose when in none
				if !other_nodes.is_empty() {
					responses.add(NodeGraphMessage::DuplicateNodesInFlow { node_ids: other_nodes });
				}

				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::DuplicateSelectedLayersTo { parent, insert_index } => {
				if !self.selection_network_path.is_empty() {
					log::error!("Duplicating selected layers is only supported for the document network");
					return;
				}

				// Mirror the placement constraints enforced when moving layers so a copy can't land somewhere a move couldn't
				let any_artboards = self
					.network_interface
					.selected_nodes()
					.selected_layers(self.metadata())
					.any(|layer| self.network_interface.is_artboard(&layer.to_node(), &self.selection_network_path));
				if any_artboards && parent != LayerNodeIdentifier::ROOT_PARENT {
					return;
				}

				let selected_any_non_artboards = self
					.network_interface
					.selected_nodes()
					.selected_layers(self.metadata())
					.any(|layer| !self.network_interface.is_artboard(&layer.to_node(), &self.selection_network_path));
				let top_level_artboards = LayerNodeIdentifier::ROOT_PARENT
					.children(self.metadata())
					.any(|layer| self.network_interface.is_artboard(&layer.to_node(), &self.selection_network_path));
				if selected_any_non_artboards && parent == LayerNodeIdentifier::ROOT_PARENT && top_level_artboards {
					return;
				}

				let layers_to_duplicate = self.network_interface.shallowest_unique_layers_sorted(&self.selection_network_path);
				if layers_to_duplicate.is_empty() {
					return;
				}

				responses.add(DocumentMessage::AddTransaction);

				let mut new_layers = Vec::new();
				for layer in layers_to_duplicate {
					let Some(new_layer) = self.duplicate_layer(layer, responses) else { continue };

					// Insert each copy one slot below the previous so the duplicates keep their original top-to-bottom order
					let placement_index = insert_index + new_layers.len();
					new_layers.push(new_layer);
					responses.add(NodeGraphMessage::MoveLayerToStack {
						layer: new_layer,
						parent,
						insert_index: placement_index,
					});

					// Compensate the local transform so a copy dropped into a differently-transformed parent stays put in world space
					if layer.parent(self.metadata()) != Some(parent) {
						let layer_world_transform = self.network_interface.document_metadata().transform_to_viewport(layer);
						let undo_parent_transform = self.network_interface.document_metadata().transform_to_viewport(parent).inverse();

						responses.add(GraphOperationMessage::TransformSet {
							layer: new_layer,
							transform: undo_parent_transform * layer_world_transform,
							transform_in: TransformIn::Local,
							skip_rerender: false,
						});
					}
				}

				let nodes = new_layers.iter().map(|layer| layer.to_node()).collect();
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			DocumentMessage::EnterNestedNetwork { node_id } => {
				self.node_graph_handler.leave_network(&mut self.network_interface, &self.breadcrumb_network_path, responses);
				self.breadcrumb_network_path.push(node_id);
				self.selection_network_path.clone_from(&self.breadcrumb_network_path);
				self.network_interface.unload_import_export_ports(&self.breadcrumb_network_path);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(DocumentMessage::ZoomCanvasToFitAll);
				responses.add(NodeGraphMessage::UpdateNodeGraphWidth);
				responses.add(NodeGraphMessage::UpdateGraphBarRight);
			}
			DocumentMessage::Escape => {
				// The same Esc cancels the pan, tilt, or zoom drag through its own binding
				if self.navigation_handler.is_navigating() {
					return;
				}

				// Drop the new node following the pointer
				if self.node_graph_handler.cancel_placing_node(responses) {
					return;
				}

				// Abort dragging nodes
				if self.node_graph_handler.drag_start.is_some() {
					responses.add(DocumentMessage::AbortTransaction);
					self.node_graph_handler.drag_start = None;
					self.network_interface.cancel_drag(&self.selection_network_path);
					self.node_graph_handler.select_if_not_dragged = None;
					self.node_graph_handler.nodes_added_in_drag = false;
					self.node_graph_handler.graph_ui.stop_animations(responses);
					responses.add(NodeGraphMessage::UpdateWireInsertionPreview);
					responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::All });
				}
				// Abort dragging a dot out of a connector, before the dot has appeared
				else if self.node_graph_handler.dot_drag_out.is_some() {
					self.node_graph_handler.dot_drag_out = None;
				}
				// Abort box selection
				else if self.node_graph_handler.box_selection.is_some() {
					responses.add(NodeGraphMessage::SelectedNodesSet {
						nodes: self.node_graph_handler.selection_before_pointer_down.clone(),
					});
					self.node_graph_handler.set_box_selection(None, responses);
				}
				// Abort wire in progress of being connected
				else if self.node_graph_handler.wire_in_progress_from_connector.is_some() {
					self.node_graph_handler.end_wire_in_progress(&mut self.network_interface, &self.selection_network_path, responses);
					responses.add(DocumentMessage::AbortTransaction);
				}
				// Abort reordering an import or export
				else if self.node_graph_handler.is_reordering_import_export() {
					self.node_graph_handler.abort_import_export_reorder(responses);
				}
				// Close the context menu if it's open
				else if self.node_graph_handler.context_menu.is_some() {
					self.node_graph_handler.close_context_menu(responses);
				}
				// Go back up one level in the breadcrumb path if we're in a subgraph
				else if !self.breadcrumb_network_path.is_empty() {
					responses.add(DocumentMessage::ExitNestedNetwork { steps_back: 1 });
				}
				// Close the graph view overlay if it's open
				else {
					responses.add(DocumentMessage::GraphViewOverlay { open: false });
				}
			}
			DocumentMessage::ExitNestedNetwork { steps_back } => {
				self.node_graph_handler.leave_network(&mut self.network_interface, &self.breadcrumb_network_path, responses);
				for _ in 0..steps_back {
					self.breadcrumb_network_path.pop();
					self.selection_network_path.clone_from(&self.breadcrumb_network_path);
				}
				self.network_interface.unload_import_export_ports(&self.breadcrumb_network_path);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(DocumentMessage::PTZUpdate);
				responses.add(NodeGraphMessage::UpdateNodeGraphWidth);
				responses.add(NodeGraphMessage::UpdateGraphBarRight);
			}
			DocumentMessage::FlipSelectedLayers { flip_axis } => {
				let scale = match flip_axis {
					FlipAxis::X => DVec2::new(-1., 1.),
					FlipAxis::Y => DVec2::new(1., -1.),
				};
				if let Some([min, max]) = self.network_interface.selected_visible_and_unlocked_layers_bounding_box_viewport() {
					let center = (max + min) / 2.;
					let bbox_trans = DAffine2::from_translation(-center);
					let mut added_transaction = false;
					for layer in self.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&self.network_interface) {
						if !added_transaction {
							responses.add(DocumentMessage::AddTransaction);
							added_transaction = true;
						}
						responses.add(GraphOperationMessage::TransformChange {
							layer,
							transform: DAffine2::from_scale(scale),
							transform_in: TransformIn::Scope { scope: bbox_trans },
							skip_rerender: false,
						});
					}
				}
			}
			DocumentMessage::RotateSelectedLayers { degrees } => {
				// Get the bounding box of selected layers in viewport space
				if let Some([min, max]) = self.network_interface.selected_visible_and_unlocked_layers_bounding_box_viewport() {
					// Calculate the center of the bounding box to use as rotation pivot
					let center = (max + min) / 2.;
					// Transform that moves pivot point to origin
					let bbox_trans = DAffine2::from_translation(-center);

					let mut added_transaction = false;
					for layer in self.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&self.network_interface) {
						if !added_transaction {
							responses.add(DocumentMessage::AddTransaction);
							added_transaction = true;
						}

						responses.add(GraphOperationMessage::TransformChange {
							layer,
							transform: DAffine2::from_angle(degrees.to_radians()),
							transform_in: TransformIn::Scope { scope: bbox_trans },
							skip_rerender: false,
						});
					}
				}
			}
			DocumentMessage::GraphViewOverlay { open } => {
				let opened = !self.graph_view_overlay_open && open;
				self.graph_view_overlay_open = open;
				// The shelf may show another document's state
				self.node_graph_handler.node_shelf_read_only = None;
				self.node_graph_handler.graph_ui.graph_view_toggled(responses);
				self.node_graph_handler.graph_ui.reveal(open, ipp.time as f64, responses);
				// The graph's own menu goes with it
				if !open {
					self.node_graph_handler.close_context_menu(responses);
				}

				responses.add(FrontendMessage::UpdateGraphViewOverlay { open });

				// Update the tilt menu bar buttons to be disabled when the graph is open
				responses.add(MenuBarMessage::SendLayout);

				responses.add(DocumentMessage::RenderRulers);
				responses.add(DocumentMessage::RenderScrollbars);
				responses.add(PortfolioMessage::SubmitActiveGraphRender);
				if opened {
					responses.add(NodeGraphMessage::UpdateNodeGraphWidth);
				}
				if open {
					// A gesture on the canvas ends while its tool still hears of it
					if opened && self.network_interface.has_gesture_step() {
						responses.add(EventMessage::ToolAbort);
					}
					responses.add(ToolMessage::DeactivateTools);
					responses.add(NavigationMessage::CanvasTiltSet { angle_radians: 0. });
					responses.add(NodeGraphMessage::UpdateGraphBarRight);
					responses.add(NodeGraphMessage::SendGraph);
					responses.add(NodeGraphMessage::UpdateHints);
				} else {
					// The closed graph won't get the pointer up that ends a wire drag, so abandon it as Escape would
					if self.end_node_graph_wire_in_progress(responses) {
						responses.add(DocumentMessage::AbortTransaction);
					}
					self.node_graph_handler.abort_node_drag(&mut self.network_interface, &self.selection_network_path, responses);
					self.node_graph_handler.cancel_placing_node(responses);

					responses.add(ToolMessage::ActivateTool { tool_type: *current_tool });
					responses.add(OverlaysMessage::Draw); // Redraw overlays when graph is closed

					self.layers_in_view.set_node_graph(HashSet::new(), responses);
				}
			}
			DocumentMessage::GraphViewOverlayToggle => {
				responses.add(DocumentMessage::GraphViewOverlay { open: !self.graph_view_overlay_open });
			}
			DocumentMessage::GridOptions { options } => {
				self.snapping_state.grid = options;
				responses.add(OverlaysMessage::Draw);
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			DocumentMessage::GridOverlays { context: mut overlay_context } => {
				if self.snapping_state.grid_visible {
					grid_overlay(self, &mut overlay_context)
				}
			}
			DocumentMessage::CommitDocumentAttributes { deltas, action } => {
				// Like any other edit, one made while a step in the history is previewed goes on from that step
				self.continue_from_history_preview(document_id, viewport, &resource_storage.resources_mut(), responses);
				self.stage_edits_outside_transaction(&resource_storage.resources_mut());

				// Closed off on both sides so the change is its own step in the history
				self.end_storage_interaction();
				let Some(gsd) = self.storage_mut() else {
					log::error!("Storing \"{action}\" failed, since the document's storage isn't open yet");
					return;
				};
				if let Err(error) = gsd.stage_ops(deltas.into_iter().map(|delta| document_graph_storage::RegistryDelta::ChangeDocumentAttribute { delta })) {
					log::error!("Storing \"{action}\" failed: {error}");
					return;
				}
				gsd.name_interaction(&action);
				self.end_storage_interaction();
				self.history.clear_redo();

				self.adopt_guides_from_storage(responses);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			DocumentMessage::SetRulerOrigin { origin } => {
				if self.ruler_origin != origin {
					self.ruler_origin = origin;
					self.view_settings_changed();
				}
				responses.add(DocumentMessage::RenderRulers);
			}
			DocumentMessage::PreviewRulerOrigin { origin } => {
				self.ruler_origin_preview = origin;
				responses.add(DocumentMessage::RenderRulers);
			}
			DocumentMessage::GridVisibility { visible } => {
				self.snapping_state.grid_visible = visible;
				responses.add(OverlaysMessage::Draw);
			}
			DocumentMessage::LayersPanelHoverOverlays { context: mut overlay_context } => {
				let Some(layer) = self.layers_panel_hovered_layer else { return };
				if !overlay_context.visibility_settings.hover_outline() {
					return;
				}

				// Outlined like the Select tool's hover, with groups and artboards shown by their bounding box
				if layer.has_children(self.metadata()) || self.network_interface.is_artboard(&layer.to_node(), &[]) {
					if let Some(bounds) = self.metadata().bounding_box_viewport(layer) {
						overlay_context.contrasting(WIREFRAME_OPACITY, |overlay_context| overlay_context.quad(Quad::from_box(bounds), Some(COLOR_OVERLAY_WHITE), None));
					}
				} else {
					layer_wireframes(self, [layer], WIREFRAME_OPACITY, &mut overlay_context);
				}
			}
			DocumentMessage::BlendSelectedLayers => {
				self.group_selected_layers(GroupFolderType::Blend, responses);
			}
			DocumentMessage::MorphSelectedLayers => {
				self.group_selected_layers(GroupFolderType::Morph, responses);
			}
			DocumentMessage::ExpandFillStrokeOnSelectedLayers => {
				// Snapshot must be taken before the mutations, so the actual work runs as a separate message
				// queued after AddTransaction (which prepends StartTransaction/CommitTransaction to the queue).
				// All mutations currently target the root document network, so guard against being invoked from inside a nested network.
				if !self.selection_network_path.is_empty() {
					log::error!("Expanding fill/stroke is only supported for the document network");
					return;
				}
				if self.network_interface.selected_nodes().selected_layers(self.metadata()).next().is_none() {
					return;
				}
				responses.add(DocumentMessage::AddTransaction);
				responses.add(DocumentMessage::ExpandFillStrokeOnSelectedLayersNoTransaction);
			}
			DocumentMessage::ExpandFillStrokeOnSelectedLayersNoTransaction => {
				// Mutates the network directly, so it must be queued to run after `AddTransaction` has snapshotted the document
				self.handle_expand_fill_stroke_on_selected_layers(responses);
			}
			DocumentMessage::GroupSelectedLayers { group_folder_type } => {
				self.group_selected_layers(group_folder_type, responses);
			}
			DocumentMessage::MoveSelectedLayersTo { parent, insert_index } => {
				self.move_selected_layers_to(parent, insert_index, responses);
			}
			DocumentMessage::ReorderInspectorSection { node_id, insert_index, duplicate } => {
				// The Inspector shows draggable sections in two cases, disambiguated by the current selection:
				// a single selected layer (reorder within its node chain) or no selection (reorder the pinned nodes).
				let selected_nodes = self.network_interface.selected_nodes_in_nested_network(&self.selection_network_path);
				let Some(selected_nodes) = selected_nodes else { return };

				let (mut layers, mut nodes) = (Vec::new(), Vec::new());

				for selected in selected_nodes.selected_nodes() {
					if self.network_interface.is_layer(selected, &self.selection_network_path) {
						layers.push(*selected);
					} else {
						nodes.push(*selected);
					}
				}

				layers.sort();
				layers.dedup();

				if let [layer] = *layers.as_slice() {
					let node_ids = vec![node_id];
					if duplicate {
						responses.add(DocumentMessage::DuplicateChainNodes {
							node_ids,
							layer,
							insert_index,
							select_copies: false,
						});
					} else {
						responses.add(DocumentMessage::MoveChainNodes { node_ids, layer, insert_index });
					}
				} else if layers.is_empty() && nodes.is_empty() {
					// Reorder a pinned node, which is purely a Inspector display order (no graph rerender needed, and nothing to duplicate into)
					responses.add(DocumentMessage::AddTransaction);
					responses.add(NodeGraphMessage::ReorderPinnedNode { node_id, insert_index });
					responses.add(InspectorMessage::Refresh);
				}
			}
			DocumentMessage::MoveChainNodes { node_ids, layer, insert_index } => {
				// Move nodes within their layer's chain, or into another layer's, by rewiring the graph
				responses.add(DocumentMessage::AddTransaction);
				responses.add(NodeGraphMessage::MoveChainNodes { node_ids, layer, insert_index });
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::DuplicateChainNodes {
				node_ids,
				layer,
				insert_index,
				select_copies,
			} => {
				// Insert copies of nodes into a layer's chain by rewiring the graph
				responses.add(DocumentMessage::AddTransaction);
				if select_copies {
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() });
				}
				responses.add(NodeGraphMessage::DuplicateChainNodes {
					node_ids,
					destination: Some((layer, insert_index)),
					select_copies,
				});
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::PasteChainNodes { copies } => {
				// A chain wires its nodes straight to one another, so the dots bending the wires between the copies only come along to a loose paste
				let (dot_copies, copies): (Vec<_>, Vec<_>) = copies.into_iter().partition(ChainNodeCopy::is_redirect_dot);

				// Layers and their chains live in the document network, so a nested one open in the graph has no chain to paste into
				let (chain_nodes, layers) = if self.selection_network_path.is_empty() {
					let layers = self.network_interface.selected_nodes().selected_layers(self.metadata()).map(|layer| layer.to_node()).collect();
					(self.selected_reorderable_chain_nodes(), layers)
				} else {
					(Vec::new(), Vec::new())
				};

				// Selected chain nodes interleave with the copies: over the same selection that was copied, each node gets its own copy beside it (like duplicating),
				// and over a different selection of the same size, the copies pair with those nodes in order. Otherwise, all the copies go beside every selected node.
				let mut insertions = Vec::new();
				let same_selection = chain_nodes.len() == copies.len() && copies.iter().all(|copy| chain_nodes.contains(&copy.source));
				if same_selection {
					insertions.extend(copies.iter().map(|copy| (ChainInsertionPoint::BesideNode(copy.source), vec![copy.clone()])));
				} else if chain_nodes.len() == copies.len() {
					insertions.extend(chain_nodes.iter().zip(&copies).map(|(node_id, copy)| (ChainInsertionPoint::BesideNode(*node_id), vec![copy.clone()])));
				} else {
					insertions.extend(chain_nodes.iter().map(|node_id| (ChainInsertionPoint::BesideNode(*node_id), copies.clone())));
				}

				// Each selected layer gets all the copies at the end of its chain
				insertions.extend(layers.into_iter().map(|layer| (ChainInsertionPoint::BesideLayer(layer), copies.clone())));

				// With no chain to go in, such as over an empty selection, the copies are pasted loose into the graph and shown there, still wired to one another
				if insertions.is_empty() {
					let pasted = copies.iter().chain(&dot_copies).map(|copy| copy.source).collect::<HashSet<_>>();
					let nodes = copies.into_iter().chain(dot_copies).map(|copy| (copy.source, copy.into_loose_template(&pasted))).collect();
					responses.add(NodeGraphMessage::InsertNodes { nodes });
					responses.add(DocumentMessage::ShowSelectionInGraph);
					return;
				}

				// The pasted copies become the selection
				responses.add(DocumentMessage::AddTransaction);
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() });
				for (target, copies) in insertions {
					responses.add(NodeGraphMessage::PasteIntoChain { target, copies });
				}
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::PasteNodes { nodes } => {
				// Over the same selection they were copied from, nodes are duplicated into their flow, and otherwise they're pasted loose into the graph and shown there
				let other_nodes = self.partition_selection().other_nodes;
				let copied = nodes.iter().map(|(node_id, _)| *node_id).collect::<HashSet<_>>();
				let selected = self.with_layer_content(&other_nodes).into_iter().collect::<HashSet<_>>();
				if !copied.is_empty() && copied == selected {
					responses.add(DocumentMessage::AddTransaction);
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() });
					responses.add(NodeGraphMessage::DuplicateNodesInFlow { node_ids: other_nodes });
					responses.add(NodeGraphMessage::RunDocumentGraph);
					responses.add(NodeGraphMessage::SendGraph);
					return;
				}

				responses.add(NodeGraphMessage::InsertNodes { nodes });
				responses.add(DocumentMessage::ShowSelectionInGraph);
			}
			DocumentMessage::MoveSelectedLayersToGroup { parent } => {
				// Group all shallowest unique selected layers in order
				let all_layers_to_group_sorted = self.network_interface.shallowest_unique_layers_sorted(&self.selection_network_path);

				for layer_to_group in all_layers_to_group_sorted.into_iter().rev() {
					responses.add(NodeGraphMessage::MoveLayerToStack {
						layer: layer_to_group,
						parent,
						insert_index: 0,
					});
				}

				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![parent.to_node()] });
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(DocumentMessage::DocumentStructureChanged);
				responses.add(NodeGraphMessage::SendGraph);
			}
			DocumentMessage::NudgeSelectedLayers {
				delta_x,
				delta_y,
				resize,
				resize_opposite,
			} => {
				let resize = ipp.keyboard.key(resize);
				let resize_opposite = ipp.keyboard.key(resize_opposite);
				self.nudge_selected_layers(delta_x, delta_y, resize, resize_opposite, responses);
			}
			DocumentMessage::InsertImage {
				name,
				data,
				size,
				mouse,
				parent_and_insert_index,
				place_at_origin,
			} => {
				let layer_parent = self.new_layer_parent(true);
				let image_size = size.as_dvec2();

				let mut transform = if place_at_origin {
					// File-open flow: place at document origin without centering so `WrapContentInArtboard` can wrap it
					DAffine2::from_scale(image_size)
				} else {
					// Clipboard paste or drag-drop: center at cursor or viewport center.
					// Convert the document-space cursor to the parent's local coordinate space so that
					// an artboard at a nonzero position does not offset the placement.
					let parent_to_document = {
						let metadata = self.metadata();
						metadata.document_to_viewport.inverse() * metadata.transform_to_viewport(layer_parent)
					};
					let cursor_in_parent = parent_to_document.inverse() * self.document_transform_from_mouse(mouse, viewport);
					cursor_in_parent * DAffine2::from_scale_angle_translation(image_size, 0., image_size / -2.)
				};
				transform.translation = transform.translation.round();

				let layer_node_id = NodeId::new();
				let layer_id = LayerNodeIdentifier::new_unchecked(layer_node_id);

				responses.add(DocumentMessage::StartTransaction);
				responses.add(DocumentMessage::NameInteraction { action: "Added an Image".into() });

				let layer = graph_modification_utils::new_image_layer(data, layer_node_id, layer_parent, responses);

				if let Some(name) = name {
					responses.add(NodeGraphMessage::SetDisplayName {
						node_id: layer.to_node(),
						network_path: Vec::new(),
						alias: name,
						// Fold the name into the paste's single transaction so the whole paste is one undo step.
						skip_adding_history_step: true,
					});
				}
				if let Some((parent, insert_index)) = parent_and_insert_index {
					responses.add(NodeGraphMessage::MoveLayerToStack {
						layer: layer_id,
						parent,
						insert_index,
					});
				}

				// `layer` cannot be `ROOT_PARENT` since it is the newly created layer
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });

				responses.add(GraphOperationMessage::TransformSet {
					layer,
					transform,
					transform_in: TransformIn::Local,
					skip_rerender: false,
				});

				responses.add(DocumentMessage::CommitTransaction);

				// Force chosen tool to be Select Tool after importing image.
				responses.add(ToolMessage::ActivateTool { tool_type: ToolType::Select });
			}
			DocumentMessage::InsertSvg {
				name,
				svg,
				mouse,
				parent_and_insert_index,
				place_at_origin,
			} => {
				let layer_parent = self.new_layer_parent(true);
				let transform = if place_at_origin {
					// File-open flow: place at document origin so `WrapContentInArtboard` can wrap it without extra Transform nodes
					DAffine2::IDENTITY
				} else {
					// Clipboard paste or drag-drop: center at cursor or viewport center.
					// Convert the document-space cursor to the parent's local coordinate space so that
					// an artboard at a nonzero position does not offset the placement.
					let parent_to_document = {
						let metadata = self.metadata();
						metadata.document_to_viewport.inverse() * metadata.transform_to_viewport(layer_parent)
					};
					parent_to_document.inverse() * self.document_transform_from_mouse(mouse, viewport)
				};

				let layer_node_id = NodeId::new();

				responses.add(DocumentMessage::StartTransaction);
				responses.add(DocumentMessage::NameInteraction { action: "Added an SVG".into() });
				let layer = graph_modification_utils::new_svg_layer(svg, name, transform, !place_at_origin, layer_node_id, layer_parent, responses);
				responses.add(DocumentMessage::InsertedSvg { layer, parent_and_insert_index });
			}
			DocumentMessage::InsertedSvg { layer, parent_and_insert_index } => {
				// An SVG that failed to parse made no layer, and leaves no undo step behind
				if !self.document_network().nodes.contains_key(&layer.to_node()) {
					responses.add(DocumentMessage::EndTransaction);
					return;
				}

				if let Some((parent, insert_index)) = parent_and_insert_index {
					responses.add(NodeGraphMessage::MoveLayerToStack { layer, parent, insert_index });
				}
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });
				responses.add(DocumentMessage::EndTransaction);

				responses.add(ToolMessage::ActivateTool { tool_type: ToolType::Select });
			}
			DocumentMessage::Redo => {
				if self.network_interface.transaction_status() != TransactionStatus::Finished || self.end_history_preview(viewport, responses).is_some() {
					return;
				}
				responses.add(SelectToolMessage::Abort);
				responses.add(DocumentMessage::DocumentHistoryForward);

				// The Pen tool advances its in-progress drawing to match the re-applied document once the graph has re-evaluated
				if *current_tool == ToolType::Pen {
					responses.add(DeferMessage::AfterGraphRun {
						messages: vec![PenToolMessage::Redo.into()],
					});
				}

				responses.add(OverlaysMessage::Draw);
				responses.add(EventMessage::SelectionChanged);
			}
			DocumentMessage::RenameDocument { new_name } => {
				let new_name = new_name.trim().to_string();

				// No-op when the resolved name is unchanged, since committing the rename field without edits (or with
				// only whitespace edits) shouldn't dissociate the document from its file on disk or mark it unsaved.
				if new_name == self.name {
					return;
				}

				self.name = new_name;

				self.path = None;
				self.set_save_state(false);
				self.set_auto_save_state(false);

				// Renaming is a step to undo, and leaves nothing to redo
				if self.stage_name_attribute() {
					self.history.clear_redo();
				}
				responses.add(MenuBarMessage::SendLayout);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			DocumentMessage::RenderRulers => {
				let document_to_viewport = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
				let ruler_scale = self.navigation_handler.snapped_zoom(self.document_ptz.zoom());

				let origin = self.ruler_origin_preview.unwrap_or(self.ruler_origin);
				let rulers = [Ruler::Top, Ruler::Left].map(|ruler| {
					let origin_moved = origin.dot(ruler.measured_axis(&self.document_ptz).axis) != 0.;
					let guides = self.guides.ruler_marks(ruler, &self.document_ptz, document_to_viewport, self.guides_drawn());
					FrontendRuler::new(ruler, &self.document_ptz, origin_moved, guides)
				});

				let ruler_origin = document_to_viewport.transform_point2(origin);
				let ruler_interval = ruler_interval(ruler_scale);
				let ruler_spacing = ruler_interval * ruler_scale;

				// Compute the selection bounding box as 4 viewport-space corners preserving orientation
				let selection_quad = self
					.network_interface
					.selected_nodes()
					.0
					.iter()
					.filter(|node| self.network_interface.is_layer(node, &[]))
					.filter_map(|layer| self.metadata().bounding_box_document(LayerNodeIdentifier::new(*layer, &self.network_interface)))
					.reduce(Quad::combine_bounds)
					.map(|[min, max]| {
						let corners = [DVec2::new(min.x, min.y), DVec2::new(max.x, min.y), DVec2::new(max.x, max.y), DVec2::new(min.x, max.y)];
						corners.map(|c| document_to_viewport.transform_point2(c).into())
					});

				responses.add(FrontendMessage::UpdateDocumentRulers {
					origin: ruler_origin.into(),
					spacing: ruler_spacing,
					interval: ruler_interval,
					// They measure the artwork, so the node graph has none
					visible: self.rulers_visible && !self.graph_view_overlay_open,
					rulers,
					selection_quad,
				});
			}
			DocumentMessage::RenderScrollbars => {
				let document_transform_scale = self.navigation_handler.snapped_zoom(self.document_ptz.zoom()) / viewport.scale();

				let scale = 0.5 + ASYMPTOTIC_EFFECT + document_transform_scale * SCALE_EFFECT;

				let viewport_size = viewport.size().into_dvec2();
				let viewport_mid = viewport.visible_center_in_viewport_space().into_dvec2();
				let [bounds1, bounds2] = if !self.graph_view_overlay_open {
					self.network_interface.document_bounds_viewport_space(true).unwrap_or([viewport_mid; 2])
				} else {
					self.network_interface.graph_bounds_viewport_space(&self.breadcrumb_network_path).unwrap_or([viewport_mid; 2])
				};
				let bounds1 = bounds1.min(viewport_mid) - viewport_size * scale;
				let bounds2 = bounds2.max(viewport_mid) + viewport_size * scale;
				let bounds_length = (bounds2 - bounds1) * (1. + SCROLLBAR_SPACING);
				let scrollbar_position = DVec2::splat(0.5) - (bounds1.lerp(bounds2, 0.5) - viewport_mid) / (bounds_length - viewport_size);
				let scrollbar_multiplier = bounds_length - viewport_size;
				let scrollbar_size = viewport_size / bounds_length;

				responses.add(FrontendMessage::UpdateDocumentScrollbars {
					position: scrollbar_position.into(),
					size: scrollbar_size.into(),
					multiplier: scrollbar_multiplier.into(),
				});
			}
			DocumentMessage::SaveDocument | DocumentMessage::SaveDocumentAs | DocumentMessage::SaveDocumentThenClose => {
				// A save is exported from the document's storage, so it also waits for that to open
				if self.save_underway.is_some() || self.container.is_none() {
					if !self.waiting_saves.contains(&message) {
						self.waiting_saves.push_back(message);
					}
					return;
				}

				self.end_history_preview(viewport, responses);

				let include_history = preferences.save_with_history;

				let name = format!("{}.{FILE_EXTENSION}", self.name.clone());

				let path = match message {
					DocumentMessage::SaveDocumentAs => None,
					_ => self.path.clone(),
				};

				let folder = self.path.as_ref().and_then(|path| path.parent()).map(|parent| parent.to_path_buf());

				// The clone exports its own copy of the history, so the latest edits must be in it first
				self.commit_storage_snapshot(&resource_storage.resources_mut());
				let mut document = self.clone();

				self.save_underway = Some(SaveUnderway {
					registry: self.storage().map(|gsd| gsd.registry().clone()),
					hash: self.current_hash(),
					name: self.name.clone(),
					then_close: matches!(message, DocumentMessage::SaveDocumentThenClose),
					is_whole: true,
				});
				responses.add(PortfolioMessage::AutoSaveDocument { document_id });

				let is_web = environment.is_web();
				let resources_load_handle = resource_storage.resources();
				let export_load_handle = resource_storage.resources();

				responses.add(async move {
					document.resources.collect_garbage(document.used_resources().as_ref());
					document.resources.embed_resources(resources_load_handle).await;

					// Legacy .graphite blob with resources embedded inline, so it is self-contained and also
					// serves as the .gsd recovery fallback.
					let legacy_document = document.serialize_document().into_bytes();

					// Export the working copy with the legacy blob embedded, falling back to the bare
					// blob when there is no working copy or the export fails.
					let mut is_whole = true;
					let content = match document.history.storage() {
						Some(storage) => storage
							.export_to_bytes(
								document_format::ExportFormat::Zip,
								document_format::ExportOptions {
									include_history,
									..Default::default()
								},
								export_load_handle.as_ref(),
								Some(&legacy_document),
							)
							.await
							.unwrap_or_else(|error| {
								log::error!("Save: building .gsd export failed, falling back to legacy .graphite: {error}");
								is_whole = false;
								legacy_document
							}),
						None => {
							log::warn!("Save: working copy not mounted yet, saving legacy .graphite only");
							legacy_document
						}
					};

					let save = Message::Frontend(FrontendMessage::TriggerSaveDocument {
						document_id,
						name,
						path,
						folder,
						filters: vec![FileFilter {
							name: "Graphite Document".into(),
							extensions: vec![FILE_EXTENSION.into()],
							mime_types: Vec::new(),
						}],
						content: content.into(),
					});

					let to_document = |message| Message::from(PortfolioMessage::DocumentPassMessage { document_id, message });
					let left_part_out = (!is_whole).then(|| to_document(DocumentMessage::SaveLeftPartOut));
					// The desktop reports back once the file is written, but the web isn't told how its download went
					let saved = is_web.then(|| to_document(DocumentMessage::SavedDocument { path: None }));
					Message::Batched {
						messages: left_part_out.into_iter().chain([save]).chain(saved).collect(),
					}
				});
			}
			DocumentMessage::SaveLeftPartOut => {
				if let Some(save) = &mut self.save_underway {
					save.is_whole = false;
				}
			}
			DocumentMessage::SavedDocument { path } => {
				let Some(save) = self.save_underway.take() else { return };
				let file_written = path.is_some();

				// The file lacks edits made since the save began, so those leave the document unsaved
				self.with_current_state(|document| {
					let unchanged = document.is_unchanged_since(&save, &resource_storage.resources_mut());
					document.set_save_state(unchanged && save.is_whole);
				});
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);

				// A document renamed since the save began is no longer the one in that file
				if let Some(path) = path
					&& self.name == save.name
				{
					// Update the name to match the file stem
					let has_document_extension = path.extension().is_some_and(|extension| extension == FILE_EXTENSION || extension == LEGACY_FILE_EXTENSION);
					if has_document_extension && let Some(stem) = path.file_stem() {
						self.name = stem.to_string_lossy().to_string();
					}

					self.path = Some(path);
				}
				responses.add(PortfolioMessage::AutoSaveDocument { document_id });

				// A save that was waiting starts first, which keeps the document open for it
				self.start_waiting_save(document_id, responses);

				// Without storage, some edits made since the save began can't be told apart, so the document stays open
				if save.then_close && file_written && save.registry.is_some() {
					responses.add(PortfolioMessage::CloseSavedDocument { document_id, tool_finished: false });
				}
			}
			DocumentMessage::SaveEndedWithoutFile { error } => {
				let Some(save) = self.save_underway.take() else { return };

				// A failed write may have damaged the previous file, and the saved hash misses some edits, like layer names
				if error.is_some() || !self.with_current_state(|document| document.is_unchanged_since(&save, &resource_storage.resources_mut())) {
					self.set_save_state(false);
				}

				if let Some(error) = error {
					responses.add(DialogMessage::DisplayDialogError {
						title: "Failed to save document".to_string(),
						description: format!("The file could not be written.\n\n{error}"),
					});
				}
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				responses.add(PortfolioMessage::AutoSaveDocument { document_id });

				self.start_waiting_save(document_id, responses);
			}
			DocumentMessage::FileRenamed { path } => {
				// A save made meanwhile already chose the document's file
				if self.path.is_none() {
					self.path = Some(path);
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				}
			}
			DocumentMessage::MarkAsSaved => {
				self.set_save_state(true);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				responses.add(PortfolioMessage::AutoSaveActiveDocument);
			}
			DocumentMessage::SelectParentLayer => {
				let selected_nodes = self.network_interface.selected_nodes();
				let selected_layers = selected_nodes.selected_layers(self.metadata());

				let mut parent_layers = HashSet::new();

				// Find the parent of each selected layer
				for layer in selected_layers {
					// Get this layer's parent
					let Some(parent) = layer.parent(self.metadata()) else { continue };

					// Either use the parent, or keep the same layer if it's already at the top level
					let to_insert = if parent == LayerNodeIdentifier::ROOT_PARENT { layer } else { parent };

					// Add the layer to the set of those which will become selected
					parent_layers.insert(to_insert.to_node());
				}

				// Select each parent layer
				if !parent_layers.is_empty() {
					let nodes = parent_layers.into_iter().collect();
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
					responses.add(EventMessage::SelectionChanged);
				}
			}
			DocumentMessage::SelectAllLayers => {
				// In the graph, select every node of the network it shows
				if self.graph_view_overlay_open {
					let nodes = self.network_interface.drawn_nodes(&self.selection_network_path);
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
					return;
				}

				let metadata = self.metadata();
				let all_layers_except_artboards_invisible_and_locked = metadata.all_layers().filter(|&layer| !self.network_interface.is_artboard(&layer.to_node(), &[])).filter(|&layer| {
					self.network_interface.selected_nodes().layer_visible(layer, &self.network_interface) && !self.network_interface.selected_nodes().layer_locked(layer, &self.network_interface)
				});
				let nodes = all_layers_except_artboards_invisible_and_locked.map(|layer| layer.to_node()).collect();
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
			}
			DocumentMessage::SelectedLayersLower => {
				responses.add(DocumentMessage::SelectedLayersReorder { relative_index_offset: 1 });
			}
			DocumentMessage::SelectedLayersLowerToBack => {
				responses.add(DocumentMessage::SelectedLayersReorder { relative_index_offset: isize::MAX });
			}
			DocumentMessage::SelectedLayersRaise => {
				responses.add(DocumentMessage::SelectedLayersReorder { relative_index_offset: -1 });
			}
			DocumentMessage::SelectedLayersRaiseToFront => {
				responses.add(DocumentMessage::SelectedLayersReorder { relative_index_offset: isize::MIN });
			}
			DocumentMessage::SelectedLayersReverse => {
				self.selected_layers_reverse(responses);
			}
			DocumentMessage::SelectedLayersReorder { relative_index_offset } => {
				self.selected_layers_reorder(relative_index_offset, responses);
			}
			DocumentMessage::ClipLayer { id } => {
				let layer = LayerNodeIdentifier::new(id, &self.network_interface);

				responses.add(DocumentMessage::AddTransaction);
				responses.add(GraphOperationMessage::ClipModeToggle { layer });
				responses.add(MenuBarMessage::SendLayout);
			}
			DocumentMessage::SelectLayer { id, ctrl, shift } => {
				let layer = LayerNodeIdentifier::new(id, &self.network_interface);

				let mut nodes = vec![];

				// If we have shift pressed and a layer already selected then fill the range
				if let Some(last_selected) = self.layer_range_selection_reference.filter(|_| shift) {
					if last_selected == LayerNodeIdentifier::ROOT_PARENT {
						log::error!("ROOT_PARENT cannot be selected in SelectLayer");
						return;
					}

					nodes.push(last_selected.to_node());
					nodes.push(id);

					// Fill the selection range
					self.metadata()
						.all_layers()
						.skip_while(|&node| node != layer && node != last_selected)
						.skip(1)
						.take_while(|&node| node != layer && node != last_selected)
						.for_each(|node| {
							if node == LayerNodeIdentifier::ROOT_PARENT {
								log::error!("ROOT_PARENT should not exist in all_layers")
							} else {
								nodes.push(node.to_node())
							}
						});
				} else {
					if ctrl {
						// Toggle selection when holding ctrl
						if self.network_interface.selected_nodes().selected_layers_contains(layer, self.metadata()) {
							responses.add_front(NodeGraphMessage::SelectedNodesRemove { nodes: vec![id] });
						} else {
							responses.add_front(NodeGraphMessage::SelectedNodesAdd { nodes: vec![id] });
						}
						responses.add(EventMessage::SelectionChanged);
					} else {
						nodes.push(id);
					}

					// Set our last selection reference
					self.layer_range_selection_reference = Some(layer);
				}

				// Don't create messages for empty operations
				if !nodes.is_empty() {
					// Add or set our selected layers
					if ctrl {
						responses.add_front(NodeGraphMessage::SelectedNodesAdd { nodes });
					} else {
						responses.add_front(NodeGraphMessage::SelectedNodesSet { nodes });
					}
				}
			}
			DocumentMessage::SelectChainNode { layer, node_id, ctrl, shift } => {
				// The layer's chain as listed beside it in the Layers panel, which a Shift-click range runs along
				let chain = self.network_interface.layer_chain_nodes(layer, &[]);

				let selected_nodes = self.network_interface.selected_nodes();
				let range_start = self
					.chain_node_range_selection_reference
					.filter(|start| shift && selected_nodes.selected_nodes().any(|selected| selected == start))
					.and_then(|start| chain.iter().position(|id| *id == start));
				let clicked = chain.iter().position(|id| *id == node_id);

				// Shift-clicking selects the range from the still-selected last clicked node in this chain, adding it with Ctrl
				if let (Some(start), Some(end)) = (range_start, clicked) {
					let nodes = chain[start.min(end)..=start.max(end)].to_vec();
					if ctrl {
						responses.add(NodeGraphMessage::SelectedNodesAdd { nodes });
					} else {
						responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
					}
					return;
				}

				// Otherwise, Ctrl-clicking toggles the node's selection while a plain click selects only it, either way starting a new range
				if !ctrl {
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![node_id] });
				} else if self.network_interface.selected_nodes().selected_nodes().any(|selected| *selected == node_id) {
					responses.add(NodeGraphMessage::SelectedNodesRemove { nodes: vec![node_id] });
				} else {
					responses.add(NodeGraphMessage::SelectedNodesAdd { nodes: vec![node_id] });
				}
				self.chain_node_range_selection_reference = Some(node_id);
			}
			DocumentMessage::SetActivePanel { active_panel } => {
				let selection_network_path = self.selection_network_path.clone();
				match active_panel {
					PanelType::Document => {
						if self.graph_view_overlay_open {
							self.selection_network_path.clone_from(&self.breadcrumb_network_path);
						} else {
							self.selection_network_path = vec![]
						}
					}
					PanelType::Layers => self.selection_network_path = vec![],
					_ => {}
				}
				responses.add(InspectorMessage::Refresh);
				responses.add(NodeGraphMessage::UpdateLayerPanel);
				if self.graph_view_overlay_open && self.selection_network_path != selection_network_path {
					responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::All });
				}
			}
			DocumentMessage::SetBlendModeForSelectedLayers { blend_mode } => {
				for layer in self.network_interface.selected_nodes().selected_layers_except_artboards(&self.network_interface) {
					responses.add(GraphOperationMessage::BlendModeSet { layer, blend_mode });
				}
			}
			DocumentMessage::SetGraphFadeArtwork { percentage } => {
				self.graph_fade_artwork_percentage = percentage;
				responses.add(PortfolioMessage::SubmitActiveGraphRender);
			}
			DocumentMessage::SetLayersPanelHoveredLayer { id } => {
				let layer = id.filter(|id| self.network_interface.is_layer(id, &[])).map(LayerNodeIdentifier::new_unchecked);
				if layer != self.layers_panel_hovered_layer {
					self.layers_panel_hovered_layer = layer;
					responses.add(OverlaysMessage::Draw);
				}
			}
			DocumentMessage::SetLayersPanelView { layers, layers_missing_details } => {
				self.layers_in_view.set_layers_panel(layers.into_iter().collect(), responses);
				if !layers_missing_details.is_empty() {
					responses.add(NodeGraphMessage::SendLayerPanelDetails { layers: layers_missing_details });
				}
			}
			DocumentMessage::CancelNodeWork { node_id } => {
				let node_path = [self.selection_network_path.as_slice(), &[node_id]].concat();
				responses.add(PortfolioMessage::CancelNodeWork { node_path });
			}
			DocumentMessage::SetNodePinned { node_id, pinned } => {
				responses.add(DocumentMessage::AddTransaction);
				responses.add(NodeGraphMessage::SetPinned { node_id, pinned });
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SelectedNodesUpdated);
				responses.add(NodeGraphMessage::SendGraph);
			}
			DocumentMessage::SetOpacityForSelectedLayers { opacity } => {
				let opacity = opacity.clamp(0., 1.);
				for layer in self.network_interface.selected_nodes().selected_layers_except_artboards(&self.network_interface) {
					responses.add(GraphOperationMessage::OpacitySet { layer, opacity });
				}
			}
			DocumentMessage::SetFillForSelectedLayers { fill } => {
				let fill = fill.clamp(0., 1.);
				for layer in self.network_interface.selected_nodes().selected_layers_except_artboards(&self.network_interface) {
					responses.add(GraphOperationMessage::BlendingFillSet { layer, fill });
				}
			}
			DocumentMessage::SetOverlaysVisibility { visible, overlays_type } => {
				let visibility_settings = &mut self.overlays_visibility_settings;
				let overlays_type = match overlays_type {
					Some(overlays_type) => overlays_type,
					None => {
						visibility_settings.all = visible;
						responses.add(EventMessage::ToolAbort);
						// Guides are drawn, marked on the rulers, and picked up only while overlays are shown
						guides_changed(responses);
						return;
					}
				};
				match overlays_type {
					OverlaysType::ArtboardName => visibility_settings.artboard_name = visible,
					OverlaysType::QuickMeasurement => visibility_settings.quick_measurement = visible,
					OverlaysType::TransformMeasurement => visibility_settings.transform_measurement = visible,
					OverlaysType::TransformCage => visibility_settings.transform_cage = visible,
					OverlaysType::HoverOutline => visibility_settings.hover_outline = visible,
					OverlaysType::SelectionOutline => visibility_settings.selection_outline = visible,
					OverlaysType::LayerOrigin => visibility_settings.layer_origin = visible,
					OverlaysType::Pivot => visibility_settings.pivot = visible,
					OverlaysType::Path => visibility_settings.path = visible,
					OverlaysType::Anchors => {
						visibility_settings.anchors = visible;
						responses.add(PortfolioMessage::UpdateDocumentWidgets);
					}
					OverlaysType::Handles => visibility_settings.handles = visible,
					OverlaysType::PointIndex => visibility_settings.point_index = visible,
					OverlaysType::PathEnds => visibility_settings.path_ends = visible,
					OverlaysType::PathIndex => visibility_settings.path_index = visible,
					OverlaysType::PathDirection => visibility_settings.path_direction = visible,
					OverlaysType::CurvatureComb => {
						visibility_settings.curvature_comb = visible;
						responses.add(PortfolioMessage::UpdateDocumentWidgets);
					}
				}

				responses.add(EventMessage::ToolAbort);
				responses.add(OverlaysMessage::Draw);
			}
			DocumentMessage::SetCurvatureCombScale { scale } => {
				if !scale.is_nan() {
					self.overlays_visibility_settings.curvature_comb_scale = scale.clamp(CURVATURE_COMB_MIN_SCALE, CURVATURE_COMB_MAX_SCALE);
				}
				responses.add(OverlaysMessage::Draw);
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			DocumentMessage::SetRangeSelectionLayer { new_layer } => {
				self.layer_range_selection_reference = new_layer;
			}
			DocumentMessage::SetSnapping { closure, snapping_state } => {
				if let Some(closure) = closure {
					*closure(&mut self.snapping_state) = snapping_state;
				}

				// Snap to Grid has a checkbox in both the snapping and grid popovers, which must agree
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
				// A guide or the ruler origin held still mid-drag snaps again under the new options
				responses.add(GuideDragMessage::Refresh);
				responses.add(ToolMessage::UpdateHints);
			}
			DocumentMessage::SetSnappingAngleStep { degrees } => {
				if !degrees.is_nan() {
					self.snapping_state.angle_step = degrees.clamp(ANGLE_STEP_MIN, ANGLE_STEP_MAX);
				}
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			DocumentMessage::MakeNetworkEditable => {
				responses.add(DocumentMessage::StartTransaction);
				responses.add(DocumentMessage::MakeNetworkEditableImpl);
				responses.add(DocumentMessage::EndTransaction);
			}
			DocumentMessage::MakeNetworkEditableImpl => {
				self.breadcrumb_network_path = self.network_interface.make_editable(&self.breadcrumb_network_path);
				self.selection_network_path.clone_from(&self.breadcrumb_network_path);
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SendGraph);
				responses.add(NodeGraphMessage::UpdateGraphBarRight);
				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::MakeNodeUnique { node_id } => {
				responses.add(DocumentMessage::StartTransaction);
				responses.add(NodeGraphMessage::MakeUnique { node_id });
				responses.add(DocumentMessage::EndTransaction);
			}
			DocumentMessage::SetToNodeOrLayer { node_id, is_layer } => {
				responses.add(DocumentMessage::StartTransaction);
				responses.add(NodeGraphMessage::SetToNodeOrLayer { node_id, is_layer });
				responses.add(DocumentMessage::EndTransaction);
			}
			DocumentMessage::SetRenderMode { render_mode } => {
				self.render_mode = render_mode;
				responses.add_front(NodeGraphMessage::RunDocumentGraph);
			}
			DocumentMessage::ShowIncompleteNodesInGraph { cause } => {
				let node_paths = self.node_graph_handler.incomplete_node_paths(cause, &self.network_interface);
				let Some((_, network_path)) = node_paths.first().and_then(|path| path.split_last()) else {
					return;
				};
				let in_network = node_paths.iter().filter_map(|path| path.split_last()).filter(|(_, network)| *network == network_path);
				let nodes: Vec<_> = in_network.map(|(node, _)| *node).collect();
				let single_node = nodes.len() == 1;

				// The graph opens first, since entering a network zooms whichever of the graph and artwork is showing
				responses.add(DocumentMessage::GraphViewOverlay { open: true });
				if self.breadcrumb_network_path != network_path {
					if !self.breadcrumb_network_path.is_empty() {
						responses.add(DocumentMessage::ExitNestedNetwork {
							steps_back: self.breadcrumb_network_path.len(),
						});
					}
					for &node_id in network_path {
						responses.add(DocumentMessage::EnterNestedNetwork { node_id });
					}
				} else {
					// The Layers panel could have left the selection in the document's network
					self.selection_network_path.clone_from(&self.breadcrumb_network_path);
				}

				responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
				responses.add(NavigationMessage::FitViewportToSelection);
				if single_node {
					responses.add(DocumentMessage::ZoomCanvasTo100Percent);
				}
			}
			DocumentMessage::ShowNodeInGraph { node_id } => {
				// The node is in the document network, so the graph first leaves any nested network it's showing
				if !self.breadcrumb_network_path.is_empty() {
					responses.add(DocumentMessage::ExitNestedNetwork {
						steps_back: self.breadcrumb_network_path.len(),
					});
				}

				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![node_id] });
				responses.add(DocumentMessage::ShowSelectionInGraph);
			}
			DocumentMessage::ShowSelectionInGraph => {
				// Opens the graph on the selection, centered at 100% zoom
				responses.add(DocumentMessage::GraphViewOverlay { open: true });
				responses.add(NavigationMessage::FitViewportToSelection);
				responses.add(DocumentMessage::ZoomCanvasTo100Percent);
			}
			DocumentMessage::FinishOpenTransaction => {
				if self.network_interface.has_gesture_step() {
					responses.add(EventMessage::ToolFinishDrag);
				}
				responses.add(DocumentMessage::EndTransaction);
			}
			// Whatever has a step under way finishes it before another begins
			DocumentMessage::AddTransaction | DocumentMessage::StartTransaction | DocumentMessage::StartWidgetTransaction
				if self.network_interface.transaction_status() != TransactionStatus::Finished =>
			{
				responses.add(DocumentMessage::FinishOpenTransaction);
				responses.add(message);
			}
			DocumentMessage::AddTransaction => {
				// Reverse order since they are added to the front
				responses.add_front(DocumentMessage::CommitTransaction);
				responses.add_front(DocumentMessage::StartTransaction);
			}
			// Note: A transaction should never be started in a scope that mutates the network interface, since it will only be run after that scope ends.
			DocumentMessage::StartTransaction | DocumentMessage::StartWidgetTransaction => {
				self.continue_from_history_preview(document_id, viewport, &resource_storage.resources_mut(), responses);
				self.stage_edits_outside_transaction(&resource_storage.resources_mut());
				self.end_storage_interaction();
				self.steps_before_transaction = self.history.steps_made();

				self.network_interface.start_transaction(message == DocumentMessage::StartWidgetTransaction);
				// Push the UpdateOpenDocumentsList message to the bus in order to update the save status of the open documents
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			// Commits the transaction if the network was mutated since the transaction started, otherwise it cancels the transaction
			DocumentMessage::EndTransaction => match self.network_interface.transaction_status() {
				TransactionStatus::Started => {
					responses.add_front(DocumentMessage::CancelTransaction);
				}
				TransactionStatus::Modified => {
					responses.add_front(DocumentMessage::CommitTransaction);
				}
				TransactionStatus::Finished => {}
			},
			DocumentMessage::EndWidgetTransaction => {
				if self.network_interface.has_widget_step() {
					responses.add_front(DocumentMessage::EndTransaction);
				}
			}
			DocumentMessage::CancelTransaction => {
				self.network_interface.finish_transaction();

				// Update whether the Edit menu's Undo and Redo are enabled
				responses.add(MenuBarMessage::SendLayout);
			}
			DocumentMessage::CommitTransaction => {
				if self.network_interface.transaction_status() == TransactionStatus::Finished {
					return;
				}
				self.network_interface.finish_transaction();
				self.history.clear_redo();

				self.commit_storage_snapshot(&resource_storage.resources_mut());

				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				// Update whether the Edit menu's Undo and Redo are enabled
				responses.add(MenuBarMessage::SendLayout);
			}
			DocumentMessage::AbortTransaction => match self.network_interface.transaction_status() {
				TransactionStatus::Started => {
					responses.add_front(DocumentMessage::CancelTransaction);
				}
				TransactionStatus::Modified => {
					let steps_made = self.steps_before_transaction;
					responses.add(DocumentMessage::AbortStepsSince { steps_made });
				}
				TransactionStatus::Finished => {}
			},
			DocumentMessage::AbortStepsSince { steps_made } => {
				if self.network_interface.transaction_status() == TransactionStatus::Finished {
					return;
				}

				self.abort_steps_since(document_id, steps_made, &resource_storage.resources_mut(), responses);

				self.network_interface.finish_transaction();
				responses.add(OverlaysMessage::Draw);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			DocumentMessage::ToggleLayerExpansion { tree_path, recursive } => {
				let is_collapsed = self.collapsed.0.contains(&tree_path);

				if is_collapsed {
					if recursive {
						// Remove this path and all descendant paths (paths that start with this one)
						self.collapsed.0.retain(|path| !path.starts_with(&tree_path));
					} else {
						self.collapsed.0.retain(|path| *path != tree_path);
					}
				} else {
					if recursive {
						// Collapse all expanded descendant occurrences by collecting their tree paths from the structure tree
						let descendant_paths = self.collect_descendant_tree_paths(&tree_path);
						for path in descendant_paths {
							if !self.collapsed.0.contains(&path) {
								self.collapsed.0.push(path);
							}
						}
					}
					self.collapsed.0.push(tree_path);
				}

				responses.add(NodeGraphMessage::SendGraph);
			}
			DocumentMessage::ToggleNodeInspectorSectionExpanded { node_id, recursive } => {
				let expand = self.inspector_collapsed_sections.contains(&node_id);

				// Recursively, every section nested within this one follows along
				let node_ids = if recursive {
					node_inspector::nested_section_nodes(node_id, &self.inspector_expanded_input_chains, &self.network_interface, &self.selection_network_path)
				} else {
					vec![node_id]
				};

				for node_id in node_ids {
					if expand {
						self.inspector_collapsed_sections.retain(|id| *id != node_id);
					} else if !self.inspector_collapsed_sections.contains(&node_id) {
						self.inspector_collapsed_sections.push(node_id);
					}
				}

				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::ToggleNodeInspectorInputChain { node_id, input_index } => {
				// A section shows at most one input's chain, so showing this one hides any other
				let network_path = &self.selection_network_path;
				let default = node_inspector::default_expanded_input_chain(&node_id, &self.network_interface, network_path);
				let current = node_inspector::expanded_input_chain(&node_id, &self.inspector_expanded_input_chains, &self.network_interface, network_path);
				let expanded = (current != Some(input_index)).then_some(input_index);

				self.inspector_expanded_input_chains.retain(|(id, _)| *id != node_id);
				if expanded != default {
					self.inspector_expanded_input_chains.push((node_id, expanded));
				}

				responses.add(InspectorMessage::Refresh);
			}
			DocumentMessage::ToggleLayerChainExpanded { layer_id } => {
				if self.layers_panel_expanded_chains.contains(&layer_id) {
					self.layers_panel_expanded_chains.retain(|id| *id != layer_id);
				} else {
					self.layers_panel_expanded_chains.push(layer_id);
				}

				responses.add(NodeGraphMessage::UpdateLayerPanel);
				responses.add(DocumentMessage::DocumentStructureChanged);
			}
			DocumentMessage::ToggleNodeVisibility { node_id } => {
				responses.add(NodeGraphMessage::ToggleVisibility {
					node_id,
					network_path: self.selection_network_path.clone(),
				});
			}
			DocumentMessage::ToggleSelectedLocked => responses.add(NodeGraphMessage::ToggleSelectedLocked),
			DocumentMessage::ToggleSelectedClipMode => {
				let Some(all_clipped) = self.selected_layers_all_clipped() else { return };

				responses.add(DocumentMessage::AddTransaction);
				for layer in self.selected_clippable_layers() {
					responses.add(GraphOperationMessage::ClipModeSet { layer, clip: !all_clipped });
				}

				// Refreshes the menu bar's label, which isn't otherwise updated without a selection change
				responses.add(MenuBarMessage::SendLayout);
			}
			DocumentMessage::ToggleSelectedVisibility => {
				responses.add(NodeGraphMessage::ToggleSelectedVisibility);
			}
			DocumentMessage::ToggleGridVisibility => {
				self.snapping_state.grid_visible = !self.snapping_state.grid_visible;
				responses.add(OverlaysMessage::Draw);
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			DocumentMessage::ToggleOverlaysVisibility => {
				self.overlays_visibility_settings.all = !self.overlays_visibility_settings.all();
				guides_changed(responses);
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			DocumentMessage::ToggleSnapping => {
				self.snapping_state.snapping_enabled = !self.snapping_state.snapping_enabled;
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
				responses.add(GuideDragMessage::Refresh);

				// A drag under way catches or lets go of its snap at once, rather than when the pointer next moves
				responses.add(InputMapperMessage::PointerMove);
				responses.add(ToolMessage::UpdateHints);
			}
			DocumentMessage::UpdateUpstreamTransforms {
				upstream_footprints,
				local_transforms,
				first_element_source_id,
				document_to_viewport,
			} => {
				self.network_interface.update_transforms(upstream_footprints, local_transforms, document_to_viewport);
				self.network_interface.update_first_element_source_id(first_element_source_id);

				for layer in self.network_interface.evaluated_placed_layers() {
					responses.add(GraphOperationMessage::SettlePlacedLayer { layer });
				}
			}
			DocumentMessage::UpdateClickTargets { click_targets, group_layers } => {
				// Ensure that the layer is in the document network to prevent logging an error
				let is_document_layer = |node_id: &NodeId| self.network_interface.document_network().nodes.contains_key(node_id) && self.network_interface.is_layer(node_id, &[]);

				// TODO: Allow non layer nodes to have click targets
				let layer_click_targets = click_targets
					.into_iter()
					.filter(|(node_id, _)| is_document_layer(node_id))
					.map(|(node_id, click_targets)| (LayerNodeIdentifier::new(node_id, &self.network_interface), click_targets))
					.collect();
				let layer_groups = group_layers
					.into_iter()
					.filter(is_document_layer)
					.map(|node_id| LayerNodeIdentifier::new(node_id, &self.network_interface))
					.collect();
				self.network_interface.update_click_targets(layer_click_targets, layer_groups);
			}
			DocumentMessage::UpdateOutlines { outlines } => {
				let layer_outlines = outlines
					.into_iter()
					.filter(|(node_id, _)| self.network_interface.document_network().nodes.contains_key(node_id))
					.filter_map(|(node_id, outlines)| {
						self.network_interface.is_layer(&node_id, &[]).then(|| {
							let layer = LayerNodeIdentifier::new(node_id, &self.network_interface);
							(layer, outlines)
						})
					})
					.collect();
				self.network_interface.update_outlines(layer_outlines);
			}
			DocumentMessage::UpdateTextFrames { text_frames } => {
				let layer_text_frames = text_frames
					.into_iter()
					.filter(|(node_id, _)| self.network_interface.document_network().nodes.contains_key(node_id))
					.filter(|&(node_id, _)| self.network_interface.is_layer(&node_id, &[]))
					.map(|(node_id, frame)| {
						let layer = LayerNodeIdentifier::new(node_id, &self.network_interface);
						(layer, frame)
					})
					.collect();
				self.network_interface.update_text_frames(layer_text_frames);
			}
			DocumentMessage::UpdateClipTargets { clip_targets } => {
				self.network_interface.update_clip_targets(clip_targets);
			}
			DocumentMessage::UpdateVectorData { vector_data } => {
				// Convert NodeId keys to LayerNodeIdentifier keys, filtering to only layers
				let layer_vector_data = vector_data
					.into_iter()
					.filter(|(node_id, _)| self.network_interface.document_network().nodes.contains_key(node_id))
					.filter_map(|(node_id, vector)| {
						self.network_interface.is_layer(&node_id, &[]).then(|| {
							let layer = LayerNodeIdentifier::new(node_id, &self.network_interface);
							(layer, vector)
						})
					})
					.collect();
				self.network_interface.update_vector_data(layer_vector_data);
			}
			DocumentMessage::UpdateAppearanceAttributes { appearance_attributes } => {
				// Convert NodeId keys to LayerNodeIdentifier keys, filtering to only layers
				let layer_appearance_attributes = appearance_attributes
					.into_iter()
					.filter(|(node_id, _)| self.network_interface.document_network().nodes.contains_key(node_id))
					.filter_map(|(node_id, attrs)| {
						self.network_interface.is_layer(&node_id, &[]).then(|| {
							let layer = LayerNodeIdentifier::new(node_id, &self.network_interface);
							(layer, attrs)
						})
					})
					.collect();
				self.network_interface.update_appearance_attributes(layer_appearance_attributes);
			}
			DocumentMessage::UpdateEffectsReach { effects_reach, effects_frames } => {
				let is_document_layer = |node_id: &NodeId| self.network_interface.document_network().nodes.contains_key(node_id) && self.network_interface.is_layer(node_id, &[]);

				let layer_effects_reach = effects_reach
					.into_iter()
					.filter(|(node_id, _)| is_document_layer(node_id))
					.map(|(node_id, reach)| (LayerNodeIdentifier::new(node_id, &self.network_interface), reach))
					.collect();
				let layer_effects_frames = effects_frames
					.into_iter()
					.filter(|(node_id, _)| is_document_layer(node_id))
					.map(|(node_id, frames)| (LayerNodeIdentifier::new(node_id, &self.network_interface), frames))
					.collect();
				self.network_interface.update_effects_reach(layer_effects_reach, layer_effects_frames);
			}
			DocumentMessage::Undo => {
				if self.network_interface.transaction_status() != TransactionStatus::Finished || self.end_history_preview(viewport, responses).is_some() {
					return;
				}

				// The Pen tool keeps drawing across an undo, so instead of aborting beforehand it rewinds to match the reverted document once the graph has re-evaluated
				if *current_tool == ToolType::Pen {
					responses.add(DocumentMessage::DocumentHistoryBackward);
					responses.add(DeferMessage::AfterGraphRun {
						messages: vec![PenToolMessage::Undo.into()],
					});
				} else {
					responses.add(EventMessage::ToolAbort);
					responses.add(DocumentMessage::DocumentHistoryBackward);
				}

				responses.add(OverlaysMessage::Draw);
				responses.add(EventMessage::SelectionChanged);
			}
			DocumentMessage::UngroupSelectedLayers => {
				if !self.selection_network_path.is_empty() {
					log::error!("Ungrouping selected layers is only supported for the Document Network");
					return;
				}

				// Artboards can't be ungrouped
				let folders: Vec<_> = self
					.network_interface
					.folders_sorted_by_most_nested(&self.selection_network_path)
					.into_iter()
					.filter(|&folder| folder != LayerNodeIdentifier::ROOT_PARENT && !self.network_interface.is_artboard(&folder.to_node(), &self.selection_network_path))
					.collect();
				if folders.is_empty() {
					return;
				}

				responses.add(DocumentMessage::AddTransaction);

				for folder in folders {
					responses.add(DocumentMessage::UngroupLayer { layer: folder });
				}

				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(DocumentMessage::DocumentStructureChanged);
				responses.add(NodeGraphMessage::SendGraph);
			}
			DocumentMessage::UngroupLayer { layer } => {
				let parent = layer.parent(self.metadata()).expect("Ungrouped folder must have a parent");
				let folder_index = parent.children(self.metadata()).position(|child| child == layer).unwrap_or(0);

				// Move all children of the folder above the folder in reverse order since each children is moved above the previous one
				for child in layer.children(self.metadata()).collect::<Vec<_>>().into_iter().rev() {
					responses.add(NodeGraphMessage::MoveLayerToStack {
						layer: child,
						parent,
						insert_index: folder_index,
					});

					let metadata = self.network_interface.document_metadata();
					let layer_local_transform = metadata.transform_to_viewport(child);
					let undo_parent_transform = if parent == LayerNodeIdentifier::ROOT_PARENT {
						// This is functionally the same as transform_to_viewport for the root, however to_node cannot run on the root in debug mode.
						metadata.document_to_viewport.inverse()
					} else {
						metadata.transform_to_viewport(parent).inverse()
					};
					let transform = undo_parent_transform * layer_local_transform;
					responses.add(GraphOperationMessage::TransformSet {
						layer: child,
						transform,
						transform_in: TransformIn::Local,
						skip_rerender: false,
					});
				}

				// Delete empty group folder
				responses.add(NodeGraphMessage::DeleteNodes {
					node_ids: vec![layer.to_node()],
					delete_children: true,
				});
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SelectedNodesUpdated);
				responses.add(NodeGraphMessage::SendGraph);
			}
			DocumentMessage::PTZUpdate => {
				if !self.graph_view_overlay_open {
					let transform = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
					self.network_interface.set_document_to_viewport_transform(transform);
					// Ensure selection box is kept in sync with the pointer when the PTZ changes
					responses.add(SelectToolMessage::PointerMove {
						modifier_keys: SelectToolPointerKeys {
							axis_align: Key::Shift,
							center: Key::Alt,
							duplicate: Key::Alt,
						},
					});
					// Likewise what a guide drag holds, or a press would pick up, as the view moves beneath the pointer
					responses.add(GuideDragMessage::Refresh);
					responses.add(NodeGraphMessage::RunDocumentGraph);
				} else {
					// The artwork behind the graph can be navigated too, so rerender it if its view changed
					let artwork_transform = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
					if artwork_transform != self.network_interface.document_metadata().document_to_viewport {
						self.network_interface.set_document_to_viewport_transform(artwork_transform);
						responses.add(NodeGraphMessage::RunDocumentGraph);
					}

					let Some(network_metadata) = self.network_interface.network_metadata(&self.breadcrumb_network_path) else {
						return;
					};

					let transform = self
						.navigation_handler
						.calculate_offset_transform(viewport.center_in_viewport_space().into(), &network_metadata.persistent_metadata.navigation_metadata.node_graph_ptz);
					self.network_interface.set_transform(transform, &self.breadcrumb_network_path);

					responses.add(DocumentMessage::RenderScrollbars);
					responses.add(NodeGraphMessage::UpdateBoxSelection);
					responses.add(NodeGraphMessage::UpdatePlacingNode);
					responses.add(NodeGraphMessage::UpdateHoveredConnector);
					responses.add(NodeGraphMessage::UpdateImportsExports);
					responses.add(PortfolioMessage::SubmitActiveGraphRender);

					responses.add(FrontendMessage::UpdateNodeGraphTransform {
						translation: transform.translation.into(),
						scale: transform.matrix2.x_axis.x,
					})
				}
			}
			DocumentMessage::SelectionStepBack => {
				self.network_interface.selection_step_back(&self.selection_network_path);
				responses.add(EventMessage::SelectionChanged);
			}
			DocumentMessage::SelectionStepForward => {
				self.network_interface.selection_step_forward(&self.selection_network_path);
				responses.add(EventMessage::SelectionChanged);
			}
			DocumentMessage::WrapContentInArtboard {
				place_artboard_at_origin,
				artboard_canvas,
			} => {
				// Get bounding box of all layers (always needed to confirm there is content)
				let bounds = self.network_interface.content_bounds_as_rendered();
				let Some(bounds) = bounds else { return };

				// When artboard_canvas is provided (SVG file-open flow), use the declared canvas origin and dimensions;
				// no content-shift Transform node needed since the SVG was already placed at its natural coordinates.
				let (artboard_location, artboard_dimensions, content_shift) = if let Some((origin, dimensions)) = artboard_canvas {
					(origin.as_dvec2(), dimensions.as_dvec2(), DVec2::ZERO)
				} else {
					// No declared canvas (image or clipboard paste): derive location and dimensions from the content bounding box.
					let location = if place_artboard_at_origin { DVec2::ZERO } else { bounds[0].round() };
					(location, (bounds[1] - bounds[0]).round(), -bounds[0].round())
				};

				// Create an artboard and set its dimensions to the bounding box size and location
				let node_id = NodeId::new();
				let node_layer_id = LayerNodeIdentifier::new_unchecked(node_id);
				let new_artboard_node = document_node_definitions::resolve_network_node_type("Artboard")
					.expect("Failed to create artboard node")
					.default_node_template();
				responses.add(NodeGraphMessage::InsertNode {
					node_id,
					node_template: Box::new(new_artboard_node),
				});
				let needs_content_transform = !content_shift.abs_diff_eq(DVec2::ZERO, 1e-6);
				// With a content Transform node: shift by the layer indent plus the node width. Without: use just the layer indent.
				responses.add(NodeGraphMessage::ShiftNodePosition {
					node_id,
					x: if needs_content_transform { LAYER_INDENT_OFFSET + NODE_CHAIN_WIDTH } else { LAYER_INDENT_OFFSET },
					y: -3,
				});
				responses.add(GraphOperationMessage::ResizeArtboard {
					layer: LayerNodeIdentifier::new_unchecked(node_id),
					location: artboard_location,
					dimensions: artboard_dimensions,
				});

				// Connect the current output data to the artboard's input data, and the artboard's output to the document output
				responses.add(NodeGraphMessage::InsertNodeBetween {
					node_id,
					input_connector: network_interface::InputConnector::Export(0),
					insert_node_input_index: 1,
				});

				// Shift the content to align its top-left to the artboard's origin (no-op when content is already at origin)
				responses.add(GraphOperationMessage::TransformChange {
					layer: node_layer_id,
					transform: DAffine2::from_translation(content_shift),
					transform_in: TransformIn::Local,
					skip_rerender: false,
				});
			}
			DocumentMessage::ZoomCanvasTo100Percent => {
				responses.add_front(NavigationMessage::CanvasZoomSet { zoom_factor: 1. });
			}
			DocumentMessage::ZoomCanvasTo200Percent => {
				responses.add_front(NavigationMessage::CanvasZoomSet { zoom_factor: 2. });
			}
			DocumentMessage::ZoomCanvasToFitAll => {
				let bounds = if self.graph_view_overlay_open {
					self.network_interface.all_nodes_bounding_box(&self.breadcrumb_network_path)
				} else {
					self.network_interface.document_bounds_document_space(true)
				};
				// With nothing to frame, like a generator's pattern filling the plane, a tiny area at the origin is framed, which centers the origin at 100%
				let bounds = bounds.unwrap_or([DVec2::splat(-1.), DVec2::splat(1.)]);

				if self.document_ptz.flip {
					responses.add(NavigationMessage::CanvasFlip);
				}
				responses.add(NavigationMessage::CanvasTiltSet { angle_radians: 0. });
				responses.add(NavigationMessage::FitViewportToBounds { bounds, prevent_zoom_past_100: true });
			}
			DocumentMessage::Noop => (),
		}
	}

	fn actions(&self) -> ActionList {
		let mut common = actions!(DocumentMessageDiscriminant;
			CreateEmptyFolder,
			DeselectAllLayers,
			GraphViewOverlayToggle,
			Noop,
			Redo,
			SaveDocument,
			SelectAllLayers,
			SetSnapping,
			ToggleGridVisibility,
			ToggleOverlaysVisibility,
			ToggleSnapping,
			Undo,
			SelectParentLayer,
			SelectionStepForward,
			SelectionStepBack,
			ZoomCanvasTo100Percent,
			ZoomCanvasTo200Percent,
			ZoomCanvasToFitAll,
		);

		if self.history_preview.is_some() {
			common.extend(actions!(DocumentMessageDiscriminant::PreviewHistoryStep));
		}

		// Additional actions available on desktop
		#[cfg(not(target_family = "wasm"))]
		common.extend(actions!(DocumentMessageDiscriminant::SaveDocumentAs));

		// Deleting, duplicating, and hiding apply to any selected nodes, not just layers, such as chain nodes selected in the Layers panel
		// None of the commands on the selection are available while a new node follows the pointer, where Delete would look like the way to drop it
		let placing_node = self.node_graph_handler.placing_node.is_some();
		if !placing_node && self.network_interface.selected_nodes().has_selected_nodes() {
			common.extend(actions!(DocumentMessageDiscriminant;
				DeleteSelectedLayers,
				DuplicateSelectedLayers,
			));
			if !self.graph_view_overlay_open {
				common.extend(actions!(DocumentMessageDiscriminant::ToggleSelectedVisibility));
			}
		}

		// Additional actions if there are any selected layers
		if !placing_node && self.network_interface.selected_nodes().selected_layers(self.metadata()).next().is_some() {
			let mut select = actions!(DocumentMessageDiscriminant;
				GroupSelectedLayers,
				BlendSelectedLayers,
				MorphSelectedLayers,
				SelectedLayersLower,
				SelectedLayersLowerToBack,
				SelectedLayersRaise,
				SelectedLayersRaiseToFront,
				UngroupSelectedLayers,
				ToggleSelectedLocked,
				ToggleSelectedClipMode,
			);
			if !self.graph_view_overlay_open {
				select.extend(actions!(DocumentMessageDiscriminant::NudgeSelectedLayers));
			}
			common.extend(select);
		}

		// Additional actions if the node graph is open
		if self.graph_view_overlay_open {
			common.extend(actions!(DocumentMessageDiscriminant;
				Escape
			));
			common.extend(self.node_graph_handler.actions_additional_if_node_graph_is_open());
		}
		// More additional actions
		common.extend(self.navigation_handler.actions());
		common.extend(self.node_graph_handler.actions());
		if !self.graph_view_overlay_open {
			common.extend(self.guides.actions());
		}
		common
	}
}

impl DocumentMessageHandler {
	/// Build a document handler from a `.gsd` working copy.
	pub fn from_storage(
		interface: NodeNetworkInterface,
		storage: document_format::GsdV1,
		declarations: Declarations,
		byte_store: Arc<dyn ResourceStorage>,
		name: String,
		path: Option<std::path::PathBuf>,
	) -> Self {
		let mut document = Self {
			network_interface: interface,
			name,
			path,
			..Default::default()
		};

		document.apply_stored_document_settings(storage.view_settings());
		document.set_storage(storage, declarations, byte_store);
		document.refresh_resource_registry();

		document
	}

	/// Post-load fixups for a document built from storage.
	pub fn finalize_storage_load(&mut self) {
		for (node_id, node, path) in self.network_interface.document_network().clone().recursive_nodes() {
			self.network_interface.validate_input_metadata(node_id, node, &path);
			self.network_interface.validate_output_names(node_id, node, &path);
		}

		// Wiring several outputs into one input is disabled, so documents holding such inputs keep one wire in each
		self.network_interface.drop_all_but_last_wires();

		// Restoring the parallel-array invariant is how the document arrives, not an edit to it, so what the
		// fix-ups recorded must not ride along in the first real commit. They still have to reach storage,
		// so the next commit converts the whole document rather than staging the batch that follows them.
		self.network_interface.discard_deltas();
		self.history.require_whole_document_stage();

		self.network_interface.load_structure();
	}

	/// Translates a viewport mouse position to a document-space transform, or uses the viewport center if no mouse position is given.
	fn document_transform_from_mouse(&self, mouse: Option<(f64, f64)>, viewport: &ViewportMessageHandler) -> DAffine2 {
		let viewport_pos: DVec2 = mouse.map_or_else(|| viewport.visible_center_in_viewport_space().into_dvec2() + viewport.offset().into_dvec2(), |pos| pos.into());
		let document_to_viewport = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
		DAffine2::from_translation(document_to_viewport.inverse().transform_point2(viewport_pos - viewport.offset().into_dvec2()))
	}

	/// Runs an intersection test with all layers and a viewport space quad
	pub fn intersect_quad<'a>(&'a self, viewport_quad: graphene_std::renderer::Quad, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		let document_to_viewport = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
		let document_quad = document_to_viewport.inverse() * viewport_quad;

		ClickXRayIter::new(&self.network_interface, XRayTarget::area(quad_to_kurbo(document_quad)))
	}

	/// Runs an intersection test with all layers and a viewport space quad; ignoring artboards
	pub fn intersect_quad_no_artboards<'a>(&'a self, viewport_quad: graphene_std::renderer::Quad, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		self.intersect_quad(viewport_quad, viewport).filter(|layer| !self.network_interface.is_artboard(&layer.to_node(), &[]))
	}

	/// Runs an intersection test with all layers and a viewport space polygon path
	pub fn intersect_polygon<'a>(&'a self, mut viewport_polygon: BezPath, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		let document_to_viewport = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
		viewport_polygon.apply_affine(Affine::new(document_to_viewport.inverse().to_cols_array()));

		ClickXRayIter::new(&self.network_interface, XRayTarget::area(viewport_polygon))
	}

	/// Runs an intersection test with all layers and a viewport space polygon path; ignoring artboards
	pub fn intersect_polygon_no_artboards<'a>(&'a self, viewport_polygon: BezPath, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		self.intersect_polygon(viewport_polygon, viewport)
			.filter(|layer| !self.network_interface.is_artboard(&layer.to_node(), &[]))
	}

	pub fn is_layer_fully_inside(&self, layer: &LayerNodeIdentifier, quad: graphene_std::renderer::Quad) -> bool {
		// Get the bounding box of the layer in document space
		let Some(bounding_box) = self.metadata().bounding_box_viewport(*layer) else { return false };

		// Check if the bounding box is fully within the selection quad
		let [top_left, bottom_right] = bounding_box;

		let quad_bbox = quad.bounding_box();

		let quad_left = quad_bbox[0].x;
		let quad_right = quad_bbox[1].x;
		let quad_top = quad_bbox[0].y.max(quad_bbox[1].y); // Correct top
		let quad_bottom = quad_bbox[0].y.min(quad_bbox[1].y); // Correct bottom

		// Extract layer's bounding box coordinates
		let layer_left = top_left.x;
		let layer_right = bottom_right.x;
		let layer_top = bottom_right.y;
		let layer_bottom = top_left.y;

		layer_left >= quad_left && layer_right <= quad_right && layer_top <= quad_top && layer_bottom >= quad_bottom
	}

	/// Those of the layers that are all inside a viewport space polygon path.
	pub fn layers_fully_inside_polygon(&self, layers: Vec<LayerNodeIdentifier>, viewport: &ViewportMessageHandler, mut viewport_polygon: BezPath) -> Vec<LayerNodeIdentifier> {
		let document_to_viewport = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
		viewport_polygon.apply_affine(Affine::new(document_to_viewport.inverse().to_cols_array()));
		let area = TargetArea::new(viewport_polygon);

		let metadata = self.metadata();
		let is_inside = |&layer: &LayerNodeIdentifier| {
			let layer_transform = metadata.transform_to_document(layer);
			metadata
				.click_targets(layer)
				.is_some_and(|targets| targets.iter().all(|target| target.is_within_area(&area, layer_transform)))
		};
		layers.into_iter().filter(is_inside).collect()
	}

	/// Find all of the layers that were clicked on from a viewport space location
	pub fn click_xray(&self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'_> {
		let document_to_viewport = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
		let point = document_to_viewport.inverse().transform_point2(ipp.mouse.position);
		ClickXRayIter::new(&self.network_interface, XRayTarget::Point(point))
	}

	/// Find the deepest layer given in the sorted array (by returning the one which is not a folder from the list of layers under the click location).
	pub fn find_deepest(&self, node_list: &[LayerNodeIdentifier]) -> Option<LayerNodeIdentifier> {
		node_list
			.iter()
			.find(|&&layer| {
				if layer != LayerNodeIdentifier::ROOT_PARENT {
					!layer.has_children(self.network_interface.document_metadata())
				} else {
					log::error!("ROOT_PARENT should not exist in find_deepest");
					false
				}
			})
			.copied()
	}

	/// Find layers under the location in viewport space that was clicked, listed by their depth in the layer tree hierarchy.
	pub fn click_list<'a>(&'a self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		self.click_xray(ipp, viewport)
			.filter(move |&layer| !self.network_interface.is_artboard(&layer.to_node(), &[]))
			.skip_while(|&layer| layer == LayerNodeIdentifier::ROOT_PARENT)
			.scan(true, |last_had_children, layer| {
				if *last_had_children {
					*last_had_children = layer.has_children(self.network_interface.document_metadata());
					Some(layer)
				} else {
					None
				}
			})
	}

	/// Find layers (including artboards) under the location in viewport space that was clicked, listed by their depth in the layer tree hierarchy.
	pub fn click_list_with_artboards<'a>(&'a self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		self.click_xray(ipp, viewport)
			.skip_while(|&layer| layer == LayerNodeIdentifier::ROOT_PARENT)
			.scan(true, |last_had_children, layer| {
				if *last_had_children {
					*last_had_children = layer.has_children(self.network_interface.document_metadata());
					Some(layer)
				} else {
					None
				}
			})
	}

	pub fn click_list_no_parents<'a>(&'a self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) -> impl Iterator<Item = LayerNodeIdentifier> + use<'a> {
		self.click_xray(ipp, viewport)
			.filter(move |&layer| !self.network_interface.is_artboard(&layer.to_node(), &[]) && !layer.has_children(self.network_interface.document_metadata()))
	}

	/// Find the deepest layer that has been clicked on from a location in viewport space.
	pub fn click(&self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) -> Option<LayerNodeIdentifier> {
		self.click_list(ipp, viewport).last()
	}

	pub fn click_based_on_position(&self, mouse_snapped_positon: DVec2) -> Option<LayerNodeIdentifier> {
		ClickXRayIter::new(&self.network_interface, XRayTarget::Point(mouse_snapped_positon))
			.filter(move |&layer| !self.network_interface.is_artboard(&layer.to_node(), &[]))
			.skip_while(|&layer| layer == LayerNodeIdentifier::ROOT_PARENT)
			.scan(true, |last_had_children, layer| {
				if *last_had_children {
					*last_had_children = layer.has_children(self.network_interface.document_metadata());
					Some(layer)
				} else {
					None
				}
			})
			.last()
	}

	pub fn document_network(&self) -> &NodeNetwork {
		self.network_interface.document_network()
	}

	pub fn metadata(&self) -> &DocumentMetadata {
		self.network_interface.document_metadata()
	}

	/// The document's artboards with their names, called "Artboard" while left unnamed, from the top of the Layers panel down.
	pub fn artboard_names(&self) -> Vec<(LayerNodeIdentifier, String)> {
		self.artboards_with_given_names().map(|(layer, name)| (layer, name.unwrap_or_else(|| "Artboard".to_string()))).collect()
	}

	/// Each artboard's layer with the name the user gave it, or `None` if it's unnamed.
	pub fn artboards_with_given_names(&self) -> impl Iterator<Item = (LayerNodeIdentifier, Option<String>)> + '_ {
		(self.metadata().all_layers()).filter(|&layer| self.network_interface.is_artboard(&layer.to_node(), &[])).map(|layer| {
			let name = (self.network_interface.node_metadata(&layer.to_node(), &[]))
				.map(|node| node.persistent_metadata.display_name.clone())
				.filter(|name| !name.is_empty());
			(layer, name)
		})
	}

	pub fn breadcrumb_network_path(&self) -> &[NodeId] {
		&self.breadcrumb_network_path
	}

	fn stored_name(&self) -> Option<&str> {
		let attribute = self.storage()?.registry().attributes.get(DOCUMENT_NAME_ATTRIBUTE).filter(|attribute| !attribute.deleted)?;
		match &attribute.value {
			document_graph_storage::Value::Str(name) => Some(name),
			_ => None,
		}
	}

	/// Puts the document's name in its storage, returning whether it wasn't already there.
	pub fn stage_name_attribute(&mut self) -> bool {
		if self.stored_name() == Some(self.name.as_str()) {
			return false;
		}
		let delta = document_graph_storage::AttributeDelta {
			key: DOCUMENT_NAME_ATTRIBUTE.to_string(),
			value: Some(document_graph_storage::Value::Str(self.name.clone())),
		};
		let Some(gsd) = self.storage_mut() else { return true };
		if let Err(error) = gsd.stage_ops([document_graph_storage::RegistryDelta::ChangeDocumentAttribute { delta }]) {
			log::error!("Staging the document name failed: {error}");
		}
		true
	}

	pub fn adopt_name_from_storage(&mut self) -> bool {
		let Some(name) = self.stored_name().filter(|name| *name != self.name).map(str::to_string) else {
			return false;
		};
		self.name = name;
		true
	}

	/// Path to the subnetwork that the user's selection is currently scoped to.
	/// Empty when the selection lives in the root document network.
	pub fn selection_network_path(&self) -> &[NodeId] {
		&self.selection_network_path
	}

	/// The `Gsd` working copy, `None` until the mount future resolves.
	pub fn storage(&self) -> Option<&document_format::GsdV1> {
		self.history.storage()
	}

	pub fn declarations(&self) -> &document_graph_storage::Declarations {
		self.history.declarations()
	}

	/// Mutable access to the `Gsd` working copy.
	pub fn storage_mut(&mut self) -> Option<&mut document_format::GsdV1> {
		self.history.storage_mut()
	}

	/// Attach the `Gsd` working copy once the mount future resolves, with the declarations it references.
	pub fn set_storage(&mut self, mut storage: document_format::GsdV1, declarations: Declarations, byte_store: Arc<dyn ResourceStorage>) {
		storage.set_byte_store(byte_store);
		self.history.set_storage(storage, declarations);
		if let Some(storage) = self.history.storage() {
			self.guides.read_from(storage.registry());
		}
	}

	/// Takes up the guides that storage holds, as after an undo or an edit by someone else, unless a step in the history is shown in place of the current state.
	pub(crate) fn adopt_guides_from_storage(&mut self, responses: &mut VecDeque<Message>) {
		if self.history_preview.is_some() {
			return;
		}
		let Some(storage) = self.history.storage() else { return };

		if self.guides.read_from(storage.registry()) {
			guides_changed(responses);
		}
	}

	pub(crate) fn end_storage_interaction(&mut self) {
		self.history.end_storage_interaction();
	}

	/// Retire the pending staged hot ops into durable Gsd history as one undo unit.
	pub(crate) fn retire_storage_interaction(&mut self) {
		self.history.retire_storage_interaction();
	}

	/// Marks the working copy as needing a whole-document stage on its next commit, for a change to the
	/// runtime that went unrecorded.
	pub(crate) fn require_whole_document_stage(&mut self) {
		self.history.require_whole_document_stage();
		self.network_interface.invalidate_runtime_feed();
	}

	/// Stages what the store recorded since the last commit into the `Gsd` working copy.
	///
	/// The batch boundary: everything the interface recorded since the last one is this commit's batch.
	/// Draining happens whether or not a working copy is mounted, so the buffer cannot grow across a
	/// session that never mounts one.
	pub fn commit_storage_snapshot(&mut self, byte_store: &dyn graph_craft::application_io::resource::ResourceStorage) {
		self.network_interface.settle_definitions();
		let deltas = self.network_interface.take_deltas();
		self.auto_saved_contents = None;
		if self.history.storage().is_none() {
			return;
		}

		let view_settings = self.storage_view_settings();
		self.history.stage_snapshot(&deltas, &self.network_interface, &self.resources.registry, view_settings, byte_store);
	}

	/// Stages edits made after a transaction finished, such as those queued behind an `AddTransaction`, whose commit runs
	/// first. They belong to the undo step that just ended, so they must reach storage before it closes.
	fn stage_edits_outside_transaction(&mut self, byte_store: &dyn graph_craft::application_io::resource::ResourceStorage) {
		if self.network_interface.transaction_status() == TransactionStatus::Finished && self.network_interface.has_deltas() {
			self.commit_storage_snapshot(byte_store);
		}
	}

	/// The per-peer view settings that ride along with either kind of staging.
	fn storage_view_settings(&self) -> std::collections::BTreeMap<String, document_graph_storage::Value> {
		use crate::messages::portfolio::document::utility_types::network_interface::storage_metadata::DocumentSettings;

		DocumentSettings {
			document_ptz: &self.document_ptz,
			render_mode: &self.render_mode,
			overlays_visibility: &self.overlays_visibility_settings,
			rulers_visible: self.rulers_visible,
			ruler_origin: self.ruler_origin,
			guide_settings: &self.guides.settings,
			snapping_state: &self.snapping_state,
			collapsed: &self.collapsed,
		}
		.to_view_map()
	}

	/// Restore `view_settings` map into the document.
	pub fn apply_stored_document_settings(&mut self, view_settings: &std::collections::BTreeMap<String, document_graph_storage::Value>) {
		use document_graph_storage::attr::session::doc;

		fn decode<T: serde::de::DeserializeOwned>(view_settings: &std::collections::BTreeMap<String, document_graph_storage::Value>, key: &str) -> Option<T> {
			view_settings.get(key).and_then(|value| document_graph_storage::from_value(value).ok())
		}

		if let Some(value) = decode(view_settings, doc::PTZ) {
			self.document_ptz = value;
		}
		if let Some(value) = decode(view_settings, doc::RENDER_MODE) {
			self.render_mode = value;
		}
		if let Some(value) = decode(view_settings, doc::OVERLAYS) {
			self.overlays_visibility_settings = value;
		}
		if let Some(value) = decode(view_settings, doc::RULERS_VISIBLE) {
			self.rulers_visible = value;
		}
		if let Some(value) = decode(view_settings, doc::RULER_ORIGIN) {
			self.ruler_origin = value;
		}
		if let Some(value) = decode(view_settings, doc::GUIDES) {
			self.guides.settings = value;
		}
		if let Some(value) = decode(view_settings, doc::SNAPPING) {
			self.snapping_state = value;
		}
		if let Some(value) = decode(view_settings, doc::COLLAPSED) {
			self.collapsed = value;
		}
	}

	/// Rebuild the resource registry from storage, or keep it on failure. `Resource` inputs resolve through it.
	fn refresh_resource_registry(&mut self) {
		let Some(storage) = self.history.storage() else { return };

		let mut resource_registry = match storage.registry().to_resource_registry() {
			Ok(resource_registry) => resource_registry,
			Err(error) => {
				log::error!("Failed to rebuild the resource registry from storage: {error}");
				return;
			}
		};

		// Preserve completed resolutions across undo and redo
		let stored_resources = &storage.registry().resources;
		for resolved in self.resources.registry.resolved() {
			let Some(&hash) = resolved.hash else { continue };

			match resource_registry.info(&resolved.id) {
				// Storage has its own hash, or a peer changed where the resource comes from
				Some(stored) if stored.hash.is_some() || stored.sources != resolved.sources => continue,
				Some(_) => {}
				// Kept for a redo of the undone step that added it
				None if !stored_resources.contains_key(&resolved.id) => resolved.sources.iter().for_each(|source| resource_registry.push_source_back(&resolved.id, source.clone())),
				// Storage holds it with neither a hash nor sources
				None => continue,
			}
			resource_registry.resolve(&resolved.id, hash);
		}

		self.resources.registry = resource_registry;
	}

	/// Queues resolving the resources that history left without a hash, as applying a peer's changes does.
	fn resolve_unresolved_resources(&self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if self.resources.registry.unresolved().next().is_some() {
			responses.add(PortfolioMessage::ResolveDocumentResources { document_id });
		}
	}

	pub(crate) fn stage_pending_edits(&mut self, byte_store: &dyn ResourceStorage) {
		let deltas = self.network_interface.take_deltas();
		if deltas.is_empty() {
			return;
		}
		self.history.stage_graph(&deltas, &self.network_interface, &self.resources.registry, byte_store);
	}

	/// Updates the interface with peer changes, in place unless a rebuild is needed. Returns false and keeps what it can't apply.
	pub(crate) fn apply_remote_changes(&mut self, responses: &mut VecDeque<Message>) -> bool {
		if self.history_preview.is_some() {
			return false;
		}
		let changes = std::mem::take(&mut self.pending_remote);
		if changes.is_empty() {
			return true;
		}
		let open_network_transform = self
			.network_interface
			.network_metadata(&self.breadcrumb_network_path)
			.map(|metadata| metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport);

		if !changes.rebuilt
			&& let Some(gsd) = self.history.storage()
		{
			match self.network_interface.reconcile_remote(gsd.registry(), self.history.declarations(), gsd.blobs(), &changes.touched) {
				Ok(reconciled) => {
					self.finish_remote_reconcile(reconciled, changes.touched.resources, open_network_transform, responses);
					return true;
				}
				Err(ReconcileError::DeclarationMissing(id)) => {
					log::debug!("Remote changes wait for declaration {id}");
					self.pending_remote = changes;
					return false;
				}
				Err(error) => log::warn!("Reconciling remote changes failed, rebuilding the interface instead: {error}"),
			}
		}

		match self.history.rebuild_interface() {
			Some(rebuilt) => {
				self.apply_gsd_cursor_rebuild(rebuilt, open_network_transform, responses);
				true
			}
			None => {
				self.pending_remote = changes;
				false
			}
		}
	}

	fn finish_remote_reconcile(&mut self, reconciled: Reconciled, resources_changed: bool, open_network_transform: Option<DAffine2>, responses: &mut VecDeque<Message>) {
		for path in self.network_interface.paths_reaching(&reconciled.networks) {
			self.network_interface.unload_import_export_ports(&path);
			self.network_interface.unload_outward_wires(&path);
		}
		self.network_interface.load_structure();

		if let Some(gsd) = self.history.storage_mut() {
			gsd.mark_runtime_current();
		}
		if resources_changed {
			self.refresh_resource_registry();
		}

		self.keep_open_network_shown(open_network_transform, responses);
		responses.add(NodeGraphMessage::SendGraph);
		responses.add(NodeGraphMessage::UpdateGraphBarRight);
		responses.add(PortfolioMessage::UpdateOpenDocumentsList);
		responses.add(NodeGraphMessage::SelectedNodesUpdated);
		responses.add(NodeGraphMessage::ForceRunDocumentGraph);
	}

	/// Keeps the graph showing the open network across a reconcile, which can rebuild its view state or remove it.
	/// The graph leaves the networks along the breadcrumb path that no longer exist, such as a copy an undo took back,
	/// and otherwise keeps the open network panned and zoomed as it was.
	fn keep_open_network_shown(&mut self, open_network_transform: Option<DAffine2>, responses: &mut VecDeque<Message>) {
		let network_exists = |network_path: &[NodeId]| self.network_interface.nested_network(network_path).is_some();
		if !network_exists(&self.selection_network_path) {
			self.selection_network_path.clone_from(&self.breadcrumb_network_path);
		}
		if network_exists(&self.breadcrumb_network_path) {
			if let Some(transform) = open_network_transform {
				self.network_interface.set_transform(transform, &self.breadcrumb_network_path);
			}
			return;
		}

		let existing_depth = (0..self.breadcrumb_network_path.len())
			.rev()
			.find(|depth| network_exists(&self.breadcrumb_network_path[..*depth]))
			.unwrap_or(0);
		self.breadcrumb_network_path.truncate(existing_depth);
		self.selection_network_path.clone_from(&self.breadcrumb_network_path);
		self.network_interface.unload_import_export_ports(&self.breadcrumb_network_path);
		responses.add(DocumentMessage::PTZUpdate);
		responses.add(NodeGraphMessage::UpdateNodeGraphWidth);
	}

	pub(crate) fn cache_declaration_bytes(&mut self, hash: ResourceHash, bytes: &[u8]) -> bool {
		self.history.cache_declaration_bytes(hash, bytes)
	}

	pub(crate) fn undecoded_declaration_hashes(&self) -> Vec<ResourceHash> {
		self.history.undecoded_declaration_hashes()
	}

	/// Swap in the interface rebuilt from the `Gsd` cursor. Always overwrites the interface.
	fn apply_gsd_cursor_rebuild(&mut self, mut rebuilt: NodeNetworkInterface, open_network_transform: Option<DAffine2>, responses: &mut VecDeque<Message>) {
		rebuilt.copy_all_transient_view_state(&self.network_interface);
		std::mem::swap(&mut rebuilt.resolved_types, &mut self.network_interface.resolved_types);
		rebuilt.load_structure();

		self.network_interface = rebuilt;
		self.pending_remote = Default::default();
		if let Some(gsd) = self.history.storage_mut() {
			gsd.mark_runtime_current();
		}
		self.refresh_resource_registry();

		self.keep_open_network_shown(open_network_transform, responses);
		responses.add(NodeGraphMessage::SendGraph);
		responses.add(NodeGraphMessage::UpdateGraphBarRight);
		responses.add(PortfolioMessage::UpdateOpenDocumentsList);
		responses.add(NodeGraphMessage::SelectedNodesUpdated);
		responses.add(NodeGraphMessage::ForceRunDocumentGraph);
	}

	pub fn serialize_document(&self) -> String {
		let val = serde_json::to_string(&document_graph_storage::FiniteFloats(self));
		// We fully expect the serialization to succeed
		val.unwrap()
	}

	pub fn deserialize_document(serialized_content: &str) -> Result<Self, EditorError> {
		// Every field has a default, so any JSON object would deserialize, and only one holding a node network is taken for a document
		#[derive(serde::Deserialize)]
		struct NetworkPresence {
			network_interface: Option<serde::de::IgnoredAny>,
			// TODO: Eventually remove this document upgrade code
			network: Option<serde::de::IgnoredAny>,
		}
		let presence = serde_json::from_str::<NetworkPresence>(serialized_content).map_err(|e| EditorError::DocumentDeserialization(e.to_string()))?;
		if presence.network_interface.is_none() && presence.network.is_none() {
			return Err(EditorError::DocumentDeserialization("The file holds no node network, so it isn't a Graphite document".into()));
		}

		// The current format would take one without a `network_interface` for an empty document, so only the old format can load it
		let current_format = presence
			.network_interface
			.map(|_| deserialize_replacing_null_floats_with_zero::<DocumentMessageHandler>(serialized_content));

		let mut document_message_handler = current_format
			.unwrap_or_else(|| Err(serde::de::Error::missing_field("network_interface")))
			.or_else(|e: serde_json::Error| {
				log::warn!("Failed to directly load document with the following error: {e}. Trying old DocumentMessageHandler.");
				// TODO: Eventually remove this document upgrade code
				#[derive(Debug, serde::Serialize, serde::Deserialize)]
				pub struct OldDocumentMessageHandler {
					// ============================================
					// Fields that are saved in the document format
					// ============================================
					//
					/// The node graph that generates this document's artwork.
					/// It recursively stores its sub-graphs, so this root graph is the whole snapshot of the document content.
					pub network: OldNodeNetwork,
					/// List of the [`NodeId`]s that are currently selected by the user.
					pub selected_nodes: SelectedNodes,
					/// List of the [`LayerNodeIdentifier`]s that are currently collapsed by the user in the Layers panel.
					/// Collapsed means that the expansion arrow isn't set to show the children of these layers.
					pub collapsed: CollapsedLayers,
					/// The name of the document, which is displayed in the tab and title bar of the editor.
					pub name: String,
					/// The full Git commit hash of the Graphite repository that was used to build the editor.
					/// We save this to provide a hint about which version of the editor was used to create the document.
					pub commit_hash: String,
					/// The current pan, tilt, and zoom state of the viewport's view of the document canvas.
					pub document_ptz: PTZ,
					/// The current mode that the user has set for rendering the document within the viewport.
					/// This is usually "Normal" but can be set to "Outline" or "Pixels" to see the canvas differently.
					pub view_mode: RenderMode,
					/// Sets whether or not all the viewport overlays should be drawn on top of the artwork.
					/// This includes tool interaction visualizations (like the transform cage and path anchors/handles), the grid, and more.
					pub overlays_visibility_settings: OverlaysVisibilitySettings,
					/// Sets whether or not the rulers should be drawn along the top and left edges of the viewport area.
					pub rulers_visible: bool,
					/// Sets whether or not the node graph is drawn (as an overlay) on top of the viewport area, or otherwise if it's hidden.
					pub graph_view_overlay_open: bool,
					/// The current user choices for snapping behavior, including whether snapping is enabled at all.
					pub snapping_state: SnappingState,
				}

				serde_json::from_str::<OldDocumentMessageHandler>(serialized_content).map(|old_message_handler| DocumentMessageHandler {
					network_interface: NodeNetworkInterface::from_old_network(old_message_handler.network),
					collapsed: old_message_handler.collapsed,
					commit_hash: old_message_handler.commit_hash,
					document_ptz: old_message_handler.document_ptz,
					render_mode: old_message_handler.view_mode,
					overlays_visibility_settings: old_message_handler.overlays_visibility_settings,
					rulers_visible: old_message_handler.rulers_visible,
					graph_view_overlay_open: old_message_handler.graph_view_overlay_open,
					snapping_state: old_message_handler.snapping_state,
					..Default::default()
				})
			})
			.map_err(|e| EditorError::DocumentDeserialization(e.to_string()))?;

		// TODO: Eventually remove this document upgrade code
		// Documents saved before the grid had its own visibility toggle showed it whenever grid snapping was on
		if !serialized_content.contains("\"grid_visible\":") {
			document_message_handler.snapping_state.grid_visible = document_message_handler.snapping_state.grid_snapping;
		}

		Ok(document_message_handler)
	}

	/// Builds the layer structure tree by traversing the node graph directly.
	/// Unlike the canonical `structure` field of [`DocumentMetadata`] (which stores single-parent relationships), this allows
	/// the same layer to appear under multiple parents when the graph feeds the same child content into separate parent layers.
	fn build_layer_structure(&self) -> Vec<LayerStructureEntry> {
		let network = &self.network_interface;

		let Some(root_node) = network.root_node(&[]) else { return Vec::new() };
		let Some(first_root_layer_id) = network
			.upstream_flow_back_from_nodes(vec![root_node.node_id], &[], FlowType::PrimaryFlow)
			.find(|node_id| network.is_layer(node_id, &[]))
		else {
			return Vec::new();
		};

		let selected_layers: HashSet<NodeId> = network.selected_nodes().selected_layers(self.metadata()).map(LayerNodeIdentifier::to_node).collect();

		let ancestors = HashSet::new();
		let tree_path = Vec::new();
		let mut root_entries = Vec::new();

		// The first root layer is the topmost entry
		root_entries.push(self.build_layer_entry(first_root_layer_id, &ancestors, &selected_layers, &tree_path));

		// Layers in the primary flow (input[0] chain) from the first root layer are root-level siblings
		let mut root_ancestors = HashSet::new();
		root_ancestors.insert(first_root_layer_id);

		for sibling_id in network.upstream_flow_back_from_nodes(vec![first_root_layer_id], &[], FlowType::PrimaryFlow).skip(1) {
			if network.is_layer(&sibling_id, &[]) && !root_ancestors.contains(&sibling_id) {
				root_entries.push(self.build_layer_entry(sibling_id, &root_ancestors, &selected_layers, &tree_path));
			}
		}

		root_entries
	}

	/// Builds a single `LayerStructureEntry` for the given layer, including its `children_present` flag,
	/// `descendant_selected` flag, and (if expanded) its children collected from the graph.
	fn build_layer_entry(&self, layer_id: NodeId, ancestors: &HashSet<NodeId>, selected_layers: &HashSet<NodeId>, parent_tree_path: &[NodeId]) -> LayerStructureEntry {
		let mut tree_path = parent_tree_path.to_vec();
		tree_path.push(layer_id);

		let mut child_ancestors = ancestors.clone();
		child_ancestors.insert(layer_id);

		let children_present = self.has_layer_children_in_graph(layer_id, &child_ancestors);

		let collapsed = self.collapsed.0.contains(&tree_path);

		let children = if children_present && !collapsed {
			self.collect_layer_children(layer_id, &child_ancestors, selected_layers, &tree_path)
		} else {
			Vec::new()
		};

		// Compute whether any descendant is selected (checking expanded children and, if collapsed, via graph traversal)
		let descendant_selected = if !children.is_empty() {
			children.iter().any(|child| child.descendant_selected || selected_layers.contains(&child.layer_id))
		} else if children_present {
			// Layer is collapsed but has children, so check via graph traversal
			self.has_selected_descendant_in_graph(layer_id, &child_ancestors, selected_layers)
		} else {
			false
		};

		let chain_rows = if self.layers_panel_expanded_chains.contains(&layer_id) {
			self.network_interface.layer_chain_nodes(layer_id, &[]).len() as u32
		} else {
			0
		};

		LayerStructureEntry {
			layer_id,
			children,
			children_present,
			descendant_selected,
			selected: selected_layers.contains(&layer_id),
			visible: self.network_interface.is_visible(&layer_id, &[]),
			unlocked: !self.network_interface.is_locked(&layer_id, &[]),
			chain_rows,
		}
	}

	/// Checks whether a layer has any child layers reachable via horizontal flow in the graph.
	fn has_layer_children_in_graph(&self, layer_id: NodeId, child_ancestors: &HashSet<NodeId>) -> bool {
		let network = &self.network_interface;

		network
			.upstream_flow_back_from_nodes(vec![layer_id], &[], FlowType::HorizontalFlow)
			.skip(1)
			.any(|id| network.is_layer(&id, &[]) && !child_ancestors.contains(&id))
	}

	/// Checks whether any descendant layer in the graph (via horizontal + primary flow) is selected.
	/// Used when a layer is collapsed to determine if the ancestor-of-selected indicator should show.
	fn has_selected_descendant_in_graph(&self, layer_id: NodeId, ancestors: &HashSet<NodeId>, selected_layers: &HashSet<NodeId>) -> bool {
		let network = &self.network_interface;

		// Find child layers via horizontal flow
		let mut stack: Vec<NodeId> = network
			.upstream_flow_back_from_nodes(vec![layer_id], &[], FlowType::HorizontalFlow)
			.skip(1)
			.filter(|node_id| network.is_layer(node_id, &[]) && !ancestors.contains(node_id))
			.collect();

		let mut visited = ancestors.clone();

		// Iteratively explore all descendant layers via a depth-first traversal
		while let Some(current_id) = stack.pop() {
			// Skip already-visited layers to avoid infinite loops from graph cycles
			if !visited.insert(current_id) {
				continue;
			}

			// Found a selected descendant, the ancestor indicator should be shown
			if selected_layers.contains(&current_id) {
				return true;
			}

			// Check this layer's children via horizontal flow
			for node_id in network.upstream_flow_back_from_nodes(vec![current_id], &[], FlowType::HorizontalFlow).skip(1) {
				if network.is_layer(&node_id, &[]) && !visited.contains(&node_id) {
					stack.push(node_id);
				}
			}

			// Check stacked siblings via primary flow
			for node_id in network.upstream_flow_back_from_nodes(vec![current_id], &[], FlowType::PrimaryFlow).skip(1) {
				if network.is_layer(&node_id, &[]) && !visited.contains(&node_id) {
					stack.push(node_id);
				}
			}
		}

		false
	}

	/// Collects the child entries for a given layer by traversing its horizontal and primary flows.
	/// The horizontal flow (a layer's secondary input chain) finds nested content layers, and the
	/// primary flow from those (their stack's top output) finds stacked siblings at the same depth.
	/// `ancestors` contains layer IDs in the current path from root, used for cycle prevention.
	fn collect_layer_children(&self, layer_id: NodeId, ancestors: &HashSet<NodeId>, selected_layers: &HashSet<NodeId>, tree_path: &[NodeId]) -> Vec<LayerStructureEntry> {
		let network = &self.network_interface;

		// Find the first nested layer via horizontal flow (content inside this layer)
		let Some(nested_id) = network
			.upstream_flow_back_from_nodes(vec![layer_id], &[], FlowType::HorizontalFlow)
			.skip(1)
			.find(|id| network.is_layer(id, &[]))
		else {
			return Vec::new();
		};

		// Cycle detected, this layer is already an ancestor in the current branch
		if ancestors.contains(&nested_id) {
			return Vec::new();
		}

		// The nested layer is the first child at this depth level
		let mut children = vec![self.build_layer_entry(nested_id, ancestors, selected_layers, tree_path)];

		// Primary flow from the nested layer finds stacked siblings (more children of this layer)
		for sibling_id in network.upstream_flow_back_from_nodes(vec![nested_id], &[], FlowType::PrimaryFlow).skip(1) {
			if network.is_layer(&sibling_id, &[]) && !ancestors.contains(&sibling_id) {
				children.push(self.build_layer_entry(sibling_id, ancestors, selected_layers, tree_path));
			}
		}

		children
	}

	/// Collects tree paths for all descendant layers of the given tree path by traversing the graph.
	/// Used for recursive collapse to find all expandable descendants.
	fn collect_descendant_tree_paths(&self, tree_path: &[NodeId]) -> Vec<Vec<NodeId>> {
		let Some(&layer_id) = tree_path.last() else { return Vec::new() };
		let network = &self.network_interface;

		let mut paths = Vec::new();
		let mut stack: Vec<(NodeId, Vec<NodeId>)> = Vec::new();

		// Seed with child layers via horizontal flow
		for node_id in network.upstream_flow_back_from_nodes(vec![layer_id], &[], FlowType::HorizontalFlow).skip(1) {
			if network.is_layer(&node_id, &[]) {
				let mut child_path = tree_path.to_vec();
				child_path.push(node_id);
				stack.push((node_id, child_path));
			}
		}

		let mut visited = HashSet::new();

		// Depth-first traversal collecting all unique descendant tree paths
		while let Some((current_id, current_path)) = stack.pop() {
			// Skip paths we've already visited to prevent cycles
			if !visited.insert(current_path.clone()) {
				continue;
			}

			// Record this descendant's tree path for collapsing
			paths.push(current_path.clone());

			// Add nested content layers found via horizontal flow
			for node_id in network.upstream_flow_back_from_nodes(vec![current_id], &[], FlowType::HorizontalFlow).skip(1) {
				if network.is_layer(&node_id, &[]) {
					let mut child_path = current_path.clone();
					child_path.push(node_id);
					stack.push((node_id, child_path));
				}
			}

			// Add stacked sibling layers found via primary flow
			for node_id in network.upstream_flow_back_from_nodes(vec![current_id], &[], FlowType::PrimaryFlow).skip(1) {
				if network.is_layer(&node_id, &[]) {
					// Siblings share the same parent path (everything up to the last element of current_path)
					let mut sibling_path = current_path[..current_path.len() - 1].to_vec();
					sibling_path.push(node_id);
					stack.push((node_id, sibling_path));
				}
			}
		}

		paths
	}

	pub fn undo_with_history(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let stored_name = self.stored_name().map(str::to_string);
		// Alone, the step enters history first so it stays on the History panel once undone
		if !self.is_in_session() {
			self.history.retire_storage_interaction();
		}
		if self.history.undo(self.is_in_session()) {
			self.follow_storage_changes(stored_name, responses);
			responses.add(PortfolioMessage::AutoSaveDocument { document_id });
		}
	}

	pub fn redo_with_history(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let stored_name = self.stored_name().map(str::to_string);
		if self.history.redo() {
			self.follow_storage_changes(stored_name, responses);
			responses.add(PortfolioMessage::AutoSaveDocument { document_id });
		}
	}

	/// Takes back the open transaction along with the steps made since there were `steps_made`, leaving nothing to redo.
	fn abort_steps_since(&mut self, document_id: DocumentId, steps_made: usize, byte_store: &dyn ResourceStorage, responses: &mut VecDeque<Message>) {
		let open_transaction_has_edits = self.network_interface.transaction_status() == TransactionStatus::Modified;
		if open_transaction_has_edits {
			// Staged so they are taken back with the steps before them
			self.commit_storage_snapshot(byte_store);
		}
		let steps = self.history.steps_made().saturating_sub(steps_made);

		let stored_name = self.stored_name().map(str::to_string);
		let in_session = self.is_in_session();
		let discarded = (0..steps).take_while(|_| self.history.discard_step(in_session)).count();
		if discarded == 0 {
			return;
		}

		// Staging the open transaction's edits made storage's own redo unreachable
		if open_transaction_has_edits {
			self.history.clear_redo();
		}
		self.follow_storage_changes(stored_name, responses);
		responses.add(PortfolioMessage::AutoSaveDocument { document_id });
	}

	/// Makes a History panel change in storage and drops the steps redo could bring back, which are off the head's line.
	fn change_history_line(&mut self, document_id: DocumentId, rev: Rev, change: LineChange, viewport: &ViewportMessageHandler, byte_store: &dyn ResourceStorage, responses: &mut VecDeque<Message>) {
		if self.network_interface.transaction_status() != TransactionStatus::Finished {
			return;
		}
		self.end_history_preview(viewport, responses);
		responses.add(EventMessage::ToolAbort);
		self.apply_history_line_change(document_id, rev, change, byte_store, responses);
	}

	/// Shows the document as it was once `rev` was done, in place of the current state until the preview ends.
	fn preview_history_step(&mut self, rev: Rev, viewport: &ViewportMessageHandler, byte_store: &dyn ResourceStorage, responses: &mut VecDeque<Message>) {
		if self.network_interface.transaction_status() != TransactionStatus::Finished {
			return;
		}
		if self.history_preview.is_none() {
			self.stage_edits_outside_transaction(byte_store);
		}
		let Some((past, past_registry)) = self.history.interface_at(rev) else { return };

		self.node_graph_handler.graph_ui.stop_animations(responses);
		responses.add(EventMessage::ToolAbort);
		let replaced = self.install_history_snapshot(past, viewport);
		let mut replaced_guides = stored_guides(&past_registry);
		self.guides.swap_lines(&mut replaced_guides);

		// Previewing another step keeps what the first preview replaced, which is the current state
		let (current, current_guides) = match self.history_preview.take() {
			Some(preview) => (preview.current, preview.current_guides),
			None => (replaced, replaced_guides),
		};
		self.history_preview = Some(HistoryPreview { rev, current, current_guides });
		self.show_installed_interface(responses);
	}

	/// Returns from a preview to the current state, and gives the step it showed.
	fn end_history_preview(&mut self, viewport: &ViewportMessageHandler, responses: &mut VecDeque<Message>) -> Option<Rev> {
		let mut preview = self.history_preview.take()?;
		self.install_history_snapshot(preview.current, viewport);
		self.guides.swap_lines(&mut preview.current_guides);
		self.show_installed_interface(responses);
		self.apply_remote_changes(responses);
		self.adopt_guides_from_storage(responses);
		Some(preview.rev)
	}

	/// The step shown in place of the current state.
	pub fn previewed_history_step(&self) -> Option<Rev> {
		self.history_preview.as_ref().map(|preview| preview.rev)
	}

	/// Runs `action` with the current state installed in place of a previewed step.
	pub fn with_current_state<T>(&mut self, action: impl FnOnce(&mut Self) -> T) -> T {
		let Some(mut preview) = self.history_preview.take() else { return action(self) };

		std::mem::swap(&mut self.network_interface, &mut preview.current);
		self.guides.swap_lines(&mut preview.current_guides);
		let result = action(self);
		std::mem::swap(&mut self.network_interface, &mut preview.current);
		self.guides.swap_lines(&mut preview.current_guides);

		self.history_preview = Some(preview);
		result
	}

	/// An edit while previewing continues from the previewed step, leaving the steps after it as a branch. In a session
	/// it applies to the current state instead, since moving the head would move everyone's document.
	fn continue_from_history_preview(&mut self, document_id: DocumentId, viewport: &ViewportMessageHandler, byte_store: &dyn ResourceStorage, responses: &mut VecDeque<Message>) {
		let Some(rev) = self.end_history_preview(viewport, responses) else { return };
		if self.is_in_session() {
			return;
		}

		let place = self.storage().and_then(|gsd| place(gsd.session(), rev));
		match place {
			Some(Place::Undone(steps)) => (0..steps).for_each(|_| self.redo_with_history(document_id, responses)),
			Some(Place::Line(0)) => {}
			Some(Place::Line(_)) | None => self.apply_history_line_change(document_id, rev, LineChange::MoveHead, byte_store, responses),
		}
	}

	fn show_installed_interface(&self, responses: &mut VecDeque<Message>) {
		responses.add(NodeGraphMessage::SelectedNodesUpdated);
		responses.add(NodeGraphMessage::ForceRunDocumentGraph);
		responses.add(DocumentMessage::DocumentStructureChanged);
		responses.add(EventMessage::SelectionChanged);
		guides_changed(responses);
	}

	fn apply_history_line_change(&mut self, document_id: DocumentId, rev: Rev, change: LineChange, byte_store: &dyn ResourceStorage, responses: &mut VecDeque<Message>) {
		self.stage_edits_outside_transaction(byte_store);
		self.history.retire_storage_interaction();
		let stored_name = self.stored_name().map(str::to_string);
		if !self.history.change_line(rev, change) {
			return;
		}
		self.history.clear_redo();
		self.follow_storage_changes(stored_name, responses);
		responses.add(PortfolioMessage::AutoSaveDocument { document_id });
		responses.add(OverlaysMessage::Draw);
		responses.add(EventMessage::SelectionChanged);
	}

	/// Swaps in `snapshot`, keeping the current view, and returns the interface it replaced.
	fn install_history_snapshot(&mut self, mut snapshot: NodeNetworkInterface, viewport: &ViewportMessageHandler) -> NodeNetworkInterface {
		snapshot.copy_all_navigation_metadata(&self.network_interface);
		std::mem::swap(&mut snapshot.resolved_types, &mut self.network_interface.resolved_types);

		let transform = self.navigation_handler.calculate_offset_transform(viewport.center_in_viewport_space().into(), &self.document_ptz);
		snapshot.set_document_to_viewport_transform(transform);

		// Updating the selected nodes needs the structure's metadata
		snapshot.load_structure();
		snapshot.forget_placed_layers();

		std::mem::replace(&mut self.network_interface, snapshot)
	}

	/// Reconciles the interface with storage. The tab takes the stored name only if it changed from `name_before`.
	fn follow_storage_changes(&mut self, name_before: Option<String>, responses: &mut VecDeque<Message>) {
		self.node_graph_handler.graph_ui.stop_animations(responses);
		if let Some(gsd) = self.history.storage_mut() {
			let changes = gsd.take_remote_changes();
			self.pending_remote.extend(changes);
		}
		self.apply_remote_changes(responses);
		self.network_interface.refresh_placed_layers();
		if self.stored_name() != name_before.as_deref() && self.adopt_name_from_storage() {
			responses.add(PortfolioMessage::UpdateOpenDocumentsList);
		}
		self.adopt_guides_from_storage(responses);
	}

	pub(crate) fn is_in_session(&self) -> bool {
		self.storage().is_some_and(|gsd| gsd.role().is_some())
	}

	pub fn can_undo(&self) -> bool {
		// Edits made outside a transaction are staged by the undo itself, then taken back
		let unstaged_edits = self.network_interface.transaction_status() == TransactionStatus::Finished && self.network_interface.has_deltas();
		unstaged_edits || self.history.can_undo(self.is_in_session())
	}

	pub fn can_redo(&self) -> bool {
		self.history.can_redo()
	}

	/// What saving compares to tell whether the document changed since it was saved: its graph and its guides.
	pub fn current_hash(&self) -> u64 {
		let mut hasher = std::hash::DefaultHasher::new();
		std::hash::Hash::hash(&self.network_interface.document_network_hash(), &mut hasher);
		self.guides.hash_into(&mut hasher);
		std::hash::Hasher::finish(&hasher)
	}

	/// Whether guides and the ruler origin are drawn over the canvas, which they aren't over the node graph or with every overlay turned off.
	fn guides_drawn(&self) -> bool {
		!self.graph_view_overlay_open && self.overlays_visibility_settings.all()
	}

	/// Marks the per-person view settings as changed, so the next autosave keeps them.
	fn view_settings_changed(&mut self) {
		self.set_auto_save_state(false);
		self.auto_saved_contents = None;
	}

	pub fn is_auto_saved(&self) -> bool {
		Some(self.current_hash()) == self.auto_saved_hash
	}

	pub fn saved_state_hash(&self) -> String {
		use graphene_std::CacheHash;

		let mut hasher = Blake3Hasher(blake3::Hasher::new());
		self.network_interface.document_network().cache_hash(&mut hasher);
		self.guides.hash_into(&mut hasher);
		hasher.0.finalize().to_hex().to_string()
	}

	/// Whether the document's file holds its current state, which isn't known while a save is underway.
	pub fn is_saved(&self) -> bool {
		self.save_underway.is_none() && Some(self.current_hash()) == self.saved_hash
	}

	/// The name is compared too, since taking a file's name leaves the stored one behind.
	fn is_unchanged_since(&mut self, save: &SaveUnderway, byte_store: &dyn ResourceStorage) -> bool {
		self.commit_storage_snapshot(byte_store);
		self.name == save.name
			&& match (self.storage(), &save.registry) {
				(Some(gsd), Some(registry)) => gsd.registry() == registry,
				_ => self.current_hash() == save.hash,
			}
	}

	/// Starts the next save request that was waiting, once the messages already queued are handled.
	pub fn start_waiting_save(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if let Some(message) = self.waiting_saves.pop_front() {
			responses.add(PortfolioMessage::DocumentPassMessage { document_id, message });
		}
	}

	pub fn is_graph_overlay_open(&self) -> bool {
		self.graph_view_overlay_open
	}

	/// Ends any wire being dragged in the node graph, collapsing a node expanded for it, and returns whether there was one.
	pub fn end_node_graph_wire_in_progress(&mut self, responses: &mut VecDeque<Message>) -> bool {
		if self.node_graph_handler.wire_in_progress_from_connector.is_none() {
			return false;
		}

		self.node_graph_handler.end_wire_in_progress(&mut self.network_interface, &self.selection_network_path, responses);
		true
	}

	/// Whether the view isn't as the last autosave stored it, and hasn't changed since this was last asked.
	/// Writing the whole document over and over while it's being panned could make that choppy.
	pub fn has_unsaved_view_settled(&mut self) -> bool {
		let view = self.stored_view();
		let is_unsaved = self.auto_saved_contents.as_ref().is_none_or(|(_, auto_saved)| *auto_saved != view);
		let is_still = self.last_view.as_ref() == Some(&view);
		self.last_view = Some(view);
		is_unsaved && is_still
	}

	/// Whether the last autosave stored all of the document, given the hash of what one would write now.
	pub fn is_stored_as(&self, contents_hash: u64) -> bool {
		!self.network_interface.has_deltas() && self.auto_saved_contents.as_ref().is_some_and(|&(auto_saved, _)| auto_saved == contents_hash)
	}

	pub fn set_auto_saved_contents(&mut self, contents_hash: u64) {
		self.auto_saved_contents = Some((contents_hash, self.stored_view()));
	}

	fn stored_view(&self) -> StoredView {
		let network_metadata = self.network_interface.network_metadata(&self.breadcrumb_network_path);
		StoredView {
			settings: self.storage_view_settings(),
			node_graph: network_metadata.map(|metadata| metadata.persistent_metadata.navigation_metadata.clone()),
		}
	}

	pub fn set_auto_save_state(&mut self, is_saved: bool) {
		if is_saved {
			self.auto_saved_hash = Some(self.current_hash());
		} else {
			self.auto_saved_hash = None;
		}
	}

	pub fn set_save_state(&mut self, is_saved: bool) {
		if is_saved {
			self.saved_hash = Some(self.current_hash());
		} else {
			self.saved_hash = None;
		}
	}

	/// Finds the artboard that bounds the point in viewport space and be the container of any newly added layers.
	pub fn new_layer_bounding_artboard(&self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) -> LayerNodeIdentifier {
		let container_based_on_selection = self.new_layer_parent(true);

		let container_based_on_clicked_artboard = self
			.click_xray(ipp, viewport)
			.find(|layer| self.network_interface.is_artboard(&layer.to_node(), &[]))
			.unwrap_or(LayerNodeIdentifier::ROOT_PARENT);

		if container_based_on_selection.ancestors(self.metadata()).any(|ancestor| ancestor == container_based_on_clicked_artboard) {
			container_based_on_selection
		} else {
			container_based_on_clicked_artboard
		}
	}

	/// Finds the parent folder which, based on the current selections, should be the container of any newly added layers.
	pub fn new_layer_parent(&self, include_self: bool) -> LayerNodeIdentifier {
		let Some(selected_nodes) = self.network_interface.selected_nodes_in_nested_network(&self.selection_network_path) else {
			warn!("No selected nodes found in new_layer_parent. Defaulting to ROOT_PARENT.");
			return LayerNodeIdentifier::ROOT_PARENT;
		};

		self.network_interface
			.deepest_common_ancestor(&selected_nodes, &self.selection_network_path, include_self)
			.unwrap_or_else(|| self.network_interface.all_artboards().iter().next().copied().unwrap_or(LayerNodeIdentifier::ROOT_PARENT))
	}

	/// The selection split the way it's duplicated and copied. Inside a nested network open in the graph, every selected node counts among the other nodes.
	pub fn partition_selection(&self) -> SelectionParts {
		let selected_nodes = self.network_interface.selected_nodes_in_nested_network(&self.selection_network_path).unwrap_or_default();
		let selected_nodes = selected_nodes.selected_nodes().copied().collect::<Vec<_>>();
		// Redirect dots are part of their wires, so they are copied only along with the nodes they connect
		let selected_nodes = self.network_interface.selection_with_bridging_dots(selected_nodes, &self.selection_network_path);
		if !self.selection_network_path.is_empty() {
			return SelectionParts {
				layers: Vec::new(),
				chain_nodes: Vec::new(),
				other_nodes: selected_nodes,
			};
		}

		let layers = self.network_interface.shallowest_unique_layers(&[]).collect::<Vec<_>>();
		let layer_nodes = layers.iter().map(|layer| layer.to_node()).collect::<Vec<_>>();
		let mut other_nodes = selected_nodes.into_iter().filter(|node_id| !layer_nodes.contains(node_id)).collect::<Vec<_>>();

		// Usually only layers are selected, which skips walking their content
		let mut chain_nodes = Vec::new();
		if !other_nodes.is_empty() {
			let layer_content = self
				.network_interface
				.upstream_flow_back_from_nodes(layer_nodes, &[], FlowType::LayerChildrenUpstreamFlow)
				.collect::<HashSet<_>>();
			other_nodes.retain(|node_id| !layer_content.contains(node_id));

			chain_nodes = self.selected_reorderable_chain_nodes().into_iter().filter(|node_id| other_nodes.contains(node_id)).collect();
			other_nodes.retain(|node_id| !chain_nodes.contains(node_id));

			// Dots leading to a layer or chain node are dropped, since those nodes go separately
			other_nodes = self.network_interface.selection_with_bridging_dots(other_nodes, &[]);
		}

		SelectionParts { layers, chain_nodes, other_nodes }
	}

	/// The given nodes along with the content of any layers among them, in the network open in the graph.
	pub fn with_layer_content(&self, node_ids: &[NodeId]) -> Vec<NodeId> {
		let layers = node_ids
			.iter()
			.copied()
			.filter(|node_id| self.network_interface.is_layer(node_id, &self.selection_network_path))
			.collect();
		let content = self
			.network_interface
			.upstream_flow_back_from_nodes(layers, &self.selection_network_path, FlowType::LayerChildrenUpstreamFlow);

		node_ids.iter().copied().chain(content).collect::<HashSet<_>>().into_iter().collect()
	}

	/// The selected nodes that can be reordered in layers' chains, ordered by their layer's place in the Layers panel, then from the layer outward.
	pub fn selected_reorderable_chain_nodes(&self) -> Vec<NodeId> {
		let selected_nodes = self.network_interface.selected_nodes().selected_nodes().copied().collect::<HashSet<_>>();

		// Only walk the layers' chains, in O(nodes in all chains), when something other than layers is selected
		if selected_nodes.iter().all(|node_id| self.network_interface.is_layer(node_id, &[])) {
			return Vec::new();
		}

		let mut chain_nodes = Vec::new();
		for layer in self.metadata().all_layers() {
			for node_id in self.network_interface.reorderable_chain(layer.to_node(), &[]) {
				if selected_nodes.contains(&node_id) && !chain_nodes.contains(&node_id) {
					chain_nodes.push(node_id);
				}
			}
		}
		chain_nodes
	}

	pub fn get_calculated_insert_index(metadata: &DocumentMetadata, selected_nodes: &SelectedNodes, parent: LayerNodeIdentifier) -> usize {
		let selected: HashSet<NodeId> = selected_nodes.selected_nodes().copied().collect();
		let is_selected = |layer: LayerNodeIdentifier| selected.contains(&layer.to_node());
		let holds_selected = |child: LayerNodeIdentifier| is_selected(child) || child.descendants(metadata).any(is_selected);
		parent.children(metadata).position(holds_selected).unwrap_or(0)
	}

	/// Moves the layers by a distance in document space, taken into the space of what each is inside of so it doesn't depend on which view has rendered.
	/// Those inside something squashed flat stay as they are.
	pub fn translations(&self, layers: &[LayerNodeIdentifier], by: DVec2, skip_rerender: bool) -> Vec<Message> {
		let translation = |layer: LayerNodeIdentifier| {
			let message = GraphOperationMessage::TransformChange {
				layer,
				transform: DAffine2::from_translation(self.metadata().document_to_parent(layer)?.transform_vector2(by)),
				transform_in: TransformIn::Local,
				skip_rerender,
			};
			Some(message.into())
		};
		self.metadata().outermost_layers(layers).into_iter().filter_map(translation).collect()
	}

	/// Copies the layers with their content into the stack, each right above its original, and gives the copies.
	pub fn duplicate_layers(&mut self, layers: Vec<LayerNodeIdentifier>, responses: &mut VecDeque<Message>) -> Vec<LayerNodeIdentifier> {
		let metadata = self.metadata();
		let indices = metadata.indices_in_parents(&layers);
		let place_of = |layer: LayerNodeIdentifier| Some((layer, layer.parent(metadata)?, *indices.get(&layer)?));
		let mut places: Vec<_> = layers.into_iter().filter_map(place_of).collect();
		places.sort_by_key(|&(.., insert_index)| insert_index);

		// From the bottom up, so no copy shifts the place of one that goes in after it
		let mut copies = Vec::new();
		for (layer, parent, insert_index) in places.into_iter().rev() {
			let Some(copy) = self.duplicate_layer(layer, responses) else { continue };
			copies.push(copy);
			responses.add(NodeGraphMessage::MoveLayerToStack { layer: copy, parent, insert_index });
		}
		copies
	}

	/// Copies `layer` together with its full upstream node chain, queueing the new nodes with freshly minted IDs.
	/// Returns the new layer's identifier; the caller places it into the stack with a `MoveLayerToStack` response.
	fn duplicate_layer(&mut self, layer: LayerNodeIdentifier, responses: &mut VecDeque<Message>) -> Option<LayerNodeIdentifier> {
		let mut copy_ids = HashMap::new();
		copy_ids.insert(layer.to_node(), NodeId(0));
		self.network_interface
			.upstream_flow_back_from_nodes(vec![layer.to_node()], &[], FlowType::LayerChildrenUpstreamFlow)
			.enumerate()
			.for_each(|(index, node_id)| {
				copy_ids.insert(node_id, NodeId((index + 1) as u64));
			});

		let nodes = self.network_interface.copy_nodes(&copy_ids, &[]).collect::<Vec<(NodeId, NodeTemplate)>>();
		let new_ids: HashMap<_, _> = nodes.iter().map(|(id, _)| (*id, NodeId::new())).collect();

		let Some(&new_layer_id) = new_ids.get(&NodeId(0)) else {
			log::error!("Could not duplicate layer because its root node copy is missing");
			return None;
		};
		responses.add(NodeGraphMessage::AddNodes { nodes, new_ids });

		Some(LayerNodeIdentifier::new_unchecked(new_layer_id))
	}

	pub fn group_layers(
		responses: &mut VecDeque<Message>,
		insert_index: usize,
		parent: LayerNodeIdentifier,
		group_folder_type: GroupFolderType,
		network_interface: &mut NodeNetworkInterface,
	) -> NodeId {
		let folder_id = NodeId(generate_uuid());

		match group_folder_type {
			GroupFolderType::Layer => responses.add(GraphOperationMessage::NewCustomLayer {
				id: folder_id,
				nodes: Vec::new(),
				parent,
				insert_index,
			}),
			GroupFolderType::BooleanOperation(operation) => {
				// Get the ID of the one selected layer, if exactly one is selected
				let only_selected_layer = {
					let selected_nodes = network_interface.selected_nodes();
					let mut layers = selected_nodes.selected_layers(network_interface.document_metadata());

					match (layers.next(), layers.next()) {
						(Some(id), None) => Some(id),
						_ => None,
					}
				};

				// If there is a single selected layer, check if there is a boolean operation upstream from it
				let upstream_boolean_op = only_selected_layer.and_then(|selected_id| {
					network_interface.upstream_flow_back_from_nodes(vec![selected_id.to_node()], &[], FlowType::HorizontalFlow).find(|id| {
						network_interface
							.reference(id, &[])
							.is_some_and(|reference| reference == DefinitionIdentifier::ProtoNode(graphene_std::path_bool_nodes::boolean_operation::IDENTIFIER))
					})
				});

				// If there's already a boolean operation on the selected layer, update it with the new operation
				if let (Some(upstream_boolean_op), Some(only_selected_layer)) = (upstream_boolean_op, only_selected_layer) {
					network_interface.set_input(
						&InputConnector::node(upstream_boolean_op, graphene_std::path_bool_nodes::boolean_operation::OperationInput),
						NodeInput::value(TaggedValue::BooleanOperation(operation), false),
						&[],
					);

					responses.add(NodeGraphMessage::RunDocumentGraph);

					return only_selected_layer.to_node();
				}
				// Otherwise, create a new boolean operation node group
				else {
					responses.add(GraphOperationMessage::NewBooleanOperationLayer {
						id: folder_id,
						operation,
						parent,
						insert_index,
					});
				}
			}
			GroupFolderType::Blend | GroupFolderType::Morph => {
				let control_path_id = NodeId(generate_uuid());
				let all_layers_to_group = network_interface.shallowest_unique_layers_sorted(&[]);
				let blend_count = matches!(group_folder_type, GroupFolderType::Blend).then(|| all_layers_to_group.len() * BLEND_COUNT_PER_LAYER);

				responses.add(GraphOperationMessage::NewInterpolationLayer {
					id: folder_id,
					control_path_id,
					parent,
					insert_index,
					blend_count,
				});

				let new_group_folder = LayerNodeIdentifier::new_unchecked(folder_id);

				// Move selected layers into the group as children
				for layer_to_group in all_layers_to_group.into_iter().rev() {
					responses.add(NodeGraphMessage::MoveLayerToStack {
						layer: layer_to_group,
						parent: new_group_folder,
						insert_index: 0,
					});
				}

				// Connect the child stack to the control path layer as a co-parent
				responses.add(GraphOperationMessage::ConnectInterpolationControlPathToChildren {
					interpolation_layer_id: folder_id,
					control_path_id,
				});

				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![folder_id] });
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(DocumentMessage::DocumentStructureChanged);
				responses.add(NodeGraphMessage::SendGraph);

				// The control path layer (Blend Path / Morph Path) should start collapsed.
				let tree_path = {
					// Build tree path from root down to the control path layer, which is a sibling of the main layer under `parent`.
					let mut tree_path: Vec<NodeId> = parent
						.ancestors(network_interface.document_metadata())
						.take_while(|&ancestor| ancestor != LayerNodeIdentifier::ROOT_PARENT)
						.map(LayerNodeIdentifier::to_node)
						.collect();
					tree_path.reverse();
					tree_path.push(control_path_id);
					tree_path
				};
				responses.add(DocumentMessage::ToggleLayerExpansion { tree_path, recursive: false });

				return folder_id;
			}
		}

		let new_group_folder = LayerNodeIdentifier::new_unchecked(folder_id);
		// Move the new folder to the correct position
		responses.add(NodeGraphMessage::MoveLayerToStack {
			layer: new_group_folder,
			parent,
			insert_index,
		});
		responses.add(DocumentMessage::MoveSelectedLayersToGroup { parent: new_group_folder });

		folder_id
	}

	fn group_selected_layers(&mut self, group_folder_type: GroupFolderType, responses: &mut VecDeque<Message>) {
		responses.add(DocumentMessage::AddTransaction);

		let mut parent_per_selected_nodes: HashMap<LayerNodeIdentifier, Vec<NodeId>> = HashMap::new();
		let artboards = LayerNodeIdentifier::ROOT_PARENT
			.children(self.metadata())
			.filter(|x| self.network_interface.is_artboard(&x.to_node(), &self.selection_network_path))
			.collect::<Vec<_>>();
		let selected_nodes = self.network_interface.selected_nodes();

		// Non-artboard (infinite canvas) workflow
		if artboards.is_empty() {
			let Some(parent) = self.network_interface.deepest_common_ancestor(&selected_nodes, &self.selection_network_path, false) else {
				return;
			};
			let Some(selected_nodes) = &self.network_interface.selected_nodes_in_nested_network(&self.selection_network_path) else {
				return;
			};
			let insert_index = DocumentMessageHandler::get_calculated_insert_index(self.metadata(), selected_nodes, parent);

			DocumentMessageHandler::group_layers(responses, insert_index, parent, group_folder_type, &mut self.network_interface);
		}
		// Artboard workflow
		else {
			for artboard in artboards {
				let selected_descendants = artboard.descendants(self.metadata()).filter(|x| selected_nodes.selected_layers_contains(*x, self.metadata()));
				for selected_descendant in selected_descendants {
					parent_per_selected_nodes.entry(artboard).or_default().push(selected_descendant.to_node());
				}
			}

			let mut new_folders: Vec<NodeId> = Vec::new();

			for children in parent_per_selected_nodes.into_values() {
				let child_selected_nodes = SelectedNodes(children);
				let Some(parent) = self.network_interface.deepest_common_ancestor(&child_selected_nodes, &self.selection_network_path, false) else {
					continue;
				};
				let insert_index = DocumentMessageHandler::get_calculated_insert_index(self.metadata(), &child_selected_nodes, parent);

				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: child_selected_nodes.0 });

				new_folders.push(DocumentMessageHandler::group_layers(responses, insert_index, parent, group_folder_type, &mut self.network_interface));
			}

			responses.add(NodeGraphMessage::SelectedNodesSet { nodes: new_folders });
		}
	}

	/// For each selected layer, splits its fill and stroke into two stacked layers connected
	/// to a shared `Solidify Stroke` node via two `Item at Index` nodes (indices 0 and 1).
	/// Layers with only a stroke get just a `Solidify Stroke` added.
	/// Layers with only a fill, or neither, are left untouched.
	fn handle_expand_fill_stroke_on_selected_layers(&mut self, responses: &mut VecDeque<Message>) {
		let selected_layers: Vec<LayerNodeIdentifier> = self.network_interface.selected_nodes().selected_layers(self.metadata()).collect();
		if selected_layers.is_empty() {
			return;
		}

		let solidify_stroke_definition = document_node_definitions::resolve_proto_node_type(graphene_std::vector::solidify_stroke::IDENTIFIER).expect("Solidify Stroke node should exist");
		let item_at_index_definition = document_node_definitions::resolve_proto_node_type(graphene_std::graphic::item_at_index::IDENTIFIER).expect("Item at Index node should exist");

		let mut resulting_layers: Vec<NodeId> = Vec::new();

		for layer in selected_layers {
			if !self.network_interface.document_metadata().layer_vector_data.contains_key(&layer) {
				resulting_layers.push(layer.to_node());
				continue;
			}

			let appearance = self.network_interface.document_metadata().layer_appearance_attributes.get(&layer);

			let has_fill = appearance.is_some_and(|appearance| appearance.has_painted_cover(Cover::Fill));
			// A visible stroke needs both renderable geometry (nonzero weight) and paint that draws something
			let has_stroke = appearance.is_some_and(|appearance| {
				appearance.first_coverage_of(Cover::Stroke).is_some_and(|coverage| coverage.stroke_params().has_renderable_stroke())
					&& appearance.first_paint_of(Cover::Stroke).is_some_and(|paint| !paint.is_guaranteed_fully_transparent())
			});

			// No stroke means there's nothing to solidify. Fill-only layers are already in the desired form, so skip.
			if !has_stroke {
				resulting_layers.push(layer.to_node());
				continue;
			}

			let solidify_id = NodeId::new();
			self.network_interface.insert_node(solidify_id, solidify_stroke_definition.default_node_template(), &[]);
			self.network_interface.move_node_to_chain_start(&solidify_id, layer, &[], false);

			if has_fill && has_stroke {
				let (existing_index, new_index) = (0_i64, 1_i64);

				let existing_index_template = item_at_index_definition.node_template_input_override([None, Some(NodeInput::value(TaggedValue::Integer(existing_index), false))]);
				let existing_index_id = NodeId::new();
				self.network_interface.insert_node(existing_index_id, existing_index_template, &[]);
				self.network_interface.move_node_to_chain_start(&existing_index_id, layer, &[], false);

				let parent = layer.parent(self.metadata()).unwrap_or(LayerNodeIdentifier::ROOT_PARENT);
				let insert_index = parent.children(self.metadata()).position(|c| c == layer).unwrap_or(0);

				let new_layer_id = NodeId::new();
				let new_layer = ModifyInputsContext::new(&mut self.network_interface, responses).create_layer(new_layer_id);
				self.network_interface.move_layer_to_stack(new_layer, parent, insert_index, &[]);

				// Copy the original layer's stored name so the new layer shares it
				let original_name = self
					.network_interface
					.node_metadata(&layer.to_node(), &[])
					.map(|m| m.persistent_metadata.display_name.clone())
					.unwrap_or_default();
				if !original_name.is_empty() {
					self.network_interface.set_display_name(&new_layer_id, original_name, &[]);
				}

				let new_index_template = item_at_index_definition.node_template_input_override([None, Some(NodeInput::value(TaggedValue::Integer(new_index), false))]);
				let new_index_id = NodeId::new();
				self.network_interface.insert_node(new_index_id, new_index_template, &[]);
				self.network_interface.move_node_to_chain_start(&new_index_id, new_layer, &[], false);

				self.network_interface
					.create_wire(&OutputConnector::primary_output(solidify_id), &InputConnector::primary_input(new_index_id), &[]);

				resulting_layers.push(layer.to_node());
				resulting_layers.push(new_layer.to_node());
			} else {
				resulting_layers.push(layer.to_node());
			}
		}

		responses.add(NodeGraphMessage::SelectedNodesSet { nodes: resulting_layers });
		responses.add(NodeGraphMessage::RunDocumentGraph);
	}

	fn move_selected_layers_to(&mut self, parent: LayerNodeIdentifier, insert_index: usize, responses: &mut VecDeque<Message>) {
		if !self.selection_network_path.is_empty() {
			log::error!("Moving selected layers is only supported for the Document Network");
			return;
		}

		// Disallow trying to insert into self.
		if self
			.network_interface
			.selected_nodes()
			.selected_layers(self.metadata())
			.any(|layer| parent.ancestors(self.metadata()).any(|ancestor| ancestor == layer))
		{
			return;
		}
		// Artboards can only have `ROOT_PARENT` as the parent.
		let any_artboards = self
			.network_interface
			.selected_nodes()
			.selected_layers(self.metadata())
			.any(|layer| self.network_interface.is_artboard(&layer.to_node(), &self.selection_network_path));
		if any_artboards && parent != LayerNodeIdentifier::ROOT_PARENT {
			return;
		}

		// Non-artboards cannot be put at the top level if artboards also exist there
		let selected_any_non_artboards = self
			.network_interface
			.selected_nodes()
			.selected_layers(self.metadata())
			.any(|layer| !self.network_interface.is_artboard(&layer.to_node(), &self.selection_network_path));

		let top_level_artboards = LayerNodeIdentifier::ROOT_PARENT
			.children(self.metadata())
			.any(|layer| self.network_interface.is_artboard(&layer.to_node(), &self.selection_network_path));

		if selected_any_non_artboards && parent == LayerNodeIdentifier::ROOT_PARENT && top_level_artboards {
			return;
		}

		let layers_to_move = self.network_interface.shallowest_unique_layers_sorted(&self.selection_network_path);
		// Offset the index for layers to move that are below another layer to move. For example when moving 1 and 2 between 3 and 4, 2 should be inserted at the same index as 1 since 1 is moved first.
		let layers_to_move_with_insert_offset = layers_to_move
			.iter()
			.map(|layer| {
				if layer.parent(self.metadata()) != Some(parent) {
					return (*layer, 0);
				}

				let upstream_selected_siblings = layer
					.downstream_siblings(self.network_interface.document_metadata())
					.filter(|sibling| {
						sibling != layer
							&& layers_to_move.iter().any(|layer| {
								layer == sibling
									&& layer
										.parent(self.metadata())
										.is_some_and(|parent| parent.children(self.metadata()).position(|child| child == *layer) < Some(insert_index))
							})
					})
					.count();
				(*layer, upstream_selected_siblings)
			})
			.collect::<Vec<_>>();

		responses.add(DocumentMessage::AddTransaction);

		for (layer_index, (layer_to_move, insert_offset)) in layers_to_move_with_insert_offset.into_iter().enumerate() {
			responses.add(NodeGraphMessage::MoveLayerToStack {
				layer: layer_to_move,
				parent,
				insert_index: insert_index + layer_index - insert_offset,
			});

			if layer_to_move.parent(self.metadata()) != Some(parent) {
				// TODO: Fix this so it works when dragging a layer into a group parent which has a Transform node, which used to work before #2689 caused this regression by removing the empty `List<Vector>` item.
				// TODO: See #2688 for this issue.
				let layer_local_transform = self.network_interface.document_metadata().transform_to_viewport(layer_to_move);
				let undo_transform = self.network_interface.document_metadata().transform_to_viewport(parent).inverse();
				let transform = undo_transform * layer_local_transform;

				responses.add(GraphOperationMessage::TransformSet {
					layer: layer_to_move,
					transform,
					transform_in: TransformIn::Local,
					skip_rerender: false,
				});
			}
		}

		responses.add(NodeGraphMessage::RunDocumentGraph);
		responses.add(NodeGraphMessage::SendGraph);
	}

	fn nudge_selected_layers(&mut self, delta_x: f64, delta_y: f64, resize: bool, resize_opposite: bool, responses: &mut VecDeque<Message>) {
		let layers = self.network_interface.shallowest_movable_layers();

		if resize {
			// Combine only finite bounds (a non-finite box would poison the scale), bailing before opening a transaction if none remain
			let Some([min, max]) = layers
				.iter()
				.filter_map(|&layer| self.metadata().bounding_box_document(layer))
				.filter(|[min, max]| min.is_finite() && max.is_finite())
				.reduce(Quad::combine_bounds)
			else {
				return;
			};

			let resized = nudge_resize_bounds(min, max, DVec2::new(delta_x, delta_y), self.document_ptz.tilt(), resize_opposite);

			// Express the document-space scale in viewport space so it composes with each layer like the rest of the transform pipeline
			let document_to_viewport = self.metadata().document_to_viewport;
			let transform = document_to_viewport * resized.transform * document_to_viewport.inverse();

			responses.add(DocumentMessage::AddTransaction);

			for layer in layers {
				responses.add(GraphOperationMessage::TransformChange {
					layer,
					transform,
					transform_in: TransformIn::Viewport,
					skip_rerender: false,
				});
			}

			return;
		}

		// The selection's combined bounds lead a nudge onto the grid
		let bounds = layers
			.iter()
			.filter_map(|&layer| self.metadata().bounding_box_document(layer))
			.filter(|[min, max]| min.is_finite() && max.is_finite())
			.reduce(Quad::combine_bounds);
		let corners = bounds.into_iter().flat_map(|bounds| Quad::from_box(bounds).0);

		let offset = nudge_translation(self, DVec2::new(delta_x, delta_y), corners);
		let translations = self.translations(&layers, offset, false);
		if translations.is_empty() {
			return;
		}
		responses.add(DocumentMessage::AddTransaction);
		responses.add(ToolMessage::MovePivotWithLayers { offset });
		responses.extend(translations);
	}

	/// The snapping options popover, in two columns: a heading for each group, then its checkboxes, and last the angle step.
	fn snapping_options(&self) -> Vec<LayoutGroup> {
		// The accessors for the checkboxes hand out mutable references, so they read from a copy
		let mut snapping_state = self.snapping_state.clone();
		let mut checkbox_row = |&(name, closure, description): &SnappingOptionRow| {
			let checkbox_id = CheckboxId::new();
			vec![
				CheckboxInput::new(*closure(&mut snapping_state))
					.on_update(move |input: &CheckboxInput| {
						DocumentMessage::SetSnapping {
							closure: Some(closure),
							snapping_state: input.checked,
						}
						.into()
					})
					.tooltip_label(name)
					.tooltip_description(description)
					.for_label(checkbox_id)
					.widget_instance(),
				TextLabel::new(name).tooltip_label(name).tooltip_description(description).for_checkbox(checkbox_id).widget_instance(),
			]
		};

		let mut sections: Vec<Vec<Vec<WidgetInstance>>> = SNAPPING_OPTION_GROUPS
			.iter()
			.map(|(heading, options)| {
				let heading = vec![TextLabel::new(*heading).bold(true).widget_instance()];
				std::iter::once(heading).chain(options.iter().map(&mut checkbox_row)).collect()
			})
			.collect();

		let guide_color = SRGBA8::from_hex_str(&self.guides.settings.color).unwrap_or(SRGBA8::BLACK);
		let guide_color_description = "The color of guide lines and their marks on the rulers. Each is drawn faded until hovered or dragged.";
		sections.push(vec![
			vec![TextLabel::new("Guides").bold(true).widget_instance()],
			checkbox_row(&GUIDE_SNAPPING_OPTION),
			vec![
				TextLabel::new("Color").tooltip_label("Guide Color").tooltip_description(guide_color_description).widget_instance(),
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
				ColorInput::new(FillChoice::Solid(guide_color))
					.tooltip_label("Guide Color")
					.tooltip_description(guide_color_description)
					.allow_none(false)
					.on_update(|input: &ColorInput| input.value.as_solid().map_or(Message::NoOp, |color| GuideMessage::SetColor { color: color.to_css_hex() }.into()))
					.widget_instance(),
			],
		]);

		let angle_step_description = "Constrained lines, handles, and turns keep to multiples of this angle.";
		let angles_heading = vec![TextLabel::new("Angles").bold(true).widget_instance()];
		sections.push(vec![
			angles_heading,
			vec![
				TextLabel::new("Angle Step").tooltip_label("Angle Step").tooltip_description(angle_step_description).widget_instance(),
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
				NumberInput::new(Some(self.snapping_state.angle_step))
					.unit("°")
					.min(ANGLE_STEP_MIN)
					.max(ANGLE_STEP_MAX)
					.tooltip_label("Angle Step")
					.tooltip_description(angle_step_description)
					.on_update(|input: &NumberInput| input.value.map_or(Message::NoOp, |degrees| DocumentMessage::SetSnappingAngleStep { degrees }.into()))
					.widget_instance(),
			],
		]);

		// Even sections go on the left and odd ones on the right, side by side in pairs
		let rows = sections.chunks(2).flat_map(|pair| side_by_side(&pair[0], pair.get(1).map(Vec::as_slice).unwrap_or_default())).collect();

		vec![LayoutGroup::table_of_cells(rows, true)]
	}

	/// The overlays options popover, with the Select tool's choices beside the general and Pen and Path tools' ones.
	fn overlays_options(&self) -> Vec<LayoutGroup> {
		let settings = &self.overlays_visibility_settings;

		// Without a description, a tooltip would only repeat the label beside the checkbox
		let checkbox = |name: &str, overlays_type: OverlaysType, checked: bool, disabled: bool, description: &str| {
			let checkbox_id = CheckboxId::new();
			let tooltip_label = if description.is_empty() { "" } else { name };
			vec![
				CheckboxInput::new(checked)
					.disabled(disabled)
					.on_update(move |optional_input: &CheckboxInput| {
						DocumentMessage::SetOverlaysVisibility {
							visible: optional_input.checked,
							overlays_type: Some(overlays_type.clone()),
						}
						.into()
					})
					.tooltip_label(tooltip_label)
					.tooltip_description(description)
					.for_label(checkbox_id)
					.widget_instance(),
				TextLabel::new(name)
					.disabled(disabled)
					.tooltip_label(tooltip_label)
					.tooltip_description(description)
					.for_checkbox(checkbox_id)
					.widget_instance(),
			]
		};

		let path_ends_description = "
			Marks where each path starts and ends, and where its path flows join.\n\
			\n\
			Chevron: the start, pointing the way the path sets out.\n\
			Bar: the end, just before its last anchor. On a closed path, this is where it arrives back at its start.\n\
			Thick tick: an anchor where the path passes from one path flow into the next.
		"
		.trim();

		let mut left = vec![
			vec![TextLabel::new("General").widget_instance()],
			checkbox("Artboard Name", OverlaysType::ArtboardName, settings.artboard_name, false, ""),
			checkbox(
				"G/R/S Measurement",
				OverlaysType::TransformMeasurement,
				settings.transform_measurement,
				false,
				"Shows the distance, angle, or scale factor while grabbing, rotating, or scaling with the G, R, or S keys.",
			),
			vec![TextLabel::new("Pen & Path Tools").widget_instance()],
			checkbox("Path", OverlaysType::Path, settings.path, false, ""),
			checkbox("Path Ends", OverlaysType::PathEnds, settings.path_ends, !settings.anchors, path_ends_description),
			checkbox(
				"Anchors",
				OverlaysType::Anchors,
				settings.anchors,
				false,
				"Shows the anchor points of paths. Turning this off also hides the overlays that depend on it, from Path Ends to Curvature Comb.",
			),
			checkbox("Handles", OverlaysType::Handles, settings.handles, !settings.anchors, ""),
			checkbox(
				"Point Index",
				OverlaysType::PointIndex,
				settings.point_index,
				!settings.anchors,
				"Labels each anchor and drawn handle with its index in the layer's list of points.",
			),
			checkbox(
				"Path Index",
				OverlaysType::PathIndex,
				settings.path_index,
				!settings.anchors,
				"Labels the start of each path with its index, matching the order Separate Paths splits them into.",
			),
			checkbox(
				"Path Direction",
				OverlaysType::PathDirection,
				settings.path_direction,
				!settings.anchors,
				"Draws arrows along each path in the direction it runs. Their barbs sit on the right side of travel, showing the winding direction.",
			),
			checkbox(
				"Curvature Comb",
				OverlaysType::CurvatureComb,
				settings.curvature_comb,
				!settings.anchors,
				"Draws teeth out from each curve, longer where it bends more tightly, with their tips joined. A break in the comb marks an anchor where the curvature jumps.",
			),
		];
		if settings.curvature_comb {
			left.push(indented_ratio_slider(
				settings.curvature_comb_scale,
				[CURVATURE_COMB_MIN_SCALE, CURVATURE_COMB_MAX_SCALE],
				CURVATURE_COMB_DEFAULT_SCALE,
				!settings.anchors,
				|scale| DocumentMessage::SetCurvatureCombScale { scale }.into(),
			));
		}

		let right = [
			vec![TextLabel::new("Select Tool").widget_instance()],
			checkbox(
				"Quick Measurement",
				OverlaysType::QuickMeasurement,
				settings.quick_measurement,
				false,
				"Measures the distances between the selection and the layer under the pointer while Alt is held.",
			),
			checkbox("Transform Cage", OverlaysType::TransformCage, settings.transform_cage, false, ""),
			checkbox(
				"Hover Outline",
				OverlaysType::HoverOutline,
				settings.hover_outline,
				false,
				"Outlines the unselected layer under the pointer that a click would select.",
			),
			checkbox("Selection Outline", OverlaysType::SelectionOutline, settings.selection_outline, false, ""),
			checkbox(
				"Layer Origin",
				OverlaysType::LayerOrigin,
				settings.layer_origin,
				false,
				"Marks the origin of each selected layer with a pin, which the Select tool can drag to move the selection.",
			),
		];

		vec![
			LayoutGroup::row(vec![TextLabel::new("Overlays").bold(true).widget_instance()]),
			LayoutGroup::table_of_cells(side_by_side(&left, &right), true),
		]
	}

	pub fn update_document_widgets(&self, responses: &mut VecDeque<Message>, animation_is_playing: bool, time: Duration) {
		let mut widgets = vec![
			IconButton::new("PlaybackToStart", 24)
				.tooltip_label("Restart Animation")
				.tooltip_description("Rewinds to the start. Playback carries on from there if already running.")
				.tooltip_shortcut(action_shortcut!(AnimationMessageDiscriminant::RestartAnimation))
				.on_update(|_| AnimationMessage::RestartAnimation.into())
				.disabled(time == Duration::ZERO)
				.widget_instance(),
			IconButton::new(if animation_is_playing { "PlaybackPause" } else { "PlaybackPlay" }, 24)
				.tooltip_label(if animation_is_playing { "Pause Animation" } else { "Play Animation" })
				.tooltip_description(if animation_is_playing {
					"Freezes the animation at the current moment."
				} else {
					"Runs time forward so animated parts of the artwork move."
				})
				.tooltip_shortcut(action_shortcut!(AnimationMessageDiscriminant::ToggleLivePreview))
				.on_update(|_| AnimationMessage::ToggleLivePreview.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			CheckboxInput::new(self.overlays_visibility_settings.all)
				.icon("Overlays")
				.tooltip_label("Overlays")
				.tooltip_description("Shows the visual aids drawn over the canvas, like selection outlines, handles, measurements, and guides.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleOverlaysVisibility))
				.on_update(|optional_input: &CheckboxInput| {
					DocumentMessage::SetOverlaysVisibility {
						visible: optional_input.checked,
						overlays_type: None,
					}
					.into()
				})
				.widget_instance(),
			PopoverButton::new().popover_layout(Layout(self.overlays_options())).tooltip_label("Overlay Options").widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			CheckboxInput::new(self.snapping_state.snapping_enabled)
				.icon("Snapping")
				.tooltip_label("Snapping")
				.tooltip_description("Lets tools align what you draw or drag to nearby points, edges, and other geometry.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSnapping))
				.on_update(move |optional_input: &CheckboxInput| {
					DocumentMessage::SetSnapping {
						closure: Some(|snapping_state| &mut snapping_state.snapping_enabled),
						snapping_state: optional_input.checked,
					}
					.into()
				})
				.widget_instance(),
			PopoverButton::new().popover_layout(Layout(self.snapping_options())).tooltip_label("Snapping Options").widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			CheckboxInput::new(self.snapping_state.grid_visible)
				.icon("Grid")
				.tooltip_label("Grid")
				.tooltip_description("Shows a grid over the canvas. Snapping to it is toggled separately in the snapping options.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleGridVisibility))
				.on_update(|optional_input: &CheckboxInput| DocumentMessage::GridVisibility { visible: optional_input.checked }.into())
				.widget_instance(),
			PopoverButton::new()
				.popover_layout(Layout(overlay_options(&self.snapping_state)))
				.popover_min_width(Some(320))
				.tooltip_label("Grid Options")
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			{
				let entries = vec![
					RadioEntryData::new("Normal")
						.icon("RenderModeNormal")
						.tooltip_label("Render Mode: Normal")
						.tooltip_description("Renders the artwork as it normally appears, sharp at any zoom level.")
						.on_update(|_| DocumentMessage::SetRenderMode { render_mode: RenderMode::Normal }.into()),
					RadioEntryData::new("Outline")
						.icon("RenderModeOutline")
						.tooltip_label("Render Mode: Outline")
						.tooltip_description("Draws only the outlines of shapes, without their fills or strokes.")
						.on_update(|_| DocumentMessage::SetRenderMode { render_mode: RenderMode::Outline }.into()),
					RadioEntryData::new("PixelPreview")
						.icon("RenderModePixels")
						.tooltip_label("Render Mode: Pixel Preview")
						.tooltip_description("Renders at one pixel per document unit, so zooming in past 100% shows the individual pixels of an export at a scale factor of 1.")
						.on_update(|_| {
							DocumentMessage::SetRenderMode {
								render_mode: RenderMode::PixelPreview,
							}
							.into()
						}),
					RadioEntryData::new("SvgPreview")
						.icon("RenderModeSvg")
						.tooltip_label("Render Mode: SVG Preview")
						.tooltip_description("Renders a live preview of how the artwork would look when exported as an SVG file.")
						.on_update(|_| DocumentMessage::SetRenderMode { render_mode: RenderMode::SvgPreview }.into()),
				];
				RadioInput::new(entries).selected_index(Some(self.render_mode as u32)).narrow(true).widget_instance()
			},
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		];

		// Layers only exist in the document network, so a selection inside a subgraph has none to frame
		let has_selection = self.selection_network_path().is_empty() && self.network_interface.selected_nodes().selected_visible_layers(&self.network_interface).next().is_some();
		widgets.extend(navigation_controls(&self.document_ptz, &self.navigation_handler, false, has_selection));

		widgets.extend([
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextButton::new("Node Graph")
				.icon(if self.graph_view_overlay_open { "GraphViewOpen" } else { "GraphViewClosed" })
				.hover_icon(if self.graph_view_overlay_open { "GraphViewClosed" } else { "GraphViewOpen" })
				.tooltip_label(if self.graph_view_overlay_open { "Hide Node Graph" } else { "Show Node Graph" })
				.tooltip_description(if self.graph_view_overlay_open {
					"Returns to the canvas."
				} else {
					"Displays the full recipe the artwork is built from, a more technical view of what the Layers panel shows that reveals the shared relationships between layers and operations."
				})
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::GraphViewOverlayToggle))
				.on_update(move |_| DocumentMessage::GraphViewOverlayToggle.into())
				.widget_instance(),
		]);

		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(widgets)]),
			layout_target: LayoutTarget::DocumentBar,
		});
		responses.add(NodeGraphMessage::RunDocumentGraph);
	}

	/// The selected layers that have a layer beneath them to clip to and a chain able to host the clipping node.
	fn selected_clippable_layers(&self) -> Vec<LayerNodeIdentifier> {
		let metadata = self.metadata();
		self.network_interface
			.selected_nodes()
			.selected_layers_except_artboards(&self.network_interface)
			.filter(|layer| layer.can_be_clipped(metadata) && self.network_interface.layer_hosts_blending_nodes(&layer.to_node(), &[]))
			.collect()
	}

	/// Whether every clippable selected layer is already clipped, or `None` if none of the selected layers can be clipped.
	pub fn selected_layers_all_clipped(&self) -> Option<bool> {
		let clippable_layers = self.selected_clippable_layers();
		if clippable_layers.is_empty() {
			return None;
		}

		Some(clippable_layers.into_iter().all(|layer| get_clip_mode(layer, &self.network_interface).unwrap_or(false)))
	}

	pub fn update_layers_panel_control_bar_widgets(&self, layers_panel_open: bool, responses: &mut VecDeque<Message>) {
		if !layers_panel_open {
			return;
		}

		// Get an iterator over the selected layers (excluding artboards which don't have an opacity or blend mode).
		let selected_nodes = self.network_interface.selected_nodes();
		let selected_layers_except_artboards = selected_nodes.selected_layers_except_artboards(&self.network_interface);

		// A layer whose chain cannot carry blending nodes has nowhere to put the value, so it disqualifies the whole selection
		let all_layers_support_blending = selected_nodes
			.selected_layers_except_artboards(&self.network_interface)
			.all(|layer| self.network_interface.layer_hosts_blending_nodes(&layer.to_node(), &[]));

		let multiple_selected = selected_nodes.selected_layers_except_artboards(&self.network_interface).nth(1).is_some();

		// Look up the current opacity and blend mode of the selected layers (if any), and split the iterator into the first tuple and the rest.
		let mut blending_options = selected_layers_except_artboards.map(|layer| {
			(
				get_opacity(layer, &self.network_interface).unwrap_or(100.),
				get_fill(layer, &self.network_interface).unwrap_or(100.),
				get_blend_mode(layer, &self.network_interface).unwrap_or_default(),
			)
		});
		let first_blending_options = blending_options.next();
		let result_blending_options = blending_options;

		// If there are no selected layers, or any of them cannot host the nodes, disable the opacity and blend mode widgets.
		let disabled = first_blending_options.is_none() || !all_layers_support_blending;

		// Amongst the selected layers, check if the opacities and blend modes are identical across all layers.
		// The result is setting `option` and `blend_mode` to Some value if all their values are identical, or None if they are not.
		// If identical, we display the value in the widget. If not, we display a dash indicating dissimilarity.
		let (opacity, fill, blend_mode) = first_blending_options
			.map(|(first_opacity, first_fill, first_blend_mode)| {
				let mut opacity_identical = true;
				let mut fill_identical = true;
				let mut blend_mode_identical = true;

				for (opacity, fill, blend_mode) in result_blending_options {
					if (opacity - first_opacity).abs() > (f64::EPSILON * 100.) {
						opacity_identical = false;
					}
					if (fill - first_fill).abs() > (f64::EPSILON * 100.) {
						fill_identical = false;
					}
					if blend_mode != first_blend_mode {
						blend_mode_identical = false;
					}
				}

				(
					opacity_identical.then_some(first_opacity),
					fill_identical.then_some(first_fill),
					blend_mode_identical.then_some(first_blend_mode),
				)
			})
			.unwrap_or((None, None, None));

		let clip_mode_state = self.selected_layers_all_clipped();
		let all_clipped = clip_mode_state == Some(true);
		let multiple_clippable = self.selected_clippable_layers().len() > 1;

		let blend_mode_menu_entries = BlendMode::list()
			.iter()
			.map(|modes| {
				modes
					.iter()
					.map(|&blend_mode| {
						MenuListEntry::new(format!("{blend_mode:?}"))
							.label(blend_mode.to_string())
							.on_update(move |_| DocumentMessage::SetBlendModeForSelectedLayers { blend_mode }.into())
							.on_commit(|_| DocumentMessage::AddTransaction.into())
					})
					.collect()
			})
			.collect();

		let widgets = vec![
			DropdownInput::new(blend_mode_menu_entries)
				.selected_index(blend_mode.and_then(|blend_mode| blend_mode.index_in_list()).map(|index| index as u32))
				.disabled(disabled)
				.draw_icon(false)
				.sizing(WidgetSizing::default().grow(false))
				.tooltip_label("Blend Mode")
				.tooltip_description(if multiple_selected {
					"How the selected layers' colors combine with the content beneath them."
				} else {
					"How the selected layer's colors combine with the content beneath it."
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			NumberInput::new(opacity)
				.label("Opacity")
				.unit("%")
				.display_decimal_places(0)
				.disabled(disabled)
				.min(0.)
				.max(100.)
				.range_min(Some(0.))
				.range_max(Some(100.))
				.mode_range()
				.on_update(|number_input: &NumberInput| {
					if let Some(value) = number_input.value {
						DocumentMessage::SetOpacityForSelectedLayers { opacity: value / 100. }.into()
					} else {
						Message::NoOp
					}
				})
				.on_commit(|_| DocumentMessage::AddTransaction.into())
				.sizing(WidgetSizing::default().max_width(100))
				.tooltip_label("Opacity")
				.tooltip_description(if multiple_selected {
					"How opaque the selected layers are, together with any content clipped to them."
				} else {
					"How opaque the selected layer is, together with any content clipped to it."
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			NumberInput::new(fill)
				.label("Fill")
				.unit("%")
				.display_decimal_places(0)
				.disabled(disabled)
				.min(0.)
				.max(100.)
				.range_min(Some(0.))
				.range_max(Some(100.))
				.mode_range()
				.on_update(|number_input: &NumberInput| {
					if let Some(value) = number_input.value {
						DocumentMessage::SetFillForSelectedLayers { fill: value / 100. }.into()
					} else {
						Message::NoOp
					}
				})
				.on_commit(|_| DocumentMessage::AddTransaction.into())
				.sizing(WidgetSizing::default().max_width(100))
				.tooltip_label("Fill Opacity")
				.tooltip_description(if multiple_selected {
					"How opaque the selected layers' own content is, leaving any content clipped to them unaffected."
				} else {
					"How opaque the selected layer's own content is, leaving any content clipped to it unaffected."
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			IconButton::new(if all_clipped { "Remove" } else { "Clipped" }, 24)
				.tooltip_label(if all_clipped { "Release Clipping Mask" } else { "Make Clipping Mask" })
				.tooltip_description(match (all_clipped, multiple_clippable) {
					(true, false) => "Stop the selected layer from being clipped to the layer beneath it, showing its full content again.",
					(true, true) => "Stop the selected layers from being clipped to the layer beneath them, showing their full content again.",
					(false, false) => {
						"Clip the selected layer to the layer beneath it, so it is only visible where it overlaps that layer's content. For example, this can confine a texture to the inside of a shape while both layers stay separately editable."
					}
					(false, true) => {
						"Clip the selected layers to the layer beneath them, so they are only visible where they overlap that layer's content. For example, this can confine a texture to the inside of a shape while each layer stays separately editable."
					}
				})
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSelectedClipMode))
				.on_update(|_| DocumentMessage::ToggleSelectedClipMode.into())
				.disabled(clip_mode_state.is_none())
				.widget_instance(),
		];
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(widgets)]),
			layout_target: LayoutTarget::LayersPanelControlLeftBar,
		});
	}

	pub fn update_layers_panel_bottom_bar_widgets(&mut self, layers_panel_open: bool, responses: &mut VecDeque<Message>) {
		if !layers_panel_open {
			return;
		}

		let selected_nodes = self.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(self.metadata());
		let selected_layer = selected_layers.next();
		let has_selection = selected_layer.is_some();
		let has_multiple_selection = selected_layers.next().is_some();
		for _ in selected_layers {}

		// Visibility applies to every selected node, layer or not, while locking applies to layers
		let selection_all_visible = selected_nodes.selected_nodes().all(|node_id| self.network_interface.is_visible(node_id, &[]));
		let selection_all_locked = selected_nodes.selected_layers(self.metadata()).all(|layer| self.network_interface.is_locked(&layer.to_node(), &[]));

		let widgets = vec![
			IconButton::new(if selection_all_visible { "EyeVisible" } else { "EyeHidden" }, 24)
				.hover_icon(if selection_all_visible { "EyeHide" } else { "EyeShow" })
				.tooltip_label(if selection_all_visible { "Hide Selected" } else { "Show Selected" })
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSelectedVisibility))
				.on_update(|_| DocumentMessage::ToggleSelectedVisibility.into())
				.disabled(!selected_nodes.has_selected_nodes())
				.widget_instance(),
			IconButton::new(if selection_all_locked { "PadlockLocked" } else { "PadlockUnlocked" }, 24)
				.hover_icon(if selection_all_locked { "PadlockUnlocked" } else { "PadlockLocked" })
				.tooltip_label(if selection_all_locked { "Unlock Selected" } else { "Lock Selected" })
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSelectedLocked))
				.on_update(|_| NodeGraphMessage::ToggleSelectedLocked.into())
				.disabled(!has_selection)
				.widget_instance(),
		];
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(widgets)]),
			layout_target: LayoutTarget::LayersPanelBottomLeftBar,
		});

		let widgets = vec![
			// The node catalog opens as a context menu at the button, built only once it's clicked
			PopoverButton::new()
				.icon("Node")
				.menu_direction(Some(MenuDirection::Top))
				.tooltip_label("Add Operation")
				.tooltip_description("Add an operation to the end of this layer's chain of nodes.")
				.disabled(!has_selection || has_multiple_selection)
				.on_update(move |_| {
					let sections = context_menus::node_catalog_menu(move |node_type| {
						if let Some(layer) = selected_layer {
							NodeGraphMessage::CreateNodeInLayerWithTransaction {
								node_type: node_type.clone(),
								layer: LayerNodeIdentifier::new_unchecked(layer.to_node()),
							}
							.into()
						} else {
							Message::NoOp
						}
					});
					ContextMenuMessage::Show {
						sections,
						search: Some(String::new()),
						on_close: None,
					}
					.into()
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			IconButton::new("Folder", 24)
				.tooltip_label("Group Selected")
				.tooltip_description("Puts the selected layers into a new group. Layers can also be dragged onto this button to group them.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::GroupSelectedLayers))
				.on_update(|_| {
					let group_folder_type = GroupFolderType::Layer;
					DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
				})
				.on_drag_drop(|_| {
					let group_folder_type = GroupFolderType::Layer;
					DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
				})
				.drag_drop_kinds(DragDropKinds::Layers)
				.disabled(!has_selection)
				.widget_instance(),
			IconButton::new("NewLayer", 24)
				.tooltip_label("New Layer")
				.tooltip_description("Creates an empty layer. Layers or nodes can also be dragged onto this button to duplicate them.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::CreateEmptyFolder))
				.on_update(|_| DocumentMessage::CreateEmptyFolder.into())
				.on_drag_drop(|_| DocumentMessage::DuplicateSelectedLayers.into())
				.drag_drop_kinds(DragDropKinds::LayersAndChainNodes)
				.disabled(!has_selection && selected_nodes.has_selected_nodes())
				.widget_instance(),
			IconButton::new("Trash", 24)
				.tooltip_label("Delete Selected")
				.tooltip_description("Layers or nodes can also be dragged onto this button to delete them.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::DeleteSelectedLayers))
				.on_update(|_| DocumentMessage::DeleteSelectedLayers.into())
				.on_drag_drop(|_| DocumentMessage::DeleteSelectedLayers.into())
				.drag_drop_kinds(DragDropKinds::LayersAndChainNodes)
				.disabled(!selected_nodes.has_selected_nodes())
				.widget_instance(),
		];
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(widgets)]),
			layout_target: LayoutTarget::LayersPanelBottomRightBar,
		});
	}

	pub fn selected_layers_reverse(&mut self, responses: &mut VecDeque<Message>) {
		let selected_layers = self.network_interface.selected_nodes();
		let metadata = self.metadata();
		let selected_layer_set = selected_layers.selected_layers(metadata).collect::<HashSet<_>>();

		// Ignore those with selected ancestors
		let mut top_level_layers = Vec::new();
		for &layer in &selected_layer_set {
			let mut is_top_level = true;
			let mut current_layer = layer;

			while let Some(parent) = current_layer.parent(metadata) {
				if selected_layer_set.contains(&parent) {
					is_top_level = false;
					break;
				}
				current_layer = parent;
			}

			if is_top_level {
				top_level_layers.push(layer);
			}
		}

		// Group selected layers by their parent
		let mut grouped_layers: HashMap<LayerNodeIdentifier, Vec<(usize, LayerNodeIdentifier)>> = HashMap::new();
		for &layer in &top_level_layers {
			if let Some(parent) = layer.parent(metadata) {
				let index = parent.children(metadata).position(|child| child == layer).unwrap_or(usize::MAX);

				grouped_layers.entry(parent).or_default().push((index, layer));
			}
		}

		let mut modified = false;

		// Process each group separately
		for (parent, mut layers) in grouped_layers {
			// Retrieve all children under the parent
			let all_children = parent.children(metadata).collect::<Vec<_>>();

			// Separate unselected layers with their original indices
			let unselected_layers = all_children
				.iter()
				.enumerate()
				.filter_map(|(index, &layer)| if !selected_layer_set.contains(&layer) { Some((index, layer)) } else { None })
				.collect::<Vec<_>>();

			layers.sort_by_key(|(index, _)| *index);

			let reversed_layers = layers.iter().rev().map(|(_, layer)| *layer).collect::<Vec<_>>();
			let selected_positions = layers.iter().map(|(index, _)| *index).collect::<Vec<_>>();
			let selected_iter = reversed_layers.into_iter();
			let mut merged_layers = vec![None; all_children.len()];

			for (&original_index, new_layer) in selected_positions.iter().zip(selected_iter) {
				merged_layers[original_index] = Some(new_layer);
			}

			// Place unselected layers at their original positions
			for (index, layer) in unselected_layers {
				if merged_layers[index].is_none() {
					merged_layers[index] = Some(layer);
				}
			}

			let final_layers = merged_layers.into_iter().flatten().collect::<Vec<_>>();
			if final_layers.is_empty() {
				continue;
			}

			if !modified {
				responses.add(DocumentMessage::AddTransaction);
			}

			for (index, layer) in final_layers.iter().enumerate() {
				responses.add(NodeGraphMessage::MoveLayerToStack {
					layer: *layer,
					parent,
					insert_index: index,
				});
			}

			modified = true;
		}

		if modified {
			responses.add(NodeGraphMessage::RunDocumentGraph);
			responses.add(NodeGraphMessage::SendGraph);
		}
	}

	pub fn selected_layers_reorder(&mut self, relative_index_offset: isize, responses: &mut VecDeque<Message>) {
		let selected_nodes = self.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(self.metadata());

		let first_or_last_selected_layer = match relative_index_offset.signum() {
			-1 => selected_layers.next(),
			1 => selected_layers.last(),
			_ => panic!("selected_layers_reorder() must be given a nonzero value"),
		};

		let Some(pivot_layer) = first_or_last_selected_layer else {
			return;
		};
		let parent = pivot_layer.parent(self.metadata()).unwrap_or(LayerNodeIdentifier::ROOT_PARENT);

		let sibling_layer_paths: Vec<_> = parent.children(self.metadata()).collect();
		let Some(pivot_index) = sibling_layer_paths.iter().position(|path| *path == pivot_layer) else {
			return;
		};

		let insert_index = pivot_index.saturating_add_signed(relative_index_offset).min(sibling_layer_paths.len() - 1);

		let Some(&neighbor) = sibling_layer_paths.get(insert_index) else {
			return;
		};
		let Some(neighbor_index) = sibling_layer_paths.iter().position(|path| *path == neighbor) else {
			return;
		};

		// If moving down, insert below this layer. If moving up, insert above this layer.
		let insert_index = if relative_index_offset < 0 { neighbor_index } else { neighbor_index + 1 };
		responses.add(DocumentMessage::MoveSelectedLayersTo { parent, insert_index });
	}

	pub fn graph_view_overlay_open(&self) -> bool {
		self.graph_view_overlay_open
	}

	pub fn garbage_collect_resources(&mut self) {
		let used_resources = self.used_resources();
		if self.resources.collect_garbage(&used_resources) {
			self.auto_saved_contents = None;
		}
	}

	pub fn resource_gc_roots(&self) -> HashSet<ResourceHash> {
		self.history.resource_gc_roots()
	}

	/// The resources the current network references.
	pub fn used_resources(&self) -> Box<[ResourceId]> {
		let mut resources = HashSet::new();
		self.network_interface.collect_used_resources(&mut resources);
		resources.into_iter().collect::<Vec<_>>().into_boxed_slice()
	}
}

/// Create a network interface with a single export
fn default_document_network_interface() -> NodeNetworkInterface {
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.add_export(TaggedValue::TypeDefault(list!(graphene_std::Artboard)), -1, "", &[]);
	network_interface
}

/// Pairs two columns of table cells into rows, padding the shorter column and leading each right cell with a gap.
fn side_by_side(left: &[Vec<WidgetInstance>], right: &[Vec<WidgetInstance>]) -> Vec<Vec<Vec<WidgetInstance>>> {
	(0..left.len().max(right.len()))
		.map(|index| {
			let left_cell = left.get(index).cloned().unwrap_or_default();
			let mut right_cell = vec![Separator::new(SeparatorStyle::Unrelated).widget_instance()];
			right_cell.extend(right.get(index).cloned().unwrap_or_default());

			vec![left_cell, right_cell]
		})
		.collect()
}

/// A slider indented to line up with the checkbox labels above it, where even steps scale `value` by equal ratios from `min` to `max`.
/// Double-clicking it returns to `default`.
fn indented_ratio_slider(value: f64, [min, max]: [f64; 2], default: f64, disabled: bool, message: impl Fn(f64) -> Message + 'static + Send + Sync) -> Vec<WidgetInstance> {
	let ratio = max / min;
	let position = (value / min).ln() / ratio.ln();

	vec![
		// Indented past the checkbox and its gap to line up with the label text
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		SliderInput::new(GradientStops::default())
			.range_slider(true)
			.markers(vec![SliderMarker::new(position, 0.5, Color::WHITE)])
			.show_midpoints(false)
			.allow_insert(false)
			.allow_delete(false)
			.allow_reorder(false)
			.disabled(disabled)
			.on_update(move |update: &SliderInputUpdate| match update {
				SliderInputUpdate::MoveMarker { index: 0, position } => message(min * ratio.powf(*position)),
				SliderInputUpdate::ResetMarker { index: 0 } => message(default),
				_ => Message::NoOp,
			})
			.widget_instance(),
	]
}

/// Targets for the [`ClickXRayIter`]. In order to reduce computation, we prefer just a point/path test where possible.
#[derive(Clone)]
enum XRayTarget {
	Point(DVec2),
	Area {
		area: TargetArea,
		/// Whether the area reaches each layer asked about so far, which every group around the layer goes by as well.
		reached: HashMap<LayerNodeIdentifier, bool>,
	},
}

impl XRayTarget {
	fn area(path: BezPath) -> Self {
		let (area, reached) = (TargetArea::new(path), HashMap::new());
		Self::Area { area, reached }
	}
}

/// The result for the [`ClickXRayIter`] on the layer
struct XRayResult {
	clicked: bool,
	use_children: bool,
}

/// An iterator for finding layers within an [`XRayTarget`]. Constructed by [`DocumentMessageHandler::intersect_quad`] and [`DocumentMessageHandler::click_xray`].
#[derive(Clone)]
pub struct ClickXRayIter<'a> {
	next_layer: Option<LayerNodeIdentifier>,
	network_interface: &'a NodeNetworkInterface,
	parent_targets: Vec<(LayerNodeIdentifier, XRayTarget)>,
}

fn quad_to_kurbo(quad: Quad) -> BezPath {
	BezPath::from_path_segments(quad.all_edges().into_iter().map(|[start, end]| PathSeg::Line(Line::new(dvec2_to_point(start), dvec2_to_point(end)))))
}

fn click_targets_to_kurbo<'a>(click_targets: impl Iterator<Item = &'a ClickTarget>, transform: DAffine2) -> BezPath {
	let segments = click_targets
		.filter_map(|target| target.path_with_transform())
		.flat_map(|(path, placement)| path.segments().map(move |bezier| Affine::new((transform * placement).to_cols_array()) * bezier));
	BezPath::from_path_segments(segments)
}

impl<'a> ClickXRayIter<'a> {
	fn new(network_interface: &'a NodeNetworkInterface, target: XRayTarget) -> Self {
		if let Some(first_layer) = LayerNodeIdentifier::ROOT_PARENT.first_child(network_interface.document_metadata()) {
			Self {
				network_interface,
				next_layer: Some(first_layer),
				parent_targets: vec![(LayerNodeIdentifier::ROOT_PARENT, target)],
			}
		} else {
			Self {
				network_interface,
				next_layer: Default::default(),
				parent_targets: Default::default(),
			}
		}
	}

	/// Handles the checking of the layer to find if it has been clicked
	fn check_layer(&mut self, layer: LayerNodeIdentifier) -> XRayResult {
		let metadata = self.network_interface.document_metadata();
		let target = &mut self.parent_targets.last_mut().expect("In `check_layer()`: there should be a `target`").1;

		// Nothing inside a hidden or locked group needs to be looked at
		let is_shut = || !self.network_interface.is_visible(&layer.to_node(), &[]) || self.network_interface.is_locked(&layer.to_node(), &[]);
		if layer.has_children(metadata) && is_shut() {
			return XRayResult { clicked: false, use_children: false };
		}

		// Most layers have nothing near a point, themselves or inside them, which is quicker to tell than whether they're visible and unlocked
		if matches!(target, XRayTarget::Point(point) if !self.network_interface.is_point_within(layer, *point)) {
			return XRayResult { clicked: false, use_children: false };
		}

		// Discard invisible and locked layers
		if !self.network_interface.is_layer_visible(layer) || self.network_interface.is_layer_locked(layer) {
			return XRayResult { clicked: false, use_children: false };
		}

		let clip = metadata.is_clip(layer.to_node());

		// A group is hit through its own or any descendant's targets, each tested in its own layer's space
		match target {
			// Single points are much cheaper than paths so have their own special case
			XRayTarget::Point(point) => {
				let intersects = self.network_interface.is_point_on(layer, *point);
				XRayResult {
					clicked: intersects,
					use_children: !clip || intersects,
				}
			}
			XRayTarget::Area { area, reached } => {
				let intersects = area_reaches(area, layer, metadata, reached);
				let mut use_children = !clip || intersects;

				// In the case of a clip path where the area partially intersects, it is necessary to do a boolean operation.
				// We do this on this using the target area to reduce computation (as the target area is usually very simple).
				if clip && intersects {
					let click_targets = metadata.click_targets(layer);
					let clip_path = click_targets_to_kurbo(click_targets.iter().flat_map(|x| x.iter()).map(|x| x.as_ref()), metadata.transform_to_document(layer));
					let intersection = boolean_intersect(area.path(), &clip_path);
					let subtracted = BezPath::from_path_segments(intersection.iter().flat_map(|p| p.segments()));
					if subtracted.is_empty() {
						use_children = false;
					} else {
						// All child layers will use the new clipped target area
						self.parent_targets.push((layer, XRayTarget::area(subtracted)));
					}
				}
				XRayResult { clicked: intersects, use_children }
			}
		}
	}
}

/// Whether the area reaches a click target of the layer or, for a group, of any descendant, as [`DocumentMetadata::any_click_target_hit`] tells.
/// Each layer is measured once, however many of the groups around it ask.
fn area_reaches(area: &TargetArea, layer: LayerNodeIdentifier, metadata: &DocumentMetadata, reached: &mut HashMap<LayerNodeIdentifier, bool>) -> bool {
	if let Some(&is_reached) = reached.get(&layer) {
		return is_reached;
	}

	let own_reached = metadata.click_targets.get(&layer).is_some_and(|targets| {
		let layer_to_document = metadata.transform_to_document(layer);
		targets.iter().any(|target| target.intersect_area(area, layer_to_document))
	});
	let is_reached = own_reached || metadata.hit_through(layer).any(|child| area_reaches(area, child, metadata, reached));
	reached.insert(layer, is_reached);
	is_reached
}

/// The zoom field and a popover of the other view controls.
pub fn navigation_controls(ptz: &PTZ, navigation_handler: &NavigationMessageHandler, node_graph: bool, has_selection: bool) -> Vec<WidgetInstance> {
	let tilt_degrees = navigation_handler.snapped_tilt(ptz.tilt()).to_degrees();
	let tilted = tilt_degrees.abs() > 0.00001;

	let row_label = |label: &str| TextLabel::new(label).table_align(true).sizing(WidgetSizing::fixed(40)).widget_instance();

	// Buttons line up in four equal columns, with the fit buttons and the tilt field each spanning two
	let column = WidgetSizing::fixed(52);
	let half_row = WidgetSizing::default().basis(0).grow(true);

	// Framing the content, then stepping and preset zoom levels
	let mut popover = vec![
		LayoutGroup::row(vec![
			TextLabel::new("View").bold(true).table_align(true).sizing(WidgetSizing::fixed(40)).widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextButton::new("All")
				.icon("FrameAll")
				.tooltip_label("Zoom to Fit")
				.tooltip_description(if node_graph {
					"Frames all the nodes."
				} else {
					"Frames all the artwork, without zooming in past 100%, and undoes any tilt or flip."
				})
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ZoomCanvasToFitAll))
				.sizing(half_row)
				.on_update(|_| DocumentMessage::ZoomCanvasToFitAll.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			TextButton::new("Selection")
				.icon("FrameSelected")
				.tooltip_label("Zoom to Selection")
				.tooltip_description(if node_graph { "Frames the selected nodes." } else { "Frames the selected layers." })
				.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::FitViewportToSelection))
				.sizing(half_row)
				.disabled(!has_selection)
				.on_update(|_| NavigationMessage::FitViewportToSelection.into())
				.widget_instance(),
		]),
		LayoutGroup::row(vec![
			row_label("Zoom"),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextButton::new("")
				.icon("ZoomOut")
				.tooltip_label("Zoom Out")
				.tooltip_description("Steps down to the next preset zoom level, around the center of the view.")
				.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasZoomDecrease))
				.sizing(column)
				.on_update(|_| NavigationMessage::CanvasZoomDecrease { center_on_mouse: false }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			TextButton::new("")
				.icon("ZoomIn")
				.tooltip_label("Zoom In")
				.tooltip_description("Steps up to the next preset zoom level, around the center of the view.")
				.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasZoomIncrease))
				.sizing(column)
				.on_update(|_| NavigationMessage::CanvasZoomIncrease { center_on_mouse: false }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			TextButton::new("100%")
				.tooltip_label("Zoom to 100%")
				.tooltip_description("Shows the content at its actual size, around the center of the view.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ZoomCanvasTo100Percent))
				.sizing(column)
				.on_update(|_| DocumentMessage::ZoomCanvasTo100Percent.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			TextButton::new("200%")
				.tooltip_label("Zoom to 200%")
				.tooltip_description("Shows the content at twice its actual size, around the center of the view.")
				.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ZoomCanvasTo200Percent))
				.sizing(column)
				.on_update(|_| DocumentMessage::ZoomCanvasTo200Percent.into())
				.widget_instance(),
		]),
	];

	// The node graph can't be tilted or flipped
	if !node_graph {
		popover.push(LayoutGroup::row(vec![
			row_label("Tilt"),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(tilt_degrees))
				.unit("°")
				.mode(NumberInputMode::Range)
				.range_min(Some(-180.))
				.range_max(Some(180.))
				.tooltip_label("Canvas Tilt")
				.tooltip_description("Rotates the view without changing the artwork.")
				.on_update(|number_input: &NumberInput| {
					NavigationMessage::CanvasTiltSet {
						angle_radians: number_input.value.unwrap().to_radians(),
					}
					.into()
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			TextButton::new("")
				.icon("TiltReset")
				.tooltip_label("Reset Tilt")
				.tooltip_description("Straightens the view back to 0°, keeping any flip.")
				.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasTiltSet))
				.sizing(column)
				.disabled(!tilted)
				.on_update(|_| NavigationMessage::CanvasTiltSet { angle_radians: 0. }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			TextButton::new("")
				.icon("FlipHorizontal")
				.emphasized(ptz.flip)
				.tooltip_label(if ptz.flip { "Unflip Canvas" } else { "Flip Canvas" })
				.tooltip_description(if ptz.flip {
					"Returns the view to its standard orientation, without changing the artwork."
				} else {
					"Mirrors the view horizontally without changing the artwork."
				})
				.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasFlip))
				.sizing(column)
				.on_update(|_| NavigationMessage::CanvasFlip.into())
				.widget_instance(),
		]));
	}

	vec![
		NumberInput::new(Some(navigation_handler.snapped_zoom(ptz.zoom()) * 100.))
			.unit("%")
			.min(crate::consts::VIEWPORT_ZOOM_SCALE_MIN * 100.)
			.max(crate::consts::VIEWPORT_ZOOM_SCALE_MAX * 100.)
			.tooltip_label(if node_graph { "Node Graph Zoom" } else { "Canvas Zoom" })
			.tooltip_description("The arrows step between preset zoom levels.")
			.sizing(WidgetSizing::default().min_width(80))
			.on_update(|number_input: &NumberInput| {
				NavigationMessage::CanvasZoomSet {
					zoom_factor: number_input.value.unwrap() / 100.,
				}
				.into()
			})
			.increment_behavior(NumberInputIncrementBehavior::Callback)
			.increment_callback_decrease(|_| NavigationMessage::CanvasZoomDecrease { center_on_mouse: false }.into())
			.increment_callback_increase(|_| NavigationMessage::CanvasZoomIncrease { center_on_mouse: false }.into())
			.widget_instance(),
		PopoverButton::new().popover_layout(Layout(popover)).tooltip_label("View Options").widget_instance(),
	]
}

impl Iterator for ClickXRayIter<'_> {
	type Item = LayerNodeIdentifier;

	fn next(&mut self) -> Option<Self::Item> {
		// While there are still layers in the layer tree
		while let Some(layer) = self.next_layer.take() {
			let XRayResult { clicked, use_children } = self.check_layer(layer);
			let metadata = self.network_interface.document_metadata();
			// If we should use the children and also there is a child, that child is the next layer.
			self.next_layer = use_children.then(|| layer.first_child(metadata)).flatten();

			// If we aren't using children, iterate up the ancestors until there is a layer with a sibling
			for ancestor in layer.ancestors(metadata) {
				if self.next_layer.is_some() {
					break;
				}
				// If there is a clipped area for this ancestor (that we are now exiting), discard it.
				if self.parent_targets.last().is_some_and(|(id, _)| *id == ancestor) {
					self.parent_targets.pop();
				}
				self.next_layer = ancestor.next_sibling(metadata)
			}

			if clicked {
				return Some(layer);
			}
		}
		assert!(self.parent_targets.is_empty(), "The parent targets should always be empty (since we have left all layers)");
		None
	}
}

/// Deserializes `CollapsedLayers` with backwards compatibility for the old format
/// (flat list of layer node IDs) by consuming the entire value first, then attempting
/// to interpret it as the new format. Falls back to an empty default for old documents.
fn deserialize_collapsed_layers<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<CollapsedLayers, D::Error> {
	use serde::Deserialize;
	// Buffer the entire value to avoid leaving the deserializer in a bad state on type mismatch
	let value = serde_json::Value::deserialize(deserializer)?;
	Ok(serde_json::from_value(value).unwrap_or_default())
}

struct Blake3Hasher(blake3::Hasher);

impl std::hash::Hasher for Blake3Hasher {
	fn write(&mut self, bytes: &[u8]) {
		self.0.update(bytes);
	}

	fn finish(&self) -> u64 {
		let hash = self.0.finalize();
		u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap_or_default())
	}
}

#[cfg(test)]
mod document_message_handler_tests {
	use super::*;
	use crate::consts::{BIG_NUDGE_AMOUNT, NUDGE_AMOUNT};
	use crate::messages::frontend::utility_types::RenderStatus;
	use crate::messages::portfolio::document::utility_types::misc::GridType;
	use crate::test_utils::test_prelude::*;
	use graphene_std::vector::algorithms::bezpath_algorithms::bezpath_is_inside_bezpath;
	use graphene_std::vector::click_target::ClickTargetType;
	use graphene_std::vector::misc::BooleanOperation;
	use kurbo::Shape;

	/// Shapes in nested groups, a Boolean operation, a group clipped by an artboard, and layers hidden and locked by themselves or by a group around them.
	async fn nested_scene() -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.set_viewport_size(DVec2::ZERO, DVec2::new(400., 400.)).await;
		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::splat(-200.) }).await;

		// The rows go down the canvas, and each column has one more group around its shape than the last, turned a little for each
		let mut shapes = String::new();
		for (row, column) in (0..5).flat_map(|row| (0..4).map(move |column| (row, column))) {
			let (x, y) = (column * 70 + 20, row * 70 + 20);
			let groups: String = (0..column)
				.map(|depth| format!(r#"<g id="g{row}{column}{depth}" opacity="0.9" transform="rotate(4 {x} {y})">"#))
				.collect();
			let shape = match (row + column) % 3 {
				0 => format!(r#"<rect id="s{row}{column}" x="{x}" y="{y}" width="50" height="40"/>"#),
				1 => format!(r#"<circle id="s{row}{column}" cx="{}" cy="{}" r="30"/>"#, x + 30, y + 25),
				_ => format!(r#"<path id="s{row}{column}" d="M{x} {y}l50 10l-20 30" fill="none" stroke="black" stroke-width="4"/>"#),
			};
			let beside = format!(r#"<rect id="b{row}{column}" x="{}" y="{}" width="25" height="25"/>"#, x + 35, y + 30);
			shapes += &format!("{groups}{shape}{beside}{}", "</g>".repeat(column));
		}

		// All of them are there twice, within a small artboard that cuts them off and a large one that doesn't
		for (location, size, clip) in [(230., 90., true), (0., 300., false)] {
			let id = NodeId::new();
			let artboard = GraphOperationMessage::NewArtboard {
				id,
				location: DVec2::splat(location),
				dimensions: DVec2::splat(size),
				background: Color::WHITE,
				clip,
			};
			editor.handle_message(artboard).await;
			let import = GraphOperationMessage::NewSvg {
				name: None,
				id: NodeId::new(),
				svg: format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400">{shapes}</svg>"#),
				transform: DAffine2::IDENTITY,
				parent: LayerNodeIdentifier::new(id, &editor.active_document().network_interface),
				insert_index: 0,
				center: false,
			};
			editor.handle_message(import).await;
		}

		// Subtracted from one another, two squares leave parts of theirs where the result has nothing
		editor.draw_rect(120., 120., 220., 220.).await;
		let back = editor.get_selected_layer().await.unwrap();
		editor.draw_rect(170., 170., 270., 270.).await;
		let front = editor.get_selected_layer().await.unwrap();
		editor
			.handle_message(NodeGraphMessage::SelectedNodesSet {
				nodes: vec![back.to_node(), front.to_node()],
			})
			.await;
		let group_folder_type = GroupFolderType::BooleanOperation(BooleanOperation::SubtractFront);
		editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;

		// Among the shapes and the innermost groups, a few of each are hidden or locked
		let metadata = editor.active_document().metadata();
		let (groups, leaves): (Vec<_>, Vec<_>) = metadata.all_layers().partition(|layer| layer.has_children(metadata));
		assert!(groups.len() > 15 && leaves.len() > 40);
		assert!(!metadata.clip_targets.is_empty() && groups.iter().any(|group| !metadata.group_layers.contains(group)));
		let deep_groups = groups.iter().filter(|group| group.ancestors(metadata).count() > 4);
		let changed: Vec<LayerNodeIdentifier> = leaves.iter().step_by(9).chain(deep_groups.step_by(5)).copied().collect();
		for (index, layer) in changed.into_iter().enumerate() {
			let (node_id, network_path) = (layer.to_node(), Vec::new());
			editor
				.handle_message(if index % 2 == 0 {
					NodeGraphMessage::ToggleVisibility { node_id, network_path }
				} else {
					NodeGraphMessage::ToggleLocked { node_id, network_path }
				})
				.await;
		}
		editor
	}

	/// What [`ClickXRayIter`] finds in an area, asking about each layer apart from all others.
	fn plainly_reached(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, area: &BezPath, found: &mut Vec<LayerNodeIdentifier>) {
		let (network_interface, metadata) = (&document.network_interface, document.metadata());
		for layer in layer.children(metadata) {
			if !network_interface.is_layer_visible(layer) || network_interface.is_layer_locked(layer) {
				continue;
			}

			let is_reached = metadata.any_click_target_hit(layer, &mut |target, transform| target.intersect_path(|| area.segments(), transform));
			found.extend(is_reached.then_some(layer));
			if !metadata.is_clip(layer.to_node()) {
				plainly_reached(document, layer, area, found);
			} else if is_reached {
				let targets = metadata.click_targets(layer).unwrap();
				let clip_path = click_targets_to_kurbo(targets.iter().map(AsRef::as_ref), metadata.transform_to_document(layer));
				let clipped = BezPath::from_path_segments(boolean_intersect(area, &clip_path).iter().flat_map(|path| path.segments()));
				if !clipped.is_empty() {
					plainly_reached(document, layer, &clipped, found);
				}
			}
		}
	}

	#[tokio::test]
	async fn an_area_takes_the_layers_it_reaches_however_they_are_nested() {
		let mut editor = nested_scene().await;

		for tilted in [false, true] {
			if tilted {
				editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians: 0.4 }).await;
			}
			let document = editor.active_document();
			let to_document = document.metadata().document_to_viewport.inverse();

			let mut counts = HashSet::new();
			for (x, y, size) in (0..9).flat_map(|x| (0..9).flat_map(move |y| [4., 45., 160.].map(|size| (x as f64 * 40., y as f64 * 40., size)))) {
				let center = DVec2::new(x, y);
				let corner = |index: usize| center + DVec2::from_angle(index as f64 * std::f64::consts::TAU / 30.) * size * if index.is_multiple_of(2) { 1. } else { 0.85 };
				let lasso = graphene_std::vector::algorithms::shapes::polyline_bezpath((0..30).map(corner), true);
				let quad = Quad::from_box([center - size, center + size / 2.]);

				let of_lasso: Vec<_> = document.intersect_polygon(lasso.clone(), editor.viewport()).collect();

				let area = Affine::new(to_document.to_cols_array()) * lasso.clone();
				let metadata = document.metadata();
				let is_within = |&layer: &LayerNodeIdentifier| {
					let to_document = Affine::new(metadata.transform_to_document(layer).to_cols_array());
					let is_target_within = |target: &Arc<ClickTarget>| match target.target_type() {
						ClickTargetType::Path(path) => bezpath_is_inside_bezpath(&(to_document * path), &area, None),
						ClickTargetType::FreePoint(point) => area.contains(to_document * dvec2_to_point(point.position)),
					};
					metadata.click_targets(layer).is_some_and(|targets| targets.iter().all(is_target_within))
				};
				let expected: Vec<_> = of_lasso.iter().copied().filter(is_within).collect();
				assert_eq!(
					document.layers_fully_inside_polygon(of_lasso.clone(), editor.viewport(), lasso.clone()),
					expected,
					"at {center} with size {size}"
				);

				let of_box: Vec<_> = document.intersect_quad(quad, editor.viewport()).collect();
				for (taken, area) in [(of_lasso, lasso), (of_box, quad_to_kurbo(quad))] {
					let mut expected = Vec::new();
					plainly_reached(document, LayerNodeIdentifier::ROOT_PARENT, &(Affine::new(to_document.to_cols_array()) * area), &mut expected);
					assert_eq!(taken, expected, "at {center} with size {size}");
					counts.insert(taken.len());
				}
			}
			assert!(
				counts.contains(&0) && counts.iter().max() > Some(&30),
				"the areas should take in from nothing to a lot, but took {counts:?}"
			);
		}
	}

	/// What [`ClickXRayIter`] finds at a point in document space, asking about each layer apart from all others.
	fn plainly_clicked(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, point: DVec2, found: &mut Vec<LayerNodeIdentifier>) {
		let (network_interface, metadata) = (&document.network_interface, document.metadata());
		for layer in layer.children(metadata) {
			if !network_interface.is_layer_visible(layer) || network_interface.is_layer_locked(layer) {
				continue;
			}

			let is_hit = metadata.any_click_target_hit(layer, &mut |target, transform| target.intersect_point(point, transform));
			found.extend(is_hit.then_some(layer));
			if is_hit || !metadata.is_clip(layer.to_node()) {
				plainly_clicked(document, layer, point, found);
			}
		}
	}

	fn test_points() -> impl Iterator<Item = DVec2> {
		(0..32).flat_map(|x| (0..34).map(move |y| DVec2::new(x as f64, y as f64) * 11. + 3.))
	}

	/// Checks what's found at points all over [`nested_scene`], twice in a row for the second to go by what's kept. Gives all of it.
	fn check_points(editor: &EditorTestUtils) -> Vec<Vec<LayerNodeIdentifier>> {
		let document = editor.active_document();
		let found_at = |point: DVec2| {
			let mut expected = Vec::new();
			plainly_clicked(document, LayerNodeIdentifier::ROOT_PARENT, point, &mut expected);
			for _ in 0..2 {
				let found: Vec<_> = ClickXRayIter::new(&document.network_interface, XRayTarget::Point(point)).collect();
				assert_eq!(found, expected, "at {point}");
			}
			expected
		};
		test_points().map(found_at).collect()
	}

	#[tokio::test]
	async fn a_point_finds_the_layers_there_however_they_are_nested() {
		let editor = nested_scene().await;
		let metadata = editor.active_document().metadata();
		let found = check_points(&editor);

		let deepest = |layers: &Vec<LayerNodeIdentifier>| layers.iter().map(|layer| layer.ancestors(metadata).count()).max().unwrap_or(0);
		assert!(
			found.iter().any(Vec::is_empty) && found.iter().map(deepest).max() >= Some(5),
			"points should find from nothing to deep inside of groups, but found {found:?}"
		);

		// Where a square was subtracted, only the operand is found
		let is_operand = |layer: &LayerNodeIdentifier| layer.parent(metadata).is_some_and(|parent| metadata.layer_vector_data.contains_key(&parent));
		assert!(found.iter().flatten().any(is_operand), "some points should only be on part of a Boolean operation");
	}

	#[tokio::test]
	async fn what_is_kept_of_a_point_goes_with_any_change_to_what_is_there() {
		let mut editor = nested_scene().await;

		// Somewhere on a shape inside of a group
		let metadata = editor.active_document().metadata();
		let in_group = |layer: &LayerNodeIdentifier| {
			!layer.has_children(metadata)
				&& layer
					.parent(metadata)
					.is_some_and(|parent| parent.ancestors(metadata).count() > 4 && metadata.group_layers.contains(&parent))
		};
		let found = check_points(&editor);
		let index = found.iter().position(|layers| layers.last().is_some_and(in_group)).expect("a shape should be deep in a group");
		let leaf = *found[index].last().unwrap();
		let group = leaf.parent(metadata).unwrap();
		let point = test_points().nth(index).unwrap();

		let find = |editor: &EditorTestUtils| {
			let document = editor.active_document();
			let mut expected = Vec::new();
			plainly_clicked(document, LayerNodeIdentifier::ROOT_PARENT, point, &mut expected);
			let found: Vec<_> = ClickXRayIter::new(&document.network_interface, XRayTarget::Point(point)).collect();
			assert_eq!(found, expected);
			found
		};
		assert!(find(&editor).contains(&group));

		// None of these wait for a render
		for layer in [leaf, group] {
			let (node_id, network_path) = (layer.to_node(), Vec::new());
			for message in [
				NodeGraphMessage::ToggleVisibility {
					node_id,
					network_path: network_path.clone(),
				},
				NodeGraphMessage::ToggleLocked { node_id, network_path },
			] {
				editor.dispatch(message.clone());
				assert!(!find(&editor).contains(&layer), "hidden or locked");
				editor.dispatch(message);
				assert!(find(&editor).contains(&layer), "back again");
			}
		}
		editor.dispatch(NavigationMessage::CanvasPan { delta: DVec2::new(90., 0.) });
		find(&editor);
		check_points(&editor);
		editor.dispatch(NavigationMessage::CanvasZoomSet { zoom_factor: 2. });
		find(&editor);
		check_points(&editor);

		// Moved away, it's found where it was until a render has it elsewhere
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![leaf.to_node()] }).await;
		assert!(find(&editor).contains(&leaf));
		let transform_change = GraphOperationMessage::TransformChange {
			layer: leaf,
			transform: DAffine2::from_translation(DVec2::new(500., 0.)),
			transform_in: TransformIn::Local,
			skip_rerender: false,
		};
		editor.dispatch(DocumentMessage::AddTransaction);
		editor.dispatch(transform_change);
		find(&editor);
		check_points(&editor);
		editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;
		assert!(!find(&editor).contains(&leaf));

		editor.dispatch(DocumentMessage::DeleteSelectedLayers);
		find(&editor);
		editor.handle_message(DocumentMessage::Undo).await;
		editor.handle_message(DocumentMessage::Undo).await;
		assert!(find(&editor).contains(&leaf));
		check_points(&editor);
	}

	#[tokio::test]
	async fn a_copy_goes_in_where_its_original_is_among_the_layers_beside_it() {
		let editor = nested_scene().await;
		let metadata = editor.active_document().metadata();
		let layers: Vec<LayerNodeIdentifier> = metadata.all_layers().collect();
		let indices = metadata.indices_in_parents(&layers);
		assert_eq!(indices.len(), layers.len());

		for (index, &layer) in layers.iter().enumerate() {
			let parent = layer.parent(metadata).unwrap();
			assert_eq!(parent.children(metadata).nth(indices[&layer]), Some(layer));

			// A new layer goes in above whichever of a parent's children is or has the first one selected
			let selected = SelectedNodes([layer, layers[(index * 7 + 3) % layers.len()]].map(LayerNodeIdentifier::to_node).to_vec());
			for parent in [parent, LayerNodeIdentifier::ROOT_PARENT] {
				let is_or_has = |child: LayerNodeIdentifier| selected.selected_layers(metadata).any(|selected| selected.starts_with(child, metadata));
				let expected = parent.children(metadata).position(is_or_has).unwrap();
				assert_eq!(DocumentMessageHandler::get_calculated_insert_index(metadata, &selected, parent), expected);
			}
		}
	}

	#[tokio::test]
	async fn the_hash_kept_of_the_network_is_that_of_the_network_as_it_is() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let mut hashes = Vec::new();
		let mut check = |editor: &EditorTestUtils| {
			let network_interface = &editor.active_document().network_interface;
			for _ in 0..2 {
				assert_eq!(network_interface.document_network_hash(), network_interface.document_network().current_hash());
			}
			hashes.push(network_interface.document_network_hash());
		};

		check(&editor);
		editor.draw_rect(100., 100., 200., 200.).await;
		check(&editor);
		editor
			.handle_message(DocumentMessage::NudgeSelectedLayers {
				delta_x: 5.,
				delta_y: 0.,
				resize: Key::Alt,
				resize_opposite: Key::Control,
			})
			.await;
		check(&editor);
		editor.handle_message(DocumentMessage::ToggleSelectedVisibility).await;
		check(&editor);
		editor.handle_message(DocumentMessage::Undo).await;
		check(&editor);
		assert!(hashes.windows(2).all(|pair| pair[0] != pair[1]), "{hashes:?}");
		assert_eq!(hashes[4], hashes[2]);
	}

	#[tokio::test]
	async fn zooming_to_fit_nothing_centers_the_origin_at_100_percent() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.set_viewport_size(DVec2::ZERO, DVec2::new(800., 600.)).await;

		// Zoomed, panned, and tilted away in a document with nothing to frame
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 7. }).await;
		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(300., -200.) }).await;
		editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians: 0.5 }).await;

		editor.handle_message(DocumentMessage::ZoomCanvasToFitAll).await;

		let ptz = editor.active_document().document_ptz;
		assert_eq!(ptz.zoom(), 1.);
		assert_eq!(ptz.tilt(), 0.);
		assert!(ptz.pan.length() < 1e-9, "the view is panned by {}", ptz.pan);
	}

	#[tokio::test]
	async fn zooming_to_100_percent_reaches_it_with_only_a_tiny_shape_in_the_document() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.set_viewport_size(DVec2::ZERO, DVec2::new(800., 600.)).await;

		// A shape about a millionth of a unit across, drawn while zoomed far in
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 10_000_000. }).await;
		editor.draw_ellipse(100., 100., 110., 110.).await;
		assert!(editor.active_document().network_interface.document_bounds_document_space(true).is_some());

		editor.handle_message(DocumentMessage::ZoomCanvasTo100Percent).await;
		assert_eq!(editor.active_document().document_ptz.zoom(), 1.);
	}

	#[tokio::test]
	async fn wheeling_in_at_the_deepest_zoom_leaves_the_view_in_place() {
		use crate::consts::VIEWPORT_ZOOM_SCALE_MAX;
		use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, ScrollDelta};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.set_viewport_size(DVec2::ZERO, DVec2::new(800., 600.)).await;
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: VIEWPORT_ZOOM_SCALE_MAX }).await;
		let pan = editor.active_document().document_ptz.pan;

		// Ctrl+wheel zooming in, which heads toward the pointer away from the viewport's center
		let editor_mouse_state = EditorPointerState {
			editor_position: DVec2::new(100., 100.),
			scroll_delta: ScrollDelta { x: 0., y: -100., z: 0. },
			..Default::default()
		};
		editor
			.input(InputPreprocessorMessage::WheelScroll {
				editor_mouse_state,
				modifier_keys: ModifierKeys::CONTROL,
			})
			.await;

		let ptz = editor.active_document().document_ptz;
		assert_eq!(ptz.zoom(), VIEWPORT_ZOOM_SCALE_MAX);
		assert_eq!(ptz.pan, pan);
	}

	#[tokio::test]
	async fn deleting_the_bottom_layer_leaves_the_layer_above_it_the_empty_stack_value() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		editor.draw_rect(200., 0., 300., 100.).await;

		let [top, bottom] = editor.active_document().metadata().all_layers().collect::<Vec<_>>()[..] else {
			panic!("there should be two layers")
		};
		let stack_bottom = |editor: &EditorTestUtils, layer: LayerNodeIdentifier| {
			editor
				.active_document()
				.network_interface
				.input_from_connector(&InputConnector::node_at_index(layer.to_node(), 0), &[])
				.cloned()
		};
		let empty_stack = stack_bottom(&editor, bottom);

		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![bottom.to_node()] }).await;
		editor.handle_message(DocumentMessage::DeleteSelectedLayers).await;

		assert_eq!(stack_bottom(&editor, top), empty_stack);
	}

	#[test]
	fn pending_gradient_bakes_round_trip_through_serialization() {
		let document = DocumentMessageHandler {
			pending_gradient_bbox_bake: vec![(vec![NodeId(7)], NodeId(42), graphic_types::migrations::legacy::LegacyGradient::default())],
			..Default::default()
		};

		let serialized = document.serialize_document();
		let deserialized = DocumentMessageHandler::deserialize_document(&serialized).expect("Document with pending gradient bakes should deserialize");
		assert_eq!(deserialized.pending_gradient_bbox_bake, document.pending_gradient_bbox_bake);

		// The common empty case must not add the field to saved files
		assert!(!DocumentMessageHandler::default().serialize_document().contains("pending_gradient_bbox_bake"));
	}

	#[test]
	fn a_document_saved_before_the_grid_had_its_own_visibility_toggle_shows_the_grid_it_snaps_to() {
		let mut document = DocumentMessageHandler::default();
		document.snapping_state.grid_snapping = true;
		let serialized = document.serialize_document();
		let legacy = serialized.replace("\"grid_visible\":false,", "");
		assert_ne!(legacy, serialized, "the legacy document should lack the grid visibility setting");

		let deserialized = DocumentMessageHandler::deserialize_document(&legacy).expect("the legacy document should deserialize");
		assert!(deserialized.snapping_state.grid_visible);

		// A document saved with the setting keeps the grid hidden
		let deserialized = DocumentMessageHandler::deserialize_document(&serialized).expect("the document should deserialize");
		assert!(!deserialized.snapping_state.grid_visible);
	}

	#[test]
	fn json_without_a_node_network_is_not_a_document() {
		assert!(DocumentMessageHandler::deserialize_document(r#"{"theme": "dark", "fontSize": 14}"#).is_err());
		assert!(DocumentMessageHandler::deserialize_document("{}").is_err());
		assert!(
			DocumentMessageHandler::deserialize_document(r#"{"network": {"proxy": true}}"#).is_err(),
			"the network is of another kind"
		);
		assert!(DocumentMessageHandler::deserialize_document(&DocumentMessageHandler::default().serialize_document()).is_ok());
	}

	#[tokio::test]
	async fn test_layer_selection_with_shift_and_ctrl() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		// Three rectangle layers
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Rectangle, 50., 50., 150., 150., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Rectangle, 100., 100., 200., 200., ModifierKeys::empty()).await;

		let layers: Vec<_> = editor.active_document().metadata().all_layers().collect();

		// Case 1: Basic selection (no modifier)
		editor
			.handle_message(DocumentMessage::SelectLayer {
				id: layers[0].to_node(),
				ctrl: false,
				shift: false,
			})
			.await;
		// Fresh document reference for verification
		let document = editor.active_document();
		let selected_nodes = document.network_interface.selected_nodes();
		assert_eq!(selected_nodes.selected_nodes_ref().len(), 1);
		assert!(selected_nodes.selected_layers_contains(layers[0], document.metadata()));

		// Case 2: Ctrl + click to add another layer
		editor
			.handle_message(DocumentMessage::SelectLayer {
				id: layers[2].to_node(),
				ctrl: true,
				shift: false,
			})
			.await;
		let document = editor.active_document();
		let selected_nodes = document.network_interface.selected_nodes();
		assert_eq!(selected_nodes.selected_nodes_ref().len(), 2);
		assert!(selected_nodes.selected_layers_contains(layers[0], document.metadata()));
		assert!(selected_nodes.selected_layers_contains(layers[2], document.metadata()));

		// Case 3: Shift + click to select a range
		editor
			.handle_message(DocumentMessage::SelectLayer {
				id: layers[1].to_node(),
				ctrl: false,
				shift: true,
			})
			.await;
		let document = editor.active_document();
		let selected_nodes = document.network_interface.selected_nodes();
		// We expect 2 layers to be selected (layers 1 and 2) - not 3
		assert_eq!(selected_nodes.selected_nodes_ref().len(), 2);
		assert!(!selected_nodes.selected_layers_contains(layers[0], document.metadata()));
		assert!(selected_nodes.selected_layers_contains(layers[1], document.metadata()));
		assert!(selected_nodes.selected_layers_contains(layers[2], document.metadata()));

		// Case 4: Ctrl + click to toggle selection (deselect)
		editor
			.handle_message(DocumentMessage::SelectLayer {
				id: layers[1].to_node(),
				ctrl: true,
				shift: false,
			})
			.await;

		// Final fresh document reference
		let document = editor.active_document();
		let selected_nodes = document.network_interface.selected_nodes();
		assert_eq!(selected_nodes.selected_nodes_ref().len(), 1);
		assert!(!selected_nodes.selected_layers_contains(layers[0], document.metadata()));
		assert!(!selected_nodes.selected_layers_contains(layers[1], document.metadata()));
		assert!(selected_nodes.selected_layers_contains(layers[2], document.metadata()));
	}

	#[tokio::test]
	async fn select_all_selects_every_node_in_the_graph_but_only_layers_outside_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;
		editor.handle_message(DocumentMessage::SelectAllLayers).await;

		let document = editor.active_document();
		let all_nodes: HashSet<_> = document.network_interface.document_network().nodes.keys().copied().collect();
		let selected: HashSet<_> = document.network_interface.selected_nodes().selected_nodes().copied().collect();
		assert!(
			all_nodes.iter().any(|node_id| !document.network_interface.is_layer(node_id, &[])),
			"The rectangle should bring non-layer nodes"
		);
		assert_eq!(selected, all_nodes, "In the graph, Select All should select every node");

		editor.handle_message(DocumentMessage::GraphViewOverlay { open: false }).await;
		editor.handle_message(DocumentMessage::SelectAllLayers).await;

		let document = editor.active_document();
		let selected: Vec<_> = document.network_interface.selected_nodes().selected_nodes().copied().collect();
		assert!(!selected.is_empty(), "Outside the graph, Select All should select the layer");
		assert!(
			selected.iter().all(|node_id| document.network_interface.is_layer(node_id, &[])),
			"Outside the graph, Select All should select only layers"
		);
	}

	#[tokio::test]
	async fn test_layer_rearrangement() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		// Create three rectangle layers
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Rectangle, 50., 50., 150., 150., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Rectangle, 100., 100., 200., 200., ModifierKeys::empty()).await;

		// Helper function to identify layers by bounds
		async fn get_layer_by_bounds(editor: &mut EditorTestUtils, min_x: f64, min_y: f64) -> Option<LayerNodeIdentifier> {
			let document = editor.active_document();
			for layer in document.metadata().all_layers() {
				if let Some(bbox) = document.metadata().bounding_box_viewport(layer)
					&& (bbox[0].x - min_x).abs() < 1.
					&& (bbox[0].y - min_y).abs() < 1.
				{
					return Some(layer);
				}
			}
			None
		}

		async fn get_layer_index(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier) -> Option<usize> {
			let document = editor.active_document();
			let parent = layer.parent(document.metadata())?;
			parent.children(document.metadata()).position(|child| child == layer)
		}

		let layer_middle = get_layer_by_bounds(&mut editor, 50., 50.).await.unwrap();
		let layer_top = get_layer_by_bounds(&mut editor, 100., 100.).await.unwrap();

		let initial_index_top = get_layer_index(&mut editor, layer_top).await.unwrap();
		let initial_index_middle = get_layer_index(&mut editor, layer_middle).await.unwrap();

		// Test 1: Lower the top layer
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer_top.to_node()] }).await;
		editor.handle_message(DocumentMessage::SelectedLayersLower).await;
		let new_index_top = get_layer_index(&mut editor, layer_top).await.unwrap();
		assert!(new_index_top > initial_index_top, "Top layer should have moved down");

		// Test 2: Raise the middle layer
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer_middle.to_node()] }).await;
		editor.handle_message(DocumentMessage::SelectedLayersRaise).await;
		let new_index_middle = get_layer_index(&mut editor, layer_middle).await.unwrap();
		assert!(new_index_middle < initial_index_middle, "Middle layer should have moved up");

		// Test 3: Lower a non-top layer (`pivot_index > 0`) to back without overflowing `isize::MAX`
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer_top.to_node()] }).await;
		editor.handle_message(DocumentMessage::SelectedLayersLowerToBack).await;
		assert_eq!(get_layer_index(&mut editor, layer_top).await, Some(2));

		// Test 4: Raise the back layer to front
		editor.handle_message(DocumentMessage::SelectedLayersRaiseToFront).await;
		assert_eq!(get_layer_index(&mut editor, layer_top).await, Some(0));
	}

	#[tokio::test]
	async fn test_move_folder_into_itself_doesnt_crash() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Creating a parent folder
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;
		let parent_folder = editor.active_document().metadata().all_layers().next().unwrap();

		// Creating a child folder inside the parent folder
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![parent_folder.to_node()] }).await;
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;
		let child_folder = editor.active_document().metadata().all_layers().next().unwrap();

		// Attempt to move parent folder into child folder
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![parent_folder.to_node()] }).await;
		editor
			.handle_message(DocumentMessage::MoveSelectedLayersTo {
				parent: child_folder,
				insert_index: 0,
			})
			.await;

		// The operation completed without crashing
		// Verifying application still functions by performing another operation
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;
	}

	// Merging nodes whose output isn't wired downstream produces an encapsulating subnetwork with no exports.
	// Inspecting it via the Data panel must not leave a dangling reference that crashes compilation.
	#[tokio::test]
	async fn merge_selected_nodes_while_inspecting_does_not_crash() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		let node_a = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER)).await;
		let node_b = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node_a, node_b] }).await;
		editor.handle_message(NodeGraphMessage::MergeSelectedNodes).await;

		let merged = editor.active_document().network_interface.selected_nodes_in_nested_network(&[]).unwrap().0.clone();
		assert_eq!(merged.len(), 1, "merge should leave one encapsulating node selected");

		// Simulate the Data panel inspecting the merged node
		let portfolio = &mut editor.editor.dispatcher.message_handlers.portfolio_message_handler;
		let document_id = portfolio.active_document_id.unwrap();
		let document = portfolio.documents.get_mut(&document_id).unwrap();
		portfolio
			.executor
			.submit_node_graph_evaluation(document, document_id, glam::UVec2::ONE, 1., Default::default(), merged, true, DVec2::ZERO, None)
			.unwrap();
		editor.runtime.update();
		editor.runtime.run().await;

		let frontend_messages = editor.editor.handle_message(Message::Wake);
		assert!(!frontend_messages.contains(&FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error }));
	}

	#[tokio::test]
	async fn test_moving_folder_with_children() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Creating two folders at root level
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;

		let folder1 = editor.active_document().metadata().all_layers().next().unwrap();
		let folder2 = editor.active_document().metadata().all_layers().nth(1).unwrap();

		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let rect_layer = editor.active_document().metadata().all_layers().next().unwrap();

		// First move rectangle into folder1
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![rect_layer.to_node()] }).await;
		editor.handle_message(DocumentMessage::MoveSelectedLayersTo { parent: folder1, insert_index: 0 }).await;

		// Verifying rectagle is now in folder1
		let rect_parent = rect_layer.parent(editor.active_document().metadata()).unwrap();
		assert_eq!(rect_parent, folder1, "Rectangle should be inside folder1");

		// Moving folder1 into folder2
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![folder1.to_node()] }).await;
		editor.handle_message(DocumentMessage::MoveSelectedLayersTo { parent: folder2, insert_index: 0 }).await;

		// Verifing hirarchy: folder2 > folder1 > rectangle
		let document = editor.active_document();
		let folder1_parent = folder1.parent(document.metadata()).unwrap();
		assert_eq!(folder1_parent, folder2, "Folder1 should be inside folder2");

		// Verifing rectangle moved with its parent
		let rect_parent = rect_layer.parent(document.metadata()).unwrap();
		assert_eq!(rect_parent, folder1, "Rectangle should still be inside folder1");

		let rect_grandparent = rect_parent.parent(document.metadata()).unwrap();
		assert_eq!(rect_grandparent, folder2, "Rectangle's grandparent should be folder2");
	}

	// TODO: Fix https://github.com/GraphiteEditor/Graphite/issues/2688 and reenable this as part of that fix.
	#[ignore]
	#[tokio::test]
	async fn test_moving_layers_retains_transforms() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;

		let folder2 = editor.active_document().metadata().all_layers().next().unwrap();
		let folder1 = editor.active_document().metadata().all_layers().nth(1).unwrap();

		// Applying transform to folder1 (translation)
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![folder1.to_node()] }).await;
		editor.handle_message(TransformLayerMessage::BeginGrab).await;
		editor.move_mouse(100., 50., ModifierKeys::empty(), MouseKeys::NONE).await;
		editor
			.handle_message(TransformLayerMessage::PointerMove {
				slow_key: Key::Shift,
				increments_key: Key::Control,
			})
			.await;
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;

		// Applying different transform to folder2 (translation)
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![folder2.to_node()] }).await;
		editor.handle_message(TransformLayerMessage::BeginGrab).await;
		editor.move_mouse(200., 100., ModifierKeys::empty(), MouseKeys::NONE).await;
		editor
			.handle_message(TransformLayerMessage::PointerMove {
				slow_key: Key::Shift,
				increments_key: Key::Control,
			})
			.await;
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;

		// Creating rectangle in folder1
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![folder1.to_node()] }).await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let rect_layer = editor.active_document().metadata().all_layers().next().unwrap();

		// Moving the rectangle to folder1 to ensure it's inside
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![rect_layer.to_node()] }).await;
		editor.handle_message(DocumentMessage::MoveSelectedLayersTo { parent: folder1, insert_index: 0 }).await;

		editor.handle_message(TransformLayerMessage::BeginGrab).await;
		editor.move_mouse(50., 25., ModifierKeys::empty(), MouseKeys::NONE).await;
		editor
			.handle_message(TransformLayerMessage::PointerMove {
				slow_key: Key::Shift,
				increments_key: Key::Control,
			})
			.await;
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;

		// Rectangle's viewport position before moving
		let document = editor.active_document();
		let rect_bbox_before = document.metadata().bounding_box_viewport(rect_layer).unwrap();

		// Moving rectangle from folder1 to folder2
		editor.handle_message(DocumentMessage::MoveSelectedLayersTo { parent: folder2, insert_index: 0 }).await;

		// Rectangle's viewport position after moving
		let document = editor.active_document();
		let rect_bbox_after = document.metadata().bounding_box_viewport(rect_layer).unwrap();

		// Verifing the rectangle maintains approximately the same position in viewport space
		let before_center = (rect_bbox_before[0] + rect_bbox_before[1]) / 2.; // TODO: Should be: DVec2(0., -25.), regression (#2688) causes it to be: DVec2(100., 25.)
		let after_center = (rect_bbox_after[0] + rect_bbox_after[1]) / 2.; // TODO:    Should be: DVec2(0., -25.), regression (#2688) causes it to be: DVec2(200., 75.)
		let distance = before_center.distance(after_center); // TODO:                    Should be: 0.,               regression (#2688) causes it to be: 111.80339887498948

		assert!(
			distance < 1.,
			"Rectangle should maintain its viewport position after moving between transformed groups.\n\
			Before: {before_center:?}\n\
			After:  {after_center:?}\n\
			Dist:   {distance} (should be < 1)"
		);
	}

	// Grouping choreography transiently disconnects the stack wire, and the stored default for that connector
	// must stay an empty list rather than any value which materializes as a one-element phantom in the stack
	#[tokio::test]
	async fn grouping_adds_no_phantom_element_to_the_stack() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;

		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;

		let instrumented = editor.eval_graph_until_finished().await.unwrap();

		// The emptiness guards keep these assertions honest: a wrong `Output` type on `grab_all_input` yields no records at all, which would otherwise pass without checking anything
		let base_lengths: Vec<usize> = instrumented
			.grab_all_input::<graphene_std::graphic::extend::BaseInput, graphene_std::list::List<graphene_std::Graphic>>(&editor.runtime)
			.map(|base| base.len())
			.collect();
		assert!(!base_lengths.is_empty(), "Instrumentation should have recorded at least one stack base");
		assert!(base_lengths.iter().all(|&len| len == 0), "Every stack base should be empty, found lengths {base_lengths:?}");

		let news: Vec<graphene_std::list::Item<graphene_std::Graphic>> = instrumented
			.grab_all_input::<graphene_std::graphic::extend::NewInput, graphene_std::list::Item<graphene_std::Graphic>>(&editor.runtime)
			.collect();
		assert!(!news.is_empty(), "Instrumentation should have recorded at least one stacked element");
		let phantom_count = news.iter().filter(|new| matches!(new.element(), graphene_std::Graphic::None(_))).count();
		assert_eq!(phantom_count, 0, "No stacked element should be a phantom None graphic");
	}

	#[tokio::test]
	async fn converting_to_an_infinite_canvas_adds_a_locked_background_at_the_bottom() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewArtboard {
				id: NodeId::new(),
				location: DVec2::ZERO,
				dimensions: DVec2::splat(200.),
				background: Color::WHITE,
				clip: true,
			})
			.await;
		editor.draw_rect(0., 0., 100., 100.).await;

		editor.handle_message(DocumentMessage::RemoveArtboards).await;

		let document = editor.active_document();
		let network_interface = &document.network_interface;
		let root_layers: Vec<_> = LayerNodeIdentifier::ROOT_PARENT.children(document.metadata()).collect();
		assert!(root_layers.iter().all(|layer| !network_interface.is_artboard(&layer.to_node(), &[])), "No artboards should remain");
		assert_eq!(root_layers.len(), 2, "The artboard should become a plain layer above the background");
		assert_eq!(root_layers[0].children(document.metadata()).count(), 1, "The artboard's content should stay in its replacement layer");

		let background = root_layers[1].to_node();
		assert_eq!(network_interface.display_name(&background, &[]), "Background");
		assert!(network_interface.is_locked(&background, &[]), "The background should be locked");
	}

	/// Draws a rectangle between two positions, which are the same in the viewport and the document, then turns on snapping to grid lines 10 apart.
	async fn draw_rectangle_over_grid(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) -> LayerNodeIdentifier {
		editor.draw_rect(from.x, from.y, to.x, to.y).await;
		let rectangle = editor.get_selected_layer().await.expect("the drawn rectangle should be selected");
		assert_bounds(editor, rectangle, [from, to]);

		let state = &mut editor.active_document_mut().snapping_state;
		state.grid_snapping = true;
		state.grid.grid_type = GridType::Rectangular { spacing: DVec2::splat(10.) };

		rectangle
	}

	async fn nudge(editor: &mut EditorTestUtils, delta: DVec2) {
		editor
			.handle_message(DocumentMessage::NudgeSelectedLayers {
				delta_x: delta.x,
				delta_y: delta.y,
				resize: Key::Alt,
				resize_opposite: Key::Control,
			})
			.await;
	}

	fn assert_bounds(editor: &EditorTestUtils, layer: LayerNodeIdentifier, expected: [DVec2; 2]) {
		let [min, max] = editor.active_document().metadata().bounding_box_document(layer).expect("the layer should have a bounding box");
		let [expected_min, expected_max] = expected;
		assert!(
			min.distance(expected_min) < 1e-6 && max.distance(expected_max) < 1e-6,
			"the layer spans {min} to {max} rather than {expected_min} to {expected_max}"
		);
	}

	#[tokio::test]
	async fn a_nudge_with_grid_snapping_on_brings_the_leading_edge_to_the_next_grid_line() {
		let (from, to) = (DVec2::new(103., 32.), DVec2::new(163., 76.));
		let cases = [
			(DVec2::X, DVec2::new(7., 0.)),
			(DVec2::NEG_X, DVec2::new(-3., 0.)),
			(DVec2::Y, DVec2::new(0., 4.)),
			(DVec2::NEG_Y, DVec2::new(0., -2.)),
		];

		for (direction, moved) in cases {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let rectangle = draw_rectangle_over_grid(&mut editor, from, to).await;

			nudge(&mut editor, direction * NUDGE_AMOUNT).await;
			assert_bounds(&editor, rectangle, [from + moved, to + moved]);
		}
	}

	#[tokio::test]
	async fn a_nudge_from_a_grid_line_goes_on_to_the_following_one() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = draw_rectangle_over_grid(&mut editor, DVec2::new(103., 32.), DVec2::new(163., 76.)).await;

		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(110., 32.), DVec2::new(170., 76.)]);

		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(120., 32.), DVec2::new(180., 76.)]);
	}

	#[tokio::test]
	async fn a_big_nudge_with_grid_snapping_on_lands_ten_grid_lines_ahead() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = draw_rectangle_over_grid(&mut editor, DVec2::new(103., 32.), DVec2::new(163., 76.)).await;

		// The first line is at 170, so the tenth is at 260
		nudge(&mut editor, DVec2::new(BIG_NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(200., 32.), DVec2::new(260., 76.)]);
	}

	#[tokio::test]
	async fn a_big_nudge_lands_on_the_next_major_grid_line_while_a_plain_nudge_lands_on_the_next_minor_one() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = draw_rectangle_over_grid(&mut editor, DVec2::new(103., 32.), DVec2::new(163., 76.)).await;

		// Major lines 40 apart in four subdivisions put minor lines 10 apart
		let state = &mut editor.active_document_mut().snapping_state;
		state.grid.grid_type = GridType::Rectangular { spacing: DVec2::splat(40.) };
		state.grid.subdivisions = 4;

		// The leading edge at 163 comes to the minor line at 170
		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(110., 32.), DVec2::new(170., 76.)]);

		// Then to the major line at 200, and from there on to the one at 240
		nudge(&mut editor, DVec2::new(BIG_NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(140., 32.), DVec2::new(200., 76.)]);
		nudge(&mut editor, DVec2::new(BIG_NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(180., 32.), DVec2::new(240., 76.)]);

		// Going back, the leading edge at 180 comes to the major line at 160
		nudge(&mut editor, DVec2::new(-BIG_NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(160., 32.), DVec2::new(220., 76.)]);
	}

	#[tokio::test]
	async fn the_grid_toggle_only_shows_or_hides_the_grid_while_snapping_to_it_follows_its_own_option() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = draw_rectangle_over_grid(&mut editor, DVec2::new(103., 32.), DVec2::new(163., 76.)).await;
		let shown_and_snapping = |editor: &EditorTestUtils| {
			let state = &editor.active_document().snapping_state;
			(state.grid_visible, state.grid_snapping)
		};
		assert_eq!(shown_and_snapping(&editor), (false, true));

		editor.handle_message(DocumentMessage::ToggleGridVisibility).await;
		assert_eq!(shown_and_snapping(&editor), (true, true));
		editor.handle_message(DocumentMessage::GridVisibility { visible: false }).await;
		assert_eq!(shown_and_snapping(&editor), (false, true));

		// The hidden grid is still snapped to
		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(110., 32.), DVec2::new(170., 76.)]);

		// The shown grid is not snapped to once snapping to it is turned off
		editor.handle_message(DocumentMessage::ToggleGridVisibility).await;
		editor
			.handle_message(DocumentMessage::SetSnapping {
				closure: Some(|state| &mut state.grid_snapping),
				snapping_state: false,
			})
			.await;
		assert_eq!(shown_and_snapping(&editor), (true, false));
		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(111., 32.), DVec2::new(171., 76.)]);

		// Changing the grid's options leaves it hidden and snapping to it off
		editor.handle_message(DocumentMessage::GridVisibility { visible: false }).await;
		let options = editor.active_document().snapping_state.grid.clone();
		editor.handle_message(DocumentMessage::GridOptions { options }).await;
		assert_eq!(shown_and_snapping(&editor), (false, false));
	}

	#[tokio::test]
	async fn a_grid_origin_following_the_artboard_is_offset_from_the_top_left_corner_of_the_active_one() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let offset = DVec2::new(3., 5.);
		let effective_origin = |editor: &EditorTestUtils| editor.active_document().snapping_state.grid.effective_origin(editor.active_document());

		// With no artboard to follow, the origin is where it says
		let grid = &mut editor.active_document_mut().snapping_state.grid;
		(grid.origin, grid.origin_follows_artboard) = (offset, true);
		assert!(effective_origin(&editor).abs_diff_eq(offset, 1e-9));

		// A newly drawn artboard is selected, which makes it the one followed
		editor.drag_tool(ToolType::Artboard, 100., 50., 300., 250., ModifierKeys::empty()).await;
		assert!(effective_origin(&editor).abs_diff_eq(DVec2::new(103., 55.), 1e-9));
		editor.drag_tool(ToolType::Artboard, 400., 50., 600., 250., ModifierKeys::empty()).await;
		assert!(effective_origin(&editor).abs_diff_eq(DVec2::new(403., 55.), 1e-9));

		// A rectangle selected in the first artboard makes that artboard the one followed
		editor.draw_rect(115., 80., 145., 120.).await;
		let rectangle = editor.get_selected_layer().await.expect("the drawn rectangle should be selected");
		assert!(effective_origin(&editor).abs_diff_eq(DVec2::new(103., 55.), 1e-9));

		// With lines 10 apart from there, a nudge brings its leading edge from 145 to 153
		let state = &mut editor.active_document_mut().snapping_state;
		state.grid_snapping = true;
		state.grid.grid_type = GridType::Rectangular { spacing: DVec2::splat(10.) };
		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(123., 80.), DVec2::new(153., 120.)]);

		// Turned off, the origin is a document position again
		editor.active_document_mut().snapping_state.grid.origin_follows_artboard = false;
		assert!(effective_origin(&editor).abs_diff_eq(offset, 1e-9));
	}

	#[tokio::test]
	async fn a_diagonal_nudge_with_grid_snapping_on_brings_the_leading_edge_along_each_direction_to_its_next_grid_line() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = draw_rectangle_over_grid(&mut editor, DVec2::new(103., 32.), DVec2::new(163., 76.)).await;

		// The right side goes to the line at 170 and the bottom to the one at 80
		nudge(&mut editor, DVec2::splat(NUDGE_AMOUNT)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(110., 36.), DVec2::new(170., 80.)]);
	}

	#[tokio::test]
	async fn a_diagonal_nudge_on_a_turned_grid_moves_as_its_two_directions_would_one_after_the_other() {
		let (from, to) = (DVec2::new(103., 32.), DVec2::new(163., 76.));

		// On a turned grid, how far down the next line is depends on how far right the first move went
		let mut moved_bounds = Vec::new();
		for nudges in [vec![DVec2::splat(NUDGE_AMOUNT)], vec![DVec2::new(NUDGE_AMOUNT, 0.), DVec2::new(0., NUDGE_AMOUNT)]] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let rectangle = draw_rectangle_over_grid(&mut editor, from, to).await;
			editor.active_document_mut().snapping_state.grid.angle = 45.;

			for delta in nudges {
				nudge(&mut editor, delta).await;
			}
			moved_bounds.push(editor.active_document().metadata().bounding_box_document(rectangle).expect("the layer should have a bounding box"));
		}

		let ([diagonal_min, diagonal_max], [sequential_min, sequential_max]) = (moved_bounds[0], moved_bounds[1]);
		assert!(
			diagonal_min.distance(sequential_min) < 1e-6 && diagonal_max.distance(sequential_max) < 1e-6,
			"the diagonal nudge reaches {diagonal_min} to {diagonal_max} rather than {sequential_min} to {sequential_max}"
		);
	}

	#[tokio::test]
	async fn a_nudge_with_grid_snapping_or_all_snapping_off_moves_by_the_nudge_amount() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = draw_rectangle_over_grid(&mut editor, DVec2::new(103., 32.), DVec2::new(163., 76.)).await;

		editor.active_document_mut().snapping_state.grid_snapping = false;
		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(104., 32.), DVec2::new(164., 76.)]);

		let state = &mut editor.active_document_mut().snapping_state;
		(state.grid_snapping, state.snapping_enabled) = (true, false);
		nudge(&mut editor, DVec2::new(NUDGE_AMOUNT, 0.)).await;
		assert_bounds(&editor, rectangle, [DVec2::new(105., 32.), DVec2::new(165., 76.)]);
	}

	#[tokio::test]
	async fn remote_changes_that_neither_reconcile_nor_rebuild_are_kept_for_a_retry() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		let document = editor.active_document_mut();
		let storage = document.storage().expect("the document has a working copy").clone();
		document.history.set_storage(storage, Declarations::default());
		assert!(document.history.rebuild_interface().is_none(), "the registry should not convert without its declarations");

		document.pending_remote.rebuilt = true;
		document.apply_remote_changes(&mut VecDeque::new());
		assert!(document.pending_remote.rebuilt, "the changes should be kept when the interface could not be rebuilt");
	}

	/// Inserts an SVG the way a paste or an import does.
	fn insert_svg(svg: &str, name: Option<&str>) -> DocumentMessage {
		DocumentMessage::InsertSvg {
			name: name.map(String::from),
			svg: svg.to_string(),
			mouse: None,
			parent_and_insert_index: None,
			place_at_origin: false,
		}
	}

	#[tokio::test]
	async fn an_svg_that_fails_to_parse_leaves_the_history_alone() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 0);

		let broken_svg = insert_svg(r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"></svg>"#, Some("broken"));
		let (_, errors) = crate::test_utils::capture_logged_errors(|| editor.editor.handle_message(broken_svg));
		assert_eq!(editor.active_document().metadata().all_layers().count(), 0, "nothing should be imported");
		assert!(
			errors.is_empty(),
			"the failed import should touch nothing, such as by naming the layer it didn't make, but logged: {errors:#?}"
		);

		editor.handle_message(DocumentMessage::Redo).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 1, "redo should still bring back the rectangle");
	}

	#[tokio::test]
	async fn an_svg_that_fails_to_parse_between_two_layers_leaves_them_alone() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		for x in [0., 200., 400.] {
			editor.draw_rect(x, 0., x + 100., 100.).await;
		}
		editor.handle_message(DocumentMessage::Undo).await;
		let network_before = editor.active_document().document_network().clone();

		editor
			.handle_message(DocumentMessage::InsertSvg {
				name: None,
				svg: "<svg".to_string(),
				mouse: None,
				parent_and_insert_index: Some((LayerNodeIdentifier::ROOT_PARENT, 1)),
				place_at_origin: false,
			})
			.await;
		assert_eq!(editor.active_document().document_network(), &network_before);

		editor.handle_message(DocumentMessage::Redo).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 3, "redo should still bring back the rectangle");
	}

	#[tokio::test]
	async fn an_imported_svg_is_named_and_undone_in_one_step() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		editor
			.handle_message(insert_svg(r#"<svg xmlns="http://www.w3.org/2000/svg"><circle cx="50" cy="50" r="40" /></svg>"#, Some("circle")))
			.await;
		let layers: Vec<_> = editor.active_document().metadata().all_layers().collect();
		assert!(
			layers.iter().any(|layer| editor.active_document().network_interface.display_name(&layer.to_node(), &[]) == "circle"),
			"the imported SVG should be named after its file"
		);

		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 1, "one undo should remove the whole import");
	}
}
