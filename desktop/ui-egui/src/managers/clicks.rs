use crate::components::editor;
use crate::components::layout::floating_menu::{self, RestoreClicks};
use egui::{Context, Event, Id, InputOptions, Plugin, PointerState, Pos2, RawInput, Ui, WidgetRect};
use graphite_desktop_ui_types::MULTICLICK_TIMEOUT;
use std::collections::VecDeque;

/// The longest between the clicks of a double-click, which egui takes from their releases.
/// The host takes it from the presses, so this allows for the second being held.
const LONGEST_BETWEEN_CLICKS: f64 = 2. * MULTICLICK_TIMEOUT.as_secs_f64();

/// Makes clicks follow the browser's rules where egui's own differ.
#[derive(Default)]
pub(crate) struct ClickRules {
	/// Events waiting for the next pass.
	held: Vec<Event>,
	/// What the held button was pressed on, if that senses clicks.
	pressed_on: Option<WidgetRect>,
	/// Whether the held button was pressed on what senses drags.
	may_drag: bool,
	/// The host's click count for each press and release yet to reach the interface, which egui's events have no place for.
	counts: VecDeque<u32>,
	/// The host counts presses across widget changes, including when clicking text opens its editor.
	current_count: u32,
}

impl ClickRules {
	/// Whether the event is a press that begins a new count soon enough after a click that egui may count both.
	fn starts_count_over(&self, ctx: &Context, event: &Event, since_last_pass: f64) -> bool {
		let begins_count = matches!(event, Event::PointerButton { pressed: true, .. }) && self.counts.front().is_none_or(|count| *count == 1);
		let clicked_recently = |pointer: &PointerState| since_last_pass + f64::from(pointer.time_since_last_click()) < LONGEST_BETWEEN_CLICKS;

		begins_count && ctx.input(|input| !input.pointer.any_down() && clicked_recently(&input.pointer))
	}

	/// Whether the event releases a button away from where it was pressed, before the drag has begun.
	fn ends_unstarted_drag(&self, ctx: &Context, event: &Event) -> bool {
		let &Event::PointerButton { pos, pressed: false, .. } = event else { return false };

		self.may_drag && ctx.viewport(|viewport| viewport.interact_widgets.dragged.is_none() && viewport.input.pointer.press_origin().is_some_and(|origin| origin != pos))
	}
}

impl Plugin for ClickRules {
	fn debug_name(&self) -> &'static str {
		"ClickRules"
	}

	fn setup(&mut self, ctx: &Context) {
		// A plugin added partway through a frame misses the end of its passes, which is where this one acts
		ctx.add_plugin(RestoreClicks::default());
	}

	fn input_hook(&mut self, ctx: &Context, input: &mut RawInput) {
		let since_last_pass = input.time.map_or(f64::from(input.predicted_dt), |time| time - ctx.input(|input| input.time));

		if !self.held.is_empty() {
			self.held.append(&mut input.events);
			std::mem::swap(&mut self.held, &mut input.events);
		}

		// A press and its release each end a pass, so the interface responds to the press before the release can click
		if let Some(index) = input.events.iter().position(is_button) {
			// Moves get their own pass ahead of what would undo them: a release ending a drag, or starting the count over
			let event = &input.events[index];
			let waits = index > 0 && (self.starts_count_over(ctx, event, since_last_pass) || self.ends_unstarted_drag(ctx, event));
			self.held = input.events.split_off(if waits { index } else { index + 1 });
		}
		if !self.held.is_empty() {
			ctx.request_repaint();
		}

		if let Some(event) = input.events.last().filter(|event| is_button(event)) {
			if self.starts_count_over(ctx, event, since_last_pass) {
				ctx.input_mut(|input| input.pointer = PointerState::default());
			}

			self.current_count = self.counts.pop_front().unwrap_or(1);
			let repeats = self.current_count > 1;
			let max_double_click_delay = if repeats { LONGEST_BETWEEN_CLICKS } else { 0. };
			ctx.options_mut(|options| options.input_options.max_double_click_delay = max_double_click_delay);
		}

		// Distance only tells clicks from drags, so it doesn't matter to what senses clicks alone
		let ignores_distance = self.pressed_on.is_some_and(|widget| !widget.sense.senses_drag());
		let max_click_dist = if ignores_distance { f32::INFINITY } else { InputOptions::default().max_click_dist };
		ctx.options_mut(|options| options.input_options.max_click_dist = max_click_dist);

		if let Some(Event::PointerButton { pos, pressed: false, .. }) = input.events.last()
			&& let Some(widget) = self.pressed_on
			&& !is_over(ctx, widget.id, *pos)
		{
			floating_menu::cancel_click(ctx);
		}
	}

	fn on_begin_pass(&mut self, ui: &mut Ui) {
		let (pressed, released, clickable, draggable) = ui.ctx().viewport(|viewport| {
			let pointer = &viewport.input.pointer;
			(pointer.any_pressed(), pointer.any_released(), viewport.hits.click, viewport.hits.drag.is_some())
		});

		if released {
			self.pressed_on = None;
			self.may_drag = false;
		} else if pressed {
			self.pressed_on = self.pressed_on.or(clickable);
			self.may_drag |= draggable;
		}
	}
}

