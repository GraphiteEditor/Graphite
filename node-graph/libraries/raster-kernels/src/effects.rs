//! The kernels of the passes that carry out an item's effects on the pixels of its content.
//! They work on images of premultiplied gamma-encoded channels, as Vello GPU blends, and on coverage held in every channel.

use crate::{Lut1d, RasterKernel, Wgsl, gpu_params};
use core_types::Color;
use core_types::blending::BlendMode;
use core_types::transfer_curve::TransferCurve;
use graphic_types::effects::{GRADIENT_GLOW_FADE, GRADIENT_TABLE_SIZE, GlowFill};

/// A color as the premultiplied, gamma-encoded channels the passes work with, carried in a [`Color`] to be passed to them.
pub fn premultiplied_gamma_channels(color: Color) -> Color {
	let [red, green, blue, alpha] = color.to_gamma_srgb_channels();
	Color::from_rgbaf32_unchecked(red * alpha, green * alpha, blue * alpha, alpha)
}

gpu_params! {
	/// The straight-alpha linear-light content, placed where its input lies, as the channels the passes work with, multiplied by `amount`.
	#[derive(Clone)]
	pub struct EffectEncode {
		pub amount: f32,
	}
}

impl RasterKernel for EffectEncode {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_encode.wgsl"))
	}
}

gpu_params! {
	/// Content already in the channels the passes work with, as Vello GPU renders it, multiplied by `amount`.
	#[derive(Clone)]
	pub struct Fade {
		pub amount: f32,
	}
}

impl RasterKernel for Fade {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_fade.wgsl"))
	}
}

gpu_params! {
	/// The channels the passes work with, back into straight-alpha linear-light colors.
	#[derive(Clone)]
	pub struct EffectDecode {}
}

impl RasterKernel for EffectDecode {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_decode.wgsl"))
	}
}

gpu_params! {
	/// The coverage of the content's silhouette, or of the area outside it if `inverse`, cast by its input's placement.
	#[derive(Clone)]
	pub struct CastSilhouette {
		pub inverse: bool,
	}
}

impl RasterKernel for CastSilhouette {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_cast_silhouette.wgsl"))
	}
}

gpu_params! {
	/// The most coverage of its three inputs, the same coverage placed at the pixel and a step to either side along an axis.
	#[derive(Clone)]
	pub struct Dilate {}
}

impl RasterKernel for Dilate {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_dilate.wgsl"))
	}
}

gpu_params! {
	/// A silhouette's coverage in `color`, given as [`premultiplied_gamma_channels`].
	#[derive(Clone)]
	pub struct Tint {
		pub color: Color,
	}
}

impl RasterKernel for Tint {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_tint.wgsl"))
	}
}

gpu_params! {
	/// Stacks a silhouette's coverage, tinted `color` (given as [`premultiplied_gamma_channels`]), over the shadows and glows beneath the content.
	#[derive(Clone)]
	pub struct Accumulate {
		pub color: Color,
	}
}

impl RasterKernel for Accumulate {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_accumulate.wgsl"))
	}
}

gpu_params! {
	/// The image with a tinted piece, premultiplied as the passes work with, placed over it within the full-strength content and mixed with its colors by `blend_mode`.
	#[derive(Clone)]
	pub struct CompositeWithin {
		pub blend_mode: BlendMode,
	}
}

impl RasterKernel for CompositeWithin {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(blended(include_str!("wgsl/effect_composite_within.wgsl")))
	}
}

gpu_params! {
	/// A layer (input 0) blended by `blend_mode` onto the layers below it (input 1), both premultiplied as the passes work with.
	#[derive(Clone)]
	pub struct BlendLayer {
		pub blend_mode: BlendMode,
	}
}

impl RasterKernel for BlendLayer {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(blended(include_str!("wgsl/effect_blend_layer.wgsl")))
	}
}

/// A kernel's source preceded by the blend modes and [`blend_gamma`](../wgsl/effect_blend.wgsl) it calls.
fn blended(kernel: &str) -> String {
	format!("{}\n{}\n{kernel}", include_str!("wgsl/blending.wgsl"), include_str!("wgsl/effect_blend.wgsl"))
}

gpu_params! {
	/// The image with the shadows and glows beneath it, each already knocked out as far as the content hides it.
	#[derive(Clone)]
	pub struct CompositeBeneath {}
}

impl RasterKernel for CompositeBeneath {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_composite_beneath.wgsl"))
	}
}

gpu_params! {
	/// The coverage of everything a coverage doesn't cover.
	#[derive(Clone)]
	pub struct InvertCoverage {}
}

impl RasterKernel for InvertCoverage {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_invert_coverage.wgsl"))
	}
}

gpu_params! {
	/// The coverage of satin's shading, from the two casts of the silhouette.
	#[derive(Clone)]
	pub struct SatinShading {
		pub invert: bool,
	}
}

impl RasterKernel for SatinShading {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_satin.wgsl"))
	}
}

gpu_params! {
	/// Starts a jump flood from the texels the content's silhouette covers at all, or leaves uncovered at all if `inward`, each placing the edge within it by its coverage.
	#[derive(Clone)]
	pub struct JumpFloodSeed {
		pub inward: bool,
	}
}

impl RasterKernel for JumpFloodSeed {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_jump_flood_seed.wgsl"))
	}
}

gpu_params! {
	/// One step of a jump flood, spreading the nearest seeds found so far by `step` texels.
	#[derive(Clone)]
	pub struct JumpFloodStep {
		pub step: i32,
	}
}

