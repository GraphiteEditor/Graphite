use crate::theme::*;
use egui::emath::GuiRounding;
use egui::{Color32, ColorImage, Context, CornerRadius, Id, Mesh, Painter, Pos2, Rect, Shape, Stroke, TextureHandle, TextureId, TextureOptions, Vec2, pos2, vec2};
use graphene_std::color::{Color, SRGBA8};
use graphene_std::core_types::misc::parse_css_color;
use graphene_std::vector::style::{FillChoice, GradientStops};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::GradientSample;

pub(crate) fn create_s_rgba8_from_hsva(h: f64, s: f64, v: f64, a: f64) -> SRGBA8 {
	let convert = |n: f64| {
		let k = (n + h * 6.) % 6.;
		v - v * s * k.min(4. - k).clamp(0., 1.)
	};

	SRGBA8::new(
		(convert(5.) * 255.).round() as u8,
		(convert(3.) * 255.).round() as u8,
		(convert(1.) * 255.).round() as u8,
		(a * 255.).round() as u8,
	)
}

fn s_rgba8_from_css(color_code: &str) -> Option<SRGBA8> {
	let color_code = color_code.trim();
	if color_code.is_ascii()
		&& let Some(color) = SRGBA8::from_hex_str(color_code)
	{
		return Some(color);
	}
	parse_css_color(color_code).map(SRGBA8::from)
}

pub(crate) fn color32(color: SRGBA8) -> Color32 {
	Color32::from_rgba_unmultiplied(color.red, color.green, color.blue, color.alpha)
}

pub(crate) fn color32_from_css(color_code: &str) -> Color32 {
	s_rgba8_from_css(color_code).map_or(Color32::TRANSPARENT, color32)
}

fn s_rgba8_to_hsv(color: SRGBA8) -> (f32, f32, f32) {
	let r = f32::from(color.red) / 255.;
	let g = f32::from(color.green) / 255.;
	let b = f32::from(color.blue) / 255.;

	let max = r.max(g).max(b);
	let min = r.min(g).min(b);

	let d = max - min;
	let s = if max == 0. { 0. } else { d / max };
	let v = max;

	let mut h = 0.;
	if max != min {
		h = if max == r {
			(g - b) / d + if g < b { 6. } else { 0. }
		} else if max == g {
			(b - r) / d + 2.
		} else {
			(r - g) / d + 4.
		};
		h /= 6.;
	}

	(h, s, v)
}

pub(crate) fn s_rgba8_opaque(color: SRGBA8) -> SRGBA8 {
	SRGBA8::new(color.red, color.green, color.blue, 255)
}

fn s_rgba8_luminance(color: SRGBA8) -> f32 {
	let a = f32::from(color.alpha) / 255.;
	let over_white = |channel: u8| f32::from(channel) / 255. * a + (1. - a);
	Color::from_gamma_srgb_channels(over_white(color.red), over_white(color.green), over_white(color.blue), 1.).luminance_rec_709()
}

pub(crate) fn s_rgba8_contrasting_color(color: Option<SRGBA8>) -> Color32 {
	color32(color.map_or(SRGBA8::BLACK, SRGBA8::contrasting_text_color))
}

pub(crate) fn contrasting_outline_factor(value: &FillChoice<SRGBA8>, proximity_color: Color32, proximity_range: f32) -> f32 {
	let range_luminance = s_rgba8_luminance(SRGBA8::from(proximity_color.to_srgba_unmultiplied()));

	let contrast = |color: SRGBA8| {
		let lum = s_rgba8_luminance(color);
		let distance = (lum - range_luminance).abs();

		(1. - (distance / proximity_range).min(1.)) * (1. - s_rgba8_to_hsv(color).1)
	};

	if let Some(gradient) = fill_choice_gradient(value) {
		let (Some(first), Some(last)) = (gradient.color.first(), gradient.color.last()) else { return 0. };
		return contrast(*first).min(contrast(*last));
	}

	fill_choice_color(value).map_or(0., contrast)
}

