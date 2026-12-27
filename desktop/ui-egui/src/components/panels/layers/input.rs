use super::LayersState;
use super::chain_drag::chain_node_pointer_down;
use super::click::click;
use super::drag::{abort_active_drags, dragging_pointer_move, dragging_pointer_up, layer_pointer_down};
use super::layout::ListFrame;
use super::target::{Target, common_ancestor, contains, middle_drag_toggle_target};
use crate::components::editor::Cx;
use crate::utility_functions::context_menu_areas;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Ui};
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DragToggleGroup {
	LayerVisibility,
	LayerLock,
	/// Painted by the middle button, unlike the others.
	ChainVisibility,
}

pub(super) struct FrameInput {
	pub(super) events: Vec<Event>,
	pub(super) pointer: Option<Pos2>,
	pub(super) modifiers: Modifiers,
	pub(super) time: f64,
	pub(super) primary_down: bool,
	pub(super) secondary_down: bool,
	pub(super) middle_down: bool,
	pub(super) focused: bool,
}

impl FrameInput {
	pub(super) fn read(ui: &Ui) -> Self {
		ui.input(|input| Self {
			events: input
				.events
				.iter()
				.filter(|event| matches!(event, Event::PointerMoved(_) | Event::PointerButton { .. } | Event::Key { key: Key::Escape, .. }))
				.cloned()
				.collect(),
			pointer: input.pointer.latest_pos(),
			modifiers: input.modifiers,
			time: input.time,
			primary_down: input.pointer.primary_down(),
			secondary_down: input.pointer.secondary_down(),
			middle_down: input.pointer.middle_down(),
			focused: input.focused,
		})
	}
}

pub(super) fn process_events(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, input: &FrameInput) {
	for event in &input.events {
		match event {
			Event::PointerMoved(position) => {
				drag_toggle_pointer_move(state, cx, frame, *position);
				dragging_pointer_move(state, cx, frame, *position);
			}
			Event::PointerButton {
				pos,
				button: PointerButton::Primary,
				pressed: true,
				..
			} => pointer_down(state, frame, *pos),
			Event::PointerButton {
				pos,
				button: PointerButton::Primary,
				pressed: false,
				modifiers,
			} => pointer_up(state, cx, frame, *pos, *modifiers, input.time),
			Event::PointerButton {
				pos,
				button: PointerButton::Middle,
				pressed: true,
				..
			} if !input.primary_down && !input.secondary_down => middle_pointer_down(state, cx, frame, *pos),
			Event::PointerButton {
				button: PointerButton::Middle,
				pressed: false,
				..
			} if state.middle_drag_toggling() => {
				let engaged = state.drag_toggle.release();
				drag_toggle_ended(cx, engaged);
			}
			Event::PointerButton {
				pos,
				button: PointerButton::Secondary,
				pressed: true,
				..
			} => {
				let aborted = abort_active_drags(state);
				if !aborted
					&& context_menu_areas::opens_at(&frame.ctx, *pos)
					&& let Some(area) = frame.context_menu_area(frame.target_at(*pos))
				{
					cx.send(EditorCommand::OpenContextMenu { area });
				}
			}
			Event::Key { key: Key::Escape, pressed: true, .. } => {
				abort_active_drags(state);
			}
			_ => {}
		}
	}
}

fn middle_pointer_down(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, position: Pos2) {
	let target = middle_drag_toggle_target(frame.target_at(position));
	let Some((member, node_id)) = frame.middle_drag_toggle_member(target) else { return };

	state.drag_toggle.press_engaged(target, member);
	cx.send(EditorCommand::StartTransaction {});
	cx.send(EditorCommand::ToggleNodeVisibilityLayerPanel { id: node_id.0 });
}

fn pointer_down(state: &mut LayersState, frame: &ListFrame, position: Pos2) {
	if state.middle_drag_toggling() {
		return;
	}

	let target = frame.target_at(position);
	state.press_target = target;

	if state.editing.as_ref().is_some_and(|editing| editing.started && !contains(editing.rect, position)) {
		state.blur_requested = true;
	}

	if state.drag_toggle.press(target, frame.drag_toggle_member(target).map(|(member, _)| member)) {
		return;
	}

	match target {
		Target::Layer { row, part } => layer_pointer_down(state, frame, row, part, position),
		Target::ChainRow { row, node_index, .. } => {
			if state.draggable()
				&& let Some(layout) = frame.row(row)
				&& let Some(node) = layout.entry.chain_nodes.get(node_index)
			{
				chain_node_pointer_down(state, layout.entry, node, position);
			}
		}
		_ => {}
	}
}

pub(super) fn drag_toggle_click(cx: &mut Cx, frame: &ListFrame, target: Target) {
	let Some((member, node_id)) = frame.drag_toggle_member(target) else { return };
	match member.group {
		DragToggleGroup::LayerVisibility | DragToggleGroup::ChainVisibility => cx.send(EditorCommand::ToggleNodeVisibilityLayerPanel { id: node_id.0 }),
		DragToggleGroup::LayerLock => cx.send(EditorCommand::ToggleLayerLock { node_id: node_id.0 }),
	}
}

fn drag_toggle_pointer_move(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, position: Pos2) {
	if state.middle_drag_toggling() {
		let entered = middle_drag_toggle_target(frame.target_at(position));
		for target in state.drag_toggle.enter(entered, |target| frame.middle_drag_toggle_member(target).map(|(member, _)| member)) {
			if let Some((_, node_id)) = frame.middle_drag_toggle_member(target) {
				cx.send(EditorCommand::ToggleNodeVisibilityLayerPanel { id: node_id.0 });
			}
		}
		return;
	}

	let was_engaged = state.drag_toggle.engaged();
	let clicks = state.drag_toggle.enter(frame.target_at(position), |target| frame.drag_toggle_member(target).map(|(member, _)| member));
	if !was_engaged && state.drag_toggle.engaged() {
		cx.send(EditorCommand::StartTransaction {});
	}
	for target in clicks {
		drag_toggle_click(cx, frame, target);
	}
}

pub(super) fn drag_toggle_ended(cx: &mut Cx, engaged: bool) {
	if engaged {
		cx.send(EditorCommand::EndTransaction {});
	}
}

fn pointer_up(state: &mut LayersState, cx: &mut Cx, frame: &ListFrame, position: Pos2, modifiers: Modifiers, time: f64) {
	if state.middle_drag_toggling() {
		return;
	}

	let release_target = state.pointer_target(frame.target_at(position));

	let engaged = state.drag_toggle.release();
	drag_toggle_ended(cx, engaged);
	dragging_pointer_up(state, cx, frame, modifiers);

	let click_target = common_ancestor(state.press_target, release_target);
	state.press_target = Target::Outside;
	click(state, cx, frame, click_target, position, modifiers, time);

	state.just_finished_drag = false;
}
