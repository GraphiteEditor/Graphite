//! Resolves an effects group at the output's full resolution over the pixels it shows, when the effects read from more pixels around them than fit at that resolution.

use super::EffectsPass;
use crate::WgpuPipelineCache;
use core_types::NodeError;
use core_types::blending::BlendMode;
use glam::{DAffine2, DMat2, DVec2, UVec2};
use graphic_types::effects::{bevel_span, grow_and_tent};
use graphic_types::resampling::EffectFrame;
use graphic_types::{BevelTechnique, EffectOperation, GlowSource, GlowTechnique, Graphic};
use raster_kernels::adjustments::preserves_alpha;
use raster_types::{GPU, Raster};
use std::cell::RefCell;

/// Renders each of the effects' drawn paints, by its index among them, into a straight-alpha raster over a pass's pixels.
pub type RenderPaint<'p> = dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError> + 'p;

/// Renders the content into a raster of the given size, in the channels the kernels work with, as Vello GPU renders it,
/// placed by the given map from the fine pixels into its own.
pub type RenderContent<'p> = dyn FnMut(UVec2, DAffine2) -> Result<Raster<GPU>, NodeError> + 'p;

/// The fields a pass records, each with its kind, in the order it reads them.
pub(super) type Fields = Vec<(FieldKind, Raster<GPU>)>;

/// The kinds of fields reaching far across the content, which a pass over coarse pixels records for one over fine pixels to resolve the same effect from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
	/// The content's silhouette, or the area outside it, cast by an offset, as the distance to its edge [`raster_kernels::effects::SeedDistance`] gives.
	Silhouette,
	/// The distance from each pixel to the edge of the nearest seed of a jump flood, as [`raster_kernels::effects::SeedDistance`] gives it.
	Distance,
	/// A coverage softened by a tent, as shadows, glows, and bevels soften theirs.
	Softened,
}

/// The fields a pass over coarse pixels recorded while carrying out an effect, which a pass over fine pixels carrying out the same effect takes in place of
/// those reaching farther than it can trust what it holds, sampling them finely, so all it does with them happens at its own resolution.
pub(super) struct Replay {
	fields: RefCell<Fields>,
	/// Places the fine pixels among the coarse ones.
	pub(super) to_coarse: DAffine2,
	/// How far, in fine pixels, the fine pass can reach and still find everything it would around the pixels shown.
	pub(super) trust: f64,
}

impl Replay {
	/// The next recorded field of the `kind`, in the order the coarse pass recorded them, which is the order the same effect asks for them.
	pub(super) fn take(&self, kind: FieldKind) -> Option<Raster<GPU>> {
		let mut fields = self.fields.borrow_mut();
		let index = fields.iter().position(|(recorded, _)| *recorded == kind)?;
		Some(fields.remove(index).1)
	}

	/// How many fine pixels a coarse one spans.
	pub(super) fn scale(&self) -> f64 {
		1. / self.to_coarse.matrix2.determinant().abs().sqrt()
	}
}

/// The coarse pixels holding everything an effects group's effects read, which only the effects that change the content itself, or that cast from it once one has, need.
pub struct CoarseGrid {
	pub size: UVec2,
	/// Maps the effects' lengths onto these pixels.
	pub lengths_to_pixels: DMat2,
	/// Where the content's origin lies among these pixels.
	pub content_origin: DVec2,
	/// The content's extent among these pixels.
	pub frame: Option<EffectFrame>,
}

/// The pixels an effects group shows, at the output's full resolution, for when the pixels its effects read from are coarser.
pub struct FineGrid<'p> {
	/// The content rendered over the pixels shown and a margin around them, in the channels the kernels work with, as Vello GPU renders it.
	pub content: Raster<GPU>,
	/// Maps the effects' lengths onto these pixels.
	pub lengths_to_pixels: DMat2,
	/// Where the content's origin lies among these pixels.
	pub content_origin: DVec2,
	/// The content's extent among these pixels.
	pub frame: Option<EffectFrame>,
	/// Places these pixels among the coarse ones.
	pub to_coarse: DAffine2,
	/// How far past the pixels shown, in these pixels, the content is rendered.
	pub margin: f64,
	/// The most pixels the pixels a shadow or glow is cast over can have.
	pub max_pixels: f64,
	/// The widest side the pixels a shadow or glow is cast over can have.
	pub max_side: u32,
	/// Renders each of the effects' drawn paints over these pixels.
	pub render_paint: &'p mut RenderPaint<'p>,
	pub render_content: &'p mut RenderContent<'p>,
}

