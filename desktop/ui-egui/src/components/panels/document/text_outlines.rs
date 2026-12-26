use egui::{Color32, ColorImage};
use graphene_std::text::{TypesettingConfig, for_each_styled_glyph_run};
use kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, QuadBez, Rect};
use parley::Layout;
use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::pen::PathStyle;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};

/// How far in pixels a flattened curve may stray from the true one.
const FLATTENING_TOLERANCE: f64 = 0.1;

#[derive(Default)]
struct OutlinePath(BezPath);

impl OutlinePen for OutlinePath {
	fn move_to(&mut self, x: f32, y: f32) {
		self.0.move_to((x, y));
	}

	fn line_to(&mut self, x: f32, y: f32) {
		self.0.line_to((x, y));
	}

	fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
		self.0.quad_to((x1, y1), (x, y));
	}

	fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
		self.0.curve_to((x1, y1), (x2, y2), (x, y));
	}

	fn close(&mut self) {
		self.0.close_path();
	}
}

/// The outlines of the glyphs that the artwork draws for laid out text, in the space of its layout.
pub(super) fn glyph_outlines(layout: &Layout<()>, text: &str, typesetting: TypesettingConfig) -> Vec<BezPath> {
	let mut outlines = Vec::new();
	for_each_styled_glyph_run(layout, text, typesetting, |glyph_run, x_offset, space_extra| {
		let run = glyph_run.run();
		let font = run.font();
		let Ok(face) = FontRef::from_index(font.data.as_ref(), font.index) else { return };
		let glyphs = face.outline_glyphs();
		let coordinates: Vec<_> = run.normalized_coords().iter().map(|coordinate| NormalizedCoord::from_bits(coordinate.to_bits())).collect();

		let synthesized_tilt = run.synthesis().skew().map_or(0., |angle| f64::from(angle.to_radians().tan()));
		let tilt = typesetting.letter_tilt.to_radians().tan() + synthesized_tilt;

		let mut x = glyph_run.offset() + x_offset;
		for glyph in glyph_run.glyphs() {
			let (glyph_x, glyph_y) = (f64::from(x + glyph.x), f64::from(glyph_run.baseline() - glyph.y));
			x += glyph.advance;

			let Some(glyph_outline) = glyphs.get(GlyphId::from(glyph.id)) else { continue };
			let mut outline = OutlinePath::default();
			// This path style is the one scaled in floating point, where the fixed point of the default overflows at huge font sizes
			let settings = DrawSettings::unhinted(Size::new(run.font_size()), LocationRef::new(&coordinates)).with_path_style(PathStyle::HarfBuzz);
			if glyph_outline.draw(settings, &mut outline).is_err() {
				continue;
			}

			if !outline.0.is_empty() {
				outlines.push(Affine::new([1., 0., tilt, -1., glyph_x, glyph_y]) * outline.0);
			} else if glyph.advance > 0. {
				x += space_extra;
			}
		}
	});
	outlines
}

/// Keeps the part of a closed polygon where `a * x + b * y + c` isn't negative, which leaves the winding there as it was.
fn clip_to_half_plane(polygon: &[Point], [a, b, c]: [f64; 3]) -> Vec<Point> {
	let distance = |point: Point| a * point.x + b * point.y + c;

	let mut clipped = Vec::with_capacity(polygon.len() + 2);
	for (index, &point) in polygon.iter().enumerate() {
		let previous = polygon[(index + polygon.len() - 1) % polygon.len()];
		let (before, after) = (distance(previous), distance(point));

		if (before < 0.) != (after < 0.) {
			clipped.push(previous.lerp(point, before / (before - after)));
		}
		if after >= 0. {
			clipped.push(point);
		}
	}
	clipped
}

/// The outline with curves beyond the region as straight lines, which changes nothing within it but spares flattening them at a scale that may be huge.
fn without_curves_beyond(region: Rect, outline: &BezPath) -> BezPath {
	let mut path = BezPath::new();
	let mut current = Point::ZERO;
	for &element in outline.elements() {
		match element {
			PathEl::QuadTo(control, end) => push_curve(&mut path, QuadBez::new(current, control, end).raise(), region),
			PathEl::CurveTo(control1, control2, end) => push_curve(&mut path, CubicBez::new(current, control1, control2, end), region),
			_ => path.push(element),
		}
		current = element.end_point().unwrap_or(current);
	}
	path
}

