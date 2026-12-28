use super::IncrementDirection;
use crate::components::editor::{Cx, Unmount};
use crate::utility_functions::decimal::Digit;
use egui::{Id, Ui};
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum RangeSliderClickDragState {
	#[default]
	Ready,
	Deciding,
	Dragging,
	Aborted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DragPress {
	#[default]
	None,
	Waiting,
	Dragging,
}

#[derive(Clone, Default)]
pub(super) struct State {
	pub(super) text: String,
	pub(super) editing: bool,
	pub(super) focus_requested: bool,
	pub(super) edit_ended: bool,
	pub(super) watched_value: Option<f64>,
	pub(super) watched_unit: String,
	pub(super) drag_press: DragPress,
	pub(super) pressing_arrow: Option<IncrementDirection>,
	pub(super) repeat_at: f64,
	pub(super) changed_value: Option<f64>,
	pub(super) range_slider_value: f64,
	pub(super) range_slider_value_as_rendered: f64,
	pub(super) range_slider_click_drag_state: RangeSliderClickDragState,
	pub(super) slider_held: bool,
	pub(super) initial_value_before_dragging: Option<f64>,
	pub(super) initial_exact_before_dragging: Option<String>,
	pub(super) exact_drag_base: Option<(String, bool)>,
	pub(super) mark_drag_digit: Option<Digit>,
	pub(super) stepping_digit: Option<Digit>,
	pub(super) mark_drag_start_x: f32,
	pub(super) mark_drag_moved: bool,
	pub(super) mark_hovered: bool,
	pub(super) cumulative_drag_delta: f64,
	pub(super) transaction_in_progress: bool,
	pub(super) leaves_transaction_open: bool,
	pub(super) ignored_first_movement: bool,
}

impl Unmount for State {
	fn unmount(self, _: &Ui, cx: &mut Cx, _: Id) {
		if self.transaction_in_progress && !self.leaves_transaction_open {
			cx.send(EditorCommand::EndTransaction {});
		}
	}
}
