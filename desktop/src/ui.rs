use crate::preferences::DesktopPreferences;
use crate::wrapper::WgpuContext;
use crate::wrapper::messages::{DesktopWrapperMessage, FrontendMessage};

mod cef;
pub(crate) use cef::*;

pub(crate) trait UiBackend: Sized {
	fn start(preferences: &DesktopPreferences, wgpu_context: &WgpuContext) -> Result<Self, UiError>;
	fn send(&self, command: UiCommand);
	fn recv(&self) -> Option<UiEvent>;
	fn restart(&self, preferences: &DesktopPreferences) -> Result<(), UiError>;
	fn shutdown(&self);
}

pub(crate) type UiError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) enum UiCommand {
	Input(InputEvent),
	Resized { width: u32, height: u32 },
	ScaleChanged(f64),
	Refresh,
	Message(Vec<FrontendMessage>),
}

pub(crate) enum UiEvent {
	Ready,
	Frame(wgpu::Texture),
	Cursor(Cursor),
	Message(DesktopWrapperMessage),
	Crashed,
}
