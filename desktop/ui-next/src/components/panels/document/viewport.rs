use crate::components::editor::{self, Cx, keep_state, take_state};
use crate::components::layout::place;
use crate::components::widgets::inputs::ruler_input::Direction;
use crate::components::widgets::inputs::scrollbar_input;
use egui::{Event, Id, Rect, Ui, Vec2};
use graphite_wasm_wrapper::EditorCommand;

pub(super) fn ruler_cursor_position(ui: &Ui, id: Id, viewport: Rect, graph_open: bool) -> Option<Vec2> {
	let id = id.with("ruler-cursor-position");
	let mut cursor = take_state::<Vec2>(ui, id);
	let last_move = ui.input(|input| {
		input.events.iter().rev().find_map(|event| match event {
			Event::PointerMoved(position) => Some(Some(*position)),
			Event::PointerGone => Some(None),
			_ => None,
		})
	});
	if let Some(position) = last_move {
		cursor = position
			.filter(|position| editor::last_frame(ui.ctx(), |last| last.targets_canvas(*position)))
			.map(|position| position - viewport.min);
	}
	let cursor = cursor.filter(|_| !graph_open);
	if let Some(cursor) = cursor {
		keep_state(ui, id, cursor);
	}
	cursor
}

pub(super) fn show_scrollbar(ui: &mut Ui, cx: &mut Cx, id: Id, rect: Rect, direction: Direction) {
	let horizontal = direction == Direction::Horizontal;
	let along = |(x, y): (f64, f64)| if horizontal { x } else { y };
	let across = |delta: f64| if horizontal { (delta, 0.) } else { (0., delta) };
	let scrollbars = cx.stores.document.scrollbars;

	let id = id.with(("scrollbar", direction));
	let scrollbar = scrollbar_input::ScrollbarInput::new(id, direction, along(scrollbars.size), along(scrollbars.position));
	let events = place(ui, rect, |ui| scrollbar.show(ui)).events;
	if events.thumb_drag_start {
		cx.send(EditorCommand::PanCanvasAbortPrepare { x_not_y_axis: horizontal });
	}
	if events.track_shift != 0. {
		let (delta_x, delta_y) = across(events.track_shift);
		cx.send(EditorCommand::PanCanvasByFraction { delta_x, delta_y });
	}
	if let Some(new_value) = events.thumb_position {
		let position = &mut cx.stores.document.scrollbars.position;
		if horizontal {
			position.0 = new_value;
		} else {
			position.1 = new_value;
		}
		let (delta_x, delta_y) = across(-(new_value - along(scrollbars.position)) * along(scrollbars.multiplier));
		cx.send(EditorCommand::PanCanvas { delta_x, delta_y });
	}
	if events.thumb_drag_abort {
		cx.send(EditorCommand::PanCanvasAbort { x_not_y_axis: horizontal });
	}
}

pub(super) fn send_viewport_bounds(ui: &Ui, cx: &mut Cx, id: Id, viewport: Rect) {
	let id = id.with("viewport-bounds");
	let scale = ui.ctx().pixels_per_point();
	let bounds = (viewport, scale);
	let previous: Option<(Rect, f32)> = ui.data(|data| data.get_temp(id));
	if previous == Some(bounds) {
		return;
	}
	ui.data_mut(|data| data.insert_temp(id, bounds));
	cx.send(EditorCommand::UpdateViewport {
		x: f64::from(viewport.min.x),
		y: f64::from(viewport.min.y),
		width: f64::from(viewport.width()),
		height: f64::from(viewport.height()),
		scale: f64::from(scale),
	});
}
