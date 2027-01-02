use crate::Cursor;
use crate::components::editor::{self, Editor};
use crate::utility_functions::rasterization::rasterize_svg;
use egui::{Context, CursorIcon as EguiCursor, Id, Vec2, vec2};
use graphite_editor::messages::frontend::cursors::CursorAppearance;
use graphite_editor::messages::frontend::utility_types::MouseCursorIcon;
use std::sync::Arc;
use winit::cursor::CursorIcon;

/// A cursor for the interface, or in place of a platform's, drawn from the inside of an SVG with a view box of its size, which is 1 pixel to the unit without display scaling.
struct Drawing {
	name: &'static str,
	markup: &'static str,
	size: f32,
	hotspot: Vec2,
	fallback: CursorIcon,
}

const GRAB: Drawing = Drawing {
	name: "grab",
	markup: r#"<path fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" d="M9,20C9,18.6,7.4,17.9,6.5,16.2C5.8,14.8,4.8,13.7,3.6,12.6C2.7,11.7,3.5,10.4,4.7,10.7C6.2,11.1,7.1,12.1,7.8,13C8.3,13.6,8.7,13.2,8.5,12.3L7.2,6.6C6.9,5.1,9,4.6,9.4,6.1L10,11H11V4.6C11,3.2,13,3.2,13,4.6V10.6H14L14.3,5.2C14.4,3.9,16.1,4,16.1,5.4L15.9,11H16.9L17.7,7.7C18.1,6.4,19.7,6.8,19.5,8.2C19.1,10.6,18.7,12.4,18.3,14.6C17.9,17,16,18,16,20z" /><path fill="white" d="M9,20C9,18.6,7.4,17.9,6.5,16.2C5.8,14.8,4.8,13.7,3.6,12.6C2.7,11.7,3.5,10.4,4.7,10.7C6.2,11.1,7.1,12.1,7.8,13C8.3,13.6,8.7,13.2,8.5,12.3L7.2,6.6C6.9,5.1,9,4.6,9.4,6.1L10,11H11V4.6C11,3.2,13,3.2,13,4.6V10.6H14L14.3,5.2C14.4,3.9,16.1,4,16.1,5.4L15.9,11H16.9L17.7,7.7C18.1,6.4,19.7,6.8,19.5,8.2C19.1,10.6,18.7,12.4,18.3,14.6C17.9,17,16,18,16,20z" />"#,
	size: 24.,
	hotspot: vec2(12., 14.),
	fallback: CursorIcon::Grab,
};

const GRABBING: Drawing = Drawing {
	name: "grabbing",
	markup: r#"<path fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" d="M9,20C9,18.6,7.4,17.9,6.5,16.2C5.8,14.8,4.6,13.8,4.6,12.7C4.6,12,5.5,11.4,6.6,11C6.8,12,7.3,12.9,7.9,13.5C8.4,14,9.1,13.4,8.6,12.8C7.9,11.9,7.6,10.7,7.6,9.5C7.6,8.5,8.1,8,9,8C9.7,8,10,8.4,10,9.1V11H11V8.3C11,7.5,11.4,7.1,12.1,7.1C12.8,7.1,13.1,7.6,13.1,8.3L13,10.6H14L14.1,8.9C14.15,8.2,14.5,7.85,15.2,7.9C16,7.96,16.2,8.5,16.14,9.3L16,11.2L17,11.25L17.14,10.1C17.3,8.8,19.12,9.15,19,10.8C18.9,12.1,18.5,13.4,18.3,14.6C17.9,17,16,18,16,20z" /><path fill="white" d="M9,20C9,18.6,7.4,17.9,6.5,16.2C5.8,14.8,4.6,13.8,4.6,12.7C4.6,12,5.5,11.4,6.6,11C6.8,12,7.3,12.9,7.9,13.5C8.4,14,9.1,13.4,8.6,12.8C7.9,11.9,7.6,10.7,7.6,9.5C7.6,8.5,8.1,8,9,8C9.7,8,10,8.4,10,9.1V11H11V8.3C11,7.5,11.4,7.1,12.1,7.1C12.8,7.1,13.1,7.6,13.1,8.3L13,10.6H14L14.1,8.9C14.15,8.2,14.5,7.85,15.2,7.9C16,7.96,16.2,8.5,16.14,9.3L16,11.2L17,11.25L17.14,10.1C17.3,8.8,19.12,9.15,19,10.8C18.9,12.1,18.5,13.4,18.3,14.6C17.9,17,16,18,16,20z" />"#,
	size: 24.,
	hotspot: vec2(12., 14.),
	fallback: CursorIcon::Grabbing,
};