/// How an effect is carried out on the fine pixels shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
	/// It reaches no farther than the fine pixels' margin has left, so it's carried out on them as on any.
	InMargin,
	/// A shadow, glow, satin, outline, or bevel reaching farther, cast from the content's own coverage, so its fields are cast over pixels of its own,
	/// as coarse as its softening lets them be, from the content rendered there.
	OwnField,
	/// A shadow, glow, satin, outline, or bevel reaching farther, cast from content an effect before it changed the coverage of, so its fields are cast over the coarse pixels.
	CoarseField,
	/// Any other effect reaching farther, carried out only on the coarse pixels, leaving the fine images as the coarse ones sampled finely, as soft as the coarse pixels make them.
	Coarse,
}

/// The effects of a group carried out over the fine pixels it shows, which give the result, each by its [`Route`].
/// A shadow, glow, satin, outline, or bevel takes the fields reaching farther than the fine pixels can trust from coarser ones, sampled smoothly,
/// so the content's edges, and the sharp edges, contours, grain, and paints of what it casts, all come out at full resolution.
/// The coarse pixels, holding everything the effects read, are rendered and kept in step only as far as an effect still needs them.
pub(super) struct Resolved<'a, 'p> {
	pipeline: &'a WgpuPipelineCache,
	coarse: Option<EffectsPass<'a>>,
	fine: EffectsPass<'a>,
	to_coarse: DAffine2,
	routes: Vec<Route>,
	/// How many of the effects the coarse pixels are kept in step through.
	coarse_through: usize,
	/// The index of the next effect.
	next: usize,
	/// How many of the effects' drawn paints have been rendered before the next effect.
	drawn_paints: usize,
	/// How far the effects carried out on the fine pixels can still reach into their margin, in those pixels, before reading past it.
	margin: f64,
	max_pixels: f64,
	max_side: u32,
	render_paint: &'p mut RenderPaint<'p>,
	render_content: &'p mut RenderContent<'p>,
}

impl<'a, 'p> Resolved<'a, 'p> {
	pub(super) fn new(coarse: CoarseGrid, grid: FineGrid<'p>, operations: &[EffectOperation], fill: f32, pipeline: &'a WgpuPipelineCache) -> Result<Self, NodeError> {
		let fine = EffectsPass::from_premultiplied(grid.content, fill, grid.lengths_to_pixels, pipeline)?
			.with_content_origin(grid.content_origin)
			.with_frame(grid.frame);
		let routes = routes(operations, &fine, grid.margin);
		let coarse_through = routes.iter().rposition(|route| matches!(route, Route::CoarseField | Route::Coarse)).map_or(0, |index| index + 1);

		// Rendered only if an effect needs it
		let coarse = match coarse_through > 0 {
			true => {
				let content = (grid.render_content)(coarse.size, grid.to_coarse)?;
				let pass = EffectsPass::from_premultiplied(content, fill, coarse.lengths_to_pixels, pipeline)?
					.with_content_origin(coarse.content_origin)
					.with_frame(coarse.frame);
				Some(pass)
			}
			false => None,
		};

		Ok(Self {
			pipeline,
			coarse,
			fine,
			to_coarse: grid.to_coarse,
			routes,
			coarse_through,
			next: 0,
			drawn_paints: 0,
			margin: grid.margin,
			max_pixels: grid.max_pixels,
			max_side: grid.max_side,
			render_paint: grid.render_paint,
			render_content: grid.render_content,
		})
	}

