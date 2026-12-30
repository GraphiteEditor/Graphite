//! Draws graphic content into a PDF document with krilla, keeping vector geometry, gradients, and text as such.

use crate::backend::{EffectsGroup, GlyphPaintMode, GlyphRun, GroupBounds, Paint, PixelSurface, RenderBackend, StrokedPath};
use crate::deferred_image::{MAX_DEFERRED_IMAGE_PIXELS, image_layout};
use crate::recording::Recording;
use crate::renderer::{Render, RenderParams, desheared_placement, end_stop_color, read_artboard_attributes, transform_is_invertible};
use crate::vello_scene_builder::finite_path;
use core_types::blending::BlendMode;
use core_types::color::{Color, SRGBA8};
use core_types::list::{ATTR_EDITOR_LAYER_PATH, Item, List, NodeIdPath};
use core_types::math::quad::Quad;
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::effect_layers::EffectLayers;
use graphic_types::generator::GeneratorPattern;
use graphic_types::raster_types::{Image, Texture};
use graphic_types::vector_types::gradient_standard::{GradientShape, GradientStandard};
use graphic_types::{Adjustment, Artboard};
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Size, Transform};
use krilla::mask::{Mask, MaskType};
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{FillRule, LineCap, LineJoin, LinearGradient, RadialGradient, SpreadMethod, Stop, StrokeDash};
use krilla::surface::Surface;
use krilla::text::{Font, KrillaGlyph};
use kurbo::{Affine, BezPath, PathEl, Rect, Shape, Stroke};
use raster_kernels::adjustments::adjusted_raster;
use skrifa::MetadataProvider;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use vector_types::gradient::GradientSpread;
use vello_gpu::peniko::{self, Fill};

mod bounded_path;
mod layer_change;
mod ramp;

use bounded_path::clipped_to_bounds;
use layer_change::{bleed_colors, layer_change};
use ramp::{Contours, Ramp};

/// The resolution, in pixels per inch of paper, of the images the GPU renders of content the PDF can't draw itself, at an export scale of 1.
pub const DEFERRED_IMAGE_DPI: f64 = 300.;

const POINTS_PER_INCH: f64 = 72.;
/// How many of the document's pixels span an inch of paper unless told otherwise, as in CSS.
pub const DEFAULT_PIXELS_PER_INCH: f64 = 96.;

/// How far from the page's corner, in points, paths are cut off, unless the page itself reaches farther.
const MAX_PATH_REACH: f64 = 1e4;

/// How the content of a PDF goes onto its page.
#[derive(Clone, Copy, Debug)]
pub struct PdfPage {
	/// The page's size in points.
	pub size: DVec2,
	/// Places the document on the page.
	pub transform: DAffine2,
	/// The pixels per point of the images the GPU renders of content the PDF can't draw itself, like effects.
	pub raster_scale: f64,
	/// How many of the document's pixels span an inch of the page.
	pub pixels_per_inch: f64,
}

impl PdfPage {
	/// A page of `size` document pixels, `pixels_per_inch` of which span an inch of paper, with `transform` placing the document on them, whose images of content the PDF can't draw itself have [`DEFERRED_IMAGE_DPI`] times `export_scale` pixels per inch.
	pub fn new(size: DVec2, transform: DAffine2, export_scale: f64, pixels_per_inch: f64) -> Self {
		let points_per_pixel = POINTS_PER_INCH / pixels_per_inch;
		Self {
			size: size * points_per_pixel,
			transform: DAffine2::from_scale(DVec2::splat(points_per_pixel)) * transform,
			raster_scale: export_scale * DEFERRED_IMAGE_DPI / POINTS_PER_INCH,
			pixels_per_inch,
		}
	}

	/// The page's area in the document's space.
	fn area_in_document(&self) -> Quad {
		self.transform.inverse() * Quad::from_box([DVec2::ZERO, self.size])
	}
}

/// Supplies the images of content a PDF can't draw itself, like effects and generators, which the GPU renders.
pub trait PdfImages {
	/// The image of what `draw` draws onto `size` pixels that `view` maps the document into, or `None` if there is none.
	/// The images are asked for in the same order each time a document is drawn.
	fn image(&mut self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Option<Image>;
}

/// Leaves out the content a PDF can't draw itself.
impl PdfImages for () {
	fn image(&mut self, _size: UVec2, _view: DAffine2, _draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Option<Image> {
		None
	}
}

/// Renders `content` into a PDF document, on one page or with each artboard on its own, drawing the content it can't draw itself from `images`.
pub fn render_pdf_document(content: &(impl Render + ?Sized), page: &PdfPage, render_params: &RenderParams, images: &mut dyn PdfImages) -> Result<Vec<u8>, String> {
	let artboards = content.as_artboards().filter(|artboards| render_params.artboards_as_pages && !artboards.is_empty());

	// Each artboard with any area on a page of its own sized to it, from the one drawn on top down as the Layers panel lists them, or all the content on the one page
	let pages: Vec<(PdfPage, Option<usize>)> = match artboards {
		Some(artboards) => (0..artboards.len())
			.rev()
			.filter(|&index| {
				let (_, dimensions, ..) = read_artboard_attributes(artboards, index);
				dimensions.x != 0. && dimensions.y != 0.
			})
			.map(|index| {
				let (location, dimensions, ..) = read_artboard_attributes(artboards, index);

				// An artboard of negative dimensions spans back from its location, as it's drawn
				let corner = location.min(location + dimensions);
				let artboard_page = PdfPage {
					raster_scale: page.raster_scale,
					..PdfPage::new(dimensions.abs(), DAffine2::from_translation(-corner), 1., page.pixels_per_inch)
				};
				(artboard_page, Some(index))
			})
			.collect(),
		None => vec![(*page, None)],
	};
	if pages.is_empty() {
		return Err("None of the artboards has any area to export".to_string());
	}

	let mut document = krilla::Document::new();
	let mut state = DocumentState {
		fonts: RefCell::new(HashMap::new()),
		left_out: BTreeSet::new(),
		images,
		page: *page,
		embeds_fonts: render_params.embed_fonts,
	};

	for (page, artboard_index) in &pages {
		let Some(page_size) = Size::from_wh(page.size.x as f32, page.size.y as f32) else {
			return Err(format!("A PDF page can't be {} by {} points", page.size.x, page.size.y));
		};
		if !page.transform.matrix2.determinant().is_normal() {
			return Err("The PDF page's view of the document is degenerate".to_string());
		}
		state.page = *page;

		let mut pdf_page = document.start_page_with(PageSettings::new(page_size));
		let mut surface = pdf_page.surface();
		surface.push_transform(&to_krilla_transform(page.transform));

		let mut backend = PdfBackend::new(&mut surface, &mut state);
		match (artboards, artboard_index) {
			(Some(artboards), Some(index)) => {
				if let Some(artboard) = artboards.element(*index) {
					let artboard = List::new_from_item(Item::from_parts(artboard.clone(), artboards.clone_item_attributes(*index)));
					artboard.render_to(&mut backend, DAffine2::IDENTITY, render_params);
				}
			}
			_ => content.render_to(&mut backend, DAffine2::IDENTITY, render_params),
		}
		backend.end_pushed();

		surface.pop();
		surface.finish();
		pdf_page.finish();
	}

	if let Some(metadata) = &render_params.export_metadata {
		document.set_metadata(krilla::metadata::Metadata::new().title(metadata.title.clone()).creator("Graphite".to_string()));

		if let Some(artboards) = artboards {
			let artboard_indices = pages.iter().filter_map(|(_, artboard_index)| *artboard_index);
			let names = bookmark_names(artboards, artboard_indices, metadata);

			if !names.is_empty() {
				let mut outline = krilla::outline::Outline::new();
				for (page, name) in names.into_iter().enumerate() {
					let destination = krilla::destination::XyzDestination::new(page, Point::from_xy(0., 0.));
					outline.push_child(krilla::outline::OutlineNode::new(name, destination));
				}
				document.set_outline(outline);
			}
		}
	}

	if !state.left_out.is_empty() {
		let left_out: Vec<_> = state.left_out.iter().copied().collect();
		log::warn!("The PDF leaves out content it can't draw: {}", left_out.join(", "));
	}

	document.finish().map_err(|error| format!("The PDF could not be written: {error:?}"))
}

/// The bookmark of each page that the artboards at `indices` are on in turn, or none for a single page or if any artboard is unnamed.
/// Artboards sharing a name are numbered.
fn bookmark_names(artboards: &List<Artboard>, indices: impl Iterator<Item = usize>, metadata: &graphene_application_io::ExportMetadata) -> Vec<String> {
	let names: Option<Vec<&str>> = indices
		.map(|index| {
			// An artboard's own layer ends the path of the layers it sits in
			let path = artboards.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, index)?;
			let layer = path.0.element(path.0.len().checked_sub(1)?)?;
			metadata.artboard_names.iter().find(|(artboard_layer, _)| artboard_layer == layer).map(|(_, name)| name.as_str())
		})
		.collect();

