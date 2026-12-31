use super::error_dialog::ERROR_TEXT_MAX_WIDTH;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

/// A dialog to notify users that changes couldn't be autosaved, so they have to be saved by hand.
pub struct AutosaveNotWorkingDialog {
	pub description: String,
}

impl DialogLayoutHolder for AutosaveNotWorkingDialog {
	const ICON: &'static str = "Warning";
	const TITLE: &'static str = "Autosave Not Working";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![TextButton::new("OK").emphasized(true).on_update(|_| DialogMessage::Close.into()).widget_instance()];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for AutosaveNotWorkingDialog {
	fn layout(&self) -> Layout {
		let description = TextLabel::new(&self.description).multiline(true).sizing(WidgetSizing::default().max_width(ERROR_TEXT_MAX_WIDTH));

		Layout(vec![LayoutGroup::row(vec![description.widget_instance()])])
	}
}
