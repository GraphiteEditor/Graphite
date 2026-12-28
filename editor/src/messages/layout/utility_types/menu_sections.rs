//! Menu sections shared by the menu bar and the context menus that offer the same actions, so both stay in step.

use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::misc::{AlignAggregate, AlignAxis, FlipAxis, GroupFolderType};
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::utility_functions::make_path_editable_is_allowed;
use graphene_std::vector::misc::BooleanOperation;

/// What the active document and its selection allow, which decides the entries a menu offers or disables.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MenuAvailability {
	pub has_active_document: bool,
	pub node_graph_open: bool,
	pub has_artboards: bool,
	pub has_selected_nodes: bool,
	pub has_selected_layers: bool,
	pub has_selected_visible_layers: bool,
	pub has_selected_visible_and_unlocked_layers: bool,
	pub has_selected_groups: bool,
	/// Whether every clippable selected layer is already clipped, or `None` if none of the selected layers can be clipped.
	pub selected_layers_all_clipped: Option<bool>,
	/// Whether there are document steps to undo and redo.
	pub has_document_history: (bool, bool),
	/// Whether there are selections to step back and forward to.
	pub has_selection_history: (bool, bool),
	pub make_path_editable_is_allowed: bool,
}

impl MenuAvailability {
	pub fn new(portfolio: &mut PortfolioMessageHandler) -> Self {
		let Some(document) = portfolio.active_document_id.and_then(|document_id| portfolio.documents.get_mut(&document_id)) else {
			return Self::default();
		};
		Self::from_document(document)
	}

	pub fn from_document(document: &mut DocumentMessageHandler) -> Self {
		let selected_nodes = document.network_interface.selected_nodes_in_nested_network(document.selection_network_path()).unwrap_or_default();
		let network_interface = &document.network_interface;
		let layer_metadata = document.metadata();
		let metadata = &network_interface.document_network_metadata().persistent_metadata;

		// Layers only exist in the document network, so a selection inside a subgraph has none
		let in_document_network = document.selection_network_path().is_empty();

		let mut state = Self {
			has_active_document: true,
			node_graph_open: document.is_graph_overlay_open(),
			has_artboards: LayerNodeIdentifier::ROOT_PARENT
				.children(layer_metadata)
				.any(|layer| network_interface.is_artboard(&layer.to_node(), &[])),
			has_selected_nodes: selected_nodes.selected_nodes().next().is_some(),
			has_selected_layers: in_document_network && selected_nodes.selected_layers(layer_metadata).next().is_some(),
			has_selected_visible_layers: in_document_network && selected_nodes.selected_visible_layers(network_interface).next().is_some(),
			has_selected_visible_and_unlocked_layers: in_document_network && selected_nodes.selected_visible_and_unlocked_layers(network_interface).next().is_some(),
			has_selected_groups: in_document_network
				&& selected_nodes
					.selected_layers(layer_metadata)
					.any(|layer| layer.has_children(layer_metadata) && !network_interface.is_artboard(&layer.to_node(), &[])),
			selected_layers_all_clipped: if in_document_network { document.selected_layers_all_clipped() } else { None },
			has_document_history: (document.can_undo(), document.can_redo()),
			has_selection_history: (!metadata.selection_undo_history.is_empty(), !metadata.selection_redo_history.is_empty()),
			make_path_editable_is_allowed: false,
		};
		state.make_path_editable_is_allowed = in_document_network && make_path_editable_is_allowed(&mut document.network_interface).is_some();
		state
	}
}

/// The Edit menu's sections: history, the clipboard, and duplicating or deleting the selection.
pub fn edit_menu_sections(availability: &MenuAvailability) -> MenuListEntrySections {
	vec![
		history_section(availability),
		clipboard_section(availability),
		duplicate_delete_section(availability),
		infinite_canvas_section(availability),
	]
}

/// Undo and Redo.
pub fn history_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;

	vec![
		MenuListEntry::new("Undo")
			.label("Undo")
			.icon("HistoryUndo")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::Undo))
			.on_commit(|_| DocumentMessage::Undo.into())
			.disabled(no_active_document || !availability.has_document_history.0),
		MenuListEntry::new("Redo")
			.label("Redo")
			.icon("HistoryRedo")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::Redo))
			.on_commit(|_| DocumentMessage::Redo.into())
			.disabled(no_active_document || !availability.has_document_history.1),
	]
}

