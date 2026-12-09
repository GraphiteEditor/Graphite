//! The definitions shared by every renderer for masking content by another graphic and feathering it toward its edges.

use core_types::graphene_hash::CacheHash;
use dyn_any::DynAny;

/// Which part of a graphic masks the content.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Dropdown)]
pub enum MaskMode {
	/// White shows the content and black hides it, with transparent areas also hiding it. Brightness is judged by weighting the gamma-encoded RGB channels by `0.3, 0.59, 0.11`.
	///
	/// This matches the Luminosity family of blend modes.
	#[default]
	Luminance,
	/// Like Luminance, but brightness is judged by weighting the gamma-encoded RGB channels by `0.2125, 0.7154, 0.0721`, so greens show more of the content, and reds and blues less.
	///
	/// SVG luminance masks use this, so masks brought in from SVG keep their look.
	#[label("Luminance (SVG)")]
	LuminanceSvg,
	/// Opaque areas show the content and transparent areas hide it, whatever their colors.
	Alpha,
}

/// The weights of the red, green, and blue channels in the luminance of a mask in the `Luminance` mode, taken on gamma-encoded channels, those the Luminosity family of blend modes uses.
pub const MASK_LUMINANCE_WEIGHTS: [f32; 3] = [0.3, 0.59, 0.11];

/// The weights of the red, green, and blue channels in SVG's `luminanceToAlpha`, taken on gamma-encoded channels as an SVG mask does.
/// They weigh the luminance of a mask in the `LuminanceSvg` mode and of the maps that vary other effects, which SVG reads by `luminanceToAlpha`.
pub const SVG_LUMINANCE_WEIGHTS: [f32; 3] = [0.2125, 0.7154, 0.0721];

impl MaskMode {
	/// The weights of a mask graphic's premultiplied gamma-encoded red, green, blue, and alpha channels that sum to how much it shows the content.
	pub fn channel_weights(self) -> [f32; 4] {
		let ([red, green, blue], alpha) = match self {
			Self::Luminance => (MASK_LUMINANCE_WEIGHTS, 0.),
			Self::LuminanceSvg => (SVG_LUMINANCE_WEIGHTS, 0.),
			Self::Alpha => ([0.; 3], 1.),
		};
		[red, green, blue, alpha]
	}
}

/// How much a pixel of the mask graphic, given as premultiplied gamma-encoded channels, shows the content, from 0 to 1.
/// The luminance of premultiplied channels is that of the straight color times its alpha, so transparent areas hide the content in every mode.
pub fn mask_coverage(channels: [f32; 4], mode: MaskMode) -> f32 {
	let coverage: f32 = channels.into_iter().zip(mode.channel_weights()).map(|(channel, weight)| channel * weight).sum();
	coverage.clamp(0., 1.)
}

/// The slope and intercept of the line mapping a mask's feathered coverage to how much it shows the content, flipped if `invert`.
/// For PSD interop, the `density` percentage scales how much the mask hides, so at 50% the content shows at half strength where the mask hides it fully.
pub fn mask_density_line(density: f64, invert: bool) -> (f32, f32) {
	let density = (density / 100.).clamp(0., 1.) as f32;
	match invert {
		false => (density, 1. - density),
		true => (-density, 1.),
	}
}

/// The standard deviation, in document pixels, of the Gaussian blur a mask's `feather` softens it by.
/// For PSD interop, this is the feather radius, within 4 levels on hard edges of PSD's own kernel, which approximates the same Gaussian.
pub fn mask_feather_sigma(feather: f64) -> f64 {
	feather.max(0.)
}

/// The alpha at or below which a feather counts content as absent, half an 8-bit level, so the faint tail of a blur doesn't count as content, though an 8-bit image's faintest alpha does.
pub const FEATHER_FOOTPRINT_ALPHA: f32 = 0.5 / 255.;

/// How far a feather of `distance` erodes the content's footprint, and the standard deviation of the Gaussian softening the eroded footprint, in the same units.
///
/// A feather multiplies the content by a strength made this way. The footprint is where the content's alpha exceeds [`FEATHER_FOOTPRINT_ALPHA`].
/// Its edge falls within the pixels bordering the absent area by their alpha relative to the largest beside them, so translucent content places it as opaque content does.
/// It is eroded by half the distance, measured in straight lines, then blurred by a Gaussian reaching three standard deviations, which end at the footprint's edge.
/// Across a straight edge, the strength rises along the normal distribution's cumulative curve from nothing at the edge, through half at half the distance, to full at the distance. Parts thinner than the distance fade away entirely.
/// A gap between parts counts as an edge only once it swallows a whole pixel, so gaps one to two pixels wide feather or not depending on where they fall on the pixel grid.
pub fn feather_parts(distance: f64) -> (f64, f64) {
	let distance = distance.max(0.);
	(distance / 2., distance / 6.)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn luminance_modes_weigh_pure_red_green_and_blue_by_their_own_weights() {
		let level = |channels: [f32; 4], mode| (mask_coverage(channels, mode) * 255.).round() as u8;
		let primaries = [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 1.]];

		assert_eq!(primaries.map(|primary| level(primary, MaskMode::Luminance)), [77, 150, 28]);
		assert_eq!(primaries.map(|primary| level(primary, MaskMode::LuminanceSvg)), [54, 182, 18]);
		assert_eq!(primaries.map(|primary| level(primary, MaskMode::Alpha)), [255; 3]);

		// Premultiplied channels count the color by its alpha
		assert_eq!(level([0., 0.5, 0., 0.5], MaskMode::Luminance), 75);
	}
}
