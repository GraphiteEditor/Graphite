//! The kernel the Blend If node composites its content over what lies beneath it with.

use crate::{Lut1d, RasterKernel, ToGpuParams, Wgsl, gpu_params};
use core_types::Color;
use core_types::blending::BlendMode;
use graphic_types::blend_if::{BlendIfRanges, ChannelRanges};

/// The content (input 0) composited over what lies beneath it (input 1), both straight and linear, as what the content then draws normally over it,
/// shown only where the levels of its own colors and those beneath it fall within the `ranges`, and blended by `blend_mode` as a layer does.
/// The `strength` moves the content toward the mode's neutral color where it does that (see [`BlendMode::strength_moves_toward_neutral`]), and should be 1 for other modes.
#[derive(Clone, Debug)]
pub struct BlendIfComposite {
	pub ranges: BlendIfRanges,
	pub blend_mode: BlendMode,
	pub strength: f32,
}

gpu_params! {
	pub struct BlendIfCompositeParams {
		content_weights: Lut1d,
		underlying_weights: Lut1d,
		blend_mode: BlendMode,
		strength: f32,
	}
}

/// The weight of each level of the gray, red, green, and blue channels, as a table with one entry per level.
fn level_weights(ranges: &ChannelRanges) -> Lut1d {
	Lut1d(
		ranges
			.level_weights()
			.into_iter()
			.map(|weights| weights.map(|weight| weight as f32))
			.map(|[gray, red, green, blue]| Color::from_rgbaf32_unchecked(gray, red, green, blue))
			.collect(),
	)
}

impl ToGpuParams for BlendIfComposite {
	type Params = BlendIfCompositeParams;
	fn to_params(&self) -> BlendIfCompositeParams {
		BlendIfCompositeParams {
			content_weights: level_weights(&self.ranges.content),
			underlying_weights: level_weights(&self.ranges.underlying),
			blend_mode: self.blend_mode,
			strength: self.strength,
		}
	}
}

impl RasterKernel for BlendIfComposite {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(format!(
			"{}\n{}\n{}",
			include_str!("wgsl/blending.wgsl"),
			include_str!("wgsl/effect_blend.wgsl"),
			include_str!("wgsl/blend_if_composite.wgsl")
		))
	}
}
