use crate::consts::MAX_DOCUMENT_NAME_LENGTH_IN_DIALOG;
use crate::messages::broadcast::event::EventMessage;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// A dialog for confirming the closing a document with unsaved changes.
pub struct CloseDocumentDialog {
	pub document_name: String,
	pub document_id: DocumentId,
	/// Whether the dialog offers to save the document, which one still loading can't be.
	pub can_save: bool,
}

impl DialogLayoutHolder for CloseDocumentDialog {
	const ICON: &'static str = "Warning";
	const TITLE: &'static str = "Closing Document";

	fn layout_buttons(&self) -> Layout {
		let document_id = self.document_id;

		let mut widgets = Vec::new();
		if self.can_save {
			widgets.push(
				TextButton::new("Save")
					.emphasized(true)
					.on_update(move |_| {
						let message = DocumentMessage::SaveDocumentThenClose;
						DialogMessage::CloseAndThen {
							followups: vec![PortfolioMessage::DocumentPassMessage { document_id, message }.into()],
						}
						.into()
					})
					.widget_instance(),
			);
		}
		widgets.push(
			TextButton::new("Discard")
				.emphasized(!self.can_save)
				.on_update(move |_| {
					DialogMessage::CloseAndThen {
						followups: vec![EventMessage::ToolAbort.into(), PortfolioMessage::CloseDocument { document_id }.into()],
					}
					.into()
				})
				.widget_instance(),
		);
		widgets.push(TextButton::new("Cancel").on_update(|_| DialogMessage::Close.into()).widget_instance());

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for CloseDocumentDialog {
	fn layout(&self) -> Layout {
		let max_one_line_length = 40;

		// Counted in characters, since cutting at a byte index can split a multi-byte character
		let name_length = self.document_name.chars().count();
		let name = self.document_name.chars().take(MAX_DOCUMENT_NAME_LENGTH_IN_DIALOG).collect::<String>();
		let ellipsis = if name_length > MAX_DOCUMENT_NAME_LENGTH_IN_DIALOG { "…" } else { "" };

		let break_lines = if name_length > max_one_line_length { '\n' } else { ' ' };

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new("Save document before closing it?").bold(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(format!("\"{name}{ellipsis}\"{break_lines}has unsaved changes")).multiline(true).widget_instance()]),
		])
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn names_are_shortened_at_a_character_rather_than_a_byte() {
		// 58 letters but 63 bytes, with byte 60 inside the "ä", and a longer name that does need shortening
		for document_name in [
			"Plakat für das Straßenfest, überarbeitete Fassung für März",
			"Plakat für das Straßenfest, überarbeitete Fassung für März, mit Grüßen aus Köln",
		] {
			let dialog = CloseDocumentDialog {
				document_name: document_name.into(),
				document_id: DocumentId(0),
				can_save: true,
			};
			dialog.layout();
		}
	}
}