const ZOOM_IN: Drawing = Drawing {
	name: "zoom-in",
	markup: r#"<path fill="none" stroke="white" stroke-width="3.25" stroke-linecap="round" d="M12.2,12.2L16.4,16.4" /><path fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" d="M8,3a5,5,0,1,0,0,10a5,5,0,1,0,0-10z" /><path fill="none" stroke="black" stroke-width="2" stroke-linecap="round" d="M11.75,11.75L16.4,16.4" /><path fill="white" d="M8,3a5,5,0,1,0,0,10a5,5,0,1,0,0-10z" /><path fill="none" stroke="black" stroke-width="2" d="M5,8H11M8,5V11" />"#,
	size: 20.,
	hotspot: vec2(8., 8.),
	fallback: CursorIcon::ZoomIn,
};

const ZOOM_OUT: Drawing = Drawing {
	name: "zoom-out",
	markup: r#"<path fill="none" stroke="white" stroke-width="3.25" stroke-linecap="round" d="M12.2,12.2L16.4,16.4" /><path fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" d="M8,3a5,5,0,1,0,0,10a5,5,0,1,0,0-10z" /><path fill="none" stroke="black" stroke-width="2" stroke-linecap="round" d="M11.75,11.75L16.4,16.4" /><path fill="white" d="M8,3a5,5,0,1,0,0,10a5,5,0,1,0,0-10z" /><path fill="none" stroke="black" stroke-width="2" d="M5,8H11" />"#,
	size: 20.,
	hotspot: vec2(8., 8.),
	fallback: CursorIcon::ZoomOut,
};

/// Matches the one in `Layers.svelte`.
const CLIP: Drawing = Drawing {
	name: "clip",
	markup: r#"<path fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" d="M3,14H11V17H3zM14,3V5H9C8.4,5,8,5.4,8,6V8H11L7,12L3,8H6V6C6,4.3,7.3,3,9,3z" /><path fill="white" d="M3,14H11V17H3zM14,3V5H9C8.4,5,8,5.4,8,6V8H11L7,12L3,8H6V6C6,4.3,7.3,3,9,3z" />"#,
	size: 20.,
	hotspot: vec2(7., 12.),
	fallback: CursorIcon::Alias,
};

/// An eyedropper crossed out in red, shown away from the canvas while it's the only place to sample a color from. Matches the one in `ColorPicker.svelte`.
const EYEDROPPER_ELSEWHERE: Drawing = Drawing {
	name: "eyedropper-elsewhere",
	markup: r#"<g transform="translate(1 1)"><path d="M19.78,7.76l2.49-2.49c0.96-0.96,0.98-2.52,0.04-3.5l0,0c-0.97-1.01-2.58-1.03-3.57-0.04l-2.49,2.49l-1.06-1.06c-0.39-0.39-1.02-0.39-1.41,0l-1.46,1.46l7.07,7.07l1.46-1.46c0.39-0.39,0.39-1.02,0-1.41L19.78,7.76zM15.63,9.93L5.9,19.65c-0.12,0.08-0.59,0.15-0.9,0.2c-0.32,0.05-0.68,0.1-1.05,0.2c0.09-0.38,0.15-0.73,0.2-1.05c0.05-0.31,0.12-0.78,0.18-0.88l9.74-9.74l-0.99-0.99c0,0-8.88,8.88-9.74,9.74c-0.86,0.86-0.24,2.89-1.66,4.31l0.88,0.88c1.41-1.41,3.45-0.8,4.31-1.66s9.74-9.74,9.74-9.74L15.63,9.93zM15.63 9.93L14.07 8.38L4.33 18.12L3.95 20.05L5.9 19.65Z" fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" /><path d="M15.63 9.93L14.07 8.38L4.33 18.12L3.95 20.05L5.9 19.65Z" fill="red" /><path d="M19.78,7.76l2.49-2.49c0.96-0.96,0.98-2.52,0.04-3.5l0,0c-0.97-1.01-2.58-1.03-3.57-0.04l-2.49,2.49l-1.06-1.06c-0.39-0.39-1.02-0.39-1.41,0l-1.46,1.46l7.07,7.07l1.46-1.46c0.39-0.39,0.39-1.02,0-1.41L19.78,7.76zM15.63,9.93L5.9,19.65c-0.12,0.08-0.59,0.15-0.9,0.2c-0.32,0.05-0.68,0.1-1.05,0.2c0.09-0.38,0.15-0.73,0.2-1.05c0.05-0.31,0.12-0.78,0.18-0.88l9.74-9.74l-0.99-0.99c0,0-8.88,8.88-9.74,9.74c-0.86,0.86-0.24,2.89-1.66,4.31l0.88,0.88c1.41-1.41,3.45-0.8,4.31-1.66s9.74-9.74,9.74-9.74L15.63,9.93z" fill="white" /><path d="M4.00 8.80L15.20 20.00" stroke="red" stroke-width="2.4" fill="none" /></g>"#,
	size: 28.,
	hotspot: vec2(3., 23.),
	fallback: CursorIcon::NotAllowed,
};