	let Some(names) = names.filter(|names| names.len() > 1) else { return Vec::new() };

	let uses_of = |name: &str, names: &[&str]| names.iter().filter(|other| **other == name).count();
	(names.iter().enumerate())
		.map(|(page, name)| match uses_of(name, &names) {
			1 => name.to_string(),
			_ => format!("{name} {}", uses_of(name, &names[..=page])),
		})
		.collect()
}

/// What drawing every part of a document shares, including the streams drawn for its masks.
struct DocumentState<'a> {
	/// The fonts the document embeds, by the IDs of their data and their index in it, or `None` for one krilla can't read.
	fonts: RefCell<HashMap<(u64, u32), Option<Font>>>,
	/// The kinds of content left out because the PDF can't draw them, reported once the document is done.
	left_out: BTreeSet<&'static str>,
	images: &'a mut dyn PdfImages,
	/// The page being drawn.
	page: PdfPage,
	/// Whether text stays text with its fonts embedded, rather than the outlines of its glyphs.
	embeds_fonts: bool,
}

impl DocumentState<'_> {
	/// The font a glyph run draws with, embedding it the first time.
	fn font(&self, font: &peniko::FontData) -> Option<Font> {
		let mut fonts = self.fonts.borrow_mut();
		let entry = fonts.entry((font.data.id(), font.index)).or_insert_with(|| {
			let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data.clone());
			Font::new(data.into(), font.index)
		});
		entry.clone()
	}
}

/// Draws onto a PDF page, or a stream drawn for part of one like a mask, in the document's space.
pub struct PdfBackend<'a, 'surface, 'images> {
	surface: &'a mut Surface<'surface>,
	document: &'a mut DocumentState<'images>,
	/// How many surface states each push that [`RenderBackend::pop`] ends began.
	pushed: Vec<usize>,
	/// What's drawn so far in the innermost isolated group, for the GPU to draw again beneath content that blends with it in ways a PDF can't.
	beneath: Recording,
}

impl<'a, 'surface, 'images> PdfBackend<'a, 'surface, 'images> {
	fn new(surface: &'a mut Surface<'surface>, document: &'a mut DocumentState<'images>) -> Self {
		let beneath = Recording::new(Some(document.page.area_in_document().bounding_box()));
		Self {
			surface,
			document,
			pushed: Vec::new(),
			beneath,
		}
	}
}

impl PdfBackend<'_, '_, '_> {
	/// Ends whatever groups and clips were left open.
	fn end_pushed(&mut self) {
		if !self.pushed.is_empty() {
			log::error!("A PDF leaves {} groups or clips unended", self.pushed.len());
		}
		while !self.pushed.is_empty() {
			self.pop();
		}
	}

	/// Notes that some kind of content is left out of the document.
	fn leave_out(&mut self, kind: &'static str) {
		self.document.left_out.insert(kind);
	}

	/// Calls `draw` with the surface placed by `transform` in the document's space.
	fn draw_transformed(&mut self, transform: DAffine2, draw: impl FnOnce(&mut Surface)) {
		self.surface.push_transform(&to_krilla_transform(transform));
		draw(self.surface);
		self.surface.pop();
	}

	/// Draws a path given in the space of `transform` with the current fill and stroke.
	fn draw_path(&mut self, path: &BezPath, transform: DAffine2) {
		let Some(path) = to_krilla_path(path) else { return };
		self.draw_transformed(transform, |surface| surface.draw_path(&path));
	}

	/// The images the GPU renders of what each of `draws` draws within the same `bounds` in the document's space, with the transform placing their unit square in it.
	/// `None` if the bounds are off the page or the GPU hasn't rendered them.
	fn images_of<const COUNT: usize>(&mut self, bounds: Rect, draws: [&mut dyn FnMut(&mut dyn RenderBackend); COUNT]) -> Option<([Image; COUNT], DAffine2)> {
		let page = self.document.page;
		let document_to_view = DAffine2::from_scale(DVec2::splat(page.raster_scale)) * page.transform;
		let view_size = page.size * page.raster_scale;
		let bounds = [DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)];

		let (placement, document_to_pixels, size) = image_layout(DAffine2::IDENTITY, bounds, 0., document_to_view, view_size, MAX_DEFERRED_IMAGE_PIXELS)?;

		// Every image is asked for even once one is missing, since they're counted before they're rendered
		let images = draws.map(|draw| self.document.images.image(size, document_to_pixels, draw));
		if images.iter().any(Option::is_none) {
			self.leave_out("content without an image the GPU rendered");
			return None;
		}
		Some((images.map(Option::unwrap_or_default), placement))
	}

	/// Draws the image the GPU renders of what `draw` draws within `bounds` in the document's space, faded to `opacity` and blended by `blend_mode`.
	fn draw_image_of(&mut self, bounds: Rect, opacity: f32, blend_mode: BlendMode, draw: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let Some(([image], placement)) = self.images_of(bounds, [draw]) else { return };
		let (mut pixels, width, height) = image.to_flat_u8();
		if pixels.is_empty() {
			return;
		}
		bleed_colors(&mut pixels, width);
		let image = krilla::image::Image::from_rgba8(pixels, width, height);
		let Some(unit_size) = Size::from_wh(1., 1.) else { return };

		let pushes = self.push_group_states(opacity, blend_mode, None);
		self.draw_transformed(placement, |surface| surface.draw_image(image, unit_size));
		(0..pushes).for_each(|_| self.surface.pop());
	}

	/// Draws what `draw` draws within `bounds` in the document's space, blending with what lies beneath it as the GPU blends them, as an image of only what it changes there.
	/// The GPU draws everything beneath again for each, so this takes O(content drawn before it in its isolated group).
	fn draw_blended_image_of(&mut self, bounds: Rect, draw: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let recording = std::mem::take(&mut self.beneath);
		let mut draw_beneath = |backend: &mut dyn RenderBackend| recording.draw_beneath(backend, &mut |_| {});
		let mut draw_blended = |backend: &mut dyn RenderBackend| recording.draw_beneath(backend, draw);
		let images = self.images_of(bounds, [&mut draw_beneath, &mut draw_blended]);
		self.beneath = recording;

		let Some((images, placement)) = images else { return };
		let [(beneath, ..), (blended, width, height)] = images.map(|image| image.to_flat_u8());
		let Some(unit_size) = Size::from_wh(1., 1.) else { return };
		if beneath.len() != blended.len() || blended.is_empty() {
			return;
		}

		let mut change = layer_change(&beneath, &blended);
		bleed_colors(&mut change, width);
		let change = krilla::image::Image::from_rgba8(change, width, height);
		self.draw_transformed(placement, |surface| surface.draw_image(change, unit_size));
	}

	/// Begins the surface states of an isolated group, returning how many it began.
	fn push_group_states(&mut self, opacity: f32, blend_mode: BlendMode, bounds: Option<GroupBounds>) -> usize {
		let mut pushes = 0;

		// The group shows only within its bounds, as a layer clipped to them does
		if let Some(bounds) = bounds {
			self.push_clip_path(&bounds.area_path(), bounds.transform, FillRule::NonZero);
			pushes += 1;
		}

		// Only content without bounds comes in the modes PDF lacks, which it has no backdrop to blend by, so it draws normally as it does on the GPU
		if let Some(blend_mode) = to_krilla_blend_mode(blend_mode).filter(|_| blend_mode != BlendMode::Normal) {
			self.surface.push_blend_mode(blend_mode);
			pushes += 1;
		}

		// Isolated like a layer, so its parts blend with each other alone and the group blends with what lies beneath as a whole
		self.surface.push_isolated();
		pushes += 1;

		if opacity < 1. {
			self.surface.push_opacity(normalized(opacity));
			pushes += 1;
		}

		pushes
	}

	/// The path given in the space of `transform` with whatever reaches far from the page cut off there, as the area it fills or as the lines of a stroke reaching `stroke_reach` past them.
	fn bounded_path<'p>(&self, path: &'p BezPath, transform: DAffine2, stroke_reach: Option<f64>) -> Cow<'p, BezPath> {
		let path = finite_path(path);
		let to_page = self.document.page.transform * transform;
		if !transform_is_invertible(to_page) {
			return path;
		}

		let largest_scale = to_page.matrix2.x_axis.length().max(to_page.matrix2.y_axis.length());
		let limit = MAX_PATH_REACH.max(2. * self.document.page.size.max_element()) + stroke_reach.unwrap_or(0.) * largest_scale;
		let placed = Affine::new(to_page.to_cols_array()) * &*path;
		match clipped_to_bounds(&placed, limit, stroke_reach.is_none()) {
			Cow::Borrowed(_) => path,
			Cow::Owned(clipped) => Cow::Owned(Affine::new(to_page.inverse().to_cols_array()) * clipped),
		}
	}

	/// Clips what follows to a path given in the space of `transform`, as one surface state.
	fn push_clip_path(&mut self, path: &BezPath, transform: DAffine2, fill_rule: FillRule) {
		let path = self.bounded_path(path, transform, None);

		// Placed in the path itself, since popping a transform would also end the clip pushed after it
		match to_krilla_path(&(Affine::new(transform.to_cols_array()) * &*path)) {
			Some(path) => self.surface.push_clip_path(&path, &fill_rule),
			// A path without an area to clip to hides everything, as a fully transparent group does
			None => self.surface.push_opacity(NormalizedF32::ZERO),
		}
	}

	/// The area of the page that a shape with `bounds` in the space of `transform` covers, in the document's space.
	fn covered_area(&self, bounds: Rect, transform: DAffine2) -> Quad {
		let corners = Quad::from_box([DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)]);
		let [min, max] = (transform * corners).bounding_box();
		let page = self.page_bounds();
		Quad::from_box([min.max(DVec2::new(page.x0, page.y0)), max.min(DVec2::new(page.x1, page.y1))])
	}

	/// Draws the image the GPU renders of a shape painted by a paint PDF can't describe, which `draw` draws, covering the shape's `bounds` in the space of `transform`.
	fn draw_image_of_shape(&mut self, bounds: Rect, transform: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let corners = Quad::from_box([DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)]);
		let [min, max] = (transform * corners).bounding_box();
		self.draw_image_of(Rect::new(min.x, min.y, max.x, max.y), 1., BlendMode::Normal, draw);
	}

	/// The page's area in the document's space, which content without bounds paints.
	fn page_bounds(&self) -> Rect {
		let [min, max] = self.document.page.area_in_document().bounding_box();
		Rect::new(min.x, min.y, max.x, max.y)
	}
}

