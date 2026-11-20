//! Commands that JS can call on the editor. Each function maps its arguments to a `Message`. On web the generated
//! stub dispatches it directly, on native the arguments are sent as an `EditorCommand` and the same body runs in
//! the editor process.

#![allow(clippy::too_many_arguments)]
#[cfg(target_family = "wasm")]
use crate::editor_wrapper::EditorWrapper;
use graphite_proc_macros::editor_commands;
use serde::{Deserialize, Serialize};
#[cfg(target_family = "wasm")]
use tsify::Ts;
use tsify::Tsify;
#[cfg(target_family = "wasm")]
use wasm_bindgen::prelude::*;

#[editor_commands]
mod editor_commands {
	use crate::helpers::translate_key;
	use editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
	use editor::messages::input_mapper::utility_types::pointer::{EditorPointerState, ScrollDelta};
	use editor::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
	use editor::messages::portfolio::document::node_graph::graph_ui::GraphName;
	use editor::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
	use editor::messages::portfolio::document::utility_types::network_interface::NetworkConnectorKey;
	use editor::messages::portfolio::ingest::utility_types::DataTransferItem;
	use editor::messages::portfolio::utility_types::PanelGroupId;
	use editor::messages::prelude::*;
	use editor::messages::tool::tool_messages::tool_prelude::{DroppedFile, WidgetId};
	use graph_craft::document::NodeId;
	use graphene_std::raster::color::Color;
	use graphene_std::vector::style::FillChoice;
	use std::path::PathBuf;

	/// Re-sends all UI layouts to the frontend. Called during HMR re-mounts when the frontend has lost its layout state.
	fn resend_all_layouts() -> Message {
		LayoutMessage::ResendAllLayouts.into()
	}

	/// First message of a session, sent once the frontend is ready
	fn init_portfolio() -> Message {
		PortfolioMessage::Init.into()
	}

	/// Per-frame tick: advances the animation clock and broadcasts the animation frame event
	fn animation_frame(timestamp: u64) -> Message {
		Message::Batched {
			messages: Box::new([
				InputPreprocessorMessage::CurrentTime { timestamp }.into(),
				AnimationMessage::IncrementFrameCounter.into(),
				// Used by auto-panning, but this could possibly be refactored in the future, see:
				// <https://github.com/GraphiteEditor/Graphite/pull/2562#discussion_r2041102786>
				BroadcastMessage::TriggerEvent(EventMessage::AnimationFrame).into(),
			]),
		}
	}

	fn auto_save_all_documents() -> Message {
		PortfolioMessage::AutoSaveAllDocuments.into()
	}

	fn app_window_direct_input(enabled: bool) -> Message {
		AppWindowMessage::DirectInput { enabled }.into()
	}

	/// Start Pointer Lock
	fn app_window_pointer_lock() -> Message {
		AppWindowMessage::PointerLock.into()
	}

	/// Minimizes the application window to the taskbar or dock
	fn app_window_minimize() -> Message {
		AppWindowMessage::Minimize.into()
	}

	/// Toggles minimizing or restoring down the application window
	fn app_window_maximize() -> Message {
		AppWindowMessage::Maximize.into()
	}

	fn app_window_fullscreen() -> Message {
		AppWindowMessage::Fullscreen.into()
	}

	/// Closes the application window
	fn app_window_close() -> Message {
		AppWindowMessage::Close.into()
	}

	/// Drag the application window
	fn app_window_drag() -> Message {
		AppWindowMessage::Drag.into()
	}

	/// Displays a dialog with an error message
	fn error_dialog(title: String, description: String) -> Message {
		DialogMessage::DisplayDialogError { title, description }.into()
	}

	/// Update the value of a given UI widget, but don't commit it to the history (unless `commit_layout()` is called, which handles that)
	fn widget_value_update(layout_target: Ts<LayoutTarget>, widget_id: u64, value: Ts<Any>, resend_widget: bool) -> Message {
		let widget_id = WidgetId(widget_id);
		let update = LayoutMessage::WidgetValueUpdate {
			layout_target,
			widget_id,
			value: value.cast(),
		};
		if resend_widget {
			Message::Batched {
				messages: Box::new([update.into(), LayoutMessage::ResendActiveWidget { layout_target, widget_id }.into()]),
			}
		} else {
			update.into()
		}
	}

	/// Commit the value of a given UI widget to the history
	fn widget_value_commit(layout_target: Ts<LayoutTarget>, widget_id: u64, value: Ts<Any>) -> Message {
		LayoutMessage::WidgetValueCommit {
			layout_target,
			widget_id: WidgetId(widget_id),
			value: value.cast(),
		}
		.into()
	}

	/// Update the value of a given UI widget, and commit it to the history
	fn widget_value_commit_and_update(layout_target: Ts<LayoutTarget>, widget_id: u64, value: Ts<Any>, resend_widget: bool) -> Message {
		let widget_id = WidgetId(widget_id);
		let mut messages: Vec<Message> = vec![
			LayoutMessage::WidgetValueCommit {
				layout_target,
				widget_id,
				value: value.cast(),
			}
			.into(),
			LayoutMessage::WidgetValueUpdate {
				layout_target,
				widget_id,
				value: value.cast(),
			}
			.into(),
		];
		if resend_widget {
			messages.push(LayoutMessage::ResendActiveWidget { layout_target, widget_id }.into());
		}
		// Close out a transaction that the widget's `on_commit` opened (if any), so a single click on widgets like the
		// NumberInput's increment buttons collapses into one history step instead of leaving the transaction in `Modified`
		messages.push(DocumentMessage::EndTransaction.into());
		Message::Batched { messages: messages.into() }
	}

