use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// Offers to update after a peer of a newer build was refused, by reloading on web or from the download page on desktop.
pub struct UpdateAvailableDialog {
	/// The session is still being joined, which resumes after a reload on web.
	pub joining: bool,
	/// The desktop app can't update itself by reloading.
	pub desktop: bool,
}

impl DialogLayoutHolder for UpdateAvailableDialog {
	const ICON: &'static str = "Reload";
	const TITLE: &'static str = "Update Available";

	fn layout_buttons(&self) -> Layout {
		let update_button = if self.desktop {
			TextButton::new("Update").on_update(|_| {
				DialogMessage::CloseAndThen {
					followups: vec![
						FrontendMessage::TriggerVisitLink {
							url: "https://graphite.art/download".into(),
						}
						.into(),
					],
				}
				.into()
			})
		} else {
			TextButton::new("Reload").on_update(|_| {
				DialogMessage::CloseAndThen {
					followups: vec![FrontendMessage::TriggerReloadPage.into()],
				}
				.into()
			})
		};

		let widgets = vec![
			update_button.emphasized(true).widget_instance(),
			TextButton::new("Later").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for UpdateAvailableDialog {
	fn layout(&self) -> Layout {
		let header = if self.joining {
			"This session runs a newer version of Graphite"
		} else {
			"A newer version of Graphite joined this session"
		};
		let description = match (self.joining, self.desktop) {
			(true, false) => {
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite.\n\
				\n\
				Reload to update, and the session opens again."
			}
			(true, true) => {
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite.\n\
				\n\
				Download the new version, then join again."
			}
			(false, false) => {
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite, so whoever joined waits\n\
				until this window updates.\n\
				\n\
				Reload to update. Open documents are restored\n\
				after the reload."
			}
			(false, true) => {
				"For now, everyone in a live session needs the exact\n\
				same version of Graphite, so whoever joined waits\n\
				until this app updates.\n\
				\n\
				Download the new version to update. Open documents\n\
				are restored the next time Graphite opens."
			}
		};

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new(header).bold(true).multiline(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(description).multiline(true).widget_instance()]),
		])
	}
}
