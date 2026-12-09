//! The kernels blending one color with another.

use crate::{MapColor, Wgsl, gpu_param_enum, gpu_params};
use core_types::blending::{BlendMode, apply_blend_mode};
use core_types::color::Color;

gpu_param_enum!(i32: BlendMode);

gpu_params! {
	#[derive(Clone)]
	pub(crate) struct ColorOverlay {
		pub(crate) color: Color,
		pub(crate) blend_mode: BlendMode,
		pub(crate) opacity: f32,
	}
}

impl MapColor for ColorOverlay {
	fn map_cpu(&self, pixel: Color) -> Color {
		let overlay = apply_blend_mode(self.color, pixel, self.blend_mode);
		let mix = |image: f32, overlay: f32| image + (overlay - image) * self.opacity;

		Color::from_rgbaf32_unchecked(mix(pixel.r(), overlay.r()), mix(pixel.g(), overlay.g()), mix(pixel.b(), overlay.b()), pixel.a())
	}

	fn wgsl() -> Wgsl {
		Wgsl::function(format!("{}\n{}", include_str!("wgsl/blending.wgsl"), include_str!("wgsl/color_overlay.wgsl")))
	}
}

/// The blend mode's mix of straight gamma-encoded `backdrop` and `paint` colors, as layers and the effects' pieces blend, matching the GPU's `blend_gamma`.
pub fn blend_gamma(backdrop: [f32; 3], paint: [f32; 3], blend_mode: BlendMode) -> [f32; 3] {
	match blend_mode {
		// The component modes encode the colors they're given themselves
		BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => {
			let color = |[red, green, blue]: [f32; 3]| Color::from_gamma_srgb_channels(red, green, blue, 1.);
			let [red, green, blue, _] = apply_blend_mode(color(paint), color(backdrop), blend_mode).to_gamma_srgb_channels();
			[red, green, blue]
		}
		_ => {
			let color = |[red, green, blue]: [f32; 3]| Color::from_rgbaf32_unchecked(red, green, blue, 1.);
			let blended = apply_blend_mode(color(paint), color(backdrop), blend_mode);
			[blended.r(), blended.g(), blended.b()].map(|channel| channel.clamp(0., 1.))
		}
	}
}