	/// Fire a widget's drag-drop action (e.g. when a draggable item is dropped on a button)
	fn widget_value_drag_drop(layout_target: Ts<LayoutTarget>, widget_id: u64) -> Message {
		let widget_id = WidgetId(widget_id);
		LayoutMessage::WidgetValueDragDrop { layout_target, widget_id }.into()
	}

	/// Hand a file dropped on a UI widget to the widget's file drop callback
	fn widget_value_file_drop(layout_target: Ts<LayoutTarget>, widget_id: u64, name: String, mime_type: String, data: Vec<u8>) -> Message {
		let widget_id = WidgetId(widget_id);
		let file = DroppedFile { name, mime_type, data };
		LayoutMessage::WidgetValueFileDrop { layout_target, widget_id, file }.into()
	}

	/// Tokenizes a math expression widget's text as it is typed, for the reply to color and typeset it, and offers names to finish
	/// the one at the caret, where the caret is given. Unless they're `asked` for, names are offered only once part of one is typed.
	fn analyze_math_expression(layout_target: Ts<LayoutTarget>, widget_id: u64, source: String, caret: Option<u32>, asked: bool) -> Message {
		LayoutMessage::AnalyzeMathExpression {
			layout_target,
			widget_id: WidgetId(widget_id),
			source,
			caret,
			asked,
		}
		.into()
	}

	/// Evaluates math typed in a math expression widget's number popover, for the reply to write its value in place of the number.
	fn evaluate_math_expression(widget_id: u64, source: String) -> Message {
		LayoutMessage::EvaluateMathExpression {
			widget_id: WidgetId(widget_id),
			source,
		}
		.into()
	}

	/// Opens a transaction for a gesture made of several edits, like painting across the Layers panel's eye and lock buttons, which `end_transaction` closes as one history step
	fn start_transaction() -> Message {
		DocumentMessage::StartTransaction.into()
	}

	/// Closes out the current transaction (drag-end / text-commit end), so emits during a slider drag collapse into one history step instead of N
	fn end_transaction() -> Message {
		DocumentMessage::EndTransaction.into()
	}

	fn load_preferences(preferences: Option<String>) -> Message {
		let preferences = PreferencesMessageHandler::from_stored(preferences.as_deref());
		PreferencesMessage::Load { preferences }.into()
	}

	fn select_document(document_id: u64) -> Message {
		PortfolioMessage::SelectDocument { document_id: DocumentId(document_id) }.into()
	}

	/// Rename the currently active document.
	fn rename_document(new_name: String) -> Message {
		PortfolioMessage::RenameDocument { new_name }.into()
	}

	fn new_document_dialog() -> Message {
		DialogMessage::RequestNewDocumentDialog.into()
	}

	/// Join the live session under `token`
	fn join_session(token: String) -> Message {
		SyncMessage::Join { token }.into()
	}

	fn trigger_auto_save(document_id: u64) -> Message {
		PortfolioMessage::AutoSaveDocument { document_id: DocumentId(document_id) }.into()
	}

	fn reorder_document(document_id: u64, new_index: usize) -> Message {
		PortfolioMessage::ReorderDocument {
			document_id: DocumentId(document_id),
			new_index,
		}
		.into()
	}

	fn reorder_panel_group_tab(group: u64, old_index: usize, new_index: usize) -> Message {
		WorkspaceMessage::ReorderPanelGroupTab {
			group: PanelGroupId(group),
			old_index,
			new_index,
		}
		.into()
	}

	fn move_all_panel_tabs(source_group: u64, target_group: u64, insert_index: usize) -> Message {
		WorkspaceMessage::MoveAllPanelTabs {
			source_group: PanelGroupId(source_group),
			target_group: PanelGroupId(target_group),
			insert_index,
		}
		.into()
	}

	fn move_panel_tab(source_group: u64, target_group: u64, insert_index: usize) -> Message {
		WorkspaceMessage::MovePanelTab {
			source_group: PanelGroupId(source_group),
			target_group: PanelGroupId(target_group),
			insert_index,
		}
		.into()
	}

	fn set_panel_group_active_tab(group: u64, tab_index: usize) -> Message {
		WorkspaceMessage::SetPanelGroupActiveTab {
			group: PanelGroupId(group),
			tab_index,
		}
		.into()
	}

	/// Bring a panel to the front, reopening it if closed
	fn focus_panel(panel_type: Ts<PanelType>) -> Message {
		WorkspaceMessage::FocusPanel { panel_type }.into()
	}

	/// Show or hide an interaction's deltas
	fn expand_history_interaction(id: String, expanded: bool) -> Message {
		HistoryMessage::Expand { id, expanded }.into()
	}

	fn load_more_history() -> Message {
		HistoryMessage::LoadMore.into()
	}

	fn go_back_to_history_interaction(id: String) -> Message {
		HistoryMessage::GoBack { id }.into()
	}

	/// Remove one interaction and keep the later ones
	fn remove_history_interaction(id: String) -> Message {
		HistoryMessage::RemoveStep { id }.into()
	}

	/// Redo an undone interaction, or reapply an abandoned one
	fn bring_back_history_interaction(id: String) -> Message {
		HistoryMessage::BringBack { id }.into()
	}

	/// Show a branch's line, or the head's line when `id` is `None`
	fn follow_history_branch(id: Option<String>) -> Message {
		HistoryMessage::Follow { id }.into()
	}

	/// Show the document as it was once an interaction was done, or its current state when `id` is `None`
	fn preview_history_interaction(id: Option<String>) -> Message {
		HistoryMessage::Preview { id }.into()
	}

	/// Put the steps not yet in history into it, when editing alone
	fn retire_pending_history() -> Message {
		HistoryMessage::RetirePending.into()
	}

