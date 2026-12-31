use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// Asks to install an update somewhere else, since this copy of the app can't be replaced where it is.
pub struct InstallUpdateInHomeFolderDialog;

impl DialogLayoutHolder for InstallUpdateInHomeFolderDialog {
	const ICON: &'static str = "Reload";
	const TITLE: &'static str = "Install Update";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![
			TextButton::new("Install and Restart")
				.emphasized(true)
				.on_update(|_| {
					DialogMessage::CloseAndThen {
						followups: vec![AppWindowMessage::AllowUpdateInHomeFolder.into(), AppWindowMessage::Restart.into()],
					}
					.into()
				})
				.widget_instance(),
			TextButton::new("Later").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for InstallUpdateInHomeFolderDialog {
	fn layout(&self) -> Layout {
		let description = "
			This running instance of Graphite can't be updated\n\
			where it is. The new version can go in your home\n\
			folder instead, and will update itself from there.\n\
			\n\
			Your working state will be restored to where you\n\
			left off, including tabs, unsaved documents, and\n\
			undo history. This copy can then be deleted.
			"
		.trim();

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new("Install the update in your home folder?").bold(true).multiline(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(description).multiline(true).widget_instance()]),
		])
	}
}
