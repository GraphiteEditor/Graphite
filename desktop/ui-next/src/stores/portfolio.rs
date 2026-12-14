use crate::utility_functions::widgets::patch_layout;
use graph_craft::document::NodeId;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::frontend::utility_types::DocumentInfo;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};
use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelEntry, LayerStructureEntry};
use graphite_editor::messages::portfolio::ingest::utility_types::IngestAction;
use graphite_editor::messages::portfolio::utility_types::WorkspacePanelLayout;
use graphite_editor::messages::prelude::Message;
use graphite_wasm_wrapper::EditorCommand;
use std::collections::{HashMap, HashSet};

static DEMO_ARTWORK: &[(&str, &[u8])] = &[
	("changing-seasons.graphite", include_bytes!("../../../../demo-artwork/changing-seasons.graphite")),
	("isometric-fountain.graphite", include_bytes!("../../../../demo-artwork/isometric-fountain.graphite")),
	("marbled-mandelbrot.graphite", include_bytes!("../../../../demo-artwork/marbled-mandelbrot.graphite")),
	("painted-dreams.graphite", include_bytes!("../../../../demo-artwork/painted-dreams.graphite")),
	("parametric-dunescape.graphite", include_bytes!("../../../../demo-artwork/parametric-dunescape.graphite")),
	("procedural-string-lights.graphite", include_bytes!("../../../../demo-artwork/procedural-string-lights.graphite")),
	("red-dress.graphite", include_bytes!("../../../../demo-artwork/red-dress.graphite")),
	("valley-of-spires.graphite", include_bytes!("../../../../demo-artwork/valley-of-spires.graphite")),
];

#[derive(Default)]
pub(crate) struct PortfolioStore {
	pub documents: Vec<DocumentInfo>,
	pub active_document_index: usize,
	pub panel_layout: WorkspacePanelLayout,
	pub layer_cache: HashMap<NodeId, LayerPanelEntry>,
	pub layer_structure: Vec<LayerStructureEntry>,
	pub layer_structure_generation: u64,
	layers_with_details: HashSet<NodeId>,

	pub welcome_screen_buttons_layout: Layout,
	pub inspector_layout: Layout,
	pub data_panel_layout: Layout,
	pub data_panel_context_layout: Layout,
	pub data_panel_path_layout: Layout,
	pub collaboration_panel_layout: Layout,
	pub layers_panel_control_bar_left_layout: Layout,
	pub layers_panel_bottom_bar_left_layout: Layout,
	pub layers_panel_bottom_bar_right_layout: Layout,
}

impl PortfolioStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::UpdateOpenDocumentsList { open_documents } => {
				self.documents = open_documents;
				if self.documents.is_empty() {
					self.active_document_index = 0;
				}
			}
			FrontendMessage::UpdateActiveDocument { document_id } => {
				self.active_document_index = self.documents.iter().position(|document| document.id == document_id).unwrap_or(0);
			}
			FrontendMessage::UpdateWorkspacePanelLayout { panel_layout } => self.panel_layout = panel_layout,
			FrontendMessage::UpdateDocumentLayerStructure { layer_structure } if self.layer_structure != layer_structure => {
				self.layer_structure = layer_structure;
				self.layer_structure_generation += 1;
			}
			FrontendMessage::UpdateDocumentLayerDetails { data } if self.layers_with_details.contains(&data.id) => {
				self.layer_cache.insert(data.id, data);
			}
			FrontendMessage::UpdateDocumentLayerStructure { .. } | FrontendMessage::UpdateDocumentLayerDetails { .. } => {}
			message => return Some(message),
		}
		None
	}

	pub(crate) fn retain_layer_details(&mut self, layers: HashSet<NodeId>, other_document: bool) {
		self.layer_cache.retain(|id, _| !other_document && layers.contains(id));
		self.layers_with_details = layers;
	}

	pub(crate) fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) -> Result<(), Vec<WidgetDiff>> {
		let layout = match target {
			LayoutTarget::WelcomeScreenButtons => &mut self.welcome_screen_buttons_layout,
			LayoutTarget::Inspector => &mut self.inspector_layout,
			LayoutTarget::DataPanel => &mut self.data_panel_layout,
			LayoutTarget::DataPanelContext => &mut self.data_panel_context_layout,
			LayoutTarget::DataPanelPath => &mut self.data_panel_path_layout,
			LayoutTarget::CollaborationPanel => &mut self.collaboration_panel_layout,
			LayoutTarget::LayersPanelControlLeftBar => &mut self.layers_panel_control_bar_left_layout,
			LayoutTarget::LayersPanelBottomLeftBar => &mut self.layers_panel_bottom_bar_left_layout,
			LayoutTarget::LayersPanelBottomRightBar => &mut self.layers_panel_bottom_bar_right_layout,
			_ => return Err(diff),
		};
		patch_layout(layout, diff);
		Ok(())
	}
}

pub(crate) fn handle_message(message: FrontendMessage, commands: &mut Vec<Message>) -> Option<FrontendMessage> {
	match message {
		FrontendMessage::TriggerFetchAndOpenDocument { filename, .. } => {
			let Some((_, data)) = DEMO_ARTWORK.iter().find(|(name, _)| *name == filename) else {
				commands.push(
					EditorCommand::ErrorDialog {
						title: "Failed to open document".to_string(),
						description: format!("The demo artwork \"{filename}\" isn't part of this build."),
					}
					.into(),
				);
				return None;
			};
			commands.push(
				EditorCommand::IngestPicked {
					name: filename,
					mime_type: String::new(),
					data: data.to_vec(),
					action: IngestAction::OpenUnique,
				}
				.into(),
			);
		}
		message => return Some(message),
	}
	None
}
