//! Keeps a decimal number like 1.25 a single word, as in browsers, while egui ends a word at every point.

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditOutput;
use egui::text_selection::text_cursor_state::{ccursor_next_word, ccursor_previous_word};
use egui::{Event, Id, Key, TextEdit, Ui, vec2};
use std::ops::Range;

fn is_digit(characters: &[char], index: usize) -> bool {
	characters.get(index).is_some_and(char::is_ascii_digit)
}

fn is_decimal_point(characters: &[char], index: usize) -> bool {
	characters.get(index) == Some(&'.') && index > 0 && is_digit(characters, index - 1) && is_digit(characters, index + 1)
}

/// Where the caret goes from a character index to the next or previous end of a word, and how many of egui's words that passes.
fn step(text: &str, from: usize, backward: bool) -> (usize, usize) {
	let characters: Vec<char> = text.chars().collect();
	let (mut caret, mut steps) = (from.min(characters.len()), 0);
	loop {
		let cursor = CCursor::new(caret);
		let word_end = if backward { ccursor_previous_word(text, cursor) } else { ccursor_next_word(text, cursor) };
		caret = word_end.index.0;
		steps += 1;

		let beside_point = is_decimal_point(&characters, caret) || (caret > 0 && is_decimal_point(&characters, caret - 1));
		if !beside_point {
			return (caret, steps);
		}
	}
}

pub(crate) fn word_end(text: &str, from: usize, backward: bool) -> usize {
	step(text, from, backward).0
}

/// The decimal number that has the character, if it's in one that isn't part of a longer word.
fn decimal_number_at(text: &str, index: usize) -> Option<Range<usize>> {
	let characters: Vec<char> = text.chars().collect();
	let in_number = |index: usize| is_digit(&characters, index) || is_decimal_point(&characters, index);
	if !in_number(index) {
		return None;
	}

	let start = (0..index).rev().take_while(|&index| in_number(index)).last().unwrap_or(index);
	let end = (index..characters.len()).take_while(|&index| in_number(index)).last().map_or(index, |last| last + 1);
	let in_word = |index: Option<usize>| index.and_then(|index| characters.get(index)).is_some_and(|&character| character.is_alphanumeric() || character == '_');
	let whole_word = !in_word(start.checked_sub(1)) && !in_word(Some(end));
	(whole_word && characters[start..end].contains(&'.')).then_some(start..end)
}

/// Repeats the keys that move or delete by words as often as it takes egui to get past a decimal point.
pub(crate) fn pass_decimal_points(ui: &Ui, edit_id: Id, text: &str) {
	let selection = TextEdit::load_state(ui.ctx(), edit_id).and_then(|edit_state| edit_state.cursor.char_range());
	let Some(selection) = selection.filter(|_| text.contains('.')) else { return };

	// The ends of the selection, unknown once a key that isn't followed here changes them
	let mut selected = Some((selection.secondary.index.0, selection.primary.index.0));
	ui.input_mut(|input| {
		for event in std::mem::take(&mut input.events) {
			let mut presses = 1;
			match &event {
				Event::Key { key, pressed: true, modifiers, .. } => {
					let (backward, deletes) = match key {
						Key::ArrowLeft => (true, false),
						Key::ArrowRight => (false, false),
						Key::Backspace => (true, true),
						Key::Delete => (false, true),
						_ => (false, false),
					};
					let by_words = (modifiers.ctrl || modifiers.alt) && !modifiers.mac_cmd && matches!(key, Key::ArrowLeft | Key::ArrowRight | Key::Backspace | Key::Delete);
					let moved = selected.filter(|(anchor, caret)| by_words && !(deletes && anchor != caret)).map(|(anchor, caret)| {
						let (caret, steps) = step(text, caret, backward);
						presses = steps;
						(if modifiers.shift { anchor } else { caret }, caret)
					});
					selected = moved.filter(|_| !deletes);
				}
				Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) => selected = None,
				_ => {}
			}
			input.events.extend(std::iter::repeat_n(event, presses));
		}
	});
}

/// Whether the range is all of a line, which a triple-click selects.
fn covers_line(text: &str, range: CCursorRange) -> bool {
	let [start, end] = range.sorted_cursors().map(|cursor| cursor.index.0);
	let ends_line = |character: Option<char>| character.is_none_or(|character| character == '\n');
	let before = start.checked_sub(1).and_then(|index| text.chars().nth(index));
	ends_line(before) && ends_line(text.chars().nth(end))
}

/// Selects a decimal number whole when it's double-clicked.
pub(crate) fn select_whole_number(ui: &Ui, edit_id: Id, text: &str, output: &mut TextEditOutput) {
	let response = &output.response.response;
	let Some(pointer) = response.interact_pointer_pos() else { return };
	let (pressed, shift) = ui.input(|input| (input.pointer.primary_pressed(), input.modifiers.shift));

	// A press selects something only as the second or later one of a multiple click
	let selection = output.state.cursor.char_range().filter(|range| !range.is_empty());
	let Some(selection) = selection.filter(|_| (pressed || response.double_clicked()) && !shift) else {
		return;
	};

	let position = pointer - output.galley_pos + vec2(output.galley.rect.left(), 0.);
	let caret = output.galley.cursor_from_pos(position);
	let before_caret = position.x < output.galley.pos_from_cursor(caret).center().x;
	let character = caret.index.0.saturating_sub(usize::from(before_caret));

	let Some(number) = decimal_number_at(text, character) else { return };
	let number = CCursorRange::two(CCursor::new(number.start), CCursor::new(number.end));
	if number != selection && !covers_line(text, selection) {
		output.state.cursor.set_char_range(Some(number));
		TextEdit::store_state(ui.ctx(), edit_id, output.state.clone());
		ui.ctx().request_discard("A double-click selects a whole number");
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_decimal_point_does_not_end_a_word() {
		let text = "1.25, 0.5 end. 3";
		assert_eq!((step(text, 0, false), step(text, 4, true)), ((4, 2), (0, 2)));
		assert_eq!((word_end(text, 1, false), word_end(text, 2, true)), (4, 0));
		assert_eq!(word_end("www.example", 0, false), 3, "a point between letters does");
	}

	#[test]
	fn a_number_is_found_from_any_of_its_characters() {
		let text = "1.25, 0.5 7 v1.2";
		assert_eq!((0..4).map(|index| decimal_number_at(text, index)).collect::<Vec<_>>(), vec![Some(0..4); 4]);
		assert_eq!(decimal_number_at(text, 4), None, "the comma");
		assert_eq!(decimal_number_at(text, 8), Some(6..9));
		assert_eq!(decimal_number_at(text, 10), None, "an integer is a word already");
		assert_eq!(decimal_number_at(text, 13), None, "part of a longer word");
	}
}
