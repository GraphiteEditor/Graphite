use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// Wraps text of any length into a dialog of a comfortable width to read, in pixels.
pub(super) const ERROR_TEXT_MAX_WIDTH: u32 = 340;

/// A dialog to notify users of a non-fatal error.
pub struct ErrorDialog {
	pub title: String,
	pub description: String,
}

impl DialogLayoutHolder for ErrorDialog {
	const ICON: &'static str = "Warning";
	const TITLE: &'static str = "Error";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![TextButton::new("OK").emphasized(true).on_update(|_| DialogMessage::Close.into()).widget_instance()];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for ErrorDialog {
	fn layout(&self) -> Layout {
		let text = |text: &str| TextLabel::new(text).multiline(true).sizing(WidgetSizing::default().max_width(ERROR_TEXT_MAX_WIDTH));

		Layout(vec![
			LayoutGroup::row(vec![text(&self.title).bold(true).widget_instance()]),
			LayoutGroup::row(vec![text(&self.description).widget_instance()]),
		])
	}
}
