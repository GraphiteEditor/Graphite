use crate::components::layout::atoms;
use crate::stores::document::Rulers;
use crate::theme::{self, *};
use crate::utility_functions::numbers::{math_round, number_to_string, to_fixed};
use egui::class::{Classes, HasClasses};
use egui::epaint::TextShape;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, FontId, Frame, IdSalt, Painter, Rect, Response, Role, Sense, Stroke, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, vec2};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

const SELECTION_ENDPOINT_SIZE: f32 = 5.;
pub(crate) const THICKNESS: f32 = 16.;
const MAJOR_MARK_THICKNESS: f32 = 16.;
const MINOR_MARK_THICKNESS: f32 = 6.;
const MICRO_MARK_THICKNESS: f32 = 3.;
const MINOR_DIVISIONS: usize = 5;
const MICRO_DIVISIONS: usize = 2;
const LABEL_FONT_SIZE: f32 = 12.;

const HORIZONTAL: &str = "horizontal";
const VERTICAL: &str = "vertical";
const AREA: &str = "area";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Direction {
	Horizontal,
	Vertical,
}

#[derive(Clone, Debug)]
pub(crate) struct RulerStyle {
	pub frame: Frame,
	pub thickness: f32,
	pub border: Stroke,
	pub mark: Stroke,
	pub major_mark_length: f32,
	pub minor_mark_length: f32,
	pub micro_mark_length: f32,
	pub label: TextVisuals,
	pub label_offset: Vec2,
	pub cursor: Stroke,
	pub selection_line: Stroke,
	pub selection_endpoint_size: f32,
	pub selection_endpoint_fill: Color32,
	pub selection_endpoint_border: Stroke,
}

impl WidgetStyle for RulerStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> RulerStyle {
	let vertical = args.classes.has_class(VERTICAL);
	RulerStyle {
		frame: Frame::new().fill(COLOR_2_MILDBLACK),
		thickness: THICKNESS,
		border: Stroke::new(1., COLOR_5_DULLGRAY),
		mark: Stroke::new(1., COLOR_5_DULLGRAY),
		major_mark_length: MAJOR_MARK_THICKNESS,
		minor_mark_length: MINOR_MARK_THICKNESS,
		micro_mark_length: MICRO_MARK_THICKNESS,
		label: TextVisuals {
			font_id: FontId::proportional(LABEL_FONT_SIZE),
			color: COLOR_8_UPPERGRAY,
		},
		label_offset: if vertical { vec2(9., 1.) } else { vec2(2., 9.) },
		cursor: Stroke::new(1., COLOR_8_UPPERGRAY),
		selection_line: Stroke::new(1., COLOR_8_UPPERGRAY),
		selection_endpoint_size: SELECTION_ENDPOINT_SIZE,
		selection_endpoint_fill: COLOR_2_MILDBLACK,
		selection_endpoint_border: Stroke::new(1., COLOR_OVERLAY_BLUE),
	}
}

fn container<'a>(direction: Direction, style: &RulerStyle, size: Vec2) -> ContainerAtom<'a> {
	let border = style.border.width;
	let (stacking, area, edge) = match direction {
		Direction::Horizontal => (egui::Direction::TopDown, vec2(size.x, size.y - border), vec2(size.x, border)),
		Direction::Vertical => (egui::Direction::LeftToRight, vec2(size.x - border, size.y), vec2(border, size.y)),
	};
	let mut container = ContainerAtom::new(())
		.direction(stacking)
		.gap(0.)
		.frame(style.frame)
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend);
	container.push_right(Atom::custom(IdSalt::new(AREA), area));
	container.push_right(Atom::container(ContainerAtom::new(()).frame(Frame::new().fill(style.border.color))).atom_size(edge));
	container
}

#[derive(Clone, Copy)]
struct Axis {
	sign: f64,
	vec: (f64, f64),
}

fn compute_axes(tilt: f64, flip: bool) -> (Axis, Axis) {
	let angle = if flip { -tilt } else { tilt };
	let x_sign = if flip { -1. } else { 1. };

	let norm_tilt = angle.rem_euclid(TAU);
	let octant = ((norm_tilt + FRAC_PI_4) / FRAC_PI_2).floor() as i32 % 4;

	let (s, c) = angle.sin_cos();
	let pos_x = Axis { sign: x_sign, vec: (c, s) };
	let pos_y = Axis { sign: 1., vec: (-s, c) };
	let neg_x = Axis { sign: -x_sign, vec: (-c, -s) };
	let neg_y = Axis { sign: -1., vec: (s, -c) };

	match octant {
		0 => (pos_x, pos_y),
		1 => (neg_y, pos_x),
		2 => (neg_x, neg_y),
		_ => (pos_y, neg_x),
	}
}