/// Cut, Copy and Paste, acting on whatever the selection is about: selected text, the Path tool's points, or else the selected layers and nodes.
pub fn clipboard_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	clipboard_entries(availability, || ClipboardMessage::Cut.into(), || ClipboardMessage::Copy.into())
}

/// Cut and Copy for the selected layers and nodes even while the Path tool is editing points, as a menu about layers offers them, and Paste.
pub fn layers_clipboard_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	clipboard_entries(availability, || ClipboardMessage::CutLayers.into(), || ClipboardMessage::CopyLayers.into())
}

fn clipboard_entries(availability: &MenuAvailability, cut: fn() -> Message, copy: fn() -> Message) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_nodes = availability.has_selected_nodes;

	vec![
		MenuListEntry::new("Cut")
			.label("Cut")
			.icon("Cut")
			.tooltip_shortcut(action_shortcut!(ClipboardMessageDiscriminant::Cut))
			.on_commit(move |_| cut())
			.disabled(no_active_document || !has_selected_nodes),
		MenuListEntry::new("Copy")
			.label("Copy")
			.icon("Copy")
			.tooltip_shortcut(action_shortcut!(ClipboardMessageDiscriminant::Copy))
			.on_commit(move |_| copy())
			.disabled(no_active_document || !has_selected_nodes),
		MenuListEntry::new("Paste")
			.label("Paste")
			.icon("Paste")
			.tooltip_shortcut(action_shortcut!(ClipboardMessageDiscriminant::Paste))
			.on_commit(|_| ClipboardMessage::Paste.into())
			.disabled(no_active_document),
	]
}

/// Duplicate and Delete the selection.
pub fn duplicate_delete_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_nodes = availability.has_selected_nodes;

	vec![
		MenuListEntry::new("Duplicate")
			.label("Duplicate")
			.icon("Copy")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::DuplicateSelectedLayers))
			.on_commit(|_| DocumentMessage::DuplicateSelectedLayers.into())
			.disabled(no_active_document || !has_selected_nodes),
		MenuListEntry::new("Delete")
			.label("Delete")
			.icon("Trash")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::DeleteSelectedLayers))
			.on_commit(|_| DocumentMessage::DeleteSelectedLayers.into())
			.disabled(no_active_document || !has_selected_nodes),
	]
}

/// Convert to Infinite Canvas.
pub fn infinite_canvas_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_artboards = availability.has_artboards;

	vec![
		MenuListEntry::new("Convert to Infinite Canvas")
			.label("Convert to Infinite Canvas")
			.icon("Artboard")
			.on_commit(|_| DocumentMessage::RemoveArtboards.into())
			.disabled(no_active_document || !has_artboards),
	]
}

/// The sections of a context menu about the selected layers, as a right-click on one in the Layers panel or the viewport shows.
pub fn selected_layers_sections(availability: &MenuAvailability) -> MenuListEntrySections {
	vec![
		layers_clipboard_section(availability),
		duplicate_delete_section(availability),
		group_section(availability),
		clipping_mask_section(availability),
		visibility_section(availability),
		arrange_section(availability),
		path_section(availability),
	]
}

/// The Layer menu's sections, acting on the selected layers.
pub fn layer_menu_sections(availability: &MenuAvailability) -> MenuListEntrySections {
	vec![
		new_layer_section(availability),
		group_section(availability),
		clipping_mask_section(availability),
		visibility_section(availability),
		transform_section(availability),
		arrange_section(availability),
		path_section(availability),
	]
}

/// New layer.
pub fn new_layer_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;

	vec![
		MenuListEntry::new("New")
			.label("New")
			.icon("NewLayer")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::CreateEmptyFolder))
			.on_commit(|_| DocumentMessage::CreateEmptyFolder.into())
			.disabled(no_active_document),
	]
}

/// Group and Ungroup the selected layers.
pub fn group_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_layers = availability.has_selected_layers;
	let has_selected_groups = availability.has_selected_groups;

	vec![
		MenuListEntry::new("Group")
			.label("Group")
			.icon("Folder")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::GroupSelectedLayers))
			.on_commit(|_| {
				DocumentMessage::GroupSelectedLayers {
					group_folder_type: GroupFolderType::Layer,
				}
				.into()
			})
			.disabled(no_active_document || !has_selected_layers),
		MenuListEntry::new("Ungroup")
			.label("Ungroup")
			.icon("FolderOpen")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::UngroupSelectedLayers))
			.on_commit(|_| DocumentMessage::UngroupSelectedLayers.into())
			.disabled(no_active_document || !has_selected_groups),
	]
}

