use super::style::DocumentStyle;
use crate::components::editor::{self, Cx};
use crate::components::widgets::inputs::field_input;
use crate::stores::document::EditableTextbox;
use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::text::LayoutJob;
use egui::text_edit::TextEditState;
use egui::{Color32, EventFilter, FontData, FontFamily, FontId, Frame, Id, Rect, TextBuffer, TextEdit, TextFormat, Ui, UiBuilder, Vec2, vec2};
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone, Default)]
struct TextInputState {
	generation: Option<u64>,
	text: String,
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

	let viewport = ui.max_rect();
	let [a, b, c, d, e, f] = textbox.transform;
	let scale = (a * d - b * c).abs().sqrt() as f32;
	let angle = b.atan2(a) as f32;
	let origin = viewport.min + vec2(e as f32, f as f32);
	let rotated = angle.abs() > 1e-3;

	let family = text_tool_font(ui, textbox);
	let font_id = FontId::new((textbox.font_size as f32 * scale).max(1.), family);
	let line_height = (textbox.line_height_ratio * textbox.font_size) as f32 * scale;
	let color = Color32::from_hex(&textbox.color).unwrap_or(Color32::BLACK);
	let max_width = textbox.max_width.map(|width| width as f32 * scale);
	let max_height = textbox.max_height.map(|height| (height as f32 * scale / line_height).floor() * line_height);
	let justify = textbox.align == "justify";
	let align = if justify { &textbox.align_last } else { &textbox.align };
	let align = match align.as_str() {
		"center" => egui::Align::Center,
		"right" | "end" => egui::Align::Max,
		_ => egui::Align::Min,
	};

	let mut layouter = move |ui: &Ui, text: &dyn TextBuffer, _wrap_width: f32| {
		let mut job = LayoutJob::single_section(
			text.as_str().to_string(),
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

	let natural = {
		let probe = layouter(ui, &state.text, f32::INFINITY);
		vec2(max_width.unwrap_or(probe.size().x), max_height.unwrap_or_else(|| probe.size().y.max(line_height)))
	};
	let area = Rect::from_min_size(origin, natural);

	let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(id).max_rect(area));
	edit_ui.set_clip_rect(Rect::from_x_y_ranges(viewport.x_range(), area.y_range()).intersect(viewport));
	let visuals = edit_ui.visuals_mut();
	visuals.text_cursor.stroke = egui::Stroke::new(style.text_caret_width, color);
	visuals.selection.bg_fill = style.text_selection;
	if rotated {
		edit_ui.set_opacity(0.);
	}

	if ui.memory(|memory| memory.has_focus(edit_id)) {
		field_input::consume_tab(ui);
	}
	let output = TextEdit::multiline(&mut state.text)
		.id(edit_id)
		.frame(Frame::NONE)
		.desired_width(natural.x)
		.desired_rows(1)
		.min_size(natural)
		.align(egui::Align2([align, egui::Align::Min]))
		.layouter(&mut layouter)
		.event_filter(EventFilter {
			horizontal_arrows: true,
			vertical_arrows: true,
			tab: true,
			escape: false,
		})
		.show(&mut edit_ui);
	field_input::report_selection(ui.ctx(), output.cursor_range, &state.text);

	if rotated {
		let (sin, cos) = angle.sin_cos();
		let turned = |offset: Vec2| origin + vec2(offset.x * cos - offset.y * sin, offset.x * sin + offset.y * cos);
		let start = output.galley_pos - origin - vec2(output.galley.rect.left(), 0.);
		ui.painter().add(egui::epaint::TextShape::new(turned(start), output.galley.clone(), color).with_angle(angle));
		if let Some(range) = output.cursor_range {
			let caret = output.galley.pos_from_cursor(range.primary);
			ui.painter().line_segment(
				[turned(start + caret.left_top().to_vec2()), turned(start + caret.left_bottom().to_vec2())],
				egui::Stroke::new(style.text_caret_width, color),
			);
		}
	}

	if output.response.changed() {
		cx.send(EditorCommand::UpdateBounds { new_text: state.text.clone() });
	}
	if cx.stores.document.editable_textbox.as_mut().is_some_and(|textbox| std::mem::take(&mut textbox.commit_requested)) {
		cx.send(EditorCommand::OnChangeText {
			new_text: state.text.clone(),
			is_left_or_right_click: false,
		});
	}

	editor::frame(ui.ctx(), |frame| frame.text_tool_input = Some((area, state.text.clone())));
	if ui.memory(|memory| memory.has_focus(edit_id)) {
		editor::frame(ui.ctx(), |frame| frame.text_field_focused = true);
	}
	ui.data_mut(|data| data.insert_temp(id, state));
}

fn text_tool_font(ui: &Ui, textbox: &EditableTextbox) -> FontFamily {
	let Some(name) = &textbox.font_family else {
		return FontFamily::Proportional;
	};
	let family = FontFamily::Name(name.as_str().into());
	if ui.ctx().fonts_mut(|fonts| fonts.definitions().families.contains_key(&family)) {
		return family;
	}
	ui.ctx().add_font(FontInsert::new(
		name,
		FontData::from_owned(textbox.font_data.clone()),
		vec![InsertFontFamily {
			family,
			priority: FontPriority::Highest,
		}],
	));
	ui.ctx().request_repaint();
	FontFamily::Proportional
}
