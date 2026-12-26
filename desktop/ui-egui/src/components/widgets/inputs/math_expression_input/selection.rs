use super::indices::{char_index, units};
use super::{Instance, TextRange};
use egui::TextEdit;
use egui::text::{CCursor, CCursorRange};

impl Instance<'_> {
	pub(super) fn current_selection(&self) -> TextRange {
		if let Some(pending) = self.state.pending
			&& !self.up_to_date()
		{
			return pending;
		}
		if !self.state.focused {
			return TextRange::caret(units(&self.state.text));
		}
		self.state.selection
	}

	pub(super) fn set_selection(&mut self, selection: TextRange) {
		self.state.selection = selection;
		self.state.last_interaction = self.now;
		let Some(text) = self.rendered_text() else { return };
		let range = CCursorRange {
			primary: CCursor::new(char_index(text, selection.focus)),
			secondary: CCursor::new(char_index(text, selection.anchor)),
			h_pos: None,
		};
		let mut edit_state = TextEdit::load_state(&self.ctx, self.edit_id).unwrap_or_default();
		edit_state.cursor.set_char_range(Some(range));
		TextEdit::store_state(&self.ctx, self.edit_id, edit_state);
	}

	pub(super) fn place_selection(&mut self, selection: TextRange) {
		if self.up_to_date() {
			self.set_selection(selection);
		} else {
			self.state.pending = Some(selection);
		}
	}

	pub(super) fn step_through_brackets(&mut self, backward: bool) -> bool {
		if !self.up_to_date() {
			return true;
		}

		let selection = self.current_selection();
		if !self.state.focused || !selection.collapsed() {
			return false;
		}
		let caret = selection.focus;
		let pair = self.brackets_at_caret();
		let tokens = &self.state.rendered.as_ref().expect("the text is drawn").tokens;

		let onward = |opener_index: usize| -> Option<usize> {
			let opener = &tokens[opener_index];
			let closer = opener.partner.map(|partner| &tokens[partner as usize]);
			let mut separators = tokens.iter().filter(|token| token.separates == Some(opener_index as u32));
			if backward {
				return Some(separators.rfind(|token| (token.start as usize) < caret).map_or(opener.start, |token| token.start) as usize);
			}
			separators
				.find(|token| token.end as usize > caret)
				.map(|token| token.end as usize)
				.or(closer.map(|closer| closer.end as usize))
		};

		let mut target = None;
		if let Some((first, second)) = pair {
			let opener_index = first.min(second);
			let (opener, closer) = (&tokens[opener_index], &tokens[first.max(second)]);
			let (opener_start, opener_end, closer_start, closer_end) = (opener.start as usize, opener.end as usize, closer.start as usize, closer.end as usize);
			target = if !backward {
				if caret == opener_start {
					Some(opener_end)
				} else if caret == opener_end {
					onward(opener_index)
				} else if caret == closer_start {
					Some(closer_end)
				} else {
					None
				}
			} else if caret == closer_end {
				Some(closer_start)
			} else if caret == closer_start {
				onward(opener_index)
			} else if caret == opener_end {
				Some(opener_start)
			} else {
				None
			};
		}

		if target.is_none() {
			let separator = |at_start: bool| {
				tokens
					.iter()
					.find(|token| token.separates.is_some() && (if at_start { token.start } else { token.end }) as usize == caret)
			};
			let ahead = separator(!backward);
			let behind = separator(backward);
			if let Some(ahead) = ahead {
				target = Some(if backward { ahead.start } else { ahead.end } as usize);
			} else if let Some(opener) = behind.and_then(|behind| behind.separates) {
				target = onward(opener as usize);
			}
		}
		let Some(target) = target else { return false };

		self.close_completions();
		self.set_selection(TextRange::caret(target));
		true
	}
}