impl RenderBackend for PdfBackend<'_, '_, '_> {
	fn pixel_surface(&self) -> Option<PixelSurface> {
		None
	}

	fn visible_area(&self) -> Option<[DVec2; 2]> {
		Some(self.document.page.area_in_document().bounding_box())
	}

	fn clips_aligned_strokes(&self) -> bool {
		true
	}

	fn fill(&mut self, path: &BezPath, transform: DAffine2, paint: &Paint) {
		self.beneath.fill(path, transform, paint);

		let path = &*self.bounded_path(path, transform, None);
		let bounds = path.bounding_box();
		let Some((krilla_paint, opacity)) = to_krilla_paint(paint, transform, self.covered_area(bounds, transform)) else {
			return self.draw_image_of_shape(bounds, transform, &mut |backend| backend.fill(path, transform, paint));
		};
		self.surface.set_stroke(None);
		self.surface.set_fill(Some(krilla::paint::Fill {
			paint: krilla_paint,
			opacity,
			rule: FillRule::NonZero,
		}));
		self.draw_path(path, transform);
	}

	fn stroke(&mut self, path: &StrokedPath, stroke: &Stroke, transform: DAffine2, paint: &Paint) {
		self.beneath.stroke(path, stroke, transform, paint);

		let reach = stroke_reach(stroke);
		let bounded_path = self.bounded_path(path.path(), transform, Some(reach));
		let bounds = bounded_path.bounding_box().inflate(reach, reach);
		let Some((krilla_paint, opacity)) = to_krilla_paint(paint, transform, self.covered_area(bounds, transform)) else {
			let outline = path.outline(stroke, self.stroke_tolerance(transform));
			return self.draw_image_of_shape(bounds, transform, &mut |backend| backend.fill(&outline, transform, paint));
		};
		self.surface.set_fill(None);
		self.surface.set_stroke(Some(to_krilla_stroke(stroke, krilla_paint, opacity)));
		self.draw_path(&bounded_path, transform);
	}

	fn fill_everywhere(&mut self, paint: &Paint) {
		let area = self.page_bounds().to_path(kurbo::DEFAULT_ACCURACY);
		self.fill(&area, DAffine2::IDENTITY, paint);
	}

	fn draws_glyphs(&self, run: &GlyphRun) -> bool {
		// Krilla embeds instances of variable fonts by their axes' user coordinates, which the normalized ones a run has don't map back to
		self.document.embeds_fonts && run.normalized_coords.iter().all(|coord| *coord == 0) && self.document.font(run.font).is_some()
	}

	fn glyphs(&mut self, run: &GlyphRun, mode: GlyphPaintMode, transform: DAffine2, paint: &Paint) {
		self.beneath.glyphs(run, mode, transform, paint);

		let (Some(font), Some(first)) = (self.document.font(run.font), run.glyphs.first()) else { return };
		let font_size = run.font_size;

		// The last glyph has no next one to advance to, so it advances by its own width
		let font_ref = skrifa::FontRef::from_index(run.font.data.as_ref(), run.font.index).ok();
		let metrics = font_ref
			.as_ref()
			.map(|font_ref| font_ref.glyph_metrics(skrifa::instance::Size::new(font_size), skrifa::instance::LocationRef::default()));
		let own_advance = |id: u32| metrics.as_ref().and_then(|metrics| metrics.advance_width(skrifa::GlyphId::new(id))).unwrap_or(0.);

		// The run is drawn in a space the glyph transform places around the baseline, while it applies around each glyph's own origin
		let baseline = DAffine2::from_translation(DVec2::new(0., first.y as f64));
		let glyph_space = baseline * run.glyph_transform * baseline.inverse();
		let to_run_space = if transform_is_invertible(glyph_space) { glyph_space.inverse() } else { DAffine2::IDENTITY };

		// Each glyph is offset to where that space places its origin, like one off the baseline such as an accent. Advances and offsets are measured in ems, with offsets pointing up.
		let glyphs: Vec<KrillaGlyph> = (run.glyphs.iter().enumerate())
			.map(|(index, glyph)| {
				let advance = run.glyphs.get(index + 1).map_or_else(|| own_advance(glyph.id), |next| next.x - glyph.x);
				let text_range = run.text_ranges.get(index).cloned().unwrap_or(0..0);

				let origin = DVec2::new(glyph.x as f64, glyph.y as f64);
				let offset = ((to_run_space.transform_point2(origin) - origin) / font_size as f64).as_vec2();
				let y_offset = (first.y - glyph.y) / font_size - offset.y;
				KrillaGlyph::new(krilla::text::GlyphId::new(glyph.id), advance / font_size, offset.x, y_offset, 0., text_range, None)
			})
			.collect();

		// Padded by the font size around the glyphs' origins, since glyphs reach past them, and by the stroke around the glyphs
		let origins = run.glyphs.iter().map(|glyph| DVec2::new(glyph.x as f64, glyph.y as f64));
		let (min, max) = origins.fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(min, max), origin| (min.min(origin), max.max(origin)));
		let padding = font_size as f64
			+ match mode {
				GlyphPaintMode::Fill => 0.,
				GlyphPaintMode::Stroke(stroke) => stroke_reach(stroke),
			};
		let bounds = Rect::new(min.x - padding, min.y - padding, max.x + padding, max.y + padding);

		let Some((krilla_paint, opacity)) = to_krilla_paint(paint, transform * glyph_space, self.covered_area(bounds, transform)) else {
			return self.draw_image_of_shape(bounds, transform, &mut |backend| backend.glyphs(run, mode, transform, paint));
		};
		match mode {
			GlyphPaintMode::Fill => {
				self.surface.set_stroke(None);
				self.surface.set_fill(Some(krilla::paint::Fill {
					paint: krilla_paint,
					opacity,
					rule: FillRule::NonZero,
				}));
			}
			GlyphPaintMode::Stroke(stroke) => {
				self.surface.set_fill(None);
				self.surface.set_stroke(Some(to_krilla_stroke(stroke, krilla_paint, opacity)));
			}
		}

		let start = Point::from_xy(first.x, first.y);
		self.draw_transformed(transform * glyph_space, |surface| surface.draw_glyphs(start, &glyphs, font, run.text, font_size, false));
	}

	fn image(&mut self, image: Image, adjustments: Vec<Adjustment>, transform: DAffine2) {
		self.beneath.image(image.clone(), adjustments.clone(), transform);

		let image = if adjustments.is_empty() { image } else { adjusted_raster(&image, &adjustments) };
		let Some(size) = Size::from_wh(image.width as f32, image.height as f32) else { return };
		let Some(image) = to_krilla_image(&image) else { return };

		self.draw_transformed(transform, |surface| surface.draw_image(image, size));
	}

	fn texture(&mut self, texture: Texture, transform: DAffine2) {
		self.beneath.texture(texture.clone(), transform);

		let corners = Quad::from_box([DVec2::ZERO, DVec2::new(texture.width() as f64, texture.height() as f64)]);
		let [min, max] = (transform * corners).bounding_box();
		let bounds = Rect::new(min.x, min.y, max.x, max.y);

		self.draw_image_of(bounds, 1., BlendMode::Normal, &mut |backend| backend.texture(texture.clone(), transform));
	}

	fn generator(&mut self, pattern: &GeneratorPattern, transform: DAffine2) {
		self.beneath.generator(pattern, transform);

		let bounds = self.page_bounds();
		self.draw_image_of(bounds, 1., BlendMode::Normal, &mut |backend| backend.generator(pattern, transform));
	}

	fn push_group(&mut self, opacity: f32, blend_mode: BlendMode, bounds: Option<GroupBounds>) {
		self.beneath.push_group(opacity, blend_mode, bounds);

		let pushes = self.push_group_states(opacity, blend_mode, bounds);
		self.pushed.push(pushes);
	}

	fn push_clip(&mut self, path: &BezPath, transform: DAffine2, fill_rule: Fill) {
		self.beneath.push_clip(path, transform, fill_rule);

		let fill_rule = match fill_rule {
			Fill::NonZero => FillRule::NonZero,
			Fill::EvenOdd => FillRule::EvenOdd,
		};
		self.push_clip_path(path, transform, fill_rule);
		self.pushed.push(1);
	}

	fn pop(&mut self) {
		let Some(pushes) = self.pushed.pop() else {
			log::error!("A PDF ends a group or clip it never began");
			return;
		};
		for _ in 0..pushes {
			self.surface.pop();
		}
		self.beneath.pop();
	}

	fn masked(&mut self, bounds: Option<GroupBounds>, inverted: bool, mask: &mut dyn FnMut(&mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend)) {
		// The mask and its content show only within the bounds, as a layer clipped to them does
		if let Some(bounds) = bounds {
			self.push_clip_path(&bounds.area_path(), bounds.transform, FillRule::NonZero);
		}

		// The content is drawn over nothing of its own, since a mask isolates it from what lies beneath
		let visible_area = self.visible_area();
		let outside = std::mem::replace(&mut self.beneath, Recording::new(visible_area));

		// Soft masks in PDF only show content where the mask has alpha, and only aligned strokes, which this backend clips, are masked inverted
		let recorded_mask = if inverted {
			self.leave_out("inverted masks");
			content(self);

			let mut recorded_mask = Recording::new(visible_area);
			mask(&mut recorded_mask);
			recorded_mask
		} else {
			let mut builder = self.surface.stream_builder();
			let mut surface = builder.surface();
			let mut mask_backend = PdfBackend::new(&mut surface, &mut *self.document);
			mask(&mut mask_backend);
			mask_backend.end_pushed();
			let recorded_mask = mask_backend.beneath;
			surface.finish();
			let mask = builder.finish();

			self.surface.push_mask(Mask::new(mask, MaskType::Alpha));
			content(self);
			self.surface.pop();
			recorded_mask
		};

		let recorded_content = std::mem::replace(&mut self.beneath, outside);
		self.beneath.push_masked(bounds, inverted, recorded_mask, recorded_content);

		if bounds.is_some() {
			self.surface.pop();
		}
	}

	fn draw_placed(&mut self, placement: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend)) {
		let visible_area = self.visible_area();
		let outside = std::mem::replace(&mut self.beneath, Recording::new(visible_area));

		self.surface.push_transform(&to_krilla_transform(placement));
		draw(self);
		self.surface.pop();

		let recorded_content = std::mem::replace(&mut self.beneath, outside);
		self.beneath.push_placed(placement, recorded_content);
	}

	fn effects(&mut self, group: &EffectsGroup, draw_paint: &mut dyn FnMut(usize, &mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend)) {
		// Whether the group blends with what lies beneath in ways a PDF can't: by a mode it lacks, by an effect reading what's there, or by a mode of only some of its layers.
		// Content without bounds reads nothing, as on the GPU.
		let layers = EffectLayers::plan(group.effects, group.blend_mode, group.fill, group.layered);
		let blends_layers_apart = |blend_mode: BlendMode| layers.layers.len() > 1 && blend_mode != BlendMode::Normal;
		let blends_beyond_pdf = layers.reads_backdrop()
			|| layers.content_reads_backdrop(group.fill)
			|| (layers.layers.iter()).any(|layer| to_krilla_blend_mode(layer.blend_mode).is_none() || blends_layers_apart(layer.blend_mode));
		let blends_on_gpu = blends_beyond_pdf && group.bounds.is_some() && !self.beneath.is_empty();

		// Without any effects to carry out, the content needn't become an image
		if group.effects.change_nothing() && !blends_on_gpu {
			self.push_group(group.opacity * group.fill, group.blend_mode, group.bounds.map(GroupBounds::in_document));
			content(self);
			return self.pop();
		}

		// The image covers what the effects paint past the content, reaching as far in the document as the effect space stretches
		let stretch = group.effect_space.matrix2.x_axis.length().max(group.effect_space.matrix2.y_axis.length());
		let overhang = group.frame.map_or(0., |(_, overhang)| overhang);
		let bounds = match group.bounds {
			Some(bounds) => {
				// Effects painting anywhere in the content's frame paint across all of it
				let bounds = match group.frame.filter(|_| group.effects.paint_across_frame()) {
					Some((frame, _)) => {
						let [min, max] = (frame * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box();
						bounds.union(Rect::new(min.x, min.y, max.x, max.y))
					}
					None => bounds,
				};
				let corners = [DVec2::new(bounds.x0, bounds.y0), DVec2::new(bounds.x1, bounds.y1)];
				let reach = group.effects.run_reach_around(group.effect_space, corners, overhang) * stretch;
				bounds.inflate(reach, reach)
			}
			None => self.page_bounds(),
		};

		if blends_on_gpu {
			self.draw_blended_image_of(bounds, &mut |backend| backend.effects(group, draw_paint, content));
			return self.beneath.effects(group, draw_paint, content);
		}

		// The image takes the group's opacity and blend mode, so the GPU renders the group onto transparency at full strength
		let flattened = EffectsGroup {
			effects: group.effects,
			fill: group.fill,
			opacity: 1.,
			blend_mode: BlendMode::Normal,
			layered: group.layered,
			bounds: group.bounds,
			effect_space: group.effect_space,
			frame: group.frame,
		};
		self.draw_image_of(bounds, group.opacity, group.blend_mode, &mut |backend| backend.effects(&flattened, draw_paint, content));
		self.beneath.effects(group, draw_paint, content);
	}
}

