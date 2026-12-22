use crate::components::editor;
use crate::components::layout::atoms;
use crate::stores::document::Rulers;
use crate::theme::{self, *};
use crate::utility_functions::colors::color32_from_css;
use crate::utility_functions::numbers::{math_round, number_to_string, to_fixed};
use egui::class::{Classes, HasClasses};
use egui::epaint::TextShape;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, FontId, Frame, IdSalt, Painter, Rect, Response, Role, Sense, Stroke, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, vec2};
use graphite_editor::messages::portfolio::document::rulers::RulerPart;

const SELECTION_ENDPOINT_SIZE: f32 = 5.;
pub(crate) const THICKNESS: f32 = 16.;
const MAJOR_MARK_THICKNESS: f32 = 16.;
const MINOR_MARK_THICKNESS: f32 = 6.;
const MICRO_MARK_THICKNESS: f32 = 3.;
const MINOR_DIVISIONS: usize = 5;
const LABEL_FONT_SIZE: f32 = 12.;

const HORIZONTAL: &str = "horizontal";
const VERTICAL: &str = "vertical";
const AREA: &str = "area";
const ORIGIN_MOVED: &str = "origin-moved";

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
			color: if args.classes.has_class(ORIGIN_MOVED) { COLOR_WARNING_YELLOW } else { COLOR_8_UPPERGRAY },
		},
		label_offset: if vertical { vec2(9., 0.) } else { vec2(1., 9.) },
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

fn physical_mark_thickness(pixels_per_point: f64) -> f64 {
	math_round(pixels_per_point).max(1.)
}

fn mark_center(position: f64, pixels_per_point: f64) -> f64 {
	(math_round(position * pixels_per_point) - physical_mark_thickness(pixels_per_point) / 2.) / pixels_per_point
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
	pressable: bool,
}

impl<'a> RulerInput<'a> {
	pub(crate) fn new(direction: Direction, rulers: &'a Rulers, cursor: Option<Vec2>) -> Self {
		Self {
			direction,
			rulers,
			cursor,
			pressable: true,
		}
	}

	pub(crate) fn pressable(self, pressable: bool) -> Self {
		Self { pressable, ..self }
	}
}

