//! The passes of the pixel filters, which read the pixels around each one of the content and of what's drawn with it so far, with the kernels of `raster_kernels::filters`.

use super::EffectsPass;
use core_types::NodeError;
use glam::{DMat2, DVec2};
use graphic_types::{EffectOperation, MinimumMaximumMode, NoiseDistribution};
use crate::raster_kernel::blur_raster;
use graphic_types::filters::{
	Convolution, FieldSampling, RandomField, SHARPEN_NEIGHBORS, SOBEL_TAPS, Surroundings, UnsharpBlur, VISIBLE_ALPHA, fill_shifts, neighborhood_radii, noise_extent, sharpens_coverage, unsharp,
};
use raster_kernels::blur::BlurSpace;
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

		if let Some((blur, sharpening)) = unsharp(operation) {
			let sharpening = sharpening.map(|[amount, threshold]| [amount as f32, threshold as f32]);
			return self.unsharp_mask(image, full, blur, sharpening);
		}

		match *operation {
			EffectOperation::FindEdges => self.find_edges(image),
			EffectOperation::MinimumMaximum { radius, mode } => self.neighborhood_extreme(image, radius, mode == MinimumMaximumMode::Maximum),
			// The random fields lie in the effect space, fixed to the content by its origin among the pixels
			EffectOperation::Speckle {
				amount,
				distribution,
				monochromatic,
				seed,
			} => {
				let sampling = FieldSampling::new(self.pixels_to_effect());
				let amount = amount / 100.;
				let kernel = Speckle {
					amount: (amount * sampling.deviation_scale) as f32,
					extent: noise_extent(amount, distribution) as f32,
					gaussian: distribution == NoiseDistribution::Gaussian,
					monochromatic,
					offsets_seed: RandomField::NoiseOffsets.seed(seed),
					angles_seed: RandomField::NoiseAngles.seed(seed),
					sampling: RandomFieldSampling::new(&sampling),
				};
				self.run(&kernel, &[image])
			}
			EffectOperation::Dissolve { opacity, seed } => {
				let sampling = FieldSampling::new(self.pixels_to_effect());
				let kernel = Dissolve {
					opacity: (opacity / 100.) as f32,
					deviation_scale: sampling.deviation_scale as f32,
					seed: RandomField::Dissolve.seed(seed),
					sampling: RandomFieldSampling::new(&sampling),
				};
				self.run(&kernel, &[image])
			}
			_ => Ok(image.clone()),
		}
	}

	/// The `image` with each straight color and its coverage sharpened against the `blur` around it, by the amount and threshold fractions in `sharpening`,
	/// or with none, a high pass of its colors, those visible judged by the `full`-strength content.
	fn unsharp_mask(&self, image: &Raster<GPU>, full: &Raster<GPU>, blur: UnsharpBlur, sharpening: Option<[f32; 2]>) -> Result<Raster<GPU>, NodeError> {
		let visible = self.run(&VisibleOnly { least_alpha: VISIBLE_ALPHA }, &[image, full])?;

		// A high pass keeps the coverage, so only unsharp masking blurs it
		let (blurred_colors, blurred_coverage) = match blur {
			UnsharpBlur::Gaussian(radius) => {
				let sigma = radius.max(0.) * self.lengths_to_pixels.determinant().abs().sqrt();
				let blurred_colors = blur_raster(&visible, sigma, false, BlurSpace::Premultiplied, self.pipeline)?;
				let blurred_coverage = match sharpening {
					Some(_) => Some(blur_raster(image, sigma, false, BlurSpace::Premultiplied, self.pipeline)?),
					None => None,
				};
				(blurred_colors, blurred_coverage)
			}
			UnsharpBlur::EdgeNeighbors => {
				let gains = self.edge_gains(image, full)?;
				let neighbors = self.neighbors_average(&visible)?;
				let blurred_colors = self.run(&EdgesOnlyAverage { coverage: false }, &[image, &neighbors, &gains])?;
				let blurred_coverage = match sharpening {
					Some(_) => {
						let neighbors = self.neighbors_average(image)?;
						Some(self.run(&EdgesOnlyAverage { coverage: true }, &[image, &neighbors, &gains])?)
					}
					None => None,
				};
				(blurred_colors, blurred_coverage)
			}
		};

		let [amount, threshold] = sharpening.unwrap_or_default();
		let kernel = UnsharpMask {
			amount,
			threshold,
			high_pass: sharpening.is_none(),
		};
		self.run(&kernel, &[image, &blurred_colors, blurred_coverage.as_ref().unwrap_or(image)])
	}

	/// For PSD interop, the share of its change Edges Only makes in each channel of each texel, the edge gain of the channel's Sobel gradient there.
	/// The colors are read continued past those visible in the `full`-strength content, and the coverage with none beyond it.
	fn edge_gains(&self, image: &Raster<GPU>, full: &Raster<GPU>) -> Result<Raster<GPU>, NodeError> {
		// A faint texel the gradient reads finds its nearest visible color within the square of a pixel around it
		let colors = self.visible_colors(image, full, 1.)?;
		let taps = self.sobel_taps();
		let kernel = EdgeGains {
			count: taps.len() as u32,
			taps: taps_table(&taps),
		};
		self.run(&kernel, &[&colors, image])
	}

	/// The average in every channel of each texel's four nearest neighbors ([`SHARPEN_NEIGHBORS`]), with none beyond the edges.
	fn neighbors_average(&self, texture: &Raster<GPU>) -> Result<Raster<GPU>, NodeError> {
		let taps: Vec<[f32; 4]> = SHARPEN_NEIGHBORS
			.map(|shift| {
				let shift = self.lengths_to_pixels * shift;
				[shift.x as f32, shift.y as f32, 0.25, 0.]
			})
			.to_vec();
		let kernel = SumTaps {
			count: taps.len() as u32,
			accumulate: false,
			last: true,
			taps: taps_table(&taps),
		};
		self.run(&kernel, &[texture, texture])
	}

	/// The [`SOBEL_TAPS`] mapped onto texels, with their weights across and down.
	fn sobel_taps(&self) -> Vec<[f32; 4]> {
		SOBEL_TAPS
			.iter()
			.map(|&(shift, [across, down])| {
				let shift = self.lengths_to_pixels * shift;
				[shift.x as f32, shift.y as f32, across as f32, down as f32]
			})
			.collect()
	}

	/// The `image` with each channel of its colors matted over white darkened by the length of its Sobel gradient, lifted back off the white within its coverage.
	fn find_edges(&self, image: &Raster<GPU>) -> Result<Raster<GPU>, NodeError> {
		let colors = self.run(&MatteColors { gray: 1. }, &[image])?;
		let taps = self.sobel_taps();
		let edges = self.run(
			&FindEdges {
				count: taps.len() as u32,
				taps: taps_table(&taps),
			},
			&[&colors],
		)?;
		self.run(&Uncover { gray: 1. }, &[&edges, image])
	}

	/// The `image` with each texel's color the lightest (or unless `maximum`, the darkest) in the square of `radius` document pixels around it, and its coverage the opposite extreme.
	/// O(width × height × log radius), with the radius along each axis at most the image's size along it.
	fn neighborhood_extreme(&self, image: &Raster<GPU>, radius: f64, maximum: bool) -> Result<Raster<GPU>, NodeError> {
		let spans = DVec2::new(self.lengths_to_pixels.row(0).length(), self.lengths_to_pixels.row(1).length());
		let ([near_x, far_x], fraction) = neighborhood_radii(radius, spans.x);
		let ([near_y, far_y], _) = neighborhood_radii(radius, spans.y);
		if near_x.max(near_y) == 0 && (fraction <= 0. || far_x.max(far_y) == 0) {
			return Ok(image.clone());
		}

		// A square reaching past the image along an axis holds the same texels as one reaching just across it
		let [near_x, far_x] = [near_x, far_x].map(|radius| radius.min(self.size.x));
		let [near_y, far_y] = [near_y, far_y].map(|radius| radius.min(self.size.y));

		// The larger square's extremes grow from the smaller one's, which the finish reads in their place if the two squares are the same
		let prepared = self.run(&NeighborhoodPrepare { maximum }, &[image])?;
		let near = self.extremes_in_squares(&prepared, [0, 0], [near_x, near_y], maximum)?.unwrap_or(prepared);
		let far = match fraction > 0. {
			true => self.extremes_in_squares(&near, [near_x, near_y], [far_x, far_y], maximum)?,
			false => None,
		};

		let kernel = NeighborhoodFinish { fraction: fraction as f32, maximum };
		self.run(&kernel, &[&near, far.as_ref().unwrap_or(&near)])
	}

	/// The extremes of each rectangle reaching `to` texels across and down from each texel, from the `extremes` of those reaching `from`, along the rows then the columns,
	/// or `None` if they already reach as far. Each axis takes passes logarithmic in its reach, each reading two texels after a first one reading a few.
	fn extremes_in_squares(&self, extremes: &Raster<GPU>, from: [u32; 2], to: [u32; 2], maximum: bool) -> Result<Option<Raster<GPU>>, NodeError> {
		let mut widened: Option<Raster<GPU>> = None;
		for (vertical, from, to) in [(false, from[0], to[0]), (true, from[1], to[1])] {
			let mut reach = from;
			for radius in widened_radii(from, to) {
				// A window grows from nothing by reading each texel it reaches, then from the two windows either side spanning it
				let source = widened.as_ref().unwrap_or(extremes);
				let next = match reach == 0 {
					true => self.run(
						&NeighborhoodExtreme {
							distance: radius as i32,
							vertical,
							maximum,
						},
						&[source],
					)?,
					false => self.run(
						&NeighborhoodWiden {
							distance: (radius - reach) as i32,
							vertical,
							maximum,
						},
						&[source],
					)?,
				};
				widened = Some(next);
				reach = radius;
			}
		}
		Ok(widened)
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

/// The most texels a neighborhood's first pass reads each way, beyond which each further pass at most doubles its reach by reading two texels.
const MAX_FIRST_NEIGHBORHOOD_PASS_RADIUS: u32 = 8;

/// The radii a window of extremes widens through from `from` texels each way to `to`, each at most double the one before it, or from none, at most [`MAX_FIRST_NEIGHBORHOOD_PASS_RADIUS`].
/// Each is the next one halved and rounded up, so their count is logarithmic in `to`.
fn widened_radii(from: u32, to: u32) -> Vec<u32> {
	let mut radii = Vec::new();
	let mut radius = to;
	while radius > from {
		radii.push(radius);

		let reached_from = if from == 0 { MAX_FIRST_NEIGHBORHOOD_PASS_RADIUS } else { from.saturating_mul(2) };
		if radius <= reached_from {
			break;
		}
		radius = radius.div_ceil(2);
	}
	radii.reverse();
	radii
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn each_neighborhood_pass_at_most_doubles_the_reach_before_it() {
		for from in [0, 1, 2, 5, 8, 100] {
			for to in from..from + 1000 {
				let radii = widened_radii(from, to);
				assert_eq!(radii.last().copied().unwrap_or(from), to, "from {from} to {to}");

				let mut reach = from;
				for radius in radii {
					let most = if reach == 0 { MAX_FIRST_NEIGHBORHOOD_PASS_RADIUS } else { 2 * reach };
					assert!(reach < radius && radius <= most, "from {from} to {to}, {reach} widens to {radius}");
					reach = radius;
				}
			}
		}

		// A first pass of 7 texels each way, then six doublings
		assert_eq!(widened_radii(0, 400), [7, 13, 25, 50, 100, 200, 400]);
		assert_eq!(widened_radii(400, 404), [404]);
	}
}