	/// Carries out the next effect, with `render_paint` rendering each drawn paint over the coarse pixels.
	pub(super) fn apply(&mut self, operation: &EffectOperation, render_paint: &mut RenderPaint) -> Result<(), NodeError> {
		let index = self.next;
		self.next += 1;
		let route = self.routes[index];

		// Kept in step for the effects after it that need the coarse pixels, recording the fields it reads if the fine pixels resolve it from them
		let mut coarse_fields = None;
		if index < self.coarse_through
			&& let Some(coarse) = &mut self.coarse
		{
			coarse.drawn_paints = self.drawn_paints;
			*coarse.recording.borrow_mut() = (route == Route::CoarseField).then(Vec::new);
			coarse.apply(operation, render_paint)?;
			coarse_fields = coarse.recording.take();
		}

		let replay = match route {
			Route::InMargin => {
				if !operation.changes_nothing() {
					self.margin -= reach_across(operation, &self.fine);
				}
				None
			}
			Route::OwnField => Some(self.own_fields(operation)?),
			Route::CoarseField => coarse_fields.map(|fields| (fields, self.to_coarse)),
			Route::Coarse => {
				if let Some(coarse) = &self.coarse {
					self.drawn_paints = coarse.drawn_paints;
				}
				return self.take_coarse();
			}
		};

		self.fine.drawn_paints = self.drawn_paints;
		self.fine.replay = replay.map(|(fields, to_coarse)| Replay {
			fields: RefCell::new(fields),
			to_coarse,
			trust: self.margin / 2.,
		});
		let result = self.fine.apply(operation, self.render_paint);
		self.fine.replay = None;
		self.drawn_paints = self.fine.drawn_paints;
		result
	}

	/// The fine images of the content with its effects carried out, as [`EffectsPass::finish_layers`] gives them.
	pub(super) fn finish_layers(self, format: wgpu::TextureFormat) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
		self.fine.finish_layers(format)
	}

	/// The straight-alpha raster of the content with its effects carried out over the fine pixels, as [`EffectsPass::finish`] gives it.
	pub(super) fn finish(self) -> Result<Raster<GPU>, NodeError> {
		self.fine.finish()
	}

	/// The fields a shadow, glow, satin, outline, or bevel reads, cast over pixels of its own reaching as far past the fine pixels as it does,
	/// as coarse as its softening lets them be without showing and as the most pixels they can have makes them, with the map from the fine pixels into them.
	fn own_fields(&mut self, operation: &EffectOperation) -> Result<(Fields, DAffine2), NodeError> {
		let fine = &self.fine;
		let reach = reach_across(operation, fine).ceil();
		let extent = fine.size.as_dvec2() + 2. * reach;

		// A field softened across some pixels shows nothing finer than a quarter of that, which its pixels may be as wide as
		let pixel = (softening(operation, fine) / 4.)
			.max((extent.x * extent.y / self.max_pixels).sqrt())
			.max(extent.max_element() / self.max_side as f64)
			.max(1.);
		let size = (extent / pixel).ceil().as_uvec2().max(UVec2::ONE);
		let fine_to_field = DAffine2::from_scale(DVec2::splat(1. / pixel)) * DAffine2::from_translation(DVec2::splat(reach));

		let content = (self.render_content)(size, fine_to_field)?;
		let mut pass = EffectsPass::from_premultiplied(content, 1., fine.lengths_to_pixels / pixel, self.pipeline)?
			.with_content_origin(fine_to_field.transform_point2(fine.content_origin))
			.with_frame(fine.frame.map(|frame| frame.placed(fine_to_field)));

		// Only its fields are kept, which no drawn paint goes into
		*pass.recording.borrow_mut() = Some(Vec::new());
		pass.apply(operation, &mut |_, _| Ok(Raster::default()))?;
		let fields = pass.recording.take().unwrap_or_default();
		Ok((fields, fine_to_field))
	}

	/// Leaves the fine images as the coarse ones sampled finely.
	fn take_coarse(&mut self) -> Result<(), NodeError> {
		let Some(coarse) = &self.coarse else { return Ok(()) };
		let (fine, to_coarse) = (&mut self.fine, self.to_coarse);
		fine.adjustments.clear();
		fine.full = fine.upsample(&coarse.full, to_coarse)?;
		fine.filled = coarse.filled.as_ref().map(|filled| fine.upsample(filled, to_coarse)).transpose()?;
		fine.beneath = (coarse.beneath.iter())
			.map(|(blend_mode, layer)| Ok((*blend_mode, fine.upsample(layer, to_coarse)?)))
			.collect::<Result<_, NodeError>>()?;
		Ok(())
	}
}