pub(crate) fn cursor_for(ctx: &Context, egui_cursor: EguiCursor, editor: &Editor) -> Cursor {
	let dragged_from_canvas = editor::dragged_from_canvas(ctx);
	let pointer = ctx.pointer_hover_pos();

	if editor.stores.color_picker.eyedropper_starting_or_active(ctx.input(|input| input.time)) {
		if !pointer.is_some_and(|pointer| editor::frame(ctx, |frame| frame.targets_canvas(pointer))) {
			return drawn(ctx, &EYEDROPPER_ELSEWHERE);
		}
		if editor.stores.document.eyedropper.as_ref().is_some_and(|sampling| sampling.image.is_some()) {
			return Cursor::None;
		}

		return match &editor.stores.document.canvas_cursor {
			cursor @ MouseCursorIcon::Eyedropper { .. } => drawn_by_editor(ctx, cursor),
			_ => drawn_by_editor(ctx, &MouseCursorIcon::Eyedropper { samples: Vec::new() }),
		};
	}

	let (over_canvas, dragged_off_canvas) = editor::frame(ctx, |frame| {
		let over_canvas = pointer.is_some_and(|pointer| frame.shows_canvas_cursor(pointer, dragged_from_canvas));
		(over_canvas, over_canvas && pointer.is_some_and(|pointer| !frame.targets_canvas(pointer)))
	});
	// What a drag off the canvas passes over isn't what it would act on, so the cursor of that doesn't show
	if (egui_cursor == EguiCursor::Default || dragged_off_canvas) && !editor.stores.document.graph_view_overlay_open && over_canvas {
		return canvas_cursor(ctx, editor);
	}
	match egui_cursor {
		EguiCursor::PointingHand => CursorIcon::Pointer,
		EguiCursor::Text => CursorIcon::Text,
		EguiCursor::ResizeHorizontal | EguiCursor::ResizeColumn => CursorIcon::EwResize,
		EguiCursor::ResizeVertical | EguiCursor::ResizeRow => CursorIcon::NsResize,
		EguiCursor::Grab => return drawn_on_windows(ctx, &GRAB),
		EguiCursor::Grabbing => return drawn_on_windows(ctx, &GRABBING),
		EguiCursor::NotAllowed => CursorIcon::NotAllowed,
		// Set by only the Layers panel, where a click would clip a layer
		EguiCursor::Alias => return drawn(ctx, &CLIP),
		_ => CursorIcon::Default,
	}
	.into()
}

fn canvas_cursor(ctx: &Context, editor: &Editor) -> Cursor {
	if editor.stores.document.open_hand_cursor {
		return drawn_on_windows(ctx, &GRAB);
	}
	match &editor.stores.document.canvas_cursor {
		MouseCursorIcon::None => Cursor::None,
		MouseCursorIcon::ZoomIn => drawn_on_windows(ctx, &ZOOM_IN),
		MouseCursorIcon::ZoomOut => drawn_on_windows(ctx, &ZOOM_OUT),
		MouseCursorIcon::Grabbing => drawn_on_windows(ctx, &GRABBING),
		icon => drawn_by_editor(ctx, icon),
	}
}

/// Windows lacks these cursors, so its plain or four-way arrow would show instead.
fn drawn_on_windows(ctx: &Context, drawing: &Drawing) -> Cursor {
	if cfg!(target_os = "windows") { drawn(ctx, drawing) } else { drawing.fallback.into() }
}

/// Rasterizes the drawing once for each scale the interface is shown at.
fn drawn(ctx: &Context, drawing: &Drawing) -> Cursor {
	let scale = ctx.pixels_per_point();

	ctx.data_mut(|data| {
		data.get_temp_mut_or_insert_with(Id::unique(("cursor", drawing.name, scale.to_bits())), || {
			let Drawing { markup, size, hotspot, fallback, .. } = *drawing;
			let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">{markup}</svg>"#);
			rasterized(&svg, size, hotspot, scale).unwrap_or(fallback.into())
		})
		.clone()
	})
}

