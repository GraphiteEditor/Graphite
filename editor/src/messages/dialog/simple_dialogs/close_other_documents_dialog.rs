use super::close_all_documents_dialog::unsaved_documents_layout;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// A dialog for confirming the closing of every document but one, from the Close Others entry of a document tab's context menu.
pub struct CloseOtherDocumentsDialog {
	pub unsaved_document_names: Vec<String>,
	/// The document left open.
	pub document_id: DocumentId,
}

impl DialogLayoutHolder for CloseOtherDocumentsDialog {
	const ICON: &'static str = "Warning";
	const TITLE: &'static str = "Closing Other Documents";

	fn layout_buttons(&self) -> Layout {
		let document_id = self.document_id;
		let widgets = vec![
			TextButton::new("Discard All")
				.emphasized(true)
				.tooltip_description("Closes every other open document without saving, losing the unsaved changes listed here.")
				.on_update(move |_| {
					DialogMessage::CloseAndThen {
						followups: vec![PortfolioMessage::CloseOtherDocuments { document_id }.into()],
					}
					.into()
				})
				.widget_instance(),
			TextButton::new("Cancel").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for CloseOtherDocumentsDialog {
	fn layout(&self) -> Layout {
		unsaved_documents_layout(&self.unsaved_document_names)
	}
}
