//! The SVG filter primitives carrying out the filter effects like the GPU passes do, as far as SVG can express them.

use super::{SvgBeneath, SvgFilterPrimitives};
use graphic_types::masks::{FEATHER_FOOTPRINT_ALPHA, feather_parts};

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
}