fn is_button(event: &Event) -> bool {
	matches!(event, Event::PointerButton { .. })
}

/// Click count for the pointer button event in this pass. The host already checks time, travel and button.
pub(crate) fn count(ctx: &Context) -> u32 {
	ctx.plugin_opt::<ClickRules>().map_or(1, |rules| rules.lock().current_count.max(1))
}

/// Adds the host's click counts of the presses and releases about to be given to egui.
pub(crate) fn add_counts(ctx: &Context, counts: impl IntoIterator<Item = u32>) {
	ctx.plugin_or_default::<ClickRules>().lock().counts.extend(counts);
}

/// Whether the interface has yet to respond to a press or release, counting those among the events it hasn't been given.
pub(crate) fn any_waiting(ctx: &Context, events: &[Event]) -> bool {
	events.iter().any(is_button) || ctx.plugin_or_default::<ClickRules>().lock().held.iter().any(is_button)
}

fn is_over(ctx: &Context, widget: Id, position: Pos2) -> bool {
	let shown = ctx.viewport(|viewport| viewport.prev_pass.widgets.get(widget).copied());
	shown.is_some_and(|widget| editor::covers(widget.interact_rect, position) && ctx.layer_id_at(position) == Some(widget.layer_id))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
	use crate::theme;
	use egui::{Modifiers, PointerButton, Rect, Sense, pos2, vec2};
	use egui_kittest::Harness;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;

	const BUTTON: Rect = Rect::from_min_max(pos2(20., 20.), pos2(320., 50.));
	const HANDLE: Rect = Rect::from_min_max(pos2(20., 60.), pos2(320., 90.));

	#[derive(Default)]
	struct Shown {
		menu_open: bool,
		clicks: usize,
		clicked_at: Option<Pos2>,
		double_clicks: usize,
		pointer_double_clicks: usize,
		buttons: Vec<(PointerButton, bool)>,
		handle_clicks: usize,
		handle_drags: usize,
	}

	fn show(ui: &mut Ui, shown: &mut Shown) {
		let button = ui.interact(BUTTON, Id::unique("button"), Sense::click());
		shown.clicks += usize::from(button.clicked());
		shown.clicked_at = button.interact_pointer_pos().filter(|_| button.clicked()).or(shown.clicked_at);
		shown.double_clicks += usize::from(button.double_clicked());
		shown.pointer_double_clicks += usize::from(ui.input(|input| input.pointer.button_double_clicked(PointerButton::Primary)));
		ui.input(|input| {
			shown.buttons.extend(input.events.iter().filter_map(|event| match event {
				Event::PointerButton { button, pressed, .. } => Some((*button, *pressed)),
				_ => None,
			}));
		});

		let handle = ui.interact(HANDLE, Id::unique("handle"), Sense::click_and_drag());
		shown.handle_clicks += usize::from(handle.clicked());
		shown.handle_drags += usize::from(handle.drag_started());

		let spawner = Rect::from_min_size(pos2(400., 100.), vec2(80., 24.));
		FloatingMenu::new(Id::unique("menu"), spawner, MenuType::Popover, MenuDirection::Bottom)
			.stray_closes(false)
			.show(ui, &mut shown.menu_open, |ui| {
				ui.allocate_exact_size(vec2(100., 50.), Sense::hover());
			});
	}

	fn harness<'a>(shown: Shown) -> Harness<'a, Shown> {
		Harness::builder()
			.with_size(vec2(600., 300.))
			.with_step_dt(1. / 60.)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
				ctx.add_plugin(ClickRules::default());
			})
			.build_ui_state(show, shown)
	}

	fn button_event(button: PointerButton, position: Pos2, pressed: bool) -> Event {
		Event::PointerButton {
			pos: position,
			button,
			pressed,
			modifiers: Modifiers::NONE,
		}
	}

	/// Sends events that all arrive in the same frame, with the host's click count for the presses and releases among them.
	fn send_counted(harness: &mut Harness<Shown>, count: u32, events: impl IntoIterator<Item = Event>) {
		let events: Vec<Event> = events.into_iter().collect();
		add_counts(&harness.ctx, events.iter().filter(|event| is_button(event)).map(|_| count));
		harness.input_mut().events.extend(events);
		harness.run_steps(4);
	}

	fn send(harness: &mut Harness<Shown>, events: impl IntoIterator<Item = Event>) {
		send_counted(harness, 1, events);
	}

	fn tap_counted(harness: &mut Harness<Shown>, count: u32, button: PointerButton, position: Pos2) {
		let events = [Event::PointerMoved(position), button_event(button, position, true), button_event(button, position, false)];
		send_counted(harness, count, events);
	}

	fn tap(harness: &mut Harness<Shown>, button: PointerButton, position: Pos2) {
		tap_counted(harness, 1, button, position);
	}

	fn slide(harness: &mut Harness<Shown>, from: Pos2, to: Pos2) {
		send(harness, [Event::PointerMoved(from), button_event(PointerButton::Primary, from, true)]);
		send(harness, [Event::PointerMoved(to)]);
		send(harness, [button_event(PointerButton::Primary, to, false)]);
	}

	#[test]
	fn a_tap_within_one_frame_clicks_once() {
		let mut harness = harness(Shown::default());
		tap(&mut harness, PointerButton::Primary, BUTTON.center());
		assert_eq!(harness.state().clicks, 1);
	}

	#[test]
	fn a_tap_within_one_frame_waits_until_its_release_reaches_the_interface() {
		let mut harness = harness(Shown::default());
		let events = [true, false].map(|pressed| button_event(PointerButton::Primary, BUTTON.center(), pressed));
		assert!(any_waiting(&harness.ctx, &events));

		harness.input_mut().events.extend(events);
		harness.step();
		assert!(any_waiting(&harness.ctx, &[]), "the release");

		harness.step();
		assert!(!any_waiting(&harness.ctx, &[]));
		assert_eq!(harness.state().clicks, 1);
	}

	#[test]
	fn a_tap_within_one_frame_that_closes_a_menu_does_not_click_what_is_under_it() {
		let mut harness = harness(Shown {
			menu_open: true,
			..Default::default()
		});
		tap(&mut harness, PointerButton::Primary, BUTTON.center());
		assert!(!harness.state().menu_open);
		assert_eq!(harness.state().clicks, 0);

		tap(&mut harness, PointerButton::Primary, BUTTON.center());
		assert_eq!(harness.state().clicks, 1, "the next tap clicks again");
	}

	#[test]
	fn canceling_the_later_of_two_taps_within_one_frame_leaves_the_earlier_one_its_click() {
		let mut harness = harness(Shown::default());
		let taps = [pos2(30., 35.), pos2(60., 35.)].map(|position| [true, false].map(|pressed| button_event(PointerButton::Primary, position, pressed)));
		floating_menu::cancel_upcoming_click(&harness.ctx, PointerButton::Primary, pos2(60., 35.));
		send(&mut harness, taps.into_iter().flatten());
		assert_eq!((harness.state().clicks, harness.state().clicked_at), (1, Some(pos2(30., 35.))));

		tap(&mut harness, PointerButton::Primary, pos2(60., 35.));
		assert_eq!(harness.state().clicks, 2, "the next tap clicks again");
	}

	#[test]
	fn a_press_and_release_far_apart_on_one_button_click_it() {
		let mut harness = harness(Shown::default());
		slide(&mut harness, pos2(30., 35.), pos2(310., 35.));
		assert_eq!(harness.state().clicks, 1);
	}

	#[test]
	fn a_press_that_leaves_a_button_and_comes_back_clicks_it() {
		let mut harness = harness(Shown::default());
		send(&mut harness, [button_event(PointerButton::Primary, pos2(30., 35.), true)]);
		send(&mut harness, [Event::PointerMoved(pos2(30., 200.))]);
		send(&mut harness, [Event::PointerMoved(pos2(40., 35.)), button_event(PointerButton::Primary, pos2(40., 35.), false)]);
		assert_eq!(harness.state().clicks, 1);
	}

	#[test]
	fn a_release_just_outside_a_button_does_not_click_it() {
		let mut harness = harness(Shown::default());
		for just_outside in [321., BUTTON.max.x] {
			slide(&mut harness, pos2(318., 35.), pos2(just_outside, 35.));
			assert_eq!(harness.state().clicks, 0, "released at {just_outside}");
		}

		tap(&mut harness, PointerButton::Primary, BUTTON.center());
		assert_eq!(harness.state().clicks, 1, "the next tap clicks again");
	}

	#[test]
	fn what_senses_clicks_and_drags_is_dragged_without_a_click_past_the_drag_threshold() {
		let mut harness = harness(Shown::default());
		slide(&mut harness, pos2(100., 75.), pos2(103., 75.));
		assert_eq!((harness.state().handle_clicks, harness.state().handle_drags), (1, 0), "within the threshold");

		slide(&mut harness, pos2(100., 75.), pos2(120., 75.));
		assert_eq!((harness.state().handle_clicks, harness.state().handle_drags), (1, 1), "past it");
	}

	#[test]
	fn a_flick_within_one_frame_still_drags() {
		let mut harness = harness(Shown::default());
		let (from, to) = (pos2(100., 75.), pos2(120., 75.));
		let events = [
			button_event(PointerButton::Primary, from, true),
			Event::PointerMoved(to),
			button_event(PointerButton::Primary, to, false),
		];
		send(&mut harness, events);
		assert_eq!((harness.state().handle_clicks, harness.state().handle_drags), (0, 1));
	}

	#[test]
	fn a_click_soon_after_one_with_another_button_is_not_a_double_click() {
		for other in [PointerButton::Middle, PointerButton::Secondary] {
			let mut harness = harness(Shown::default());
			tap(&mut harness, other, BUTTON.center());
			tap(&mut harness, PointerButton::Primary, BUTTON.center());
			assert_eq!((harness.state().clicks, harness.state().double_clicks), (1, 0), "after {other:?}");

			tap_counted(&mut harness, 2, PointerButton::Primary, BUTTON.center());
			assert_eq!((harness.state().clicks, harness.state().double_clicks), (2, 1), "the second click with the same button");
		}
	}

	#[test]
	fn two_quick_clicks_far_apart_on_one_button_are_not_a_double_click() {
		let mut harness = harness(Shown::default());
		tap(&mut harness, PointerButton::Primary, pos2(30., 35.));
		tap(&mut harness, PointerButton::Primary, pos2(310., 35.));
		assert_eq!((harness.state().clicks, harness.state().double_clicks), (2, 0));
	}

	#[test]
	fn two_buttons_held_at_once_and_released_in_turn_are_not_a_double_click() {
		let mut harness = harness(Shown::default());
		let events = [
			(PointerButton::Middle, true),
			(PointerButton::Primary, true),
			(PointerButton::Middle, false),
			(PointerButton::Primary, false),
		];
		send(&mut harness, events.map(|(button, pressed)| button_event(button, BUTTON.center(), pressed)));
		assert_eq!(harness.state().buttons, events, "all four events arrived");
		assert_eq!(harness.state().pointer_double_clicks, 0);
	}

	#[test]
	fn a_double_click_still_counts_when_its_second_press_is_held() {
		let mut harness = harness(Shown::default());
		tap(&mut harness, PointerButton::Primary, BUTTON.center());
		send_counted(&mut harness, 2, [button_event(PointerButton::Primary, BUTTON.center(), true)]);
		harness.run_steps(36);
		send_counted(&mut harness, 2, [button_event(PointerButton::Primary, BUTTON.center(), false)]);
		assert_eq!((harness.state().clicks, harness.state().double_clicks), (2, 1));
	}

	#[test]
	fn a_canceled_click_stays_canceled_when_the_pointer_moves_to_it_in_the_same_frame() {
		let mut harness = harness(Shown::default());
		tap(&mut harness, PointerButton::Primary, pos2(30., 35.));
		floating_menu::cancel_upcoming_click(&harness.ctx, PointerButton::Primary, pos2(40., 35.));
		tap(&mut harness, PointerButton::Primary, pos2(40., 35.));
		assert_eq!(harness.state().clicks, 1);
	}

	#[test]
	fn a_press_after_a_long_idle_arrives_along_with_the_move_to_it() {
		let mut harness = harness(Shown::default());
		tap(&mut harness, PointerButton::Primary, pos2(30., 35.));

		let time = harness.ctx.input(|input| input.time) + 10.;
		let input = harness.input_mut();
		input.time = Some(time);
		input.events.extend([Event::PointerMoved(pos2(310., 35.)), button_event(PointerButton::Primary, pos2(310., 35.), true)]);
		harness.step();
		assert!(harness.ctx.input(|input| input.pointer.any_pressed()));
	}
}