	/// Name an interaction. An empty label removes the name
	fn rename_history_interaction(id: String, label: String) -> Message {
		HistoryMessage::Rename { id, label }.into()
	}

	fn tag_history_interaction(id: String, tag: String, on: bool) -> Message {
		HistoryMessage::Tag { id, tag, on }.into()
	}

	fn split_panel_group(target_group: u64, direction: Ts<DockingSplitDirection>, tabs: Vec<Ts<PanelType>>, active_tab_index: usize) -> Message {
		WorkspaceMessage::SplitPanelGroup {
			target_group: PanelGroupId(target_group),
			direction,
			tabs,
			active_tab_index,
		}
		.into()
	}

	fn set_panel_group_sizes(split_path: Vec<u32>, sizes: Vec<f64>) -> Message {
		let split_path = split_path.into_iter().map(|i| i as usize).collect();
		WorkspaceMessage::SetPanelGroupSizes { split_path, sizes }.into()
	}

	fn close_document_with_confirmation(document_id: u64) -> Message {
		PortfolioMessage::CloseDocumentWithConfirmation { document_id: DocumentId(document_id) }.into()
	}

	fn request_about_graphite_dialog_with_localized_commit_date(localized_commit_date: String, localized_commit_year: String) -> Message {
		DialogMessage::RequestAboutGraphiteDialogWithLocalizedCommitDate {
			localized_commit_date,
			localized_commit_year,
		}
		.into()
	}

	fn request_licenses_third_party_dialog_with_license_text(license_text: String) -> Message {
		DialogMessage::RequestLicensesThirdPartyDialogWithLicenseText { license_text }.into()
	}

	/// Send new viewport info to the backend
	fn update_viewport(x: f64, y: f64, width: f64, height: f64, scale: f64) -> Message {
		ViewportMessage::Update { x, y, width, height, scale }.into()
	}

