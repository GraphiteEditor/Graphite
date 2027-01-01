use super::LayersState;
use super::chain::ChainSlot;
use super::drag::{DRAG_THRESHOLD, DragKind, auto_scroll_drag, stop_auto_scroll};
use super::layout::{ListFrame, RowLayout};
use super::target::Target;
use crate::components::editor::Cx;
use egui::{Modifiers, Pos2};
use graph_craft::document::NodeId;
use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelChainNode, LayerPanelEntry};
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone)]
pub(super) struct ChainDragState {
	pub(super) active: bool,
	layer_id: NodeId,
	node_ids: Vec<NodeId>,
	start: Pos2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowEdge {
	Top,
	Bottom,
}

#[derive(Clone, Copy)]
pub(super) struct ChainDrop {
	pub(super) row: usize,
	gap: usize,
	pub(super) marker: ChainMarker,
}

#[derive(Clone, Copy)]
pub(super) enum ChainMarker {
	Inline(f32),
	NodeRow(usize, RowEdge),
}

pub(super) fn chain_node_pointer_down(state: &mut LayersState, entry: &LayerPanelEntry, chain_node: &LayerPanelChainNode, position: Pos2) {
	if !chain_node.reorderable {
		return;
	}

	let node_ids = if chain_node.selected {
		entry.chain_nodes.iter().filter(|node| node.reorderable && node.selected).map(|node| node.id).collect()
	} else {
		vec![chain_node.id]
	};

	state.chain_drag_state = Some(ChainDragState {
		active: false,
		layer_id: entry.id,
		node_ids,
		start: position,
	});
}

pub(super) fn chain_dragging_pointer_move(state: &mut LayersState, frame: &ListFrame, pointer: Pos2) {
	let Some(drag) = &mut state.chain_drag_state else { return };
	let start = drag.start;

	if !drag.active {
		if (pointer - start).length() <= DRAG_THRESHOLD {
			return;
		}

		drag.active = true;
		state.drag_in_panel = true;
		state.layer_to_clip_upon_click = None;
	}

	state.chain_drop = None;

	state.chain_drag_drop_target = frame.droppable_at(pointer, DragKind::ChainNodes);
	auto_scroll_drag(state, frame, pointer, start, DragKind::ChainNodes);
	if state.chain_drag_drop_target.is_some() || frame.over_bottom_bar(pointer) {
		return;
	}

	let target = frame.target_at(pointer);
	let Some(layout) = target.row().and_then(|row| frame.row(row)) else { return };
	state.chain_drop = match target {
		Target::ChainRow { .. } => calculate_chain_row_insert_index(layout, pointer.y),
		_ if !layout.chain_rows.is_empty() => calculate_chain_row_insert_index(layout, layout.rect.max.y),
		_ => Some(calculate_chain_insert_index(layout, pointer.x)),
	};
}

fn nearest<T>(edges: impl IntoIterator<Item = (f32, T)>, position: f32) -> Option<(f32, T)> {
	edges.into_iter().min_by(|a, b| (a.0 - position).abs().total_cmp(&(b.0 - position).abs()))
}

fn calculate_chain_insert_index(row: &RowLayout, client_x: f32) -> ChainDrop {
	let mut edges: Vec<(f32, usize)> = Vec::new();
	if row.chain_fits {
		for item in &row.chain_items {
			let gaps = match item.slot {
				Some(ChainSlot::Node {
					reorderable_position: Some(position), ..
				}) => Some((position, position + 1)),
				Some(_) => None,
				None => row.ellipsis.as_ref().and_then(|ellipsis| ellipsis.gap_before.zip(ellipsis.gap_after)),
			};
			if let Some((before, after)) = gaps {
				edges.push((item.rect.min.x, before));
				edges.push((item.rect.max.x, after));
			}
		}
	}

	let (marker_x, gap) = nearest(edges, client_x).unwrap_or_else(|| {
		let index = row.entry.chain_nodes.iter().filter(|node| node.reorderable).count();
		let fixed_source = if row.chain_fits {
			row.chain_items.iter().rev().find(|item| matches!(item.slot, Some(ChainSlot::Node { .. })))
		} else {
			None
		};
		(fixed_source.map_or(row.chain.min.x, |item| item.rect.max.x), index)
	});

	ChainDrop {
		row: row.index,
		gap,
		marker: ChainMarker::Inline(marker_x - row.rect.min.x),
	}
}

fn calculate_chain_row_insert_index(row: &RowLayout, client_y: f32) -> Option<ChainDrop> {
	let first = row.chain_rows.first()?;

	let mut edges: Vec<(f32, (usize, usize, RowEdge))> = Vec::new();
	for chain_row in &row.chain_rows {
		let Some(gap_before) = chain_row.reorderable_position else { continue };
		edges.push((chain_row.rect.min.y, (gap_before + 1, chain_row.node_index, RowEdge::Top)));
		edges.push((chain_row.rect.max.y, (gap_before, chain_row.node_index, RowEdge::Bottom)));
	}

	let (gap, node_index, edge) = nearest(edges, client_y).map_or((0, first.node_index, RowEdge::Top), |(_, edge)| edge);
	Some(ChainDrop {
		row: row.index,
		gap,
		marker: ChainMarker::NodeRow(node_index, edge),
	})
}

pub(super) fn chain_dragging_pointer_up(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, modifiers: Modifiers) {
	if let Some(drag) = state.chain_drag_state.as_ref().filter(|drag| drag.active) {
		state.just_finished_drag = true;

		let target = state.chain_drop.and_then(|drop| Some((frame.row(drop.row)?.entry, drop.gap)));
		if let Some(droppable) = state.chain_drag_drop_target {
			cx.send(EditorCommand::SelectNodes {
				ids: drag.node_ids.iter().map(|id| id.0).collect(),
			});
			cx.send(EditorCommand::WidgetValueDragDrop {
				layout_target: droppable.layout_target,
				widget_id: droppable.widget_id,
			});
		} else if let Some((target_entry, chain_insert_index)) = target {
			let reorderable_ids: Vec<NodeId> = target_entry.chain_nodes.iter().filter(|node| node.reorderable).map(|node| node.id).collect();

			let already_in_place = target_entry.id == drag.layer_id
				&& drag
					.node_ids
					.iter()
					.map(|id| reorderable_ids.iter().position(|reorderable| reorderable == id))
					.collect::<Option<Vec<usize>>>()
					.is_some_and(|mut positions| {
						positions.sort_unstable();
						let (first, last) = (positions[0], positions[positions.len() - 1]);
						last - first + 1 == positions.len() && (first..=last + 1).contains(&chain_insert_index)
					});

			let node_ids: Vec<u64> = drag.node_ids.iter().map(|id| id.0).collect();
			let insert_index = reorderable_ids.len().saturating_sub(chain_insert_index);

			if modifiers.alt {
				cx.send(EditorCommand::DuplicateChainNodes {
					node_ids,
					layer: target_entry.id.0,
					insert_index,
				});
			} else if !already_in_place {
				cx.send(EditorCommand::MoveChainNodes {
					node_ids,
					layer: target_entry.id.0,
					insert_index,
				});
			}
		}
	}

	abort_chain_drag(state);
}

pub(super) fn abort_chain_drag(state: &mut LayersState) {
	state.chain_drag_state = None;
	state.chain_drop = None;
	state.chain_drag_drop_target = None;
	state.drag_in_panel = false;
	stop_auto_scroll(state);
}
