mod bars;
mod chain;
mod chain_drag;
mod click;
mod drag;
mod hover;
mod input;
mod layout;
mod listing;
mod paint;
mod rename;
mod rows;
mod style;
mod target;

pub(crate) use style::{button_style, row_style, style};

use crate::components::editor::{self, Cx, Unmount, keep_mounted, mounted, take_state};
use crate::components::window::panel;
use crate::managers::drag_toggle::DragToggle;
use crate::managers::file_drop::DropTarget;
use crate::utility_functions::auto_scroll::AutoScroller;
use bars::{Droppable, lay_out_bottom_bar, show_bottom_bar, show_control_bar};
use chain_drag::{ChainDragState, ChainDrop};
use click::LastClick;
use drag::{DraggingData, InternalDragState, abort_drags, dragging_pointer_move, incoming_drag_move};
use egui::emath::GuiRounding;
use egui::{CursorIcon, Event, Id, Pos2, Rect, Ui, pos2};
use graph_craft::document::NodeId;
use graphite_wasm_wrapper::EditorCommand;
use hover::{clipping_hover, offer_tooltip, update_hover};
use input::{DragToggleGroup, FrameInput, drag_toggle_ended, process_events};
use layout::{ListFrame, lay_out_list};
use listing::{LayerListingInfo, rebuild_layer_hierarchy, update_rendered_rows, update_scroll};
use paint::Textures;
use rename::{Editing, EditingKind, handle_layer_panel_key_down, hold_keys_for_field, layer_to_rename, start_editing};
use rows::show_list;
use std::collections::HashSet;
use style::Styles;
use target::Target;

#[derive(Clone, Default)]
struct LayersState {
	layers: Vec<LayerListingInfo>,
	layers_built_from: Option<u64>,

	first_rendered: usize,
	end_rendered: usize,
	list_height: f32,
	rendered_document_sent: Option<u64>,
	rendered_layers_sent: Vec<NodeId>,

	scroll_top: f32,
	control_bar_scroll: f32,
	bottom_bar_scroll: f32,

	dragging_data: Option<DraggingData>,
	internal_drag_state: Option<InternalDragState>,
	fake_highlight_of_not_yet_selected_layer_being_dragged: Option<NodeId>,
	just_finished_drag: bool,
	drag_in_panel: bool,
	drag_drop_target: Option<Droppable>,

	chain_drag_state: Option<ChainDragState>,
	chain_drop: Option<ChainDrop>,
	chain_drag_drop_target: Option<Droppable>,

	last_drag_pointer: Option<Pos2>,
	auto_scroller: AutoScroller,

	hovered_layer_sent: Option<NodeId>,
	hover_paused_by_scroll: bool,
	last_pointer: Option<Pos2>,

	layer_to_clip_upon_click: Option<usize>,

	drag_toggle: DragToggle<Target, DragToggleGroup>,

	editing: Option<Editing>,
	pending_edit: Option<(usize, EditingKind)>,
	/// What was typed ahead of the rename field it's meant for.
	held_keys: Vec<Event>,
	editing_sessions: u64,
	blur_requested: bool,
	alias_updates: Vec<(NodeId, String)>,

	press_target: Target,
	last_click: Option<LastClick>,
	hover_icon_suppressed: Option<Target>,

	textures: Textures,
}

impl LayersState {
	fn draggable(&self) -> bool {
		self.editing.is_none() && self.pending_edit.is_none()
	}

	fn middle_drag_toggling(&self) -> bool {
		self.drag_toggle.active_group() == Some(DragToggleGroup::ChainVisibility)
	}

	fn dragging(&self) -> bool {
		self.internal_drag_state.as_ref().is_some_and(|drag| drag.active) || self.chain_drag_state.as_ref().is_some_and(|drag| drag.active)
	}

	fn first_listing_where(&self, condition: impl Fn(&LayerListingInfo) -> bool) -> usize {
		self.layers.partition_point(|listing| !condition(listing))
	}

	fn editing_at(&self, row: usize, kind: EditingKind) -> Option<&Editing> {
		self.editing.as_ref().filter(|editing| editing.row == row && editing.kind == kind)
	}

	fn layer_to_clip(&self, frame: &ListFrame, alt: bool) -> Option<usize> {
		self.layer_to_clip_upon_click.filter(|row| alt && frame.row(*row).is_some_and(|row| row.entry.clippable))
	}

	fn pointer_target(&self, target: Target) -> Target {
		let drag_ongoing = self.internal_drag_state.as_ref().is_some_and(|drag| drag.active) && self.dragging_data.is_some();
		match target {
			Target::Layer { .. } if drag_ongoing => Target::List,
			target => target,
		}
	}
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let body = ui.max_rect();
	let mut state: LayersState = take_state(ui, id).unwrap_or_default();
	let styles = Styles::of(ui);
	let style = &styles.layers;

