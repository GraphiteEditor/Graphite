use crate::application::commit_info_localized;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// A dialog for displaying information on [BuildMetadata] viewable via *Help* > *About Graphite* in the menu bar.
pub struct AboutGraphiteDialog {
	pub localized_commit_date: String,
	pub localized_commit_year: String,
}

impl DialogLayoutHolder for AboutGraphiteDialog {
	const ICON: &'static str = "GraphiteLogo";
	const TITLE: &'static str = "About Graphite";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![TextButton::new("OK").emphasized(true).on_update(|_| DialogMessage::Close.into()).widget_instance()];

		Layout(vec![LayoutGroup::row(widgets)])
	}

	fn layout_column_2(&self) -> Layout {
		let links = [
			("Heart", "Donate", "https://graphite.art/donate/", "Opens the donation page on graphite.art in your web browser."),
			("GraphiteLogo", "Website", "https://graphite.art", "Opens graphite.art in your web browser."),
			(
				"Volunteer",
				"Volunteer",
				"https://graphite.art/volunteer/",
				"Opens the volunteering page on graphite.art in your web browser.",
			),
			(
				"Credits",
				"Credits",
				"https://github.com/GraphiteEditor/Graphite/graphs/contributors",
				"Opens the list of code contributors on GitHub in your web browser.",
			),
		];
		let mut widgets = links
			.into_iter()
			.map(|(icon, label, url, description)| {
				TextButton::new(label)
					.icon(icon)
					.tooltip_description(description)
					.flush(true)
					.on_update(|_| FrontendMessage::TriggerVisitLink { url: url.into() }.into())
					.widget_instance()
			})
			.collect::<Vec<_>>();

		// Cloning here and below seems to be necessary to appease the borrow checker, as far as I can tell.
		let localized_commit_year = self.localized_commit_year.clone();
		widgets.push(
			TextButton::new("Licenses")
				.icon("License")
				.tooltip_description("Shows the licenses covering Graphite's source code, its branding, and the third party code it's distributed with.")
				.flush(true)
				.on_update(move |_| {
					DialogMessage::RequestLicensesDialogWithLocalizedCommitDate {
						localized_commit_year: localized_commit_year.clone(),
					}
					.into()
				})
				.widget_instance(),
		);

		Layout(vec![LayoutGroup::column(widgets)])
	}
}

impl LayoutHolder for AboutGraphiteDialog {
	fn layout(&self) -> Layout {
		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new("About this release").bold(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(commit_info_localized(&self.localized_commit_date)).multiline(true).widget_instance()]),
			LayoutGroup::row(vec![TextLabel::new(format!("Copyright © {} Graphite contributors", self.localized_commit_year)).widget_instance()]),
		])
	}
}
