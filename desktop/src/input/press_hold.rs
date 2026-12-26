//! Keeps a press that ends the editing of a text field from reaching the editor ahead of what was typed there.

use crate::wrapper::messages::InputMessage;

#[derive(Default)]
pub(crate) struct PressHold {
	text_field_focused: bool,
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

	/// Gives back what was held, now that the UI has responded to every press it was told of.
	pub(crate) fn release(&mut self, text_field_focused: bool) -> Vec<InputMessage> {
		self.text_field_focused = text_field_focused;
		std::mem::take(&mut self.held)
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
		assert!(hold.release(true).is_empty());
		assert_eq!(hold.pass(moved(), false), Some(moved()), "moving leaves the field focused");
		assert_eq!(hold.pass(pressed(), true), None);
		assert_eq!(hold.pass(moved(), false), None);

		assert_eq!(hold.release(false), [pressed(), moved()]);
		assert_eq!(hold.pass(pressed(), true), Some(pressed()));
	}

	#[test]
	fn a_press_the_ui_is_not_told_of_goes_through() {
		let mut hold = PressHold::default();
		hold.release(true);
		assert_eq!(hold.pass(pressed(), false), Some(pressed()));
	}
}
