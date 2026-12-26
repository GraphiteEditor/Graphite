use crate::components::editor::{self, Cx, TooltipExt, keep_state, take_state};
use crate::components::layout::place;
use crate::components::widgets::inputs::ruler_input::Direction;
use crate::components::widgets::inputs::scrollbar_input;
use crate::stores::tooltip::TooltipContent;
use crate::utility_functions::first_press;
use egui::{Event, Id, Rect, Sense, Ui, Vec2};
use graphite_editor::messages::portfolio::document::rulers::RulerPart;
use graphite_wasm_wrapper::EditorCommand;

pub(super) fn ruler_cursor_position(ui: &Ui, id: Id, viewport: Rect, graph_open: bool) -> Option<Vec2> {
	let id = id.with("ruler-cursor-position");
	let mut cursor = take_state::<Vec2>(ui, id);
	let last_move = ui.input(|input| {
		input.events.iter().rev().find_map(|event| match event {
			// Where a captured pointer is released decides whether the marks stay
			Event::PointerMoved(position) | Event::PointerButton { pos: position, pressed: false, .. } => Some(Some(*position)),
			Event::PointerGone => Some(None),
			_ => None,
		})
	});
	if let Some(position) = last_move {
		let pressed_at = first_press::origin(ui.ctx());
		cursor = position
			.filter(|position| {
				editor::last_frame(ui.ctx(), |last| match pressed_at {
					// A press on the canvas captures the pointer wherever it goes, unless text is being edited there
					Some(pressed_at) if last.text_tool_input.is_none() && last.targets_canvas(pressed_at) => true,
					Some(pressed_at) if last.ruler_at(pressed_at).is_some() => false,
					_ => last.targets_canvas(*position),
				})
			})
			.map(|position| position - viewport.min);
	}
	let cursor = cursor.filter(|_| !graph_open);
	if let Some(cursor) = cursor {
		keep_state(ui, id, cursor);
	}
	cursor
}

pub(super) fn show_ruler_corner(ui: &Ui, cx: &mut Cx, id: Id, corner: Rect) {
	let id = id.with("ruler-corner");
	let response = ui.interact(corner, id, Sense::hover());
	let pressed_at = first_press::origin(ui.ctx());
	let pointer = ui.input(|input| input.pointer.latest_pos());
	let hovered = response.contains_pointer() && pointer.is_some_and(|pointer| editor::covers(corner, pointer)) && pressed_at.is_none_or(|pressed_at| editor::covers(corner, pressed_at));
	if hovered != take_state::<bool>(ui, id).unwrap_or(false) {
		cx.send(EditorCommand::HoverRulerCorner { hovered });
	}
	keep_state(ui, id, hovered);
	editor::frame(ui.ctx(), |frame| frame.rulers.push((corner, RulerPart::Corner)));
	response.on_hover_tooltip(|| {
		TooltipContent::new(
			"Ruler Origin Offset",
			"Drag from here to offset the zero coordinate of the rulers from the document's origin. To reset it, perform the shortcut shown.",
			&cx.stores.tooltip.click_shortcut,
		)
	});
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

pub(super) fn send_viewport_bounds(ui: &Ui, cx: &mut Cx, id: Id, viewport: Rect, inset: Vec2) {
	let id = id.with("viewport-bounds");
	let scale = ui.ctx().pixels_per_point();
	let bounds = (viewport, inset, scale);
	// Forgotten while no document is shown, so the first one opened after that gets the message its zoom to fit waits for
	let previous: Option<(Rect, Vec2, f32)> = take_state(ui, id);
	keep_state(ui, id, bounds);
	if previous == Some(bounds) {
		return;
	}
	cx.send(EditorCommand::UpdateViewport {
		x: f64::from(viewport.min.x),
		y: f64::from(viewport.min.y),
		width: f64::from(viewport.width()),
		height: f64::from(viewport.height()),
		scale: f64::from(scale),
		inset_x: f64::from(inset.x),
		inset_y: f64::from(inset.y),
	});
}
