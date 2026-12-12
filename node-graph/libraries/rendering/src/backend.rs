use core_types::blending::BlendMode;
use core_types::color::Color;
use core_types::math::quad::Quad;
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::effects::EffectCapture;
use graphic_types::generator::GeneratorPattern;
use graphic_types::raster_types::{CPU, Raster, Texture};
use graphic_types::vector_types::gradient_standard::GradientShape;
use graphic_types::vector_types::vector::PlacedContours;
use graphic_types::{Adjustment, Effects};
use kurbo::{BezPath, Rect, Shape, Stroke, StrokeOpts};
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;
use vector_types::gradient::GradientSpread;
use vello_gpu::peniko::{self, Fill};

/// A target the render traversal draws into, with each operation naming what it draws rather than how a particular backend composites it.
pub trait RenderBackend {
	/// The pixels the backend draws onto, or `None` for resolution-independent output.
	fn pixel_grid(&self) -> Option<PixelGrid>;

	/// The area of the document the output shows, in the document's space, or `None` if it has no edges.
	fn visible_area(&self) -> Option<[DVec2; 2]> {
		let PixelGrid { view, size } = self.pixel_grid()?;
		Some((view.inverse() * Quad::from_box([DVec2::ZERO, size.as_dvec2()])).bounding_box())
	}

	/// The tolerance a stroke drawn with `transform` is expanded into its outline at, so the outline fills like the backend's own stroke.
	fn stroke_tolerance(&self, transform: DAffine2) -> f64 {
		let view = self.pixel_grid().map_or(DAffine2::IDENTITY, |grid| grid.view);
		stroke_tolerance(view * transform)
	}

	/// Whether inside and outside aligned strokes are clipped to their side of the path, rather than masked by the fill.
	fn clips_aligned_strokes(&self) -> bool {
		false
	}

	/// Fills a path given in the space of `transform` by the nonzero rule.
	fn fill(&mut self, path: &BezPath, transform: DAffine2, paint: &Paint);

	/// Strokes a path given in the space of `transform`, by default by filling its outline expanded at [`Self::stroke_tolerance`].
	fn stroke(&mut self, path: &StrokedPath, stroke: &Stroke, transform: DAffine2, paint: &Paint) {
		let outline = path.outline(stroke, self.stroke_tolerance(transform));
		self.fill(&outline, transform, paint);
	}

	/// Fills everything, as content without bounds (like a color or gradient layer) paints, with the paint placed in the space of the drawn content.
	fn fill_everywhere(&mut self, paint: &Paint);

	/// Whether [`Self::glyphs`] can draw `run`, without which its text is drawn as outlines.
	fn draws_glyphs(&self, run: &GlyphRun) -> bool;

	/// Draws a run of glyphs positioned in the space of `transform`.
	fn glyphs(&mut self, run: &GlyphRun, mode: GlyphPaintMode, transform: DAffine2, paint: &Paint);

	/// Draws a CPU raster's pixels with `adjustments` carried out on them, from the origin to its width and height, placed by `transform`.
	fn raster(&mut self, raster: Raster<CPU>, adjustments: Vec<Adjustment>, transform: DAffine2);

	/// Draws a GPU texture's pixels, from the origin to its width and height, placed by `transform`.
	fn texture(&mut self, texture: Texture, transform: DAffine2);

	/// Draws a generator's pattern, whose own space `transform` places, wherever it shows.
	fn generator(&mut self, pattern: &GeneratorPattern, transform: DAffine2);

	/// Begins an isolated group that blends onto what lies beneath once [`Self::pop`] ends it, clipped to `bounds`, or unbounded for `None`.
	fn push_group(&mut self, opacity: f32, blend_mode: BlendMode, bounds: Option<GroupBounds>);

	/// Clips what follows to a path given in the space of `transform`, filled by `fill_rule`, until [`Self::pop`].
	fn push_clip(&mut self, path: &BezPath, transform: DAffine2, fill_rule: Fill);

	/// Ends the most recent group or clip.
	fn pop(&mut self);

	/// Draws what `content` draws within `bounds` (or everywhere for `None`), masked by the alpha of what `mask` draws, or by its inverse if `inverted`.
	fn masked(&mut self, bounds: Option<GroupBounds>, inverted: bool, mask: &mut dyn FnMut(&mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend));

	/// Draws what `draw` draws placed by `placement`, as content with its own document space and nothing beneath it to read.
	fn draw_placed(&mut self, placement: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend));

	/// Draws what `content` draws through an effects group. `draw_paint` draws each of the effects' drawn paints by its index among them.
	fn effects(&mut self, group: &EffectsGroup, draw_paint: &mut dyn FnMut(usize, &mut dyn RenderBackend), content: &mut dyn FnMut(&mut dyn RenderBackend));

	/// Has the next effects group output the coverage `capture` names in place of its result.
	fn capture_next_effects(&mut self, _capture: EffectCapture) {}

	/// The coverage the next effects group was to output, which it then won't.
	fn take_effect_capture(&mut self) -> Option<EffectCapture> {
		None
	}
}

/// The pixels a backend draws onto, and where the document lies on them.
#[derive(Clone, Copy, Debug)]
pub struct PixelGrid {
	pub view: DAffine2,
	pub size: UVec2,
}

