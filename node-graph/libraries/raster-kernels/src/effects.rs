//! The kernels of the passes that carry out an item's effects on the pixels of its content.
//! They work on images of premultiplied gamma-encoded channels, as Vello GPU blends, and on coverage held in every channel.

use crate::{Lut1d, RasterKernel, Wgsl, gpu_param_enum, gpu_params};
use core_types::Color;
use core_types::blending::BlendMode;
use core_types::transfer_curve::TransferCurve;
use glam::DAffine2;
use graphic_types::effects::{GRADIENT_GLOW_FADE, GRADIENT_TABLE_SIZE, GlowFill};
use graphic_types::filters::{FieldSampling, RandomField};
use graphic_types::masks::{MaskMode, masked_radius_blur_interpolation};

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
	/// The content as [`EffectEncode`] takes it, averaged across the span each output pixel covers along its x axis, `step_x`, `step_y` input texels long, from `count` samples,
	/// for pixels laid along a motion blur's line, each spanning many of the content's along it.
	#[derive(Clone)]
	pub struct EffectEncodeAveraged {
		pub amount: f32,
		pub step_x: f32,
		pub step_y: f32,
		pub count: u32,
	}
}

impl RasterKernel for EffectEncodeAveraged {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_encode_averaged.wgsl"))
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

gpu_params! {
	/// A layer (input 0) blended by `blend_mode` onto what lies beneath it (input 1), both premultiplied as the passes work with, as what the layer then draws normally over it.
	/// The `strength` (from 0 to 1) moves the layer toward the mode's neutral color where it does that (see [`BlendMode::strength_moves_toward_neutral`]), and should be 1 for other modes.
	#[derive(Clone)]
	pub struct BlendOntoBackdrop {
		pub blend_mode: BlendMode,
		pub strength: f32,
	}
}

impl RasterKernel for BlendOntoBackdrop {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(blended(include_str!("wgsl/effect_blend_onto_backdrop.wgsl")))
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
	/// A chiseled bevel's height plus a half, from 0 at its slopes' foot to 1 on their top, from the nearest seeds outside the content (input 0) and inside it (input 1),
	/// held from `low` to `high` texels across the edge and spanning twice `reach`. A `soft` chisel measures straight across the edge.
	#[derive(Clone)]
	pub struct ChiselHeight {
		pub low: f32,
		pub high: f32,
		pub reach: f32,
		pub soft: bool,
	}
}

impl RasterKernel for ChiselHeight {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_chisel_height.wgsl"))
	}
}

/// What [`BevelLit`] gives for each texel of a bevel's surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum BevelLighting {
	/// How much brighter than flat ground it's lit, negative where darker.
	Brighter,
	Highlight,
	Shadow,
}

impl From<BevelLighting> for u32 {
	fn from(lighting: BevelLighting) -> Self {
		lighting as u32
	}
}

gpu_param_enum!(u32: BevelLighting);

gpu_params! {
	/// How a bevel's surface (input 0, its height plus a half) rising `rise` texels per unit of height is lit by the unit vector `light` toward the light, as the `amount` says.
	/// If it `reshapes`, the `slope_contour` reshapes the height across the `range` fraction of a slope of the `style` (0 inner, 1 outer, 2 emboss), continued past its ends
	/// along `start_slope` and `end_slope`. The texture (input 1, straight linear) sinks it by its gray times `texture_depth`. If `antialiased`, nine samples across each texel are averaged.
	#[derive(Clone)]
	pub struct BevelLit {
		pub rise: f32,
		pub light_x: f32,
		pub light_y: f32,
		pub light_z: f32,
		pub amount: BevelLighting,
		pub reshapes: bool,
		pub style: u32,
		pub range: f32,
		pub start_slope: f32,
		pub end_slope: f32,
		pub texture_depth: f32,
		pub antialiased: bool,
		pub slope_contour: Lut1d,
	}
}

impl RasterKernel for BevelLit {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(format!("{}\n{}", include_str!("wgsl/effect_bevel_amount_of.wgsl"), include_str!("wgsl/effect_bevel_lit.wgsl")))
	}
}

gpu_params! {
	/// A bevel's highlight, or if `shadow` its shadow, from how much brighter than flat ground of brightness `light_z` it's lit (input 0), reshaped by the `gloss_contour` if `glossy`,
	/// averaged across each texel if `antialiased`, and held under the height above the foot (input 1, the height plus a half) over the `fade` if it `fades`.
	#[derive(Clone)]
	pub struct BevelAmount {
		pub light_z: f32,
		pub shadow: bool,
		pub glossy: bool,
		pub antialiased: bool,
		pub fades: bool,
		pub fade: f32,
		pub gloss_contour: Lut1d,
	}
}

