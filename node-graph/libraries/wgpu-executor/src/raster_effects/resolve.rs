//! Resolves an effects group at the output's full resolution over the pixels it shows, when the effects read from more pixels around them than fit at that resolution.

use super::EffectsPass;
use crate::raster_kernel::run_raster_kernel;
use crate::shader_runtime::raster_kernel_runtime::RasterKernelInput;
use core_types::NodeError;
use core_types::blending::BlendMode;
use glam::{DAffine2, DMat2, DVec2};
use graphic_types::resampling::EffectFrame;
use graphic_types::{EffectOperation, Graphic};
use raster_kernels::effects::Upsample;
use raster_types::{GPU, Raster};

/// A tinted image an effect cast from the content laid beneath the content or within it, as an effects pass records it.
pub(super) enum Laid {
	Beneath { tinted: Raster<GPU>, blend_mode: BlendMode, knocks_out: bool },
	Within { tinted: Raster<GPU>, blend_mode: BlendMode },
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
	pub render_paint: &'p mut dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError>,
}

/// An effects pass over coarse pixels holding everything the effects read, kept in step with one over the fine pixels shown, which gives the result.
/// An effect reaching no farther than the fine pixels' margin has left is carried out on the fine pixels too, at full resolution.
/// One reaching farther is carried out only on the coarse pixels: what it casts from the content is sampled finely and laid on the fine content, which keeps its own sharp edges,
/// while one changing the content itself leaves the fine images as the coarse ones sampled finely, as soft as the coarse pixels make them.
pub(super) struct Resolved<'a, 'p> {
	coarse: EffectsPass<'a>,
	fine: EffectsPass<'a>,
	to_coarse: DAffine2,
	/// How far the effects carried out on the fine pixels can still reach into their margin, in those pixels, before reading past it.
	margin: f64,
	render_paint: &'p mut dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError>,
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
	pub(super) fn apply(&mut self, operation: &EffectOperation, render_paint: &mut dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError>) -> Result<(), NodeError> {
		if operation.changes_nothing() {
			return Ok(());
		}

		// The farthest it reaches along either axis of the fine pixels
		let lengths_to_pixels = self.fine.lengths_to_pixels;
		let reach = operation.reach() * lengths_to_pixels.row(0).length().max(lengths_to_pixels.row(1).length());
		let in_margin = !operation.reads_beyond_reach(self.fine.frame.is_some()) && reach <= self.margin;

		// Carried out on the coarse pixels either way, for the effects after it to cast from
		let paints_before = self.coarse.drawn_paints;
		self.coarse.recording = (!in_margin).then(Vec::new);
		self.coarse.apply(operation, render_paint)?;
		let laid = self.coarse.recording.take();

		if in_margin {
			self.margin -= reach;
			self.fine.drawn_paints = paints_before;
			return self.fine.apply(operation, self.render_paint);
		}
		self.fine.drawn_paints = self.coarse.drawn_paints;

		match operation {
			EffectOperation::DropShadow { .. }
			| EffectOperation::OuterGlow { .. }
			| EffectOperation::InnerShadow { .. }
			| EffectOperation::InnerGlow { .. }
			| EffectOperation::Satin { .. }
			| EffectOperation::Outline { .. }
			| EffectOperation::BevelAndEmboss { .. } => {
				self.fine.adjust()?;
				for laid in laid.into_iter().flatten() {
					match laid {
						Laid::Beneath { tinted, blend_mode, knocks_out } => {
							let tinted = self.upsample(&tinted)?;
							self.fine.accumulate_tinted(tinted, blend_mode, knocks_out)?;
						}
						Laid::Within { tinted, blend_mode } => {
							let tinted = self.upsample(&tinted)?;
							self.fine.shade_within_tinted(&tinted, blend_mode)?;
						}
					}
				}
			}
			_ => self.take_coarse()?,
		}
		Ok(())
	}

	/// The fine images of the content with its effects carried out, as [`EffectsPass::finish_layers`] gives them.
	pub(super) fn finish_layers(self, format: wgpu::TextureFormat) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
		self.fine.finish_layers(format)
	}

	/// Leaves the fine images as the coarse ones sampled finely.
	fn take_coarse(&mut self) -> Result<(), NodeError> {
		self.fine.adjustments.clear();
		self.fine.full = self.upsample(&self.coarse.full)?;
		self.fine.filled = self.coarse.filled.as_ref().map(|filled| self.upsample(filled)).transpose()?;
		self.fine.beneath = (self.coarse.beneath.iter())
			.map(|(blend_mode, layer)| Ok((*blend_mode, self.upsample(layer)?)))
			.collect::<Result<_, NodeError>>()?;
		Ok(())
	}

	/// The coarse `image` sampled over the fine pixels.
	fn upsample(&self, image: &Raster<GPU>) -> Result<Raster<GPU>, NodeError> {
		let input = RasterKernelInput {
			raster: image,
			output_to_texel: self.to_coarse,
		};
		run_raster_kernel(&Upsample {}, vec![input], self.fine.size, self.fine.pipeline)
	}
}
