use crate::Cursor;
use crate::components::editor::{self, Editor};
use crate::utility_functions::rasterization::rasterize_svg;
use egui::{Context, CursorIcon as EguiCursor, Id};
use graphite_editor::messages::frontend::utility_types::MouseCursorIcon;
use winit::cursor::CursorIcon;

const ROTATE_PATH: &str = "M10,15.8c-3.2,0-5.8-2.6-5.8-5.8S6.8,4.2,10,4.2c0.999,0,1.999,0.273,2.877,0.771L11.7,7h5.8l-2.9-5l-1.013,1.746C12.5,3.125,11.271,2.8,10,2.8C6,2.8,2.8,6,2.8,10S6,17.2,10,17.2s7.2-3.2,7.2-7.2h-1.4C15.8,13.2,13.2,15.8,10,15.8z";
const ROTATE_SIZE: f32 = 20.;
const ROTATE_HOTSPOT: f32 = 8.;

pub(crate) fn cursor_for(ctx: &Context, egui_cursor: EguiCursor, editor: &Editor) -> Cursor {
	let pressed_at = ctx.input(|input| input.pointer.press_origin());
	let over_canvas = ctx
		.pointer_hover_pos()
		.is_some_and(|pointer| editor::frame(ctx, |frame| frame.shows_canvas_cursor(pointer, pressed_at)));
	if egui_cursor == EguiCursor::Default && !editor.stores.document.graph_view_overlay_open && over_canvas {
		let icon = match editor.stores.document.canvas_cursor {
			MouseCursorIcon::None => return Cursor::None,
			MouseCursorIcon::Rotate => return rotate(ctx),
			MouseCursorIcon::Default => CursorIcon::Default,
			MouseCursorIcon::ZoomIn => CursorIcon::ZoomIn,
			MouseCursorIcon::ZoomOut => CursorIcon::ZoomOut,
			MouseCursorIcon::Grabbing => CursorIcon::Grabbing,
			MouseCursorIcon::Crosshair => CursorIcon::Crosshair,
			MouseCursorIcon::Text => CursorIcon::Text,
			MouseCursorIcon::Move => CursorIcon::Move,
			MouseCursorIcon::NSResize => CursorIcon::NsResize,
			MouseCursorIcon::EWResize => CursorIcon::EwResize,
			MouseCursorIcon::NESWResize => CursorIcon::NeswResize,
			MouseCursorIcon::NWSEResize => CursorIcon::NwseResize,
		};
		return icon.into();
	}
	match egui_cursor {
		EguiCursor::PointingHand => CursorIcon::Pointer,
		EguiCursor::Text => CursorIcon::Text,
		EguiCursor::ResizeHorizontal | EguiCursor::ResizeColumn => CursorIcon::EwResize,
		EguiCursor::ResizeVertical | EguiCursor::ResizeRow => CursorIcon::NsResize,
		EguiCursor::Grab => CursorIcon::Grab,
		EguiCursor::Grabbing => CursorIcon::Grabbing,
		EguiCursor::NotAllowed => CursorIcon::NotAllowed,
		EguiCursor::Alias => CursorIcon::Alias,
		_ => CursorIcon::Default,
	}
	.into()
}

fn rotate(ctx: &Context) -> Cursor {
	let scale = ctx.pixels_per_point();
	let size = (ROTATE_SIZE * scale).round() as u16;
	let hotspot = (ROTATE_HOTSPOT * scale).round() as u16;
	ctx.data_mut(|data| {
		data.get_temp_mut_or_insert_with(Id::unique(("rotate-cursor", size, hotspot)), || {
			let svg = format!(
				r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {ROTATE_SIZE} {ROTATE_SIZE}"><path fill="none" stroke="black" stroke-width="2" d="{ROTATE_PATH}" /><path fill="white" d="{ROTATE_PATH}" /></svg>"#
			);
			match rasterize_svg(&svg, size.into(), size.into()) {
				Some(rgba) => Cursor::Custom {
					rgba,
					width: size,
					height: size,
					hotspot_x: hotspot,
					hotspot_y: hotspot,
				},
				None => CursorIcon::Alias.into(),
			}
		})
		.clone()
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Event, Modifiers, PointerButton, Rect, pos2, vec2};
	use graphite_editor::messages::portfolio::document::rulers::RulerPart;

	#[test]
	fn a_press_with_any_button_dragged_from_the_canvas_over_a_ruler_keeps_the_canvas_cursor() {
		let ctx = Context::default();
		let mut editor = Editor::default();
		editor.stores.document.canvas_cursor = MouseCursorIcon::Grabbing;
		let pass = |events: Vec<Event>| {
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = ctx.run_ui(input, |ui| {
				editor::frame(ui.ctx(), |frame| {
					frame.viewport = Some(Rect::from_min_size(pos2(17., 17.), vec2(800., 600.)));
					frame.rulers.push((Rect::from_min_size(pos2(17., 0.), vec2(800., 17.)), RulerPart::Top));
				});
			});
			output.textures_delta.clear();
			cursor_for(&ctx, EguiCursor::Default, &editor)
		};
		let over_the_top_ruler = pos2(100., 8.);
		assert_eq!(pass(vec![Event::PointerMoved(over_the_top_ruler)]), CursorIcon::Default.into(), "hovered");
		let middle = |pressed| Event::PointerButton {
			pos: pos2(100., 100.),
			button: PointerButton::Middle,
			pressed,
			modifiers: Modifiers::NONE,
		};
		assert_eq!(pass(vec![middle(true), Event::PointerMoved(over_the_top_ruler)]), CursorIcon::Grabbing.into());
		assert_eq!(pass(vec![middle(false), Event::PointerMoved(over_the_top_ruler)]), CursorIcon::Default.into(), "released");
	}
}
