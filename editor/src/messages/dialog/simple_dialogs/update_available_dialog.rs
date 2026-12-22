use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// Offers to reload after a peer of a newer build was refused, so this window updates to it.
pub struct UpdateAvailableDialog {
	/// The document still joining the session, which is joined again after the reload.
	pub joining: Option<DocumentId>,
}

impl DialogLayoutHolder for UpdateAvailableDialog {
	const ICON: &'static str = "Reload";
	const TITLE: &'static str = "Update Available";

	fn layout_buttons(&self) -> Layout {
		let joining = self.joining;
		let reload = move || -> Message {
			match joining {
				Some(document_id) => SyncMessage::ReloadToJoin { document_id }.into(),
				None => FrontendMessage::TriggerReloadPage { url: None }.into(),
			}
		};
		let widgets = vec![
			TextButton::new("Reload")
				.emphasized(true)
				.on_update(move |_| DialogMessage::CloseAndThen { followups: vec![reload()] }.into())
				.widget_instance(),
			TextButton::new("Later").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for UpdateAvailableDialog {
	fn layout(&self) -> Layout {
		let (header, description) = match self.joining {
			Some(_) => (
				"This session runs a newer version of Graphite",
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite.\n\
				\n\
				Reload to update, and the session opens again.",
			),
			None => (
				"A newer version of Graphite joined this session",
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite, so whoever joined waits\n\
				until this window updates.\n\
				\n\
				Reload to update. Open documents are restored\n\
				after the reload.",
			),
		};

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new(header).bold(true).multiline(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(description).multiline(true).widget_instance()]),
		])
	}
}
