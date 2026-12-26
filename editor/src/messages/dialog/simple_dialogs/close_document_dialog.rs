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
						DialogMessage::CloseAndThen {
							followups: vec![PortfolioMessage::SelectDocument { document_id }.into(), DocumentMessage::SaveDocument.into()],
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

		let char_count = self.document_name.chars().count();
		let name: String = self.document_name.chars().take(MAX_DOCUMENT_NAME_LENGTH_IN_DIALOG).collect();
		let ellipsis = if char_count > MAX_DOCUMENT_NAME_LENGTH_IN_DIALOG { "…" } else { "" };

		let break_lines = if char_count > max_one_line_length { '\n' } else { ' ' };

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new("Save document before closing it?").bold(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(format!("\"{name}{ellipsis}\"{break_lines}has unsaved changes")).multiline(true).widget_instance()]),
		])
	}
}
