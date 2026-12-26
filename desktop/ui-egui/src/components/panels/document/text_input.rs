use super::style::DocumentStyle;
use super::text_outlines::{glyph_outlines, rasterize_outlines};
use crate::components::editor::{self, Cx, TextToolInput};
use crate::components::widgets::inputs::field_input;
use crate::stores::document::EditableTextbox;
use egui::epaint::text::{FontInsert, FontPriority, FontTweak, InsertFontFamily};
use egui::text::{CCursorRange, LayoutJob};
use egui::text_edit::TextEditState;
use egui::{
	Color32, CursorIcon, EventFilter, FontData, FontFamily, FontId, Frame, Galley, Id, Mesh, Pos2, Rect, Sense, Shape, Stroke, TextBuffer, TextEdit, TextFormat, TextureHandle, TextureOptions, Ui,
	UiBuilder, Vec2, pos2, vec2,
};
use graphite_wasm_wrapper::EditorCommand;
use kurbo::{Affine, Point};
use std::sync::Arc;

const LAYOUT_PIXELS_PER_EM: f64 = 128.;
const LAYOUT_MIN_LINE_PIXELS: f64 = 8.;

#[derive(Clone, Default)]
struct TextInputState {
	generation: Option<u64>,
	text: String,
	selecting: bool,
	selection: Option<CCursorRange>,
	caret_shown_at: f64,
	drawn: Option<DrawnText>,
}

#[derive(Clone)]
struct DrawnText {
	galley: Arc<Galley>,
	to_pixels: Affine,
	height: f32,
	viewport: kurbo::Rect,
	image: Option<(Rect, TextureHandle)>,
}

