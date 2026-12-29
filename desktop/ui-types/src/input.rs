use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, Ime, KeyEvent};
use winit::keyboard::{Key, KeyLocation, ModifiersState, PhysicalKey, SmolStr};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct InputEvent {
	pub kind: InputEventKind,
	pub modifiers: Modifiers,
}

impl InputEvent {
	pub fn pointer() -> PointerInputEventBuilder {
		PointerInputEventBuilder { position: UnknownPosition }
	}

	pub fn key(event: &KeyEvent) -> InputEventBuilder {
		let action = match (event.state, event.repeat) {
			(ElementState::Pressed, false) => KeyAction::Press,
			(ElementState::Pressed, true) => KeyAction::Repeat,
			(ElementState::Released, _) => KeyAction::Release,
		};
		InputEventBuilder::new(InputEventKind::Key {
			key: event.logical_key.clone(),
			key_without_modifiers: event.key_without_modifiers.clone(),
			physical_key: event.physical_key,
			location: event.location,
			text: event.text_with_all_modifiers.clone(),
			action,
		})
	}

	/// A key that was already held when the window gained focus, which isn't a press.
	pub fn held_key(event: &KeyEvent) -> InputEventBuilder {
		InputEventBuilder::new(InputEventKind::HeldKey {
			key: event.logical_key.clone(),
			physical_key: event.physical_key,
		})
	}

	/// Text being composed with an input method, as Chinese, Japanese, and Korean are typed.
	pub fn ime(event: &Ime) -> InputEventBuilder {
		InputEventBuilder::new(InputEventKind::Ime(event.clone()))
	}

	pub fn window_focused(focused: bool) -> InputEventBuilder {
		InputEventBuilder::new(InputEventKind::WindowFocused(focused))
	}

	pub fn modifiers_changed(modifiers: ModifiersState) -> Self {
		InputEventBuilder::new(InputEventKind::ModifiersChanged).modifiers(modifiers).build()
	}

	/// Something from another application being dragged over the window.
	pub fn drag(position: PhysicalPosition<f64>, has_files: bool) -> InputEventBuilder {
		InputEventBuilder::new(InputEventKind::Drag(DragAction::Over { position, has_files }))
	}

