use crate::components::editor::TooltipExt;
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::components::widgets::widget_span;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, Frame, Id, IdSalt, Margin, Rect, Response, Role, Sense, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, WidgetText, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{RadioEntryData, RadioInput as Props};
use std::sync::Arc;

const ICON_MARGIN: f32 = 2.;
const LABEL_MARGIN: f32 = 8.;
const BUTTON_MARGIN_X: f32 = 1.;
const BUTTON_MARGIN_Y: f32 = 2.;
const PADDING_X: f32 = 1.;
const MIN_COLUMN_WIDTH: f32 = 24.;

const DISABLED: &str = "disabled";
const MIXED: &str = "mixed";
const ACTIVE: &str = "active";
const ICON: &str = "icon";
const LABEL: &str = "label";

#[derive(Clone, Debug)]
pub(crate) struct RadioInputStyle {
	pub frame: Frame,
	pub min_column_width: f32,
	pub button: Frame,
	pub content: AtomLayoutStyle,
}

impl WidgetStyle for RadioInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> RadioInputStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (background, text) = colors(has, args.state == WidgetState::Hovered);
	RadioInputStyle {
		frame: Frame::new().fill(COLOR_4_DIMGRAY).corner_radius(2).inner_margin(Margin::symmetric(PADDING_X as i8, 0)),
		min_column_width: MIN_COLUMN_WIDTH,
		button: Frame::new()
			.fill(background)
			.corner_radius(2)
			.outer_margin(Margin::symmetric(BUTTON_MARGIN_X as i8, BUTTON_MARGIN_Y as i8)),
		content: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: Vec2::ZERO,
			gap: ICON_MARGIN,
			frame: Frame::new().inner_margin(content_padding(has)),
			text_style: TextVisuals { font_id: FONT, color: text },
			image_tint: text,
		},
	}
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Color32, Color32) {
	let disabled = has(DISABLED);
	if has(ACTIVE) {
		(if disabled { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE }, COLOR_2_MILDBLACK)
	} else if disabled {
		(COLOR_4_DIMGRAY, COLOR_8_UPPERGRAY)
	} else if hovered {
		(COLOR_6_LOWERGRAY, COLOR_F_WHITE)
	} else if has(MIXED) {
		(COLOR_5_DULLGRAY, COLOR_E_NEARWHITE)
	} else {
		(COLOR_4_DIMGRAY, COLOR_E_NEARWHITE)
	}
}

fn content_padding(has: impl Fn(&str) -> bool) -> Margin {
	let (icon, label) = (ICON_MARGIN as i8, LABEL_MARGIN as i8);
	let (left, right) = match (has(ICON), has(LABEL)) {
		(true, true) => (icon, label),
		(true, false) => (icon, icon),
		(false, true) => (label, label),
		(false, false) => (0, 0),
	};
	Margin { left, right, ..Margin::ZERO }
}

fn entry_classes(entry: &RadioEntryData) -> Classes {
	Classes::default().with_class_if(ICON, entry.icon.is_some()).with_class_if(LABEL, !entry.label.is_empty())
}

fn content<'a>(ui: &Ui, entry: &RadioEntryData, style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Truncate);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	if let Some(icon) = &entry.icon {
		container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(icon))).atom_align(Align2::LEFT_CENTER));
	}
	if !entry.label.is_empty() {
		let job = text_label::job(entry.label.clone(), style.text_style.font_id.clone(), style.text_style.color);
		let size = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job.clone())).size();
		let label = Atom::from(WidgetText::LayoutJob(Arc::new(job))).atom_size(vec2(size.x.ceil(), size.y));
		container.push_right(label.atom_shrink(true).atom_align(Align2::LEFT_CENTER));
	}
	container
}

fn entry_content_width(ui: &Ui, entry: &RadioEntryData) -> f32 {
	let style = theme::style::<RadioInputStyle>(ui, &entry_classes(entry), WidgetState::Inactive);
	atoms::natural_size(ui, content(ui, entry, &style.content)).x
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let style = theme::style::<RadioInputStyle>(ui, &Classes::default(), WidgetState::Inactive);
	let (padding, margin) = (style.frame.inner_margin.sum().x, style.button.outer_margin.sum().x);
	let widest = props.entries.iter().map(|entry| entry_content_width(ui, entry)).fold(0., f32::max) + margin;
	let has_text = props.entries.iter().any(|entry| !entry.label.is_empty());
	let (column, min_column) = if has_text {
		(widest.max(style.min_column_width), style.min_column_width)
	} else {
		(widest, widest)
	};
	let count = props.entries.len() as f32;
	FlexItem {
		min: padding + count * min_column,
		..FlexItem::grow(padding + count * column)
	}
	.with_sizing(&props.sizing)
}