pub(super) fn show_text_input(ui: &mut Ui, cx: &mut Cx, id: Id, style: &DocumentStyle) {
	let id = id.with("text-tool-input");
	let edit_id = id.with("edit");
	let Some(textbox) = &cx.stores.document.editable_textbox else {
		editor::frame(ui.ctx(), |frame| frame.text_tool_input = None);
		ui.data_mut(|data| {
			data.remove::<TextInputState>(id);
			data.remove::<TextEditState>(edit_id);
		});
		return;
	};

	let mut state: TextInputState = ui.data(|data| data.get_temp(id)).unwrap_or_default();
	if state.generation != Some(textbox.generation) {
		state.generation = Some(textbox.generation);
		state.text = textbox.text.clone();
		ui.memory_mut(|memory| memory.request_focus(edit_id));
		field_input::select_all_text(ui, edit_id, &state.text);
	}

	// The text is laid out at the same size however large it's drawn, and transformed from there
	let viewport = ui.max_rect();
	let layout_size = layout_pixels_per_em(textbox.line_height_ratio) / f64::from(ui.ctx().pixels_per_point());
	let layout_scale = layout_size / textbox.font_size.max(f64::EPSILON);
	let viewport_origin = Affine::translate((f64::from(viewport.min.x), f64::from(viewport.min.y)));
	let to_screen = viewport_origin * Affine::new(textbox.transform) * Affine::scale(1. / layout_scale);
	let drawable = to_screen.is_finite() && to_screen.determinant().is_normal();

	let family = text_tool_font(ui, textbox);
	let font_id = FontId::new(layout_size as f32, family.clone());
	let line_height = ((textbox.line_height_ratio * layout_size) as f32).max(1e-3);
	let color = Color32::from_hex(&textbox.color).unwrap_or(Color32::BLACK);
	let max_width = textbox.max_width.map(|width| (width * layout_scale) as f32);
	let max_height = textbox.max_height.map(|height| ((height * layout_scale) as f32 / line_height).floor() * line_height);
	let justify = textbox.align == "justify";
	let align = if justify { &textbox.align_last } else { &textbox.align };
	let align = match align.as_str() {
		"center" => egui::Align::Center,
		"right" | "end" => egui::Align::Max,
		_ => egui::Align::Min,
	};

	let layout = |ui: &Ui, text: &str| -> Arc<Galley> {
		let mut job = LayoutJob::single_section(
			text.to_string(),
			TextFormat {
				font_id: font_id.clone(),
				color,
				line_height: Some(line_height),
				..Default::default()
			},
		);
		job.wrap.max_width = max_width.unwrap_or(f32::INFINITY);
		job.halign = align;
		job.justify = justify;
		job.keep_trailing_whitespace = true;
		ui.fonts_mut(|fonts| fonts.layout_job(job))
	};
	let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _wrap_width: f32| layout(ui, text.as_str());
	let natural_size = |galley: &Galley| vec2(max_width.unwrap_or(galley.size().x), max_height.unwrap_or_else(|| galley.size().y.max(line_height)));

	if ui.memory(|memory| memory.has_focus(edit_id)) {
		field_input::consume_tab(ui);
	}

	// Nothing of this widget is within its clip, so it only handles the keyboard, while the pointer and the drawing follow the transform below
	let size = natural_size(&layout(ui, &state.text));
	let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(id).max_rect(Rect::from_min_size(viewport.min, size)));
	edit_ui.set_clip_rect(Rect::NOTHING);
	let output = TextEdit::multiline(&mut state.text)
		.id(edit_id)
		.frame(Frame::NONE)
		.desired_width(size.x)
		.desired_rows(1)
		.min_size(size)
		.align(egui::Align2([align, egui::Align::Min]))
		.layouter(&mut layouter)
		.event_filter(EventFilter {
			horizontal_arrows: true,
			vertical_arrows: true,
			tab: true,
			escape: false,
		})
		.show(&mut edit_ui);
	let changed = output.response.changed();
	let mut edit_state = output.state;

	// The X coordinate of a galley's origin is the line its rows are aligned to
	let galley = layout(ui, &state.text);
	let size = natural_size(&galley);
	let aligned_to = vec2(size.x * align.to_factor(), 0.);
	let input = TextToolInput {
		from_screen: to_screen.inverse(),
		size,
		text: state.text.clone(),
	};

	let mut interacted = false;
	if drawable {
		interacted = select_with_pointer(
			ui,
			id,
			edit_id,
			&input,
			screen_bounds(to_screen, size).intersect(viewport),
			&galley,
			aligned_to,
			&mut state,
			&mut edit_state,
		);
	}

	let selection = edit_state.cursor.range(&galley).filter(|_| ui.memory(|memory| memory.has_focus(edit_id)));
	field_input::report_selection(ui.ctx(), selection, &state.text);
	if changed || interacted || selection != state.selection {
		state.selection = selection;
		state.caret_shown_at = ui.input(|input| input.time);
	}

	if drawable {
		let painter = ui.painter().with_clip_rect(viewport);
		let area = Rect::from_min_size(Pos2::ZERO, size);

		if let Some(selection) = selection.filter(|selection| !selection.is_empty()) {
			let rects = selection_rects(&galley, &selection).into_iter().map(|rect| rect.translate(aligned_to));
			let rects = rects.map(|rect| Rect::from_x_y_ranges(rect.x_range(), rect.y_range().intersection(area.y_range())));
			painter.add(Shape::mesh(transformed_rects(rects.filter(Rect::is_positive), to_screen, style.text_selection)));
		}

		if let Some((rect, texture)) = drawn_text(ui, &mut state, &galley, &family, to_screen * Affine::translate((f64::from(aligned_to.x), 0.)), size.y, viewport) {
			painter.image(texture.id(), rect, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
		}

		if let Some(selection) = selection {
			let caret = galley.pos_from_cursor(selection.primary).translate(aligned_to);
			if area.y_range().contains(caret.center().y) && caret_blinks_on(ui, state.caret_shown_at) {
				let ends = [caret.left_top(), caret.left_bottom()].map(|end| transform_point(to_screen, end));
				painter.line_segment(ends, Stroke::new(style.text_caret_width, color));
			}
		}
	}

	if changed {
		cx.send(EditorCommand::UpdateBounds { new_text: state.text.clone() });
	}
	if cx.stores.document.editable_textbox.as_mut().is_some_and(|textbox| std::mem::take(&mut textbox.commit_requested)) {
		cx.send(EditorCommand::OnChangeText {
			new_text: state.text.clone(),
			is_left_or_right_click: false,
		});
	}

	editor::frame(ui.ctx(), |frame| frame.text_tool_input = Some(input));
	if ui.memory(|memory| memory.has_focus(edit_id)) {
		editor::frame(ui.ctx(), |frame| frame.text_field_focused = true);
	}
	ui.data_mut(|data| data.insert_temp(id, state));
}

