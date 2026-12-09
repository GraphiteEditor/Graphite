//! The passes of the pixel filters, which read the pixels around each one of the content and of what's drawn with it so far, with the kernels of `raster_kernels::filters`.

use super::EffectsPass;
use core_types::NodeError;
use glam::{DMat2, DVec2};
use graphic_types::EffectOperation;
use graphic_types::filters::{Convolution, Surroundings, VISIBLE_ALPHA, fill_shifts, sharpens_coverage};
use raster_kernels::Lut1d;
use raster_kernels::filters::*;
use raster_types::{GPU, Raster};

/// The `convolution`'s shifts mapped onto texels by `lengths_to_pixels`, with their weights divided by its divisor.
fn convolution_taps(convolution: &Convolution, lengths_to_pixels: DMat2) -> Vec<[f32; 4]> {
	let tap = |&(shift, weight): &(DVec2, f64)| {
		let shift = lengths_to_pixels * shift;
		[shift.x as f32, shift.y as f32, (weight / convolution.divisor) as f32, 0.]
	};
	convolution.taps.iter().map(tap).collect()
}

/// The whole-texel shifts, nearest first, that a faint texel looks along for a visible one within `reach` document pixels, measured through `lengths_to_pixels`. O(reach² log reach).
pub fn pixel_fill_shifts(reach: f64, lengths_to_pixels: DMat2) -> Vec<[f32; 4]> {
	let mut seen = std::collections::HashSet::new();
	let pixel_shift = |[x, y]: [i32; 2]| (lengths_to_pixels * DVec2::new(x as f64, y as f64)).round();
	(fill_shifts(reach.ceil() as i32).into_iter().map(pixel_shift))
		.map(|shift| [shift.x as i64, shift.y as i64])
		.filter(|&shift| seen.insert(shift))
		.map(|[x, y]| [x as f32, y as f32, 0., 0.])
		.collect()
}

impl EffectsPass<'_> {
	/// Carries out a pixel filter on the full-strength content and the faded fill, after what lies beneath joins them.
	/// The full-strength content decides which of the fill's pixels are visible, and a filter sharpening the coverage fades the fill's result by the share of the full coverage it left.
	pub(super) fn filter(&mut self, operation: &EffectOperation) -> Result<(), NodeError> {
		self.merge_beneath()?;

		let full = self.full.clone();
		let shares = match &self.filled {
			Some(filled) if sharpens_coverage(operation) => Some(self.run(&FillShares {}, &[filled, &full])?),
			_ => None,
		};

		let filtered_full = self.filtered(&full, &full, operation)?;
		if let Some(filled) = self.filled.take() {
			let filtered = self.filtered(&filled, &full, operation)?;
			self.filled = Some(match &shares {
				Some(shares) => self.run(&FadedByShares {}, &[&filtered, &filtered_full, shares])?,
				None => filtered,
			});
		}
		self.full = filtered_full;
		Ok(())
	}

	/// The `image` with a filter carried out on it, those of its pixels visible judged by the `full`-strength content.
	fn filtered(&self, image: &Raster<GPU>, full: &Raster<GPU>, operation: &EffectOperation) -> Result<Raster<GPU>, NodeError> {
		if let Some(convolution) = operation.convolution() {
			return self.convolved(image, full, &convolution);
		}
		Ok(image.clone())
	}

	/// Runs a pass for each run of at most [`MAX_TAPS_PER_PASS`] of the `taps`, each given its taps, how many they are, whether it adds to the result of those before (also given), and whether it's the last.
	fn in_chunks(
		&self,
		taps: &[[f32; 4]],
		mut pass: impl FnMut(&Self, Lut1d, u32, bool, bool, Option<&Raster<GPU>>) -> Result<Raster<GPU>, NodeError>,
	) -> Result<Raster<GPU>, NodeError> {
		let chunks: Vec<&[[f32; 4]]> = match taps.is_empty() {
			true => vec![&[]],
			false => taps.chunks(MAX_TAPS_PER_PASS).collect(),
		};

		let mut result: Option<Raster<GPU>> = None;
		for (index, chunk) in chunks.iter().enumerate() {
			let last = index + 1 == chunks.len();
			let next = pass(self, taps_table(chunk), chunk.len() as u32, result.is_some(), last, result.as_ref())?;
			result = Some(next);
		}
		Ok(result.expect("a filter takes at least one pass"))
	}

	/// The `image` convolved as `convolution` describes, its colors read as its surroundings describe and its coverage kept unless the convolution weighs it too.
	fn convolved(&self, image: &Raster<GPU>, full: &Raster<GPU>, convolution: &Convolution) -> Result<Raster<GPU>, NodeError> {
		let colors = self.surrounded_colors(image, full, convolution.surroundings, convolution.reach())?;
		let taps = convolution_taps(convolution, self.lengths_to_pixels);

		// Beyond the edges, continued colors read nothing, while matted ones read the gray they lie over
		let gray = match convolution.surroundings {
			Surroundings::Continued => -1.,
			Surroundings::Matted(gray) => gray as f32,
		};
		let convolved = self.in_chunks(&taps, |pass, taps, count, accumulate, last, sum| {
			let kernel = ConvolveTaps {
				offset: convolution.offset as f32,
				beyond: gray,
				count,
				accumulate,
				last,
				taps,
			};
			pass.run(&kernel, &[&colors, sum.unwrap_or(&colors)])
		})?;

		// A kernel weighing the coverage gives the colors the coverage it weighs, with none beyond the content
		let coverage = match convolution.weighs_coverage {
			true => Some(self.in_chunks(&taps, |pass, taps, count, accumulate, last, sum| {
				let kernel = SumTaps { count, accumulate, last, taps };
				pass.run(&kernel, &[image, sum.unwrap_or(image)])
			})?),
			false => None,
		};
		self.run(&Uncover { gray }, &[&convolved, coverage.as_ref().unwrap_or(image)])
	}

	/// The opaque colors a filter reading the `image` within `reach` document pixels sees, as its `surroundings` describe, those visible judged by the `full`-strength content.
	fn surrounded_colors(&self, image: &Raster<GPU>, full: &Raster<GPU>, surroundings: Surroundings, reach: f64) -> Result<Raster<GPU>, NodeError> {
		match surroundings {
			Surroundings::Continued => self.visible_colors(image, full, reach),
			Surroundings::Matted(gray) => self.run(&MatteColors { gray: gray as f32 }, &[image]),
		}
	}

	/// The `image`'s straight colors as the filters read them, with texels faint in the `full`-strength content taking the nearest visible color within `reach` document pixels.
	fn visible_colors(&self, image: &Raster<GPU>, full: &Raster<GPU>, reach: f64) -> Result<Raster<GPU>, NodeError> {
		let shifts = pixel_fill_shifts(reach, self.lengths_to_pixels);
		self.in_chunks(&shifts, |pass, taps, count, accumulate, last, found| {
			let kernel = VisibleColors {
				least_alpha: VISIBLE_ALPHA,
				count,
				accumulate,
				last,
				taps,
			};
			pass.run(&kernel, &[image, full, found.unwrap_or(image)])
		})
	}
}