pub(crate) struct RadioInput<'a> {
	id: Id,
	props: &'a Props,
	selected_index: &'a mut Option<u32>,
}

impl<'a> RadioInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, selected_index: &'a mut Option<u32>) -> Self {
		Self { id, props, selected_index }
	}
}

impl Widget for RadioInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props, selected_index } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let pixels_per_point = ui.pixels_per_point();
		let rect = widget_span::narrow_rect(rect, props.narrow).round_to_pixels(pixels_per_point);

		let mixed = props.selected_index.is_none() && !props.disabled;
		let classes = Classes::default().with_class_if(DISABLED, props.disabled).with_class_if(MIXED, mixed);
		let style = theme::style::<RadioInputStyle>(ui, &classes, WidgetState::Inactive);
		ui.painter().add(style.frame.paint(rect - style.frame.inner_margin));

		let (padding, margin) = (style.frame.inner_margin, style.button.outer_margin);
		let column_width = (rect.width() - padding.sum().x) / props.entries.len().max(1) as f32;

		let mut group: Option<Response> = None;
		for (index, entry) in props.entries.iter().enumerate() {
			let left = rect.min.x + padding.leftf() + index as f32 * column_width + margin.leftf();
			let layout_box = Rect::from_min_max(pos2(left, rect.min.y + margin.topf()), pos2(left + column_width - margin.sum().x, rect.max.y - margin.bottomf()));
			let button = layout_box.round_to_pixels(pixels_per_point);

			let response = ui.interact(button, id.with(index), if props.disabled { Sense::hover() } else { Sense::click() });
			let active = props.selected_index == Some(index as u32);
			let hovered = response.hovered();

			let classes = classes.clone().with_class_if(ACTIVE, active).with_classes(entry_classes(entry));
			let state = if hovered { WidgetState::Hovered } else { WidgetState::Inactive };
			let style = theme::style::<RadioInputStyle>(ui, &classes, state);
			ui.painter().add(style.button.paint(button));

			let content = content(ui, entry, &style.content);
			let content_width = atoms::natural_size(ui, content.clone()).x.min(layout_box.width());
			let x = (layout_box.center().x - content_width / 2.).max(layout_box.min.x);
			let content_box = Rect::from_min_max(pos2(x, button.min.y), button.max);
			let custom = content.measure(ui, content_box.size()).paint_at(ui, content_box);
			if let Some(icon) = &entry.icon
				&& let Some(icon_rect) = atoms::custom_rect(&custom, IdSalt::new(ICON))
			{
				icon_label::paint(ui, icon, icon_rect, style.content.text_style.color, props.disabled);
			}

			let mut response = response.on_hover_tooltip(|| TooltipContent::new(&entry.tooltip_label, &entry.tooltip_description, &entry.tooltip_shortcut));

			if response.clicked() {
				*selected_index = Some(index as u32);
				response.mark_changed();
			}
			let label = if entry.label.is_empty() { &entry.tooltip_label } else { &entry.label };
			response.widget_info(|| WidgetInfo::selected(Role::RadioButton, !props.disabled, active, label));
			group = Some(match group {
				Some(group) => group | response,
				None => response,
			});
		}
		group.unwrap_or_else(|| ui.interact(rect, id, Sense::hover()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> (Color32, Color32) {
		colors(|class| classes.contains(&class), hovered)
	}

	fn padded(classes: &[&str]) -> (i8, i8) {
		let padding = content_padding(|class| classes.contains(&class));
		(padding.left, padding.right)
	}

	#[test]
	fn colors_follow_the_cascade() {
		assert_eq!(classed(&[], true), (COLOR_6_LOWERGRAY, COLOR_F_WHITE));
		assert_eq!(classed(&[MIXED], false), (COLOR_5_DULLGRAY, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[MIXED], true), (COLOR_6_LOWERGRAY, COLOR_F_WHITE));
		assert_eq!(classed(&[DISABLED], true), (COLOR_4_DIMGRAY, COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[ACTIVE], true), (COLOR_E_NEARWHITE, COLOR_2_MILDBLACK));
		assert_eq!(classed(&[ACTIVE, DISABLED], true), (COLOR_8_UPPERGRAY, COLOR_2_MILDBLACK));
	}

	#[test]
	fn content_is_padded_by_the_margins_of_its_outer_children() {
		assert_eq!(padded(&[]), (0, 0));
		assert_eq!(padded(&[ICON]), (2, 2));
		assert_eq!(padded(&[LABEL]), (8, 8));
		assert_eq!(padded(&[ICON, LABEL]), (2, 8));
	}
}