	let portfolio = &cx.stores.portfolio;
	let has_control_bar = !portfolio.layers_panel_control_bar_left_layout.0.is_empty();
	let has_bottom_bar = !portfolio.layers_panel_bottom_bar_left_layout.0.is_empty() || !portfolio.layers_panel_bottom_bar_right_layout.0.is_empty();
	let control_bar_height = if has_control_bar { style.control_bar_height + style.bar_border.width } else { 0. };
	let bottom_bar_height = if has_bottom_bar {
		style.bar_border.width + style.bottom_bar_padding_top + style.bottom_bar_height
	} else {
		0.
	};

	let body = body.with_max_y(body.max.y - panel::BODY_PADDING_BOTTOM);
	let control_bar = body.with_max_y(body.min.y + control_bar_height);
	let bottom_bar = body.with_min_y(body.max.y - bottom_bar_height);
	let list_area = Rect::from_min_max(control_bar.left_bottom(), pos2(body.max.x, bottom_bar.min.y + style.bar_border.width));

	let mut held_keys = std::mem::take(&mut state.held_keys);
	if !held_keys.is_empty() {
		ui.ctx().input_mut(|input| {
			held_keys.append(&mut input.events);
			input.events = held_keys;
		});
	}

	let input = FrameInput::read(ui);

	rebuild_layer_hierarchy(&mut state, cx, &styles);
	let pixels_per_point = ui.pixels_per_point();
	let shown_scroll_top = state.scroll_top.round_to_pixels(pixels_per_point);
	handle_layer_panel_key_down(ui, &mut state);
	if let Some((row, kind)) = state.pending_edit.take() {
		start_editing(&mut state, &styles, id, list_area, row, kind);
	}
	let previous_scroll_top = state.scroll_top;
	update_scroll(ui, id, &mut state, style, &input, list_area);
	if state.scroll_top.round_to_pixels(pixels_per_point) != shown_scroll_top {
		state.hover_paused_by_scroll = true;
	}
	update_rendered_rows(&mut state, cx, style, list_area);

	let bottom_bar_layout = lay_out_bottom_bar(ui, cx, &mut state, style, bottom_bar);

	let mut layer_cache = std::mem::take(&mut cx.stores.portfolio.layer_cache);
	{
		let frame = lay_out_list(ui, &state, &styles, &layer_cache, list_area, bottom_bar_layout);

		let (middle_press_targets, drag_toggle_targets) = (frame.middle_press_targets(), frame.drag_toggle_targets());
		editor::frame(ui.ctx(), |frame| {
			frame.middle_press_targets.extend(middle_press_targets);
			frame.drag_toggle_targets.extend(drag_toggle_targets);
		});

		// Scrolling puts other rows under a still pointer, which a release has to go by
		if state.scroll_top != previous_scroll_top
			&& let Some(pointer) = state.last_drag_pointer
		{
			dragging_pointer_move(&mut state, cx, &frame, pointer);
		}
		process_events(&mut state, cx, &frame, &input);
		if !input.primary_down {
			abort_drags(&mut state);
			if !(state.middle_drag_toggling() && input.middle_down && input.focused) {
				let engaged = state.drag_toggle.cancel();
				drag_toggle_ended(cx, engaged);
			}
		}

		let incoming_drag = editor::frame(ui.ctx(), |frame| frame.incoming_drag);
		if let Some(action) = incoming_drag_move(&mut state, &frame, incoming_drag) {
			editor::frame(ui.ctx(), |frame| frame.claimed_drop = Some(DropTarget::Ingest(action)));
		}

		let target = input.pointer.map_or(Target::Outside, |pointer| frame.target_at(pointer));
		let captured_elsewhere = input.primary_down && state.press_target == Target::Outside;
		let hover = if captured_elsewhere { Target::Outside } else { state.pointer_target(target) };

		update_hover(&mut state, cx, &input, hover);
		clipping_hover(&mut state, &frame, &input, target);
		if state.hover_icon_suppressed != Some(hover) {
			state.hover_icon_suppressed = None;
		}

		if has_control_bar {
			show_control_bar(ui, cx, &mut state, style, control_bar);
		}
		if has_bottom_bar {
			show_bottom_bar(ui, cx, &state, style, &frame, bottom_bar, input.pointer);
		}
		show_list(ui, cx, id, &mut state, &styles, &frame, hover);

		if matches!(hover, Target::Layer { .. } | Target::ChainRow { .. } | Target::List) && !frame.is_button(hover) && state.layer_to_clip(&frame, input.modifiers.alt).is_some() {
			ui.ctx().set_cursor_icon(CursorIcon::Alias);
		}
		offer_tooltip(ui, cx, &state, &frame, hover);
	}

