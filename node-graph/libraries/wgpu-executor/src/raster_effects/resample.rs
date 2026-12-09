//! The passes of the effects that resample the content from elsewhere than nearby, like blurs along lines and arcs, with the kernels of `raster_kernels::resample`.

use super::EffectsPass;
use core_types::NodeError;
use glam::DAffine2;
use graphic_types::resampling::{FrameWarp, MotionBlurShear, RadialBlur, warp_frame};
use raster_kernels::effects::{Fade, PremultipliedGamma, PremultipliedLinear};
use raster_kernels::resample::{FrameWarpPass, MotionBlurPass, RadialBlurPass};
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