/// How large to lay out text, which bounds the size of its glyphs in the font atlas.
/// Its lines are whole numbers of pixels tall since egui rounds the height of each, which would add up to a visible drift.
fn layout_pixels_per_em(line_height_ratio: f64) -> f64 {
	let line_height = (line_height_ratio * LAYOUT_PIXELS_PER_EM).round();
	if line_height >= LAYOUT_MIN_LINE_PIXELS {
		line_height / line_height_ratio
	} else {
		LAYOUT_PIXELS_PER_EM
	}
}

fn transform_point(transform: Affine, position: Pos2) -> Pos2 {
	let point = transform * Point::new(f64::from(position.x), f64::from(position.y));
	pos2(point.x as f32, point.y as f32)
}

fn screen_bounds(to_screen: Affine, size: Vec2) -> Rect {
	let bounds = to_screen.transform_rect_bbox(kurbo::Rect::new(0., 0., f64::from(size.x), f64::from(size.y)));
	Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32))
}

/// Places the caret and selects text where the pointer is once mapped back through the text's transform. Returns whether it did either.
#[allow(clippy::too_many_arguments)]
fn select_with_pointer(ui: &Ui, id: Id, edit_id: Id, input: &TextToolInput, bounds: Rect, galley: &Galley, aligned_to: Vec2, state: &mut TextInputState, edit_state: &mut TextEditState) -> bool {
	let response = ui.interact(bounds, id.with("pointer"), Sense::CLICK | Sense::DRAG);
	let (pressed, press_origin, pointer) = ui.input(|input| (input.pointer.any_pressed(), input.pointer.press_origin(), input.pointer.interact_pos()));

	// The bounds of a rotated box cover more than the box
	if pressed {
		state.selecting = response.hovered() && press_origin.or(pointer).is_some_and(|position| input.contains(position));
	}
	let selecting = state.selecting && response.is_pointer_button_down_on();
	if selecting || (response.hovered() && pointer.is_some_and(|position| input.contains(position))) {
		ui.ctx().set_cursor_icon(CursorIcon::Text);
	}

	let Some(position) = response.interact_pointer_pos().filter(|_| state.selecting) else {
		return false;
	};
	let cursor = galley.cursor_from_pos(input.position_within(position).to_vec2() - aligned_to);
	let dragged = ui.ctx().is_being_dragged(response.id);
	let interacted = edit_state.cursor.pointer_interaction(ui, &response, cursor, galley, dragged) || response.clicked();
	if interacted {
		ui.memory_mut(|memory| memory.request_focus(edit_id));
		edit_state.clone().store(ui.ctx(), edit_id);
	}
	interacted
}

/// The selected part of each row, in the space of the galley.
fn selection_rects(galley: &Galley, selection: &CCursorRange) -> Vec<Rect> {
	let [first, last] = selection.sorted_cursors().map(|cursor| galley.layout_from_cursor(cursor));

	let row_rect = |index: usize| {
		let row = galley.rows.get(index)?;
		let left = if index == first.row { row.x_offset(first.column) } else { 0. };

		// A selected line break shows as half a line's height past the end of its row
		let line_break = if row.ends_with_newline { row.height() / 2. } else { 0. };
		let right = if index == last.row { row.x_offset(last.column) } else { row.size.x + line_break };

		Some(Rect::from_min_max(pos2(left, 0.), pos2(right, row.height())).translate(row.pos.to_vec2()))
	};
	(first.row..=last.row).filter_map(row_rect).collect()
}

fn transformed_rects(rects: impl Iterator<Item = Rect>, transform: Affine, color: Color32) -> Mesh {
	let mut mesh = Mesh::default();
	for rect in rects {
		let first = mesh.vertices.len() as u32;
		for corner in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()] {
			mesh.colored_vertex(transform_point(transform, corner), color);
		}
		mesh.add_triangle(first, first + 1, first + 2);
		mesh.add_triangle(first, first + 2, first + 3);
	}
	mesh
}

