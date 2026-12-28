use super::LayersState;
use super::chain::ChainSlot;
use super::input::drag_toggle_click;
use super::layout::ListFrame;
use super::rename::EditingKind;
use super::target::{ChainRowPart, LayerPart, Target};
use crate::components::editor::Cx;
use crate::components::layout::floating_menu;
use egui::{Modifiers, Pos2};
use graph_craft::document::NodeId;
use graphite_desktop_ui_types::{MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT};
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone, Copy)]
pub(super) struct LastClick {
	target: Target,
	time: f64,
	position: Pos2,
}

impl LastClick {
	/// Whether pressing this may begin the second click of a double-click.
	pub(super) fn may_repeat(&self, target: Target, position: Pos2) -> bool {
		target == self.target && (position - self.position).abs().max_elem() <= MULTICLICK_ALLOWED_TRAVEL as f32
	}
}

fn select_layer(state: &LayersState, cx: &mut Cx, row: usize, accel: bool, shift: bool) {
	if state.editing_at(row, EditingKind::Layer).is_some() {
		return;
	}

	cx.send(EditorCommand::SelectLayer {
		id: state.layers[row].id.0,
		ctrl: accel,
		shift,
	});
}

fn accel_keys(modifiers: Modifiers) -> (bool, bool) {
	let opposite_accel = if cfg!(target_os = "macos") { modifiers.ctrl } else { modifiers.mac_cmd };
	(modifiers.command, opposite_accel)
}

fn select_layer_with_modifiers(state: &LayersState, cx: &mut Cx, frame: &ListFrame, row: usize, modifiers: Modifiers) {
	if state.just_finished_drag {
		return;
	}

	let (accel, opposite_accel) = accel_keys(modifiers);

	if let Some(clip_row) = state.layer_to_clip(frame, modifiers.alt) {
		cx.send(EditorCommand::ClipLayer { id: state.layers[clip_row].id.0 });
	} else if !opposite_accel && !modifiers.alt {
		select_layer(state, cx, row, accel, modifiers.shift);
	}
}

fn chain_node_click(state: &LayersState, cx: &mut Cx, row: usize, node_id: NodeId, modifiers: Modifiers) {
	if state.just_finished_drag {
		return;
	}

	let (accel, opposite_accel) = accel_keys(modifiers);
	if opposite_accel || modifiers.alt {
		return;
	}

	cx.send(EditorCommand::SelectChainNode {
		layer: state.layers[row].id.0,
		node_id: node_id.0,
		ctrl: accel,
		shift: modifiers.shift,
	});
}

fn deselect_all_layers(state: &LayersState, cx: &mut Cx) {
	if state.just_finished_drag {
		return;
	}

	cx.send(EditorCommand::DeselectAllLayers {});
}

pub(super) fn click(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, target: Target, position: Pos2, modifiers: Modifiers, time: f64) {
	if state.drag_toggle.take_suppressed(target) || matches!(target, Target::Outside | Target::ListArea | Target::Scrollbar) {
		return;
	}

	// A click that only closed a menu still counts toward a double-click
	if !floating_menu::click_canceled(&frame.ctx) {
		act_on_click(state, cx, frame, target, modifiers);
	}

	let double = state
		.last_click
		.is_some_and(|last| last.target == target && time - last.time <= MULTICLICK_TIMEOUT.as_secs_f64() && (position - last.position).abs().max_elem() <= MULTICLICK_ALLOWED_TRAVEL as f32);
	if double {
		state.last_click = None;
		double_click(state, cx, frame, target);
	} else {
		state.last_click = Some(LastClick { target, time, position });
	}
}

fn act_on_click(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, target: Target, modifiers: Modifiers) {
	match target {
		Target::Outside | Target::ListArea | Target::Scrollbar => {}
		Target::List => deselect_all_layers(state, cx),
		Target::Layer {
			part: LayerPart::Visibility | LayerPart::Lock,
			..
		}
		| Target::ChainRow { part: ChainRowPart::Visibility, .. } => {
			state.hover_icon_suppressed = Some(target);
			drag_toggle_click(cx, frame, target);
		}
		Target::Layer { row, part } => {
			let Some(layout) = frame.row(row) else { return };
			match part {
				LayerPart::ExpandArrow => {
					if state.layers[row].children_present {
						let (accel, _) = accel_keys(modifiers);
						cx.send(EditorCommand::ToggleLayerExpansion {
							tree_path: state.layers[row].tree_path.iter().map(|id| id.0).collect(),
							recursive: modifiers.alt || accel,
						});
					}
				}
				LayerPart::ChainItem(item) => match layout.chain_items.get(item).and_then(|item| item.slot) {
					Some(ChainSlot::Node { node, .. }) => chain_node_click(state, cx, row, node.id, modifiers),
					_ => select_layer_with_modifiers(state, cx, frame, row, modifiers),
				},
				LayerPart::ChainButton | LayerPart::LayerIcon if !layout.entry.chain_nodes.is_empty() => cx.send(EditorCommand::ToggleLayerChainExpanded { id: state.layers[row].id.0 }),
				_ => select_layer_with_modifiers(state, cx, frame, row, modifiers),
			}
		}
		Target::ChainRow { row, node_index, .. } => {
			let Some(node) = frame.row(row).and_then(|layout| layout.entry.chain_nodes.get(node_index)) else {
				return;
			};
			chain_node_click(state, cx, row, node.id, modifiers);
		}
	}
}

fn double_click(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, target: Target) {
	match target {
		Target::Layer { row, part } => {
			let Some(layout) = frame.row(row) else { return };
			match part {
				LayerPart::ChainItem(item) => {
					if let Some(ChainSlot::Node { node, .. }) = layout.chain_items.get(item).and_then(|item| item.slot) {
						cx.send(EditorCommand::ShowNodeInGraph { node_id: node.id.0 });
					}
				}
				LayerPart::LayerIcon if layout.entry.chain_nodes.is_empty() => cx.send(EditorCommand::ShowNodeInGraph { node_id: state.layers[row].id.0 }),
				LayerPart::Name if state.editing_at(row, EditingKind::Layer).is_none() => {
					state.pending_edit = Some((row, EditingKind::Layer));
				}
				_ => {}
			}
		}
		Target::ChainRow { row, node_index, part } => {
			let Some(node) = frame.row(row).and_then(|layout| layout.entry.chain_nodes.get(node_index)) else {
				return;
			};
			match part {
				ChainRowPart::Icon => cx.send(EditorCommand::ShowNodeInGraph { node_id: node.id.0 }),
				ChainRowPart::Name => {
					let kind = EditingKind::ChainNode(node.id);
					if state.editing_at(row, kind).is_none() {
						state.pending_edit = Some((row, kind));
					}
				}
				_ => {}
			}
		}
		_ => {}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::pos2;

	#[test]
	fn only_a_press_on_what_was_clicked_about_where_it_was_may_double_click() {
		let click = LastClick {
			target: Target::ChainRow {
				row: 0,
				node_index: 0,
				part: ChainRowPart::Name,
			},
			time: 0.,
			position: pos2(50., 50.),
		};
		assert!(click.may_repeat(click.target, pos2(51., 49.)));
		assert!(!click.may_repeat(click.target, pos2(50., 90.)));
		assert!(!click.may_repeat(Target::Outside, pos2(51., 49.)), "just off the edge of the list");
	}
}
