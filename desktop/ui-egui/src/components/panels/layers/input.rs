use super::LayersState;
use super::chain_drag::chain_node_pointer_down;
use super::click::click;
use super::drag::{abort_active_drags, abort_drags, dragging_pointer_move, dragging_pointer_up, layer_pointer_down};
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
				.filter(|event| {
					matches!(
						event,
						Event::PointerMoved(_) | Event::PointerButton { .. } | Event::Key { key: Key::Escape, .. } | Event::WindowFocused(false)
					)
				})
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
		if let Event::PointerButton { button, pressed: true, .. } = event
			&& *button != PointerButton::Primary
		{
			state.last_click = None;
		}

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
			Event::WindowFocused(false) => {
				abort_gestures(state, cx);
				// Letting go afterward isn't a click
				state.press_target = Target::Outside;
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

	// A press elsewhere, even outside the panel, starts the count of a double-click's clicks over
	state.last_click = state.last_click.filter(|last| last.may_repeat(target, position));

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

pub(super) fn abort_gestures(state: &mut LayersState, cx: &mut Cx) {
	abort_drags(state);
	let engaged = state.drag_toggle.cancel();
	drag_toggle_ended(cx, engaged);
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

#[cfg(test)]
mod tests {
	use super::super::show;
	use crate::components::editor::{self, Cx};
	use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
	use crate::stores::Stores;
	use crate::theme;
	use egui::epaint::ClippedShape;
	use egui::{Event, Id, Key, Modifiers, PointerButton, Pos2, Rangef, Rect, Role, Sense, Shape, UiBuilder, pos2, vec2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graph_craft::document::NodeId;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
	use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelEntry, LayerStructureEntry};
	use graphite_editor::messages::prelude::Message;
	use graphite_wasm_wrapper::EditorCommand;

	const PANEL: Rect = Rect::from_min_max(Pos2::ZERO, pos2(300., 400.));
	const FIRST_EYE: Pos2 = pos2(16., 20.);
	const SECOND_EYE: Pos2 = pos2(16., 53.);
	const FIRST_ARROW: Pos2 = pos2(36., 20.);
	const FIRST_NAME: Pos2 = pos2(100., 20.);
	const SECOND_NAME: Pos2 = pos2(100., 53.);
	const BELOW_THE_LAYERS: Pos2 = pos2(100., 300.);

	#[derive(Default)]
	struct Panel {
		stores: Stores,
		commands: Vec<Message>,
		menu_open: bool,
	}

	fn listing(id: u64, children_present: bool) -> LayerStructureEntry {
		LayerStructureEntry {
			layer_id: NodeId(id),
			children: Vec::new(),
			children_present,
			descendant_selected: false,
			selected: id == 1,
			visible: true,
			unlocked: true,
			chain_rows: 0,
		}
	}

	fn entry(id: u64, name: &str) -> LayerPanelEntry {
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
			alias: name.to_string(),
			in_selected_network: true,
			children_allowed: false,
			visible: true,
			unlocked: true,
			selected: id == 1,
			descendant_of_selected: false,
			clipped: false,
			clippable: false,
		}
	}

	/// Lists a collapsed group, which is selected, with a layer beneath it.
	fn panel<'a>(first_name: &str) -> Harness<'a, Panel> {
		let mut panel = Panel::default();
		panel.stores.portfolio.layer_structure = vec![listing(1, true), listing(2, false)];
		panel.stores.portfolio.layer_cache = [entry(1, first_name), entry(2, "Second")].into_iter().map(|entry| (entry.id, entry)).collect();

		let mut harness = Harness::builder()
			.with_size(vec2(600., 400.))
			.with_step_dt(1. / 60.)
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, panel: &mut Panel| {
					let mut cx = Cx {
						stores: &mut panel.stores,
						commands: &mut panel.commands,
					};
					show(&mut ui.new_child(UiBuilder::new().max_rect(PANEL)), &mut cx, Id::unique("layers"));

					let spawner = Rect::from_min_size(pos2(400., 100.), vec2(80., 24.));
					FloatingMenu::new(Id::unique("menu"), spawner, MenuType::Dropdown, MenuDirection::Bottom)
						.stray_closes(false)
						.show(ui, &mut panel.menu_open, |ui| {
							ui.allocate_exact_size(vec2(100., 50.), Sense::hover());
						});
				},
				panel,
			);
		harness.run();
		harness
	}

	fn click(harness: &mut Harness<Panel>, position: Pos2) {
		harness.hover_at(position);
		harness.drag_at(position);
		harness.drop_at(position);
		harness.step();
	}

	fn sent(harness: &Harness<Panel>, command: EditorCommand) -> usize {
		let message = Message::from(command);
		harness.state().commands.iter().filter(|sent| **sent == message).count()
	}

	fn begin_rename(harness: &mut Harness<Panel>) {
		harness.key_press(Key::F2);
		harness.step();
		harness.step();
	}

	fn select_second() -> EditorCommand {
		EditorCommand::SelectLayer { id: 2, ctrl: false, shift: false }
	}

	#[test]
	fn a_click_that_closes_a_menu_does_nothing_else_in_the_list() {
		let expand_first = || EditorCommand::ToggleLayerExpansion { tree_path: vec![1], recursive: false };
		let deselect = || EditorCommand::DeselectAllLayers {};
		let cases: [(Pos2, fn() -> EditorCommand); 3] = [(SECOND_NAME, select_second), (FIRST_ARROW, expand_first), (BELOW_THE_LAYERS, deselect)];

		for (position, command) in cases {
			let mut harness = panel("First");
			harness.state_mut().menu_open = true;
			harness.run();

			click(&mut harness, position);
			assert!(!harness.state().menu_open);
			assert_eq!(sent(&harness, command()), 0, "at {position:?}");

			click(&mut harness, position);
			assert_eq!(sent(&harness, command()), 1, "at {position:?}, with the menu closed");
		}
	}

	#[test]
	fn clicking_an_eye_beside_an_open_menu_toggles_it_and_leaves_the_menu_open() {
		let mut harness = panel("First");
		harness.state_mut().menu_open = true;
		harness.run();

		click(&mut harness, SECOND_EYE);
		assert_eq!(sent(&harness, EditorCommand::ToggleNodeVisibilityLayerPanel { id: 2 }), 1);
		assert!(harness.state().menu_open);
	}

	#[test]
	fn double_clicking_a_name_renames_it_though_the_first_click_closed_a_menu() {
		let mut harness = panel("First");
		harness.state_mut().menu_open = true;
		harness.run();

		click(&mut harness, FIRST_NAME);
		click(&mut harness, FIRST_NAME);
		harness.step();
		assert!(harness.query_by_role(Role::TextInput).is_some());
	}

	#[test]
	fn a_press_beside_the_text_of_a_rename_field_puts_the_caret_at_the_nearer_end() {
		for (at_start, expected) in [(true, "*First"), (false, "First*")] {
			let mut harness = panel("First");
			begin_rename(&mut harness);

			let text = harness.get_by_role(Role::TextInput).rect();
			let x = if at_start { text.left() - 2. } else { text.right() + 2. };
			click(&mut harness, pos2(x, text.center().y));
			harness.event(Event::Text("*".into()));
			harness.step();
			harness.step();
			assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some(expected));
		}
	}

	#[test]
	fn a_press_outside_a_rename_field_ends_the_rename() {
		let mut harness = panel("First");
		begin_rename(&mut harness);

		let beside = harness.get_by_role(Role::TextInput).rect().right_center() + vec2(8., 0.);
		harness.hover_at(beside);
		harness.drag_at(beside);
		harness.step();
		harness.step();
		assert!(harness.query_by_role(Role::TextInput).is_none());
	}

	#[test]
	fn the_rename_field_of_a_name_too_long_for_its_row_reaches_past_its_room_by_the_padding() {
		let mut harness = panel(&"Long name ".repeat(20));
		begin_rename(&mut harness);

		let field = harness.output().shapes.iter().find_map(|ClippedShape { shape, .. }| match shape {
			Shape::Rect(shape) if shape.fill == theme::COLOR_1_NEARBLACK => Some(shape.rect.x_range()),
			_ => None,
		});
		// The name's room is from 92 to 288
		assert_eq!(field, Some(Rangef::new(88., 296.)));
	}

	#[cfg(not(target_os = "macos"))]
	#[test]
	fn clicking_a_layer_with_the_windows_key_held_does_nothing() {
		for (mac_cmd, selections) in [(true, 0), (false, 1)] {
			let mut harness = panel("First");
			let button = |pressed| Event::PointerButton {
				pos: SECOND_NAME,
				button: PointerButton::Primary,
				pressed,
				modifiers: Modifiers { mac_cmd, ..Modifiers::NONE },
			};
			harness.input_mut().events.extend([Event::PointerMoved(SECOND_NAME), button(true), button(false)]);
			harness.step();
			assert_eq!(sent(&harness, select_second()), selections);
		}
	}

	#[test]
	fn the_same_button_of_two_layers_has_tooltips_told_apart() {
		let mut harness = panel("First");
		let [first, second] = [FIRST_EYE, SECOND_EYE].map(|eye| {
			harness.hover_at(eye);
			harness.step();
			editor::frame(&harness.ctx, |frame| frame.tooltip.clone()).expect("the eye has a tooltip")
		});
		assert_eq!(first.label, second.label);
		assert_ne!(first, second);
	}

	fn takes_keys(harness: &Harness<Panel>) -> bool {
		editor::frame(&harness.ctx, |frame| frame.text_field_focused)
	}

	#[test]
	fn a_rename_takes_the_keys_from_the_frame_it_is_asked_for_on_through_moving_to_the_next_layer() {
		let mut harness = panel("First");
		assert!(!takes_keys(&harness));

		for (key, name) in [(Key::F2, "First"), (Key::ArrowDown, "Second")] {
			harness.key_down(key);
			harness.step();
			assert!(takes_keys(&harness), "in the frame of {key:?}");
			harness.step();
			assert!(takes_keys(&harness), "in the frame after {key:?}");
			assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some(name));
		}
	}

	fn key_down(key: Key) -> Event {
		Event::Key {
			key,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: Modifiers::NONE,
		}
	}

	fn typed(text: &str) -> Event {
		Event::Text(text.into())
	}

	#[test]
	fn what_is_typed_in_the_frame_of_moving_to_the_next_layer_goes_in_the_name_it_was_typed_for() {
		let mut harness = panel("First");
		begin_rename(&mut harness);

		harness.input_mut().events.extend([typed("New"), key_down(Key::ArrowDown), typed("Other")]);
		harness.step();
		let renamed = EditorCommand::SetLayerName { id: 1, name: "New".into() };
		assert_eq!(sent(&harness, renamed), 1);

		harness.step();
		assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some("Other"));
	}

	#[test]
	fn only_what_is_typed_after_f2_in_the_same_frame_goes_in_the_name() {
		let mut harness = panel("First");
		harness.input_mut().events.extend([typed("v"), key_down(Key::F2), typed("New")]);
		harness.step();
		assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some("New"));
	}

	#[test]
	fn what_is_typed_while_a_layers_details_are_on_their_way_goes_in_its_name_once_they_arrive() {
		let mut harness = panel("First");
		let details = harness.state_mut().stores.portfolio.layer_cache.remove(&NodeId(1)).expect("the layer is listed");
		for event in [key_down(Key::F2), typed("Ne"), typed("w")] {
			harness.event(event);
			harness.step();
			assert!(harness.query_by_role(Role::TextInput).is_none());
			assert!(takes_keys(&harness));
		}

		harness.state_mut().stores.portfolio.layer_cache.insert(details.id, details);
		harness.step();
		assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some("New"));
	}

	#[test]
	fn moving_to_the_next_layer_in_the_frame_a_rename_opens_goes_there() {
		let mut harness = panel("First");
		harness.input_mut().events.extend([key_down(Key::F2), key_down(Key::ArrowDown)]);
		harness.step();
		harness.step();
		assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some("Second"));
		assert!(takes_keys(&harness));
	}
}
