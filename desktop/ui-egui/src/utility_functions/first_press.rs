use crate::components::editor;
use egui::{Context, Event, NUM_POINTER_BUTTONS, Pos2};

/// Where the press that began a drag landed, which in browsers has the pointer until every button is released.
///
/// egui's own `press_origin` moves with each further button that's pressed, and is gone once any of them is released.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FirstPress {
	origin: Option<Pos2>,
	/// A text selection can finish before the editor has opened on the next frame.
	pub last_primary_release: Option<Pos2>,
	held: [bool; NUM_POINTER_BUTTONS],
}

impl FirstPress {
	/// The first press as of the next pass, given the events that pass takes in.
	pub(crate) fn next_pass(mut self, events: &[Event]) -> Self {
		for event in events {
			let Event::PointerButton { pos, button, pressed, .. } = event else { continue };
			if *button == egui::PointerButton::Primary {
				self.last_primary_release = (!*pressed).then_some(*pos);
			}
			let was_held = std::mem::replace(&mut self.held[*button as usize], *pressed);

			if !self.held.contains(&true) {
				self.origin = None;
			}
			// A button that's pressed while already held had its release missed
			else if *pressed && (was_held || self.origin.is_none()) {
				self.origin = Some(*pos);
			}
		}
		self
	}
}

/// Where the press that began the current drag landed, while any button is held.
pub(crate) fn origin(ctx: &Context) -> Option<Pos2> {
	editor::frame(ctx, |frame| frame.first_press.origin)
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Modifiers, PointerButton, pos2};

	fn button(x: f32, button: PointerButton, pressed: bool) -> Event {
		Event::PointerButton {
			pos: pos2(x, 0.),
			button,
			pressed,
			modifiers: Modifiers::NONE,
		}
	}

	#[test]
	fn the_first_press_is_kept_until_every_button_is_released() {
		let (left, right) = (PointerButton::Primary, PointerButton::Secondary);
		let press = FirstPress::default().next_pass(&[button(1., left, true)]);
		assert_eq!(press.origin, Some(pos2(1., 0.)));

		let press = press.next_pass(&[button(2., right, true)]).next_pass(&[button(3., right, false)]);
		assert_eq!(press.origin, Some(pos2(1., 0.)), "another button was clicked meanwhile");

		let press = press.next_pass(&[button(4., left, false)]);
		assert_eq!(press.origin, None);

		let press = press.next_pass(&[button(5., left, true), button(5., left, false), button(6., left, true)]);
		assert_eq!(press.origin, Some(pos2(6., 0.)), "pressed again within a pass");
		assert_eq!(press.next_pass(&[button(7., left, true)]).origin, Some(pos2(7., 0.)), "the release was missed");
	}
}
