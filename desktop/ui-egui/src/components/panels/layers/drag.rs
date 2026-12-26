use super::LayersState;
use super::chain::ChainSlot;
use super::chain_drag::{abort_chain_drag, chain_dragging_pointer_move, chain_dragging_pointer_up, chain_node_pointer_down};
use super::layout::ListFrame;
use super::target::{LayerPart, Target};
use crate::components::editor::Cx;
use crate::managers::file_drop::IncomingDrag;
use crate::utility_functions::auto_scroll::speed_while_aiming_at;
use egui::{Modifiers, Pos2};
use graph_craft::document::NodeId;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::DragDropKinds;
use graphite_editor::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use graphite_editor::messages::portfolio::ingest::utility_types::IngestAction;
use graphite_wasm_wrapper::EditorCommand;

pub(super) const DRAG_THRESHOLD: f32 = 5.;

#[derive(Clone, Default)]
pub(super) struct DraggingData {
	insert_parent_id: Option<NodeId>,
	pub(super) insert_depth: usize,
	insert_index: Option<usize>,
	pub(super) highlight_folder_index: Option<usize>,
	pub(super) marker_height: f32,
}

#[derive(Clone)]
pub(super) struct InternalDragState {
	pub(super) active: bool,
	layer_id: NodeId,
	start: Pos2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DragKind {
	Layers,
	ChainNodes,
}

pub(super) fn accepts(kinds: DragDropKinds, kind: DragKind) -> bool {
	match kinds {
		DragDropKinds::None => false,
		DragDropKinds::Layers => kind == DragKind::Layers,
		DragDropKinds::LayersAndChainNodes => true,
	}
}

fn calculate_drag_index(state: &LayersState, frame: &ListFrame, client_y: f32) -> DraggingData {
	let mut data = DraggingData::default();

	let list_top = frame.list_top;
	for row in &frame.rows {
		let listing = &state.layers[row.index];
		let children_allowed = row.entry.children_allowed || listing.children_present;

		let rects = std::iter::once((row.rect, false)).chain(row.chain_rows.iter().map(|chain_row| (chain_row.rect, true)));
		for (rect, is_chain_row) in rects {
			if rect.min.y > client_y || rect.max.y < client_y {
				continue;
			}
			let pointer_percentage = if is_chain_row { 1. } else { (client_y - rect.min.y) / rect.height() };

			let bottom = row.chain_rows.last().map_or(rect.max.y, |chain_row| chain_row.rect.max.y);
			let before = pointer_percentage < if children_allowed { 0.25 } else { 0.5 };
			if before {
				data.insert_parent_id = listing.parent_id;
				data.insert_depth = listing.depth - 1;
				data.insert_index = Some(listing.folder_index);
				data.marker_height = rect.min.y - list_top;
			} else if children_allowed && (pointer_percentage < 0.75 || (listing.children_present && listing.expanded)) {
				data.insert_parent_id = Some(listing.id);
				data.insert_depth = listing.depth;
				data.insert_index = Some(0);
				data.highlight_folder_index = Some(row.index);
			} else {
				data.insert_parent_id = listing.parent_id;
				data.insert_depth = listing.depth - 1;
				data.insert_index = Some(listing.folder_index + 1);
				data.marker_height = bottom - list_top;
			}
		}
	}

	let list_bottom = list_top + state.list_height;
	if state.end_rendered == state.layers.len() && list_bottom < client_y {
		data.insert_parent_id = None;
		data.insert_depth = 0;
		data.insert_index = Some(state.layers.iter().filter(|listing| listing.depth == 1).count());
		data.marker_height = list_bottom - list_top;
	}

	data
}

pub(super) fn layer_pointer_down(state: &mut LayersState, frame: &ListFrame, row: usize, part: LayerPart, position: Pos2) {
	if !state.draggable() {
		return;
	}
	let Some(layout) = frame.row(row) else { return };

	if let LayerPart::ChainItem(item) = part
		&& let Some(ChainSlot::Node { node, .. }) = layout.chain_items.get(item).and_then(|item| item.slot)
	{
		chain_node_pointer_down(state, layout.entry, node, position);
		return;
	}

	state.internal_drag_state = Some(InternalDragState {
		active: false,
		layer_id: state.layers[row].id,
		start: position,
	});
}

pub(super) fn auto_scroll_drag(state: &mut LayersState, frame: &ListFrame, pointer: Pos2, start: Pos2, kind: DragKind) {
	state.last_drag_pointer = Some(pointer);

	let speed = frame.drop_target_bounds(kind).map_or(1., |drop_targets| speed_while_aiming_at(start, pointer, drop_targets));
	state.auto_scroller.update(frame.list_area, pointer, speed);
}

pub(super) fn stop_auto_scroll(state: &mut LayersState) {
	state.last_drag_pointer = None;
	state.auto_scroller.stop();
}

pub(super) fn dragging_pointer_move(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, pointer: Pos2) {
	if state.chain_drag_state.is_some() {
		chain_dragging_pointer_move(state, frame, pointer);
		return;
	}

	let Some(drag) = &mut state.internal_drag_state else { return };
	let start = drag.start;

	if !drag.active {
		if (pointer - start).length() <= DRAG_THRESHOLD {
			return;
		}

		drag.active = true;
		state.drag_in_panel = true;
		state.layer_to_clip_upon_click = None;
		if !cx.stores.node_graph.selected.contains(&drag.layer_id) {
			state.fake_highlight_of_not_yet_selected_layer_being_dragged = Some(drag.layer_id);
		}
	}

	state.drag_drop_target = frame.droppable_at(pointer, DragKind::Layers);
	auto_scroll_drag(state, frame, pointer, start, DragKind::Layers);
	if state.drag_drop_target.is_some() || frame.over_bottom_bar(pointer) {
		state.dragging_data = None;
		return;
	}

	state.dragging_data = Some(calculate_drag_index(state, frame, pointer.y));
}

pub(super) fn dragging_pointer_up(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, modifiers: Modifiers) {
	if state.chain_drag_state.is_some() {
		chain_dragging_pointer_up(state, cx, frame, modifiers);
		return;
	}

	if let Some(drag) = state.internal_drag_state.as_ref().filter(|drag| drag.active)
		&& (state.drag_drop_target.is_some() || state.dragging_data.is_some())
	{
		if !cx.stores.node_graph.selected.contains(&drag.layer_id) {
			cx.send(EditorCommand::SelectLayer {
				id: drag.layer_id.0,
				ctrl: false,
				shift: false,
			});
		}
		state.just_finished_drag = true;

		if let Some(droppable) = state.drag_drop_target {
			cx.send(EditorCommand::WidgetValueDragDrop {
				layout_target: droppable.layout_target,
				widget_id: droppable.widget_id,
			});
		} else if let Some(data) = &state.dragging_data {
			let (insert_parent_id, insert_index) = (data.insert_parent_id.map(|id| id.0), data.insert_index);
			if modifiers.alt {
				cx.send(EditorCommand::DuplicateLayerInTree { insert_parent_id, insert_index });
			} else {
				cx.send(EditorCommand::MoveLayerInTree { insert_parent_id, insert_index });
			}
		}
	}

	abort_drag(state);
}

/// Follows files dragged from outside the app over the list, giving what dropping them there would do.
pub(super) fn incoming_drag_move(state: &mut LayersState, frame: &ListFrame, drag: Option<IncomingDrag>) -> Option<IngestAction> {
	// The insertion marker and auto-scroll are in use by the panel's own drag
	if state.internal_drag_state.is_some() || state.chain_drag_state.is_some() {
		return None;
	}

	let pointer = drag.filter(|drag| drag.has_files && state.draggable()).map(|drag| drag.position);
	let over_list_area = pointer.map(|pointer| (pointer, frame.target_at(pointer))).filter(|(_, target)| *target != Target::Outside);
	let Some((pointer, target)) = over_list_area else {
		if state.drag_in_panel {
			abort_drag(state);
		}
		return None;
	};
	if matches!(target, Target::ListArea | Target::Scrollbar) {
		return None;
	}

	// Only moves update the auto-scroller, so it can rest while the pointer is still and away from the edges
	if state.last_drag_pointer != Some(pointer) {
		state.last_drag_pointer = Some(pointer);
		state.auto_scroller.update(frame.list_area, pointer, 1.);
	}

	// Among the root's layers there's no parent layer to name, so the drop is placed like a paste
	let data = calculate_drag_index(state, frame, pointer.y);
	let action = match (data.insert_parent_id, data.insert_index) {
		(Some(parent), Some(insert_index)) => IngestAction::DropOnLayers {
			parent: LayerNodeIdentifier::new_unchecked(parent),
			insert_index: insert_index as u32,
		},
		_ => IngestAction::Paste,
	};

	state.drag_in_panel = true;
	state.dragging_data = Some(data);
	Some(action)
}

fn abort_drag(state: &mut LayersState) {
	state.internal_drag_state = None;
	state.dragging_data = None;
	state.fake_highlight_of_not_yet_selected_layer_being_dragged = None;
	state.drag_in_panel = false;
	state.drag_drop_target = None;
	stop_auto_scroll(state);
}

pub(super) fn abort_drags(state: &mut LayersState) {
	if state.internal_drag_state.is_some() {
		abort_drag(state);
	}
	if state.chain_drag_state.is_some() {
		abort_chain_drag(state);
	}
}

pub(super) fn abort_active_drags(state: &mut LayersState) -> bool {
	let dragging = state.dragging();
	if dragging {
		state.just_finished_drag = true;
		abort_drags(state);
	}
	dragging
}
