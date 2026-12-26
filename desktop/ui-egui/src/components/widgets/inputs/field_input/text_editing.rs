//! What browsers do in their text fields where egui's text editor does something else.

use egui::{Id, TextEdit, Ui};

/// Forgets the undo steps of what the text editor held before, like the text of another layer or node.
pub(crate) fn forget_undo_steps(ui: &Ui, edit_id: Id) {
	if let Some(mut edit_state) = TextEdit::load_state(ui.ctx(), edit_id) {
		edit_state.clear_undoer();
	}
}
