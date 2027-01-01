use crate::components::editor;
use crate::components::layout::floating_menu;
use egui::{Id, Rect, Response, Ui};
use graphite_wasm_wrapper::EditorCommand;

pub(crate) const DRAG_DISTANCE: f32 = 4.;

pub(crate) struct DragOutButton {
	pub id: Id,
	pub rect: Rect,
	pub start: EditorCommand,
}

pub(crate) fn offer(ui: &Ui, response: &Response, start: impl FnOnce() -> EditorCommand) -> bool {
	if response.hovered() {
		let button = DragOutButton {
			id: response.id,
			rect: response.interact_rect,
			start: start(),
		};
		editor::frame(ui.ctx(), |frame| frame.drag_out = Some(button));
	}
	if response.clicked() {
		response.surrender_focus();
	}
	let started = editor::last_frame(ui.ctx(), |last| last.dragged_out == Some(response.id));
	if started {
		floating_menu::cancel_click(ui.ctx());
	}
	started
}
