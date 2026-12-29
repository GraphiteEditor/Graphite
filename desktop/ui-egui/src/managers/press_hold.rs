use crate::components::editor::FrameState;
use crate::input::{Translated, mouse_key};
use graphite_editor::messages::prelude::{InputPreprocessorMessage, Message, TextToolMessage, ToolMessage};

/// Keeps a press that ends the editing of a text field from reaching the editor ahead of what was typed there, which is only known once the press is drawn.
#[derive(Default)]
pub(crate) struct PressHold {
	/// The commands of the press and of the input after it.
	held: Option<Vec<Message>>,
	/// What was pressed in the interface, like another tool, while text typed on the canvas is yet to be sent.
	waiting: Vec<Message>,
	/// How many presses the interface has been or is about to be given.
	presses: usize,
	/// How many presses, of any button, the host hasn't been told are responded to.
	unanswered_presses: usize,
	reported_focus: bool,
}

impl PressHold {
	/// Takes in an event ahead of the commands it leads to.
	pub(crate) fn handle(&mut self, event: &Translated, frame: &FrameState) {
		let Translated::PointerPressed { button, .. } = event else { return };

		self.unanswered_presses += 1;
		if !mouse_key(*button).is_empty() {
			self.presses += 1;
		}

		if frame.text_field_focused {
			self.held.get_or_insert_default();
		}
	}

	/// Takes the commands an event led to, which are those from the index on, if they have to wait.
	pub(crate) fn hold(&mut self, commands: &mut Vec<Message>, from: usize) {
		if let Some(held) = &mut self.held {
			held.extend(commands.drain(from..));
		}
	}

	/// Lets go of the held commands if the frame just drawn has responded to every press.
	/// Returns what the host should be told once the commands are sent, if anything, which is whether a text field is focused and how many presses that's after.
	pub(crate) fn drawn(&mut self, frame: &FrameState, commands: &mut Vec<Message>) -> Option<(bool, usize)> {
		if frame.presses < self.presses {
			return None;
		}
		let focus_changed = std::mem::replace(&mut self.reported_focus, frame.text_field_focused) != frame.text_field_focused;

		if frame.canvas_text_waits || !self.waiting.is_empty() {
			let (typed, others): (Vec<_>, Vec<_>) = std::mem::take(commands).into_iter().partition(is_typed);
			*commands = typed;
			self.waiting.extend(others);
		}
		if frame.canvas_text_waits {
			return focus_changed.then_some((frame.text_field_focused, 0));
		}
		commands.append(&mut self.waiting);
		commands.extend(self.held.take().into_iter().flatten());

		let answered_presses = std::mem::take(&mut self.unanswered_presses);
		(focus_changed || answered_presses > 0).then_some((frame.text_field_focused, answered_presses))
	}
}

/// Whether it's from the keyboard, which is already in order with the text on the canvas.
fn is_typed(message: &Message) -> bool {
	matches!(
		message,
		Message::Tool(ToolMessage::Text(TextToolMessage::EditText { .. } | TextToolMessage::MoveCaret { .. }))
			| Message::InputPreprocessor(InputPreprocessorMessage::KeyDown { .. } | InputPreprocessorMessage::KeyUp { .. })
	)
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::Pos2;
	use graphite_desktop_ui_types::MouseButton;
	use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
	use graphite_editor::messages::tool::common_functionality::text_editing::CaretKey;
	use graphite_wasm_wrapper::EditorCommand;

	fn press() -> Translated {
		Translated::PointerPressed {
			position: Pos2::ZERO,
			button: MouseButton::Left,
			buttons: mouse_key(MouseButton::Left),
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		}
	}

	#[test]
	fn what_is_pressed_waits_for_what_was_typed_on_the_canvas() {
		let mut hold = PressHold::default();
		let waiting = FrameState {
			canvas_text_waits: true,
			..frame(true, 1)
		};
		let (move_caret, switch_tool): (Message, Message) = (
			EditorCommand::MoveCanvasTextCaret { key: CaretKey::End, modifiers: 0 }.into(),
			EditorCommand::FinishCanvasText {}.into(),
		);
		hold.handle(&press(), &frame(true, 0));

		let mut commands = vec![switch_tool.clone(), move_caret.clone()];
		assert_eq!(hold.drawn(&waiting, &mut commands), Some((true, 0)), "only the focus is reported");
		assert_eq!(commands, [move_caret]);

		let typed: Message = EditorCommand::MoveCanvasTextCaret { key: CaretKey::Home, modifiers: 0 }.into();
		let released: Message = EditorCommand::FocusCanvasText { focused: true }.into();
		let mut commands = vec![released.clone(), typed.clone()];
		assert_eq!(hold.drawn(&frame(true, 1), &mut commands), Some((true, 1)));
		assert_eq!(commands, [typed, switch_tool, released]);
	}

	fn frame(text_field_focused: bool, presses: usize) -> FrameState {
		FrameState {
			text_field_focused,
			presses,
			..Default::default()
		}
	}

	fn pressed() -> Message {
		EditorCommand::LeaveCanvas {}.into()
	}

	fn typed() -> Message {
		EditorCommand::EndTransaction {}.into()
	}

	#[test]
	fn a_press_reaches_the_editor_after_the_text_of_the_field_it_leaves() {
		let mut hold = PressHold::default();
		let mut commands = Vec::new();
		assert_eq!(hold.drawn(&frame(true, 0), &mut commands), Some((true, 0)));

		hold.handle(&press(), &frame(true, 0));
		commands.push(pressed());
		hold.hold(&mut commands, 0);
		assert!(commands.is_empty());

		assert_eq!(hold.drawn(&frame(true, 0), &mut commands), None, "the press waits for a later frame");
		assert!(commands.is_empty());

		commands.push(typed());
		assert_eq!(hold.drawn(&frame(false, 1), &mut commands), Some((false, 1)));
		assert_eq!(commands, [typed(), pressed()]);
	}

	#[test]
	fn a_press_with_no_text_field_focused_goes_straight_through() {
		let mut hold = PressHold::default();
		let mut commands = vec![pressed()];
		hold.handle(&press(), &frame(false, 0));
		hold.hold(&mut commands, 0);
		assert_eq!(commands, [pressed()]);
	}
}
