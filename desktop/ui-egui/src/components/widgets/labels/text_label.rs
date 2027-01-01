use crate::components::editor::TooltipExt;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::inputs::checkbox_input;
use crate::components::widgets::widget_span;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::text::{LayoutJob, TextWrapping};
use egui::text_selection::LabelSelectionState;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align, Align2, Atom, Color32, FontId, Galley, Id, Margin, Pos2, Rect, Response, Role, Sense, Stroke, Ui, UiBuilder, Widget, WidgetInfo, WidgetText, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel as Props;
use std::sync::Arc;

pub(crate) const MONOSPACE_FONT: FontId = FontId::monospace(12.);
pub(crate) const LINE_HEIGHT: f32 = 18.;
pub(crate) const MULTILINE_MARGIN: f32 = 4.;

const DISABLED: &str = "disabled";
const BOLD: &str = "bold";
const ITALIC: &str = "italic";
const MONOSPACE: &str = "monospace";
const MULTILINE: &str = "multiline";

#[derive(Clone, Debug)]
pub(crate) struct TextLabelStyle {
	pub text: TextVisuals,
	pub line_height: f32,
	pub margin: Margin,
	pub selection: Color32,
}

impl WidgetStyle for TextLabelStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> TextLabelStyle {
	let has = |class: &str| args.classes.has_class(class);
	TextLabelStyle {
		text: TextVisuals {
			font_id: font(has),
			color: text_color(has),
		},
		line_height: LINE_HEIGHT,
		margin: if has(MULTILINE) { Margin::symmetric(0, MULTILINE_MARGIN as i8) } else { Margin::ZERO },
		selection: COLOR_4_DIMGRAY,
	}
}

fn font(has: impl Fn(&str) -> bool) -> FontId {
	if has(MONOSPACE) { MONOSPACE_FONT } else { FontId::new(FONT_SIZE, family(has(BOLD), has(ITALIC))) }
}

fn text_color(has: impl Fn(&str) -> bool) -> Color32 {
	if has(DISABLED) { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE }
}

fn classes(label: &Props) -> Classes {
	Classes::default()
		.with_class_if(DISABLED, label.disabled)
		.with_class_if(BOLD, label.bold)
		.with_class_if(ITALIC, label.italic)
		.with_class_if(MONOSPACE, label.monospace)
		.with_class_if(MULTILINE, label.multiline)
}

fn label_style(ui: &Ui, label: &Props) -> TextLabelStyle {
	theme::style(ui, &classes(label), WidgetState::Noninteractive)
}

pub(crate) fn font_id(label: &Props) -> FontId {
	let classes = classes(label);
	font(|class| classes.has_class(class))
}

pub(crate) fn color(label: &Props) -> Color32 {
	let classes = classes(label);
	text_color(|class| classes.has_class(class))
}

pub(crate) fn display_text(label: &Props) -> String {
	if label.enquote { format!("\"{}\"", label.value) } else { label.value.clone() }
}

pub(crate) fn job(text: String, font: FontId, color: Color32) -> LayoutJob {
	line_job(text, font, color, LINE_HEIGHT)
}

fn line_job(text: String, font: FontId, color: Color32, line_height: f32) -> LayoutJob {
	let mut job = LayoutJob::simple_singleline(text, font, color);
	job.sections[0].format.line_height = Some(line_height);
	job
}

fn layout(ui: &Ui, label: &Props, style: &TextLabelStyle, width: f32) -> Arc<Galley> {
	let mut job = line_job(display_text(label), style.text.font_id.clone(), style.text.color, style.line_height);
	if label.multiline {
		job.wrap = TextWrapping::wrap_at_width(width);
		job.break_on_newline = true;
	} else {
		job.wrap = TextWrapping::truncate_at_width(width);
	}
	if label.center_align {
		job.halign = Align::Center;
	}
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
}

pub(crate) fn flex(ui: &Ui, label: &Props) -> FlexItem {
	let style = label_style(ui, label);
	let natural = layout(ui, label, &style, f32::INFINITY).size().x;
	let mut item = FlexItem::hug(natural);
	if label.center_align {
		item.grow = 1.;
	}
	if label.table_align {
		item.percent = Some(30.);
	}
	let mut item = item.with_sizing(&label.sizing);
	if label.min_width_characters > 0 {
		let character = ui.ctx().fonts_mut(|fonts| fonts.glyph_width(&style.text.font_id, '0'));
		item.min = label.min_width_characters as f32 * character;
	}
	item
}

pub(crate) fn height(ui: &Ui, label: &Props, width: f32, widget_height: f32) -> f32 {
	if label.multiline {
		let style = label_style(ui, label);
		layout(ui, label, &style, width).size().y + style.margin.sum().y
	} else {
		widget_height
	}
}

pub(crate) struct TextLabel<'a> {
	id: Id,
	props: &'a Props,
	ellipsis: bool,
	selectable: bool,
}