/// How far a stroke can reach past the path it follows, generously covering its joins and caps.
fn stroke_reach(stroke: &Stroke) -> f64 {
	stroke.width / 2. * stroke.miter_limit.max(std::f64::consts::SQRT_2)
}

fn normalized(value: f32) -> NormalizedF32 {
	NormalizedF32::new(value.clamp(0., 1.)).unwrap_or(NormalizedF32::ONE)
}

fn to_krilla_transform(transform: DAffine2) -> Transform {
	let [a, b, c, d, e, f] = transform.to_cols_array().map(|value| value as f32);
	Transform::from_row(a, b, c, d, e, f)
}

fn to_krilla_color(color: Color) -> rgb::Color {
	let SRGBA8 { red, green, blue, .. } = SRGBA8::from(color);
	rgb::Color::new(red, green, blue)
}

/// The krilla paint for a paint drawn across the `covered` area, in the space `user_to_outer` maps into that of the paint's placement and the area, and the opacity it draws with.
/// `None` for a gradient that PDF has no shading for, like Apollonian circles, or one repeating too often to write out.
fn to_krilla_paint(paint: &Paint, user_to_outer: DAffine2, covered: Quad) -> Option<(krilla::paint::Paint, NormalizedF32)> {
	let gradient = match paint {
		Paint::Solid(color) => return Some((to_krilla_color(*color).into(), normalized(color.a()))),
		Paint::Gradient(gradient) => gradient,
	};
	if gradient.samples.is_empty() {
		return Some((to_krilla_color(Color::BLACK).into(), NormalizedF32::ONE));
	}
	if let GradientShape::Standard(GradientStandard::Solid { end, keep: None }) = gradient.shape {
		let color = end_stop_color(&gradient.samples, end);
		return Some((to_krilla_color(color).into(), normalized(color.a())));
	}

	// A gradient collapsed to a line or a point paints nothing, as on the GPU, but one made of lines may be collapsed along them
	let made_of_lines = match gradient.shape {
		GradientShape::Linear => true,
		GradientShape::Standard(standard) => !matches!(standard, GradientStandard::Cone(_)),
		GradientShape::Radial | GradientShape::Apollonian(_) => false,
	};
	let placement = if made_of_lines { desheared_placement(gradient.transform) } else { gradient.transform };
	if !transform_is_invertible(placement) {
		return Some((to_krilla_color(Color::BLACK).into(), NormalizedF32::ZERO));
	}

	let ramp = Ramp::new(gradient, covered)?;
	let stops: Vec<Stop> = (ramp.stops.iter())
		.map(|&(offset, [red, green, blue, alpha])| {
			let [red, green, blue] = [red, green, blue].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8);
			Stop {
				offset: normalized(offset as f32),
				color: rgb::Color::new(red, green, blue).into(),
				opacity: normalized(alpha),
			}
		})
		.collect();
	let outer_to_user = if transform_is_invertible(user_to_outer) { user_to_outer.inverse() } else { DAffine2::IDENTITY };
	let transform = to_krilla_transform(outer_to_user * ramp.placement);
	let spread_method = match gradient.spread {
		GradientSpread::Reflect if ramp.krilla_spreads => SpreadMethod::Reflect,
		GradientSpread::Repeat if ramp.krilla_spreads => SpreadMethod::Repeat,
		// A clearing spread arrives as transparent guard stops, which padding extends
		_ => SpreadMethod::Pad,
	};

	// Krilla panics on a repeating gradient too small to invert in its single precision
	if ramp.krilla_spreads && transform.invert().is_none() {
		return None;
	}

	let paint = match ramp.contours {
		Contours::Lines { start, end } => LinearGradient {
			x1: start as f32,
			y1: 0.,
			x2: end as f32,
			y2: 0.,
			transform,
			spread_method,
			stops,
			anti_alias: true,
		}
		.into(),
		Contours::Circles(cone) => {
			// Chrome miscolors pixels lying across the gradient line from the start circle's center, to within an absolute tolerance.
			// Large units shrink that tolerance to nothing, and an unnoticeable nudge keeps the center off the pixels it would align with.
			const UNITS: f64 = 1000.;
			let nudge = if cone.start_center == cone.end_center { 0. } else { 1.2345e-4 };

			RadialGradient {
				fx: ((cone.start_center + nudge) * UNITS) as f32,
				fy: 0.,
				fr: (cone.start_radius * UNITS) as f32,
				cx: (cone.end_center * UNITS) as f32,
				cy: 0.,
				cr: (cone.end_radius * UNITS) as f32,
				transform: to_krilla_transform(outer_to_user * ramp.placement * DAffine2::from_scale(DVec2::splat(UNITS.recip()))),
				spread_method,
				stops,
				anti_alias: true,
			}
			.into()
		}
	};
	Some((paint, NormalizedF32::ONE))
}

