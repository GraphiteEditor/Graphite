//! What browsers do in their text fields where egui's text editor does something else.

use egui::{Id, TextEdit, Ui};

/// Forgets the undo steps of what the text editor held before, like the text of another layer or node.
pub(crate) fn forget_undo_steps(ui: &Ui, edit_id: Id) {
	if let Some(mut edit_state) = TextEdit::load_state(ui.ctx(), edit_id) {
		edit_state.clear_undoer();
	}
}

/// Folds a caret move into the undo step before it, so undoing only steps through changes to the text.
pub(crate) fn keep_caret_moves_out_of_undo(ui: &Ui, edit_id: Id, text: &str) {
	let (any_events, time) = ui.input(|input| (!input.events.is_empty(), input.time));
	if !any_events {
		return;
	}
	let Some(mut edit_state) = TextEdit::load_state(ui.ctx(), edit_id) else { return };
	let Some(range) = edit_state.cursor.char_range() else { return };

	let present = (range, text.to_string());
	let mut undoer = edit_state.undoer();
	let Some(latest) = undoer.undo(&present).cloned().filter(|(_, latest_text)| latest_text == text) else {
		return;
	};

	// Undoing the latest step takes it out of the undo steps, unless it's the only one
	if undoer.undo(&latest).is_none() {
		undoer = Default::default();
	}
	undoer.feed_state(time, &present);
	undoer.add_undo(&present);
	edit_state.set_undoer(undoer);
}