impl<'a> TextLabel<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		let selectable = props.selectable;
		Self {
			id,
			props,
			ellipsis: false,
			selectable,
		}
	}

	pub(crate) fn ellipsis(self, ellipsis: bool) -> Self {
		Self { ellipsis, ..self }
	}

	/// Lets its text be selected even where the label itself doesn't ask for it.
	pub(crate) fn also_selectable(self, selectable: bool) -> Self {
		Self {
			selectable: self.selectable || selectable,
			..self
		}
	}
}

impl Widget for TextLabel<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self {
			id,
			props: label,
			ellipsis,
			selectable,
		} = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let rect = widget_span::narrow_rect(rect, label.narrow && !label.multiline);
		let width = if label.multiline {
			rect.width()
		} else if ellipsis {
			rect.width().max(1.)
		} else {
			f32::INFINITY
		};
		let style = label_style(ui, label);
		let galley = layout(ui, label, &style, width);
		let size = galley.size();

		let top = if label.multiline { rect.min.y + style.margin.topf() } else { rect.center().y - size.y / 2. };
		let left = if label.center_align {
			rect.center().x.max(rect.min.x + size.x / 2.)
		} else if label.table_align {
			(rect.max.x - size.x).max(rect.min.x)
		} else {
			rect.min.x
		};

		let color = style.text.color;
		let response = ui.interact(rect, id, if selectable { Sense::click_and_drag() } else { Sense::hover() });
		if selectable {
			let mut clipped = ui.new_child(UiBuilder::new().max_rect(rect));
			clipped.shrink_clip_rect(rect);
			let selection = &mut clipped.visuals_mut().selection;
			selection.bg_fill = style.selection;
			selection.stroke.color = color;
			let galley = unquote(&clipped, label, &style, &galley, pos2(left, top)).unwrap_or(galley);
			LabelSelectionState::label_text_selection(&clipped, &response, pos2(left, top), galley, color, Stroke::NONE);
		} else {
			ui.painter().with_clip_rect(rect).galley(pos2(left, top), galley, color);
		}

		response.widget_info(|| WidgetInfo::labeled(Role::Label, !label.disabled, display_text(label)));
		let tooltip = || TooltipContent::new(&label.tooltip_label, &label.tooltip_description, &label.tooltip_shortcut);
		// The area that toggles the checkbox covers the label, which is then no longer hovered itself
		if let Some(checkbox_area) = checkbox_input::label_for_checkbox(ui, id, rect, label.for_checkbox) {
			checkbox_area.on_hover_tooltip(tooltip);
		}
		response.on_hover_tooltip(tooltip)
	}
}

fn unquote(ui: &Ui, label: &Props, style: &TextLabelStyle, quoted: &Galley, position: Pos2) -> Option<Arc<Galley>> {
	if !label.enquote || label.multiline || label.center_align {
		return None;
	}
	let glyphs = &quoted.rows.first()?.glyphs;
	let (font, color) = (style.text.font_id.clone(), style.text.color);
	let mut value = line_job(label.value.clone(), font.clone(), color, style.line_height);
	value.sections[0].leading_space = glyphs.first()?.advance_width;
	value.wrap = quoted.job.wrap.clone();
	let value = ui.ctx().fonts_mut(|fonts| fonts.layout_job(value));
	if value.elided != quoted.elided {
		return None;
	}
	let quote = ui.ctx().fonts_mut(|fonts| fonts.layout_job(line_job("\"".into(), font, color, style.line_height)));
	ui.painter().galley(position, quote.clone(), color);
	if let Some(closing) = glyphs.last().filter(|_| !quoted.elided) {
		ui.painter().galley(position + vec2(closing.pos.x, 0.), quote, color);
	}
	Some(value)
}

pub(crate) fn line_atom<'a>(text: &str, font: FontId, color: Color32) -> Atom<'a> {
	Atom::from(WidgetText::LayoutJob(Arc::new(job(text.to_string(), font, color))))
}

fn line(ui: &Ui, text: &str, color: Color32, max_width: Option<f32>) -> Arc<Galley> {
	let mut job = job(text.to_string(), FONT, color);
	if let Some(max_width) = max_width {
		job.wrap = TextWrapping::truncate_at_width(max_width);
	}
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
}

pub(crate) fn paint_line(ui: &Ui, position: Pos2, anchor: Align2, text: &str, color: Color32, max_width: Option<f32>) -> Rect {
	let galley = line(ui, text, color, max_width);
	let rect = anchor.anchor_size(position, galley.size());
	ui.painter().galley(rect.min, galley, color);
	rect
}

pub(crate) fn measure(ui: &Ui, text: &str) -> f32 {
	line(ui, text, Color32::WHITE, None).size().x
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn monospace_keeps_its_font_whatever_the_weight_and_slant() {
		assert_eq!(font(|class| [MONOSPACE, BOLD, ITALIC].contains(&class)), MONOSPACE_FONT);
		assert_eq!(font(|class| [BOLD, ITALIC].contains(&class)), FontId::new(FONT_SIZE, family(true, true)));
	}
}
