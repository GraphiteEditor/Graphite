use super::parts::{marker_size, paint_marker};
use super::style::HistoryRowStyle;
use super::text::{author_label, count, line, text_column, truthy, when};
use super::{ACTIONS, ANONYMOUS, DELTA, GUTTER_SLOT, HEAD, MARKER, RAIL_SLOT, Shared, TEXT, UNDONE, room, slot, space};
use crate::components::layout::atoms;
use crate::theme;
use crate::utility_functions::colors::color32_from_css;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, IdSalt, Pos2, Rect, Stroke, TextWrapMode, Ui, UiBuilder, vec2};
use graphite_editor::messages::portfolio::history::utility_types::{HistoryDeltaRow, HistoryProgressRow, HistoryRow};

pub(super) struct RowFrame {
	pub(super) rect: Rect,
	pub(super) gutter: Rect,
	pub(super) rail: Rect,
	pub(super) text: Rect,
	pub(super) actions: Rect,
}

fn row<'a>(style: &HistoryRowStyle, text_height: f32, actions_width: Option<f32>) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	container.push_right(Atom::custom(IdSalt::new(GUTTER_SLOT), style.gutter).atom_align(Align2::LEFT_CENTER));
	container.push_right(Atom::custom(IdSalt::new(RAIL_SLOT), vec2(style.rail, 0.)).atom_align(Align2::LEFT_CENTER));
	container.push_right(room(IdSalt::new(TEXT), move |room| vec2(room.x, text_height)).atom_shrink(true).atom_align(Align2::LEFT_CENTER));
	if let Some(width) = actions_width {
		container.push_right(Atom::custom(IdSalt::new(ACTIONS), vec2(width, style.icon_button.y)).atom_align(Align2::LEFT_CENTER));
	}
	container
}

pub(super) fn text_column_width(ui: &Ui, style: &HistoryRowStyle, width: f32, actions_width: Option<f32>) -> f32 {
	let sized = row(style, 0., actions_width).measure(ui, vec2(width, 0.));
	sized.iter().find(|atom| atom.id == Some(IdSalt::new(TEXT))).map_or(0., |atom| atom.size.x.max(0.))
}

pub(super) fn row_rect(ui: &Ui, style: &HistoryRowStyle, top_left: Pos2, width: f32, text_height: f32, actions_width: Option<f32>) -> Rect {
	Rect::from_min_size(top_left, vec2(width, atoms::natural_size(ui, row(style, text_height, actions_width)).y))
}

pub(super) fn paint_row(ui: &Ui, style: &HistoryRowStyle, rect: Rect, text_height: f32, actions_width: Option<f32>) -> RowFrame {
	let custom = row(style, text_height, actions_width).measure(ui, rect.size()).paint_at(ui, rect);
	if !style.shadow.is_empty() {
		ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(style.shadow.width, rect.height())), 0, style.shadow.color);
	}
	let slot = |name: &str| atoms::custom_rect(&custom, IdSalt::new(name)).unwrap_or(Rect::NOTHING);
	let text = slot(TEXT);
	RowFrame {
		rect,
		gutter: slot(GUTTER_SLOT),
		rail: slot(RAIL_SLOT),
		text: Rect::from_min_size(text.min, vec2(text.width().max(0.), text.height())),
		actions: slot(ACTIONS),
	}
}

pub(super) fn faded_ui(ui: &mut Ui, rect: Rect, opacity: f32) -> Ui {
	let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
	if opacity < 1. {
		child.multiply_opacity(opacity);
	}
	child
}

pub(super) fn paint_dot(ui: &Ui, style: &HistoryRowStyle, rail: Rect, color: Color32) {
	ui.painter().circle_filled(rail.center(), style.dot / 2., color);
}

fn paint_hollow_dot(ui: &Ui, style: &HistoryRowStyle, rail: Rect, color: Color32) {
	let radius = (style.dot - style.hollow_dot_border) / 2. + style.hollow_dot_border / 2.;
	ui.painter().circle_stroke(rail.center(), radius, Stroke::new(style.hollow_dot_border, color));
}

