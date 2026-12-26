use super::docking::detect_docking_edge;
use super::{PanelOutput, PanelProps};
use crate::components::editor::{self, Cx};
use crate::stores::panel_drag::{CrossPanelDrag, DockingEdge, DragHover, PanelBounds, PanelDragStore};
use crate::utility_functions::context_menu_areas;
use egui::{Event, Key, PointerButton, Pos2, Rect, Ui};

const DRAG_ACTIVATION_DISTANCE: f32 = 5.;

#[derive(Clone, Copy)]
struct DragStart {
	tab_index: usize,
	pointer: Pos2,
	is_group_drag: bool,
}

#[derive(Clone, Default)]
pub(super) struct TabDrag {
	start: Option<DragStart>,
	pub(super) dragging: bool,
	pub(super) insertion: Option<(usize, f32)>,
	last_pointer_x: f32,
}

pub(super) struct TabBar<'a> {
	pub(super) props: &'a PanelProps,
	pub(super) group: Rect,
	pub(super) tabs: Vec<Rect>,
	pub(super) buttons: Vec<Vec<Rect>>,
}

fn unobstructed(ui: &Ui, position: Pos2) -> bool {
	ui.ctx().layer_id_at(position) == Some(ui.layer_id())
}

pub(super) fn process_events(ui: &Ui, cx: &mut Cx, drag: &mut TabDrag, bar: &TabBar, rename_input: Option<Rect>, output: &mut PanelOutput) {
	let events: Vec<Event> = ui.input(|input| {
		input
			.events
			.iter()
			.filter(|event| {
				matches!(
					event,
					Event::PointerMoved(_) | Event::PointerButton { .. } | Event::Key { key: Key::Escape, pressed: true, .. } | Event::WindowFocused(false)
				)
			})
			.cloned()
			.collect()
	});
	if drag.start.is_some() && !events.is_empty() {
		ui.ctx().request_repaint();
	}
	// A press while another button is held belongs to what that button is doing
	let other_button_held = ui.input(|input| [PointerButton::Secondary, PointerButton::Middle].into_iter().any(|button| input.pointer.button_down(button)));
	let store = &mut cx.stores.panel_drag;
	for event in events {
		match event {
			Event::PointerButton {
				pos,
				button: PointerButton::Primary,
				pressed: true,
				..
			} if drag.start.is_none() && !other_button_held => {
				if !bar.group.contains(pos) || !unobstructed(ui, pos) || rename_input.is_some_and(|input| input.contains(pos)) {
					continue;
				}
				match bar.tabs.iter().position(|tab| tab.contains(pos)) {
					Some(tab_index) if !bar.buttons[tab_index].iter().any(|button| button.contains(pos)) => tab_pointer_down(drag, bar, tab_index, pos, output),
					Some(_) => {}
					None => tab_bar_pointer_down(drag, bar, pos),
				}
			}
			Event::PointerMoved(pos) if drag.start.is_some() => editor::last_frame(ui.ctx(), |last| drag_pointer_move(drag, store, &last.panels, bar, pos)),
			Event::PointerButton {
				button: PointerButton::Primary,
				pressed: false,
				..
			} if drag.start.is_some() => drag_pointer_up(drag, store, bar, output),
			Event::PointerButton {
				pos,
				button: PointerButton::Secondary,
				pressed: true,
				..
			} => {
				let was_dragging = drag.dragging;
				if drag.start.is_some() {
					end_drag(drag, store);
				}
				if !was_dragging && bar.props.actions.context_menu && bar.group.contains(pos) && unobstructed(ui, pos) && context_menu_areas::opens_at(ui.ctx(), pos) {
					output.context_menu_requested = bar.tabs.iter().position(|tab| tab.contains(pos));
				}
			}
			Event::Key { .. } | Event::WindowFocused(_) if drag.start.is_some() => end_drag(drag, store),
			_ => {}
		}
	}
}

fn tab_bar_pointer_down(drag: &mut TabDrag, bar: &TabBar, pointer: Pos2) {
	let actions = bar.props.actions;
	if !actions.cross_panel_drop && !actions.split_drop {
		return;
	}

	*drag = TabDrag {
		start: Some(DragStart {
			tab_index: bar.props.tab_active_index,
			pointer,
			is_group_drag: true,
		}),
		..Default::default()
	};
}

