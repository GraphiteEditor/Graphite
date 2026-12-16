use crate::messages::broadcast::event::EventMessage;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// A dialog for confirming the closing a document with unsaved changes.
pub struct CloseDocumentDialog {
	pub document_name: String,
	pub document_id: DocumentId,
	/// Whether the document is loaded and selected, rather than left in storage until it's needed.
	pub loaded: bool,
}

impl DialogLayoutHolder for CloseDocumentDialog {
	const ICON: &'static str = "Warning";
	const TITLE: &'static str = "Closing Document";

	fn layout_buttons(&self) -> Layout {
		let document_id = self.document_id;
		let loaded = self.loaded;
		let widgets = vec![
			TextButton::new("Save")
				.emphasized(true)
				.on_update(move |_| {
					let save: Message = if loaded {
						DocumentMessage::SaveDocument.into()
					} else {
						PortfolioMessage::SaveDocumentAfterLoading { document_id }.into()
					};
					DialogMessage::CloseAndThen { followups: vec![save] }.into()
				})
				.widget_instance(),
			TextButton::new("Discard")
				.on_update(move |_| {
					// Only the selected document's tool can be partway through an edit
					let followups = if loaded {
						vec![EventMessage::ToolAbort.into(), PortfolioMessage::CloseDocument { document_id }.into()]
					} else {
						vec![PortfolioMessage::CloseDocument { document_id }.into()]
					};
					DialogMessage::CloseAndThen { followups }.into()
				})
				.widget_instance(),
			TextButton::new("Cancel").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for CloseDocumentDialog {
	fn layout(&self) -> Layout {
		let max_length = 60;
		let max_one_line_length = 40;

		let mut name = self.document_name.clone();

		name.truncate(max_length);
		let ellipsis = if self.document_name.len() > max_length { "…" } else { "" };

		let break_lines = if self.document_name.len() > max_one_line_length { '\n' } else { ' ' };

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new("Save document before closing it?").bold(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(format!("\"{name}{ellipsis}\"{break_lines}has unsaved changes")).multiline(true).widget_instance()]),
		])
	}
}