fn project_onto_ruler(direction: Direction, x: f64, y: f64, (vx, vy): (f64, f64)) -> f64 {
	match direction {
		Direction::Horizontal if vy.abs() < 1e-10 => x,
		Direction::Horizontal => x - y * (vx / vy),
		Direction::Vertical if vx.abs() < 1e-10 => y,
		Direction::Vertical => y - x * (vy / vx),
	}
}

fn tick_direction(direction: Direction, (vx, vy): (f64, f64)) -> (f64, f64) {
	let across = if direction == Direction::Horizontal { vy } else { vx };
	if across > 0. { (-vx, -vy) } else { (vx, vy) }
}

fn label_text(number: f64, number_interval: f64) -> String {
	let number = if number.abs() < 1e-9 { 0. } else { number };
	if number_interval >= 1. {
		return number_to_string(number);
	}
	let text = to_fixed(number, number_interval.log10().abs() as usize);
	match text.split_once('.') {
		Some((whole, decimals)) if decimals.bytes().all(|digit| digit == b'0') => whole.to_string(),
		_ => text,
	}
}

fn line(painter: &Painter, rect: Rect, from: (f64, f64), by: (f64, f64), stroke: Stroke) {
	let start = rect.min + vec2(from.0 as f32, from.1 as f32);
	painter.line_segment([start, start + vec2(by.0 as f32, by.1 as f32)], stroke);
}

pub(crate) struct RulerInput<'a> {
	direction: Direction,
	rulers: &'a Rulers,
	cursor: Option<Vec2>,
}

impl<'a> RulerInput<'a> {
	pub(crate) fn new(direction: Direction, rulers: &'a Rulers, cursor: Option<Vec2>) -> Self {
		Self { direction, rulers, cursor }
	}
}

impl Widget for RulerInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { direction, rulers, cursor } = self;
		let (id, rect) = ui.allocate_space(ui.available_size());
		paint(ui, rect, direction, rulers, cursor);
		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo::new(Role::Image));
		response
	}
}

