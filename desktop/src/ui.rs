use crate::preferences::DesktopPreferences;
use crate::wrapper::WgpuContext;
use crate::wrapper::messages::{DesktopWrapperMessage, FrontendMessage};

pub(crate) use graphite_desktop_ui_types::{
	Cursor, InputEvent, InputEventBuilder, MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT, PINCH_ZOOM_SPEED, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, SCROLL_SPEED_X, SCROLL_SPEED_Y,
};

#[cfg(not(feature = "ui_egui"))]
mod cef;
#[cfg(not(feature = "ui_egui"))]
pub(crate) use cef::*;

#[cfg(feature = "ui_egui")]
mod egui;
#[cfg(feature = "ui_egui")]
pub(crate) use egui::*;

pub(crate) trait UiBackend: Sized {
	fn start(preferences: &DesktopPreferences, wgpu_context: &WgpuContext) -> Result<Self, UiError>;
	fn send(&self, command: UiCommand);
	fn recv(&self) -> Option<UiEvent>;
	fn restart(&self, preferences: &DesktopPreferences) -> Result<(), UiError>;
	fn shutdown(&self);
}

pub(crate) type UiError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) enum UiCommand {
	BeginFrame,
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
