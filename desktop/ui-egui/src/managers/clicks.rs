use egui::{Context, Event, Plugin, RawInput};

/// Makes clicks follow the browser's rules where egui's own differ.
#[derive(Default)]
pub(crate) struct ClickRules {
	/// Events waiting for the next pass.
	held: Vec<Event>,
}

impl Plugin for ClickRules {
	fn debug_name(&self) -> &'static str {
		"ClickRules"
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
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::floating_menu::{self, FloatingMenu, MenuType};
	use crate::theme;
	use egui::{Id, Modifiers, PointerButton, Pos2, Rect, Sense, Ui, pos2, vec2};
	use egui_kittest::Harness;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;

	const BUTTON: Rect = Rect::from_min_max(pos2(20., 20.), pos2(320., 50.));

	#[derive(Default)]
	struct Shown {
		menu_open: bool,
		clicks: usize,
	}

	fn show(ui: &mut Ui, shown: &mut Shown) {
		let button = ui.interact(BUTTON, Id::unique("button"), Sense::click());
		shown.clicks += usize::from(button.clicked());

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
}