	/// Mouse movement within the screenspace bounds of the viewport
	fn on_mouse_move(
		x: f64,
		y: f64,
		mouse_keys: u8,
		modifiers: u8,
		time: Option<f64>,
		pressure: Option<f64>,
		tilt_x: Option<f64>,
		tilt_y: Option<f64>,
		twist: Option<f64>,
		tangential: Option<f64>,
		eraser: bool,
	) -> Message {
		let editor_mouse_state = EditorPointerState {
			time,
			pressure,
			tilt: match (tilt_x, tilt_y) {
				(Some(tilt_x), Some(tilt_y)) => Some((tilt_x, tilt_y).into()),
				_ => None,
			},
			twist,
			wheel: tangential,
			eraser,
			..EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into())
		};
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::PointerMove { editor_mouse_state, modifier_keys }.into()
	}

	/// Mouse scrolling within the screenspace bounds of the viewport
	fn on_wheel_scroll(x: f64, y: f64, mouse_keys: u8, wheel_delta_x: f64, wheel_delta_y: f64, wheel_delta_z: f64, modifiers: u8) -> Message {
		let mut editor_mouse_state = EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into());
		editor_mouse_state.scroll_delta = ScrollDelta::new(wheel_delta_x, wheel_delta_y, wheel_delta_z);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::WheelScroll { editor_mouse_state, modifier_keys }.into()
	}

	/// A mouse button depressed within screenspace the bounds of the viewport
	fn on_mouse_down(
		x: f64,
		y: f64,
		mouse_keys: u8,
		modifiers: u8,
		time: Option<f64>,
		pressure: Option<f64>,
		tilt_x: Option<f64>,
		tilt_y: Option<f64>,
		twist: Option<f64>,
		tangential: Option<f64>,
		eraser: bool,
	) -> Message {
		let editor_mouse_state = EditorPointerState {
			time,
			pressure,
			tilt: match (tilt_x, tilt_y) {
				(Some(tilt_x), Some(tilt_y)) => Some((tilt_x, tilt_y).into()),
				_ => None,
			},
			twist,
			wheel: tangential,
			eraser,
			..EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into())
		};
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::PointerDown { editor_mouse_state, modifier_keys }.into()
	}

	/// A mouse button released
	fn on_mouse_up(
		x: f64,
		y: f64,
		mouse_keys: u8,
		modifiers: u8,
		time: Option<f64>,
		pressure: Option<f64>,
		tilt_x: Option<f64>,
		tilt_y: Option<f64>,
		twist: Option<f64>,
		tangential: Option<f64>,
		eraser: bool,
	) -> Message {
		let editor_mouse_state = EditorPointerState {
			time,
			pressure,
			tilt: match (tilt_x, tilt_y) {
				(Some(tilt_x), Some(tilt_y)) => Some((tilt_x, tilt_y).into()),
				_ => None,
			},
			twist,
			wheel: tangential,
			eraser,
			..EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into())
		};
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys }.into()
	}

	/// Mouse shaken
	fn on_mouse_shake(x: f64, y: f64, mouse_keys: u8, modifiers: u8) -> Message {
		let editor_mouse_state = EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into());
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::PointerShake { editor_mouse_state, modifier_keys }.into()
	}

	/// Mouse double clicked
	fn on_double_click(x: f64, y: f64, mouse_keys: u8, modifiers: u8) -> Message {
		let editor_mouse_state = EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into());
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::DoubleClick { editor_mouse_state, modifier_keys }.into()
	}

	/// A keyboard button depressed within screenspace the bounds of the viewport
	fn on_key_down(name: String, modifiers: u8, key_repeat: bool) -> Message {
		let key = translate_key(&name);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		trace!("Key down {key:?}, name: {name}, modifiers: {modifiers:?}, key repeat: {key_repeat}");
		InputPreprocessorMessage::KeyDown { key, key_repeat, modifier_keys }.into()
	}

	/// A keyboard button released
	fn on_key_up(name: String, modifiers: u8, key_repeat: bool) -> Message {
		let key = translate_key(&name);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		trace!("Key up {key:?}, name: {name}, modifiers: {modifier_keys:?}, key repeat: {key_repeat}");
		InputPreprocessorMessage::KeyUp { key, key_repeat, modifier_keys }.into()
	}

	/// A text box was committed
	fn on_change_text(new_text: String, is_left_or_right_click: bool) -> Message {
		TextToolMessage::TextChange { new_text, is_left_or_right_click }.into()
	}

	/// Dialog got dismissed
	fn on_dialog_dismiss() -> Message {
		DialogMessage::Dismiss.into()
	}

	/// A text box was changed
	fn update_bounds(new_text: String) -> Message {
		TextToolMessage::UpdateBounds { new_text }.into()
	}

	/// Update primary color from sRGB bytes (the wire format at the JS boundary).
	fn update_primary_color(color: Ts<SRGBA8>) -> Message {
		ToolMessage::SelectWorkingColor {
			color: Color::from(color),
			primary: true,
		}
		.into()
	}

	/// Update secondary color from sRGB bytes (the wire format at the JS boundary).
	fn update_secondary_color(color: Ts<SRGBA8>) -> Message {
		ToolMessage::SelectWorkingColor {
			color: Color::from(color),
			primary: false,
		}
		.into()
	}

	/// Initialize the Rust color picker handler with a starting value (used when the frontend `<ColorPicker />` opens).
	fn open_color_picker(initial_value: Ts<FillChoiceSRGBA8>, allow_none: bool, opaque: bool, disabled: bool) -> Message {
		ColorPickerMessage::Open {
			initial_value: FillChoice::from(&initial_value.0),
			allow_none,
			opaque,
			disabled,
		}
		.into()
	}

	/// Tell the Rust color picker handler that the popover is closing.
	fn close_color_picker() -> Message {
		ColorPickerMessage::Close.into()
	}

	/// Update the color of the currently-edited gradient stop, from sRGB bytes (the wire format at the JS boundary).
	fn update_gradient_stop_color(color: Ts<SRGBA8>) -> Message {
		GradientToolMessage::UpdateStopColor { color: Color::from(color) }.into()
	}

	/// Start a new undo transaction for gradient stop color editing
	fn start_gradient_stop_color_transaction() -> Message {
		GradientToolMessage::StartTransactionForColorStop.into()
	}

	/// Commit the current gradient stop color transaction (called on pointer-up after each drag/click)
	fn commit_gradient_stop_color_transaction() -> Message {
		GradientToolMessage::CommitTransactionForColorStop.into()
	}

	/// Close the gradient stop color picker and commit any pending transaction
	fn close_gradient_stop_color_picker() -> Message {
		GradientToolMessage::CloseStopColorPicker.into()
	}

	/// Toggle clipping the alpha of a layer to the alpha of the layer below it in the layer stack
	fn clip_layer(id: u64) -> Message {
		DocumentMessage::ClipLayer { id: NodeId(id) }.into()
	}

	/// Modify the layer selection based on the layer which is clicked while holding down the <kbd>Ctrl</kbd> and/or <kbd>Shift</kbd> modifier keys used for range selection behavior
	fn select_layer(id: u64, ctrl: bool, shift: bool) -> Message {
		DocumentMessage::SelectLayer { id: NodeId(id), ctrl, shift }.into()
	}

	/// Outline in the viewport the layer under the pointer in the Layers panel, or nothing once the pointer leaves it.
	fn set_layers_panel_hovered_layer(id: Option<u64>) -> Message {
		DocumentMessage::SetLayersPanelHoveredLayer { id: id.map(NodeId) }.into()
	}

	/// Tell the backend which layers have a row in view in the Layers panel, and which of those the panel lacks the details of.
	fn set_layers_panel_view(layers: Vec<u64>, layers_missing_details: Vec<u64>) -> Message {
		DocumentMessage::SetLayersPanelView {
			layers: layers.into_iter().map(NodeId).collect(),
			layers_missing_details: layers_missing_details.into_iter().map(NodeId).collect(),
		}
		.into()
	}

	/// Tell the backend which rows of the Data panel's table to send, from `start` up to but not including `end`, being those in or near view.
	fn set_data_panel_rows_in_view(start: u32, end: u32) -> Message {
		DataPanelMessage::SetRowsInView { rows: start as usize..end as usize }.into()
	}

	/// Select exactly the given nodes.
	fn select_nodes(ids: Vec<u64>) -> Message {
		NodeGraphMessage::SelectedNodesSet {
			nodes: ids.into_iter().map(NodeId).collect(),
		}
		.into()
	}

	/// Select a node in the document network and open the node graph centered on it.
	fn show_node_in_graph(node_id: u64) -> Message {
		DocumentMessage::ShowNodeInGraph { node_id: NodeId(node_id) }.into()
	}

	/// Modify the selection based on the node clicked in the chain feeding a layer, with the same <kbd>Ctrl</kbd> and <kbd>Shift</kbd> behavior as selecting layers.
	fn select_chain_node(layer: u64, node_id: u64, ctrl: bool, shift: bool) -> Message {
		DocumentMessage::SelectChainNode {
			layer: NodeId(layer),
			node_id: NodeId(node_id),
			ctrl,
			shift,
		}
		.into()
	}

	/// Deselect all layers
	fn deselect_all_layers() -> Message {
		DocumentMessage::DeselectAllLayers.into()
	}

	/// Move the playhead to a time in seconds, only going outside the range if allowed.
	fn timeline_set_playhead_time(time: f64, allow_outside_range: bool) -> Message {
		AnimationMessage::SetPlayheadTime { time, allow_outside_range }.into()
	}

	/// Pause playback, if it's playing.
	fn pause_playback() -> Message {
		AnimationMessage::DisableLivePreview.into()
	}

	/// Hold playback still while the playhead is dragged, without showing it as paused.
	fn timeline_hold_playback() -> Message {
		AnimationMessage::HoldPlayback.into()
	}

	/// Carry on playback held while the playhead was dragged.
	fn timeline_release_playback() -> Message {
		AnimationMessage::ReleasePlayback.into()
	}

	/// Begin a history step for the color picker to change the colors of the Timeline panel's curves within.
	fn timeline_start_curve_color_change() -> Message {
		DocumentMessage::AddTransaction.into()
	}

	/// Give the Timeline panel's curves, by their indices among all its curves, a color.
	fn timeline_set_curve_colors(curve_indices: Vec<u32>, color: Ts<SRGBA8>) -> Message {
		TimelineMessage::SetCurveColors { curves: curve_indices, color }.into()
	}

	/// Select the Timeline panel's rows showing the curves, by their indices among all its curves, in place of those selected before.
	fn timeline_select_tracks(curve_indices: Vec<u32>) -> Message {
		TimelineMessage::SelectTracks { curves: curve_indices }.into()
	}

	/// Hide or show the rows of the parameters beneath a Timeline panel row naming a node, by its key.
	fn timeline_toggle_node_collapsed(key: String) -> Message {
		TimelineMessage::ToggleNodeCollapsed { key }.into()
	}

	/// Remember the height a Timeline panel row was resized to, by its key.
	fn timeline_set_row_height(key: String, height: f64) -> Message {
		TimelineMessage::SetRowHeight { key, height }.into()
	}

	/// Remember how far the Timeline panel is zoomed and scrolled.
	fn timeline_set_views(views: Ts<TimelineViews>) -> Message {
		TimelineMessage::SetViews { views }.into()
	}

	/// Move the start of the animation's range to a time in seconds.
	fn timeline_set_range_start(time: f64) -> Message {
		AnimationMessage::SetStartTime { start_time: time }.into()
	}

	/// Move the end of the animation's range to a time in seconds.
	fn timeline_set_range_end(time: f64) -> Message {
		AnimationMessage::SetEndTime { end_time: time }.into()
	}

	/// Select the Timeline panel's keyframes given by pairs of indices from the first two lists: each one's curve's index in the panel, and its own index along that curve.
	/// Also select the handles given likewise by the next two lists, apart from their keyframes, with the last list holding 1 for each left handle and 0 for each right one.
	fn timeline_select_keyframes(
		curve_indices: Vec<u32>,
		keyframe_indices: Vec<u32>,
		handle_curve_indices: Vec<u32>,
		handle_keyframe_indices: Vec<u32>,
		handle_lefts: Vec<u8>,
		extend: bool,
	) -> Message {
		use editor::messages::portfolio::document::timeline::utility_types::KeyframeHandleSide;

		let sides = handle_lefts.into_iter().map(|left| if left != 0 { KeyframeHandleSide::Left } else { KeyframeHandleSide::Right });
		TimelineMessage::SelectKeyframes {
			keyframes: curve_indices.into_iter().zip(keyframe_indices).collect(),
			handles: handle_curve_indices
				.into_iter()
				.zip(handle_keyframe_indices)
				.zip(sides)
				.map(|((curve, keyframe), side)| (curve, keyframe, side))
				.collect(),
			extend,
		}
		.into()
	}

	fn timeline_deselect_all_keyframes() -> Message {
		TimelineMessage::DeselectAllKeyframes.into()
	}

	fn timeline_select_all_keyframes() -> Message {
		TimelineMessage::SelectAllKeyframes.into()
	}

	/// Retract the handles of the keyframes given by pairs of indices from the two lists (each one's curve's index in the panel, and its own index along that curve), or give them smooth handles if none of theirs reach out.
	fn timeline_toggle_keyframe_handles(curve_indices: Vec<u32>, keyframe_indices: Vec<u32>) -> Message {
		TimelineMessage::ToggleKeyframeHandles {
			keyframes: curve_indices.into_iter().zip(keyframe_indices).collect(),
		}
		.into()
	}

	/// Add keyframes to the curves, by their indices in the panel, at a time in seconds partway along their segments, keeping the curves' shapes.
	fn timeline_insert_keyframes(curve_indices: Vec<u32>, time: f64) -> Message {
		TimelineMessage::InsertKeyframes { curves: curve_indices, time }.into()
	}

	fn timeline_delete_selected() -> Message {
		TimelineMessage::DeleteSelected.into()
	}

	/// Set the interpolation of the segments following the selected keyframes to "Bezier", "Linear", or "Hold".
	fn timeline_set_selected_interpolation(interpolation: String) -> Message {
		use editor::messages::portfolio::document::timeline::utility_types::TimelineInterpolation;

		let interpolation = match interpolation.as_str() {
			"Linear" => TimelineInterpolation::Linear,
			"Hold" => TimelineInterpolation::Hold,
			_ => TimelineInterpolation::Bezier,
		};
		TimelineMessage::SetSelectedInterpolation { interpolation }.into()
	}

	/// Begin dragging the selected keyframes, or copies of them if `duplicate` is set.
	fn timeline_start_keyframe_drag(duplicate: bool) -> Message {
		TimelineMessage::StartKeyframeDrag { duplicate }.into()
	}

	fn timeline_copy_selected_keyframes() -> Message {
		TimelineMessage::CopySelectedKeyframes.into()
	}

	fn timeline_cut_selected_keyframes() -> Message {
		TimelineMessage::CutSelectedKeyframes.into()
	}

	/// Paste the copied keyframes onto the curves they were copied from, starting at the playhead.
	fn timeline_paste_keyframes() -> Message {
		TimelineMessage::PasteKeyframes.into()
	}

	/// Move the selected keyframes from where they were when the drag started, by an offset in time (seconds), and in value for those on the given curves (by their indices).
	fn timeline_drag_keyframes(time_offset: f64, curve_indices: Vec<u32>, value_offsets: Vec<f64>) -> Message {
		TimelineMessage::DragKeyframes {
			time_offset,
			value_offsets: curve_indices.into_iter().zip(value_offsets).collect(),
		}
		.into()
	}

	/// Transform the selected keyframes and their handles from where they were when the drag started, each curve by the six numbers (in column order) of its affine transform of time (in seconds) and value.
	fn timeline_transform_keyframes(curve_indices: Vec<u32>, matrices: Vec<f64>, snap: bool) -> Message {
		let matrices = matrices.chunks_exact(6).map(|matrix| [matrix[0], matrix[1], matrix[2], matrix[3], matrix[4], matrix[5]]);
		TimelineMessage::TransformKeyframes {
			transforms: curve_indices.into_iter().zip(matrices).collect(),
			snap,
		}
		.into()
	}

	/// Begin molding the segment of a curve after one of its keyframes.
	fn timeline_start_segment_mold(curve_index: u32, keyframe_index: u32) -> Message {
		TimelineMessage::StartSegmentMold { curve_index, keyframe_index }.into()
	}

	/// Move the handles of the segment being molded by an offset in time (in seconds) and value, keeping the smooth handles beyond it aligned unless `break_aligned` is set.
	fn timeline_mold_segment(time_offset: f64, value_offset: f64, break_aligned: bool) -> Message {
		TimelineMessage::MoldSegment {
			offset: (time_offset, value_offset),
			break_aligned,
		}
		.into()
	}

	/// Begin dragging a handle of a keyframe on the curve with the given index in the panel.
	fn timeline_start_keyframe_handle_drag(curve_index: u32) -> Message {
		TimelineMessage::StartKeyframeHandleDrag { curve_index }.into()
	}

	/// Place a keyframe at a time (in seconds) and value, with its left and right handles each at the time and value in its pair of numbers, if it has that handle.
	/// The handle mode, "Auto", "Smooth", or "Sharp", is what the drag leaves the keyframe with.
	fn timeline_shape_keyframe(curve_index: u32, keyframe_index: u32, time: f64, value: f64, left_handle: Option<Vec<f64>>, right_handle: Option<Vec<f64>>, handle_mode: String) -> Message {
		use editor::messages::portfolio::document::timeline::utility_types::KeyframeHandleMode;

		let pair = |handle: Option<Vec<f64>>| handle.and_then(|handle| Some((*handle.first()?, *handle.get(1)?)));
		let handle_mode = match handle_mode.as_str() {
			"Auto" => KeyframeHandleMode::Auto,
			"Smooth" => KeyframeHandleMode::Smooth,
			_ => KeyframeHandleMode::Sharp,
		};
		TimelineMessage::ShapeKeyframe {
			curve_index,
			keyframe_index,
			knot: (time, value),
			left_handle: pair(left_handle),
			right_handle: pair(right_handle),
			handle_mode,
		}
		.into()
	}

	fn timeline_end_keyframe_drag() -> Message {
		TimelineMessage::EndKeyframeDrag.into()
	}

	fn timeline_abort_keyframe_drag() -> Message {
		TimelineMessage::AbortKeyframeDrag.into()
	}

	/// Move a layer to within a folder and placed down at the given index.
	/// If the folder is `None`, it is inserted into the document root.
	/// If the insert index is `None`, it is inserted at the start of the folder.
	fn move_layer_in_tree(insert_parent_id: Option<u64>, insert_index: Option<usize>) -> Message {
		let insert_parent_id = insert_parent_id.map(NodeId);
		let parent = insert_parent_id.map(LayerNodeIdentifier::new_unchecked).unwrap_or_default();

		DocumentMessage::MoveSelectedLayersTo {
			parent,
			insert_index: insert_index.unwrap_or_default(),
		}
		.into()
	}

	/// Move nodes together into a layer's chain (their own or another) at the given gap among its reorderable nodes, where gap 0 is beside the layer.
	fn move_chain_nodes(node_ids: Vec<u64>, layer: u64, insert_index: usize) -> Message {
		DocumentMessage::MoveChainNodes {
			node_ids: node_ids.into_iter().map(NodeId).collect(),
			layer: NodeId(layer),
			insert_index,
		}
		.into()
	}

	/// Insert and select copies of nodes together in a layer's chain (their own or another) at the given gap among its reorderable nodes, where gap 0 is beside the layer.
	fn duplicate_chain_nodes(node_ids: Vec<u64>, layer: u64, insert_index: usize) -> Message {
		DocumentMessage::DuplicateChainNodes {
			node_ids: node_ids.into_iter().map(NodeId).collect(),
			layer: NodeId(layer),
			insert_index,
			select_copies: true,
		}
		.into()
	}

	/// Reorder a draggable Inspector section to the given index among its peers, or for a layer's chain node, insert a copy there instead.
	fn reorder_inspector_section(node_id: u64, insert_index: usize, duplicate: bool) -> Message {
		DocumentMessage::ReorderInspectorSection {
			node_id: NodeId(node_id),
			insert_index,
			duplicate,
		}
		.into()
	}

	/// Duplicate the selected layers, placing the copies within the given folder at the given index.
	/// If the folder is `None`, they are inserted into the document root.
	/// If the insert index is `None`, they are inserted at the start of the folder.
	fn duplicate_layer_in_tree(insert_parent_id: Option<u64>, insert_index: Option<usize>) -> Message {
		DocumentMessage::DuplicateSelectedLayersTo {
			parent: insert_parent_id.map(NodeId).map(LayerNodeIdentifier::new_unchecked).unwrap_or_default(),
			insert_index: insert_index.unwrap_or_default(),
		}
		.into()
	}

	/// Set the name for the layer in the document network, as listed in the Layers panel
	fn set_layer_name(id: u64, name: String) -> Message {
		let layer = LayerNodeIdentifier::new_unchecked(NodeId(id));
		NodeGraphMessage::SetDisplayName {
			node_id: layer.to_node(),
			network_path: Vec::new(),
			alias: name,
			skip_adding_history_step: false,
		}
		.into()
	}

	/// Translates document (in viewport coords)
	fn pan_canvas_abort_prepare(x_not_y_axis: bool) -> Message {
		NavigationMessage::CanvasPanAbortPrepare { x_not_y_axis }.into()
	}

	fn pan_canvas_abort(x_not_y_axis: bool) -> Message {
		NavigationMessage::CanvasPanAbort { x_not_y_axis }.into()
	}

	/// Translates document (in viewport coords)
	fn pan_canvas(delta_x: f64, delta_y: f64) -> Message {
		NavigationMessage::CanvasPan { delta: (delta_x, delta_y).into() }.into()
	}

	/// Translates document (in viewport coords)
	fn pan_canvas_by_fraction(delta_x: f64, delta_y: f64) -> Message {
		NavigationMessage::CanvasPanByViewportFraction { delta: (delta_x, delta_y).into() }.into()
	}

	/// Gives the network open in the graph its own editable copy of the built-in node contents it lies in
	fn make_network_editable() -> Message {
		DocumentMessage::MakeNetworkEditable.into()
	}

	/// Merge the selected nodes into a subnetwork
	fn merge_selected_nodes() -> Message {
		NodeGraphMessage::MergeSelectedNodes.into()
	}

	/// Toggle lock state of all selected layers
	fn toggle_selected_locked() -> Message {
		NodeGraphMessage::ToggleSelectedLocked.into()
	}

	/// Creates a new document node in the node graph
	fn create_node(node_type: String, x: i32, y: i32) -> Message {
		let id = NodeId::new();
		NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(id),
			node_type: DefinitionIdentifier::from_serialized(&node_type),
			xy: Some((x / 24, y / 24)),
			add_transaction: true,
		}
		.into()
	}

	/// Respond to selection read
	fn read_selection(content: Option<String>, cut: bool) -> Message {
		ClipboardMessage::ReadSelection { content, cut }.into()
	}

	/// A file headed for a known action, picked in the dialog that `TriggerBrowse` opened
	fn ingest_picked(name: String, mime_type: String, data: Vec<u8>, action: Ts<IngestAction>) -> Message {
		let mime = Some(mime_type.as_str()).filter(|mime| !mime.is_empty());
		let content = DataTransferItem::from_file(PathBuf::from(name), mime, data).into();
		IngestMessage::Ingest { content, action }.into()
	}

	/// Toggle visibility of a layer or node in the document network, as listed in the Layers panel
	fn toggle_node_visibility_layer_panel(id: u64) -> Message {
		NodeGraphMessage::ToggleVisibility {
			node_id: NodeId(id),
			network_path: Vec::new(),
		}
		.into()
	}

	/// Toggle visibility of a node shown in the Inspector, which may be in a subgraph
	fn toggle_node_visibility_inspector(id: u64) -> Message {
		DocumentMessage::ToggleNodeVisibility { node_id: NodeId(id) }.into()
	}

	/// Pin or unpin a node given its node ID
	fn set_node_pinned(id: u64, pinned: bool) -> Message {
		DocumentMessage::SetNodePinned { node_id: NodeId(id), pinned }.into()
	}

	/// Collapse or expand a node's section in the Inspector, or recursively every section in its layer's chain
	fn toggle_node_inspector_section_expanded(id: u64, recursive: bool) -> Message {
		DocumentMessage::ToggleNodeInspectorSectionExpanded { node_id: NodeId(id), recursive }.into()
	}

	/// Expand or collapse a layer's chain into a row per node in the Layers panel
	fn toggle_layer_chain_expanded(id: u64) -> Message {
		DocumentMessage::ToggleLayerChainExpanded { layer_id: NodeId(id) }.into()
	}

	/// Delete a layer or node given its node ID
	fn delete_node(id: u64) -> Message {
		DocumentMessage::DeleteNode { node_id: NodeId(id) }.into()
	}

	/// Toggle lock state of a layer from the layer list
	fn toggle_layer_lock(node_id: u64) -> Message {
		NodeGraphMessage::ToggleLocked {
			node_id: NodeId(node_id),
			network_path: Vec::new(),
		}
		.into()
	}

	/// Toggle expansions state of a layer from the layer list
	fn toggle_layer_expansion(tree_path: Vec<u64>, recursive: bool) -> Message {
		let tree_path = tree_path.into_iter().map(NodeId).collect();
		DocumentMessage::ToggleLayerExpansion { tree_path, recursive }.into()
	}

	/// Set the active panel to the most recently clicked panel
	fn set_active_panel(panel: String) -> Message {
		DocumentMessage::SetActivePanel { active_panel: panel.into() }.into()
	}

	/// Give a node its own copy of the network it shares with other nodes
	fn make_node_unique(id: u64) -> Message {
		DocumentMessage::MakeNodeUnique { node_id: NodeId(id) }.into()
	}

	/// Toggle display type for a layer
	fn set_to_node_or_layer(id: u64, is_layer: bool) -> Message {
		DocumentMessage::SetToNodeOrLayer { node_id: NodeId(id), is_layer }.into()
	}

	fn begin_node_name_edit(id: u64) -> Message {
		NodeGraphMessage::BeginEditName { name: GraphName::Node(NodeId(id)) }.into()
	}

	fn begin_network_connector_name_edit(is_import: bool, index: usize) -> Message {
		let name = GraphName::NetworkConnector(if is_import { NetworkConnectorKey::Import(index) } else { NetworkConnectorKey::Export(index) });
		NodeGraphMessage::BeginEditName { name }.into()
	}

	fn end_graph_name_edit(name: Option<String>) -> Message {
		NodeGraphMessage::EndEditName { name }.into()
	}

	/// Set the description of an import.
	fn set_import_description(index: usize, description: String) -> Message {
		NodeGraphMessage::SetImportExportDescription {
			description,
			index: NetworkConnectorKey::Import(index),
		}
		.into()
	}

	/// Set the description of an export.
	fn set_export_description(index: usize, description: String) -> Message {
		NodeGraphMessage::SetImportExportDescription {
			description,
			index: NetworkConnectorKey::Export(index),
		}
		.into()
	}

	/// Remove an import, or hide it if it's the primary import.
	fn remove_import(index: usize) -> Message {
		Message::Batched {
			messages: Box::new([
				DocumentMessage::AddTransaction.into(),
				NodeGraphMessage::RemoveImportExport {
					index: NetworkConnectorKey::Import(index),
				}
				.into(),
			]),
		}
	}

	/// Remove an export, or hide it if it's the primary export.
	fn remove_export(index: usize) -> Message {
		Message::Batched {
			messages: Box::new([
				DocumentMessage::AddTransaction.into(),
				NodeGraphMessage::RemoveImportExport {
					index: NetworkConnectorKey::Export(index),
				}
				.into(),
			]),
		}
	}

	/// Move an import to the front so it becomes the primary import.
	fn make_import_primary(index: usize) -> Message {
		Message::Batched {
			messages: Box::new([DocumentMessage::AddTransaction.into(), NodeGraphMessage::ReorderImport { start_index: index, end_index: 0 }.into()]),
		}
	}

	/// Move an export to the front so it becomes the primary export.
	fn make_export_primary(index: usize) -> Message {
		Message::Batched {
			messages: Box::new([DocumentMessage::AddTransaction.into(), NodeGraphMessage::ReorderExport { start_index: index, end_index: 0 }.into()]),
		}
	}

	/// Move the primary import to the first secondary import, leaving the primary empty.
	fn make_import_secondary() -> Message {
		Message::Batched {
			messages: Box::new([DocumentMessage::AddTransaction.into(), NodeGraphMessage::ReorderImport { start_index: 0, end_index: 1 }.into()]),
		}
	}

	/// Move the primary export to the first secondary export, leaving the primary empty.
	fn make_export_secondary() -> Message {
		Message::Batched {
			messages: Box::new([DocumentMessage::AddTransaction.into(), NodeGraphMessage::ReorderExport { start_index: 0, end_index: 1 }.into()]),
		}
	}

	/// Show an import on its subgraph node as an input connector, or else as a parameter in the Inspector.
	fn set_import_exposed(index: usize, exposed: bool) -> Message {
		Message::Batched {
			messages: Box::new([
				DocumentMessage::AddTransaction.into(),
				NodeGraphMessage::ExposeEncapsulatingInput { input_index: index, exposed }.into(),
			]),
		}
	}

	/// Disconnect every wire an import feeds.
	fn disconnect_import(index: usize) -> Message {
		Message::Batched {
			messages: Box::new([
				DocumentMessage::AddTransaction.into(),
				NodeGraphMessage::DisconnectImportExport {
					index: NetworkConnectorKey::Import(index),
				}
				.into(),
			]),
		}
	}

	/// Disconnect the wire feeding an export.
	fn disconnect_export(index: usize) -> Message {
		Message::Batched {
			messages: Box::new([
				DocumentMessage::AddTransaction.into(),
				NodeGraphMessage::DisconnectImportExport {
					index: NetworkConnectorKey::Export(index),
				}
				.into(),
			]),
		}
	}
}

