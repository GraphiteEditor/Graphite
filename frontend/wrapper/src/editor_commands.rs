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

	/// Searches a widget's menu, or its submenu at `value_path`, for the reply to list the entries found below it.
	fn search_menu(layout_target: Ts<LayoutTarget>, widget_id: u64, value_path: Vec<String>, search: String) -> Message {
		LayoutMessage::SearchMenu {
			layout_target,
			widget_id: WidgetId(widget_id),
			value_path,
			search,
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

	/// Keeps the images and fonts that no open document uses, since some documents couldn't be opened to see what they use.
	fn keep_unused_resources() -> Message {
		PortfolioMessage::KeepUnusedResources.into()
	}

	fn select_document(document_id: u64) -> Message {
		PortfolioMessage::SelectDocument { document_id: DocumentId(document_id) }.into()
	}

	fn rename_document(document_id: u64, new_name: String) -> Message {
		PortfolioMessage::RenameDocument {
			document_id: DocumentId(document_id),
			new_name,
		}
		.into()
	}

	fn new_document_dialog() -> Message {
		DialogMessage::RequestNewDocumentDialog.into()
	}

	/// Join the live session under `token`
	fn join_session(token: String) -> Message {
		SyncMessage::Join { token }.into()
	}

	fn trigger_auto_save(document_id: u64) -> Message {
		PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id: DocumentId(document_id) }.into()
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

	/// Open the context menu of the area of the UI that was right-clicked.
	fn open_context_menu(area: Ts<ContextMenuArea>) -> Message {
		ContextMenuMessage::OpenArea { area }.into()
	}

	/// Hide the open context menu, once it's dismissed or an entry in it is picked.
	fn close_context_menu() -> Message {
		ContextMenuMessage::Close.into()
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
	fn update_viewport(x: f64, y: f64, width: f64, height: f64, scale: f64, inset_x: f64, inset_y: f64) -> Message {
		ViewportMessage::Update {
			x,
			y,
			width,
			height,
			scale,
			inset: (inset_x, inset_y),
		}
		.into()
	}

	/// Mouse movement within the screenspace bounds of the viewport.
	/// The `earlier_samples` are the x, y, and time of each position passed through on the way there, and for a pen also its pressure, tilt x, tilt y, twist, and tangential pressure.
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
		earlier_samples: Vec<f64>,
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

		let values_per_sample = if pressure.is_some() { 8 } else { 3 };
		let earlier = earlier_samples
			.chunks_exact(values_per_sample)
			.map(|sample| {
				let value = |index: usize| sample.get(index).copied();
				EditorPointerState {
					editor_position: (sample[0], sample[1]).into(),
					time: value(2),
					pressure: value(3),
					tilt: value(4).zip(value(5)).map(Into::into),
					twist: value(6),
					wheel: value(7),
					..editor_mouse_state
				}
			})
			.collect();

		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::PointerMove {
			editor_mouse_state,
			modifier_keys,
			earlier,
		}
		.into()
	}

	/// Mouse scrolling within the screenspace bounds of the viewport
	fn on_wheel_scroll(x: f64, y: f64, mouse_keys: u8, wheel_delta_x: f64, wheel_delta_y: f64, wheel_delta_z: f64, modifiers: u8, time: f64) -> Message {
		let mut editor_mouse_state = EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into());
		editor_mouse_state.scroll_delta = ScrollDelta::new(wheel_delta_x, wheel_delta_y, wheel_delta_z);
		editor_mouse_state.time = Some(time);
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

	/// A mouse button pressed on the UI outside the viewport is being dragged from there, for the editor to follow until its release
	fn on_mouse_held(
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
		InputPreprocessorMessage::PointerHeld { editor_mouse_state, modifier_keys }.into()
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
	fn on_mouse_shake(x: f64, y: f64, mouse_keys: u8, modifiers: u8, time: f64) -> Message {
		let mut editor_mouse_state = EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into());
		editor_mouse_state.time = Some(time);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::PointerShake { editor_mouse_state, modifier_keys }.into()
	}

	/// Mouse double clicked
	fn on_double_click(x: f64, y: f64, mouse_keys: u8, modifiers: u8, time: f64) -> Message {
		let mut editor_mouse_state = EditorPointerState::from_keys_and_editor_position(mouse_keys, (x, y).into());
		editor_mouse_state.time = Some(time);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		InputPreprocessorMessage::DoubleClick { editor_mouse_state, modifier_keys }.into()
	}

	/// A keyboard button depressed within the screenspace bounds of the viewport, at a time on the same clock as the pointer events, if given.
	fn on_key_down(name: String, modifiers: u8, key_repeat: bool, time: Option<f64>) -> Message {
		let key = translate_key(&name);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		trace!("Key down {key:?}, name: {name}, modifiers: {modifiers:?}, key repeat: {key_repeat}");
		InputPreprocessorMessage::KeyDown { key, key_repeat, modifier_keys, time }.into()
	}

	/// A keyboard button released, at a time on the same clock as the pointer events, if given.
	fn on_key_up(name: String, modifiers: u8, key_repeat: bool, time: Option<f64>) -> Message {
		let key = translate_key(&name);
		let modifier_keys = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		trace!("Key up {key:?}, name: {name}, modifiers: {modifier_keys:?}, key repeat: {key_repeat}");
		InputPreprocessorMessage::KeyUp { key, key_repeat, modifier_keys, time }.into()
	}

	/// A text box was committed
	fn on_change_text(new_text: String, is_left_or_right_click: bool) -> Message {
		TextToolMessage::TextChange { new_text, is_left_or_right_click }.into()
	}

	/// The hidden field that takes what's typed into the text being edited on the canvas has changed, with positions counted in UTF-16 code units.
	fn edit_canvas_text(text: String, anchor: u32, focus: u32, composition: Option<Vec<u32>>) -> Message {
		let composition = composition.and_then(|composition| <[u32; 2]>::try_from(composition).ok());
		TextToolMessage::EditText {
			text,
			selection: [anchor, focus],
			composition,
		}
		.into()
	}

	/// A key that moves the caret was pressed while editing text on the canvas, where lines wrap as they do in the artwork
	fn move_canvas_text_caret(key: Ts<CaretKey>, modifiers: u8) -> Message {
		let modifiers = ModifierKeys::from_bits(modifiers).expect("Invalid modifier keys");
		TextToolMessage::MoveCaret { key, modifiers }.into()
	}

	/// The hidden field gained or lost the focus while editing text on the canvas
	fn focus_canvas_text(focused: bool) -> Message {
		TextToolMessage::FocusText { focused }.into()
	}

	/// The text being edited on the canvas is done
	fn finish_canvas_text() -> Message {
		TextToolMessage::FinishEditing.into()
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
	fn open_color_picker(initial_value: Ts<FillChoiceSRGBA8>, allow_none: bool, disabled: bool) -> Message {
		ColorPickerMessage::Open {
			initial_value: FillChoice::from(&initial_value.0),
			allow_none,
			disabled,
		}
		.into()
	}

	/// Hide the color picker's sampling preview while the pointer is over the interface rather than the canvas.
	fn hide_color_picker_eyedropper_preview() -> Message {
		ColorPickerMessage::EyedropperHidePreview.into()
	}

	/// End the color picker's sampling from the viewport without picking a color.
	fn cancel_color_picker_eyedropper() -> Message {
		ColorPickerMessage::EyedropperCancel.into()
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

	/// The user turned to the UI outside the canvas, or a press being followed was lost, which drops a new node that's following the pointer in the node graph.
	fn leave_canvas() -> Message {
		NodeGraphMessage::CancelPlacingNode.into()
	}

	/// A left press landed on a ruler, or on the square where they meet, to drag out a guide or the zero coordinate of the rulers.
	/// It's sent just ahead of the press itself.
	fn press_ruler(part: Ts<RulerPart>) -> Message {
		// The color picker's eyedropper would otherwise take the release of the guide
		let messages: [Message; 2] = [ColorPickerMessage::EyedropperCancel.into(), GuideDragMessage::RulerPressed { part }.into()];
		Message::Batched { messages: messages.into() }
	}

	/// The pointer went over or left the square where the rulers meet, which shows the zero coordinate of the rulers while hovered.
	fn hover_ruler_corner(hovered: bool) -> Message {
		GuideDragMessage::RulerCornerHovered { hovered }.into()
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

	/// Stop the work in progress of a node shown in the Inspector, which may be in a subgraph
	fn cancel_node_work(id: u64) -> Message {
		DocumentMessage::CancelNodeWork { node_id: NodeId(id) }.into()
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
	CaretKey = editor::messages::tool::common_functionality::text_editing::CaretKey;
	ContextMenuArea = editor::messages::context_menu::ContextMenuArea;
	IngestAction = editor::messages::portfolio::ingest::utility_types::IngestAction;
	LayoutTarget = editor::messages::layout::utility_types::layout_widget::LayoutTarget;
	DockingSplitDirection = editor::messages::portfolio::utility_types::DockingSplitDirection;
	PanelType = editor::messages::portfolio::utility_types::PanelType;
	RulerPart = editor::messages::portfolio::document::rulers::RulerPart;
	SRGBA8 = graphene_std::color::SRGBA8;
}
