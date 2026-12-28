use super::indices::{byte_at, char_at, char_index, line_edge, slice, unit_of_char, units};
use super::{Instance, MathExpressionInputEvent, Snapshot, TextRange};
use crate::components::widgets::inputs::field_input::words::word_end;
use crate::utility_functions::math_expression::from_math_glyphs;
use egui::{Key, Modifiers};

const UNDO_LIMIT: usize = 100;
const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

impl Instance<'_> {
	pub(super) fn request(&mut self, selection: Option<TextRange>, completing: bool) {
		self.state.pending = selection;
		let caret = selection.filter(|selection| completing && selection.collapsed()).map(|selection| selection.focus);
		match caret {
			None => self.close_completions(),
			Some(_) => self.state.completion_asked = Some(self.state.text.clone()),
		}
		self.outgoing.push(MathExpressionInputEvent::Analyze {
			source: self.state.text.clone(),
			caret,
			asked: false,
		});
	}

	pub(super) fn push_undo(&mut self) {
		let selection = self.current_selection();
		let stack = &mut self.state.undo_stack;
		if stack.len() >= UNDO_LIMIT {
			stack.drain(..stack.len() + 1 - UNDO_LIMIT);
		}
		stack.push(Snapshot {
			text: self.state.text.clone(),
			selection,
		});
		self.state.redo_stack.clear();
	}

	pub(super) fn restore(&mut self, redo: bool) {
		let selection = self.current_selection();
		let (from, to) = if redo {
			(&mut self.state.redo_stack, &mut self.state.undo_stack)
		} else {
			(&mut self.state.undo_stack, &mut self.state.redo_stack)
		};
		let Some(snapshot) = from.pop() else { return };
		to.push(Snapshot {
			text: self.state.text.clone(),
			selection,
		});
		self.state.typing_end = None;
		self.state.text = snapshot.text;
		self.request(Some(snapshot.selection), false);
	}

	pub(super) fn replace(&mut self, selection: TextRange, insertion: &str, after: Option<TextRange>, completing: bool) {
		let (from, to) = selection.ordered();
		let after = after.unwrap_or(TextRange::caret(units(insertion)));
		let after = TextRange {
			anchor: from + after.anchor,
			focus: from + after.focus,
		};
		let text = &self.state.text;
		let replaced = format!("{}{insertion}{}", &text[..byte_at(text, from)], &text[byte_at(text, to)..]);
		if replaced == *text {
			self.state.signature_open = true;
			self.place_selection(after);
			self.update_signature();
			return;
		}

		let mut characters = insertion.chars();
		let typed = from == to && characters.next().is_some_and(char::is_alphanumeric) && characters.next().is_none();
		if !(typed && Some(from) == self.state.typing_end) {
			self.push_undo();
		}
		self.state.typing_end = typed.then(|| from + units(insertion));

		self.state.text = replaced;
		self.state.signature_open = true;
		self.request(Some(after), completing);
	}

	pub(super) fn insert(&mut self, data: &str, typed: bool) {
		let range = self.current_selection();
		let insertion = from_math_glyphs(data);
		let (from, to) = range.ordered();
		let wraps_in_bars = insertion == "|" && from != to;
		let opening = PAIRS.iter().find(|(opener, _)| insertion.chars().eq([*opener])).map(|(_, closer)| *closer);
		let closer = if typed { opening.or(wraps_in_bars.then_some('|')) } else { None };
		let typed_closer = PAIRS.iter().any(|(_, closer)| insertion.chars().eq([*closer]));

		if let Some(closer) = closer {
			let inner = slice(&self.state.text, from, to).to_string();
			let inner_units = units(&inner);
			self.replace(range, &format!("{insertion}{inner}{closer}"), Some(TextRange { anchor: 1, focus: 1 + inner_units }), false);
		} else if typed && from == to && typed_closer && char_at(&self.state.text, from).is_some_and(|ahead| insertion.chars().eq([ahead])) {
			self.close_completions();
			self.place_selection(TextRange::caret(from + 1));
		} else {
			self.replace(range, &insertion, None, typed);
		}
	}

	/// Where the arrow keys move the caret to from the given place, and up to where the keys that delete do so.
	fn moved_sideways(&self, caret: usize, backward: bool, modifiers: Modifiers) -> usize {
		let text = &self.state.text;
		if modifiers.mac_cmd {
			line_edge(text, caret, backward)
		} else if modifiers.alt || modifiers.ctrl {
			unit_of_char(text, word_end(text, char_index(text, caret), backward))
		} else if backward {
			caret - text[..byte_at(text, caret)].chars().next_back().map_or(0, char::len_utf16)
		} else {
			caret + char_at(text, caret).map_or(0, char::len_utf16)
		}
	}

	/// The selection after a key that moves the caret, for when the text it's in isn't drawn, so it can't tell the rows that Up and Down move by.
	pub(super) fn moved_by_key(&self, key: Key, modifiers: Modifiers) -> TextRange {
		let selection = self.current_selection();
		let text = &self.state.text;
		let (from, to) = selection.ordered();
		let end = units(text);

		let focus = match key {
			Key::A => return TextRange { anchor: 0, focus: end },
			Key::ArrowLeft if modifiers.is_none() && from != to => from,
			Key::ArrowRight if modifiers.is_none() && from != to => to,
			Key::ArrowLeft | Key::ArrowRight => self.moved_sideways(selection.focus, key == Key::ArrowLeft, modifiers),
			Key::ArrowUp => 0,
			Key::ArrowDown => end,
			Key::Home if modifiers.ctrl => 0,
			Key::End if modifiers.ctrl => end,
			Key::Home | Key::End => line_edge(text, selection.focus, key == Key::Home),
			_ => return selection,
		};
		TextRange {
			anchor: if modifiers.shift { selection.anchor } else { focus },
			focus,
		}
	}

	pub(super) fn delete(&mut self, backward: bool, modifiers: Modifiers) {
		let selection = self.current_selection();
		let text = &self.state.text;
		let deleted = if !selection.collapsed() {
			selection
		} else {
			let caret = selection.focus;
			TextRange {
				anchor: self.moved_sideways(caret, backward, modifiers),
				focus: caret,
			}
		};
		let (from, to) = deleted.ordered();

		let by_character = !(modifiers.mac_cmd || modifiers.alt || modifiers.ctrl);
		let pair =
			backward && by_character && selection.collapsed() && to == from + 1 && PAIRS.iter().any(|(opener, closer)| char_at(text, from) == Some(*opener) && char_at(text, to) == Some(*closer));
		let range = if pair { TextRange { anchor: from, focus: to + 1 } } else { deleted };
		self.replace(range, "", None, self.state.completion_open);
	}
}