/// The krilla path for a kurbo path, or `None` for one without any segments.
fn to_krilla_path(path: &BezPath) -> Option<krilla::geom::Path> {
	let mut builder = PathBuilder::new();
	for element in path.elements() {
		match *element {
			PathEl::MoveTo(point) => builder.move_to(point.x as f32, point.y as f32),
			PathEl::LineTo(point) => builder.line_to(point.x as f32, point.y as f32),
			PathEl::QuadTo(control, point) => builder.quad_to(control.x as f32, control.y as f32, point.x as f32, point.y as f32),
			PathEl::CurveTo(control_1, control_2, point) => builder.cubic_to(control_1.x as f32, control_1.y as f32, control_2.x as f32, control_2.y as f32, point.x as f32, point.y as f32),
			PathEl::ClosePath => builder.close(),
		}
	}
	builder.finish()
}

fn to_krilla_stroke(stroke: &Stroke, paint: krilla::paint::Paint, opacity: NormalizedF32) -> krilla::paint::Stroke {
	let line_cap = match stroke.start_cap {
		kurbo::Cap::Butt => LineCap::Butt,
		kurbo::Cap::Round => LineCap::Round,
		kurbo::Cap::Square => LineCap::Square,
	};
	let line_join = match stroke.join {
		kurbo::Join::Miter => LineJoin::Miter,
		kurbo::Join::Bevel => LineJoin::Bevel,
		kurbo::Join::Round => LineJoin::Round,
	};
	let dash = (!stroke.dash_pattern.is_empty()).then(|| StrokeDash {
		array: stroke.dash_pattern.iter().map(|length| length.max(0.) as f32).collect(),
		offset: stroke.dash_offset as f32,
	});

	krilla::paint::Stroke {
		paint,
		width: stroke.width as f32,
		miter_limit: stroke.miter_limit as f32,
		line_cap,
		line_join,
		opacity,
		dash,
	}
}