impl RasterKernel for BevelAmount {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(format!("{}\n{}", include_str!("wgsl/effect_bevel_amount_of.wgsl"), include_str!("wgsl/effect_bevel_amount.wgsl")))
	}
}

/// A contour's values from 0 to 1 at [`CONTOUR_TABLE_SIZE`] evenly spaced places across 0 to 1, in the alpha channel of a table a kernel interpolates, or two entries of a straight line if it's the identity.
pub fn contour_table(contour: &TransferCurve) -> Lut1d {
	if contour.is_identity() {
		return Lut1d(vec![Color::TRANSPARENT, Color::BLACK]);
	}
	let evaluator = contour.evaluator();
	let last = (CONTOUR_TABLE_SIZE - 1) as f64;
	Lut1d(
		(0..CONTOUR_TABLE_SIZE)
			.map(|index| Color::from_rgbaf32_unchecked(0., 0., 0., evaluator.evaluate(index as f64 / last).clamp(0., 1.) as f32))
			.collect(),
	)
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

gpu_params! {
	/// A band's coverage (input 0) of a contour gradient run across an outline, from each texel's nearest seeds inside the content (input 1) and outside it (input 2):
	/// its place starts `start` texels past the edge and spans `span` inward, looked up in the `gradient`'s straight gamma-encoded samples and faded by its `opacity`.
	#[derive(Clone)]
	pub struct ContourGradientBand {
		pub gradient: Lut1d,
		pub opacity: f32,
		pub start: f32,
		pub span: f32,
	}
}

impl ContourGradientBand {
	/// The kernel painting a band with the `fill`'s gradient from `start` and across `span` texels, or `None` for a solid fill.
	pub fn new(fill: &GlowFill, start: f64, span: f64) -> Option<Self> {
		let (samples, opacity) = fill.gradient_samples(GRADIENT_TABLE_SIZE)?;
		let entries = samples.into_iter().map(|[red, green, blue, alpha]| Color::from_rgbaf32_unchecked(red, green, blue, alpha)).collect();

		Some(Self {
			gradient: Lut1d(entries),
			opacity,
			start: start as f32,
			span: span as f32,
		})
	}
}

impl RasterKernel for ContourGradientBand {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_contour_gradient_band.wgsl"))
	}
}

gpu_params! {
	/// A band's coverage (input 0) of a straight-alpha linear-light paint (input 1).
	#[derive(Clone)]
	pub struct PaintBand {}
}

impl RasterKernel for PaintBand {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_paint_band.wgsl"))
	}
}

gpu_params! {
	/// A glow roughened by grain from its strength after its range and contour (input 0) and before them (input 1), as [`GlowFill::grained_color_at`] paints it.
	/// The grain is one random value per cell of the effect space, sampled across each texel as `FieldSampling` places them, and reaches only the texels
	/// within `reach` of the content's edge by their nearest seeds outside it (input 2) if `limited`.
	#[derive(Clone)]
	pub struct GlowGrain {
		pub gradient: Lut1d,
		pub is_gradient: bool,
		/// A solid fill's straight gamma-encoded color, with its alpha.
		pub color: Color,
		/// A gradient fill's opacity.
		pub opacity: f32,
		pub fades: bool,
		pub fade: f32,
		pub noise: f32,
		pub jitter: f32,
		pub deviation_scale: f32,
		pub origin_cell_x: i32,
		pub origin_cell_y: i32,
		pub origin_fraction_x: f32,
		pub origin_fraction_y: f32,
		pub axis_x_x: f32,
		pub axis_x_y: f32,
		pub axis_y_x: f32,
		pub axis_y_y: f32,
		pub count_x: u32,
		pub count_y: u32,
		pub spread_x: f32,
		pub spread_y: f32,
		pub seed: u32,
		pub limited: bool,
		pub reach: f32,
	}
}