/// The image of the text and where it goes, which is drawn again only when something about it changes.
fn drawn_text(ui: &Ui, state: &mut TextInputState, galley: &Arc<Galley>, family: &FontFamily, to_screen: Affine, height: f32, viewport: Rect) -> Option<(Rect, TextureHandle)> {
	let pixels_per_point = ui.ctx().pixels_per_point();
	let to_pixels = Affine::scale(f64::from(pixels_per_point)) * to_screen;
	let [left, top, right, bottom] = [viewport.min.x, viewport.min.y, viewport.max.x, viewport.max.y].map(|edge| f64::from(edge * pixels_per_point));
	let viewport = kurbo::Rect::new(left, top, right, bottom).expand();

	if let Some(drawn) = &state.drawn
		&& (drawn.to_pixels, drawn.height, drawn.viewport) == (to_pixels, height, viewport)
		&& drawn.galley == *galley
	{
		return drawn.image.clone();
	}

	let font = ui.ctx().fonts_mut(|fonts| {
		let definitions = fonts.definitions();
		let name = definitions.families.get(family)?.first()?;
		definitions.font_data.get(name).cloned()
	});
	let format = &galley.job.sections.first()?.format;
	let outlines = font.map(|font| glyph_outlines(&font, format.font_id.size, galley)).unwrap_or_default();
	let image = rasterize_outlines(&outlines, to_pixels, f64::from(height), viewport, format.color).map(|(covered, image)| {
		let [left, top, right, bottom] = [covered.x0, covered.y0, covered.x1, covered.y1].map(|edge| edge as f32 / pixels_per_point);
		let rect = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
		(rect, ui.ctx().load_texture("text-tool-input", image, TextureOptions::NEAREST))
	});

	state.drawn = Some(DrawnText {
		galley: galley.clone(),
		to_pixels,
		height,
		viewport,
		image: image.clone(),
	});
	image
}

fn caret_blinks_on(ui: &Ui, shown_at: f64) -> bool {
	let caret = &ui.visuals().text_cursor;
	if !caret.blink {
		return true;
	}

	let cycle = caret.on_duration + caret.off_duration;
	let time = ((ui.input(|input| input.time) - shown_at) % f64::from(cycle)) as f32;
	let on = time < caret.on_duration;
	ui.ctx().request_repaint_after_secs(if on { caret.on_duration - time } else { cycle - time });
	on
}