impl Widget for RulerInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { direction, rulers, cursor, pressable } = self;
		let (id, rect) = ui.allocate_space(ui.available_size());
		paint(ui, rect, direction, rulers, cursor);
		if pressable {
			let part = if direction == Direction::Horizontal { RulerPart::Top } else { RulerPart::Left };
			editor::frame(ui.ctx(), |frame| frame.rulers.push((rect, part)));
		}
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
		rulers,
		selection_quad,
	} = rulers;
	let (origin, spacing, interval) = (*origin, *spacing, *interval);
	let horizontal = direction == Direction::Horizontal;
	let ruler = &rulers[if horizontal { 0 } else { 1 }];

	let classes = Classes::default()
		.with_class(if horizontal { HORIZONTAL } else { VERTICAL })
		.with_class_if(ORIGIN_MOVED, ruler.origin_moved);
	let style = theme::style::<RulerStyle>(ui, &classes, WidgetState::Noninteractive);
	let custom = container(direction, &style, rect.size()).measure(ui, rect.size()).paint_at(ui, rect);
	let Some(area) = atoms::custom_rect(&custom, IdSalt::new(AREA)) else { return };
	let painter = ui.painter_at(area);

	let cross_axis_direction = ruler.cross_direction;
	let tracked_component = if horizontal { ruler.measured_direction.0 } else { ruler.measured_direction.1 };
	let stretch_factor = 1. / tracked_component.abs().max(1e-10);
	let stretched_spacing = spacing * stretch_factor;
	let (dx, dy) = tick_direction(direction, cross_axis_direction);
	let thickness = f64::from(style.thickness);
	let inner_edge = |along: f64| if horizontal { (along, thickness) } else { (thickness, along) };
	let pixels_per_point = f64::from(ui.ctx().pixels_per_point());
	let mark_thickness = (physical_mark_thickness(pixels_per_point) / pixels_per_point) as f32;
	let crisp = |stroke: Stroke| Stroke::new(stroke.width * mark_thickness, stroke.color);

	if stretched_spacing > 0. && stretched_spacing.is_finite() {
		let effective_origin = project_onto_ruler(direction, origin.0, origin.1, cross_axis_direction);
		let shifted_offset_start = effective_origin.rem_euclid(stretched_spacing).floor() - stretched_spacing;
		let length = f64::from(if horizontal { rect.width() } else { rect.height() });
		let ruler_length = ((length / stretched_spacing).floor() + 2.) * stretched_spacing;

		let micro = ruler.micro_divisions.max(1) as usize;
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

			let destination = mark_center(location, pixels_per_point);
			line(&painter, rect, inner_edge(destination), (dx * mark_length, dy * mark_length), crisp(style.mark));
			location += divisions;
		}

		let forward_tip = if horizontal { dx } else { -dy };
		let tilt_scale = if forward_tip >= 0. { 1. } else { 0.5 };
		let major_mark_length = f64::from(style.major_mark_length);
		let tip_offset_x = dx * major_mark_length * tilt_scale;
		let tip_offset_y = dy * major_mark_length * tilt_scale;
		let label_offset = (f64::from(style.label_offset.x), f64::from(style.label_offset.y));
		let increments = math_round((shifted_offset_start - effective_origin) / stretched_spacing);
		let mut label_number = increments * interval * ruler.sign;
		let mut location = shifted_offset_start;
		while location < ruler_length {
			let destination = math_round(location * pixels_per_point) / pixels_per_point;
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

			label_number += interval * ruler.sign;
			location += stretched_spacing;
		}
	}

	let thickness_component = if horizontal { dy } else { dx }.abs();
	let length = if thickness_component < 1e-10 { thickness } else { thickness / thickness_component };

	for guide in &ruler.guides {
		let destination = mark_center(project_onto_ruler(direction, guide.point.0, guide.point.1, cross_axis_direction), pixels_per_point);
		let stroke = Stroke::new(style.mark.width, color32_from_css(&guide.color));
		line(&painter, rect, inner_edge(destination), (dx * length, dy * length), crisp(stroke));
	}

	if let Some(cursor) = cursor {
		let projected = project_onto_ruler(direction, f64::from(cursor.x), f64::from(cursor.y), cross_axis_direction);

		let destination = mark_center(projected, pixels_per_point);
		line(&painter, rect, inner_edge(destination), (dx * length, dy * length), crisp(style.cursor));
	}

	if let Some(quad) = *selection_quad {
		let projected = quad.map(|(x, y)| project_onto_ruler(direction, x, y, cross_axis_direction));
		let min = (mark_center(projected.iter().copied().fold(f64::INFINITY, f64::min), pixels_per_point) - 0.5) as f32;
		let max = (mark_center(projected.iter().copied().fold(f64::NEG_INFINITY, f64::max), pixels_per_point) - 0.5) as f32;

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
	use egui::epaint::ClippedShape;
	use egui::{Shape, UiBuilder, pos2};
	use graphite_editor::messages::portfolio::document::rulers::FrontendRulerGuide;

	const TOP: Rect = Rect::from_min_max(pos2(17., 0.), pos2(417., 17.));

	fn drawn(rulers: &Rulers, pressable: bool) -> (Vec<ClippedShape>, Vec<(Rect, RulerPart)>) {
		let ctx = egui::Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);
		let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
			let mut ui = ui.new_child(UiBuilder::new().max_rect(TOP));
			ui.add(RulerInput::new(Direction::Horizontal, rulers, None).pressable(pressable));
		});
		output.textures_delta.clear();
		(output.shapes, editor::frame(&ctx, |frame| frame.rulers.clone()))
	}

	#[test]
	fn a_mark_covers_the_whole_physical_pixels_just_before_the_pixel_boundary_nearest_its_position() {
		assert_eq!(mark_center(10.2, 1.), 9.5);
		assert_eq!(mark_center(10.6, 1.), 10.5);
		assert_eq!(mark_center(10.2, 2.), 9.5);
		assert_eq!(mark_center(10.4, 2.), 10.);
		assert_eq!(mark_center(10.2, 1.25), 12.5 / 1.25);
		assert_eq!(mark_center(10.2, 1.5), 14. / 1.5);
	}

	#[test]
	fn a_guide_is_marked_across_the_ruler_where_it_crosses_it_in_its_own_color() {
		let mut rulers = Rulers::default();
		rulers.rulers[0].guides.push(FrontendRulerGuide {
			point: (100.2, 50.),
			color: "#ff0080".to_string(),
		});
		let (shapes, _) = drawn(&rulers, true);
		let marks: Vec<_> = shapes
			.iter()
			.filter_map(|shape| match &shape.shape {
				Shape::LineSegment { points, stroke } if stroke.color == Color32::from_rgb(0xff, 0x00, 0x80) => Some((*points, stroke.width)),
				_ => None,
			})
			.collect();
		assert_eq!(marks, [([TOP.min + vec2(99.5, 16.), TOP.min + vec2(99.5, 0.)], 1.)]);
	}

	#[test]
	fn the_labels_are_warning_yellow_while_the_origin_is_moved() {
		let label_colors = |origin_moved: bool| {
			let mut rulers = Rulers {
				spacing: 100.,
				interval: 100.,
				..Default::default()
			};
			rulers.rulers[0].origin_moved = origin_moved;
			let (shapes, _) = drawn(&rulers, true);
			let mut colors: Vec<_> = shapes
				.iter()
				.filter_map(|shape| match &shape.shape {
					Shape::Text(text) => Some(text.fallback_color),
					_ => None,
				})
				.collect();
			colors.dedup();
			colors
		};
		assert_eq!(label_colors(true), [COLOR_WARNING_YELLOW]);
		assert_eq!(label_colors(false), [COLOR_8_UPPERGRAY]);
	}

	#[test]
	fn the_selection_extent_ends_a_pixel_before_the_pixel_boundaries_nearest_its_ends() {
		let rulers = Rulers {
			selection_quad: Some([(20.2, 30.), (80.6, 30.), (80.6, 60.), (20.2, 60.)]),
			..Default::default()
		};
		let (shapes, _) = drawn(&rulers, true);
		let lines: Vec<_> = shapes
			.iter()
			.filter_map(|shape| match &shape.shape {
				Shape::Rect(rect) if rect.fill == COLOR_8_UPPERGRAY => Some(rect.rect),
				_ => None,
			})
			.collect();
		assert_eq!(lines, [Rect::from_min_size(TOP.min + vec2(19., 16.), vec2(61., 1.))]);
	}

	#[test]
	fn only_a_pressable_ruler_is_a_part_a_press_lands_on() {
		assert_eq!(drawn(&Rulers::default(), true).1, [(TOP, RulerPart::Top)]);
		assert_eq!(drawn(&Rulers::default(), false).1, []);
	}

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
