//! What browsers do in their text fields where egui's text editor does something else.

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditOutput;
use egui::{Event, Id, Key, TextEdit, Ui, vec2};

/// Forgets the undo steps of what the text editor held before, like the text of another layer or node.
pub(crate) fn forget_undo_steps(ui: &Ui, edit_id: Id) {
	if let Some(mut edit_state) = TextEdit::load_state(ui.ctx(), edit_id) {
		edit_state.clear_undoer();
	}
}

/// Places the caret as in a text area just given its text, rather than where it was in the text it held before.
pub(crate) fn place_caret_at_end(ui: &Ui, edit_id: Id, text: &str) {
	let mut edit_state = TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
	edit_state.cursor.set_char_range(Some(CCursorRange::one(CCursor::end_of_str(text))));
	TextEdit::store_state(ui.ctx(), edit_id, edit_state);
}

/// Folds a caret move into the undo step before it, so undoing only steps through changes to the text.
pub(crate) fn keep_caret_moves_out_of_undo(ui: &Ui, edit_id: Id, text: &str) {
	if !ui.memory(|memory| memory.has_focus(edit_id)) {
		return;
	}
	let Some(mut edit_state) = TextEdit::load_state(ui.ctx(), edit_id) else { return };
	let Some(range) = edit_state.cursor.char_range() else { return };

	// The undo steps are copied to be looked through, so that's only done for a caret that moved
	let caret_id = edit_id.with("latest_caret");
	let latest_range = ui.data_mut(|data| {
		let latest = data.get_temp::<CCursorRange>(caret_id);
		data.insert_temp(caret_id, range);
		latest
	});
	if latest_range == Some(range) {
		return;
	}

	let present = (range, text.to_string());
	let mut undoer = edit_state.undoer();
	let Some(latest) = undoer.undo(&present).cloned().filter(|(_, latest_text)| latest_text == text) else {
		return;
	};

	// Undoing the latest step takes it out of the undo steps, unless it's the only one
	if undoer.undo(&latest).is_none() {
		undoer = Default::default();
	}
	undoer.feed_state(ui.input(|input| input.time), &present);
	undoer.add_undo(&present);
	edit_state.set_undoer(undoer);
}

/// Keeps the middle button from doing anything to a text editor, and the right button from deselecting the text it's pressed on.
pub(crate) fn ignore_other_buttons(ui: &Ui, edit_id: Id, focused_before: Option<Id>, output: &mut TextEditOutput) {
	let Some(pointer) = output.response.response.interact_pointer_pos() else { return };
	let (left, right, right_pressed) = ui.input(|input| {
		let pointer = &input.pointer;
		(
			pointer.primary_down() || pointer.primary_pressed() || pointer.primary_released(),
			pointer.secondary_down() || pointer.secondary_pressed(),
			pointer.secondary_pressed(),
		)
	});
	if left {
		return;
	}

	// This is the selection from before the pointer changed it, which an editor that wasn't focused doesn't have
	let Some(selection) = output.cursor_range else {
		if !right {
			ui.memory_mut(|memory| match focused_before {
				Some(focused) if memory.has_focus(edit_id) => memory.request_focus(focused),
				_ => memory.surrender_focus(edit_id),
			});
		}
		return;
	};

	let caret = output.galley.cursor_from_pos(pointer - output.galley_pos + vec2(output.galley.rect.left(), 0.));
	let [start, end] = selection.sorted_cursors();
	let on_selection = !selection.is_empty() && (start.index..=end.index).contains(&caret.index);
	let kept = if right_pressed && !on_selection { CCursorRange::one(caret) } else { selection };
	if output.state.cursor.char_range() != Some(kept) {
		output.state.cursor.set_char_range(Some(kept));
		TextEdit::store_state(ui.ctx(), edit_id, output.state.clone());
		ui.ctx().request_discard("The left button alone changes what's selected");
	}
}

/// Scrolls a text area to the caret while a selection is dragged past its top or bottom edge, for as long as the pointer stays there.
pub(crate) fn scroll_to_dragged_caret(ui: &Ui, output: &TextEditOutput) {
	let dragged = output.response.response.dragged() && ui.input(|input| input.pointer.primary_down());
	let Some(range) = output.state.cursor.char_range().filter(|_| dragged) else { return };

	let caret = output.galley.pos_from_cursor(range.primary).translate(output.galley_pos.to_vec2());
	let visible = ui.clip_rect().y_range();
	if caret.min.y < visible.min || caret.max.y > visible.max {
		ui.scroll_to_rect(caret, None);
		ui.ctx().request_repaint();
	}
}

/// How much of a page the caret moves by, which leaves some of what was in view to go on from.
const PAGE_MOVED: f32 = 0.875;

/// Has Page Up and Page Down move the caret by a page, by way of the arrow keys, which is all that egui moves it by. The scroll area has to follow.
pub(crate) fn move_by_pages(ui: &Ui, page_height: f32, line_height: f32) {
	// On a Mac, these keys scroll and leave the caret where it is
	if cfg!(target_os = "macos") {
		let pages = ui.input(|input| f32::from(input.key_pressed(Key::PageUp)) - f32::from(input.key_pressed(Key::PageDown)));
		ui.scroll_with_delta(vec2(0., pages * page_height * PAGE_MOVED));
		return;
	}

	let lines = ((page_height * PAGE_MOVED / line_height) as usize).max(1);
	let arrow_for = |key: Key| match key {
		Key::PageUp => Some(Key::ArrowUp),
		Key::PageDown => Some(Key::ArrowDown),
		_ => None,
	};
	ui.input_mut(|input| {
		for mut event in std::mem::take(&mut input.events) {
			let mut presses = 1;
			if let Event::Key { key, pressed: true, modifiers, .. } = &mut event
				&& !(modifiers.ctrl || modifiers.alt)
				&& let Some(arrow) = arrow_for(*key)
			{
				*key = arrow;
				presses = lines;
			}
			input.events.extend(std::iter::repeat_n(event, presses));
		}
	});
}
