use crate::messages::debug::utility_types::MessageLoggingVerbosity;
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::layout::utility_types::menu_sections::{MenuAvailability, edit_menu_sections, layer_menu_sections, select_menu_sections};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

#[derive(Debug, Clone, Default, ExtractField)]
pub struct MenuBarMessageHandler {
	pub availability: MenuAvailability,
	pub canvas_tilted: bool,
	pub canvas_flipped: bool,
	pub rulers_visible: bool,
	pub guides_visible: bool,
	pub guides_locked: bool,
	pub has_guides: bool,
	pub message_logging_verbosity: MessageLoggingVerbosity,
	pub data_panel_open: bool,
	pub collaboration_panel_open: bool,
	pub history_panel_open: bool,
	pub layers_panel_open: bool,
	pub inspector_open: bool,
	pub palette_open: bool,
	pub focus_document: bool,
}

#[message_handler_data]
impl MessageHandler<MenuBarMessage, ()> for MenuBarMessageHandler {
	fn process_message(&mut self, message: MenuBarMessage, responses: &mut VecDeque<Message>, _: ()) {
		match message {
			MenuBarMessage::SendLayout => {
				self.send_layout(responses, LayoutTarget::MenuBar);
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(MenuBarMessageDiscriminant;)
	}
}

impl LayoutHolder for MenuBarMessageHandler {
	fn layout(&self) -> Layout {
		let availability = &self.availability;
		let no_active_document = !availability.has_active_document;
		let node_graph_open = availability.node_graph_open;
		let has_selected_nodes = availability.has_selected_nodes;
		let has_selected_visible_layers = availability.has_selected_visible_layers;
		#[cfg(debug_assertions)]
		let message_logging_verbosity_off = self.message_logging_verbosity == MessageLoggingVerbosity::Off;
		#[cfg(debug_assertions)]
		let message_logging_verbosity_names = self.message_logging_verbosity == MessageLoggingVerbosity::Names;
		#[cfg(debug_assertions)]
		let message_logging_verbosity_contents = self.message_logging_verbosity == MessageLoggingVerbosity::Contents;

		let about = MenuListEntry::new("About Graphite…")
			.label({
				#[cfg(not(target_os = "macos"))]
				{
					"About Graphite…"
				}
				#[cfg(target_os = "macos")]
				{
					"About Graphite"
				}
			})
			.icon("GraphiteLogo")
			.on_commit(|_| DialogMessage::RequestAboutGraphiteDialog.into());
		let preferences = MenuListEntry::new("Preferences…")
			.label("Preferences…")
			.icon("Settings")
			.tooltip_shortcut(action_shortcut!(DialogMessageDiscriminant::RequestPreferencesDialog))
			.on_commit(|_| DialogMessage::RequestPreferencesDialog.into());

		let menu_bar_buttons = vec![
			#[cfg(not(target_os = "macos"))]
			TextButton::new("Graphite")
				.label("")
				.flush(true)
				.icon("GraphiteLogo")
				.on_commit(|_| FrontendMessage::TriggerVisitLink { url: "https://graphite.art".into() }.into())
				.widget_instance(),
			#[cfg(target_os = "macos")]
			TextButton::new("Graphite")
				.label("")
				.flush(true)
				.menu_list_children(vec![
					vec![about],
					vec![preferences],
					vec![
						MenuListEntry::new("Hide Graphite")
							.label("Hide Graphite")
							.tooltip_shortcut(action_shortcut!(AppWindowMessageDiscriminant::Hide))
							.on_commit(|_| AppWindowMessage::Hide.into()),
						MenuListEntry::new("Hide Others")
							.label("Hide Others")
							.tooltip_shortcut(action_shortcut!(AppWindowMessageDiscriminant::HideOthers))
							.on_commit(|_| AppWindowMessage::HideOthers.into()),
						MenuListEntry::new("Show All")
							.label("Show All")
							.tooltip_shortcut(action_shortcut!(AppWindowMessageDiscriminant::ShowAll))
							.on_commit(|_| AppWindowMessage::ShowAll.into()),
					],
					vec![
						MenuListEntry::new("Quit Graphite")
							.label("Quit Graphite")
							.tooltip_shortcut(action_shortcut!(AppWindowMessageDiscriminant::Close))
							.on_commit(|_| AppWindowMessage::Close.into()),
					],
				])
				.widget_instance(),
			TextButton::new("File")
				.label("File")
				.flush(true)
				.menu_list_children(vec![
					vec![
						MenuListEntry::new("New…")
							.label("New…")
							.icon("File")
							.on_commit(|_| DialogMessage::RequestNewDocumentDialog.into())
							.tooltip_shortcut(action_shortcut!(DialogMessageDiscriminant::RequestNewDocumentDialog)),
						MenuListEntry::new("Open…")
							.label("Open…")
							.icon("Folder")
							.tooltip_shortcut(action_shortcut!(IngestMessageDiscriminant::Open))
							.on_commit(|_| IngestMessage::Open.into()),
						MenuListEntry::new("Open Demo Artwork…")
							.label("Open Demo Artwork…")
							.icon("Image")
							.on_commit(|_| DialogMessage::RequestDemoArtworkDialog.into()),
					],
					vec![
						MenuListEntry::new("Close")
							.label("Close")
							.icon("Close")
							.tooltip_shortcut(action_shortcut!(PortfolioMessageDiscriminant::CloseActiveDocumentWithConfirmation))
							.on_commit(|_| PortfolioMessage::CloseActiveDocumentWithConfirmation.into())
							.disabled(no_active_document),
						MenuListEntry::new("Close All")
							.label("Close All")
							.icon("CloseAll")
							.tooltip_shortcut(action_shortcut!(PortfolioMessageDiscriminant::CloseAllDocumentsWithConfirmation))
							.on_commit(|_| PortfolioMessage::CloseAllDocumentsWithConfirmation.into())
							.disabled(no_active_document),
					],
					vec![
						MenuListEntry::new("Save")
							.label("Save")
							.icon("Save")
							.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SaveDocument))
							.on_commit(|_| DocumentMessage::SaveDocument.into())
							.disabled(no_active_document),
						#[cfg(not(target_family = "wasm"))]
						MenuListEntry::new("Save As…")
							.label("Save As…")
							.icon("Save")
							.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SaveDocumentAs))
							.on_commit(|_| DocumentMessage::SaveDocumentAs.into())
							.disabled(no_active_document),
					],
					vec![
						MenuListEntry::new("Import…")
							.label("Import…")
							.icon("FileImport")
							.tooltip_shortcut(action_shortcut!(IngestMessageDiscriminant::Import))
							.on_commit(|_| IngestMessage::Import.into())
							.disabled(no_active_document),
						MenuListEntry::new("Export…")
							.label("Export…")
							.icon("FileExport")
							.tooltip_shortcut(action_shortcut!(DialogMessageDiscriminant::RequestExportDialog))
							.on_commit(|_| DialogMessage::RequestExportDialog.into())
							.disabled(no_active_document),
					],
					#[cfg(not(target_os = "macos"))]
					vec![preferences],
				])
				.widget_instance(),
			TextButton::new("Edit").label("Edit").flush(true).menu_list_children(edit_menu_sections(availability)).widget_instance(),
			TextButton::new("Layer")
				.label("Layer")
				.flush(true)
				.menu_list_children(layer_menu_sections(availability))
				.widget_instance(),
			TextButton::new("Select")
				.label("Select")
				.flush(true)
				.menu_list_children(select_menu_sections(availability))
				.widget_instance(),
			TextButton::new("View")
				.label("View")
				.flush(true)
				.menu_list_children(vec![
					vec![
						MenuListEntry::new("Tilt")
							.label("Tilt")
							.icon("Tilt")
							.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::BeginCanvasTilt))
							.on_commit(|_| NavigationMessage::BeginCanvasTilt { was_dispatched_from_menu: true }.into())
							.disabled(no_active_document || node_graph_open),
						MenuListEntry::new("Reset Tilt")
							.label("Reset Tilt")
							.icon("TiltReset")
							.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasTiltSet))
							.on_commit(|_| NavigationMessage::CanvasTiltSet { angle_radians: 0.into() }.into())
							.disabled(no_active_document || node_graph_open || !self.canvas_tilted),
					],
					vec![
						MenuListEntry::new("Zoom In")
							.label("Zoom In")
							.icon("ZoomIn")
							.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasZoomIncrease))
							.on_commit(|_| NavigationMessage::CanvasZoomIncrease { center_on_mouse: false }.into())
							.disabled(no_active_document),
						MenuListEntry::new("Zoom Out")
							.label("Zoom Out")
							.icon("ZoomOut")
							.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasZoomDecrease))
							.on_commit(|_| NavigationMessage::CanvasZoomDecrease { center_on_mouse: false }.into())
							.disabled(no_active_document),
						MenuListEntry::new("Zoom to Selection")
							.label("Zoom to Selection")
							.icon("FrameSelected")
							.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::FitViewportToSelection))
							.on_commit(|_| NavigationMessage::FitViewportToSelection.into())
							.disabled(no_active_document || if node_graph_open { !has_selected_nodes } else { !has_selected_visible_layers }),
						MenuListEntry::new("Zoom to Fit")
							.label("Zoom to Fit")
							.icon("FrameAll")
							.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ZoomCanvasToFitAll))
							.on_commit(|_| DocumentMessage::ZoomCanvasToFitAll.into())
							.disabled(no_active_document),
						MenuListEntry::new("Zoom to 100%")
							.label("Zoom to 100%")
							.icon("Zoom1x")
							.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ZoomCanvasTo100Percent))
							.on_commit(|_| DocumentMessage::ZoomCanvasTo100Percent.into())
							.disabled(no_active_document),
						MenuListEntry::new("Zoom to 200%")
							.label("Zoom to 200%")
							.icon("Zoom2x")
							.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ZoomCanvasTo200Percent))
							.on_commit(|_| DocumentMessage::ZoomCanvasTo200Percent.into())
							.disabled(no_active_document),
					],
					vec![
						MenuListEntry::new("Flip")
							.label("Flip")
							.icon(if self.canvas_flipped { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(NavigationMessageDiscriminant::CanvasFlip))
							.on_commit(|_| NavigationMessage::CanvasFlip.into())
							.disabled(no_active_document || node_graph_open),
					],
					vec![
						MenuListEntry::new("Rulers")
							.label("Rulers")
							.icon(if self.rulers_visible { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(PortfolioMessageDiscriminant::ToggleRulers))
							.on_commit(|_| PortfolioMessage::ToggleRulers.into())
							.disabled(no_active_document || node_graph_open),
						MenuListEntry::new("Guides")
							.label("Guides")
							.icon(if self.guides_visible { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_description("Shows the guide lines dragged out of the rulers. Drag one back into the ruler running along it to delete it.")
							.tooltip_shortcut(action_shortcut!(GuideMessageDiscriminant::ToggleVisibility))
							.on_commit(|_| GuideMessage::ToggleVisibility.into())
							.disabled(no_active_document || node_graph_open),
						MenuListEntry::new("Lock Guides")
							.label("Lock Guides")
							.icon(if self.guides_locked { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_description("Keeps the guides from being moved, so pressing on one works on the artwork beneath it.")
							.tooltip_shortcut(action_shortcut!(GuideMessageDiscriminant::ToggleLocked))
							.on_commit(|_| GuideMessage::ToggleLocked.into())
							.disabled(no_active_document || node_graph_open),
						MenuListEntry::new("Clear Guides")
							.label("Clear Guides")
							.icon("Trash")
							.tooltip_description("Deletes every guide in the document.")
							.on_commit(|_| GuideMessage::DeleteAll.into())
							.disabled(no_active_document || node_graph_open || !self.has_guides),
					],
				])
				.widget_instance(),
			TextButton::new("Window")
				.label("Window")
				.flush(true)
				.menu_list_children(vec![
					vec![
						MenuListEntry::new("Fullscreen")
							.label("Fullscreen")
							.icon("FullscreenEnter")
							.tooltip_shortcut(action_shortcut!(AppWindowMessageDiscriminant::Fullscreen))
							.on_commit(|_| AppWindowMessage::Fullscreen.into()),
						MenuListEntry::new("Focus Document")
							.label("Focus Document")
							.icon(if self.focus_document { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(WorkspaceMessageDiscriminant::ToggleFocusDocument))
							.on_commit(|_| WorkspaceMessage::ToggleFocusDocument.into()),
					],
					vec![
						MenuListEntry::new("Reset Workspace")
							.label("Reset Workspace")
							.icon("Reset")
							.on_commit(|_| WorkspaceMessage::ResetWorkspaceLayout.into()),
					],
					vec![
						MenuListEntry::new("Inspector")
							.label("Inspector")
							.icon(if self.inspector_open { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(WorkspaceMessageDiscriminant::ToggleInspectorOpen))
							.on_commit(|_| WorkspaceMessage::ToggleInspectorOpen.into())
							.disabled(self.focus_document),
						MenuListEntry::new("Layers")
							.label("Layers")
							.icon(if self.layers_panel_open { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(WorkspaceMessageDiscriminant::ToggleLayersPanelOpen))
							.on_commit(|_| WorkspaceMessage::ToggleLayersPanelOpen.into())
							.disabled(self.focus_document),
						MenuListEntry::new("Palette")
							.label("Palette")
							.icon(if self.palette_open { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(WorkspaceMessageDiscriminant::TogglePalettePanelOpen))
							.on_commit(|_| WorkspaceMessage::TogglePalettePanelOpen.into())
							.disabled(self.focus_document),
						MenuListEntry::new("Data")
							.label("Data")
							.icon(if self.data_panel_open { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.tooltip_shortcut(action_shortcut!(WorkspaceMessageDiscriminant::ToggleDataPanelOpen))
							.on_commit(|_| WorkspaceMessage::ToggleDataPanelOpen.into())
							.disabled(self.focus_document),
						MenuListEntry::new("Collaboration")
							.label("Collaboration")
							.icon(if self.collaboration_panel_open { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.on_commit(|_| WorkspaceMessage::ToggleCollaborationPanelOpen.into())
							.disabled(self.focus_document),
						MenuListEntry::new("History")
							.label("History")
							.icon(if self.history_panel_open { "CheckboxChecked" } else { "CheckboxUnchecked" })
							.on_commit(|_| WorkspaceMessage::ToggleHistoryPanelOpen.into())
							.disabled(self.focus_document),
					],
				])
				.widget_instance(),
			TextButton::new("Help")
				.label("Help")
				.flush(true)
				.menu_list_children(vec![
					#[cfg(not(target_os = "macos"))]
					vec![about],
					vec![
						MenuListEntry::new("Donate to Graphite").label("Donate to Graphite").icon("Heart").on_commit(|_| {
							FrontendMessage::TriggerVisitLink {
								url: "https://graphite.art/donate/".into(),
							}
							.into()
						}),
						MenuListEntry::new("User Manual").label("User Manual").icon("UserManual").on_commit(|_| {
							FrontendMessage::TriggerVisitLink {
								url: "https://graphite.art/learn/".into(),
							}
							.into()
						}),
						MenuListEntry::new("Report a Bug").label("Report a Bug").icon("Bug").on_commit(|_| {
							FrontendMessage::TriggerVisitLink {
								url: "https://github.com/GraphiteEditor/Graphite/issues/new".into(),
							}
							.into()
						}),
						MenuListEntry::new("Visit on GitHub").label("Visit on GitHub").icon("Website").on_commit(|_| {
							FrontendMessage::TriggerVisitLink {
								url: "https://github.com/GraphiteEditor/Graphite".into(),
							}
							.into()
						}),
					],
					#[cfg(debug_assertions)]
					vec![MenuListEntry::new("Developer Debug").label("Developer Debug").icon("Code").children(vec![
						vec![
							MenuListEntry::new("Print Trace Logs")
								.label("Print Trace Logs")
								.icon(if log::max_level() == log::LevelFilter::Trace { "CheckboxChecked" } else { "CheckboxUnchecked" })
								.on_commit(|_| DebugMessage::ToggleTraceLogs.into()),
							MenuListEntry::new("Print Messages: Off")
								.label("Print Messages: Off")
								.icon(if message_logging_verbosity_off {
									#[cfg(not(target_os = "macos"))]
									{
										"SmallDot".to_string()
									}
									#[cfg(target_os = "macos")]
									{
										"CheckboxChecked".to_string()
									}
								} else { Default::default() })
								.tooltip_shortcut(action_shortcut!(DebugMessageDiscriminant::MessageOff))
								.on_commit(|_| DebugMessage::MessageOff.into()),
							MenuListEntry::new("Print Messages: Only Names")
								.label("Print Messages: Only Names")
								.icon(if message_logging_verbosity_names {
									#[cfg(not(target_os = "macos"))]
									{
										"SmallDot".to_string()
									}
									#[cfg(target_os = "macos")]
									{
										"CheckboxChecked".to_string()
									}
								} else { Default::default() })
								.tooltip_shortcut(action_shortcut!(DebugMessageDiscriminant::MessageNames))
								.on_commit(|_| DebugMessage::MessageNames.into()),
							MenuListEntry::new("Print Messages: Full Contents")
								.label("Print Messages: Full Contents")
								.icon(if message_logging_verbosity_contents {
									#[cfg(not(target_os = "macos"))]
									{
										"SmallDot".to_string()
									}
									#[cfg(target_os = "macos")]
									{
										"CheckboxChecked".to_string()
									}
								} else { Default::default() })
								.tooltip_shortcut(action_shortcut!(DebugMessageDiscriminant::MessageContents))
								.on_commit(|_| DebugMessage::MessageContents.into()),
						],
						vec![MenuListEntry::new("Trigger a Crash").label("Trigger a Crash").icon("Warning").on_commit(|_| panic!())],
					])],
				])
				.widget_instance(),
		];

		Layout(vec![LayoutGroup::row(menu_bar_buttons)])
	}
}
