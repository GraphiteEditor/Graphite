//! The SVG filter primitives carrying out the filter effects like the GPU passes do, as far as SVG can express them.

use super::{SvgBeneath, SvgFilterPrimitives};
use glam::DVec2;
use graphic_types::filters::{AVERAGE_VISIBILITY_RAMP, Convolution, HIGH_PASS_GRAY, SHARPEN_NEIGHBORS, SOBEL_TAPS, Surroundings, UnsharpBlur, fill_shifts, noise_extent, unsharp, unsharp_change};
use graphic_types::masks::{FEATHER_FOOTPRINT_ALPHA, feather_parts, masked_radius_blur_weight};
use graphic_types::{EffectOperation, Effects, MaskMode, MinimumMaximumMode};
use std::collections::BTreeMap;

impl SvgFilterPrimitives {
	/// Places what lies `beneath` under the full-strength content and the faded fill, so a filter after it (a blur, a feather, or a pixel filter) processes them together.
	pub(super) fn merge_beneath(&mut self, full: &mut String, filled: &mut Option<String>, beneath: &mut SvgBeneath) {
		let beneath = std::mem::take(beneath);
		if beneath.is_empty() {
			return;
		}

		*filled = filled.take().map(|filled| self.composite_beneath(&filled, &beneath, full));
		*full = self.composite_beneath(full, &beneath, full);
	}

