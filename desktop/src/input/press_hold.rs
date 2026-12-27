//! Keeps a press that ends the editing of a text field from reaching the editor ahead of what was typed there.

use crate::wrapper::messages::InputMessage;

#[derive(Default)]
pub(crate) struct PressHold {
	text_field_focused: bool,
	/// How many presses the UI was told of but hasn't responded to.
	unanswered_presses: usize,
	/// The press and the input after it, which wait for the UI to send what was typed.
	held: Vec<InputMessage>,
}

impl PressHold {
	/// Gives back the message if it can go to the editor now, given whether the UI was just told of a press.
	pub(crate) fn pass(&mut self, message: InputMessage, ui_told_of_press: bool) -> Option<InputMessage> {
		let ends_editing = self.text_field_focused && ui_told_of_press && matches!(message, InputMessage::PointerDown { .. });
		if !ends_editing && self.held.is_empty() {
			return Some(message);
		}

		self.held.push(message);
		None
	}

	pub(crate) fn ui_told_of_press(&mut self) {
		self.unanswered_presses += 1;
	}

	/// Takes in how many presses the UI has now responded to, giving back what was held if that's all of them.
	pub(crate) fn answer(&mut self, text_field_focused: bool, answered_presses: usize) -> Vec<InputMessage> {
		self.text_field_focused = text_field_focused;
		self.unanswered_presses = self.unanswered_presses.saturating_sub(answered_presses);
		if self.unanswered_presses == 0 { std::mem::take(&mut self.held) } else { Vec::new() }
	}

	/// Gives back what was held for a UI that won't respond anymore.
	pub(crate) fn reset(&mut self) -> Vec<InputMessage> {
		std::mem::take(self).held
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::wrapper::messages::{EditorPointerState, ModifierKeys};

	fn pressed() -> InputMessage {
		InputMessage::PointerDown {
			editor_mouse_state: EditorPointerState::default(),
			modifier_keys: ModifierKeys::empty(),
		}
	}

	fn moved() -> InputMessage {
		InputMessage::PointerMove {
			editor_mouse_state: EditorPointerState::default(),
			modifier_keys: ModifierKeys::empty(),
			earlier: Vec::new(),
		}
	}

	#[test]
	fn a_press_and_what_follows_it_wait_for_a_focused_text_field_to_send_its_text() {
		let mut hold = PressHold::default();
		assert!(hold.answer(true, 0).is_empty());
		assert_eq!(hold.pass(moved(), false), Some(moved()), "moving leaves the field focused");
		assert_eq!(hold.pass(pressed(), true), None);
		hold.ui_told_of_press();
		assert_eq!(hold.pass(moved(), false), None);

		assert_eq!(hold.answer(false, 1), [pressed(), moved()]);
		assert_eq!(hold.pass(pressed(), true), Some(pressed()));
	}

	#[test]
	fn the_answer_to_an_earlier_press_does_not_let_a_later_one_through() {
		let mut hold = PressHold::default();
		hold.answer(true, 0);
		hold.ui_told_of_press();
		assert_eq!(hold.pass(pressed(), true), None);
		hold.ui_told_of_press();

		assert!(hold.answer(true, 1).is_empty(), "the press within the field");
		assert_eq!(hold.answer(false, 1), [pressed()]);
	}

	#[test]
	fn a_restarted_ui_holds_nothing_back() {
		let mut hold = PressHold::default();
		hold.answer(true, 0);
		assert_eq!(hold.pass(pressed(), true), None);
		hold.ui_told_of_press();

		assert_eq!(hold.reset(), [pressed()]);
		assert_eq!(hold.pass(pressed(), true), Some(pressed()));
	}

	#[test]
	fn a_press_the_ui_is_not_told_of_goes_through() {
		let mut hold = PressHold::default();
		hold.answer(true, 0);
		assert_eq!(hold.pass(pressed(), false), Some(pressed()));
	}
}