	/// The end of a drag, by being dropped or by leaving the window.
	pub fn drag_ended() -> InputEventBuilder {
		InputEventBuilder::new(InputEventKind::Drag(DragAction::End))
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MouseButton {
	Left,
	Right,
	Middle,
	Unknown,
}

impl From<winit::event::MouseButton> for MouseButton {
	fn from(button: winit::event::MouseButton) -> Self {
		match button {
			winit::event::MouseButton::Left => Self::Left,
			winit::event::MouseButton::Right => Self::Right,
			winit::event::MouseButton::Middle => Self::Middle,
			_ => Self::Unknown,
		}
	}
}

impl From<winit::event::ButtonSource> for MouseButton {
	fn from(button: winit::event::ButtonSource) -> Self {
		button.mouse_button().map_or(Self::Unknown, Self::from)
	}
}

#[must_use]
#[derive(Clone, Debug)]
pub struct PointerInputEventBuilder<P = UnknownPosition> {
	position: P,
}

impl PointerInputEventBuilder<UnknownPosition> {
	pub fn position(self, position: PhysicalPosition<f64>) -> PointerInputEventBuilder<PhysicalPosition<f64>> {
		PointerInputEventBuilder { position }
	}
}

impl PointerInputEventBuilder<PhysicalPosition<f64>> {
	pub fn moved(self) -> InputEventBuilder {
		self.finish(PointerAction::Move)
	}

	pub fn entered(self) -> InputEventBuilder {
		self.finish(PointerAction::Enter)
	}
}

impl<P: PointerPosition> PointerInputEventBuilder<P> {
	pub fn exited(self) -> InputEventBuilder {
		self.finish(PointerAction::Exit)
	}

	pub fn pressed(self, button: impl Into<MouseButton>, count: u32) -> InputEventBuilder {
		self.finish(PointerAction::Press { button: button.into(), count })
	}

	pub fn released(self, button: impl Into<MouseButton>, count: u32) -> InputEventBuilder {
		self.finish(PointerAction::Release { button: button.into(), count })
	}

	pub fn scrolled_lines(self, x: f64, y: f64) -> InputEventBuilder {
		self.finish(PointerAction::ScrollLines { x, y })
	}

	pub fn scrolled_pixels(self, x: f64, y: f64, coasting: bool) -> InputEventBuilder {
		self.finish(PointerAction::ScrollPixels { x, y, coasting })
	}

	/// A scroll or pinch that went to the canvas.
	pub fn scrolled_canvas(self) -> InputEventBuilder {
		self.finish(PointerAction::ScrollCanvas)
	}

	pub fn zoomed(self, delta: f64) -> InputEventBuilder {
		self.finish(PointerAction::Zoom(delta))
	}

	fn finish(self, action: PointerAction) -> InputEventBuilder {
		InputEventBuilder::new(InputEventKind::Pointer {
			position: self.position.position(),
			action,
			pen: None,
		})
	}
}

#[must_use]
#[derive(Clone, Debug)]
pub struct InputEventBuilder {
	kind: InputEventKind,
	modifiers: Modifiers,
}

impl InputEventBuilder {
	fn new(kind: InputEventKind) -> Self {
		Self {
			kind,
			modifiers: Modifiers::default(),
		}
	}

	/// Sets how the pen that made a pointer event is held.
	pub fn pen(mut self, state: Option<Pen>) -> Self {
		if let InputEventKind::Pointer { pen, .. } = &mut self.kind {
			*pen = state;
		}
		self
	}

	pub fn shift(mut self, on: bool) -> Self {
		self.modifiers.shift = on;
		self
	}

	pub fn control(mut self, on: bool) -> Self {
		self.modifiers.control = on;
		self
	}

	pub fn alt(mut self, on: bool) -> Self {
		self.modifiers.alt = on;
		self
	}

	pub fn alt_graph(mut self, on: bool) -> Self {
		self.modifiers.alt_graph = on;
		self
	}

	pub fn meta(mut self, on: bool) -> Self {
		self.modifiers.meta = on;
		self
	}

	pub fn caps_lock(mut self, on: bool) -> Self {
		self.modifiers.caps_lock = on;
		self
	}

	pub fn num_lock(mut self, on: bool) -> Self {
		self.modifiers.num_lock = on;
		self
	}

	pub fn modifiers(mut self, modifiers: ModifiersState) -> Self {
		self.modifiers.shift = modifiers.shift_key();
		self.modifiers.control = modifiers.control_key();
		self.modifiers.alt = modifiers.alt_key();
		self.modifiers.meta = modifiers.meta_key();
		self
	}

	pub fn build(self) -> InputEvent {
		InputEvent {
			kind: self.kind,
			modifiers: self.modifiers,
		}
	}
}

#[expect(private_bounds)]
pub trait PointerPosition: OptionalPosition {}
impl PointerPosition for UnknownPosition {}
impl PointerPosition for PhysicalPosition<f64> {}

#[derive(Clone, Copy, Debug)]
pub struct UnknownPosition;

trait OptionalPosition {
	fn position(self) -> Option<PhysicalPosition<f64>>;
}
impl OptionalPosition for UnknownPosition {
	fn position(self) -> Option<PhysicalPosition<f64>> {
		None
	}
}
impl OptionalPosition for PhysicalPosition<f64> {
	fn position(self) -> Option<PhysicalPosition<f64>> {
		Some(self)
	}
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum InputEventKind {
	Pointer {
		position: Option<PhysicalPosition<f64>>,
		action: PointerAction,
		pen: Option<Pen>,
	},
	Key {
		key: Key,
		key_without_modifiers: Key,
		physical_key: PhysicalKey,
		location: KeyLocation,
		text: Option<SmolStr>,
		action: KeyAction,
	},
	HeldKey {
		key: Key,
		physical_key: PhysicalKey,
	},
	Ime(Ime),
	WindowFocused(bool),
	ModifiersChanged,
	Drag(DragAction),
}

/// How a tablet's pen is held, as far as the tablet can tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pen {
	pub pressure: Option<f64>,
	pub tilt: Option<(f64, f64)>,
	pub twist: Option<f64>,
	pub tangential_pressure: Option<f64>,
	pub eraser: bool,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum PointerAction {
	Move,
	Enter,
	Exit,
	Press {
		button: MouseButton,
		count: u32,
	},
	Release {
		button: MouseButton,
		count: u32,
	},
	ScrollLines {
		x: f64,
		y: f64,
	},
	/// Coasting is the momentum of a scroll after the fingers lifted.
	ScrollPixels {
		x: f64,
		y: f64,
		coasting: bool,
	},
	Zoom(f64),
	/// The editor has been told of the scroll or pinch already, so this is only for what the UI hides during one.
	ScrollCanvas,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum DragAction {
	Over { position: PhysicalPosition<f64>, has_files: bool },
	End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum KeyAction {
	Press,
	Repeat,
	Release,
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Modifiers {
	pub shift: bool,
	pub control: bool,
	pub alt: bool,
	pub alt_graph: bool,
	pub meta: bool,
	pub caps_lock: bool,
	pub num_lock: bool,
}