	for (id, alias) in state.alias_updates.drain(..) {
		if let Some(entry) = layer_cache.get_mut(&id) {
			entry.alias = alias;
		}
	}
	cx.stores.portfolio.layer_cache = layer_cache;

	if state.auto_scroller.running() || state.pending_edit.is_some() {
		ui.ctx().request_repaint();
	}
	let field_opening = hold_keys_for_field(ui, &mut state);
	editor::frame(ui.ctx(), |frame| {
		frame.abortable_drag |= state.dragging();
		frame.text_field_focused |= field_opening;
		frame.renames_on_f2 = layer_to_rename(&state).is_some();
	});
	keep_mounted(ui, id, state);
}

impl Unmount for LayersState {
	fn unmount(self, ui: &Ui, cx: &mut Cx, _: Id) {
		drag_toggle_ended(cx, self.drag_toggle.engaged());

		let remounted = mounted::<LayersState>(ui);
		if !remounted {
			cx.send(EditorCommand::SetLayersPanelView {
				layers: Vec::new(),
				layers_missing_details: Vec::new(),
			});
			cx.stores.portfolio.retain_layer_details(HashSet::new(), false);
		}

		if self.hovered_layer_sent.is_some() {
			cx.send(EditorCommand::SetLayersPanelHoveredLayer { id: None });
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::managers::file_drop::IncomingDrag;
	use crate::stores::Stores;
	use crate::theme::{self, COLOR_E_NEARWHITE};
	use egui::{Context, Shape, UiBuilder};
	use graphite_editor::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
	use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelEntry, LayerStructureEntry};
	use graphite_editor::messages::portfolio::ingest::utility_types::IngestAction;
	use graphite_editor::messages::prelude::Message;

	const PANEL_BODY: Rect = Rect::from_min_max(pos2(0., 0.), pos2(300., 400.));

	fn listing(id: u64, children: Vec<LayerStructureEntry>) -> LayerStructureEntry {
		LayerStructureEntry {
			layer_id: NodeId(id),
			children_present: !children.is_empty(),
			children,
			descendant_selected: false,
			selected: false,
			visible: true,
			unlocked: true,
			chain_rows: 0,
		}
	}

	fn entry(id: u64, children_allowed: bool) -> LayerPanelEntry {
		LayerPanelEntry {
			id: NodeId(id),
			implementation_name: String::new(),
			icon_name: String::new(),
			chain_nodes: Vec::new(),
			chain_expanded: false,
			description: String::new(),
			tool_target: false,
			edit_in_progress: false,
			tool_target_insertion: None,
			alias: String::new(),
			in_selected_network: true,
			children_allowed,
			visible: true,
			unlocked: true,
			selected: false,
			descendant_of_selected: false,
			clipped: false,
			clippable: false,
		}
	}

	struct Panel {
		ctx: Context,
		stores: Stores,
	}

	impl Panel {
		/// Lists a folder at the top with one layer in it.
		fn new() -> Self {
			let ctx = Context::default();
			ctx.set_fonts(theme::font_definitions());
			theme::register(&ctx);

			let mut stores = Stores::default();
			stores.portfolio.layer_structure = vec![listing(1, vec![listing(2, Vec::new())])];
			stores.portfolio.layer_cache = [entry(1, true), entry(2, false)].into_iter().map(|entry| (entry.id, entry)).collect();
			Self { ctx, stores }
		}

		/// Gives where the drag would be dropped and whether the insertion marker is shown.
		fn drag(&mut self, incoming_drag: Option<IncomingDrag>) -> (Option<DropTarget>, bool) {
			let mut commands = Vec::new();
			editor::frame(&self.ctx, |frame| frame.incoming_drag = incoming_drag);
			let mut output = self.ctx.run_ui(egui::RawInput::default(), |ui| {
				let mut cx = Cx {
					stores: &mut self.stores,
					commands: &mut commands,
				};
				show(&mut ui.new_child(UiBuilder::new().max_rect(PANEL_BODY)), &mut cx, Id::unique("layers"));
			});
			output.textures_delta.clear();

			let is_marker = |shape: &Shape| matches!(shape, Shape::Rect(rect) if rect.fill == COLOR_E_NEARWHITE && rect.rect.height() == 5.);
			let marker_shown = output.shapes.iter().any(|clipped| is_marker(&clipped.shape));
			(editor::frame(&self.ctx, |frame| frame.claimed_drop.clone()), marker_shown)
		}

		fn drag_files(&mut self, x: f32, y: f32) -> (Option<DropTarget>, bool) {
			self.drag(Some(IncomingDrag {
				position: pos2(x, y),
				has_files: true,
			}))
		}
	}

	fn drag_layer(panel: &mut Panel, events: Vec<egui::Event>) -> (bool, Vec<Message>) {
		let mut commands = Vec::new();
		let input = egui::RawInput { events, ..Default::default() };
		let mut output = panel.ctx.run_ui(input, |ui| {
			let mut cx = Cx {
				stores: &mut panel.stores,
				commands: &mut commands,
			};
			show(&mut ui.new_child(UiBuilder::new().max_rect(PANEL_BODY)), &mut cx, Id::unique("layers"));
		});
		output.textures_delta.clear();
		(editor::frame(&panel.ctx, |frame| frame.abortable_drag), commands)
	}

	fn primary(position: Pos2, pressed: bool) -> egui::Event {
		egui::Event::PointerButton {
			pos: position,
			button: egui::PointerButton::Primary,
			pressed,
			modifiers: egui::Modifiers::NONE,
		}
	}

	fn into_folder(insert_index: u32) -> Option<DropTarget> {
		let parent = LayerNodeIdentifier::new_unchecked(NodeId(1));
		Some(DropTarget::Ingest(IngestAction::DropOnLayers { parent, insert_index }))
	}

	#[test]
	fn files_dragged_over_the_list_are_inserted_where_the_marker_shows() {
		let mut panel = Panel::new();
		assert_eq!(panel.drag_files(100., 20.), (into_folder(0), false), "the middle of the folder, which is outlined instead");
		assert_eq!(panel.drag_files(100., 42.), (into_folder(0), true), "above the layer in the folder");
		assert_eq!(panel.drag_files(100., 65.), (into_folder(1), true), "below the layer in the folder");
		assert_eq!(panel.drag_files(100., 300.), (Some(DropTarget::Ingest(IngestAction::Paste)), true), "below every layer");
	}

	#[test]
	fn the_marker_goes_away_once_the_files_leave_the_list_or_are_dropped() {
		let mut panel = Panel::new();
		assert!(panel.drag_files(100., 42.).1);
		assert_eq!(panel.drag_files(500., 42.), (None, false), "left");
		assert!(panel.drag_files(100., 42.).1);
		assert_eq!(panel.drag(None), (None, false), "dropped");
	}

	#[test]
	fn the_marker_goes_away_beside_the_list_where_files_cant_be_dropped() {
		let mut panel = Panel::new();
		assert!(panel.drag_files(100., 42.).1);
		assert_eq!(panel.drag_files(100., 1.), (None, false), "the padding above the list");
	}

	#[test]
	fn files_held_near_the_bottom_of_a_list_too_short_to_scroll_stop_asking_for_repaints() {
		let mut panel = Panel::new();
		for _ in 0..60 {
			panel.drag_files(100., 390.);
		}
		assert!(!panel.ctx.has_requested_repaint());
		assert!(panel.drag_files(100., 390.).1, "still about to be dropped there");
	}

	#[test]
	fn dragged_text_is_not_taken_by_the_list() {
		let text = IncomingDrag {
			position: pos2(100., 42.),
			has_files: false,
		};
		assert_eq!(Panel::new().drag(Some(text)), (None, false));
	}

	#[test]
	fn a_layer_drag_is_aborted_once_the_window_loses_focus() {
		let mut panel = Panel::new();
		panel.drag(None);

		let (from, to) = (pos2(100., 65.), pos2(100., 300.));
		let events = vec![egui::Event::PointerMoved(from), primary(from, true), egui::Event::PointerMoved(to)];
		assert!(drag_layer(&mut panel, events).0);
		assert!(!drag_layer(&mut panel, vec![egui::Event::WindowFocused(false)]).0);

		let (_, commands) = drag_layer(
			&mut panel,
			vec![egui::Event::WindowFocused(true), egui::Event::PointerMoved(from), egui::Event::PointerMoved(to), primary(to, false)],
		);
		let moved = EditorCommand::MoveLayerInTree {
			insert_parent_id: None,
			insert_index: Some(1),
		};
		assert!(!commands.contains(&moved.into()), "{commands:?}");
		assert!(!commands.contains(&EditorCommand::DeselectAllLayers {}.into()), "{commands:?}");
	}

	#[test]
	fn files_dragged_over_the_list_leave_the_panels_own_drag_alone() {
		let mut panel = Panel::new();
		panel.drag(None);

		let from = pos2(100., 65.);
		let events = vec![egui::Event::PointerMoved(from), primary(from, true), egui::Event::PointerMoved(pos2(100., 42.))];
		editor::frame(&panel.ctx, |frame| {
			frame.incoming_drag = Some(IncomingDrag {
				position: pos2(100., 300.),
				has_files: true,
			})
		});
		assert!(drag_layer(&mut panel, events).0);
		assert!(editor::frame(&panel.ctx, |frame| frame.claimed_drop.is_none()));
	}
}