/// Rasterizes only the latest cursor, since there's no end to the angles and paints that they show.
fn drawn_by_editor(ctx: &Context, icon: &MouseCursorIcon) -> Cursor {
	let scale = ctx.pixels_per_point();
	let latest_id = Id::unique("canvas_cursor");
	let latest = ctx.data(|data| data.get_temp::<Arc<(MouseCursorIcon, f32, Cursor)>>(latest_id));
	if let Some((_, _, cursor)) = latest.as_deref().filter(|(latest_icon, latest_scale, _)| latest_icon == icon && *latest_scale == scale) {
		return cursor.clone();
	}

	let CursorAppearance { drawing, platform_cursor } = icon.appearance();
	let custom = drawing.and_then(|drawing| {
		let hotspot = vec2(drawing.hotspot.0 as f32, drawing.hotspot.1 as f32);
		let svg = drawing.svg_mac.filter(|_| cfg!(target_os = "macos")).unwrap_or(drawing.svg);
		rasterized(&svg, drawing.size as f32, hotspot, scale)
	});
	let cursor = custom.unwrap_or_else(|| platform_cursor.parse::<CursorIcon>().unwrap_or_default().into());

	ctx.data_mut(|data| data.insert_temp(latest_id, Arc::new((icon.clone(), scale, cursor.clone()))));
	cursor
}

