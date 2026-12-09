//! The SVG filter primitives carrying out the filter effects like the GPU passes do, as far as SVG can express them.

use super::{SvgBeneath, SvgFilterPrimitives};
use graphic_types::MaskMode;
use graphic_types::masks::{FEATHER_FOOTPRINT_ALPHA, feather_parts, masked_radius_blur_weight};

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
}
