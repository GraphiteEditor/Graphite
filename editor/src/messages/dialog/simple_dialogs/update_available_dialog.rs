use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// Offers to reload after a peer of a newer build was refused, so this window updates to it.
pub struct UpdateAvailableDialog {
	/// The session is still being joined, which resumes after the reload.
	pub joining: bool,
}

impl DialogLayoutHolder for UpdateAvailableDialog {
	const ICON: &'static str = "Reload";
	const TITLE: &'static str = "Update Available";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![
			TextButton::new("Reload")
				.emphasized(true)
				.on_update(|_| {
					DialogMessage::CloseAndThen {
						followups: vec![FrontendMessage::TriggerReloadPage.into()],
					}
					.into()
				})
				.widget_instance(),
			TextButton::new("Later").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for UpdateAvailableDialog {
	fn layout(&self) -> Layout {
		let (header, description) = if self.joining {
			(
				"This session runs a newer version of Graphite",
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite.\n\
				\n\
				Reload to update, and the session opens again.",
			)
		} else {
			(
				"A newer version of Graphite joined this session",
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite, so whoever joined waits\n\
				until this window updates.\n\
				\n\
				Reload to update. Open documents are restored\n\
				after the reload.",
			)
		};

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new(header).bold(true).multiline(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(description).multiline(true).widget_instance()]),
		])
	}
}