fn rasterized(svg: &str, size: f32, hotspot: Vec2, scale: f32) -> Option<Cursor> {
	let pixels = (size * scale).round() as u16;

	Some(Cursor::Custom {
		rgba: rasterize_svg(svg, pixels.into(), pixels.into())?,
		width: pixels,
		height: pixels,
		hotspot_x: (hotspot.x * scale).round() as u16,
		hotspot_y: (hotspot.y * scale).round() as u16,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::document::EyedropperSampling;
	use egui::{Event, Modifiers, PointerButton, Rect, pos2, vec2};
	use graphene_std::Color;
	use graphite_editor::messages::frontend::utility_types::EyedropperPreviewImage;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::GradientSample;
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
		assert_eq!(pass(vec![middle(true), Event::PointerMoved(over_the_top_ruler)]), drawn_on_windows(&ctx, &GRABBING));
		assert_eq!(pass(vec![middle(false), Event::PointerMoved(over_the_top_ruler)]), CursorIcon::Default.into(), "released");
	}

	#[test]
	fn dragging_a_panels_edge_to_widen_the_canvas_keeps_the_resize_cursor() {
		let ctx = Context::default();
		let mut editor = Editor::default();
		editor.stores.document.canvas_cursor = MouseCursorIcon::Crosshair;
		let pass = |events: Vec<Event>, canvas_width: f32| {
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = ctx.run_ui(input, |ui| {
				editor::frame(ui.ctx(), |frame| frame.viewport = Some(Rect::from_min_size(pos2(0., 0.), vec2(canvas_width, 600.))));
			});
			output.textures_delta.clear();
			cursor_for(&ctx, EguiCursor::ResizeHorizontal, &editor)
		};
		let edge = pos2(802., 300.);
		let press = Event::PointerButton {
			pos: edge,
			button: PointerButton::Primary,
			pressed: true,
			modifiers: Modifiers::NONE,
		};
		assert_eq!(pass(vec![Event::PointerMoved(edge)], 800.), CursorIcon::EwResize.into());
		assert_eq!(pass(vec![press], 800.), CursorIcon::EwResize.into());
		assert_eq!(pass(vec![Event::PointerMoved(pos2(850., 300.))], 848.), CursorIcon::EwResize.into());
	}

	#[test]
	fn sampling_for_the_color_picker_shows_the_color_over_the_canvas_until_the_magnifier_does() {
		let ctx = Context::default();
		let mut editor = Editor::default();
		editor.stores.color_picker.eyedropper_active = true;
		let cursor_at = |position, editor: &Editor| {
			let input = egui::RawInput {
				events: vec![Event::PointerMoved(position)],
				..Default::default()
			};
			let mut output = ctx.run_ui(input, |ui| {
				editor::frame(ui.ctx(), |frame| frame.viewport = Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))));
			});
			output.textures_delta.clear();
			cursor_for(&ctx, EguiCursor::PointingHand, editor)
		};
		let (over_canvas, beside_canvas) = (pos2(100., 100.), pos2(900., 100.));
		let crossed_out = drawn(&ctx, &EYEDROPPER_ELSEWHERE);

		assert_eq!(cursor_at(beside_canvas, &editor), crossed_out);
		let empty = cursor_at(over_canvas, &editor);
		assert_eq!(empty, drawn_by_editor(&ctx, &MouseCursorIcon::Eyedropper { samples: Vec::new() }));

		let sampled = [Color::BLUE, Color::RED].map(|color| {
			editor.stores.document.canvas_cursor = MouseCursorIcon::Eyedropper {
				samples: vec![GradientSample::new(0., color)],
			};
			assert_eq!(cursor_at(beside_canvas, &editor), crossed_out);
			cursor_at(over_canvas, &editor)
		});
		assert!(sampled.iter().all(|cursor| matches!(cursor, Cursor::Custom { .. }) && *cursor != empty && *cursor != crossed_out));
		assert_ne!(sampled[0], sampled[1]);

		editor.stores.document.eyedropper = Some(EyedropperSampling {
			image: Some(EyedropperPreviewImage::default()),
			mouse_position: (100., 100.),
			primary_color: String::new(),
			secondary_color: String::new(),
			color_choice: String::new(),
		});
		assert_eq!(cursor_at(over_canvas, &editor), Cursor::None);
		assert_eq!(cursor_at(beside_canvas, &editor), crossed_out);
	}

	#[test]
	fn every_drawing_is_valid() {
		let ctx = Context::default();
		for drawing in [GRAB, GRABBING, ZOOM_IN, ZOOM_OUT, CLIP, EYEDROPPER_ELSEWHERE] {
			assert!(matches!(drawn(&ctx, &drawing), Cursor::Custom { rgba, .. } if rgba.iter().any(|&value| value != 0)), "{}", drawing.name);
		}
	}

	#[test]
	fn the_canvas_shows_each_of_the_editors_drawings() {
		let ctx = Context::default();
		let samples = vec![GradientSample::new(0., Color::RED), GradientSample::new(1., Color::TRANSPARENT)];
		let icons = [
			MouseCursorIcon::SelectLayers,
			MouseCursorIcon::Move,
			MouseCursorIcon::Eyedropper { samples },
			MouseCursorIcon::Resize { degrees: 30 },
			MouseCursorIcon::Shear { degrees: 90 },
			MouseCursorIcon::Rotate { degrees: -45 },
		];
		let shown = icons.clone().map(|icon| drawn_by_editor(&ctx, &icon));
		for (index, (icon, cursor)) in icons.iter().zip(&shown).enumerate() {
			assert!(matches!(cursor, Cursor::Custom { rgba, .. } if rgba.iter().any(|&value| value != 0)), "{icon:?}");
			assert!(!shown[..index].contains(cursor), "{icon:?} looks like another");
		}

		assert_eq!(drawn_by_editor(&ctx, &MouseCursorIcon::Crosshair), CursorIcon::Crosshair.into());
		assert_eq!(drawn_by_editor(&ctx, &MouseCursorIcon::Text), CursorIcon::Text.into());
	}

	#[test]
	fn a_drag_that_would_pan_shows_an_open_hand_in_place_of_the_tools_cursor() {
		let ctx = Context::default();
		let mut editor = Editor::default();
		editor.stores.document.canvas_cursor = MouseCursorIcon::None;
		let over_canvas = |editor: &Editor| {
			let input = egui::RawInput {
				events: vec![Event::PointerMoved(pos2(100., 100.))],
				..Default::default()
			};
			let mut output = ctx.run_ui(input, |ui| {
				editor::frame(ui.ctx(), |frame| frame.viewport = Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))));
			});
			output.textures_delta.clear();
			cursor_for(&ctx, EguiCursor::Default, editor)
		};
		assert_eq!(over_canvas(&editor), Cursor::None);
		editor.stores.document.open_hand_cursor = true;
		assert_eq!(over_canvas(&editor), drawn_on_windows(&ctx, &GRAB));
	}

	#[test]
	fn only_windows_is_given_drawings_of_the_hands() {
		let ctx = Context::default();
		let [open, clenched] = [EguiCursor::Grab, EguiCursor::Grabbing].map(|cursor| cursor_for(&ctx, cursor, &Editor::default()));
		assert_eq!([&open, &clenched].map(|cursor| matches!(cursor, Cursor::Custom { .. })), [cfg!(target_os = "windows"); 2]);
		assert_ne!(open, clenched);
	}
}
