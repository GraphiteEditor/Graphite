use crate::data_transfer::TransferTarget;
use crate::wrapper::WgpuContext;
use crate::wrapper::messages::{DesktopWrapperMessage, FrontendMessage};

pub(crate) use graphite_desktop_ui_types::{
	Cursor, InputEvent, InputEventBuilder, MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT, PINCH_ZOOM_SPEED, Pen, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, TOUCHPAD_SCROLL_SPEED, WindowArea,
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
	fn start(wgpu_context: &WgpuContext) -> Result<Self, UiError>;
	fn send(&self, command: UiCommand);
	fn recv(&self) -> Option<UiEvent>;
	fn restart(&self) -> Result<(), UiError>;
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
	/// Whether a text field is focused, sent when that changes and once the UI has responded to presses, with how many since it was last sent.
	#[cfg_attr(not(feature = "ui_egui"), allow(dead_code))]
	TextFieldFocus {
		focused: bool,
		answered_presses: usize,
	},
	/// Where the drag over the window would be dropped, or none to refuse it there.
	#[cfg_attr(not(feature = "ui_egui"), allow(dead_code))]
	DropTarget(Option<TransferTarget>),
	/// The parts of the viewport that take presses and scrolls instead of the canvas under them.
	#[cfg_attr(not(feature = "ui_egui"), allow(dead_code))]
	KeptAreas(Vec<WindowArea>),
	/// Where text is being typed, or none if it isn't. Text still being composed there is dropped if it was interrupted.
	#[cfg_attr(not(feature = "ui_egui"), allow(dead_code))]
	TextCaret {
		area: Option<WindowArea>,
		interrupted: bool,
	},
	Message(DesktopWrapperMessage),
	Crashed,
}