/// The route each of the `operations` takes onto the `fine` pass's pixels, with the `margin` around those shown.
fn routes(operations: &[EffectOperation], fine: &EffectsPass, margin: f64) -> Vec<Route> {
	let mut margin = margin;
	let mut coverage_kept = true;

	operations
		.iter()
		.map(|operation| {
			if operation.changes_nothing() {
				return Route::InMargin;
			}

			let reach = reach_across(operation, fine);
			let in_margin = !operation.reads_beyond_reach(fine.frame.is_some()) && reach <= margin;
			let route = match (in_margin, casts_from_content(operation)) {
				(true, _) => {
					margin -= reach;
					Route::InMargin
				}
				(false, true) if coverage_kept => Route::OwnField,
				(false, true) => Route::CoarseField,
				(false, false) => Route::Coarse,
			};
			coverage_kept &= keeps_coverage(operation);
			route
		})
		.collect()
}

/// How far the `operation` reaches along either axis of the `pass`'s pixels.
fn reach_across(operation: &EffectOperation, pass: &EffectsPass) -> f64 {
	let lengths_to_pixels = pass.lengths_to_pixels;
	operation.reach() * lengths_to_pixels.row(0).length().max(lengths_to_pixels.row(1).length())
}

/// Whether the `operation` is a shadow, glow, satin, outline, or bevel, which casts from the content's silhouette without changing its coverage.
fn casts_from_content(operation: &EffectOperation) -> bool {
	matches!(
		operation,
		EffectOperation::DropShadow { .. }
			| EffectOperation::OuterGlow { .. }
			| EffectOperation::InnerShadow { .. }
			| EffectOperation::InnerGlow { .. }
			| EffectOperation::Satin { .. }
			| EffectOperation::Outline { .. }
			| EffectOperation::BevelAndEmboss { .. }
	)
}

/// Whether the `operation` leaves the content's coverage as it is, which the silhouettes of the effects after it are cast from.
fn keeps_coverage(operation: &EffectOperation) -> bool {
	match operation {
		_ if operation.changes_nothing() || casts_from_content(operation) => true,
		EffectOperation::Adjustment(adjustment) => preserves_alpha(adjustment),
		_ => false,
	}
}

/// How many of the `pass`'s pixels a shadow, glow, satin, or bevel softens what it casts across, after any hard edge it draws, or zero for one that keeps a hard edge.
fn softening(operation: &EffectOperation, pass: &EffectsPass) -> f64 {
	let unit = pass.lengths_to_pixels.determinant().abs().sqrt();
	let tent = |size: f64, spread: f64| {
		let (grow, _) = grow_and_tent(size * unit, spread);
		size * unit - grow
	};

	match *operation {
		EffectOperation::DropShadow { size, spread, .. } => tent(size, spread),
		EffectOperation::InnerShadow { size, choke, .. } => tent(size, choke),
		EffectOperation::OuterGlow {
			technique: GlowTechnique::Softer,
			size,
			spread,
			..
		} => tent(size, spread),
		// An edge glow's grain ends sharply at its size
		EffectOperation::InnerGlow {
			technique: GlowTechnique::Softer,
			size,
			choke,
			source,
			noise,
			..
		} if !(source == GlowSource::Edge && noise > 0.) => tent(size, choke),
		EffectOperation::Satin { size, .. } => tent(size, 0.),
		EffectOperation::BevelAndEmboss {
			technique: BevelTechnique::Smooth,
			style,
			size,
			..
		} => tent(bevel_span(size, style), 0.),
		_ => 0.,
	}
}