fn tab_pointer_down(drag: &mut TabDrag, bar: &TabBar, tab_index: usize, pointer: Pos2, output: &mut PanelOutput) {
	let actions = bar.props.actions;

	if actions.click {
		output.clicked = Some(tab_index);
	}

	let can_reorder = actions.reorder && bar.props.tab_labels.len() > 1;
	let can_cross_panel_drag = actions.cross_panel_drop;
	if !can_reorder && !can_cross_panel_drag {
		return;
	}

	*drag = TabDrag {
		start: Some(DragStart {
			tab_index,
			pointer,
			is_group_drag: false,
		}),
		..Default::default()
	};
}

fn drag_pointer_move(drag: &mut TabDrag, store: &mut PanelDragStore, panels: &[PanelBounds], bar: &TabBar, pointer: Pos2) {
	let Some(start) = drag.start else { return };
	let props = bar.props;
	let actions = props.actions;

	if !drag.dragging {
		let delta = (pointer - start.pointer).abs();
		if delta.x < DRAG_ACTIVATION_DISTANCE && delta.y < DRAG_ACTIVATION_DISTANCE {
			return;
		}

		drag.dragging = true;

		if start.is_group_drag && (actions.cross_panel_drop || actions.split_drop) {
			store.drag = Some(CrossPanelDrag {
				source_panel_id: props.panel_id,
				dragged_tabs: props.panel_types.clone(),
				source_tab_index: props.tab_active_index,
				dragging_group: true,
			});
		} else if !start.is_group_drag && actions.cross_panel_drop {
			store.drag = Some(CrossPanelDrag {
				source_panel_id: props.panel_id,
				dragged_tabs: props.panel_types.get(start.tab_index).copied().into_iter().collect(),
				source_tab_index: start.tab_index,
				dragging_group: false,
			});
		}
	}

	drag.last_pointer_x = pointer.x;

	if bar.group.contains(pointer) {
		calculate_insertion_index(drag, bar);
		store.hover = None;
		return;
	}

	drag.insertion = None;

	if !actions.cross_panel_drop && !actions.split_drop {
		return;
	}

	if actions.cross_panel_drop {
		let tab_bar_target = panels.iter().find_map(|panel| {
			let (rect, tabs) = panel.tab_bar.as_ref()?;
			(panel.panel_id != props.panel_id && rect.contains(pointer)).then(|| (panel.panel_id, insertion_point(pointer.x, *rect, tabs)))
		});
		if let Some((target_panel_id, (index, marker_left))) = tab_bar_target {
			store.hover = Some(DragHover::TabBar {
				panel_id: target_panel_id,
				insertion_index: index,
				marker_left,
			});
			return;
		}
	}

	let panel_body = panels
		.iter()
		.find(|panel| panel.body.contains(pointer))
		.map(|panel| (panel.panel_id, panel.body, panel.tab_bar.is_some()));
	if let Some((body_panel_id, rect, target_is_dockable)) = panel_body {
		let center_allowed = body_panel_id == props.panel_id || (actions.cross_panel_drop && target_is_dockable);
		store.hover = Some(DragHover::Docking {
			panel_id: body_panel_id,
			edge: detect_docking_edge(pointer, rect, center_allowed),
		});
		return;
	}

	store.hover = None;
}

fn drag_pointer_up(drag: &mut TabDrag, store: &mut PanelDragStore, bar: &TabBar, output: &mut PanelOutput) {
	let props = bar.props;
	let actions = props.actions;
	if drag.dragging
		&& let Some(start) = drag.start
	{
		match store.drag.as_ref().zip(store.hover) {
			Some((cross, DragHover::Docking { panel_id, edge })) => match edge {
				DockingEdge::Center => {
					if cross.dragging_group {
						if actions.group_drop {
							output.group_dropped = Some((panel_id, usize::MAX));
						}
					} else if actions.cross_panel_drop {
						output.cross_panel_dropped = Some((panel_id, usize::MAX));
					}
				}
				DockingEdge::Split(direction) => {
					if actions.split_drop {
						let active_tab_index = if cross.dragging_group { cross.source_tab_index } else { 0 };
						output.split_dropped = Some((panel_id, direction, cross.dragged_tabs.clone(), active_tab_index));
					}
				}
			},
			Some((cross, DragHover::TabBar { panel_id, insertion_index, .. })) if actions.cross_panel_drop && panel_id != props.panel_id => {
				if cross.dragging_group {
					if actions.group_drop {
						output.group_dropped = Some((panel_id, insertion_index));
					}
				} else {
					output.cross_panel_dropped = Some((panel_id, insertion_index));
				}
			}
			_ => {
				if let Some((insertion_index, _)) = drag.insertion {
					let old_index = start.tab_index;

					let new_index = if insertion_index > old_index { insertion_index - 1 } else { insertion_index };

					if old_index != new_index && actions.reorder {
						output.reordered = Some((old_index, new_index));
					}
				}
			}
		}
	}

	end_drag(drag, store);
}

