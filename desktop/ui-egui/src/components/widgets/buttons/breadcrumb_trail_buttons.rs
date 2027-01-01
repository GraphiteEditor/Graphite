use super::text_button::{self, TextButtonShape};
use crate::components::editor::{self, TooltipExt};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::place;
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, CornerRadius, Id, IdSalt, Pos2, Rect, Response, Role, Sense, Shape, Stroke, TextWrapMode, Ui, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{BreadcrumbTrailButtons as Props, TextButton};

const OVERHANG: f32 = 4.;
const SLANT_INSET: f32 = OVERHANG / 13.;

const FIRST: &str = "first";
const LAST: &str = "last";

#[derive(Clone, Debug)]
pub(crate) struct BreadcrumbTrailButtonsStyle {
	pub layout: AtomLayoutStyle,
	pub button_corner_radius: CornerRadius,
	pub overhang: (f32, f32),
	pub slant_inset: f32,
}

impl WidgetStyle for BreadcrumbTrailButtonsStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> BreadcrumbTrailButtonsStyle {
	let (first, last) = (args.classes.has_class(FIRST), args.classes.has_class(LAST));
	BreadcrumbTrailButtonsStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			gap: text_button::SIBLING_MARGIN,
			..Default::default()
		},
		button_corner_radius: corner_radius(first, last),
		overhang: (if first { 0. } else { OVERHANG }, if last { 0. } else { OVERHANG }),
		slant_inset: SLANT_INSET,
	}
}

fn button(props: &Props, index: usize) -> TextButton {
	TextButton {
		label: props.labels[index].clone(),
		emphasized: index + 1 == props.labels.len(),
		disabled: props.disabled,
		..Default::default()
	}
}

fn container<'a>(ui: &Ui, props: &Props, style: &AtomLayoutStyle, height: f32) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	for index in 0..props.labels.len() {
		let width = text_button::natural_width(ui, &button(props, index), TextButtonShape::default());
		container.push_right(Atom::custom(IdSalt::new(index), vec2(width, height)));
	}
	container
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let style = theme::style::<BreadcrumbTrailButtonsStyle>(ui, &Classes::default(), WidgetState::Inactive);
	let natural = atoms::natural_size(ui, container(ui, props, &style.layout, 0.)).x;
	FlexItem { grow: 1., ..FlexItem::hug(natural) }
}

pub(crate) struct BreadcrumbTrailButtonsOutput {
	pub response: Response,
	pub clicked_index: Option<usize>,
}

pub(crate) struct BreadcrumbTrailButtons<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> BreadcrumbTrailButtons<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> BreadcrumbTrailButtonsOutput {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let row = ui.interact(rect, id, Sense::hover());
		let tooltip = || TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut);
		let row = row.on_hover_tooltip(tooltip);

		let state = if row.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		let row_style = theme::style::<BreadcrumbTrailButtonsStyle>(ui, &Classes::default(), state);
		let custom = container(ui, props, &row_style.layout, rect.height()).measure(ui, rect.size()).paint_at(ui, rect);

		let mut clicked_index = None;
		let last = props.labels.len().saturating_sub(1);
		for index in 0..props.labels.len() {
			let Some(button_rect) = atoms::custom_rect(&custom, IdSalt::new(index)) else {
				continue;
			};
			let button = button(props, index);

			let (is_first, is_last) = (index == 0, index == last);
			let classes = Classes::default().with_class_if(FIRST, is_first).with_class_if(LAST, is_last);
			let style = theme::style::<BreadcrumbTrailButtonsStyle>(ui, &classes, state);
			let shape = TextButtonShape {
				corner_radius: style.button_corner_radius,
				reach: style.overhang,
				interactive: !is_last,
				..Default::default()
			};
			let output = place(ui, button_rect, |ui| text_button::TextButton::new(id.with(index), &button).shape(shape).show(ui));
			if output.response.hovered() {
				editor::offer_tooltip(ui.ctx(), tooltip());
			}

			if let Some(background) = output.background {
				let box_rect = button_rect.round_to_pixels(ui.pixels_per_point());
				if !is_first {
					paint_notch(ui, box_rect, background, style.overhang.0, style.slant_inset);
				}
				if !is_last {
					paint_point(ui, box_rect, background, style.overhang.1, style.slant_inset);
				}
			}

			if !is_last && !props.disabled && output.response.clicked() {
				clicked_index = Some(index);
			}
		}

		row.widget_info(|| WidgetInfo::labeled(Role::Navigation, !props.disabled, &props.tooltip_label));
		BreadcrumbTrailButtonsOutput { response: row, clicked_index }
	}
}

impl Widget for BreadcrumbTrailButtons<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

fn paint_notch(ui: &Ui, button: Rect, color: Color32, overhang: f32, slant_inset: f32) {
	let (left, top, bottom, middle) = (button.min.x, button.min.y, button.max.y, button.center().y);
	let edge = left - overhang + slant_inset;
	triangle(ui, [pos2(edge, top), pos2(left, top), pos2(left, middle)], color);
	triangle(ui, [pos2(left, middle), pos2(left, bottom), pos2(edge, bottom)], color);
}

fn paint_point(ui: &Ui, button: Rect, color: Color32, overhang: f32, slant_inset: f32) {
	let (right, top, bottom, middle) = (button.max.x, button.min.y, button.max.y, button.center().y);
	let edge = right + slant_inset;
	let points = vec![
		pos2(right - overhang, top),
		pos2(edge, top),
		pos2(right + overhang, middle),
		pos2(edge, bottom),
		pos2(right - overhang, bottom),
	];
	ui.painter().add(Shape::convex_polygon(points, color, Stroke::NONE));
}

fn triangle(ui: &Ui, points: [Pos2; 3], color: Color32) {
	ui.painter().add(Shape::convex_polygon(points.to_vec(), color, Stroke::NONE));
}

fn corner_radius(first: bool, last: bool) -> CornerRadius {
	let mut corner_radius = TextButtonShape::default().corner_radius;
	if !first {
		(corner_radius.nw, corner_radius.sw) = (0, 0);
	}
	if !last {
		(corner_radius.ne, corner_radius.se) = (0, 0);
	}
	corner_radius
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn corners_are_square_where_buttons_meet() {
		let round = TextButtonShape::default().corner_radius;
		assert_eq!(corner_radius(true, true), round);
		assert_eq!(corner_radius(true, false), CornerRadius { ne: 0, se: 0, ..round });
		assert_eq!(corner_radius(false, true), CornerRadius { nw: 0, sw: 0, ..round });
		assert_eq!(corner_radius(false, false), CornerRadius::ZERO);
	}
}
