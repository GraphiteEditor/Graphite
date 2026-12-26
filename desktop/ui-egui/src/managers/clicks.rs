use crate::components::layout::floating_menu::{self, RestoreClicks};
use egui::{Context, Event, Id, InputOptions, Plugin, Pos2, RawInput, Ui, WidgetRect};

/// Makes clicks follow the browser's rules where egui's own differ.
#[derive(Default)]
pub(crate) struct ClickRules {
	/// Events waiting for the next pass.
	held: Vec<Event>,
	/// What the held button was pressed on, if that senses clicks.
	pressed_on: Option<WidgetRect>,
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
		self.held.append(&mut input.events);
		input.events = std::mem::take(&mut self.held);

		// A press and its release each end a pass, so the interface responds to the press before the release can click
		if let Some(index) = input.events.iter().position(|event| matches!(event, Event::PointerButton { .. })) {
			self.held = input.events.split_off(index + 1);
		}
		if !self.held.is_empty() {
			ctx.request_repaint();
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
		let (pressed, released, under_pointer) = ui.ctx().viewport(|viewport| {
			let pointer = &viewport.input.pointer;
			(pointer.any_pressed(), pointer.any_released(), viewport.hits.click)
		});

		if released {
			self.pressed_on = None;
		} else if pressed {
			self.pressed_on = self.pressed_on.or(under_pointer);
		}
	}
}

fn is_over(ctx: &Context, widget: Id, position: Pos2) -> bool {
	let shown = ctx.viewport(|viewport| viewport.prev_pass.widgets.get(widget).copied());
	shown.is_some_and(|widget| widget.interact_rect.contains(position) && ctx.layer_id_at(position) == Some(widget.layer_id))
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
		handle_clicks: usize,
		handle_drags: usize,
	}

	fn show(ui: &mut Ui, shown: &mut Shown) {
		let button = ui.interact(BUTTON, Id::unique("button"), Sense::click());
		shown.clicks += usize::from(button.clicked());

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

	/// Sends events that all arrive in the same frame.
	fn send(harness: &mut Harness<Shown>, events: impl IntoIterator<Item = Event>) {
		harness.input_mut().events.extend(events);
		harness.run_steps(4);
	}

	fn tap(harness: &mut Harness<Shown>, button: PointerButton, position: Pos2) {
		send(harness, [Event::PointerMoved(position), button_event(button, position, true), button_event(button, position, false)]);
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
		assert_eq!(harness.state().clicks, 1);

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
		slide(&mut harness, pos2(318., 35.), pos2(321., 35.));
		assert_eq!(harness.state().clicks, 0);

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
}