/// Make or Release Clipping Mask on the selected layers.
pub fn clipping_mask_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let selected_layers_all_clipped = availability.selected_layers_all_clipped;

	let all_clipped = selected_layers_all_clipped == Some(true);
	let label = if all_clipped { "Release Clipping Mask" } else { "Make Clipping Mask" };

	vec![
		MenuListEntry::new(label)
			.label(label)
			.icon(if all_clipped { "Remove" } else { "Clipped" })
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSelectedClipMode))
			.on_commit(|_| DocumentMessage::ToggleSelectedClipMode.into())
			.disabled(no_active_document || selected_layers_all_clipped.is_none()),
	]
}

/// Hide/Show and Lock/Unlock the selected layers.
pub fn visibility_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_layers = availability.has_selected_layers;

	vec![
		hide_show_entry(availability),
		MenuListEntry::new("Lock/Unlock")
			.label("Lock/Unlock")
			.icon("PadlockLocked")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSelectedLocked))
			.on_commit(|_| DocumentMessage::ToggleSelectedLocked.into())
			.disabled(no_active_document || !has_selected_layers),
	]
}

/// Hide/Show for the selected layers and nodes.
pub fn hide_show_entry(availability: &MenuAvailability) -> MenuListEntry {
	MenuListEntry::new("Hide/Show")
		.label("Hide/Show")
		.icon("EyeHide")
		.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::ToggleSelectedVisibility))
		.on_commit(|_| DocumentMessage::ToggleSelectedVisibility.into())
		.disabled(!availability.has_active_document || !availability.has_selected_nodes)
}

/// Grab, Rotate and Scale the selected layers.
pub fn transform_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let node_graph_open = availability.node_graph_open;
	let has_selected_visible_and_unlocked_layers = availability.has_selected_visible_and_unlocked_layers;

	vec![
		MenuListEntry::new("Grab")
			.label("Grab")
			.icon("TransformationGrab")
			.tooltip_shortcut(action_shortcut!(TransformLayerMessageDiscriminant::BeginGrab))
			.on_commit(|_| TransformLayerMessage::BeginGrab.into())
			.disabled(no_active_document || node_graph_open || !has_selected_visible_and_unlocked_layers),
		MenuListEntry::new("Rotate")
			.label("Rotate")
			.icon("TransformationRotate")
			.tooltip_shortcut(action_shortcut!(TransformLayerMessageDiscriminant::BeginRotate))
			.on_commit(|_| TransformLayerMessage::BeginRotate.into())
			.disabled(no_active_document || node_graph_open || !has_selected_visible_and_unlocked_layers),
		MenuListEntry::new("Scale")
			.label("Scale")
			.icon("TransformationScale")
			.tooltip_shortcut(action_shortcut!(TransformLayerMessageDiscriminant::BeginScale))
			.on_commit(|_| TransformLayerMessage::BeginScale.into())
			.disabled(no_active_document || node_graph_open || !has_selected_visible_and_unlocked_layers),
	]
}