/// A path to stroke, which reuses the stroke outlines cached with the geometry it comes from.
#[derive(Clone, Copy)]
pub enum StrokedPath<'a> {
	Cached(&'a PlacedContours),
	Uncached(&'a BezPath),
}

impl StrokedPath<'_> {
	pub fn path(&self) -> &BezPath {
		match self {
			Self::Cached(contours) => contours.path(),
			Self::Uncached(path) => path,
		}
	}

	/// The filled outline of `stroke` around the path, expanded at `tolerance`.
	pub fn outline(&self, stroke: &Stroke, tolerance: f64) -> Arc<BezPath> {
		match self {
			Self::Cached(contours) => contours.stroke_outline(stroke, tolerance),
			Self::Uncached(path) => Arc::new(kurbo::stroke(path.iter(), stroke, &StrokeOpts::default(), tolerance)),
		}
	}
}

/// An area in the space `transform` maps from.
#[derive(Clone, Copy, Debug)]
pub struct GroupBounds<'a> {
	pub transform: DAffine2,
	pub area: GroupArea<'a>,
}

#[derive(Clone, Copy, Debug)]
pub enum GroupArea<'a> {
	Rect(Rect),
	/// The area a path covers by the nonzero rule.
	Path(&'a BezPath),
}

impl GroupBounds<'_> {
	/// A rectangle in the document's space.
	pub fn in_document(rect: Rect) -> Self {
		Self::rect(DAffine2::IDENTITY, rect)
	}

	/// A rectangle in the space `transform` maps from.
	pub fn rect(transform: DAffine2, rect: Rect) -> Self {
		Self {
			transform,
			area: GroupArea::Rect(rect),
		}
	}
}

impl<'a> GroupBounds<'a> {
	/// The area a path covers in the space `transform` maps from.
	pub fn path(transform: DAffine2, path: &'a BezPath) -> Self {
		Self {
			transform,
			area: GroupArea::Path(path),
		}
	}

	/// The area as a path in the space `transform` maps from.
	pub fn area_path(&self) -> Cow<'a, BezPath> {
		match self.area {
			GroupArea::Rect(rect) => Cow::Owned(rect.to_path(kurbo::DEFAULT_ACCURACY)),
			GroupArea::Path(path) => Cow::Borrowed(path),
		}
	}
}

/// What a shape is painted with, placed in the space the shape's transform maps into.
#[derive(Clone, Debug)]
pub enum Paint {
	Solid(Color),
	Gradient(Box<GradientPaint>),
}

/// A gradient ramp laid out in gradient space by its shape, like along the line from the origin along +X to 1 for linear, or the unit circle about the origin for radial.
#[derive(Clone, Debug)]
pub struct GradientPaint {
	pub shape: GradientShape,
	/// Each sample's position, straight-alpha color, and original midpoint, painting solid black if empty.
	pub samples: Vec<(f64, Color, Option<f64>)>,
	/// How the ramp continues past its ends. A clearing spread arrives as transparent guard stops, so it extends like a padded one.
	pub spread: GradientSpread,
	/// Places gradient space in the space the drawn shape's transform maps into.
	pub transform: DAffine2,
}

/// The font and styling shared by the glyphs of one glyph run.
pub struct GlyphRun<'a> {
	pub font: &'a peniko::FontData,
	pub font_size: f32,
	/// The variation coordinates of a variable font, empty for its default instance.
	pub normalized_coords: &'a [i16],
	/// Places each glyph's outline relative to its origin, like a skew for faux italics.
	pub glyph_transform: DAffine2,
	pub glyphs: &'a [glifo::Glyph],
	/// The text the glyphs show.
	pub text: &'a str,
	/// The range of `text` each glyph shows, or empty if the glyphs can't be traced back to it.
	pub text_ranges: &'a [Range<usize>],
}

/// Whether a glyph run's outlines are filled or stroked.
#[derive(Clone, Copy)]
pub enum GlyphPaintMode<'a> {
	Fill,
	Stroke(&'a Stroke),
}

/// An effects group: content with effects carried out in their `effect_space`, placed in the space of the drawn content.
pub struct EffectsGroup<'a> {
	pub effects: &'a Effects,
	/// Fades the content but not the shadows and glows cast from it.
	pub fill: f32,
	pub opacity: f32,
	pub blend_mode: BlendMode,
	/// Whether the effects blend by their own modes onto what lies beneath, rather than flattening into the content's image.
	pub layered: bool,
	/// Bounds the content in the document's space, or `None` if it's endless.
	pub bounds: Option<Rect>,
	pub effect_space: DAffine2,
	/// Places the unit square on the content's bounds, with how far the content already paints past it, for effects relative to its extent.
	pub frame: Option<(DAffine2, f64)>,
}

/// The tolerance a stroke drawn with `transform` onto pixels is expanded at, matching `vello_common::flatten::stroke`, including its use of the diagonal coefficients as the scale.
pub fn stroke_tolerance(transform: DAffine2) -> f64 {
	const TOLERANCE: f64 = 0.25;
	let (a, d) = (transform.matrix2.x_axis.x, transform.matrix2.y_axis.y);
	TOLERANCE / a.abs().max(d.abs()).max(1.)
}