/// The krilla image of a raster's straight-alpha pixels, or `None` for one without any.
fn to_krilla_image(image: &Image) -> Option<krilla::image::Image> {
	if image.data.is_empty() {
		return None;
	}
	let (pixels, width, height) = image.to_flat_u8();
	Some(krilla::image::Image::from_rgba8(pixels, width, height))
}

/// The PDF blend mode for a blend mode, or `None` for one the PDF format lacks.
fn to_krilla_blend_mode(blend_mode: BlendMode) -> Option<krilla::blend::BlendMode> {
	use krilla::blend::BlendMode as PdfBlendMode;

	Some(match blend_mode {
		BlendMode::Normal => PdfBlendMode::Normal,
		BlendMode::Multiply => PdfBlendMode::Multiply,
		BlendMode::Screen => PdfBlendMode::Screen,
		BlendMode::Overlay => PdfBlendMode::Overlay,
		BlendMode::Darken => PdfBlendMode::Darken,
		BlendMode::Lighten => PdfBlendMode::Lighten,
		BlendMode::ColorDodge => PdfBlendMode::ColorDodge,
		BlendMode::ColorBurn => PdfBlendMode::ColorBurn,
		BlendMode::HardLight => PdfBlendMode::HardLight,
		BlendMode::SoftLight => PdfBlendMode::SoftLight,
		BlendMode::Difference => PdfBlendMode::Difference,
		BlendMode::Exclusion => PdfBlendMode::Exclusion,
		BlendMode::Hue => PdfBlendMode::Hue,
		BlendMode::Saturation => PdfBlendMode::Saturation,
		BlendMode::Color => PdfBlendMode::Color,
		BlendMode::Luminosity => PdfBlendMode::Luminosity,
		_ => return None,
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::list::{ATTR_BACKGROUND, ATTR_BLEND_MODE, ATTR_CLIPPING_MASK, ATTR_DIMENSIONS, ATTR_FONT_SIZE, ATTR_GRADIENT_SPREAD, ATTR_LOCATION, ATTR_OPACITY, ATTR_TRANSFORM};
	use core_types::uuid::NodeId;
	use graphic_types::appearance::{CoverPlacement, stamp_coverage};
	use graphic_types::raster_types::PixelGrid;
	use graphic_types::vector_types::gradient::{Gradient, GradientModel};
	use graphic_types::vector_types::vector::style::{Stroke as VectorStroke, StrokeAlign};
	use graphic_types::{Coverage, Graphic, Vector};

	fn solid(color: Color) -> Graphic {
		Graphic::ColorList(List::new_from_element(color))
	}

	/// A vector item of `shape` filled with `paint`.
	fn filled_vector(shape: impl Shape, paint: Graphic) -> Item<Vector> {
		let mut item = Vector::item_from_bezpath(&shape.to_path(kurbo::DEFAULT_ACCURACY));
		stamp_coverage(&mut item, Coverage::new_fill(), paint, CoverPlacement::Above);
		item
	}

	fn vector_graphic(item: Item<Vector>) -> Item<Graphic> {
		Item::new_from_element(Graphic::Vector(Box::new(item)))
	}

	/// A gradient-filled rectangle with a stroke aligned inside it, under a line of text with the given stroke.
	fn text_and_shape(text_stroke: Option<VectorStroke>) -> List<Graphic> {
		let gradient = Item::new_from_element(Gradient::from(vec![Color::from_rgbaf32_unchecked(1., 0.5, 0., 1.), Color::from_rgbaf32_unchecked(0., 0.3, 1., 1.)]))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale_angle_translation(DVec2::new(180., 80.), 0., DVec2::new(10., 10.)));
		let mut rectangle = filled_vector(Rect::new(10., 10., 190., 90.), Graphic::Gradient(gradient));
		let outline = VectorStroke {
			weight: 4.,
			align: StrokeAlign::Inside,
			..Default::default()
		};
		stamp_coverage(&mut rectangle, Coverage::new_stroke(&outline), solid(Color::BLACK), CoverPlacement::Above);

		let mut text = Item::new_from_element("Hello PDF".to_string())
			.with_attribute(ATTR_FONT_SIZE, 30.)
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(20., 30.)));
		stamp_coverage(&mut text, Coverage::new_fill(), solid(Color::WHITE), CoverPlacement::Above);
		if let Some(stroke) = text_stroke {
			stamp_coverage(&mut text, Coverage::new_stroke(&stroke), solid(Color::BLACK), CoverPlacement::Above);
		}

		let mut content = List::new();
		content.push(vector_graphic(rectangle));
		content.push(Item::new_from_element(Graphic::Text(text)));
		content
	}

	/// A red circle that the blue square drawn after it is clipped to.
	fn clipped_square() -> List<Graphic> {
		let masker = filled_vector(kurbo::Circle::new((100., 50.), 40.), solid(Color::from_rgbaf32_unchecked(1., 0., 0., 1.)));
		let clipped = filled_vector(Rect::new(0., 0., 200., 100.), solid(Color::from_rgbaf32_unchecked(0., 0., 1., 1.))).with_attribute(ATTR_CLIPPING_MASK, true);

		let mut content = List::new();
		content.push(vector_graphic(masker));
		content.push(vector_graphic(clipped));
		content
	}

	fn render(content: &(impl Render + ?Sized), size: DVec2, render_params: &RenderParams) -> Vec<u8> {
		let page = PdfPage::new(size, DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		render_pdf_document(content, &page, render_params, &mut ()).expect("the PDF is written")
	}

	/// A PDF of what `draw` draws on one page, with its content uncompressed.
	fn draw_on_page(page: &PdfPage, images: &mut dyn PdfImages, draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Vec<u8> {
		let mut document = krilla::Document::new_with(krilla::SerializeSettings {
			compress_content_streams: false,
			..Default::default()
		});
		let mut state = DocumentState {
			fonts: RefCell::new(HashMap::new()),
			left_out: BTreeSet::new(),
			images,
			page: *page,
			embeds_fonts: false,
		};

		let mut pdf_page = document.start_page_with(PageSettings::new(Size::from_wh(page.size.x as f32, page.size.y as f32).unwrap()));
		let mut surface = pdf_page.surface();
		surface.push_transform(&to_krilla_transform(page.transform));
		let mut backend = PdfBackend::new(&mut surface, &mut state);
		draw(&mut backend);
		backend.end_pushed();
		surface.pop();
		surface.finish();
		pdf_page.finish();
		document.finish().expect("the PDF is written")
	}

	fn count(haystack: &[u8], needle: &[u8]) -> usize {
		haystack.windows(needle.len()).filter(|window| *window == needle).count()
	}

	/// The render parameters of an export keeping its text as text.
	fn keeping_text() -> RenderParams {
		RenderParams {
			embed_fonts: true,
			..Default::default()
		}
	}

	#[test]
	fn pages_are_sized_in_points_by_96_pixels_per_inch() {
		let pdf = render(&clipped_square(), DVec2::new(816., 1056.), &RenderParams::default());

		assert_eq!(count(&pdf, b"/MediaBox[0 0 612 792]"), 1, "US Letter in the document's pixels is US Letter on paper");
	}

	#[test]
	fn endless_shapes_end_far_past_the_page() {
		let mut band = BezPath::new();
		band.move_to((f64::NEG_INFINITY, 20.));
		band.line_to((f64::INFINITY, 20.));
		band.line_to((f64::INFINITY, 40.));
		band.line_to((f64::NEG_INFINITY, 40.));
		band.close_path();
		let mut line = BezPath::new();
		line.move_to((0., 60.));
		line.line_to((f64::INFINITY, 60.));

		let page = PdfPage::new(DVec2::splat(100.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		let mut images = ();
		let pdf = draw_on_page(&page, &mut images, &mut |backend| {
			backend.fill(&band, DAffine2::IDENTITY, &Paint::Solid(Color::BLACK));
			backend.stroke(&StrokedPath::Uncached(&line), &Stroke::new(2.), DAffine2::IDENTITY, &Paint::Solid(Color::BLACK));
		});

		let text = String::from_utf8_lossy(&pdf);
		assert!(text.contains("-13333.333 20 m 13333.333 20 l 13333.333 40 l -13333.333 40 l\nh\nf"), "the band is filled: {text}");
		assert!(text.contains("0 60 m 13337.333 60 l\nS"), "the line is stroked: {text}");
		assert!(!text.contains("inf") && !text.contains("NaN"), "{text}");
	}

	#[test]
	fn text_stays_embedded_glyphs_unless_the_export_asks_for_outlines() {
		let text = text_and_shape(Some(VectorStroke { weight: 1., ..Default::default() }));
		let pdf = render(&text, DVec2::new(200., 100.), &keeping_text());

		assert!(pdf.starts_with(b"%PDF-"), "the document is a PDF");
		assert!(count(&pdf, b"/FontFile") > 0, "the text's font is embedded");
		assert!(count(&pdf, b"/ToUnicode") > 0, "the text maps back to its characters, so it can be selected");

		let outlined = render(&text, DVec2::new(200., 100.), &RenderParams::default());
		assert_eq!(count(&outlined, b"/FontFile"), 0, "text exported as outlines embeds no font");
	}

	#[test]
	fn text_it_cant_keep_as_glyphs_is_drawn_as_outlines() {
		let dashed = VectorStroke {
			weight: 1.,
			dash_lengths: vec![2., 1.],
			..Default::default()
		};
		let pdf = render(&text_and_shape(Some(dashed)), DVec2::new(200., 100.), &keeping_text());

		assert_eq!(count(&pdf, b"/FontFile"), 0, "dashed text strokes are drawn as outlines, without embedding the font");
	}

	#[test]
	fn aligned_strokes_are_clipped_rather_than_masked() {
		let pdf = render(&text_and_shape(None), DVec2::new(200., 100.), &RenderParams::default());

		assert_eq!(count(&pdf, b"/SMask"), 0, "the inside stroke is clipped to the rectangle, without a soft mask");
	}

	#[test]
	fn content_is_clipped_to_the_masker_before_it() {
		let pdf = render(&clipped_square(), DVec2::new(200., 100.), &RenderParams::default());

		assert!(count(&pdf, b"/SMask") > 0, "the clipped square is drawn within a soft mask of the circle");
	}

	#[test]
	fn shapes_are_filled_with_images() {
		let image = Image::new(PixelGrid::new(4, 4, Color::from_rgbaf32_unchecked(0., 1., 0., 1.)));
		let paint = Graphic::ImageList(List::new_from_item(
			Item::new_from_element(image).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(100.))),
		));
		let content = List::new_from_item(vector_graphic(filled_vector(kurbo::Circle::new((50., 50.), 40.), paint)));

		let pdf = render(&content, DVec2::new(100., 100.), &RenderParams::default());
		assert!(count(&pdf, b"/Subtype/Image") > 0, "the image filling the circle is embedded");
	}

	#[test]
	fn each_artboard_is_a_bookmarked_page() {
		let artboard = |layer: u64, location: DVec2, dimensions: DVec2, content: List<Graphic>| {
			Item::new_from_element(Artboard::new(content))
				.with_attribute(ATTR_LOCATION, location)
				.with_attribute(ATTR_DIMENSIONS, dimensions)
				.with_attribute(ATTR_BACKGROUND, Color::WHITE)
				.with_attribute(ATTR_EDITOR_LAYER_PATH, NodeIdPath::from(vec![NodeId(1), NodeId(layer)]))
		};
		let mut artboards = List::new();
		artboards.push(artboard(10, DVec2::ZERO, DVec2::new(200., 100.), clipped_square()));
		artboards.push(artboard(20, DVec2::new(300., 0.), DVec2::new(100., 300.), List::new()));
		artboards.push(artboard(30, DVec2::ZERO, DVec2::new(0., 100.), List::new()));

		let render_params = RenderParams {
			artboards_as_pages: true,
			export_metadata: Some(Arc::new(graphene_application_io::ExportMetadata {
				title: "Poster".to_string(),
				artboard_names: vec![(NodeId(10), "Front".to_string()), (NodeId(20), "Back".to_string())],
				..Default::default()
			})),
			..Default::default()
		};
		let pdf = render(&artboards, DVec2::new(400., 300.), &render_params);

		assert_eq!(count(&pdf, b"/Type/Page") - count(&pdf, b"/Type/Pages"), 2, "each artboard with any area is a page");
		let position = |needle: &[u8]| pdf.windows(needle.len()).position(|window| window == needle);
		let (top_page, bottom_page) = (position(b"/MediaBox[0 0 75 225]"), position(b"/MediaBox[0 0 150 75]"));
		assert!(top_page.is_some() && top_page < bottom_page, "the artboard on top comes first: {top_page:?} {bottom_page:?}");
		assert!(count(&pdf, b"Front") > 0 && count(&pdf, b"Back") > 0, "each page is bookmarked by its artboard's name");
		assert!(count(&pdf, b"Poster") > 0, "the document is titled");
	}

	#[test]
	fn pages_print_at_the_size_their_pixels_per_inch_give_them() {
		let artboard = Item::new_from_element(Artboard::new(List::new())).with_attribute(ATTR_DIMENSIONS, DVec2::new(600., 300.));
		let artboards = List::new_from_item(artboard);

		// Two inches by one, on one page of all the content or on the artboard's own
		let page = PdfPage::new(DVec2::new(600., 300.), DAffine2::IDENTITY, 1., 300.);
		for artboards_as_pages in [false, true] {
			let render_params = RenderParams {
				artboards_as_pages,
				..Default::default()
			};
			let pdf = render_pdf_document(&artboards, &page, &render_params, &mut ()).expect("the PDF is written");
			assert_eq!(count(&pdf, b"/MediaBox[0 0 144 72]"), 1, "artboards as pages: {artboards_as_pages}");
		}

		let usual_page = PdfPage::new(DVec2::new(600., 300.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		assert_eq!(page.raster_scale, usual_page.raster_scale, "images keep their resolution on paper");
	}

	#[test]
	fn pages_are_bookmarked_only_if_every_artboard_is_named() {
		// The layer of each page's artboard, or `None` for one made by a node without a layer
		let bookmarks = |layers: &[Option<u64>], names: &[(u64, &str)]| {
			let mut artboards = List::new();
			for layer in layers {
				let artboard = Item::new_from_element(Artboard::new(List::new()));
				artboards.push(match layer {
					Some(layer) => artboard.with_attribute(ATTR_EDITOR_LAYER_PATH, NodeIdPath::from(vec![NodeId(1), NodeId(*layer)])),
					None => artboard,
				});
			}
			let metadata = graphene_application_io::ExportMetadata {
				artboard_names: names.iter().map(|(layer, name)| (NodeId(*layer), name.to_string())).collect(),
				..Default::default()
			};
			bookmark_names(&artboards, 0..layers.len(), &metadata)
		};

		assert!(bookmarks(&[Some(10), Some(20), None], &[]).is_empty(), "no artboard is named");
		assert!(bookmarks(&[Some(10), Some(20)], &[(10, "Front")]).is_empty(), "a layer is unnamed");
		assert!(bookmarks(&[Some(10), None], &[(10, "Front")]).is_empty(), "an artboard has no layer to name it");
		assert!(bookmarks(&[Some(10)], &[(10, "Front")]).is_empty(), "there's a single page");
		assert_eq!(bookmarks(&[Some(10), Some(20)], &[(10, "Front"), (20, "Back")]), ["Front", "Back"]);
		assert_eq!(bookmarks(&[Some(10), Some(20), Some(10)], &[(10, "Poster"), (20, "Back")]), ["Poster 1", "Back", "Poster 2"]);
	}

	/// Gives a solid image for each one asked for, noting their sizes.
	#[derive(Default)]
	struct SolidImages(Vec<UVec2>);

	impl PdfImages for SolidImages {
		fn image(&mut self, size: UVec2, _view: DAffine2, _draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Option<Image> {
			self.0.push(size);
			Some(Image::new(PixelGrid::new(size.x, size.y, Color::BLACK)))
		}
	}

	#[test]
	fn a_layer_blending_in_a_mode_pdf_lacks_is_the_only_image_in_its_group() {
		let square = |offset: f64, blend_mode: BlendMode| {
			let square = filled_vector(Rect::new(offset, offset, offset + 10., offset + 10.), solid(Color::RED)).with_attribute(ATTR_BLEND_MODE, blend_mode);
			vector_graphic(square)
		};
		let render = |upper_mode: BlendMode, nested: bool| {
			let mut content = List::new();
			content.push(square(0., BlendMode::Normal));
			content.push(square(5., upper_mode));
			if nested {
				content = List::new_from_item(Item::new_from_element(Graphic::GraphicList(content)).with_attribute(ATTR_OPACITY, 0.5_f64));
			}

			let mut images = SolidImages::default();
			let page = PdfPage::new(DVec2::splat(96.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
			let pdf = render_pdf_document(&content, &page, &RenderParams::default(), &mut images).expect("the PDF is written");
			assert!(pdf.starts_with(b"%PDF-"));
			images.0
		};

		// Multiply is the PDF's own, while Linear Burn takes the GPU's render of what lies beneath and of the two blended, both as big as the square
		assert_eq!(render(BlendMode::Multiply, false).len(), 0);
		for nested in [false, true] {
			let images = render(BlendMode::LinearBurn, nested);
			assert_eq!(images.len(), 2, "nested: {nested}");
			assert_eq!(images[0], images[1]);
			assert!(images[0].x < 15 * 300 / 96, "only the blended square is rendered: {:?}", images[0]);
		}
	}

	#[test]
	fn images_of_text_strokes_cover_the_whole_stroke() {
		use core_types::{ATTR_GRADIENT_END_CURVATURE, ATTR_GRADIENT_MODEL, ATTR_GRADIENT_START_CURVATURE};
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		// PDF has no shading for Apollonian circles
		let gradient = Item::new_from_element(Gradient::from(vec![Color::RED, Color::BLUE]))
			.with_attribute(ATTR_GRADIENT_START_CURVATURE, radius_curvature(0.6))
			.with_attribute(ATTR_GRADIENT_END_CURVATURE, radius_curvature(0.3))
			.with_attribute(ATTR_GRADIENT_MODEL, GradientModel::Apollonian)
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(50.)));
		let stroke = VectorStroke { weight: 100., ..Default::default() };
		let mut text = Item::new_from_element("i".to_string())
			.with_attribute(ATTR_FONT_SIZE, 20.)
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(200.)));
		stamp_coverage(&mut text, Coverage::new_stroke(&stroke), Graphic::Gradient(gradient), CoverPlacement::Above);

		let mut images = SolidImages::default();
		let page = PdfPage::new(DVec2::splat(400.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		let content = List::new_from_element(Graphic::Text(text));
		render_pdf_document(&content, &page, &keeping_text(), &mut images).expect("the PDF is written");

		assert_eq!(images.0.len(), 1, "the stroke is one image");
		assert!(images.0[0].x >= 100 * 300 / 96, "the image is at least as wide as the stroke: {:?}", images.0[0]);
	}

	#[test]
	fn linear_gradients_collapsed_to_a_point_paint_nothing() {
		for spread in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
			for length in [0., 1e-7] {
				let gradient = Item::new_from_element(Gradient::from(vec![Color::RED, Color::BLUE]))
					.with_attribute(ATTR_GRADIENT_SPREAD, spread)
					.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(length)));
				let content = List::new_from_item(vector_graphic(filled_vector(Rect::new(0., 0., 50., 50.), Graphic::Gradient(gradient))));

				let pdf = render(&content, DVec2::splat(100.), &RenderParams::default());
				assert!(pdf.starts_with(b"%PDF-"), "{spread:?} at a length of {length}");
			}
		}
	}

	#[test]
	fn linear_gradients_collapsed_along_their_lines_still_paint() {
		let gradient = Item::new_from_element(Gradient::from(vec![Color::RED, Color::BLUE])).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(50., 0.)));
		let content = List::new_from_item(vector_graphic(filled_vector(Rect::new(0., 0., 50., 50.), Graphic::Gradient(gradient))));

		let pdf = render(&content, DVec2::splat(100.), &RenderParams::default());
		assert!(count(&pdf, b"/ShadingType 2") > 0, "the lines are a shading");
	}

	#[test]
	fn curved_gradients_stay_vectors() {
		use core_types::{ATTR_GRADIENT_END_CURVATURE, ATTR_GRADIENT_START_CURVATURE};
		use graphic_types::vector_types::gradient_standard::radius_curvature;

		let gradient = Item::new_from_element(Gradient::from(vec![Color::RED, Color::BLUE]))
			.with_attribute(ATTR_GRADIENT_START_CURVATURE, radius_curvature(0.2))
			.with_attribute(ATTR_GRADIENT_END_CURVATURE, radius_curvature(0.6))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(50.)));
		let content = List::new_from_item(vector_graphic(filled_vector(Rect::new(0., 0., 50., 50.), Graphic::Gradient(gradient))));

		let mut images = SolidImages::default();
		let page = PdfPage::new(DVec2::splat(100.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		let pdf = render_pdf_document(&content, &page, &RenderParams::default(), &mut images).expect("the PDF is written");
		assert!(images.0.is_empty(), "the GPU renders no image");
		assert!(count(&pdf, b"/ShadingType 3") > 0, "the circles are a shading");
	}

	#[test]
	fn effects_are_drawn_as_images_at_the_export_resolution() {
		let shadow = graphic_types::EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::default(),
			angle: 180.,
			distance: 4.,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: true,
		};
		let mut square = filled_vector(Rect::new(0., 0., 10., 10.), solid(Color::WHITE));
		graphic_types::stamp_effect(&mut square, graphic_types::Effect::new(&shadow));

		let mut images = SolidImages::default();
		let page = PdfPage::new(DVec2::splat(72.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		let pdf = render_pdf_document(&List::new_from_item(vector_graphic(square)), &page, &RenderParams::default(), &mut images).expect("the PDF is written");

		assert_eq!(images.0.len(), 1, "the square with its shadow is one image");
		assert!(images.0[0].x > 10 * 300 / 96, "the image has the resolution of 300 DPI: {:?}", images.0[0]);
		assert!(count(&pdf, b"/Subtype/Image") > 0, "the image is embedded");
	}
}