fn paint(ui: &Ui, rect: Rect, direction: Direction, rulers: &Rulers, cursor: Option<Vec2>) {
	let Rulers {
		origin,
		spacing,
		interval,
		tilt,
		flip,
		selection_quad,
	} = *rulers;
	let horizontal = direction == Direction::Horizontal;

	let classes = Classes::default().with_class(if horizontal { HORIZONTAL } else { VERTICAL });
	let style = theme::style::<RulerStyle>(ui, &classes, WidgetState::Noninteractive);
	let custom = container(direction, &style, rect.size()).measure(ui, rect.size()).paint_at(ui, rect);
	let Some(area) = atoms::custom_rect(&custom, IdSalt::new(AREA)) else { return };
	let painter = ui.painter_at(area);

	let (horizontal_axis, vertical_axis) = compute_axes(tilt, flip);
	let (tracked_axis, other_axis) = if horizontal { (horizontal_axis, vertical_axis) } else { (vertical_axis, horizontal_axis) };
	let cross_axis_direction = other_axis.vec;
	let tracked_component = if horizontal { tracked_axis.vec.0 } else { tracked_axis.vec.1 };
	let stretch_factor = 1. / tracked_component.abs().max(1e-10);
	let stretched_spacing = spacing * stretch_factor;
	let (dx, dy) = tick_direction(direction, cross_axis_direction);
	let thickness = f64::from(style.thickness);
	let inner_edge = |along: f64| if horizontal { (along, thickness) } else { (thickness, along) };

	if stretched_spacing > 0. && stretched_spacing.is_finite() {
		let effective_origin = project_onto_ruler(direction, origin.0, origin.1, cross_axis_direction);
		let shifted_offset_start = effective_origin.rem_euclid(stretched_spacing).floor() - stretched_spacing;
		let length = f64::from(if horizontal { rect.width() } else { rect.height() });
		let ruler_length = ((length / stretched_spacing).floor() + 2.) * stretched_spacing;

		let micro = if stretch_factor > 1.3 { 1 } else { MICRO_DIVISIONS };
		let divisions = stretched_spacing / MINOR_DIVISIONS as f64 / micro as f64;
		let major_marks_frequency = MINOR_DIVISIONS * micro;
		let mut location = shifted_offset_start;
		let mut index = 0;
		while location < ruler_length + thickness {
			let mark_length = f64::from(if index % major_marks_frequency == 0 {
				style.major_mark_length
			} else if index % micro == 0 {
				style.minor_mark_length
			} else {
				style.micro_mark_length
			});
			index += 1;

			let destination = math_round(location) + 0.5;
			line(&painter, rect, inner_edge(destination), (dx * mark_length, dy * mark_length), style.mark);
			location += divisions;
		}

		let forward_tip = if horizontal { dx } else { -dy };
		let tilt_scale = if forward_tip >= 0. { 1. } else { 0.5 };
		let major_mark_length = f64::from(style.major_mark_length);
		let tip_offset_x = dx * major_mark_length * tilt_scale;
		let tip_offset_y = dy * major_mark_length * tilt_scale;
		let label_offset = (f64::from(style.label_offset.x), f64::from(style.label_offset.y));
		let increments = math_round((shifted_offset_start - effective_origin) / stretched_spacing);
		let mut label_number = increments * interval * tracked_axis.sign;
		let mut location = shifted_offset_start;
		while location < ruler_length {
			let destination = math_round(location);
			let x = if horizontal { destination + label_offset.0 + tip_offset_x } else { label_offset.0 };
			let y = if horizontal { label_offset.1 } else { destination + label_offset.1 + tip_offset_y };
			let text = label_text(label_number, interval);
			let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_no_wrap(text, style.label.font_id.clone(), style.label.color));
			let baseline = galley.rows.first().and_then(|row| row.glyphs.first()).map_or(0., |glyph| glyph.pos.y);
			let at = rect.min + vec2(x as f32, y as f32);
			let shape = if horizontal {
				TextShape::new(at - vec2(0., baseline), galley, style.label.color)
			} else {
				let width = galley.size().x;
				TextShape::new(at + vec2(-baseline, width), galley, style.label.color).with_angle(-std::f32::consts::FRAC_PI_2)
			};
			painter.add(shape);

			label_number += interval * tracked_axis.sign;
			location += stretched_spacing;
		}
	}

	if let Some(cursor) = cursor {
		let projected = project_onto_ruler(direction, f64::from(cursor.x), f64::from(cursor.y), cross_axis_direction);

		let thickness_component = if horizontal { dy } else { dx }.abs();
		let length = if thickness_component < 1e-10 { thickness } else { thickness / thickness_component };

		let destination = math_round(projected) + 0.5;
		line(&painter, rect, inner_edge(destination), (dx * length, dy * length), style.cursor);
	}

	if let Some(quad) = selection_quad {
		let projected = quad.map(|(x, y)| project_onto_ruler(direction, x, y, cross_axis_direction));
		let min = math_round(projected.iter().copied().fold(f64::INFINITY, f64::min)) as f32;
		let max = math_round(projected.iter().copied().fold(f64::NEG_INFINITY, f64::max)) as f32;

		let half = (style.selection_endpoint_size / 2.).floor();
		let overlap = (style.selection_endpoint_size / 2.).ceil();
		let overlay = if horizontal {
			Rect::from_min_size(rect.min, vec2(rect.width(), style.thickness + overlap))
		} else {
			Rect::from_min_size(rect.min, vec2(style.thickness + overlap, rect.height()))
		};
		let painter = ui.painter_at(overlay);

		let along = |position: f32, across: f32| if horizontal { rect.min + vec2(position, across) } else { rect.min + vec2(across, position) };
		let line_width = style.selection_line.width;
		let selection_line = if horizontal { vec2(max - min, line_width) } else { vec2(line_width, max - min) };
		painter.rect_filled(Rect::from_min_size(along(min, style.thickness), selection_line), 0, style.selection_line.color);
		let border = style.selection_endpoint_border;
		for position in [min, max] {
			let endpoint = Rect::from_min_size(along(position - half, style.thickness - half), Vec2::splat(style.selection_endpoint_size));
			painter.rect_filled(endpoint, 0, border.color);
			painter.rect_filled(endpoint.shrink(border.width), 0, style.selection_endpoint_fill);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn labels_read_like_the_web() {
		for (number, interval, text) in [
			(-1e-12, 100., "0"),
			(-200., 100., "-200"),
			(37.5, 12.5, "37.5"),
			(0.1 + 0.2, 0.1, "0.3"),
			(1.0000000000000002, 0.1, "1"),
			(0.1, 0.01, "0.10"),
		] {
			assert_eq!(label_text(number, interval), text);
		}
	}
}
