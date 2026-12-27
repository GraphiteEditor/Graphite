use super::LayersState;
use super::chain::ChainSlot;
use super::input::FrameInput;
use super::layout::ListFrame;
use super::target::{ChainRowPart, LayerPart, Target};
use crate::components::editor::{self, Cx};
use crate::stores::tooltip::TooltipContent;
use egui::{Event, Id, Ui};
use graphite_editor::messages::portfolio::document::utility_types::nodes::LayerPanelChainNode;
use graphite_wasm_wrapper::EditorCommand;

pub(super) fn update_hover(state: &mut LayersState, cx: &mut Cx, input: &FrameInput, hover: Target) {
	let moved = input.events.iter().any(|event| matches!(event, Event::PointerMoved(position) if Some(*position) != state.last_pointer));
	state.last_pointer = input.pointer;

	if state.hover_paused_by_scroll && moved {
		state.hover_paused_by_scroll = false;
	}
	let row = if state.hover_paused_by_scroll { None } else { hover.row() };

	let id = row.and_then(|row| state.layers.get(row)).map(|listing| listing.id);
	if id != state.hovered_layer_sent {
		state.hovered_layer_sent = id;
		cx.send(EditorCommand::SetLayersPanelHoveredLayer { id: id.map(|id| id.0) });
	}
}

pub(super) fn clipping_hover(state: &mut LayersState, frame: &ListFrame, input: &FrameInput, target: Target) {
	if state.drag_in_panel {
		return;
	}

	let (Target::Layer { row, .. }, Some(pointer)) = (target, input.pointer) else {
		state.layer_to_clip_upon_click = None;
		return;
	};
	let Some(layout) = frame.row(row) else {
		state.layer_to_clip_upon_click = None;
		return;
	};

	const DISTANCE: f32 = 6.;
	let near_top = pointer.y - layout.rect.min.y < DISTANCE;
	let near_bottom = layout.rect.max.y - pointer.y < DISTANCE;

	if !near_top && !near_bottom {
		state.layer_to_clip_upon_click = None;
		return;
	}

	let above = if near_top { row.checked_sub(1) } else { Some(row) };
	if above.is_some() {
		state.layer_to_clip_upon_click = above;
	}
}

fn chain_node_tooltip_label(node: &LayerPanelChainNode) -> String {
	if node.name == node.implementation_name {
		node.name.clone()
	} else {
		format!("{} ({})", node.implementation_name, node.name)
	}
}

pub(super) fn offer_tooltip(ui: &Ui, cx: &Cx, state: &LayersState, frame: &ListFrame, hover: Target) {
	let tooltip = match hover {
		Target::Layer { row, part } => {
			let (Some(layout), Some(listing)) = (frame.row(row), state.layers.get(row)) else { return };
			let entry = layout.entry;
			match part {
				LayerPart::Visibility => TooltipContent::new(
					if entry.visible { "Hide" } else { "Show" },
					if listing.parents_visible {
						""
					} else {
						"A parent of this layer is hidden and that status is being inherited."
					},
					&None,
				),
				LayerPart::ExpandArrow => {
					let description = if listing.expanded {
						"Hide this layer's children. (To recursively collapse all descendants, perform the shortcut shown.)"
					} else {
						"Show this layer's children. (To recursively expand all descendants, perform the shortcut shown.)"
					};
					let contained = if listing.ancestor_of_selected && !listing.expanded {
						"\n\nA selected layer is currently contained within."
					} else {
						""
					};
					TooltipContent::new(
						if listing.expanded { "Collapse (All)" } else { "Expand (All)" },
						&format!("{description}{contained}"),
						&cx.stores.tooltip.alt_click_shortcut,
					)
				}
				LayerPart::Lock => {
					if layout.lock_placeholder {
						return;
					}
					TooltipContent::new(
						if entry.unlocked { "Lock" } else { "Unlock" },
						if listing.parents_unlocked {
							""
						} else {
							"A parent of this layer is locked and that status is being inherited."
						},
						&None,
					)
				}
				LayerPart::ChainItem(item) => match layout.chain_items.get(item).and_then(|item| item.slot) {
					Some(ChainSlot::Node { node, .. }) => TooltipContent::new(&chain_node_tooltip_label(node), node.tool_target_description.as_deref().unwrap_or_default(), &None),
					Some(ChainSlot::Insertion { insertion }) => TooltipContent::new(&insertion.name, &insertion.description, &None),
					None => {
						let Some(ellipsis) = &layout.ellipsis else { return };
						let names: Vec<&str> = ellipsis.nodes.iter().map(|node| node.name.as_str()).collect();
						TooltipContent::new(&format!("{} More Nodes", ellipsis.nodes.len()), &names.join(", "), &None)
					}
				},
				LayerPart::ChainButton => {
					if entry.chain_nodes.is_empty() {
						return;
					}
					if entry.chain_expanded {
						TooltipContent::new("Collapse Chain", "Stop listing this layer's chain one node per row.", &None)
					} else {
						TooltipContent::new("Expand Chain", "List this layer's chain one node per row, beneath the layer.", &None)
					}
				}
				LayerPart::LayerIcon => TooltipContent::new(&entry.implementation_name, entry.tool_target_description.as_deref().unwrap_or_default(), &None),
				LayerPart::Row | LayerPart::Name => return,
				LayerPart::Clipped => TooltipContent::new(
					"Layer Clipped",
					"Clipping mask is active. To release it, target the bottom border of the layer and perform the shortcut shown.",
					&cx.stores.tooltip.alt_click_shortcut,
				),
			}
		}
		Target::ChainRow { row, node_index, part } => {
			let Some(node) = frame.row(row).and_then(|layout| layout.entry.chain_nodes.get(node_index)) else {
				return;
			};
			match part {
				ChainRowPart::Visibility => TooltipContent::new(if node.visible { "Hide" } else { "Show" }, "", &None),
				ChainRowPart::Icon => TooltipContent::new(&node.implementation_name, node.tool_target_description.as_deref().unwrap_or_default(), &None),
				_ => return,
			}
		}
		_ => return,
	};
	let source = Some(Id::unique(("layers-tooltip", hover)));
	editor::offer_tooltip(ui.ctx(), TooltipContent { source, ..tooltip });
}