fn text_tool_font(ui: &Ui, textbox: &EditableTextbox) -> FontFamily {
	let Some(name) = &textbox.font_family else {
		return FontFamily::Proportional;
	};
	let family = FontFamily::Name(name.as_str().into());
	if ui.ctx().fonts_mut(|fonts| fonts.definitions().families.contains_key(&family)) {
		return family;
	}

	// Its glyphs are drawn from their outlines, so the atlas doesn't need a copy of each for every subpixel offset
	let tweak = FontTweak {
		subpixel_binning: Some(false),
		..Default::default()
	};
	ui.ctx().add_font(FontInsert::new(
		name,
		FontData::from_owned(textbox.font_data.clone()).tweak(tweak),
		vec![InsertFontFamily {
			family,
			priority: FontPriority::Highest,
		}],
	));
	ui.ctx().request_repaint();
	FontFamily::Proportional
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use crate::theme;
	use egui::class::Classes;
	use egui::widget_style::WidgetState;
	use egui::{Context, Event, Modifiers, PointerButton};
	use graphite_editor::messages::prelude::Message;

	const VIEWPORT: Rect = Rect::from_min_max(pos2(40., 30.), pos2(840., 630.));

	struct Editing {
		ctx: Context,
		stores: Stores,
		commands: Vec<Message>,
	}

	impl Editing {
		fn new(text: &str, transform: [f64; 6]) -> Self {
			let ctx = Context::default();
			ctx.set_fonts(theme::font_definitions());
			theme::register(&ctx);
			ctx.options_mut(|options| options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses);

			let mut stores = Stores::default();
			stores.document.editable_textbox = Some(EditableTextbox {
				text: text.into(),
				line_height_ratio: 1.2,
				font_size: 20.,
				color: "#000000".into(),
				font_data: Vec::new(),
				font_family: None,
				transform,
				max_width: None,
				max_height: None,
				align: "left".into(),
				align_last: "left".into(),
				generation: 1,
				commit_requested: false,
			});

			let mut editing = Self { ctx, stores, commands: Vec::new() };
			editing.pass(Vec::new());
			editing.pass(Vec::new());
			editing
		}

		fn pass(&mut self, events: Vec<Event>) {
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = self.ctx.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut self.stores,
					commands: &mut self.commands,
				};
				let style: DocumentStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
				show_text_input(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), &mut cx, Id::unique("document"), &style);
			});
			output.textures_delta.clear();
		}

		fn button(&mut self, position: Pos2, pressed: bool) {
			self.pass(vec![Event::PointerButton {
				pos: position,
				button: PointerButton::Primary,
				pressed,
				modifiers: Modifiers::NONE,
			}]);
		}

		fn drag(&mut self, from: Pos2, to: Pos2) {
			self.pass(vec![Event::PointerMoved(from)]);
			self.button(from, true);
			self.pass(vec![Event::PointerMoved(to)]);
			self.button(to, false);
		}

		/// Where the primary and secondary ends of the selection are, counted in characters.
		fn selection(&self) -> Option<(usize, usize)> {
			let edit_id = Id::unique("document").with("text-tool-input").with("edit");
			let range = TextEdit::load_state(&self.ctx, edit_id)?.cursor.char_range()?;
			Some((range.primary.index.0, range.secondary.index.0))
		}

		fn width(&self) -> f32 {
			editor::frame(&self.ctx, |frame| {
				let input = frame.text_tool_input.as_ref().expect("the text is edited");
				screen_bounds(input.from_screen.inverse(), input.size).size().max_elem()
			})
		}
	}

	#[test]
	fn text_is_laid_out_with_lines_of_whole_pixels_at_a_bounded_size() {
		for ratio in [0.001, 0.06, 0.5, 1., 1.2, 1.37, 10.] {
			let size = layout_pixels_per_em(ratio);
			assert!((110.0..150.).contains(&size), "{size} for {ratio}");

			let line_height = size * ratio;
			assert!(line_height < LAYOUT_MIN_LINE_PIXELS || (line_height - line_height.round()).abs() < 1e-9, "{line_height} for {ratio}");
		}
	}

	#[test]
	fn dragging_along_flipped_or_rotated_text_selects_from_its_start_to_its_end() {
		let flipped = [-4., 0., 0., 4., 500., 100.];
		let mut editing = Editing::new("Lake", flipped);
		let start = VIEWPORT.min + vec2(499., 148.);
		editing.drag(start, start - vec2(editing.width() - 2., 0.));
		assert_eq!(editing.selection(), Some((4, 0)), "flipped");

		let turned_clockwise = [0., 4., -4., 0., 500., 100.];
		let mut editing = Editing::new("Lake", turned_clockwise);
		let start = VIEWPORT.min + vec2(452., 101.);
		editing.drag(start, start + vec2(0., editing.width() - 2.));
		assert_eq!(editing.selection(), Some((4, 0)), "turned clockwise");
	}

	#[test]
	fn a_press_beside_rotated_text_within_its_bounds_is_outside_the_box() {
		let diagonal = std::f64::consts::FRAC_1_SQRT_2 * 4.;
		let editing = Editing::new("Lake", [diagonal, diagonal, -diagonal, diagonal, 400., 100.]);
		editor::frame(&editing.ctx, |frame| {
			let input = frame.text_tool_input.as_ref().expect("the text is edited");
			let bounds = screen_bounds(input.from_screen.inverse(), input.size);
			assert!(input.contains(bounds.center()));
			assert!(!input.contains(bounds.left_top() + vec2(2., 2.)));
			assert!(!input.contains(bounds.right_top() + vec2(-2., 2.)));
		});
	}

	#[test]
	fn zooming_in_adds_nothing_to_the_font_atlas() {
		let atlas_size = |editing: &Editing| editing.ctx.fonts_mut(|fonts| fonts.font_image_size());
		let mut editing = Editing::new("Lake", [1., 0., 0., 1., 100., 100.]);
		let before = atlas_size(&editing);

		for zoom in [10., 1000., 1e5] {
			if let Some(textbox) = &mut editing.stores.document.editable_textbox {
				textbox.transform = [zoom, 0., 0., zoom, -zoom, -zoom];
			}
			editing.pass(Vec::new());
			assert_eq!(atlas_size(&editing), before, "zoomed to {zoom}");
		}
	}
}
