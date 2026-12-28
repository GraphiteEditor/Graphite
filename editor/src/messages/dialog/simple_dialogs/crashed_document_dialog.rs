use crate::application::{GRAPHITE_GIT_COMMIT_HASH, Host};
use crate::messages::frontend::utility_types::DocumentInfo;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

const MAX_NAME_LENGTH: usize = 40;
/// Longer names get a line to themselves.
const MAX_NAME_LENGTH_ON_SHARED_LINE: usize = 18;
/// GitHub answers longer URLs with an error.
const MAX_REPORT_URL_LENGTH: usize = 8000;

/// Tells the user that opening a document crashed Graphite, so it was left closed.
pub struct CrashedDocumentDialog {
	pub document: DocumentInfo,
	pub crash_log: Option<String>,
	pub host: Host,
}

impl DialogLayoutHolder for CrashedDocumentDialog {
	const ICON: &'static str = "Warning";
	const TITLE: &'static str = "Document Not Opened";

	fn layout_buttons(&self) -> Layout {
		let document_id = self.document.id;

		let widgets = vec![
			TextButton::new("Dismiss")
				.emphasized(true)
				.tooltip_description("Leaves the document closed. Clicking its tab shows this dialog again.")
				.on_update(|_| DialogMessage::Close.into())
				.widget_instance(),
			TextButton::new("Try Again (May Crash)")
				.tooltip_description("If it does crash, the next launch leaves the document closed again.")
				.on_update(move |_| {
					DialogMessage::CloseAndThen {
						followups: vec![PortfolioMessage::OpenCrashedDocument { document_id }.into()],
					}
					.into()
				})
				.widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for CrashedDocumentDialog {
	fn layout(&self) -> Layout {
		let name = if self.document.name.trim().is_empty() { "Untitled Document" } else { self.document.name.trim() };
		let shortened: String = name.chars().take(MAX_NAME_LENGTH).collect();
		let ellipsis = if name.chars().count() > MAX_NAME_LENGTH { "…" } else { "" };
		let line_break = if name.chars().count() > MAX_NAME_LENGTH_ON_SHARED_LINE { '\n' } else { ' ' };

		let report_url = report_url(self.crash_log.as_deref(), self.host);
		let document = self.document.clone();

		Layout(vec![
			LayoutGroup::row(vec![TextLabel::new("Opening this document earlier caused a crash").bold(true).widget_instance()]),
			LayoutGroup::row(vec![
				TextLabel::new(format!(
					"\"{shortened}{ellipsis}\"{line_break}may be causing the editor to encounter an\n\
					unexpected condition. Its contents are safe, but if the crash\n\
					recurs after a retry, this likely requires updating Graphite when\n\
					a fix is available."
				))
				.multiline(true)
				.widget_instance(),
			]),
			LayoutGroup::row(vec![
				TextButton::new("Save a Copy…")
					.icon("Save")
					.tooltip_description("Saves the document as a file without opening it, such as to attach it to a bug report.")
					.flush(true)
					.on_update(move |_| FailedDocumentsMessage::DownloadDocument { document: document.clone() }.into())
					.widget_instance(),
			]),
			LayoutGroup::row(vec![
				TextButton::new("Ask on Discord")
					.icon("Volunteer")
					.tooltip_description("Share the file with the team to get help with it.")
					.flush(true)
					.on_update(|_| {
						FrontendMessage::TriggerVisitLink {
							url: "https://discord.graphite.art".into(),
						}
						.into()
					})
					.widget_instance(),
			]),
			LayoutGroup::row(vec![
				TextButton::new("Report on GitHub")
					.icon("Bug")
					.tooltip_description("Files a bug report, filled in with the crash details if there are any.")
					.flush(true)
					.on_update(move |_| FrontendMessage::TriggerVisitLink { url: report_url.clone() }.into())
					.widget_instance(),
			]),
		])
	}
}

/// The page for reporting the crash on GitHub, filled in with as much of the start of the log as fits.
fn report_url(crash_log: Option<&str>, host: Host) -> String {
	let url = |log: &str| {
		let body = format!(
			"**Describe the Crash**\n\
			Graphite crashed while opening a document. Explain what you last changed in it, if you remember, and attach the document if you can share it.\n\
			\n\
			**Version and OS**\n\
			{}, {host:?}\n\
			\n\
			**Crash Log**\n\
			```\n{log}\n```",
			GRAPHITE_GIT_COMMIT_HASH.get(..8).unwrap_or(GRAPHITE_GIT_COMMIT_HASH),
		);
		let parameters = [("title", "[Crash Report] "), ("body", &body), ("labels", "Crash")];
		url::Url::parse_with_params("https://github.com/GraphiteEditor/Graphite/issues/new", parameters)
			.map_or_else(|_| "https://github.com/GraphiteEditor/Graphite/issues/new".to_string(), String::from)
	};

	let mut log = crash_log.unwrap_or("No details were recorded.").trim();
	loop {
		let candidate = url(log);
		if candidate.len() <= MAX_REPORT_URL_LENGTH {
			return candidate;
		}
		// The first panic is the cause, so the end is what's left out
		let shorter = log.len() * 3 / 4;
		log = &log[..log.floor_char_boundary(shorter)];
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_long_crash_log_keeps_its_start_in_a_url_github_accepts() {
		let log = format!("first panic\n{}", "é at a frame\n".repeat(5000));
		let url = report_url(Some(&log), Host::Windows);

		assert!(url.len() <= MAX_REPORT_URL_LENGTH);
		assert!(url.contains("first+panic"), "{url}");
	}
}