impl GlowGrain {
	/// The kernel roughening a glow filled by `fill` with its `noise` and `jitter` percentages and `seed`, held under its fade if it `fades`,
	/// on texels `pixels_to_effect` places in the effect space, or `None` if the grain changes nothing.
	pub fn new(fill: &GlowFill, noise: f64, jitter: f64, seed: i64, fades: bool, pixels_to_effect: DAffine2) -> Option<Self> {
		let [noise, jitter] = fill.grain_amounts(noise, jitter)?;
		let sampling = FieldSampling::new(pixels_to_effect);
		let (gradient, opacity) = match fill.gradient_samples(GRADIENT_TABLE_SIZE) {
			Some((samples, opacity)) => (
				samples.into_iter().map(|[red, green, blue, alpha]| Color::from_rgbaf32_unchecked(red, green, blue, alpha)).collect(),
				opacity,
			),
			None => (vec![Color::TRANSPARENT], 1.),
		};
		let color = match fill {
			GlowFill::Solid(color) => {
				let [red, green, blue, alpha] = color.to_gamma_srgb_channels();
				Color::from_rgbaf32_unchecked(red, green, blue, alpha)
			}
			GlowFill::Gradient { .. } => Color::TRANSPARENT,
		};

		Some(Self {
			gradient: Lut1d(gradient),
			is_gradient: matches!(fill, GlowFill::Gradient { .. }),
			color,
			opacity,
			fades,
			fade: GRADIENT_GLOW_FADE as f32,
			noise: noise as f32,
			jitter: jitter as f32,
			deviation_scale: sampling.deviation_scale as f32,
			origin_cell_x: sampling.origin_cell.x,
			origin_cell_y: sampling.origin_cell.y,
			origin_fraction_x: sampling.origin_fraction.x as f32,
			origin_fraction_y: sampling.origin_fraction.y as f32,
			axis_x_x: sampling.pixel_axes.x_axis.x as f32,
			axis_x_y: sampling.pixel_axes.x_axis.y as f32,
			axis_y_x: sampling.pixel_axes.y_axis.x as f32,
			axis_y_y: sampling.pixel_axes.y_axis.y as f32,
			count_x: sampling.counts.x,
			count_y: sampling.counts.y,
			spread_x: sampling.spreads.x as f32,
			spread_y: sampling.spreads.y as f32,
			seed: RandomField::GlowGrain.seed(seed),
			limited: false,
			reach: 0.,
		})
	}

	/// The grain kept to texels no farther than `reach` texels from the content's edge.
	pub fn within(self, reach: f64) -> Self {
		Self {
			limited: true,
			reach: reach as f32,
			..self
		}
	}
}

impl RasterKernel for GlowGrain {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_glow_grain.wgsl"))
	}
}

gpu_params! {
	/// How much a mask graphic (input 0, straight linear) shows the content, from its premultiplied gamma-encoded channels weighted by the `weights` of a [`MaskMode`].
	#[derive(Clone)]
	pub struct MaskCoverage {
		pub weights: [f32; 4],
	}
}

impl MaskCoverage {
	pub fn new(mode: MaskMode) -> Self {
		Self { weights: mode.channel_weights() }
	}
}

impl RasterKernel for MaskCoverage {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_mask_coverage.wgsl"))
	}
}

gpu_params! {
	/// An image (input 0) shown as much as a mask's coverage (input 1) mapped by `slope` and `intercept`, as `mask_density_line` gives them.
	#[derive(Clone)]
	pub struct MaskApply {
		pub slope: f32,
		pub intercept: f32,
	}
}

impl RasterKernel for MaskApply {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_mask_apply.wgsl"))
	}
}

gpu_params! {
	/// The coverage of the area outside the footprint of the content (input 0), where its alpha exceeds `footprint_alpha`, with its edge placed within the texels bordering it by their alpha,
	/// as `feather_parts` describes it.
	#[derive(Clone)]
	pub struct FeatherOutside {
		pub footprint_alpha: f32,
	}
}

impl RasterKernel for FeatherOutside {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_feather_outside.wgsl"))
	}
}

gpu_params! {
	/// How much the footprint eroded by `erosion` texels covers each texel, from its nearest seed outside the footprint (input 0) and the coverage of the area outside it (input 1).
	#[derive(Clone)]
	pub struct FeatherErode {
		pub erosion: f32,
	}
}

impl RasterKernel for FeatherErode {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_feather_erode.wgsl"))
	}
}

gpu_params! {
	/// Premultiplied gamma-encoded channels as premultiplied linear-light ones, which a box blur in linear light sums.
	#[derive(Clone)]
	pub struct PremultipliedLinear {}
}

impl RasterKernel for PremultipliedLinear {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_premultiplied_linear.wgsl"))
	}
}

gpu_params! {
	/// The level below a masked radius blur's luminance (input 0, in alpha) and the share of the level above, from the `blends` table of each 8-bit code's,
	/// in red and green, matching `masked_radius_blur_interpolation`.
	#[derive(Clone)]
	pub struct MaskedBlurInterpolation {
		pub blends: Lut1d,
	}
}

impl MaskedBlurInterpolation {
	/// The kernel interpolating between the masked radius blur's `levels` (from `masked_radius_blur_levels`).
	pub fn new(levels: &[f64]) -> Self {
		let blends = (0..=255_u8)
			.map(|code| {
				let (below, above_parts) = masked_radius_blur_interpolation(code, levels);
				Color::from_rgbaf32_unchecked(below as f32, above_parts as f32 / 255., 0., 0.)
			})
			.collect();
		Self { blends: Lut1d(blends) }
	}
}

impl RasterKernel for MaskedBlurInterpolation {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_masked_blur_interpolation.wgsl"))
	}
}

gpu_params! {
	/// Adds a masked radius blur's `level` (input 0), weighed by its share of each texel's interpolation (input 1), to the sum so far (input 2) if it `accumulates`.
	#[derive(Clone)]
	pub struct MaskedBlurLevel {
		pub level: u32,
		pub accumulates: bool,
	}
}

