//! The passes of the effects that resample the content from elsewhere than nearby, like blurs along lines and arcs, with the kernels of `raster_kernels::resample`.

use super::EffectsPass;
use core_types::NodeError;
use glam::DAffine2;
use graphic_types::resampling::{DisplacementField, FrameWarp, MotionBlurShear, RadialBlur, WarpGrid, warp_frame};
use graphic_types::warp::Warp;
use graphic_types::{EffectOperation, Graphic};
use raster_kernels::effects::{Fade, PremultipliedGamma, PremultipliedLinear};
use raster_kernels::resample::{DisplacePass, FrameWarpPass, MotionBlurPass, RadialBlurPass, WarpPass};
use raster_types::{GPU, Raster};

impl EffectsPass<'_> {
	/// Carries out a resampling effect on the full-strength content and the faded fill, after what lies beneath joins them, in linear light unless `gamma`.
	fn resample(&mut self, gamma: bool, resampled: impl Fn(&Self, &Raster<GPU>) -> Result<Raster<GPU>, NodeError>) -> Result<(), NodeError> {
		self.merge_beneath()?;

		let in_light = |pass: &Self, image: &Raster<GPU>| match gamma {
			true => resampled(pass, image),
			false => {
				let linear = pass.run(&PremultipliedLinear {}, &[image])?;
				let resampled = resampled(pass, &linear)?;
				pass.run(&PremultipliedGamma {}, &[&resampled])
			}
		};

		self.full = in_light(self, &self.full)?;
		if let Some(filled) = &self.filled {
			self.filled = Some(in_light(self, filled)?);
		}
		Ok(())
	}

	/// Smears the content along a line `distance` long at `angle` degrees, by two shears around a box, with the shears anchored at the content's origin so they move with it.
	pub(super) fn motion_blur(&mut self, angle: f64, distance: f64, gamma: bool) -> Result<(), NodeError> {
		let Some(shear) = MotionBlurShear::new(angle, distance, self.lengths_to_pixels, self.content_origin) else {
			return Ok(());
		};

		self.resample(gamma, |pass, image| {
			let mut image = image.clone();
			for kernel in MotionBlurPass::passes(&shear) {
				image = pass.run(&kernel, &[&image])?;
			}
			Ok(image)
		})
	}

	/// Smears the content along the radial `blur`'s arcs or lines, placed in the effect space measured from the content's origin.
	pub(super) fn radial_blur(&mut self, blur: &RadialBlur, gamma: bool) -> Result<(), NodeError> {
		let kernel = RadialBlurPass::new(blur, self.pixels_to_effect().inverse());
		self.resample(gamma, |pass, image| pass.run(&kernel, &[image]))
	}
}

impl EffectsPass<'_> {
	/// Warps the content within the frame its `transform` places in the effect space, measured from the content's origin, in the channels the passes keep, as PSD warps.
	/// Where the frame collapses, the warps leave the content as it is, except Polar Coordinates, which clears everything outside its frame.
	pub(super) fn frame_warp(&mut self, warp: &FrameWarp, transform: DAffine2) -> Result<(), NodeError> {
		let square = warp_frame(transform, self.pixels_to_effect().inverse());
		let clears = matches!(warp, FrameWarp::Polar { .. });

		match square {
			Some(square) => {
				let kernel = FrameWarpPass::new(warp, &square);
				self.resample(true, |pass, image| pass.run(&kernel, &[image]))
			}
			None if clears => self.resample(true, |pass, image| pass.run(&Fade { amount: 0. }, &[image])),
			None => Ok(()),
		}
	}
}

impl EffectsPass<'_> {
	/// Moves each point of the content by a displacement relative to the content's frame: a procedural field, or the maps `render_paint` renders over the same pixels.
	/// Without a frame, nothing moves, though the maps are still rendered so those of the effects after stay matched to them.
	pub(super) fn displace(&mut self, operation: &EffectOperation, render_paint: &mut dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError>) -> Result<(), NodeError> {
		let mut maps = Vec::new();
		for (map, movement) in operation.displacement_maps().into_iter().flatten() {
			maps.push((render_paint(self.drawn_paints, map)?, movement));
			self.drawn_paints += 1;
		}
		let Some(frame) = self.frame else { return Ok(()) };

		let kernel = match (DisplacementField::of(operation), operation) {
			(Some((field, edge_mode)), _) => DisplacePass::field(&field, &frame, edge_mode),
			(None, EffectOperation::Displace { edge_mode, .. }) => DisplacePass::maps(&maps.iter().map(|(_, movement)| *movement).collect::<Vec<_>>(), &frame, *edge_mode),
			_ => return Ok(()),
		};
		self.resample(true, |pass, image| {
			let first = maps.first().map_or(image, |(map, _)| map);
			let second = maps.get(1).map_or(image, |(map, _)| map);
			pass.run(&kernel, &[image, first, second])
		})
	}
}

impl EffectsPass<'_> {
	/// Carries the content within the square the Warp's `transform` places in the effect space, measured from the content's origin, through its patch, clearing all else.
	pub(super) fn warp(&mut self, warp: &Warp, transform: DAffine2) -> Result<(), NodeError> {
		// Where its square collapses, or its patch can't be placed, it clears everything
		let square = warp_frame(transform, self.pixels_to_effect().inverse());
		let pass = square.and_then(|square| WarpGrid::new(&warp.mesh(square.size), &square).map(|grid| WarpPass::new(&grid, &square)));

		match pass {
			Some(kernel) => self.resample(true, |pass, image| pass.run(&kernel, &[image])),
			None => self.resample(true, |pass, image| pass.run(&Fade { amount: 0. }, &[image])),
		}
	}
}
