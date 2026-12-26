use graphite_editor::messages::app_window::app_window_message_handler::AppWindowPlatform;
use graphite_editor::messages::frontend::FrontendMessage;

pub(crate) struct AppWindowStore {
	pub platform: AppWindowPlatform,
	pub maximized: bool,
	pub fullscreen: bool,
	pub ui_scale: f64,
}

impl Default for AppWindowStore {
	fn default() -> Self {
		Self {
			platform: AppWindowPlatform::Web,
			maximized: false,
			fullscreen: false,
			ui_scale: 1.,
		}
	}
}

impl AppWindowStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::UpdatePlatform { platform } => self.platform = platform,
			FrontendMessage::UpdateMaximized { maximized } => self.maximized = maximized,
			FrontendMessage::UpdateFullscreen { fullscreen } => self.fullscreen = fullscreen,
			FrontendMessage::UpdateUIScale { scale } => self.ui_scale = scale,
			message => return Some(message),
		}
		None
	}
}
