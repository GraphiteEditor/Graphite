use crate::messages::input_mapper::utility_types::keyboard::{Key, ModifierKeys};
use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
use crate::messages::prelude::*;

#[impl_message(Message, InputPreprocessor)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum InputPreprocessorMessage {
	DoubleClick {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
	},
	/// The `time` is when the key event happened, on the same clock as the pointer events' times, if known.
	KeyDown {
		key: Key,
		key_repeat: bool,
		modifier_keys: ModifierKeys,
		time: Option<f64>,
	},
	/// The `time` is when the key event happened, on the same clock as the pointer events' times, if known.
	KeyUp {
		key: Key,
		key_repeat: bool,
		modifier_keys: ModifierKeys,
		time: Option<f64>,
	},
	PointerDown {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
	},
	/// The `earlier` states are those the pointer passed through on the way there, oldest first, which were delivered together as one event.
	PointerMove {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
		earlier: Vec<EditorPointerState>,
	},
	/// A button pressed on the UI outside the canvas is being dragged from there, for its moves and release to be followed like those of a press in the canvas.
	/// Sent with no buttons, it's for a press that was lost, which isn't followed any longer.
	PointerHeld {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
	},
	PointerUp {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
	},
	PointerShake {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
	},
	CurrentTime {
		timestamp: u64,
	},
	WheelScroll {
		editor_mouse_state: EditorPointerState,
		modifier_keys: ModifierKeys,
	},
}