pub(crate) fn fill_choice_color(value: &FillChoice<SRGBA8>) -> Option<SRGBA8> {
	match value {
		FillChoice::Solid(color) => Some(*color),
		_ => None,
	}
}

pub(crate) fn fill_choice_gradient(value: &FillChoice<SRGBA8>) -> Option<&GradientStops<SRGBA8>> {
	match value {
		FillChoice::Gradient(ramp) => Some(&ramp.stops),
		_ => None,
	}
}

pub(crate) const CHECKER_CELL: f32 = 8.;

pub(crate) fn paint_transparent_checkered(painter: &Painter, rect: Rect, radius: u8) {
	painter.rect_filled(rect, radius, Color32::WHITE);

	let cells = |length: f32| 0..(length / CHECKER_CELL).ceil() as i32;
	for row in cells(rect.height()) {
		for column in cells(rect.width()) {
			if (row + column).rem_euclid(2) == 0 {
				continue;
			}
			let cell = Rect::from_min_size(rect.min + vec2(column as f32, row as f32) * CHECKER_CELL, Vec2::splat(CHECKER_CELL)).intersect(rect);
			let corner = |x: f32, y: f32, rect_x: f32, rect_y: f32| if x == rect_x && y == rect_y { radius } else { 0 };
			let corners = CornerRadius {
				nw: corner(cell.min.x, cell.min.y, rect.min.x, rect.min.y),
				ne: corner(cell.max.x, cell.min.y, rect.max.x, rect.min.y),
				sw: corner(cell.min.x, cell.max.y, rect.min.x, rect.max.y),
				se: corner(cell.max.x, cell.max.y, rect.max.x, rect.max.y),
			};
			painter.rect_filled(cell, corners, COLOR_C_BRIGHTGRAY);
		}
	}
}