pub(super) fn show_progress_row(ui: &mut Ui, top_left: Pos2, width: f32, row: &HistoryProgressRow, head: bool, shared: &Shared) -> f32 {
	let collaborating = shared.history.collaborating;
	let classes = Classes::default().with_class_if(HEAD, head).with_class_if(ANONYMOUS, row.anonymous);
	let style: HistoryRowStyle = theme::style(ui, &classes, WidgetState::Inactive);
	let (text_style, meta) = (&style.layout.text_style, &style.meta);
	let width_of_text = text_column_width(ui, &style, width, None);

	let label = if !row.label.is_empty() {
		row.label.as_str()
	} else if row.open {
		"In Progress"
	} else {
		"Waiting to Enter History"
	};
	let mut text = text_column(&style);
	text.push_right(line(ui, &style, width_of_text, &[(label, text_style.font_id.clone(), text_style.color)]));

	let changes = count(row.ops, "change", "changes");
	if collaborating {
		let author = author_label(&row.author, row.mine);
		let status = if row.open { "in progress" } else { "not yet in history" };
		let rest = format!(" · {changes} · {status}");
		text.push_right(line(
			ui,
			&style,
			width_of_text,
			&[(&author, style.author.clone(), meta.color), (&rest, meta.font_id.clone(), meta.color)],
		));
	} else {
		text.push_right(line(ui, &style, width_of_text, &[(&changes, meta.font_id.clone(), meta.color)]));
	}
	if head {
		text.push_right(space(vec2(0., style.line_items_margin_top)));
		text.push_right(slot(IdSalt::new(MARKER), marker_size(ui, "Current")));
	}

	let text_height = atoms::natural_size(ui, text.clone()).y;
	let frame = paint_row(ui, &style, row_rect(ui, &style, top_left, width, text_height, None), text_height, None);
	if collaborating {
		paint_hollow_dot(ui, &style, frame.rail, color32_from_css(&row.color));
	}
	let lines = text.measure(ui, frame.text.size()).paint_at(ui, frame.text);
	if let Some(marker) = atoms::custom_rect(&lines, IdSalt::new(MARKER)) {
		paint_marker(ui, marker, "Current");
	}
	frame.rect.height()
}

pub(super) fn show_delta_row(ui: &mut Ui, top_left: Pos2, width: f32, row: &HistoryRow, delta: &HistoryDeltaRow, shared: &Shared) -> f32 {
	let collaborating = shared.history.collaborating;
	let show_author = collaborating || !delta.mine;
	let delta_when = when(delta.time, shared.now);
	let show_time = truthy(delta.time) && delta_when != when(row.time, shared.now);

	let mut meta = String::new();
	if show_author {
		meta.push_str(&delta.author);
	}
	if show_time {
		if show_author {
			meta.push_str(" · ");
		}
		meta.push_str(&delta_when);
	}

	let classes = Classes::default().with_class(DELTA).with_class_if(UNDONE, row.undone);
	let style: HistoryRowStyle = theme::style(ui, &classes, WidgetState::Inactive);
	let width_of_text = text_column_width(ui, &style, width, None);
	let text_style = &style.layout.text_style;
	let mut text = text_column(&style);
	text.push_right(line(ui, &style, width_of_text, &[(&delta.label, text_style.font_id.clone(), text_style.color)]));
	if !meta.is_empty() {
		text.push_right(line(ui, &style, width_of_text, &[(&meta, style.meta.font_id.clone(), style.meta.color)]));
	}

	let text_height = atoms::natural_size(ui, text.clone()).y;
	let frame = paint_row(ui, &style, row_rect(ui, &style, top_left, width, text_height, None), text_height, None);
	let faded = faded_ui(ui, frame.rect, style.opacity);
	text.measure(&faded, frame.text.size()).paint_at(&faded, frame.text);
	frame.rect.height()
}
