use egui::epaint::text::FontData;
use egui::{Color32, ColorImage, Galley};
use harfrust::{BufferFlags, ShapeOptions, ShaperData, UnicodeBuffer};
use kurbo::{Affine, BezPath, PathEl, Point, Rect};
use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};
use skrifa::instance::{LocationRef, Size};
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

/// A glyph and how many pixels it belongs from where egui, which rounds to whole pixels, placed it.
struct ShapedGlyph {
	id: GlyphId,
	x: f32,
	y: f32,
}

/// Shapes a paragraph into the same sequence of glyphs as egui's layout, which has at least one for each character, with `None` for those that draw nothing.
fn shape_paragraph(font: &FontRef, shaper: &ShaperData, text: &str, pixels_per_unit: f32) -> Vec<Option<ShapedGlyph>> {
	let mut buffer = UnicodeBuffer::new();
	buffer.set_flags(BufferFlags::BEGINNING_OF_TEXT | BufferFlags::END_OF_TEXT);
	buffer.push_str(text);
	buffer.guess_segment_properties();

	let shaped = shaper.shaper(font).build().shape(buffer, ShapeOptions::new());
	let shaped: Vec<_> = shaped.glyph_infos().iter().zip(shaped.glyph_positions()).collect();
	let clusters: Vec<_> = shaped.chunk_by(|(info, _), (next, _)| info.cluster == next.cluster).collect();

	let mut glyphs = Vec::new();
	let mut cursor = 0_f32;
	for (index, cluster) in clusters.iter().enumerate() {
		let start = cluster[0].0.cluster as usize;
		let end = clusters.get(index + 1).map_or(text.len(), |next| next[0].0.cluster as usize);
		let first_character = text.get(start..).and_then(|text| text.chars().next()).unwrap_or_default();
		let is_blank = first_character.is_whitespace() || first_character.is_control();

		let glyphs_before = glyphs.len();
		for (index, (info, position)) in cluster.iter().enumerate() {
			// Only the first glyph a font is missing in a cluster is laid out
			let missing = info.glyph_id == 0;
			if missing && index > 0 {
				continue;
			}

			let x = cursor + position.x_offset as f32 * pixels_per_unit;
			glyphs.push((!missing || !is_blank).then(|| ShapedGlyph {
				id: GlyphId::new(info.glyph_id),
				x: x - x.round(),
				y: -(position.y_offset as f32 * pixels_per_unit),
			}));
			cursor += position.x_advance as f32 * pixels_per_unit;
		}

		// The characters a ligature covers past its own glyphs
		let characters = text.get(start..end).map_or(0, |text| text.chars().count());
		let cluster_glyphs = glyphs.len() - glyphs_before;
		glyphs.extend((cluster_glyphs..characters).map(|_| None));
	}
	glyphs
}