impl RasterKernel for JumpFloodStep {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_jump_flood_step.wgsl"))
	}
}

gpu_params! {
	/// The coverage of the band `width` texels wide along the silhouette's edge, from a finished jump flood.
	#[derive(Clone)]
	pub struct EdgeBand {
		pub width: f32,
	}
}

impl RasterKernel for EdgeBand {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_edge_band.wgsl"))
	}
}

gpu_params! {
	/// A bevel's height from 0 to 1, from the two finished jump floods across the silhouette's edge. `style` is a [`graphic_types::BevelStyle`].
	#[derive(Clone)]
	pub struct BevelHeight {
		pub size: f32,
		pub style: u32,
	}
}

impl RasterKernel for BevelHeight {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_bevel_height.wgsl"))
	}
}

gpu_params! {
	/// The coverage of a bevel's highlight, or if `shadow` of its shadow, from its height lit from the direction of the unit vector `light`.
	#[derive(Clone)]
	pub struct BevelShading {
		pub slope: f32,
		pub light_x: f32,
		pub light_y: f32,
		pub light_z: f32,
		pub shadow: bool,
	}
}

impl RasterKernel for BevelShading {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_bevel_shading.wgsl"))
	}
}

gpu_params! {
	/// The first image, emptied wherever the second is empty, since an adjustment that changes alpha would otherwise conjure content from the empty space around it.
	#[derive(Clone)]
	pub struct KeepEmpty {}
}

impl RasterKernel for KeepEmpty {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_keep_empty.wgsl"))
	}
}

gpu_params! {
	/// The image (input 0) with a straight-alpha linear-light paint (input 1) mixed over its colors by a blend mode, as much as the paint covers and `opacity` lets it, keeping the image's alpha.
	#[derive(Clone)]
	pub struct PaintOverlay {
		pub blend_mode: BlendMode,
		pub opacity: f32,
	}
}

impl RasterKernel for PaintOverlay {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(format!("{}\n{}", include_str!("wgsl/blending.wgsl"), include_str!("wgsl/effect_paint_overlay.wgsl")))
	}
}

gpu_params! {
	/// What lies beneath the content (input 0) hidden behind the content at full strength (input 1), where the `fill` fades the content showing over it.
	#[derive(Clone)]
	pub struct KnockOut {
		pub fill: f32,
	}
}

impl RasterKernel for KnockOut {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_knock_out.wgsl"))
	}
}

/// How many evenly spaced samples of a contour the passes look it up in, interpolating between them.
pub const CONTOUR_TABLE_SIZE: usize = 1024;

gpu_params! {
	/// A shadow or glow's strength from 0 to 1, strengthened by its `range` fraction and, if it `reshapes`, reshaped by its `contour`.
	#[derive(Clone)]
	pub struct ShapeStrength {
		pub range: f32,
		pub reshapes: bool,
		pub contour: Lut1d,
	}
}

impl ShapeStrength {
	/// The kernel shaping a strength by its `range` percentage and `contour`, or `None` where they leave it as it is.
	pub fn new(range: f64, contour: &TransferCurve) -> Option<Self> {
		if range >= 100. && contour.is_identity() {
			return None;
		}

		let reshapes = !contour.is_identity();
		let entries = match reshapes {
			true => {
				let evaluator = contour.evaluator();
				let last = (CONTOUR_TABLE_SIZE - 1) as f64;
				(0..CONTOUR_TABLE_SIZE)
					.map(|index| Color::from_rgbaf32_unchecked(0., 0., 0., evaluator.evaluate(index as f64 / last).clamp(0., 1.) as f32))
					.collect()
			}
			false => vec![Color::TRANSPARENT, Color::BLACK],
		};

		Some(Self {
			range: (range.clamp(1., 100.) / 100.) as f32,
			reshapes,
			contour: Lut1d(entries),
		})
	}
}

impl RasterKernel for ShapeStrength {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_shape_strength.wgsl"))
	}
}

gpu_params! {
	/// A precise glow's strength from 0 to 1 by each texel's distance to its nearest seed, through half at the grown edge `grow` texels out and to none `unit` texels past the `size`.
	#[derive(Clone)]
	pub struct PreciseFalloff {
		pub grow: f32,
		pub size: f32,
		pub unit: f32,
	}
}

impl RasterKernel for PreciseFalloff {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_precise_falloff.wgsl"))
	}
}

gpu_params! {
	/// A gradient glow's color from its strength after its range and contour (input 0) and before them (input 1), from the `gradient`'s straight gamma-encoded samples.
	#[derive(Clone)]
	pub struct GlowTint {
		pub gradient: Lut1d,
		pub opacity: f32,
		pub fades: bool,
		pub fade: f32,
	}
}

impl GlowTint {
	/// The kernel tinting a glow with the `fill`'s gradient, held under its fade if it `fades`, or `None` for a solid fill, which [`Tint`] tints.
	pub fn new(fill: &GlowFill, fades: bool) -> Option<Self> {
		let (samples, opacity) = fill.gradient_samples(GRADIENT_TABLE_SIZE)?;
		let entries = samples.into_iter().map(|[red, green, blue, alpha]| Color::from_rgbaf32_unchecked(red, green, blue, alpha)).collect();

		Some(Self {
			gradient: Lut1d(entries),
			opacity,
			fades,
			fade: GRADIENT_GLOW_FADE as f32,
		})
	}
}

impl RasterKernel for GlowTint {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_glow_tint.wgsl"))
	}
}