pub(crate) fn paint_transparent_checkered_circle(painter: &Painter, center: Pos2, radius: f32, origin: Pos2) {
	painter.circle_filled(center, radius, Color32::WHITE);

	let mut y = (center.y - radius).floor();
	while y < center.y + radius {
		let height = (y + 0.5 - center.y) / radius;
		let half_width = (1. - height * height).max(0.).sqrt() * radius;
		let row = Rect::from_min_max(pos2(center.x - half_width, y), pos2(center.x + half_width, y + 1.));
		let row_index = ((y - origin.y) / CHECKER_CELL).floor() as i32;
		let columns = ((row.min.x - origin.x) / CHECKER_CELL).floor() as i32..((row.max.x - origin.x) / CHECKER_CELL).ceil() as i32;
		for column in columns {
			if (row_index + column).rem_euclid(2) != 0 {
				let cell_x = origin.x + column as f32 * CHECKER_CELL;
				let cell = Rect::from_min_max(pos2(cell_x, y), pos2(cell_x + CHECKER_CELL, y + 1.)).intersect(row);
				if cell.is_positive() {
					painter.rect_filled(cell, 0, COLOR_C_BRIGHTGRAY);
				}
			}
		}
		y += 1.;
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Pattern {
	CheckeredMini,
	Dots,
}

impl Pattern {
	pub(crate) fn size(self) -> f32 {
		match self {
			Self::CheckeredMini => 8.,
			Self::Dots => 4.,
		}
	}

	fn tile(self, pixels_per_point: f32) -> ColorImage {
		let size = (self.size() * pixels_per_point).round().max(2.) as usize;
		let pixels = (0..size * size)
			.map(|index| {
				let (x, y) = (index % size, index / size);
				match self {
					Self::CheckeredMini => {
						if (x * 2 >= size) != (y * 2 >= size) {
							COLOR_C_BRIGHTGRAY
						} else {
							Color32::WHITE
						}
					}
					Self::Dots => {
						let (x, y) = ((x as f32 + 0.5) / pixels_per_point, (y as f32 + 0.5) / pixels_per_point);
						let dot = (x < 1. && y < 1.) || ((2. ..3.).contains(&x) && (2. ..3.).contains(&y));
						if dot { Color32::WHITE } else { Color32::TRANSPARENT }
					}
				}
			})
			.collect();
		ColorImage::new([size, size], pixels)
	}
}

pub(crate) fn pattern_texture(ctx: &Context, pattern: Pattern) -> TextureId {
	let pixels_per_point = ctx.pixels_per_point();
	let id = Id::unique(("pattern", pattern));
	if let Some((scale, texture)) = ctx.data(|data| data.get_temp::<(f32, TextureHandle)>(id))
		&& scale == pixels_per_point
	{
		return texture.id();
	}

	let texture = ctx.load_texture("pattern", pattern.tile(pixels_per_point), TextureOptions::NEAREST_REPEAT);
	let texture_id = texture.id();
	ctx.data_mut(|data| data.insert_temp(id, (pixels_per_point, texture)));
	texture_id
}

pub(crate) fn paint_color_none(painter: &Painter, rect: Rect, image_height: f32, corners: impl Into<CornerRadius>) {
	painter.rect_filled(rect, corners, Color32::WHITE);

	let scale = image_height / 24.;
	let image = Rect::from_center_size(rect.center(), vec2(60., 24.) * scale);
	let (start, end) = (image.min + vec2(0., 27.) * scale, image.min + vec2(60., -3.) * scale);
	painter.with_clip_rect(rect).line_segment([start, end], Stroke::new(4., Color32::RED));
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum GradientAxis {
	Horizontal,
	Vertical,
}

pub(crate) fn paint_gradient(painter: &Painter, rect: Rect, radius: f32, axis: GradientAxis, cuts: &[f32], color: impl Fn(f32, f32) -> Color32) {
	paint_gradient_columns(painter, rect, radius, axis, cuts, |position| [[color(position, 0.), color(position, 1.)]]);
}

fn paint_gradient_columns<C: IntoIterator<Item = [Color32; 2]>>(painter: &Painter, rect: Rect, radius: f32, axis: GradientAxis, cuts: &[f32], columns: impl Fn(f32) -> C) {
	let pixels_per_point = painter.pixels_per_point();
	let rect = rect.round_to_pixels(pixels_per_point);
	let feather = 0.5 / pixels_per_point;

	let (along, across) = match axis {
		GradientAxis::Horizontal => (rect.x_range(), rect.y_range()),
		GradientAxis::Vertical => (rect.y_range(), rect.x_range()),
	};
	let length = along.span();
	if length <= 0. {
		return;
	}
	let radius = radius.min(length / 2.).min(across.span() / 2.);

	let mut positions: Vec<f32> = cuts.iter().map(|cut| cut.clamp(0., 1.)).collect();
	positions.extend([0., 1.]);
	let corner_steps = (radius * pixels_per_point * 4.).ceil() as u32;
	for step in 1..=corner_steps {
		let distance = radius * step as f32 / corner_steps as f32 / length;
		positions.extend([distance, 1. - distance]);
	}
	positions.sort_by(f32::total_cmp);
	positions.dedup();

	let mut mesh = Mesh::default();
	for position in positions {
		let distance = (position * length).min((1. - position) * length);
		let inset = if distance < radius {
			radius - (radius * radius - (radius - distance).powi(2)).max(0.).sqrt()
		} else {
			0.
		};
		let near = across.min + inset;
		let far = across.max - inset;
		let middle = (near + far) / 2.;
		let at = along.min + position * length;
		let point = |across: f32| match axis {
			GradientAxis::Horizontal => pos2(at, across),
			GradientAxis::Vertical => pos2(across, at),
		};

		for (index, [near_color, far_color]) in columns(position).into_iter().enumerate() {
			let current = mesh.vertices.len() as u32;
			mesh.colored_vertex(point(near - feather), Color32::TRANSPARENT);
			mesh.colored_vertex(point((near + feather).min(middle)), near_color);
			mesh.colored_vertex(point((far - feather).max(middle)), far_color);
			mesh.colored_vertex(point(far + feather), Color32::TRANSPARENT);

			// The two sides of a hard stop share a position but belong to separate triangles
			if current == 0 || index > 0 {
				continue;
			}
			let previous = current - 4;
			for band in 0..3 {
				mesh.add_triangle(previous + band, previous + band + 1, current + band);
				mesh.add_triangle(previous + band + 1, current + band + 1, current + band);
			}
		}
	}
	painter.add(Shape::mesh(mesh));
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GradientStop {
	pub position: f32,
	pub color: [f32; 3],
	pub alpha: f32,
}

impl GradientStop {
	pub(crate) fn new(position: f32, color: [u8; 3], alpha: f32) -> Self {
		Self {
			position,
			color: color.map(f32::from),
			alpha,
		}
	}
}

pub(crate) fn gradient_stops(samples: &[GradientSample]) -> Vec<GradientStop> {
	#[derive(serde::Deserialize)]
	struct Sample {
		position: f32,
		color: String,
		alpha: f32,
	}

	samples
		.iter()
		.filter_map(|sample| {
			let sample: Sample = serde_json::to_value(sample).and_then(serde_json::from_value).ok()?;
			let color = s_rgba8_from_css(&sample.color)?;
			Some(GradientStop::new(sample.position, [color.red, color.green, color.blue], sample.alpha))
		})
		.collect()
}

pub(crate) fn gradient_color_at(stops: &[GradientStop], position: f32) -> Color32 {
	gradient_colors_at(stops, position).0
}

/// Returns the color approaching a position and, at a hard stop, the color leaving it.
fn gradient_colors_at(stops: &[GradientStop], position: f32) -> (Color32, Option<Color32>) {
	let straight = |color: [f32; 3], alpha: f32| Color32::from_rgba_unmultiplied(color[0].round() as u8, color[1].round() as u8, color[2].round() as u8, (alpha * 255.).round() as u8);
	let color = |stop: &GradientStop| straight(stop.color, stop.alpha);

	let (before, after) = stops.split_at(stops.partition_point(|stop| stop.position < position));
	let Some(to) = after.first() else {
		return (before.last().map_or(Color32::TRANSPARENT, color), None);
	};
	if to.position == position {
		let last = after[1..].iter().take_while(|stop| stop.position == position).last();
		return (color(to), last.map(color));
	}

	let Some(from) = before.last() else { return (color(to), None) };
	let t = (position - from.position) / (to.position - from.position);
	let channel = |index: usize| from.color[index] + (to.color[index] - from.color[index]) * t;
	(straight([channel(0), channel(1), channel(2)], from.alpha + (to.alpha - from.alpha) * t), None)
}

pub(crate) fn paint_gradient_stops(painter: &Painter, rect: Rect, radius: u8, stops: &[GradientStop]) {
	if let [stop] = stops {
		painter.rect_filled(rect, radius, gradient_color_at(stops, stop.position));
		return;
	}

	let mut cuts = Vec::with_capacity(stops.len());
	for pair in stops.windows(2) {
		let steps = if pair[0].alpha == pair[1].alpha {
			1
		} else {
			((pair[1].position - pair[0].position) * rect.width() / 2.).ceil().max(1.) as u32
		};
		cuts.extend((0..steps).map(|step| pair[0].position + (pair[1].position - pair[0].position) * step as f32 / steps as f32));
	}
	cuts.extend(stops.last().map(|stop| stop.position));

	paint_gradient_columns(painter, rect, f32::from(radius), GradientAxis::Horizontal, &cuts, |position| {
		let (left, right) = gradient_colors_at(stops, position);
		std::iter::once([left; 2]).chain(right.map(|color| [color; 2]))
	});
}

#[cfg(test)]
mod tests {
	use super::*;

	fn pixels_of(image: &ColorImage, color: Color32) -> Vec<(usize, usize)> {
		(0..image.height())
			.flat_map(|y| (0..image.width()).map(move |x| (x, y)))
			.filter(|&position| image[position] == color)
			.collect()
	}

	#[test]
	fn dots_cover_two_pixels_of_four_at_their_scale() {
		assert_eq!(pixels_of(&Pattern::Dots.tile(1.), Color32::WHITE), [(0, 0), (2, 2)]);
		assert_eq!(pixels_of(&Pattern::Dots.tile(2.), Color32::WHITE), [(0, 0), (1, 0), (0, 1), (1, 1), (4, 4), (5, 4), (4, 5), (5, 5)]);
	}

	#[test]
	fn the_mini_checkerboard_is_dark_where_its_quarters_differ() {
		let tile = Pattern::CheckeredMini.tile(1.5);
		assert_eq!(tile.size, [12, 12]);
		for (position, color) in [((0, 0), Color32::WHITE), ((6, 0), COLOR_C_BRIGHTGRAY), ((5, 6), COLOR_C_BRIGHTGRAY), ((11, 11), Color32::WHITE)] {
			assert_eq!(tile[position], color, "at {position:?}");
		}
	}

	#[test]
	fn hsva_converts_to_and_from_s_rgba8() {
		assert_eq!(create_s_rgba8_from_hsva(0., 1., 1., 1.), SRGBA8::new(255, 0, 0, 255));
		assert_eq!(create_s_rgba8_from_hsva(1. / 3., 1., 1., 0.5), SRGBA8::new(0, 255, 0, 128));
		assert_eq!(create_s_rgba8_from_hsva(1., 0., 0.5, 1.), SRGBA8::new(128, 128, 128, 255));
		for color in [SRGBA8::new(255, 0, 128, 255), SRGBA8::new(12, 200, 99, 255), SRGBA8::new(40, 40, 41, 255)] {
			let (h, s, v) = s_rgba8_to_hsv(color);
			assert_eq!(create_s_rgba8_from_hsva(h.into(), s.into(), v.into(), 1.), color, "{color:?}");
		}
	}

	#[test]
	fn gradient_stops_hold_their_ends_and_interpolate_straight_alpha() {
		let stops = [GradientStop::new(0.25, [0, 0, 0], 1.), GradientStop::new(0.75, [255, 255, 255], 0.)];
		assert_eq!(gradient_color_at(&stops, 0.), Color32::BLACK);
		assert_eq!(gradient_color_at(&stops, 1.), Color32::TRANSPARENT);
		assert_eq!(gradient_color_at(&stops, 0.5), Color32::from_rgba_unmultiplied(128, 128, 128, 128));
	}

	#[test]
	fn coincident_stops_keep_hard_edges_in_the_gradient_strip_and_swatch() {
		// The picker paints its caps separately, while the swatch includes them in the same mesh
		for (radius, inset) in [(0, 0.), (2, 4.), (0, 64.)] {
			let rect = Rect::from_min_size(Pos2::ZERO, vec2(256., 24.));
			let start = inset / rect.width();
			let end = 1. - start;
			let stops = [
				GradientStop::new(start, [0, 255, 223], 1.),
				GradientStop::new(start, [0, 0, 0], 1.),
				GradientStop::new(end, [255, 255, 255], 1.),
				GradientStop::new(end, [255, 0, 0], 1.),
			];
			let harness = egui_kittest::Harness::builder().build_ui(move |ui| paint_gradient_stops(ui.painter(), rect, radius, &stops));
			let mesh = harness
				.output()
				.shapes
				.iter()
				.find_map(|shape| match &shape.shape {
					Shape::Mesh(mesh) => Some(mesh),
					_ => None,
				})
				.unwrap();

			let mut colors = Vec::new();
			for triangle in mesh.indices.chunks_exact(3) {
				let vertices = triangle.iter().map(|&index| &mesh.vertices[index as usize]);
				let center = vertices.clone().map(|vertex| vertex.pos.x).sum::<f32>() / 3.;
				if (inset..rect.width() - inset).contains(&center) {
					colors.extend(vertices.map(|vertex| vertex.color).filter(|color| *color != Color32::TRANSPARENT));
				}
			}
			assert!(colors.contains(&Color32::BLACK) && colors.contains(&Color32::WHITE));
			assert!(colors.iter().all(|color| matches!(*color, Color32::BLACK | Color32::WHITE)));
		}
	}
}