fn end_drag(drag: &mut TabDrag, store: &mut PanelDragStore) {
	*drag = TabDrag::default();
	store.end_cross_panel_drag();
}

fn insertion_point(pointer_x: f32, tab_bar: Rect, tabs: &[Rect]) -> (usize, f32) {
	let mut best_index = 0;
	let mut best_marker_left = 0.;

	for (index, tab) in tabs.iter().enumerate() {
		if pointer_x > tab.center().x {
			best_index = index + 1;
			best_marker_left = tab.max.x - tab_bar.min.x;
		} else {
			best_marker_left = tab.min.x - tab_bar.min.x;
			break;
		}
	}

	(best_index, best_marker_left.max(2.))
}

pub(super) fn calculate_insertion_index(drag: &mut TabDrag, bar: &TabBar) {
	drag.insertion = Some(insertion_point(drag.last_pointer_x, bar.group, &bar.tabs));
}

#[cfg(test)]
mod tests {
	use super::super::PanelActions;
	use super::*;
	use crate::stores::Stores;
	use egui::{Context, Modifiers, RawInput, pos2, vec2};
	use graphite_editor::messages::portfolio::utility_types::PanelType;

	#[test]
	fn a_tab_drag_ends_without_a_drop_once_the_window_loses_focus() {
		let props = PanelProps {
			panel_id: 1,
			is_document_panel: false,
			panel_types: vec![PanelType::Layers],
			tab_labels: Vec::new(),
			tab_active_index: 0,
			tab_close_buttons: false,
			tab_min_widths: false,
			begin_rename: None,
			actions: PanelActions {
				cross_panel_drop: true,
				..Default::default()
			},
		};
		let bar = TabBar {
			props: &props,
			group: Rect::from_min_size(Pos2::ZERO, vec2(300., 28.)),
			tabs: Vec::new(),
			buttons: Vec::new(),
		};
		let mut drag = TabDrag {
			start: Some(DragStart {
				tab_index: 0,
				pointer: pos2(10., 10.),
				is_group_drag: false,
			}),
			dragging: true,
			..Default::default()
		};
		let panel_drag = PanelDragStore {
			drag: Some(CrossPanelDrag {
				source_panel_id: 1,
				dragged_tabs: vec![PanelType::Layers],
				source_tab_index: 0,
				dragging_group: false,
			}),
			hover: Some(DragHover::Docking {
				panel_id: 2,
				edge: DockingEdge::Center,
			}),
		};
		let mut stores = Stores { panel_drag, ..Default::default() };

		let released = Event::PointerButton {
			pos: pos2(500., 300.),
			button: PointerButton::Primary,
			pressed: false,
			modifiers: Modifiers::NONE,
		};
		let input = RawInput {
			events: vec![Event::WindowFocused(false), released],
			..Default::default()
		};
		let mut output = PanelOutput::default();
		Context::default()
			.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut stores,
					commands: &mut Vec::new(),
				};
				process_events(ui, &mut cx, &mut drag, &bar, None, &mut output);
			})
			.textures_delta
			.clear();
		assert!(output.cross_panel_dropped.is_none());
		assert!(drag.start.is_none() && stores.panel_drag.drag.is_none());
	}

	#[test]
	fn the_insertion_point_is_the_gap_nearest_the_pointer_and_at_least_2px_in() {
		let bar = Rect::from_min_size(Pos2::ZERO, vec2(300., 28.));
		let tabs = [Rect::from_min_max(pos2(0., 0.), pos2(100., 28.)), Rect::from_min_max(pos2(101., 0.), pos2(201., 28.))];
		assert_eq!(insertion_point(10., bar, &tabs), (0, 2.));
		assert_eq!(insertion_point(60., bar, &tabs), (1, 101.));
		assert_eq!(insertion_point(250., bar, &tabs), (2, 201.));
	}
}
