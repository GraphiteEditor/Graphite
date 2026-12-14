//! Resolves an effects group at the output's full resolution over the pixels it shows, when the effects read from more pixels around them than fit at that resolution.

use super::EffectsPass;
use core_types::NodeError;
use core_types::blending::BlendMode;
use glam::{DAffine2, DMat2, DVec2};
use graphic_types::resampling::EffectFrame;
use graphic_types::{EffectOperation, Graphic};
use raster_types::{GPU, Raster};
use std::cell::RefCell;

/// Renders each of the effects' drawn paints, by its index among them, into a straight-alpha raster over a pass's pixels.
pub type RenderPaint<'p> = dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError> + 'p;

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
	/// Renders each of the effects' drawn paints, by its index among them, into a straight-alpha raster over these pixels.
	pub render_paint: &'p mut RenderPaint<'p>,
}

/// An effects pass over coarse pixels holding everything the effects read, kept in step with one over the fine pixels shown, which gives the result.
/// An effect reaching no farther than the fine pixels' margin has left is carried out on the fine pixels as it is on any.
/// A shadow, glow, satin, outline, or bevel reaching farther is carried out on both, the fine pass taking the fields reaching farther than it can trust from the coarse one,
/// sampled smoothly, so the content's edges, and the sharp edges, contours, grain, and paints of what it casts, all come out at full resolution.
/// Any other effect reaching farther is carried out only on the coarse pixels, leaving the fine images as the coarse ones sampled finely, as soft as the coarse pixels make them.
pub(super) struct Resolved<'a, 'p> {
	coarse: EffectsPass<'a>,
	fine: EffectsPass<'a>,
	to_coarse: DAffine2,
	/// How far the effects carried out on the fine pixels can still reach into their margin, in those pixels, before reading past it.
	margin: f64,
	render_paint: &'p mut RenderPaint<'p>,
}

impl<'a, 'p> Resolved<'a, 'p> {
	pub(super) fn new(coarse: EffectsPass<'a>, grid: FineGrid<'p>) -> Result<Self, NodeError> {
		let fine = EffectsPass::from_premultiplied(grid.content, coarse.fill, grid.lengths_to_pixels, coarse.pipeline)?
			.with_content_origin(grid.content_origin)
			.with_frame(grid.frame);

		Ok(Self {
			coarse,
			fine,
			to_coarse: grid.to_coarse,
			margin: grid.margin,
			render_paint: grid.render_paint,
		})
	}

	/// Carries out the next effect, with `render_paint` rendering each drawn paint over the coarse pixels.
	pub(super) fn apply(&mut self, operation: &EffectOperation, render_paint: &mut RenderPaint) -> Result<(), NodeError> {
		if operation.changes_nothing() {
			return Ok(());
		}

		// The farthest it reaches along either axis of the fine pixels
		let lengths_to_pixels = self.fine.lengths_to_pixels;
		let reach = operation.reach() * lengths_to_pixels.row(0).length().max(lengths_to_pixels.row(1).length());
		let in_margin = !operation.reads_beyond_reach(self.fine.frame.is_some()) && reach <= self.margin;
		let casts = matches!(
			operation,
			EffectOperation::DropShadow { .. }
				| EffectOperation::OuterGlow { .. }
				| EffectOperation::InnerShadow { .. }
				| EffectOperation::InnerGlow { .. }
				| EffectOperation::Satin { .. }
				| EffectOperation::Outline { .. }
				| EffectOperation::BevelAndEmboss { .. }
		);

		// Carried out on the coarse pixels either way, for the effects after it to read, recording the fields it reads for the fine pixels to resolve it from
		let paints_before = self.coarse.drawn_paints;
		let resolves = !in_margin && casts;
		*self.coarse.recording.borrow_mut() = resolves.then(Vec::new);
		self.coarse.apply(operation, render_paint)?;
		let fields = self.coarse.recording.take();

		if in_margin || resolves {
			if in_margin {
				self.margin -= reach;
			}
			self.fine.replay = fields.map(|fields| Replay {
				fields: RefCell::new(fields),
				to_coarse: self.to_coarse,
				trust: self.margin / 2.,
			});
			self.fine.drawn_paints = paints_before;
			let result = self.fine.apply(operation, self.render_paint);
			self.fine.replay = None;
			return result;
		}

		self.fine.drawn_paints = self.coarse.drawn_paints;
		self.take_coarse()
	}

	/// The fine images of the content with its effects carried out, as [`EffectsPass::finish_layers`] gives them.
	pub(super) fn finish_layers(self, format: wgpu::TextureFormat) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
		self.fine.finish_layers(format)
	}

	/// Leaves the fine images as the coarse ones sampled finely.
	fn take_coarse(&mut self) -> Result<(), NodeError> {
		let (fine, to_coarse) = (&mut self.fine, self.to_coarse);
		fine.adjustments.clear();
		fine.full = fine.upsample(&self.coarse.full, to_coarse)?;
		fine.filled = self.coarse.filled.as_ref().map(|filled| fine.upsample(filled, to_coarse)).transpose()?;
		fine.beneath = (self.coarse.beneath.iter())
			.map(|(blend_mode, layer)| Ok((*blend_mode, fine.upsample(layer, to_coarse)?)))
			.collect::<Result<_, NodeError>>()?;
		Ok(())
	}
}