/// The outlines of the glyphs of text that egui laid out in one font and size, in the space of its galley.
pub(super) fn glyph_outlines(font: &FontData, font_size: f32, galley: &Galley) -> Vec<BezPath> {
	let bytes: &[u8] = (*font.font).as_ref();
	let Ok(face) = FontRef::from_index(bytes, font.index) else { return Vec::new() };
	let shaper = ShaperData::new(&face);
	let charmap = face.charmap();
	let glyphs = face.outline_glyphs();

	let points_per_unit = font_size / f32::from(face.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
	let pixels_per_point = galley.pixels_per_point;

	let mut outlines = Vec::new();
	let paragraphs = galley.text().split('\n').zip(galley.rows.split_inclusive(|row| row.ends_with_newline));
	for (text, rows) in paragraphs {
		let shaped = shape_paragraph(&face, &shaper, text, points_per_unit * pixels_per_point);
		let laid_out: Vec<_> = rows.iter().flat_map(|row| row.glyphs.iter().map(move |glyph| (glyph.chr, row.pos + glyph.pos.to_vec2()))).collect();
		let shaped_alike = shaped.len() == laid_out.len();

		for (index, (character, position)) in laid_out.into_iter().enumerate() {
			// Without a match for the layout, such as from a fallback font, each character gets its plain glyph
			let glyph = if shaped_alike {
				shaped[index].as_ref().map(|glyph| (glyph.id, glyph.x, glyph.y))
			} else {
				charmap.map(character).map(|id| (id, 0., 0.))
			};
			let Some((id, x, y)) = glyph else { continue };
			let Some(glyph) = glyphs.get(id) else { continue };

			let mut outline = OutlinePath::default();
			if glyph.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut outline).is_err() {
				continue;
			}

			let scale = f64::from(points_per_unit);
			let (x, y) = (f64::from(position.x + x / pixels_per_point), f64::from(position.y + y / pixels_per_point));
			outlines.push(Affine::new([scale, 0., 0., -scale, x, y]) * outline.0);
		}
	}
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

/// Fills the part of the outlines within the viewport, a rectangle of whole pixels, and within the height of the text box they're laid out in.
/// The image, returned with the pixels it covers, is no larger than the viewport however far the outlines are scaled up.
pub(super) fn rasterize_outlines(outlines: &[BezPath], to_pixels: Affine, height: f64, viewport: Rect, color: Color32) -> Option<(Rect, ColorImage)> {
	let visible = outlines.iter().filter_map(|outline| {
		let bounds = to_pixels.transform_rect_bbox(outline.control_box());
		(!outline.is_empty() && bounds.overlaps(viewport)).then_some((outline, bounds))
	});
	let visible: Vec<_> = visible.collect();

	let covered = visible.iter().map(|(_, bounds)| *bounds).reduce(|covered, bounds| covered.union(bounds))?;
	let covered = covered.intersect(viewport).expand();
	let (width, image_height) = (covered.width() as u32, covered.height() as u32);
	let mut pixmap = Pixmap::new(width, image_height)?;

	// Clipping keeps coordinates within what the rasterizer can handle at any zoom
	let [_, b, _, d, _, f] = to_pixels.inverse().as_coeffs();
	let edges = [
		[1., 0., -covered.x0],
		[-1., 0., covered.x1],
		[0., 1., -covered.y0],
		[0., -1., covered.y1],
		[b, d, f],
		[-b, -d, height - f],
	];

	let mut path = PathBuilder::new();
	for (outline, _) in visible {
		let mut polygons: Vec<Vec<Point>> = Vec::new();
		kurbo::flatten(to_pixels * outline, FLATTENING_TOLERANCE, |element| match element {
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

	let image = ColorImage::from_rgba_premultiplied([width as usize, image_height as usize], pixmap.data());
	Some((covered, image))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::theme;
	use egui::FontId;
	use egui::epaint::text::LayoutJob;
	use kurbo::Shape;
	use std::sync::Arc;

	const VIEWPORT: Rect = Rect::new(0., 0., 200., 100.);

	fn square(origin: f64, size: f64) -> BezPath {
		Rect::new(origin, origin, origin + size, origin + size).to_path(FLATTENING_TOLERANCE)
	}

	fn alpha_at(image: &ColorImage, x: usize, y: usize) -> u8 {
		image[(x, y)].a()
	}

	/// Lays the text out in the interface's font, and gives the font with it.
	fn laid_out(text: &str, font_size: f32) -> (Arc<FontData>, Arc<Galley>) {
		let definitions = theme::font_definitions();
		let font = definitions.font_data[&definitions.families[&egui::FontFamily::Proportional][0]].clone();

		let ctx = egui::Context::default();
		ctx.set_fonts(definitions);
		let mut galley = None;
		ctx.run_ui(egui::RawInput::default(), |ui| {
			let job = LayoutJob::simple(text.to_string(), FontId::proportional(font_size), Color32::BLACK, f32::INFINITY);
			galley = Some(ui.fonts_mut(|fonts| fonts.layout_job(job)));
		})
		.textures_delta
		.clear();
		(font, galley.expect("the text is laid out"))
	}

	#[test]
	fn each_drawn_character_is_outlined_where_it_is_laid_out() {
		let (font, galley) = laid_out("Lake\n\tHut", 100.);
		let outlines = glyph_outlines(&font, 100., &galley);
		let drawn: Vec<_> = galley
			.rows
			.iter()
			.flat_map(|row| row.glyphs.iter().map(move |glyph| row.pos + glyph.pos.to_vec2()))
			.zip("Lake\tHut".chars())
			.filter(|(_, character)| *character != '\t')
			.collect();

		let inked: Vec<_> = outlines.iter().filter(|outline| !outline.is_empty()).collect();
		assert_eq!(inked.len(), drawn.len());
		for (outline, (position, character)) in inked.iter().zip(drawn) {
			let bounds = outline.bounding_box();
			assert!((bounds.x0 - f64::from(position.x)).abs() < 15., "{character} starts at {}, laid out at {}", bounds.x0, position.x);
			assert!((bounds.y1 - f64::from(position.y)).abs() < 3., "{character} ends at {}, laid out at {}", bounds.y1, position.y);
		}
	}

	#[test]
	fn an_image_of_outlines_scaled_far_past_the_viewport_is_the_size_of_the_viewport() {
		let to_pixels = Affine::translate((-5e6, -5e6)) * Affine::scale(1e7);
		let (covered, image) = rasterize_outlines(&[square(0., 1.)], to_pixels, 1., VIEWPORT, Color32::BLACK).expect("the outline is in view");
		assert_eq!(covered, VIEWPORT);
		assert_eq!(image.size, [200, 100]);
		assert!(image.pixels.iter().all(|pixel| pixel.a() == 255));
	}

	#[test]
	fn outlines_follow_a_flip_and_a_rotation() {
		let flipped = Affine::translate((100., 0.)) * Affine::FLIP_X;
		let (covered, _) = rasterize_outlines(&[square(10., 20.)], flipped, 100., VIEWPORT, Color32::BLACK).expect("the outline is in view");
		assert_eq!(covered, Rect::new(70., 10., 90., 30.));

		let turned = Affine::translate((50., 0.)) * Affine::rotate(std::f64::consts::FRAC_PI_4);
		let (covered, image) = rasterize_outlines(&[square(0., 40.)], turned, 100., VIEWPORT, Color32::BLACK).expect("the outline is in view");
		let middle = ((50. - covered.x0) as usize, (28. - covered.y0) as usize);
		assert_eq!(alpha_at(&image, middle.0, middle.1), 255);
		assert_eq!(alpha_at(&image, 0, 0), 0, "beside the diamond's top corner");
	}

	#[test]
	fn outlines_are_cut_off_at_the_height_of_their_text_box() {
		let (covered, image) = rasterize_outlines(&[square(0., 40.)], Affine::IDENTITY, 10., VIEWPORT, Color32::BLACK).expect("the outline is in view");
		assert_eq!(covered, Rect::new(0., 0., 40., 40.));
		assert_eq!([9, 10].map(|y| alpha_at(&image, 20, y)), [255, 0]);
	}

	#[test]
	fn outlines_outside_the_viewport_have_no_image() {
		assert!(rasterize_outlines(&[square(300., 40.)], Affine::IDENTITY, 1000., VIEWPORT, Color32::BLACK).is_none());
	}
}