/// Submenus to arrange, align, flip, turn and combine the selected layers.
pub fn arrange_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_layers = availability.has_selected_layers;
	let has_selected_visible_and_unlocked_layers = availability.has_selected_visible_and_unlocked_layers;

	vec![
		MenuListEntry::new("Arrange")
			.label("Arrange")
			.icon("StackHollow")
			.disabled(no_active_document || !has_selected_layers)
			.children(vec![
				vec![
					MenuListEntry::new("Raise To Front")
						.label("Raise To Front")
						.icon("Stack")
						.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectedLayersRaiseToFront))
						.on_commit(|_| DocumentMessage::SelectedLayersRaiseToFront.into())
						.disabled(no_active_document || !has_selected_layers),
					MenuListEntry::new("Raise")
						.label("Raise")
						.icon("StackRaise")
						.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectedLayersRaise))
						.on_commit(|_| DocumentMessage::SelectedLayersRaise.into())
						.disabled(no_active_document || !has_selected_layers),
					MenuListEntry::new("Lower")
						.label("Lower")
						.icon("StackLower")
						.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectedLayersLower))
						.on_commit(|_| DocumentMessage::SelectedLayersLower.into())
						.disabled(no_active_document || !has_selected_layers),
					MenuListEntry::new("Lower to Back")
						.label("Lower to Back")
						.icon("StackBottom")
						.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectedLayersLowerToBack))
						.on_commit(|_| DocumentMessage::SelectedLayersLowerToBack.into())
						.disabled(no_active_document || !has_selected_layers),
				],
				vec![
					MenuListEntry::new("Reverse")
						.label("Reverse")
						.icon("StackReverse")
						.on_commit(|_| DocumentMessage::SelectedLayersReverse.into())
						.disabled(no_active_document || !has_selected_layers),
				],
			]),
		MenuListEntry::new("Align")
			.label("Align")
			.icon("AlignVerticalCenter")
			.disabled(no_active_document || !has_selected_visible_and_unlocked_layers)
			.children(vec![
				vec![
					MenuListEntry::new("Align Left")
						.label("Align Left")
						.icon("AlignLeft")
						.on_commit(|_| {
							DocumentMessage::AlignSelectedLayers {
								axis: AlignAxis::X,
								aggregate: AlignAggregate::Min,
							}
							.into()
						})
						.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
					MenuListEntry::new("Align Horizontal Center")
						.label("Align Horizontal Center")
						.icon("AlignHorizontalCenter")
						.on_commit(|_| {
							DocumentMessage::AlignSelectedLayers {
								axis: AlignAxis::X,
								aggregate: AlignAggregate::Center,
							}
							.into()
						})
						.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
					MenuListEntry::new("Align Right")
						.label("Align Right")
						.icon("AlignRight")
						.on_commit(|_| {
							DocumentMessage::AlignSelectedLayers {
								axis: AlignAxis::X,
								aggregate: AlignAggregate::Max,
							}
							.into()
						})
						.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
				],
				vec![
					MenuListEntry::new("Align Top")
						.label("Align Top")
						.icon("AlignTop")
						.on_commit(|_| {
							DocumentMessage::AlignSelectedLayers {
								axis: AlignAxis::Y,
								aggregate: AlignAggregate::Min,
							}
							.into()
						})
						.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
					MenuListEntry::new("Align Vertical Center")
						.label("Align Vertical Center")
						.icon("AlignVerticalCenter")
						.on_commit(|_| {
							DocumentMessage::AlignSelectedLayers {
								axis: AlignAxis::Y,
								aggregate: AlignAggregate::Center,
							}
							.into()
						})
						.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
					MenuListEntry::new("Align Bottom")
						.label("Align Bottom")
						.icon("AlignBottom")
						.on_commit(|_| {
							DocumentMessage::AlignSelectedLayers {
								axis: AlignAxis::Y,
								aggregate: AlignAggregate::Max,
							}
							.into()
						})
						.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
				],
			]),
		MenuListEntry::new("Flip")
			.label("Flip")
			.icon("FlipVertical")
			.disabled(no_active_document || !has_selected_visible_and_unlocked_layers)
			.children(vec![vec![
				MenuListEntry::new("Flip Horizontal")
					.label("Flip Horizontal")
					.icon("FlipHorizontal")
					.on_commit(|_| DocumentMessage::FlipSelectedLayers { flip_axis: FlipAxis::X }.into())
					.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
				MenuListEntry::new("Flip Vertical")
					.label("Flip Vertical")
					.icon("FlipVertical")
					.on_commit(|_| DocumentMessage::FlipSelectedLayers { flip_axis: FlipAxis::Y }.into())
					.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
			]]),
		MenuListEntry::new("Turn")
			.label("Turn")
			.icon("TurnPositive90")
			.disabled(no_active_document || !has_selected_visible_and_unlocked_layers)
			.children(vec![vec![
				MenuListEntry::new("Turn -90°")
					.label("Turn -90°")
					.icon("TurnNegative90")
					.on_commit(|_| DocumentMessage::RotateSelectedLayers { degrees: -90. }.into())
					.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
				MenuListEntry::new("Turn 90°")
					.label("Turn 90°")
					.icon("TurnPositive90")
					.on_commit(|_| DocumentMessage::RotateSelectedLayers { degrees: 90. }.into())
					.disabled(no_active_document || !has_selected_visible_and_unlocked_layers),
			]]),
		MenuListEntry::new("Boolean")
			.label("Boolean")
			.icon("BooleanSubtractFront")
			.disabled(no_active_document || !has_selected_layers)
			.children(vec![vec![
				MenuListEntry::new("Union")
					.label("Union")
					.icon("BooleanUnion")
					.on_commit(|_| {
						let group_folder_type = GroupFolderType::BooleanOperation(BooleanOperation::Union);
						DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
					})
					.disabled(no_active_document || !has_selected_layers),
				MenuListEntry::new("Subtract Front")
					.label("Subtract Front")
					.icon("BooleanSubtractFront")
					.on_commit(|_| {
						let group_folder_type = GroupFolderType::BooleanOperation(BooleanOperation::SubtractFront);
						DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
					})
					.disabled(no_active_document || !has_selected_layers),
				MenuListEntry::new("Subtract Back")
					.label("Subtract Back")
					.icon("BooleanSubtractBack")
					.on_commit(|_| {
						let group_folder_type = GroupFolderType::BooleanOperation(BooleanOperation::SubtractBack);
						DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
					})
					.disabled(no_active_document || !has_selected_layers),
				MenuListEntry::new("Intersect")
					.label("Intersect")
					.icon("BooleanIntersect")
					.on_commit(|_| {
						let group_folder_type = GroupFolderType::BooleanOperation(BooleanOperation::Intersect);
						DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
					})
					.disabled(no_active_document || !has_selected_layers),
				MenuListEntry::new("Difference")
					.label("Difference")
					.icon("BooleanDifference")
					.on_commit(|_| {
						let group_folder_type = GroupFolderType::BooleanOperation(BooleanOperation::Difference);
						DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
					})
					.disabled(no_active_document || !has_selected_layers),
			]]),
		MenuListEntry::new("Blend")
			.label("Blend")
			.icon("InterpolationBlend")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::BlendSelectedLayers))
			.on_commit(|_| DocumentMessage::BlendSelectedLayers.into())
			.disabled(no_active_document || !has_selected_layers),
		MenuListEntry::new("Morph")
			.label("Morph")
			.icon("InterpolationMorph")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::MorphSelectedLayers))
			.on_commit(|_| DocumentMessage::MorphSelectedLayers.into())
			.disabled(no_active_document || !has_selected_layers),
	]
}

