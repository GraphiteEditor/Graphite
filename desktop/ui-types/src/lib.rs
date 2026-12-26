mod consts;
mod input;

pub use consts::{MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT, PINCH_ZOOM_SPEED, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, TOUCHPAD_SCROLL_SPEED};
pub use input::{DragAction, InputEvent, InputEventBuilder, InputEventKind, KeyAction, Modifiers, MouseButton, Pen, PointerAction, PointerInputEventBuilder, PointerPosition, UnknownPosition};

use winit::dpi::{PhysicalPosition, PhysicalSize};

/// A part of the window, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowArea {
	pub position: PhysicalPosition<f64>,
	pub size: PhysicalSize<f64>,
}

impl WindowArea {
	pub fn contains(&self, position: PhysicalPosition<f64>) -> bool {
		let (x, y) = (position.x - self.position.x, position.y - self.position.y);
		(0.0..=self.size.width).contains(&x) && (0.0..=self.size.height).contains(&y)
	}
}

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