/// Halves a curve much larger than the region until each part is either beyond it or not much larger. A part beyond it can become a line since both stay within the bounds of its control points.
fn push_curve(path: &mut BezPath, curve: CubicBez, region: Rect) {
	let bounds = Rect::from_points(curve.p0, curve.p1).union(Rect::from_points(curve.p2, curve.p3));
	if !bounds.overlaps(region) {
		path.line_to(curve.p3);
	} else if bounds.width().max(bounds.height()) > 4. * region.width().max(region.height()) {
		let (start, end) = curve.subdivide();
		push_curve(path, start, region);
		push_curve(path, end, region);
	} else {
		path.curve_to(curve.p1, curve.p2, curve.p3);
	}
}

/// Fills the part of the outlines within the viewport, a rectangle of whole pixels.
/// The image, returned with the pixels it covers, is no larger than the viewport however far the outlines are scaled up.
pub(super) fn rasterize_outlines(outlines: &[BezPath], to_pixels: Affine, viewport: Rect, color: Color32) -> Option<(Rect, ColorImage)> {
	let visible = outlines.iter().filter_map(|outline| {
		let bounds = to_pixels.transform_rect_bbox(outline.control_box());
		(!outline.is_empty() && bounds.overlaps(viewport)).then_some((outline, bounds))
	});
	let visible: Vec<_> = visible.collect();

	let covered = visible.iter().map(|(_, bounds)| *bounds).reduce(|covered, bounds| covered.union(bounds))?;
	let covered = covered.intersect(viewport).expand();
	let (width, height) = (covered.width() as u32, covered.height() as u32);
	let mut pixmap = Pixmap::new(width, height)?;

	// Clipping keeps coordinates within what the rasterizer can handle at any zoom
	let edges = [[1., 0., -covered.x0], [-1., 0., covered.x1], [0., 1., -covered.y0], [0., -1., covered.y1]];

	let mut path = PathBuilder::new();
	for (outline, _) in visible {
		let mut polygons: Vec<Vec<Point>> = Vec::new();
		kurbo::flatten(without_curves_beyond(covered, &(to_pixels * outline)), FLATTENING_TOLERANCE, |element| match element {
			PathEl::MoveTo(point) => polygons.push(vec![point]),
			PathEl::LineTo(point) => {
				if let Some(polygon) = polygons.last_mut() {
					polygon.push(point);
				}
			}
			_ => {}
		});

		for polygon in polygons {
			let polygon = edges.iter().fold(polygon, |polygon, edge| clip_to_half_plane(&polygon, *edge));
			if polygon.len() < 3 {
				continue;
			}

			for (index, point) in polygon.into_iter().enumerate() {
				let (x, y) = ((point.x - covered.x0) as f32, (point.y - covered.y0) as f32);
				if index == 0 { path.move_to(x, y) } else { path.line_to(x, y) }
			}
			path.close();
		}
	}
	let path = path.finish()?;

	let mut paint = Paint::default();
	let [red, green, blue, alpha] = color.to_srgba_unmultiplied();
	paint.set_color_rgba8(red, green, blue, alpha);
	pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);

	let image = ColorImage::from_rgba_premultiplied([width as usize, height as usize], pixmap.data());
	Some((covered, image))
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphene_std::text::{FALLBACK_FONT_RESOURCE, TextContext};
	use kurbo::Shape;

	const VIEWPORT: Rect = Rect::new(0., 0., 200., 100.);

	fn square(origin: f64, size: f64) -> BezPath {
		Rect::new(origin, origin, origin + size, origin + size).to_path(FLATTENING_TOLERANCE)
	}

	fn alpha_at(image: &ColorImage, x: usize, y: usize) -> u8 {
		image[(x, y)].a()
	}

	/// The bounds of each letter of the text, set in 100 pixel type.
	fn letters(text: &str, typesetting: TypesettingConfig) -> Vec<Rect> {
		let typesetting = TypesettingConfig { font_size: 100., ..typesetting };
		let layout = TextContext::with_thread_local(|context| context.layout_text(text, &FALLBACK_FONT_RESOURCE, typesetting)).expect("the font is readable");
		glyph_outlines(&layout, text, typesetting).iter().map(|outline| outline.bounding_box()).collect()
	}

	#[test]
	fn letters_stand_on_the_baselines_of_their_lines() {
		let bounds = letters("LH\nT I", TypesettingConfig::default());
		assert_eq!(bounds.len(), 4, "the space has no outline");
		assert!((bounds[0].y1 - bounds[1].y1).abs() < 1.);
		assert!((bounds[2].y1 - bounds[0].y1 - 120.).abs() < 1., "a line of 1.2 times the font size lower");
		assert!(bounds[0].x1 < bounds[1].x0 && bounds[2].x1 < bounds[3].x0);
	}

	#[test]
	fn letters_are_tilted_about_their_baseline() {
		let upright = letters("I", TypesettingConfig::default())[0];
		let tilted = letters(
			"I",
			TypesettingConfig {
				letter_tilt: 45.,
				..Default::default()
			},
		)[0];
		assert!((tilted.x0 - upright.x0).abs() < 1.);
		assert!((tilted.x1 - upright.x1 - upright.height()).abs() < 1.);
	}

	#[test]
	fn an_image_of_outlines_scaled_far_past_the_viewport_is_the_size_of_the_viewport() {
		let to_pixels = Affine::translate((-5e6, -5e6)) * Affine::scale(1e7);
		let (covered, image) = rasterize_outlines(&[square(0., 1.)], to_pixels, VIEWPORT, Color32::BLACK).expect("the outline is in view");
		assert_eq!(covered, VIEWPORT);
		assert_eq!(image.size, [200, 100]);
		assert!(image.pixels.iter().all(|pixel| pixel.a() == 255));
	}

	#[test]
	fn curves_beyond_the_region_become_few_elements() {
		let circle = Affine::scale(1e12) * kurbo::Circle::new((1., 0.), 1.).to_path(1e-3);
		let path = without_curves_beyond(VIEWPORT, &circle);
		assert!(path.elements().len() < 300, "{} elements", path.elements().len());

		let within = kurbo::Circle::new((100., 50.), 40.).to_path(1e-3);
		assert_eq!(without_curves_beyond(VIEWPORT, &within), within);
	}

	#[test]
	fn letters_keep_their_shape_at_a_huge_font_size() {
		let typesetting = TypesettingConfig {
			font_size: 1_024_000.,
			..Default::default()
		};
		let layout = TextContext::with_thread_local(|context| context.layout_text("I", &FALLBACK_FONT_RESOURCE, typesetting)).expect("the font is readable");
		let height = glyph_outlines(&layout, "I", typesetting)[0].bounding_box().height();
		let expected = letters("I", TypesettingConfig::default())[0].height() * 10_240.;
		assert!((height / expected - 1.).abs() < 0.01, "{height} tall, not {expected}");
	}

	#[test]
	fn outlines_follow_a_flip_and_a_rotation() {
		let flipped = Affine::translate((100., 0.)) * Affine::FLIP_X;
		let (covered, _) = rasterize_outlines(&[square(10., 20.)], flipped, VIEWPORT, Color32::BLACK).expect("the outline is in view");
		assert_eq!(covered, Rect::new(70., 10., 90., 30.));

		let turned = Affine::translate((50., 0.)) * Affine::rotate(std::f64::consts::FRAC_PI_4);
		let (covered, image) = rasterize_outlines(&[square(0., 40.)], turned, VIEWPORT, Color32::BLACK).expect("the outline is in view");
		let middle = ((50. - covered.x0) as usize, (28. - covered.y0) as usize);
		assert_eq!(alpha_at(&image, middle.0, middle.1), 255);
		assert_eq!(alpha_at(&image, 0, 0), 0, "beside the diamond's top corner");
	}

	#[test]
	fn outlines_outside_the_viewport_have_no_image() {
		assert!(rasterize_outlines(&[square(300., 40.)], Affine::IDENTITY, VIEWPORT, Color32::BLACK).is_none());
	}
}