	/// How much a feather of `distance` user units keeps of the `full`-strength content, in the alpha channel, approximating `feather_parts`:
	/// SVG measures no distances from edges, so its footprint is eroded in a square by `feMorphology` rather than in straight lines, then blurred by the same Gaussian.
	pub(super) fn feather_strength(&mut self, full: &str, distance: f64) -> String {
		// The footprint, where the alpha exceeds the feather's threshold
		let steepness = 1e4;
		let intercept = -(FEATHER_FOOTPRINT_ALPHA as f64) * steepness;
		let footprint = self.push(
			"feComponentTransfer",
			&format!(r#"in="{full}""#),
			&format!(r#"<feFuncA type="linear" slope="{steepness}" intercept="{intercept}" />"#),
		);

		// Eroded by half the distance, less the half pixel past the edge the distance is measured to
		let (erosion, sigma) = feather_parts(distance);
		let mut strength = match erosion - 0.5 {
			radius if radius > 0. => self.push("feMorphology", &format!(r#"in="{footprint}" operator="erode" radius="{radius}""#), ""),
			_ => footprint,
		};
		if sigma >= 0.01 {
			strength = self.push("feGaussianBlur", &format!(r#"in="{strength}" stdDeviation="{sigma}""#), "");
		}
		strength
	}

	/// The `mode`'s coverage of a mask graphic's `image`, in the alpha of the result, by the mode's weights of its premultiplied gamma-encoded channels.
	pub(super) fn mask_coverage(&mut self, image: &str, mode: MaskMode) -> String {
		let [red, green, blue, alpha] = mode.channel_weights();
		if alpha > 0. {
			return image.to_string();
		}

		let luminance = self.push(
			"feColorMatrix",
			&format!(r#"in="{image}" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 {red} {green} {blue} 0 0""#),
			"",
		);
		self.push("feComposite", &format!(r#"in="{luminance}" in2="{image}" operator="in""#), "")
	}

	/// Each level's parts of a masked radius blur's interpolation, in the alpha of its result, from the radius mask's `luminance` (in alpha) for the `levels` of its radius, matching `masked_radius_blur_interpolation`.
	pub(super) fn masked_radius_blur_weights(&mut self, luminance: &str, levels: &[f64]) -> Vec<String> {
		(0..levels.len())
			.map(|level| {
				// A quarter of a level past each whole one lands on it whether a browser rounds or truncates, and none stays exactly none for one that doesn't
				let table = (0..=255_u8)
					.map(|code| {
						let weight = masked_radius_blur_weight(level, code, levels) as f64;
						let biased = if weight > 0. { weight + 0.25 } else { 0. };
						format!("{:.6}", (biased / 255.).min(1.))
					})
					.collect::<Vec<_>>()
					.join(" ");
				self.push("feComponentTransfer", &format!(r#"in="{luminance}""#), &format!(r#"<feFuncA type="table" tableValues="{table}" />"#))
			})
			.collect()
	}

	/// The `image` blurred by each of a masked radius blur's Gaussian `levels` (in user units) weighed by its `weights` and summed, matching the GPU's masked radius blur.
	/// The levels blur in gamma if `gamma` and in linear light otherwise, and are weighed and summed in gamma, the filter's own space, on purpose (see `masked_radius_blur_interpolation`).
	pub(super) fn masked_radius_blur(&mut self, image: &str, weights: &[String], levels: &[f64], gamma: bool) -> String {
		let space = if gamma { "sRGB" } else { "linearRGB" };

		let mut sum: Option<String> = None;
		for (&sigma, weight) in levels.iter().zip(weights) {
			let blurred = match sigma >= 0.01 {
				true => self.push("feGaussianBlur", &format!(r#"in="{image}" stdDeviation="{sigma}" color-interpolation-filters="{space}""#), ""),
				false => image.to_string(),
			};
			let weighted = self.push("feComposite", &format!(r#"in="{blurred}" in2="{weight}" operator="in""#), "");

			sum = Some(match sum {
				Some(sum) => self.add(&sum, &weighted),
				None => weighted,
			});
		}
		sum.unwrap_or_else(|| image.to_string())
	}
}

/// The most weights an `feConvolveMatrix` kernel holds before browsers carry it out with less precision, past which faint pixels don't take the nearest visible colors either.
const MAX_PRECISE_KERNEL_AREA: usize = 25;

/// A convolution's kernel on the user space's lattice, its weights listed as the matrix of an `feConvolveMatrix` of `order` weights across and down, with the `target` cell on the pixel being found.
struct LatticeKernel {
	order: [usize; 2],
	target: [usize; 2],
	matrix: Vec<f64>,
}

impl LatticeKernel {
	/// The kernel of `convolution`, its shifts in whole document pixels, which `kernelUnitLength` spans in the user space.
	fn new(convolution: &Convolution) -> Self {
		let mut weights: BTreeMap<(i64, i64), f64> = BTreeMap::new();
		for &(shift, weight) in &convolution.taps {
			*weights.entry((shift.x.round() as i64, shift.y.round() as i64)).or_default() += weight / convolution.divisor;
		}
		weights.entry((0, 0)).or_default();

		// The matrix spans the weights and the pixel being found, and is applied turned halfway around, so it lists the weights from the last shift to the first
		let extent = |axis: fn(&(i64, i64)) -> i64| weights.keys().map(axis).fold((0, 0), |(least, most), value| (least.min(value), most.max(value)));
		let [(least_x, most_x), (least_y, most_y)] = [extent(|&(x, _)| x), extent(|&(_, y)| y)];
		let order = [(most_x - least_x + 1) as usize, (most_y - least_y + 1) as usize];
		let mut matrix = vec![0.; order[0] * order[1]];
		for (&(x, y), &weight) in &weights {
			let cell = (y - least_y) as usize * order[0] + (x - least_x) as usize;
			matrix[order[0] * order[1] - 1 - cell] = weight;
		}

		// The target is how far the kernel reads left of and above the pixel being found
		let target = [-least_x as usize, -least_y as usize];
		Self { order, target, matrix }
	}

	/// Whether browsers carry the kernel out precisely, and the faint pixels' stack of the nearest visible colors stays short.
	fn is_precise(&self) -> bool {
		self.order[0] * self.order[1] <= MAX_PRECISE_KERNEL_AREA
	}

	/// The attributes of an `feConvolveMatrix` carrying the kernel out over `input`, its cells `unit` user units apart.
	fn attributes(&self, input: &str, unit: f64) -> String {
		let ([columns, rows], [target_x, target_y]) = (self.order, self.target);
		let matrix = self.matrix.iter().map(f64::to_string).collect::<Vec<_>>().join(" ");
		format!(r#"in="{input}" order="{columns} {rows}" kernelMatrix="{matrix}" divisor="1" targetX="{target_x}" targetY="{target_y}" kernelUnitLength="{unit} {unit}" edgeMode="none""#)
	}
}

impl SvgFilterPrimitives {
	/// The image with a pixel filter carried out on it, `unit` user units to a document pixel, or as it is for any other operation.
	pub(super) fn filter(&mut self, image: &str, operation: &EffectOperation, unit: f64) -> String {
		if let Some(convolution) = operation.convolution() {
			let kernel = LatticeKernel::new(&convolution);
			let coverage = convolution.weighs_coverage.then(|| self.push("feConvolveMatrix", &kernel.attributes(image, unit), ""));
			let convolved = self.convolve(image, &convolution, &kernel, unit);
			return self.uncover(&convolved, coverage.as_deref().unwrap_or(image), convolution.surroundings);
		}

		if let Some((blur, sharpening)) = unsharp(operation) {
			return self.unsharp_mask(image, blur, sharpening, unit);
		}

		match *operation {
			EffectOperation::FindEdges => self.find_edges(image, unit),
			EffectOperation::MinimumMaximum { radius, mode } => self.neighborhood_extreme(image, radius * unit, mode == MinimumMaximumMode::Maximum),
			EffectOperation::Speckle {
				amount,
				distribution,
				monochromatic,
				seed,
			} => self.speckle(image, noise_extent(amount / 100., distribution), monochromatic, seed, unit),
			EffectOperation::Dissolve { opacity, seed } => self.dissolve(image, opacity / 100., seed, unit),
			_ => image.to_string(),
		}
	}

	/// Noise of about one value per document pixel, `unit` user units across, in each channel from about 0.25 to 0.75 around middle gray.
	/// SVG's only noise is `feTurbulence`, whose values its seed varies but which neither the GPU's random fields nor their even spread can be drawn from, so this stands in for them.
	fn noise(&mut self, seed: i64, unit: f64) -> String {
		let frequency = 1. / unit.max(1e-6);
		self.push(
			"feTurbulence",
			&format!(
				r#"type="fractalNoise" baseFrequency="{frequency}" numOctaves="1" seed="{}" stitchTiles="noStitch""#,
				seed.clamp(0, i32::MAX as i64)
			),
			"",
		)
	}

	/// The image with each straight color offset by noise up to `extent` either way, the same for every color if `monochromatic`, approximating the GPU's Speckle (see [`Self::noise`]).
	fn speckle(&mut self, image: &str, extent: f64, monochromatic: bool, seed: i64, unit: f64) -> String {
		let mut noise = self.noise(seed, unit);
		if monochromatic {
			noise = self.push("feColorMatrix", &format!(r#"in="{noise}" type="matrix" values="1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 0 0 0 1""#), "");
		}

		// The noise from 0.25 to 0.75 stretched to offsets from the negative to the positive extent
		let colors = self.opaque_colors(image);
		let attributes = format!(r#"in="{colors}" in2="{noise}" operator="arithmetic" k2="1" k3="{}" k4="{}""#, 4. * extent, -2. * extent);
		let noisy = self.push("feComposite", &attributes, "");
		self.push("feComposite", &format!(r#"in="{noisy}" in2="{image}" operator="in""#), "")
	}

	/// The image shown fully opaque where the noise falls below its share for the `opacity`, and hidden elsewhere, approximating the GPU's Dissolve (see [`Self::noise`]).
	/// SVG can't compare the coverage against a random threshold, so every covered pixel takes part, rather than more of those more opaque.
	fn dissolve(&mut self, image: &str, opacity: f64, seed: i64, unit: f64) -> String {
		let noise = self.noise(seed, unit);

		// Shown where the noise in red falls below the opacity's place across its spread from 0.25 to 0.75
		let cutoff = 0.25 + 0.5 * opacity.clamp(0., 1.);
		let steps: Vec<&str> = (0..256).map(|level| if (level as f64 + 0.5) / 256. < cutoff { "1" } else { "0" }).collect();
		let field = self.push("feColorMatrix", &format!(r#"in="{noise}" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 0 0""#), "");
		let shown = self.push(
			"feComponentTransfer",
			&format!(r#"in="{field}""#),
			&format!(r#"<feFuncA type="discrete" tableValues="{}" />"#, steps.join(" ")),
		);

		// The covered pixels made opaque, kept where the field shows them
		let passing = ["0"].into_iter().chain(std::iter::repeat_n("1", 255)).collect::<Vec<_>>().join(" ");
		let covered = self.push("feComponentTransfer", &format!(r#"in="{image}""#), &format!(r#"<feFuncA type="discrete" tableValues="{passing}" />"#));
		let covered = self.push("feComposite", &format!(r#"in="{covered}" in2="{shown}" operator="in""#), "");
		let colors = self.opaque_colors(image);
		self.push("feComposite", &format!(r#"in="{colors}" in2="{covered}" operator="in""#), "")
	}

	/// The image with each straight color and its coverage sharpened against the `blur` around it, `unit` user units to a document pixel, by the amount and threshold fractions in `sharpening`,
	/// or with none, a high pass of its colors, matching the GPU's unsharp mask.
	/// Edges Only needs the length of each channel's gradient, which loses too much precision through the 8 bits a browser keeps between primitives, so here it compares against the four neighbors' average everywhere.
	fn unsharp_mask(&mut self, image: &str, blur: UnsharpBlur, sharpening: Option<[f64; 2]>, unit: f64) -> String {
		let neighbors = LatticeKernel::new(&Convolution {
			taps: SHARPEN_NEIGHBORS.map(|shift| (shift, 0.25)).to_vec(),
			divisor: 1.,
			offset: 0.,
			surroundings: Surroundings::Continued,
			weighs_coverage: true,
		});
		let blur = |primitives: &mut Self, input: &str| match blur {
			UnsharpBlur::Gaussian(radius) => {
				let sigma = radius.max(0.) * unit;
				primitives.push("feGaussianBlur", &format!(r#"in="{input}" stdDeviation="{sigma} {sigma}""#), "")
			}
			UnsharpBlur::EdgeNeighbors => primitives.push("feConvolveMatrix", &neighbors.attributes(input, unit), ""),
		};
		let matrix = |primitives: &mut Self, input: &str, values: &str| primitives.push("feColorMatrix", &format!(r#"in="{input}" type="matrix" values="{values}""#), "");
		let arithmetic = |primitives: &mut Self, first: &str, second: &str, [k2, k3, k4]: [f64; 3]| {
			primitives.push("feComposite", &format!(r#"in="{first}" in2="{second}" operator="arithmetic" k2="{k2}" k3="{k3}" k4="{k4}""#), "")
		};
		// Linear transfers stay exact through the truncation browsers round their results by
		let inverted = |primitives: &mut Self, input: &str| {
			let functions = ["R", "G", "B"].map(|channel| format!(r#"<feFunc{channel} type="linear" slope="-1" intercept="1" />"#)).concat();
			primitives.push("feComponentTransfer", &format!(r#"in="{input}""#), &functions)
		};

		// The average of the visible colors alone, as the blur of them made opaque among the rest left out, divided by its alpha.
		// Where too little of the blur lands on visible colors to know their average, it eases into the pixel's own color.
		let visible = matrix(self, image, "1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 255 -15");
		let blurred = blur(self, &visible);
		let [start, end] = AVERAGE_VISIBILITY_RAMP.map(f64::from);
		let weighted = matrix(self, &blurred, &format!("1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 {} {}", 1. / (end - start), -start / (end - start)));
		let own = matrix(self, image, "1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 255 0");
		let average = self.push("feComposite", &format!(r#"in="{weighted}" in2="{own}" operator="over""#), "");

		// A high pass is the colors less their average, around middle gray, which adding the inverted average reaches with an alpha clamped back to full
		let Some([amount, threshold]) = sharpening else {
			let inverted_average = inverted(self, &average);
			let detail = arithmetic(self, &own, &inverted_average, [1., 1., HIGH_PASS_GRAY as f64 - 1.]);
			return self.push("feComposite", &format!(r#"in="{detail}" in2="{image}" operator="in""#), "");
		};

		// The coverage sharpens the same way against its own blur, carried as an opaque gray then returned to alpha
		let coverage_gray = matrix(self, image, "0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 1");
		let blurred_coverage = blur(self, image);
		let blurred_gray = matrix(self, &blurred_coverage, "0 0 0 1 0 0 0 0 1 0 0 0 0 1 0 0 0 0 0 1");
		let to_alpha = |primitives: &mut Self, gray: &str| matrix(primitives, gray, "0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0 0 0 0");

		// Without a threshold, the change is the difference scaled by the amount, so one composite adds it back with nothing rounded between
		if threshold <= 0. {
			let colors = arithmetic(self, &own, &average, [1. + amount, -amount, 0.]);
			let sharpened_gray = arithmetic(self, &coverage_gray, &blurred_gray, [1. + amount, -amount, 0.]);
			let coverage = to_alpha(self, &sharpened_gray);
			return self.push("feComposite", &format!(r#"in="{colors}" in2="{coverage}" operator="in""#), "");
		}

		// The difference from the average, centered on level 128 and widened as far as it can be before the change it makes saturates, then mapped through the change by tables and added back.
		// Each table value lies a quarter level above the level it means, which the browser's truncation keeps.
		// Its scale is whole 128ths and its offset whole levels, as Firefox rounds them, with a zero difference landing under half a level above 128.
		let ideal_count = ((amount / (1. + threshold)).max(1.) * 127. / 255. * 128.).floor() as i64;
		let count = (65..=ideal_count.max(65)).rev().find(|count| count % 128 == 0 || count % 128 > 64).unwrap_or(65);
		let scale = count as f64 / 128.;
		let widening = scale * 255. / 127.;
		let offset = (128. - (255. * scale).floor()) / 255.;
		let table: String = (0..256)
			.map(|level| {
				let difference = (level as f64 - 128.) / 127. / widening;
				let change = unsharp_change(difference as f32, amount as f32, threshold as f32).clamp(-1., 1.) as f64;
				format!("{:.5}", ((128. + change * 127.).round() + 0.25) / 255.)
			})
			.collect::<Vec<_>>()
			.join(" ");
		let sharpen = |primitives: &mut Self, own: &str, inverted_average: &str, channels: &[&str]| {
			let difference = arithmetic(primitives, own, inverted_average, [scale, scale, offset]);
			let functions = channels.iter().map(|channel| format!(r#"<feFunc{channel} type="table" tableValues="{table}" />"#)).collect::<String>();
			let change = primitives.push("feComponentTransfer", &format!(r#"in="{difference}""#), &functions);
			arithmetic(primitives, own, &change, [1., 255. / 127., -128. / 127.])
		};
		let inverted_average = inverted(self, &average);
		let colors = sharpen(self, &own, &inverted_average, &["R", "G", "B"]);
		let inverted_blurred_gray = inverted(self, &blurred_gray);
		let sharpened_gray = sharpen(self, &coverage_gray, &inverted_blurred_gray, &["R"]);
		let coverage = to_alpha(self, &sharpened_gray);

		self.push("feComposite", &format!(r#"in="{colors}" in2="{coverage}" operator="in""#), "")
	}

	/// The image's colors matted over white, each channel darkened by the length of its Sobel gradient, lifted back off the white within its coverage, `unit` user units to a document pixel.
	/// SVG convolves only into clamped results, so each gradient is the sum of the kernel's parts either way, squared and summed by composites and its square root taken by a gamma transfer,
	/// all through the 8 bits a browser keeps between primitives, which the GPU's result is more precise than.
	fn find_edges(&mut self, image: &str, unit: f64) -> String {
		let colors = self.over_gray(image, 1.);
		let sobel = |primitives: &mut Self, weight: fn(&[f64; 2]) -> f64, sign: f64| {
			let taps = SOBEL_TAPS.iter().map(|(shift, weights)| (*shift, weight(weights) * sign)).collect();
			let convolution = Convolution {
				taps,
				divisor: 1.,
				offset: 0.,
				surroundings: Surroundings::Matted(1.),
				weighs_coverage: false,
			};
			let kernel = LatticeKernel::new(&convolution);
			primitives.push("feConvolveMatrix", &format!(r#"{} preserveAlpha="true""#, kernel.attributes(&colors, unit)), "")
		};
		let squared_length = |primitives: &mut Self, weight: fn(&[f64; 2]) -> f64| {
			let positive = sobel(primitives, weight, 1.);
			let negative = sobel(primitives, weight, -1.);
			let length = primitives.add(&positive, &negative);
			primitives.push("feComposite", &format!(r#"in="{length}" in2="{length}" operator="arithmetic" k1="1""#), "")
		};
		let across = squared_length(self, |[across, _]| *across);
		let down = squared_length(self, |[_, down]| *down);
		let squared = self.add(&across, &down);

		// The length is the square root, which darkens white, with an alpha of 1 since the matted colors are opaque
		let functions = ["R", "G", "B"]
			.map(|channel| format!(r#"<feFunc{channel} type="gamma" amplitude="-1" exponent="0.5" offset="1" />"#))
			.concat();
		let edges = self.push(
			"feComponentTransfer",
			&format!(r#"in="{squared}""#),
			&(functions + r#"<feFuncA type="linear" slope="0" intercept="1" />"#),
		);
		self.uncover(&edges, image, Surroundings::Matted(1.))
	}

	/// The image with each pixel's color the lightest (or unless `maximum`, the darkest) in the square of `radius` user units around it, and its coverage the opposite extreme,
	/// matching the GPU's neighborhood extreme, by `feMorphology` of the opaque colors and of the coverage.
	fn neighborhood_extreme(&mut self, image: &str, radius: f64, maximum: bool) -> String {
		let radius = radius.max(0.);
		let (colors_operator, coverage_operator) = if maximum { ("dilate", "erode") } else { ("erode", "dilate") };

		let extreme_within = |primitives: &mut Self, whole_radius: f64| {
			if whole_radius <= 0. {
				return image.to_string();
			}
			let radius = format!(r#"radius="{whole_radius} {whole_radius}""#);

			// The maximum spreads every covered pixel's straight color made opaque, and the minimum the colors matted over white, lifted back off within the grown coverage
			let colors = match maximum {
				true => primitives.opaque_colors(image),
				false => primitives.over_gray(image, 1.),
			};
			let colors = primitives.push("feMorphology", &format!(r#"in="{colors}" operator="{colors_operator}" {radius}"#), "");
			let coverage = primitives.push("feMorphology", &format!(r#"in="{image}" operator="{coverage_operator}" {radius}"#), "");
			match maximum {
				true => primitives.push("feComposite", &format!(r#"in="{colors}" in2="{coverage}" operator="in""#), ""),
				false => primitives.uncover(&colors, &coverage, Surroundings::Matted(1.)),
			}
		};

		let near = extreme_within(self, radius.floor());
		let fraction = radius.fract();
		if fraction <= 0. {
			return near;
		}
		let far = extreme_within(self, radius.ceil());
		self.push("feComposite", &format!(r#"in="{near}" in2="{far}" operator="arithmetic" k2="{}" k3="{fraction}""#, 1. - fraction), "")
	}
}

/// How much farther than the effects reach an SVG filter's region must extend, in document pixels, since a minimum's erosion of the colors reads past the region as black.
pub(super) fn svg_region_reach_beyond(effects: &Effects) -> f64 {
	effects
		.operations()
		.map(|operation| match operation {
			EffectOperation::MinimumMaximum {
				radius,
				mode: MinimumMaximumMode::Minimum,
			} => radius.max(0.).ceil(),
			_ => 0.,
		})
		.sum()
}

impl SvgFilterPrimitives {
	/// The image's straight colors as the filters read them, opaque where there's one, with faint pixels taking the nearest visible color within `reach` document pixels, `unit` user units each.
	/// Copies with the visible pixels made opaque and the rest left out stack nearest on top, so each pixel shows the first visible one exactly.
	fn visible_colors(&mut self, image: &str, reach: f64, unit: f64) -> String {
		// The alpha row raises 16 levels and up to full and leaves out 15 and below, matching the GPU's threshold, and beneath it all the covered pixels made opaque
		let opaque = |primitives: &mut Self, alpha_row: &str| {
			let values = format!("1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 {alpha_row}");
			primitives.push("feColorMatrix", &format!(r#"in="{image}" type="matrix" values="{values}""#), "")
		};
		let visible = opaque(self, "0 0 0 255 -15");
		let covered = opaque(self, "0 0 0 255 0");

		let mut layers = Vec::new();
		for [x, y] in fill_shifts(reach.ceil() as i32).into_iter().skip(1) {
			// Each copy moves against its shift, so the pixel it lands on reads the one the shift points to, written without negative zeros
			let shift = -DVec2::new(x as f64, y as f64) * unit + DVec2::ZERO;
			layers.push(self.push("feOffset", &format!(r#"in="{visible}" dx="{}" dy="{}""#, shift.x, shift.y), ""));
		}
		let layers = [vec![covered], layers.into_iter().rev().collect(), vec![visible]].concat();

		let nodes: String = layers.iter().map(|layer| format!(r#"<feMergeNode in="{layer}" />"#)).collect();
		self.push("feMerge", "", &nodes)
	}

	/// The opaque colors of the image convolved by an `feConvolveMatrix` of the `kernel` over the colors its surroundings describe, as the GPU's `convolved` does.
	/// A kernel too large for browsers to carry out precisely reads the colors without continuing them past the visible ones.
	fn convolve(&mut self, image: &str, convolution: &Convolution, kernel: &LatticeKernel, unit: f64) -> String {
		let colors = match convolution.surroundings {
			Surroundings::Continued if kernel.is_precise() => self.visible_colors(image, convolution.reach(), unit),
			Surroundings::Continued => self.opaque_colors(image),
			Surroundings::Matted(gray) => self.over_gray(image, gray),
		};

		let attributes = format!(r#"{} bias="{}" preserveAlpha="true""#, kernel.attributes(&colors, unit), convolution.offset);
		self.push("feConvolveMatrix", &attributes, "")
	}

	/// The image composited over an opaque gray of level `gray`.
	fn over_gray(&mut self, image: &str, gray: f64) -> String {
		let percent = gray * 100.;
		let flood = self.push("feFlood", &format!(r#"flood-color="rgb({percent}%, {percent}%, {percent}%)" flood-opacity="1""#), "");
		self.push("feComposite", &format!(r#"in="{image}" in2="{flood}" operator="over""#), "")
	}

	/// The image's straight colors made opaque, for composites that combine colors without their coverage.
	fn opaque_colors(&mut self, image: &str) -> String {
		self.push("feColorMatrix", &format!(r#"in="{image}" type="matrix" values="1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 255 0""#), "")
	}

	/// Filtered opaque `colors` given the image's coverage, as their `surroundings` describe, matching the GPU's `Uncover`.
	fn uncover(&mut self, colors: &str, image: &str, surroundings: Surroundings) -> String {
		let Surroundings::Matted(gray) = surroundings else {
			return self.push("feComposite", &format!(r#"in="{colors}" in2="{image}" operator="in""#), "");
		};
		// The gray over the share the image leaves uncovered, taken off the opaque colors, which leaves the image's coverage as alpha and clamps as the GPU does
		let values = format!("0 0 0 0 {gray} 0 0 0 0 {gray} 0 0 0 0 {gray} 0 0 0 -1 1");
		let uncovered_gray = self.push("feColorMatrix", &format!(r#"in="{image}" type="matrix" values="{values}""#), "");
		self.push("feComposite", &format!(r#"in="{colors}" in2="{uncovered_gray}" operator="arithmetic" k2="1" k3="-1""#), "")
	}
}

#[cfg(test)]
mod tests {
	use super::super::write_svg_effects_filter;
	use glam::{DAffine2, DVec2};
	use graphic_types::{EffectOperation, Effects};

	/// The defs of the filter carrying out `operations` on content filling the square from 0 to 10, faded by `fill`.
	pub(super) fn filter_defs(operations: Vec<EffectOperation>, fill: f32) -> String {
		let mut defs = String::new();
		write_svg_effects_filter(&mut defs, &Effects::from_operations(operations), fill, [DVec2::ZERO, DVec2::splat(10.)], DAffine2::IDENTITY, 1., &[]).unwrap();
		defs
	}

	#[test]
	fn svg_feathers_erode_the_footprint_and_blur_it_into_the_strength_fading_the_content() {
		let defs = filter_defs(vec![EffectOperation::Feather { distance: 12. }], 0.5);

		// Eroded by half the distance less half a pixel, blurred by a sixth of it, then fading both the full-strength content and the faded fill
		assert!(defs.contains(r#"operator="erode" radius="5.5""#), "{defs}");
		assert!(defs.contains(r#"stdDeviation="2""#), "{defs}");
		assert_eq!(defs.matches(r#"operator="in""#).count(), 2, "{defs}");
	}

	#[test]
	fn svg_masked_radius_blurs_interpolate_their_levels_by_the_luminance_of_their_radius_mask() {
		use core_types::Color;
		use graphic_types::Graphic;

		let blur = EffectOperation::Blur {
			radius_mask: Graphic::from(Color::WHITE),
			radius: 8.,
			box_blur: false,
			gamma: false,
		};
		let mut defs = String::new();
		let paints = [r#"<rect width="10" height="10" fill="white" />"#.to_string()];
		write_svg_effects_filter(&mut defs, &Effects::from_operations([blur]), 1., [DVec2::ZERO, DVec2::splat(10.)], DAffine2::IDENTITY, 1., &paints).unwrap();

		// The radius mask is drawn as an image, its luminance weighing each of the levels 0, 1, 2, 4, and 8 by a table, and the weighted blurs summed
		assert!(defs.contains("feImage"), "{defs}");
		assert!(defs.contains("0.2125 0.7154 0.0721"), "{defs}");
		assert_eq!(defs.matches(r#"<feFuncA type="table""#).count(), 5, "{defs}");
		for sigma in [1, 2, 4, 8] {
			assert!(defs.contains(&format!(r#"stdDeviation="{sigma}" color-interpolation-filters="linearRGB""#)), "{defs}");
		}
	}

	#[test]
	fn svg_convolution_kernels_turn_their_kernels_around_over_the_visible_colors() {
		let defs = filter_defs(vec![EffectOperation::convolution_kernel("0 0 0\n0 0 2\n0 0 0", Some(2.), 51., false)], 1.);

		// The matrix spans the weight reading the pixel to the right and the pixel itself, turned around, over the stack of the nearest visible colors
		assert!(
			defs.contains(r#"<feColorMatrix in="SourceGraphic" type="matrix" values="1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 255 -15""#),
			"{defs}"
		);
		assert!(defs.contains("feMerge"), "{defs}");
		assert!(
			defs.contains(r#"order="2 1" kernelMatrix="1 0" divisor="1" targetX="0" targetY="0" kernelUnitLength="1 1" edgeMode="none" bias="0.2""#),
			"{defs}"
		);
		assert!(defs.contains(r#"in2="SourceGraphic" operator="in""#), "{defs}");
		assert!(!defs.contains("-0\""), "{defs}");
	}

	#[test]
	fn svg_convolution_kernels_target_their_center_in_any_shape() {
		// The order, the turned matrix, and the target of the `feConvolveMatrix` carrying out a kernel
		let matrix_of = |text: &str| {
			let defs = filter_defs(vec![EffectOperation::convolution_kernel(text, Some(1.), 0., false)], 1.);
			let attribute = |name: &str| defs.split(&format!(r#" {name}=""#)).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or_default().to_string();
			["order", "kernelMatrix", "targetX", "targetY"].map(attribute)
		};

		// A row lists its weights from the last, centered on its middle, as a column does down, and an even count centers after its middle
		assert_eq!(matrix_of("1 2 3"), ["3 1", "3 2 1", "1", "0"]);
		assert_eq!(matrix_of("1\n2\n3"), ["1 3", "3 2 1", "0", "1"]);
		assert_eq!(matrix_of("1 2\n3 4"), ["2 2", "4 3 2 1", "1", "1"]);
	}

	#[test]
	fn svg_stylize_filters_convolve_morph_and_take_square_roots() {
		use graphic_types::MinimumMaximumMode;

		// Emboss is a convolution over middle gray, lifted back off it
		let emboss = filter_defs(vec![EffectOperation::Emboss { angle: 0., height: 2., amount: 100. }], 1.);
		assert!(emboss.contains(r#"flood-color="rgb(50%, 50%, 50%)""#) && emboss.contains(r#"kernelMatrix="1 0 -1""#), "{emboss}");

		// Find Edges sums squared Sobel gradients either way and takes their square root
		let edges = filter_defs(vec![EffectOperation::FindEdges], 1.);
		assert_eq!(edges.matches("feConvolveMatrix").count(), 4, "{edges}");
		assert!(edges.contains(r#"type="gamma" amplitude="-1" exponent="0.5" offset="1""#), "{edges}");

		// A fractional radius mixes the morphologies of the whole radii either side, and a minimum widens the region past its erosion
		let maximum = filter_defs(
			vec![EffectOperation::MinimumMaximum {
				radius: 1.5,
				mode: MinimumMaximumMode::Maximum,
			}],
			1.,
		);
		assert!(
			maximum.contains(r#"operator="dilate" radius="1 1""#) && maximum.contains(r#"operator="erode" radius="2 2""#),
			"{maximum}"
		);
		assert!(maximum.contains(r#"k2="0.5" k3="0.5""#), "{maximum}");
		let minimum = filter_defs(
			vec![EffectOperation::MinimumMaximum {
				radius: 3.,
				mode: MinimumMaximumMode::Minimum,
			}],
			1.,
		);
		assert!(minimum.contains(r#"x="-7" y="-7" width="24" height="24""#), "{minimum}");
	}

	#[test]
	fn svg_sharpens_and_high_passes_compare_against_the_blur_of_the_visible_colors() {
		// A high pass adds the inverted average to the colors around middle gray
		let high_pass = filter_defs(vec![EffectOperation::HighPass { radius: 3. }], 1.);
		assert!(high_pass.contains(r#"stdDeviation="3 3""#) && high_pass.contains(r#"k4="-0.49803918"#), "{high_pass}");

		// Without a threshold, sharpening scales the difference by the amount in one composite for the colors and one for the coverage
		let sharpen = |threshold, edges_only| {
			let operation = EffectOperation::Sharpen {
				amount: 150.,
				radius: 2.,
				threshold,
				edges_only,
			};
			filter_defs(vec![operation], 1.)
		};
		let plain = sharpen(0., false);
		assert_eq!(plain.matches(r#"k2="2.5" k3="-1.5""#).count(), 2, "{plain}");

		// A threshold maps the difference through a table, and Edges Only averages the four neighbors in place of the blur
		assert!(sharpen(10., false).contains(r#"type="table""#));
		let edges_only = sharpen(0., true);
		assert!(
			edges_only.contains(r#"kernelMatrix="0 0.25 0 0.25 0 0.25 0 0.25 0""#) && !edges_only.contains("feGaussianBlur"),
			"{edges_only}"
		);
	}

	#[test]
	fn svg_speckle_and_dissolve_stand_in_turbulence_for_the_random_fields() {
		use graphic_types::NoiseDistribution;

		// The noise from a quarter to three quarters becomes offsets up to the amount either way
		let speckle = filter_defs(
			vec![EffectOperation::Speckle {
				amount: 25.,
				distribution: NoiseDistribution::Uniform,
				monochromatic: false,
				seed: 7,
			}],
			1.,
		);
		assert!(speckle.contains(r#"type="fractalNoise" baseFrequency="1" numOctaves="1" seed="7""#), "{speckle}");
		assert!(speckle.contains(r#"k2="1" k3="1" k4="-0.5""#), "{speckle}");

		// Dissolve keeps the covered pixels where the noise falls below its cutoff
		let dissolve = filter_defs(vec![EffectOperation::Dissolve { opacity: 50., seed: 2 }], 1.);
		assert!(dissolve.contains(r#"seed="2""#) && dissolve.contains(r#"type="discrete""#), "{dissolve}");
	}

	#[test]
	fn svg_motion_blurs_blur_along_each_axis_their_line_spans_and_radial_blurs_leave_the_content_as_it_is() {
		let motion_blur = filter_defs(
			vec![EffectOperation::MotionBlur {
				angle: 0.,
				distance: -12.,
				gamma: false,
			}],
			1.,
		);
		assert!(
			motion_blur.contains(r#"stdDeviation="3.4641"#) && motion_blur.contains(r#" 0" color-interpolation-filters="linearRGB""#),
			"{motion_blur}"
		);

		let radial_blur = filter_defs(
			vec![EffectOperation::RadialBlur {
				method: graphic_types::RadialBlurMethod::Spin,
				amount: 30.,
				transform: glam::DAffine2::IDENTITY,
				gamma: false,
			}],
			1.,
		);
		assert!(!radial_blur.contains("feGaussianBlur"), "{radial_blur}");
	}

	#[test]
	fn svg_leaves_warps_displacements_and_pixelations_out() {
		use graphic_types::vector_types::GradientSpread;
		use graphic_types::{DisplaceMode, Graphic};

		let transform = glam::DAffine2::from_scale(DVec2::splat(10.));
		let warps = vec![
			EffectOperation::Ripple {
				amount: 100.,
				size: 16.,
				edge_mode: GradientSpread::Pad,
			},
			EffectOperation::Displace {
				mode: DisplaceMode::Angle,
				displacement: Graphic::from(core_types::Color::WHITE),
				angle: 0.,
				distance: 10.,
				x_displacement: Graphic::default(),
				y_displacement: Graphic::default(),
				offset: DVec2::ZERO,
				edge_mode: GradientSpread::Clear,
			},
			EffectOperation::Twirl { angle: 90., transform },
			EffectOperation::Pinch { amount: 50., transform },
			EffectOperation::Spherize {
				amount: 100.,
				cylindrical: false,
				transform,
			},
			EffectOperation::PolarCoordinates { inverse: false, transform },
			EffectOperation::Warp {
				style: graphic_types::WarpStyle::Flag,
				bend: 50.,
				horizontal_distortion: 0.,
				vertical_distortion: 0.,
				vertical: false,
				transform,
			},
			EffectOperation::Pixelate { cell_size: 4., offset: DVec2::ZERO },
			EffectOperation::ColorHalftone {
				radius: 4.,
				red_angle: 108.,
				green_angle: 162.,
				blue_angle: 90.,
				offset: DVec2::ZERO,
				phase: 0.,
			},
		];
		let defs = filter_defs(warps, 1.);
		assert!(!defs.contains("feDisplacementMap") && !defs.contains("feGaussianBlur"), "{defs}");
	}
}
