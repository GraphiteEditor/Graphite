mod consts;
mod input;

pub use consts::{MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT, PINCH_ZOOM_SPEED, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, TOUCHPAD_SCROLL_SPEED};
pub use input::{DragAction, InputEvent, InputEventBuilder, InputEventKind, KeyAction, Modifiers, MouseButton, PointerAction, PointerInputEventBuilder, PointerPosition, UnknownPosition};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Cursor {
	Icon(winit::cursor::CursorIcon),
	Custom { rgba: Vec<u8>, width: u16, height: u16, hotspot_x: u16, hotspot_y: u16 },
	None,
}

impl From<winit::cursor::CursorIcon> for Cursor {
	fn from(icon: winit::cursor::CursorIcon) -> Self {
		Cursor::Icon(icon)
	}
}
