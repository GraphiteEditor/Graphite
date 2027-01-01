use crate::utility_functions::widgets::patch_layout;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};

#[derive(Default)]
pub(crate) struct DialogStore {
	pub visible: bool,
	pub title: String,
	pub icon: Option<String>,
	pub buttons: Layout,
	pub column1: Layout,
	pub column2: Layout,
	pub panic_details: String,
}

impl DialogStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::DisplayDialog { title, icon } => {
				self.visible = true;
				self.title = title;
				self.icon = Some(icon);
			}
			FrontendMessage::DialogClose => {
				if self.panic_details.is_empty() {
					self.visible = false;
				}
			}
			FrontendMessage::DisplayDialogPanic { panic_info } => self.show_crash(panic_info),
			message => return Some(message),
		}
		None
	}

	pub(crate) fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) -> Result<(), Vec<WidgetDiff>> {
		let layout = match target {
			LayoutTarget::DialogButtons => &mut self.buttons,
			LayoutTarget::DialogColumn1 => &mut self.column1,
			LayoutTarget::DialogColumn2 => &mut self.column2,
			_ => return Err(diff),
		};
		patch_layout(layout, diff);
		Ok(())
	}

	fn show_crash(&mut self, panic_details: String) {
		self.visible = true;
		self.icon = Some("Failure".to_string());
		self.title = "Crash".to_string();
		self.panic_details = panic_details;
		self.column1 = Layout::default();
		self.column2 = Layout::default();
		self.buttons = Layout::default();
	}
}