impl RasterKernel for MaskedBlurLevel {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_masked_blur_level.wgsl"))
	}
}

gpu_params! {
	/// The counts of two channels of the image (red and green for `pair` 0, blue and alpha for 1) in `scale` steps from 0 to 1, as the low digits of a masked box blur's running sums.
	#[derive(Clone)]
	pub struct VariableBoxDigits {
		pub pair: u32,
		pub scale: f32,
	}
}

impl RasterKernel for VariableBoxDigits {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_variable_box_digits.wgsl"))
	}
}

gpu_params! {
	/// Adds to each texel's running sums those ending each `block` before it along x, or y if `vertical`, within a block 16 times as long.
	#[derive(Clone)]
	pub struct VariableBoxRunningSums {
		pub block: i32,
		pub vertical: bool,
	}
}

impl RasterKernel for VariableBoxRunningSums {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_variable_box_running_sums.wgsl"))
	}
}

gpu_params! {
	/// Box blurs two channels (red and green for `pair` 0, blue and alpha for 1, taking red and green from input 0) of each texel by its own half width,
	/// the fraction of the radius in texels its map's luminance (input 1) gives, from the running sums (input 2) counting in `scale` steps, encoded to gamma in the second pass if `linear`.
	#[derive(Clone)]
	pub struct VariableBox {
		pub radius_x: f32,
		pub radius_y: f32,
		pub scale: f32,
		pub pair: u32,
		pub linear: bool,
	}
}

impl RasterKernel for VariableBox {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_variable_box.wgsl"))
	}
}

gpu_params! {
	/// Premultiplied linear-light channels as premultiplied gamma-encoded ones, back from [`PremultipliedLinear`].
	#[derive(Clone)]
	pub struct PremultipliedGamma {}
}

impl RasterKernel for PremultipliedGamma {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_premultiplied_gamma.wgsl"))
	}
}

gpu_params! {
	/// Coarser pixels sampled finely by a cubic B-spline, which smooths across them so that the contours and thresholds later carried out on what it samples stay smooth, rather than kinking at each pixel as bilinear sampling would.
	#[derive(Clone)]
	pub struct Upsample {}
}

impl RasterKernel for Upsample {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_upsample.wgsl"))
	}
}

gpu_params! {
	/// Coarser pixels than the input along their x axis, each the average of the input across the span it covers there, `step_x`, `step_y` input texels long, from `count` bilinear samples,
	/// so a lane far coarser along a motion blur's line than the pixels it starts from takes the box of them rather than single points.
	#[derive(Clone)]
	pub struct ResampleAveraged {
		pub step_x: f32,
		pub step_y: f32,
		pub count: u32,
	}
}

impl RasterKernel for ResampleAveraged {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_resample_averaged.wgsl"))
	}
}

gpu_params! {
	/// Coarser pixels laid along a motion blur's line sampled finely, by a cubic B-spline along their x axis, the line, and linearly along their y axis,
	/// so what the blur smeared along the line comes out smooth while what lies across it stays as sharp as their rows hold it.
	#[derive(Clone)]
	pub struct UpsampleAlong {}
}

impl RasterKernel for UpsampleAlong {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_upsample_along.wgsl"))
	}
}

gpu_params! {
	/// The input taken texel for texel where it lies, placed a whole number of texels off the output at the same scale, which [`Upsample`] would soften.
	#[derive(Clone)]
	pub struct Shift {}
}

impl RasterKernel for Shift {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_shift.wgsl"))
	}
}

gpu_params! {
	/// Each texel's distance to the edge of its nearest seed, from a finished jump flood, with whether it found one, as fields that can be sampled between texels.
	#[derive(Clone)]
	pub struct SeedDistance {}
}

impl RasterKernel for SeedDistance {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_seed_distance.wgsl"))
	}
}

gpu_params! {
	/// The nearest seeds of a jump flood (input 0) within `trust` texels, and beyond them the distance to the edge from a coarser [`SeedDistance`] (input 1) sampled over the same texels,
	/// scaled by `scale` into them, in the layout jump flooding keeps.
	#[derive(Clone)]
	pub struct MergeSeeds {
		pub scale: f32,
		pub trust: f32,
	}
}

impl RasterKernel for MergeSeeds {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_merge_seeds.wgsl"))
	}
}

gpu_params! {
	/// The coverage of shapes from the distance to their edge as [`SeedDistance`] gives it, sampled from coarser texels and scaled by `scale` into these, antialiased across one texel.
	#[derive(Clone)]
	pub struct CoverageOfDistance {
		pub scale: f32,
	}
}

impl RasterKernel for CoverageOfDistance {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/effect_coverage_of_distance.wgsl"))
	}
}