#[cfg(feature = "editor")]
#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
pub struct FillChoiceSRGBA8(
	/// Concrete wasm boundary form of the generic [`FillChoice`], since a `#[wasm_bindgen]` argument's TS declaration names its type without the generic's argument.
	#[tsify(type = "FillChoice<SRGBA8>")]
	pub graphene_std::vector::style::FillChoice<graphene_std::color::SRGBA8>,
);
#[cfg(not(feature = "editor"))]
pub type FillChoiceSRGBA8 = Any;

#[derive(Debug, Clone, Serialize, Deserialize, Tsify)]
pub struct Any(#[tsify(type = "any")] serde_json::Value);
impl Any {
	#[cfg(feature = "editor")]
	pub(crate) fn cast<T: for<'de> Deserialize<'de>>(&self) -> T {
		serde_json::from_value(self.0.clone()).unwrap()
	}
}

macro_rules! editor_proxy_types {
	($($name:ident = $real:ty;)*) => {
		$(
			#[cfg(feature = "editor")]
			pub type $name = $real;
			#[cfg(not(feature = "editor"))]
			pub type $name = Any;
		)*
	};
}

editor_proxy_types! {
	IngestAction = editor::messages::portfolio::ingest::utility_types::IngestAction;
	LayoutTarget = editor::messages::layout::utility_types::layout_widget::LayoutTarget;
	DockingSplitDirection = editor::messages::portfolio::utility_types::DockingSplitDirection;
	PanelType = editor::messages::portfolio::utility_types::PanelType;
	SRGBA8 = graphene_std::color::SRGBA8;
	TimelineViews = editor::messages::portfolio::document::timeline::utility_types::TimelineViews;
}