/// Make Path Editable and Expand Fill/Stroke.
pub fn path_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_layers = availability.has_selected_layers;
	let make_path_editable_is_allowed = availability.make_path_editable_is_allowed;

	vec![
		MenuListEntry::new("Make Path Editable")
			.label("Make Path Editable")
			.icon("Path")
			.on_commit(|_| NodeGraphMessage::AddPathNode.into())
			.disabled(!make_path_editable_is_allowed),
		MenuListEntry::new("Expand Fill/Stroke")
			.label("Expand Fill/Stroke")
			.icon("ExpandFillStroke")
			.on_commit(|_| DocumentMessage::ExpandFillStrokeOnSelectedLayers.into())
			.disabled(no_active_document || !has_selected_layers),
	]
}

/// The Select menu's sections, changing which layers are selected.
pub fn select_menu_sections(availability: &MenuAvailability) -> MenuListEntrySections {
	vec![select_all_section(availability), selection_history_section(availability)]
}

/// Select All, Deselect All and Select Parent.
pub fn select_all_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let no_active_document = !availability.has_active_document;
	let has_selected_nodes = availability.has_selected_nodes;
	let has_selected_layers = availability.has_selected_layers;

	vec![
		MenuListEntry::new("Select All")
			.label("Select All")
			.icon("SelectAll")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectAllLayers))
			.on_commit(|_| DocumentMessage::SelectAllLayers.into())
			.disabled(no_active_document),
		MenuListEntry::new("Deselect All")
			.label("Deselect All")
			.icon("DeselectAll")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::DeselectAllLayers))
			.on_commit(|_| DocumentMessage::DeselectAllLayers.into())
			.disabled(no_active_document || !has_selected_nodes),
		MenuListEntry::new("Select Parent")
			.label("Select Parent")
			.icon("SelectParent")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectParentLayer))
			.on_commit(|_| DocumentMessage::SelectParentLayer.into())
			.disabled(no_active_document || !has_selected_layers),
	]
}

/// Step back and forward through earlier selections.
pub fn selection_history_section(availability: &MenuAvailability) -> Vec<MenuListEntry> {
	let has_selection_history = availability.has_selection_history;

	vec![
		MenuListEntry::new("Previous Selection")
			.label("Previous Selection")
			.icon("HistoryUndo")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectionStepBack))
			.on_commit(|_| DocumentMessage::SelectionStepBack.into())
			.disabled(!has_selection_history.0),
		MenuListEntry::new("Next Selection")
			.label("Next Selection")
			.icon("HistoryRedo")
			.tooltip_shortcut(action_shortcut!(DocumentMessageDiscriminant::SelectionStepForward))
			.on_commit(|_| DocumentMessage::SelectionStepForward.into())
			.disabled(!has_selection_history.1),
	]
}
