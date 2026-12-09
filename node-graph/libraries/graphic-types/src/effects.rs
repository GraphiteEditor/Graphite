//! An item's effects: an ordered list of image operations on the pixels the item renders to, stored in the `ATTR_EFFECTS` attribute.
//! Each row is an [`EffectKind`] whose parameters ride its item as attributes, read as their defaults when absent.
//! Each renderer decodes the rows into [`EffectOperation`]s and carries them out its own way, at the resolution of each render.

use crate::Graphic;
use crate::adjustment::Adjustment;
use crate::filters::{Convolution, NoiseDistribution};
use crate::masks::{MaskMode, mask_feather_sigma};
use crate::resampling::{DisplaceMode, FrameWarp, RadialBlur, RadialBlurMethod, WaveType, collapses, confines_to_frame, corners_in_order, warp_of, warp_reach_around};
use crate::warp::WarpStyle;
use core_types::Color;
use core_types::blending::BlendMode;
use core_types::color::SRGBA8;
use core_types::graphene_hash::CacheHash;
use core_types::list::{ATTR_EFFECTS, Item, List};
use core_types::transfer_curve::{TransferCurve, TransferCurveEvaluator};
use core_types::{ATTR_OPACITY, ATTR_OPACITY_FILL};
use dyn_any::DynAny;
use glam::{DAffine2, DMat2, DVec2, DVec3};
use std::borrow::Cow;
use std::fmt::Debug;
use vector_types::gradient::GradientEvaluator;
use vector_types::vector::style::StrokeAlign;
use vector_types::{Gradient, GradientSettings, GradientSpread};

/// The image operation an [`Effect`] carries out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, CacheHash)]
pub enum EffectKind {
	/// Softens the content by blurring it.
	#[default]
	Blur,
	/// Casts the content's silhouette as a soft shadow beneath it.
	DropShadow,
	/// Casts a soft shadow inward from the content's edges, as if it were cut out of the surface.
	InnerShadow,
	/// Surrounds the content with a soft glow of its silhouette.
	OuterGlow,
	/// Glows inward from the content's edges, or outward from its center.
	InnerGlow,
	/// Shades the content's interior with soft bands from its silhouette cast two ways.
	Satin,
	/// Draws a band of color along the content's silhouette.
	Outline,
	/// Lights the content as if raised from the surface or pressed into it, with highlights and shadows along its edges.
	BevelAndEmboss,
	/// Paints over the content within its silhouette, mixing with its colors by a blend mode. A solid color paint is the color overlay adjustment.
	PaintOverlay,
	/// Shows the content by a graphic's luminance or alpha, hiding it where the graphic is dark or transparent.
	Mask,
	/// Fades the content out toward its edges, following its outline around curves and corners.
	Feather,
	/// Recolors each pixel from the pixels around it, weighted by a kernel of numbers.
	ConvolutionKernel,
	/// Grays the content and raises its edges in relief, as if lit from one side.
	Emboss,
	/// Traces the content's edges in dark lines over white.
	FindEdges,
	/// Spreads the darkest or lightest colors around each pixel.
	MinimumMaximum,
	/// Sharpens the content by exaggerating how much each pixel differs from a blur of those around it.
	Sharpen,
	/// Keeps only the fine details of the content around middle gray.
	HighPass,
	/// Scatters random offsets across the content's colors, like film grain.
	Speckle,
	/// Shows a random scattering of the content's pixels fully opaque and hides the rest.
	Dissolve,
	/// Smears the content along a line, as if it moved while being captured.
	MotionBlur,
	/// Smears the content along circles around a center, or along lines through it.
	RadialBlur,
	/// Turns the content within a circle, the most at its center.
	Twirl,
	/// Squeezes the content toward the center of a circle, or pushes it out.
	Pinch,
	/// Bulges the content out from the center of a circle as if wrapped around a ball, or sinks it.
	Spherize,
	/// Wraps the content within a square around its center, or unwraps it.
	PolarCoordinates,
	/// Bends the content within a box into a preset shape, like an arc, a flag, or a fish.
	Warp,
	/// Moves the content by crossing ripples, like the surface of a pond.
	Ripple,
	/// Moves the content by undulations of random lengths across and down.
	Wave,
	/// Moves each point of the content by how light a map is there.
	Displace,
	/// Breaks the content into square cells, each filled with its average color.
	Pixelate,
	/// Prints each color channel of the content as dots on its own turned screen, as a press prints ink.
	ColorHalftone,
	// The adjustments, which change each color of the content on its own, as their nodes of the same names do
	Desaturate,
	GammaCorrection,
	MakeOpaque,
	BrightnessContrast,
	Levels,
	Curves,
	BlackAndWhite,
	HueSaturation,
	Invert,
	Threshold,
	GradientMap,
	Vibrance,
	ChannelMixer,
	SelectiveColor,
	Posterize,
	Exposure,
	ColorBalance,
	PhotoFilter,
	ColorLookup,
	Solarize,
}

impl EffectKind {
	/// Whether the effect casts pieces from the content or lays them over it, like a shadow, a glow, a satin, an outline, a bevel, or a paint overlay, rather than processing the content's own image.
	pub fn casts_from_content(self) -> bool {
		use EffectKind::*;
		matches!(self, DropShadow | InnerShadow | OuterGlow | InnerGlow | Satin | Outline | BevelAndEmboss | PaintOverlay)
	}

	/// Whether the effect processes the pixels of everything drawn with the content so far, merging the pieces cast before it into the content's image,
	/// as a blur, a feather, a pixel filter, or a resampling does, unlike an adjustment or a mask, which process each image on its own.
	pub fn merges_into_content(self) -> bool {
		!self.casts_from_content() && self != EffectKind::Mask && !self.is_adjustment()
	}

	/// Whether the effect is an adjustment, changing each color of the content on its own.
	pub fn is_adjustment(self) -> bool {
		use EffectKind::*;
		matches!(
			self,
			Desaturate
				| GammaCorrection
				| MakeOpaque | BrightnessContrast
				| Levels | Curves
				| BlackAndWhite
				| HueSaturation
				| Invert | Threshold
				| GradientMap
				| Vibrance | ChannelMixer
				| SelectiveColor
				| Posterize | Exposure
				| ColorBalance
				| PhotoFilter
				| ColorLookup
				| Solarize
		)
	}
}

impl std::fmt::Display for EffectKind {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str(match self {
			Self::Blur => "Blur",
			Self::DropShadow => "Drop Shadow",
			Self::InnerShadow => "Inner Shadow",
			Self::OuterGlow => "Outer Glow",
			Self::InnerGlow => "Inner Glow",
			Self::Satin => "Satin",
			Self::Outline => "Outline",
			Self::BevelAndEmboss => "Bevel & Emboss",
			Self::PaintOverlay => "Paint Overlay",
			Self::Mask => "Mask",
			Self::Feather => "Feather",
			Self::ConvolutionKernel => "Convolution Kernel",
			Self::Emboss => "Emboss",
			Self::FindEdges => "Find Edges",
			Self::MinimumMaximum => "Minimum/Maximum",
			Self::Sharpen => "Sharpen",
			Self::HighPass => "High Pass",
			Self::Speckle => "Speckle",
			Self::Dissolve => "Dissolve",
			Self::MotionBlur => "Motion Blur",
			Self::RadialBlur => "Radial Blur",
			Self::Twirl => "Twirl",
			Self::Pinch => "Pinch",
			Self::Spherize => "Spherize",
			Self::PolarCoordinates => "Polar Coordinates",
			Self::Warp => "Warp",
			Self::Ripple => "Ripple",
			Self::Wave => "Wave",
			Self::Displace => "Displace",
			Self::Pixelate => "Pixelate",
			Self::ColorHalftone => "Color Halftone",
			Self::Desaturate => "Desaturate",
			Self::GammaCorrection => "Gamma Correction",
			Self::MakeOpaque => "Make Opaque",
			Self::BrightnessContrast => "Brightness/Contrast",
			Self::Levels => "Levels",
			Self::Curves => "Curves",
			Self::BlackAndWhite => "Black & White",
			Self::HueSaturation => "Hue/Saturation",
			Self::Invert => "Invert",
			Self::Threshold => "Threshold",
			Self::GradientMap => "Gradient Map",
			Self::Vibrance => "Vibrance",
			Self::ChannelMixer => "Channel Mixer",
			Self::SelectiveColor => "Selective Color",
			Self::Posterize => "Posterize",
			Self::Exposure => "Exposure",
			Self::ColorBalance => "Color Balance",
			Self::PhotoFilter => "Photo Filter",
			Self::ColorLookup => "Color Lookup",
			Self::Solarize => "Solarize",
		})
	}
}

/// How a glow fades away from the content's edges.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum GlowTechnique {
	/// Fades like a blur of the content, rounding away its finer details.
	#[default]
	Softer,
	/// Fades evenly with the distance from the content's edges, following its details.
	Precise,
}

/// Where an inner glow starts from.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum GlowSource {
	/// Glows inward from the edges.
	#[default]
	Edge,
	/// Glows outward from the center.
	Center,
}

/// Which extreme of the colors around each pixel a Minimum/Maximum spreads.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum MinimumMaximumMode {
	/// Spreads the darkest colors, growing the content's coverage by the radius.
	#[default]
	Minimum,
	/// Spreads the lightest colors, shrinking the content's coverage by the radius.
	Maximum,
}

/// The offset a shadow cast by light from `angle` (in degrees counterclockwise from the right) falls at `distance` from the content, in the document's y-down space.
pub fn shadow_offset(angle: f64, distance: f64) -> DVec2 {
	let angle = angle.to_radians();
	DVec2::new(-angle.cos(), angle.sin()) * distance
}

/// How a shadow or glow of `size` splits into the round grow its `spread` percentage hardens and the tent blur softening the rest, both lengths in the same units.
/// The grow is whole units, and a tent narrower than two units widens to two, so that any softening shows.
pub fn grow_and_tent(size: f64, spread: f64) -> (f64, f64) {
	let size = size.max(0.);
	let grow = (size * spread.clamp(0., 100.) / 100. + 0.5).floor().min(size);
	let tent = size - grow;

	// Narrower tents are scaled up to two units, joining the identity at zero without a jump
	let tent = if tent >= 2. { tent } else { (2. * tent).min(2.) };
	(grow, tent)
}

/// The strength, from 0 to 1, of a precise glow at `distance` from the content (zero within it), given the `grow` and `size` it was cast with, all in the same units.
/// It falls in a straight line through half strength at the grown edge, reaching nothing a unit past the size.
pub fn precise_falloff(distance: f64, grow: f64, size: f64) -> f64 {
	(0.5 - 0.5 * (distance - grow) / (size - grow + 1.)).clamp(0., 1.)
}

/// For PSD interop, an outer glow filled with a gradient fades out once its strength before range and contour falls below this.
pub const GRADIENT_GLOW_FADE: f64 = 0.12;

/// The most a glow's alpha reaches where its `raw` strength (before range and contour) is: all of it, or for PSD interop, if it `fades`, no more than its raw strength over [`GRADIENT_GLOW_FADE`].
pub fn glow_alpha_limit(raw: f64, fades: bool) -> f64 {
	let limit = raw / GRADIENT_GLOW_FADE;
	match fades {
		// A limit that isn't a number would panic each clamp it bounds
		true if limit.is_nan() => 0.,
		true => limit.clamp(0., 1.),
		false => 1.,
	}
}

/// The mean of an `alpha` offset by `noise` times a grain uniform from -1 to 1, held from 0 to `limit`, which a pixel spanning a great many cells of grain averages to.
pub fn expected_grained_alpha(alpha: f64, noise: f64, limit: f64) -> f64 {
	// Held at none or at the limit across the whole span of the grain, or without one
	if noise <= 0. || alpha + noise <= 0. || alpha - limit >= noise {
		return alpha.clamp(0., limit);
	}

	// Each end the span reaches past moves the mean by the triangle held there over the span, which is no larger than the noise
	let below = (noise - alpha).max(0.);
	let above = (alpha - limit + noise).max(0.);
	alpha + below * (below / (4. * noise)) - above * (above / (4. * noise))
}

/// How many grain values, spread evenly from -1 to 1, a jittered gradient glow averages its expected color over, enough to follow a smooth gradient within a level.
pub const JITTER_EXPECTATION_SAMPLES: usize = 32;

/// How many evenly spaced samples of a glow's or outline's gradient the renderers look its colors up in, enough to follow it within a level.
pub const GRADIENT_TABLE_SIZE: usize = 256;

/// What fills a glow: a solid color its strength fades, or a gradient its strength runs across, from the gradient's start at full strength to its end at none.
pub enum GlowFill {
	Solid(Color),
	Gradient {
		evaluator: Box<GradientEvaluator>,
		visible: bool,
		/// The gradient item's opacity, which fades the glow after the gradient's own alpha.
		opacity: f32,
	},
}

impl GlowFill {
	/// The fill a glow's `paint` makes, or `None` for a paint other than a color or a gradient, which fills nothing.
	pub fn of(paint: &Graphic) -> Option<Self> {
		// Faded by the paint's opacity attributes, like any paint
		let opacity = |item_opacity: Option<&f64>, fill_opacity: Option<&f64>| (item_opacity.copied().unwrap_or(1.) * fill_opacity.copied().unwrap_or(1.)) as f32;
		let solid = |item: &Item<Color>| {
			let color = *item.element();
			Self::Solid(color.with_alpha(color.a() * opacity(item.attribute(ATTR_OPACITY), item.attribute(ATTR_OPACITY_FILL))))
		};
		// A gradient without stops reads as black
		let gradient = |item: &Item<Gradient>| Self::Gradient {
			evaluator: Box::new(item.element().evaluator(GradientSettings::from_item_attributes(item))),
			visible: item.element().is_empty() || item.element().0.iter_element_values().any(|stop| stop.a() > 0.),
			opacity: opacity(item.attribute(ATTR_OPACITY), item.attribute(ATTR_OPACITY_FILL)),
		};

		match paint {
			Graphic::Color(item) => Some(solid(item)),
			Graphic::ColorList(list) => list.clone_item(0).map(|item| solid(&item)),
			Graphic::Gradient(item) => Some(gradient(item)),
			Graphic::GradientList(list) => list.clone_item(0).map(|item| gradient(&item)),
			_ => None,
		}
	}

	/// Whether the fill paints nothing anywhere, even with a glow's `noise` percentage, which raises a transparent gradient's alpha (but not its opacity or a solid color's).
	pub fn is_invisible(&self, noise: f64) -> bool {
		match self {
			Self::Solid(color) => color.a() <= 0.,
			Self::Gradient { visible, opacity, .. } => (!visible && noise == 0.) || *opacity <= 0.,
		}
	}

	/// For a gradient, its straight gamma-encoded colors with alpha at `count` evenly spaced positions from its start to its end, and its opacity.
	pub fn gradient_samples(&self, count: usize) -> Option<(Vec<[f32; 4]>, f32)> {
		let Self::Gradient { evaluator, opacity, .. } = self else { return None };
		let samples = (0..count).map(|index| evaluator.evaluate(index as f64 / (count - 1).max(1) as f64).to_gamma_srgb_channels()).collect();
		Some((samples, *opacity))
	}

	/// How much each sample of a glow's grain offsets its alpha and moves its gradient's color, from its `noise` and `jitter` percentages, or `None` if the grain changes nothing.
	pub fn grain_amounts(&self, noise: f64, jitter: f64) -> Option<[f64; 2]> {
		// Only a gradient has colors to move
		let jitter = if matches!(self, Self::Gradient { .. }) { jitter } else { 0. };
		let amounts = [noise / 100., jitter / 100.];

		(amounts != [0.; 2]).then_some(amounts)
	}

	/// The color with its alpha that a glow paints where its `strength` is, after its range and contour, given its `raw` strength before them.
	/// For PSD interop, a gradient's own alpha is the glow's, held under [`glow_alpha_limit`] if the glow `fades` (as an outer one filled with a gradient or noise does).
	pub fn color_at(&self, strength: f64, raw: f64, fades: bool) -> Color {
		self.grained_color_at(strength, raw, fades, [0.; 2], &[0.], 1.)
	}

	/// The color with its alpha that a glow roughened by grain paints where its `strength` is, as [`Self::color_at`] describes, from the grain's `samples` across the pixel, each from -1 to 1.
	/// For PSD interop, each sample adds the noise of `amounts` times itself to the alpha before it's held, and moves a gradient's color (but not its alpha) the jitter times itself toward its start.
	/// The pixel averages its samples, with their color and alpha's deviation from their expected values scaled by `deviation_scale`, for a pixel spanning more grain than it samples.
	pub fn grained_color_at(&self, strength: f64, raw: f64, fades: bool, [noise, jitter]: [f64; 2], samples: &[f64], deviation_scale: f64) -> Color {
		let limit = glow_alpha_limit(raw, fades);
		let (clean, opacity) = match self {
			Self::Solid(color) => (color.with_alpha(strength as f32), color.a()),
			Self::Gradient { evaluator, opacity, .. } => (evaluator.evaluate(1. - strength), *opacity),
		};
		let alpha = clean.a() as f64;

		// The sums over some grain of each sample's alpha, and of its gamma-encoded straight color weighted by that
		let sums = |grains: &[f64]| {
			let (mut alphas, mut colors) = (0., [0.; 3]);
			for &grain in grains {
				let sample_alpha = (alpha + noise * grain).clamp(0., limit);
				let color = match self {
					Self::Gradient { evaluator, .. } if jitter != 0. => evaluator.evaluate((1. - strength - jitter * grain).clamp(0., 1.)),
					_ => clean,
				};
				let [red, green, blue, _] = color.to_gamma_srgb_channels();
				for (sum, channel) in colors.iter_mut().zip([red, green, blue]) {
					*sum += channel as f64 * sample_alpha;
				}
				alphas += sample_alpha;
			}
			(alphas, colors)
		};
		let (alphas, colors) = sums(samples);
		let count = samples.len().max(1) as f64;

		let expected = expected_grained_alpha(alpha, noise, limit);
		let pixel_alpha = (expected + (alphas / count - expected) * deviation_scale).clamp(0., limit);

		// The samples' color, and for a pixel spanning more grain than it samples, a jittered color expected over evenly spread grain, each weighted by its share of the pixel's alpha
		let (mut weight, mut weighted) = (alphas / count * deviation_scale, colors.map(|channel| channel / count * deviation_scale));
		if jitter != 0. && deviation_scale < 1. {
			let evenly: [f64; JITTER_EXPECTATION_SAMPLES] = std::array::from_fn(|index| 2. * (index as f64 + 0.5) / JITTER_EXPECTATION_SAMPLES as f64 - 1.);
			let (expected_alphas, expected_colors) = sums(&evenly);
			if expected_alphas > 0. {
				let expected_weight = expected * (1. - deviation_scale);
				weight += expected_weight;
				for (sum, channel) in weighted.iter_mut().zip(expected_colors) {
					*sum += channel / expected_alphas * expected_weight;
				}
			}
		}

		let [red, green, blue] = match weight > 0. {
			true => weighted.map(|channel| (channel / weight) as f32),
			false => {
				let [red, green, blue, _] = clean.to_gamma_srgb_channels();
				[red, green, blue]
			}
		};
		Color::from_gamma_srgb_channels(red, green, blue, pixel_alpha as f32 * opacity)
	}
}

/// Whether a glow painted with `paint` paints nothing, as one with a paint other than a color or gradient does.
pub fn glow_paints_nothing(paint: &Graphic, noise: f64) -> bool {
	GlowFill::of(paint).is_none_or(|fill| fill.is_invisible(noise))
}

/// Maps a shadow or glow's strength from 0 to 1 through its `range` percentage, which strengthens it so it reaches full strength at that fraction, and then its `contour`.
pub fn shape_strength(strength: f64, range: f64, contour: &impl Fn(f64) -> f64) -> f64 {
	let range = range.clamp(1., 100.) / 100.;
	contour((strength / range).clamp(0., 1.)).clamp(0., 1.)
}

/// Which slopes a bevel shapes from the content's edges.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Dropdown)]
pub enum BevelStyle {
	/// Slopes up from the edges into the content.
	#[default]
	InnerBevel,
	/// Slopes down from the edges away from the content.
	OuterBevel,
	/// Slopes across the edges, half inside the content and half outside.
	Emboss,
	/// Slopes away from the edges both ways, as if pressed into the surface along them.
	PillowEmboss,
}

/// Whether a bevel rises from the surface or sinks into it.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum BevelDirection {
	/// Raised from the surface.
	#[default]
	Up,
	/// Pressed into the surface.
	Down,
}

/// How a bevel shapes its slopes from the content's edges.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum BevelTechnique {
	/// Rounded slopes, like a blur of the content, which soften its finer details.
	#[default]
	Smooth,
	/// Straight slopes measured from the edges, which follow the content's details.
	ChiselHard,
	/// Straight slopes like Chisel Hard, eased at their edges.
	ChiselSoft,
}

/// How wide a bevel's slopes of `size` are on each side they span: the whole size for an inner or outer bevel, and half of it for an emboss.
pub fn bevel_span(size: f64, style: BevelStyle) -> f64 {
	match style {
		BevelStyle::InnerBevel | BevelStyle::OuterBevel => size,
		BevelStyle::Emboss | BevelStyle::PillowEmboss => size / 2.,
	}
}

/// How lit a bevel's surface sloping up by `gradient` (its rise per unit along each axis) is by the `light`, from 0 facing away from it to 1 facing it.
pub fn bevel_lit(gradient: DVec2, light: DVec3) -> f64 {
	(-gradient).extend(1.).normalize().dot(light).clamp(0., 1.)
}

/// A bevel's highlight and shadow from 0 to 1, from how much brighter its surface is lit than a flat surface's brightness `light_z`, negative where it's darker.
pub fn bevel_lighting(brighter: f64, light_z: f64) -> (f64, f64) {
	let highlight = if light_z < 1. { brighter / (1. - light_z) } else { 0. };
	let shadow = if light_z > 0. { -brighter / light_z } else { 0. };
	(highlight.clamp(0., 1.), shadow.clamp(0., 1.))
}

/// For PSD interop, under a gloss contour or a texture a bevel's highlight and shadow beneath the content reach no more than its height above the foot divided by this,
/// so the flat ground they shade ends at the slopes' foot. It's the same as [`GRADIENT_GLOW_FADE`].
pub const BEVEL_FOOT_FADE: f64 = 0.12;

/// For PSD interop, the offsets from each pixel toward its right and lower neighbors at which an antialiased contour samples it, nine in all.
pub const ANTIALIASED_CONTOUR_OFFSETS: [f64; 3] = [0., 1. / 3., 2. / 3.];

/// Where a bevel's height `t` (0 at the foot of its slope and 1 on its top) falls along its contour, given the `range` percentage of the slope the contour spans.
/// For PSD interop, an inner bevel's contour spans the range down from the top, an outer bevel's spans it up from the foot, and an emboss's spans the whole slope.
pub fn slope_contour_input(t: f64, style: BevelStyle, range: f64) -> f64 {
	let range = range.clamp(1., 100.) / 100.;
	match style {
		BevelStyle::InnerBevel => 1. - (1. - t) / range,
		BevelStyle::OuterBevel => t / range,
		BevelStyle::Emboss | BevelStyle::PillowEmboss => t,
	}
}

/// Whether a bevel's contour reshapes its slopes, as any curve does, and a straight one does when it spans part of an inner or outer bevel's slopes.
pub fn slope_contour_reshapes(contour: &TransferCurve, style: BevelStyle, range: f64) -> bool {
	!contour.is_identity() || (range < 100. && matches!(style, BevelStyle::InnerBevel | BevelStyle::OuterBevel))
}

/// The slopes a bevel's contour continues along past its start and its end, for PSD interop, measured across its first and last steps of 1/255 within the curve's 0 to 1.
pub fn contour_end_slopes(contour: &TransferCurveEvaluator) -> (f64, f64) {
	let step = 1. / 255.;
	let at = |x: f64| contour.evaluate(x).clamp(0., 1.);
	((at(step) - at(0.)) / step, (at(1.) - at(1. - step)) / step)
}

/// A bevel's contour at `x`, from 0 to 1 within the curve, and continued past its ends along the `slopes` of [`contour_end_slopes`].
pub fn extended_contour(contour: &TransferCurveEvaluator, (start_slope, end_slope): (f64, f64), x: f64) -> f64 {
	match x {
		x if x < 0. => contour.evaluate(0.).clamp(0., 1.) + start_slope * x,
		x if x > 1. => contour.evaluate(1.).clamp(0., 1.) + end_slope * (x - 1.),
		x => contour.evaluate(x).clamp(0., 1.),
	}
}

/// How much a texture's color sinks a bevel's surface, from its premultiplied gamma-encoded channels: their luma, so a transparent texture leaves it flat.
pub fn texture_gray([red, green, blue, _]: [f32; 4]) -> f32 {
	0.299 * red + 0.587 * green + 0.114 * blue
}

/// The unit vector toward a bevel's light from its `angle` and `altitude` in degrees, with `lengths_to_target` mapping document directions into the y-down space it's lit in.
pub fn bevel_light(angle: f64, altitude: f64, lengths_to_target: DMat2) -> DVec3 {
	let (angle, altitude) = (angle.to_radians(), altitude.clamp(0., 90.).to_radians());
	let across = (lengths_to_target * DVec2::new(angle.cos(), -angle.sin())).try_normalize().unwrap_or(DVec2::X);
	(across * altitude.cos()).extend(altitude.sin())
}

/// The `graphic` expressed in the own space of content placed by `placement`, for a drawn graphic that stays where it was when stamped but follows transforms applied afterward, like a mask's.
pub fn linked_to_content(graphic: Graphic, placement: DAffine2) -> Graphic {
	if placement == DAffine2::IDENTITY || !placement.matrix2.determinant().is_normal() {
		return graphic;
	}
	Graphic::Graphic(Box::new(Item::new_from_element(graphic).with_attribute(core_types::ATTR_TRANSFORM, placement.inverse())))
}

/// The graphic a paint input's wire carries, without the attributes of its envelope but for the effects stamped on it, such as an adjustment applied to the paint as a graphic.
/// Colors and gradients (each row of a list of them) take those effects after their own, staying solid or gradient paints, no paint stays none, and other paints nest as a group carrying them.
pub fn paint_with_envelope_effects(paint: Item<Graphic>) -> Graphic {
	let effects = paint.attribute::<Effects>(ATTR_EFFECTS).filter(|effects| !effects.is_empty()).cloned();
	let paint = paint.into_element();
	let Some(effects) = effects else { return paint };

	let append_to_rows = |rows: std::slice::IterMut<'_, Effects>| rows.for_each(|row| row.0.extend(effects.0.clone()));
	match paint {
		Graphic::None(_) | Graphic::NoneList(_) => paint,
		Graphic::Color(mut item) => {
			item.attribute_mut_or_insert_default::<Effects>(ATTR_EFFECTS).0.extend(effects.0);
			Graphic::Color(item)
		}
		Graphic::Gradient(mut item) => {
			item.attribute_mut_or_insert_default::<Effects>(ATTR_EFFECTS).0.extend(effects.0);
			Graphic::Gradient(item)
		}
		Graphic::ColorList(mut list) => {
			append_to_rows(list.iter_attribute_values_mut_or_default::<Effects>(ATTR_EFFECTS));
			Graphic::ColorList(list)
		}
		Graphic::GradientList(mut list) => {
			append_to_rows(list.iter_attribute_values_mut_or_default::<Effects>(ATTR_EFFECTS));
			Graphic::GradientList(list)
		}
		paint => Graphic::Graphic(Box::new(Item::new_from_element(paint).with_attribute(ATTR_EFFECTS, effects))),
	}
}

/// One image operation of an [`Effects`] list: an [`EffectKind`] plus its parameters, carried as attributes on the inner item.
/// Each parameter's attribute is named after the input of the node that stamps the kind. Attributes the kind doesn't take are ignored.
#[derive(Clone, Debug, Default, PartialEq, CacheHash)]
pub struct Effect(pub Item<EffectKind>);

impl Effect {
	/// Creates an effect row carrying out the given operation, stamping only the parameters that differ from their implicit defaults.
	pub fn new(operation: &EffectOperation) -> Self {
		let mut item = Item::new_from_element(operation.kind());
		operation.clone().visit_parameters(&mut WriteParameters(&mut item));
		Self(item)
	}

	/// This effect's kind.
	pub fn kind(&self) -> EffectKind {
		*self.0.element()
	}

	/// Decodes the parameters into an [`EffectOperation`], falling back to the default for any absent attribute and to zero for any length that isn't finite.
	pub fn operation(&self) -> EffectOperation {
		let mut operation = EffectOperation::placeholder(self.kind());
		operation.visit_parameters(&mut ReadParameters(&self.0));
		let operation = operation.with_finite_lengths();

		// A solid paint mixes the same into every pixel, so the renderers carry it out with the other adjustments
		match operation {
			EffectOperation::PaintOverlay {
				paint: Graphic::Color(color),
				blend_mode,
				opacity,
			} => EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color: *color.element(),
				blend_mode,
				opacity,
			}),
			operation => operation,
		}
	}
}

/// An item's ordered list of effects. A blur acts on the result of those before it, while shadows and glows are cast from the content and stack in order beneath it (or within it, for an inner shadow).
#[derive(Clone, Debug, Default, PartialEq, CacheHash)]
pub struct Effects(pub List<Effect>);

impl Effects {
	/// Creates the list of rows carrying out the given operations in order.
	pub fn from_operations(operations: impl IntoIterator<Item = EffectOperation>) -> Self {
		let mut effects = Self::default();
		for operation in operations {
			effects.0.push(Item::new_from_element(Effect::new(&operation)));
		}
		effects
	}

	/// The effects in the order they're carried out.
	pub fn effects(&self) -> impl Iterator<Item = &Effect> {
		self.0.iter_element_values()
	}

	/// The effects after the first `count`.
	pub fn after(&self, count: usize) -> Self {
		let mut remaining = Self::default();
		for effect in self.effects().skip(count) {
			remaining.0.push(Item::new_from_element(effect.clone()));
		}
		remaining
	}

	/// The effects decoded into the operations renderers carry out, in order.
	pub fn operations(&self) -> impl Iterator<Item = EffectOperation> + '_ {
		self.effects().map(Effect::operation)
	}

	/// How far past the content the effects together can paint, in document pixels, leaving out what a radial blur carries the content past it, which [`Self::reach_around`] measures from where the content lies.
	pub fn reach(&self) -> f64 {
		self.operations().filter(|operation| !operation.changes_nothing()).map(|operation| operation.reach()).sum()
	}

	/// How far past the content the effects together can paint, in document pixels, given the `corners` of the content's bounds in the effect space (document lengths from the content's origin).
	pub fn reach_around(&self, corners: [DVec2; 4]) -> f64 {
		operations_reach_around(&self.operations().collect::<Vec<_>>(), corners)
	}

	/// Whether every effect leaves the content as it is, so it draws as though it had none.
	pub fn changes_nothing(&self) -> bool {
		self.operations().all(|operation| operation.changes_nothing())
	}

	/// The effects carried out in the content's own image, which make a clipping base's shape: every row through the last that merges the pieces cast before it into that image
	/// (see [`EffectKind::merges_into_content`]), then the rows after it that process the content's image rather than casting pieces from it or laying them over it.
	/// Those pieces don't shape a clip, for PSD interop. Borrowed if nothing is left out.
	pub fn content_image(&self) -> Cow<'_, Effects> {
		let operations: Vec<EffectOperation> = self.operations().collect();
		let merged = (operations.iter())
			.rposition(|operation| !operation.changes_nothing() && operation.kind().merges_into_content())
			.map_or(0, |index| index + 1);
		let cast_after = |index: &usize| operations[*index].kind().casts_from_content() && !operations[*index].changes_nothing();
		if !(merged..operations.len()).any(|index| cast_after(&index)) {
			return Cow::Borrowed(self);
		}

		let kept = (0..operations.len()).filter(|index| *index < merged || !cast_after(index));
		Cow::Owned(Effects(kept.filter_map(|index| self.0.clone_item(index)).collect()))
	}

	pub fn len(&self) -> usize {
		self.0.len()
	}

	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}
}

/// How far past the content the `operations` carried out in order can paint, in document pixels, given the `corners` of the content's bounds in the effect space (document lengths from the content's origin).
/// Each reaches past what those before it painted, which carries a radial blur farther from its center.
pub fn operations_reach_around(operations: &[EffectOperation], corners: [DVec2; 4]) -> f64 {
	operations
		.iter()
		.filter(|operation| !operation.changes_nothing())
		.fold(0., |painted, operation| painted + operation.reach_around(corners, painted))
}

/// How far an outline of `weight` reaches outside the silhouette's edge and inside it, by where it's aligned.
pub fn outline_extents(weight: f64, align: StrokeAlign) -> (f64, f64) {
	match align {
		StrokeAlign::Outside => (weight, 0.),
		StrokeAlign::Inside => (0., weight),
		StrokeAlign::Center => (weight / 2., weight / 2.),
	}
}

/// What fills an outline: a solid color tinting its coverage, a gradient run across its width, or a graphic the renderers draw over the same pixels.
pub enum OutlineFill<'a> {
	Solid(Color),
	/// A contour gradient, with its position following the distance across the outline's width rather than its placement (PSD's Shape Burst, for interop).
	ContourGradient(GlowFill),
	Drawn(&'a Graphic),
}

impl<'a> OutlineFill<'a> {
	/// The fill an outline's `paint` makes, or `None` for no paint. A gradient runs across the outline's width if `contour_gradient`, and any other paint ignores it.
	/// A list of several colors or gradients is drawn, which composites them all.
	pub fn of(paint: &'a Graphic, contour_gradient: bool) -> Option<Self> {
		let list_length = match paint {
			Graphic::None(_) | Graphic::NoneList(_) => return None,
			Graphic::ColorList(list) => list.len(),
			Graphic::GradientList(list) => list.len(),
			_ => 1,
		};
		if list_length == 0 {
			return None;
		}

		let single = list_length == 1;
		Some(match paint {
			Graphic::Color(_) | Graphic::ColorList(_) if single => Self::Solid(match GlowFill::of(paint)? {
				GlowFill::Solid(color) => color,
				GlowFill::Gradient { .. } => return None,
			}),
			Graphic::Gradient(_) | Graphic::GradientList(_) if single && contour_gradient => Self::ContourGradient(GlowFill::of(paint)?),
			_ => Self::Drawn(paint),
		})
	}

	/// Whether the fill paints nothing anywhere.
	pub fn is_invisible(&self) -> bool {
		match self {
			Self::Solid(color) => color.a() <= 0.,
			Self::ContourGradient(gradient) => gradient.is_invisible(0.),
			Self::Drawn(_) => false,
		}
	}
}

/// Where a contour gradient across an outline of `weight` starts, as a distance past the content's edge, and how far inward it spans.
/// A point `distance` past the edge (negative inside it) takes the position `(start - distance) / span`, clamped from 0 to 1 and rounded by [`contour_gradient_position`].
/// For PSD interop, it spans from half a unit outside the outline to half a unit past its inner edge, or a unit and a half for a centered outline.
pub fn contour_gradient_span(weight: f64, align: StrokeAlign) -> (f64, f64) {
	let (outside, _) = outline_extents(weight, align);
	let span = weight + if align == StrokeAlign::Center { 2. } else { 1. };
	(outside + 0.5, span)
}

/// The position from 0 to 1 along a contour gradient that a point `distance` past the content's edge takes, given the `start` and `span` of [`contour_gradient_span`].
/// It's rounded to the nearest of the gradient's [`GRADIENT_TABLE_SIZE`] samples, which for PSD interop are 8-bit levels, so every renderer reads the same sample even at a hard stop.
pub fn contour_gradient_position(distance: f32, start: f32, span: f32) -> f32 {
	let last = (GRADIENT_TABLE_SIZE - 1) as f32;
	(((start - distance) / span).clamp(0., 1.) * last + 0.5).floor() / last
}

/// Appends an effect to the item's list, after those already applied to it.
pub fn stamp_effect<T>(item: &mut Item<T>, effect: Effect) {
	item.attribute_mut_or_insert_default::<Effects>(ATTR_EFFECTS).0.push(Item::new_from_element(effect));
}

/// An effect's parameters decoded from its row, the form that renderers carry it out from. Lengths are in document pixels.
#[derive(Clone, Debug, PartialEq)]
pub enum EffectOperation {
	/// Blurs the content after what lies beneath it joins it, evenly or as its radius mask varies the radius: by the interpolation between Gaussians [`crate::masks::masked_radius_blur_interpolation`] defines,
	/// or as a box blur, by a box at each pixel as wide as its fraction of the radius.
	Blur {
		/// Lies in the content's own space, so it moves with the content, with its luminance setting each point's fraction of the radius.
		/// One that draws nothing, the default, blurs the whole content by the radius.
		radius_mask: Graphic,
		/// The standard deviation of the Gaussian, or the half width of the box, where the radius mask is white.
		radius: f64,
		/// Whether to average a box of pixels rather than weighting them by a Gaussian.
		box_blur: bool,
		/// Whether to blend the colors with their gamma encoding rather than in linear light.
		gamma: bool,
	},
	DropShadow {
		/// With the shadow's opacity.
		color: Color,
		blend_mode: BlendMode,
		/// The direction the light comes from, in degrees counterclockwise from the right.
		angle: f64,
		distance: f64,
		/// The percentage of the size that hardens into a grow of the silhouette rather than softening.
		spread: f64,
		size: f64,
		contour: TransferCurve,
		/// Whether the content hides the shadow where it covers it, even where a fill fades the content.
		knockout: bool,
	},
	InnerShadow {
		color: Color,
		blend_mode: BlendMode,
		angle: f64,
		distance: f64,
		/// The percentage of the size that hardens into a grow inward from the edges rather than softening.
		choke: f64,
		size: f64,
		contour: TransferCurve,
	},
	OuterGlow {
		/// A solid color with its opacity, or a gradient running from the content's edge outward across the glow. Any other paint fills nothing.
		color: Graphic,
		blend_mode: BlendMode,
		technique: GlowTechnique,
		spread: f64,
		size: f64,
		/// The percentage of the glow's strength at which it reaches full opacity.
		range: f64,
		contour: TransferCurve,
		/// The percentage of grain roughening the glow's opacity.
		noise: f64,
		/// The percentage of grain scattering a gradient glow's colors along the gradient.
		jitter: f64,
		/// The random variation of the grain.
		seed: i64,
	},
	InnerGlow {
		/// A solid color with its opacity, or a gradient running from the content's edges inward (or from its center outward) across the glow.
		color: Graphic,
		blend_mode: BlendMode,
		technique: GlowTechnique,
		source: GlowSource,
		/// The percentage of the size that hardens into a grow inward from the edges rather than softening.
		choke: f64,
		size: f64,
		/// The percentage of the glow's strength at which it reaches full opacity.
		range: f64,
		contour: TransferCurve,
		/// The percentage of grain roughening the glow's opacity.
		noise: f64,
		/// The percentage of grain scattering a gradient glow's colors along the gradient.
		jitter: f64,
		/// The random variation of the grain.
		seed: i64,
	},
	Satin {
		color: Color,
		blend_mode: BlendMode,
		/// The direction each of the two casts of the silhouette is moved along, one each way, in degrees counterclockwise from the right.
		angle: f64,
		distance: f64,
		size: f64,
		invert: bool,
		contour: TransferCurve,
	},
	Outline {
		/// The color, gradient, image, or other graphic the outline is painted with.
		paint: Graphic,
		blend_mode: BlendMode,
		weight: f64,
		align: StrokeAlign,
		/// Whether a gradient paint runs across the outline's width rather than by its own placement.
		contour_gradient: bool,
	},
	BevelAndEmboss {
		style: BevelStyle,
		/// Whether the slopes are rounded like a blur or straight, measured from the edges.
		technique: BevelTechnique,
		/// How steep the slopes are, as a percentage.
		depth: f64,
		direction: BevelDirection,
		/// How wide the slopes are.
		size: f64,
		/// How much the highlights and shadows are blurred.
		soften: f64,
		/// The direction the light comes from, in degrees counterclockwise from the right.
		angle: f64,
		/// How high the light is above the surface, in degrees from flat to straight overhead.
		altitude: f64,
		highlight_color: Color,
		highlight_blend_mode: BlendMode,
		shadow_color: Color,
		shadow_blend_mode: BlendMode,
		/// A graphic whose lightness sinks the surface, placed like a paint.
		texture: Graphic,
		/// How deep the texture's lightest parts sink, as a percentage of the slopes' span, or how high they rise when negative.
		texture_depth: f64,
		/// The percentage of the slopes the slope contour spans.
		slope_range: f64,
		gloss_antialiased: bool,
		slope_antialiased: bool,
		/// Reshapes how lit the slopes are.
		gloss_contour: TransferCurve,
		/// Reshapes the slopes' profile.
		slope_contour: TransferCurve,
	},
	/// Paints over the content with a paint other than a solid color, since a solid one decodes into the color overlay adjustment instead.
	PaintOverlay {
		/// Lies in the content's own space, like a fill's.
		paint: Graphic,
		blend_mode: BlendMode,
		/// Percent.
		opacity: f64,
	},
	/// Shows the content by a graphic's luminance or alpha, hiding it where the graphic is dark or transparent.
	Mask {
		/// Lies in the content's own space, like a paint.
		mask: Graphic,
		mode: MaskMode,
		/// How fully the mask hides the content, as a percentage.
		density: f64,
		/// How far the mask's edges are softened.
		feather: f64,
		invert: bool,
	},
	/// Multiplies the content by the strength [`crate::masks::feather_parts`] defines, after what lies beneath the content joins it.
	Feather {
		/// How far in from the edges the fade reaches full strength.
		distance: f64,
	},
	ConvolutionKernel {
		/// The weights row by row, centered on each pixel as [`Convolution::custom`] places them.
		kernel: List<f64>,
		/// How many weights each row of the kernel holds.
		columns: u32,
		/// What the weighted sum is divided by.
		scale: f64,
		/// On a scale of 0 to 255.
		offset: f64,
		/// Whether the content's coverage is weighed by the kernel too, rather than kept.
		apply_to_alpha: bool,
	},
	Emboss {
		/// The direction the light comes from, in degrees counterclockwise from the right.
		angle: f64,
		/// How far apart the two samples are, the difference between them showing as relief.
		height: f64,
		/// Percent.
		amount: f64,
	},
	FindEdges,
	MinimumMaximum {
		/// How many pixels the square neighborhood reaches out from its center.
		radius: f64,
		mode: MinimumMaximumMode,
	},
	Sharpen {
		/// Percent.
		amount: f64,
		/// The standard deviation of the Gaussian blur the content is compared against, which Edges Only ignores.
		radius: f64,
		/// On a scale of 0 to 255.
		threshold: f64,
		/// Whether the content is compared against its four nearest neighbors only along edges, as [`crate::filters::edge_gain`] ramps it, rather than against the blur.
		edges_only: bool,
	},
	HighPass {
		radius: f64,
	},
	Speckle {
		/// Percent of full brightness.
		amount: f64,
		distribution: NoiseDistribution,
		/// Whether each pixel's colors all take the same offset, so only their brightness changes.
		monochromatic: bool,
		seed: i64,
	},
	Dissolve {
		/// Percent of the content that shows where it's fully opaque.
		opacity: f64,
		seed: i64,
	},
	MotionBlur {
		/// The direction of the line, in degrees counterclockwise from the right.
		angle: f64,
		/// How long the line each point is smeared along is, ignoring its sign.
		distance: f64,
		/// Whether to blend the colors with their gamma encoding rather than in linear light.
		gamma: bool,
	},
	RadialBlur {
		/// Whether the content spins around the center or zooms toward it.
		method: RadialBlurMethod,
		/// How far the blur smears, by the degrees of a spin or twice the percentage of the distance to the center of a zoom, up to 360.
		amount: f64,
		/// Places the unit circle (of diameter 1, centered at the origin) in the effect space, measured from its origin (the content's).
		/// Its translation is the center the blur spins around or zooms toward, and a spin follows the ellipses it makes of circles around that center.
		transform: DAffine2,
		/// Whether to blend the colors with their gamma encoding rather than in linear light.
		gamma: bool,
	},
	/// Acts within the ellipse its `transform` makes of the unit circle (of diameter 1, centered at the origin) in the effect space, like Pinch and Spherize.
	Twirl {
		/// Degrees, which the center turns through.
		angle: f64,
		transform: DAffine2,
	},
	Pinch {
		/// Percent.
		amount: f64,
		transform: DAffine2,
	},
	/// If `cylindrical`, acts within an endless band as wide as the square around the ellipse, bending along the transform's x axis.
	Spherize {
		/// Percent.
		amount: f64,
		cylindrical: bool,
		transform: DAffine2,
	},
	/// Wraps the square from -0.5 to 0.5 that its `transform` places in the effect space around the ellipse inscribed in it, clearing what lies outside the square.
	PolarCoordinates {
		/// Whether it unwraps the content from around the square's center rather than wrapping it around.
		inverse: bool,
		transform: DAffine2,
	},
	/// Carries the content within the square from -0.5 to 0.5 that its `transform` places in the effect space through the warp's patch, clearing all else.
	Warp {
		style: WarpStyle,
		/// Percent, from -100 to 100.
		bend: f64,
		/// Percent, from -100 to 100.
		horizontal_distortion: f64,
		/// Percent, from -100 to 100.
		vertical_distortion: f64,
		/// Whether the style bends the square's left and right edges instead of the top and bottom.
		vertical: bool,
		transform: DAffine2,
	},
	/// Moves the content by crossing ripples measured from the frame's corner.
	Ripple {
		/// Percent, of how far the size moves the content at most.
		amount: f64,
		/// How far apart the ripples are, which also sets how far they move the content. A negative size turns them a half turn about the content's origin.
		size: f64,
		edge_mode: GradientSpread,
	},
	/// Moves the content across by undulations down the frame and down by undulations across it, from the frame's corner, summed over generators of random wavelengths, amplitudes, and phases.
	Wave {
		wave_type: WaveType,
		total_generators: u32,
		/// The shortest and longest the generators' undulations repeat over, which mirror them where negative.
		wavelength_min: f64,
		wavelength_max: f64,
		/// The least and most the generators move the content, which move it the opposite way where negative.
		amplitude_min: f64,
		amplitude_max: f64,
		/// Percent, reversing the movement across where negative.
		horizontal_scale: f64,
		/// Percent, reversing the movement down where negative.
		vertical_scale: f64,
		edge_mode: GradientSpread,
		seed: u32,
	},
	/// Moves each point of the content by the luminance there of maps drawn over the same pixels (see [`EffectOperation::displacement_maps`]).
	/// Each map lies in the content's own space, linked to where the content lay when stamped, and is transparent past its edges, which moves nothing.
	Displace {
		mode: DisplaceMode,
		/// The map read in Angle mode.
		displacement: Graphic,
		/// Degrees counterclockwise from the right, which lighter areas move the content toward.
		angle: f64,
		/// How far the map moves the content where its amount (see [`crate::resampling::displacement_amount`]) is 1.
		distance: f64,
		/// The map moving the content right in X and Y mode.
		x_displacement: Graphic,
		/// The map moving the content down in X and Y mode.
		y_displacement: Graphic,
		/// How far the maps moving the content right and down move it where their amounts are 1.
		offset: DVec2,
		edge_mode: GradientSpread,
	},
	/// Square cells along the frame's sides, cut by them, each filled with the average of the content within it.
	/// For PSD interop, its Mosaic has the `offset` at the frame's corner.
	Pixelate {
		/// How wide each cell is.
		cell_size: f64,
		/// Where a corner of the grid of cells lies, from the content's origin.
		offset: DVec2,
	},
	/// Each channel prints as dots on a white ground, larger where the channel is darker.
	/// For PSD interop, its screens turn about the frame's center with their first dots half its diagonal from there (see [`crate::resampling::halftone_placement_from_psd`]).
	ColorHalftone {
		/// The radius of the largest dots, which fill cells this times √2 across.
		radius: f64,
		/// The degrees clockwise that the red channel's screen turns.
		red_angle: f64,
		/// The degrees clockwise that the green channel's screen turns.
		green_angle: f64,
		/// The degrees clockwise that the blue channel's screen turns.
		blue_angle: f64,
		/// The point each channel's screen turns about, from the content's origin.
		offset: DVec2,
		/// Percent of the spacing between dots that each screen's dots lie past the `offset` along both of its axes.
		phase: f64,
	},
	Adjustment(Adjustment),
}

impl EffectOperation {
	/// The operation an effect of this kind carries out when its row gives none of its parameters, matching the defaults of the node that stamps it.
	pub fn default_for(kind: EffectKind) -> Self {
		Effect(Item::new_from_element(kind)).operation()
	}

	/// A convolution kernel of the weights `text` writes (see [`crate::filters::parse_kernel`]), its sums divided by `scale` and raised by `offset` levels out of 255, weighing the coverage too if `apply_to_alpha`.
	/// Without a `scale`, it divides by the [`crate::filters::automatic_scale`].
	pub fn convolution_kernel(text: &str, scale: Option<f64>, offset: f64, apply_to_alpha: bool) -> Self {
		let (weights, columns) = crate::filters::parse_kernel(text);
		let scale = scale.unwrap_or_else(|| crate::filters::automatic_scale(&weights, columns));

		Self::ConvolutionKernel {
			kernel: List::new_from_elements(weights),
			columns: columns as u32,
			scale,
			offset,
			apply_to_alpha,
		}
	}

	/// The weighted sum of shifted copies of the content that a filter carries out, for the filters that are one.
	pub fn convolution(&self) -> Option<Convolution> {
		match self {
			// An empty kernel, like the identity, leaves the content as it is
			Self::ConvolutionKernel {
				kernel,
				columns,
				scale,
				offset,
				apply_to_alpha,
			} => {
				let weights: Vec<f64> = kernel.iter_element_values().copied().collect();
				let convolution = Convolution {
					weighs_coverage: *apply_to_alpha,
					..Convolution::custom(&weights, *columns as usize, *scale, *offset)
				};
				(!weights.is_empty() && !convolution.is_identity()).then_some(convolution)
			}
			Self::Emboss { angle, height, amount } => Some(Convolution::emboss(*angle, *height, *amount)),
			_ => None,
		}
	}

	pub fn kind(&self) -> EffectKind {
		match self {
			Self::Blur { .. } => EffectKind::Blur,
			Self::DropShadow { .. } => EffectKind::DropShadow,
			Self::InnerShadow { .. } => EffectKind::InnerShadow,
			Self::OuterGlow { .. } => EffectKind::OuterGlow,
			Self::InnerGlow { .. } => EffectKind::InnerGlow,
			Self::Satin { .. } => EffectKind::Satin,
			Self::Outline { .. } => EffectKind::Outline,
			Self::BevelAndEmboss { .. } => EffectKind::BevelAndEmboss,
			Self::PaintOverlay { .. } => EffectKind::PaintOverlay,
			Self::Mask { .. } => EffectKind::Mask,
			Self::Feather { .. } => EffectKind::Feather,
			Self::ConvolutionKernel { .. } => EffectKind::ConvolutionKernel,
			Self::Emboss { .. } => EffectKind::Emboss,
			Self::FindEdges => EffectKind::FindEdges,
			Self::MinimumMaximum { .. } => EffectKind::MinimumMaximum,
			Self::Sharpen { .. } => EffectKind::Sharpen,
			Self::HighPass { .. } => EffectKind::HighPass,
			Self::Speckle { .. } => EffectKind::Speckle,
			Self::Dissolve { .. } => EffectKind::Dissolve,
			Self::MotionBlur { .. } => EffectKind::MotionBlur,
			Self::RadialBlur { .. } => EffectKind::RadialBlur,
			Self::Twirl { .. } => EffectKind::Twirl,
			Self::Pinch { .. } => EffectKind::Pinch,
			Self::Spherize { .. } => EffectKind::Spherize,
			Self::PolarCoordinates { .. } => EffectKind::PolarCoordinates,
			Self::Warp { .. } => EffectKind::Warp,
			Self::Ripple { .. } => EffectKind::Ripple,
			Self::Wave { .. } => EffectKind::Wave,
			Self::Displace { .. } => EffectKind::Displace,
			Self::Pixelate { .. } => EffectKind::Pixelate,
			Self::ColorHalftone { .. } => EffectKind::ColorHalftone,
			Self::Adjustment(adjustment) => adjustment.kind(),
		}
	}

	/// Whether this operation leaves the content as it is, like a blur of no radius or a shadow of no opacity.
	pub fn changes_nothing(&self) -> bool {
		match self {
			Self::Blur { radius, .. } => *radius <= 0.,
			Self::DropShadow { color, .. } | Self::InnerShadow { color, .. } | Self::Satin { color, .. } => color.a() <= 0.,
			Self::OuterGlow { color, noise, .. } | Self::InnerGlow { color, noise, .. } => glow_paints_nothing(color, *noise),
			Self::Outline { paint, weight, contour_gradient, .. } => *weight <= 0. || OutlineFill::of(paint, *contour_gradient).is_none_or(|fill| fill.is_invisible()),
			Self::BevelAndEmboss {
				highlight_color,
				shadow_color,
				size,
				gloss_contour,
				..
			} => (highlight_color.a() <= 0. && shadow_color.a() <= 0.) || (*size <= 0. && gloss_contour.is_identity()),
			Self::PaintOverlay { opacity, .. } => *opacity <= 0.,
			Self::Mask { density, .. } => *density <= 0.,
			Self::Feather { distance } => *distance <= 0.,
			Self::ConvolutionKernel { .. } => self.convolution().is_none(),
			Self::Emboss { .. } | Self::FindEdges => false,
			Self::MinimumMaximum { radius, .. } => *radius <= 0.,
			// The four neighbors lie a fixed distance away, so only the blur needs a radius
			Self::Sharpen { amount, radius, edges_only, .. } => *amount <= 0. || (!*edges_only && *radius <= 0.),
			Self::HighPass { .. } | Self::Dissolve { .. } => false,
			Self::Speckle { amount, .. } => *amount <= 0.,
			Self::MotionBlur { distance, .. } => *distance == 0.,
			// A transform collapsing its circle or square onto a line leaves nothing to act within
			Self::RadialBlur { amount, transform, .. } => *amount <= 0. || collapses(transform),
			Self::Twirl { angle, transform } => *angle == 0. || collapses(transform),
			Self::Pinch { amount, transform } | Self::Spherize { amount, transform, .. } => *amount == 0. || collapses(transform),
			// They clear what lies outside their square, which is everything where the square collapses
			Self::PolarCoordinates { .. } | Self::Warp { .. } => false,
			Self::Ripple { amount, size, .. } => *amount == 0. || *size == 0.,
			Self::Wave {
				total_generators,
				wavelength_min,
				wavelength_max,
				amplitude_min,
				amplitude_max,
				horizontal_scale,
				vertical_scale,
				..
			} => {
				let no_wavelengths = *wavelength_min == 0. && *wavelength_max == 0.;
				let no_amplitudes = *amplitude_min == 0. && *amplitude_max == 0.;
				let no_scales = *horizontal_scale == 0. && *vertical_scale == 0.;
				*total_generators == 0 || no_wavelengths || no_amplitudes || no_scales
			}
			Self::Displace { mode, distance, offset, .. } => match mode {
				DisplaceMode::Angle => *distance == 0.,
				DisplaceMode::XAndY => *offset == DVec2::ZERO,
			},
			Self::Pixelate { cell_size, .. } => *cell_size <= 0.,
			Self::ColorHalftone { radius, .. } => *radius <= 0.,
			Self::Adjustment(Adjustment::MakeOpaque { strength }) => *strength <= 0.,
			Self::Adjustment(_) => false,
		}
	}

	/// Whether this is a blur varying its radius by a radius mask that draws something, rather than blurring the whole content evenly.
	pub fn varies_blur_radius(&self) -> bool {
		matches!(self, Self::Blur { radius_mask, .. } if !radius_mask.draws_nothing())
	}

	/// The graphics this operation draws over the content's pixels, which renderers render for it in order: a paint overlay's paint, an outline's drawn paint, a bevel's texture, a mask's graphic, or a blur's radius mask, or a displacement's maps.
	pub fn drawn_paints(&self) -> impl Iterator<Item = &Graphic> {
		if let Self::Displace { .. } = self
			&& !self.changes_nothing()
		{
			return self.displacement_maps().into_iter().flatten().map(|(map, _)| map).collect::<Vec<_>>().into_iter();
		}

		let paint = match self {
			_ if self.changes_nothing() => None,
			Self::PaintOverlay { paint, .. } => Some(paint),
			Self::Mask { mask, .. } => Some(mask),
			Self::Blur { radius_mask, .. } => self.varies_blur_radius().then_some(radius_mask),
			Self::BevelAndEmboss { texture, .. } => (!matches!(texture, Graphic::None(_) | Graphic::NoneList(_))).then_some(texture),
			Self::Outline { paint, contour_gradient, .. } => match OutlineFill::of(paint, *contour_gradient) {
				Some(OutlineFill::Drawn(paint)) => Some(paint),
				_ => None,
			},
			_ => None,
		};
		paint.into_iter().collect::<Vec<_>>().into_iter()
	}

	/// How far past the content this operation can paint, or reads from, in document pixels, given the `corners` of the content's bounds in the effect space
	/// and how far what the operations before it `painted` reaches past them. Only a radial blur and a warp reach by where the content lies.
	pub fn reach_around(&self, corners: [DVec2; 4], painted: f64) -> f64 {
		match self {
			Self::RadialBlur { method, amount, transform, .. } => RadialBlur::new(*method, *amount, *transform).reach_around(corners, painted),
			_ if let Some((warp, transform)) = FrameWarp::of(self) => warp.reach_around(transform, corners_in_order(corners), painted),
			_ if let Some((warp, transform)) = warp_of(self) => warp_reach_around(&warp, transform, corners_in_order(corners)),
			// What the effects before it painted past the frame is carried along by a displacement kept within the frame, which moves it outside the frame
			Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } if painted > 0. => self.displacement_reach() + 1.,
			// What they painted past the frame is spread across Pixelate's cells holding it, a cell along each of the frame's sides, which add up to at most two cells however a skew angles them
			Self::Pixelate { cell_size, .. } if painted > 0. => 2. * cell_size.max(0.),
			_ => self.reach(),
		}
	}

	/// How far past the content this operation can paint, or reads from, in document pixels.
	pub fn reach(&self) -> f64 {
		// A Gaussian is negligible past three standard deviations
		match self {
			Self::Blur { radius, .. } => 3. * radius.max(0.),
			// An inner shadow paints within the content but reads this far out to find the edges it casts from.
			// Shadows and glows end within their size, past which a precise glow fades over one more unit.
			Self::DropShadow { distance, size, .. } | Self::InnerShadow { distance, size, .. } => distance.abs() + size.max(0.) + 1.,
			Self::OuterGlow { size, .. } => size.max(0.) + 1.,
			Self::InnerGlow { size, .. } => size.max(0.) + 1.,
			Self::Satin { distance, size, .. } => distance.abs() + size.max(0.) + 1.,
			Self::Outline { weight, .. } => weight.max(0.) + 1.,
			Self::BevelAndEmboss { size, soften, .. } => size.max(0.) + soften.max(0.) + 2.,
			// A feather softens the mask past where it lies
			Self::Mask { feather, .. } => 3. * mask_feather_sigma(*feather),
			// A feather paints nothing past the content, but finds edges up to this far past it, which a render cut short there would miss
			Self::Feather { distance } => distance.max(0.) + 1.,
			Self::ConvolutionKernel { .. } | Self::Emboss { .. } => self.convolution().map_or(0., |convolution| convolution.read_reach()),
			// The Sobel taps' diagonal, which a rotation can turn along an axis, plus two pixels for rounding and copies between pixels
			Self::FindEdges => std::f64::consts::SQRT_2 + 2.,
			Self::MinimumMaximum { radius, .. } => radius.max(0.).ceil() + 1.,
			// The Sobel taps' diagonal, then a faint pixel's nearest visible color within the square of a pixel around that, plus two pixels for rounding and copies between pixels
			Self::Sharpen { edges_only: true, .. } => 2. * std::f64::consts::SQRT_2 + 2.,
			Self::Sharpen { radius, .. } | Self::HighPass { radius } => 3. * radius.max(0.) + 1.,
			// The line reaches half its length each way, past which its box leans half a pixel and its shears interpolate two pixels
			Self::MotionBlur { distance, .. } => distance.abs() / 2. + 3.,
			// They reach as far as `Self::reach_around` measures from where the content lies
			Self::RadialBlur { .. } | Self::Twirl { .. } | Self::Pinch { .. } | Self::Spherize { .. } | Self::PolarCoordinates { .. } | Self::Warp { .. } => 0.,
			// Interpolating reads a pixel past the farthest a displacement moves the content, unless it keeps the result within the frame
			Self::Ripple { edge_mode, .. } | Self::Wave { edge_mode, .. } | Self::Displace { edge_mode, .. } if confines_to_frame(*edge_mode) => 0.,
			Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } => self.displacement_reach() + 1.,
			// Within the frame they paint the content's own cells or dots, reading a cell's or a dot's area around each point there, which `Effects::source_region` finds
			Self::Pixelate { .. } | Self::ColorHalftone { .. } => 0.,
			Self::PaintOverlay { .. } | Self::Speckle { .. } | Self::Dissolve { .. } | Self::Adjustment(_) => 0.,
		}
	}

	/// This operation with each length that isn't finite (like one computed by dividing by zero) made zero, since no renderer can carry it out.
	fn with_finite_lengths(mut self) -> Self {
		let finite = |length: &mut f64| {
			if !length.is_finite() {
				*length = 0.;
			}
		};
		let finite_transform = |transform: &mut DAffine2| {
			let mut values = transform.to_cols_array();
			values.iter_mut().for_each(finite);
			*transform = DAffine2::from_cols_array(&values);
		};

		match &mut self {
			Self::Blur { radius, .. } => finite(radius),
			Self::DropShadow { angle, distance, spread, size, .. }
			| Self::InnerShadow {
				angle, distance, choke: spread, size, ..
			} => {
				[angle, distance, spread, size].into_iter().for_each(finite);
			}
			Self::OuterGlow {
				spread, size, range, noise, jitter, ..
			} => [spread, size, range, noise, jitter].into_iter().for_each(finite),
			Self::InnerGlow {
				choke, size, range, noise, jitter, ..
			} => [choke, size, range, noise, jitter].into_iter().for_each(finite),
			Self::Satin { angle, distance, size, .. } => [angle, distance, size].into_iter().for_each(finite),
			Self::Outline { weight, .. } => finite(weight),
			Self::BevelAndEmboss {
				depth,
				size,
				soften,
				angle,
				altitude,
				texture_depth,
				slope_range,
				..
			} => [depth, size, soften, angle, altitude, texture_depth, slope_range].into_iter().for_each(finite),
			Self::Mask { density, feather, .. } => [density, feather].into_iter().for_each(finite),
			Self::Feather { distance } => finite(distance),
			Self::Emboss { angle, height, amount } => [angle, height, amount].into_iter().for_each(finite),
			Self::MinimumMaximum { radius, .. } | Self::HighPass { radius } => finite(radius),
			Self::Sharpen { amount, radius, threshold, .. } => [amount, radius, threshold].into_iter().for_each(finite),
			Self::Speckle { amount, .. } => finite(amount),
			Self::Dissolve { opacity, .. } => finite(opacity),
			Self::MotionBlur { angle, distance, .. } => [angle, distance].into_iter().for_each(finite),
			Self::RadialBlur { amount, transform, .. } => {
				finite(amount);
				finite_transform(transform);
			}
			Self::Twirl { angle, transform } => {
				finite(angle);
				finite_transform(transform);
			}
			Self::Pinch { amount, transform } | Self::Spherize { amount, transform, .. } => {
				finite(amount);
				finite_transform(transform);
			}
			Self::PolarCoordinates { transform, .. } => finite_transform(transform),
			Self::Warp {
				bend,
				horizontal_distortion,
				vertical_distortion,
				transform,
				..
			} => {
				[bend, horizontal_distortion, vertical_distortion].into_iter().for_each(finite);
				finite_transform(transform);
			}
			Self::Ripple { amount, size, .. } => [amount, size].into_iter().for_each(finite),
			Self::Wave {
				wavelength_min,
				wavelength_max,
				amplitude_min,
				amplitude_max,
				horizontal_scale,
				vertical_scale,
				..
			} => [wavelength_min, wavelength_max, amplitude_min, amplitude_max, horizontal_scale, vertical_scale]
				.into_iter()
				.for_each(finite),
			Self::Displace { angle, distance, offset, .. } => [angle, distance, &mut offset.x, &mut offset.y].into_iter().for_each(finite),
			Self::Pixelate { cell_size, offset } => [cell_size, &mut offset.x, &mut offset.y].into_iter().for_each(finite),
			Self::ColorHalftone {
				radius,
				red_angle,
				green_angle,
				blue_angle,
				offset,
				phase,
			} => [radius, red_angle, green_angle, blue_angle, &mut offset.x, &mut offset.y, phase].into_iter().for_each(finite),
			Self::PaintOverlay { .. } | Self::ConvolutionKernel { .. } | Self::FindEdges | Self::Adjustment(_) => {}
		}
		self
	}

	/// An operation of this kind with arbitrary parameters, for a visitor to fill in.
	fn placeholder(kind: EffectKind) -> Self {
		match kind {
			EffectKind::Blur => Self::Blur {
				radius_mask: Graphic::default(),
				radius: 0.,
				box_blur: false,
				gamma: false,
			},
			EffectKind::DropShadow => Self::DropShadow {
				color: Color::TRANSPARENT,
				blend_mode: BlendMode::default(),
				angle: 0.,
				distance: 0.,
				spread: 0.,
				size: 0.,
				contour: TransferCurve::default(),
				knockout: false,
			},
			EffectKind::InnerShadow => Self::InnerShadow {
				color: Color::TRANSPARENT,
				blend_mode: BlendMode::default(),
				angle: 0.,
				distance: 0.,
				choke: 0.,
				size: 0.,
				contour: TransferCurve::default(),
			},
			EffectKind::OuterGlow => Self::OuterGlow {
				color: Graphic::default(),
				blend_mode: BlendMode::default(),
				technique: GlowTechnique::default(),
				spread: 0.,
				size: 0.,
				range: 0.,
				contour: TransferCurve::default(),
				noise: 0.,
				jitter: 0.,
				seed: 0,
			},
			EffectKind::InnerGlow => Self::InnerGlow {
				color: Graphic::default(),
				blend_mode: BlendMode::default(),
				technique: GlowTechnique::default(),
				source: GlowSource::default(),
				choke: 0.,
				size: 0.,
				range: 0.,
				contour: TransferCurve::default(),
				noise: 0.,
				jitter: 0.,
				seed: 0,
			},
			EffectKind::Satin => Self::Satin {
				color: Color::TRANSPARENT,
				blend_mode: BlendMode::default(),
				angle: 0.,
				distance: 0.,
				size: 0.,
				invert: false,
				contour: TransferCurve::default(),
			},
			EffectKind::Outline => Self::Outline {
				paint: Graphic::default(),
				blend_mode: BlendMode::default(),
				weight: 0.,
				align: StrokeAlign::default(),
				contour_gradient: false,
			},
			EffectKind::BevelAndEmboss => Self::BevelAndEmboss {
				style: BevelStyle::default(),
				technique: BevelTechnique::default(),
				depth: 0.,
				direction: BevelDirection::default(),
				size: 0.,
				soften: 0.,
				angle: 0.,
				altitude: 0.,
				highlight_color: Color::TRANSPARENT,
				highlight_blend_mode: BlendMode::default(),
				shadow_color: Color::TRANSPARENT,
				shadow_blend_mode: BlendMode::default(),
				texture: Graphic::default(),
				texture_depth: 0.,
				slope_range: 0.,
				gloss_antialiased: false,
				slope_antialiased: false,
				gloss_contour: TransferCurve::default(),
				slope_contour: TransferCurve::default(),
			},
			EffectKind::Mask => Self::Mask {
				mask: Graphic::default(),
				mode: MaskMode::default(),
				density: 0.,
				feather: 0.,
				invert: false,
			},
			EffectKind::Feather => Self::Feather { distance: 0. },
			EffectKind::ConvolutionKernel => Self::ConvolutionKernel {
				kernel: List::new(),
				columns: 0,
				scale: 0.,
				offset: 0.,
				apply_to_alpha: false,
			},
			EffectKind::Emboss => Self::Emboss { angle: 0., height: 0., amount: 0. },
			EffectKind::FindEdges => Self::FindEdges,
			EffectKind::MinimumMaximum => Self::MinimumMaximum {
				radius: 0.,
				mode: MinimumMaximumMode::default(),
			},
			EffectKind::Sharpen => Self::Sharpen {
				amount: 0.,
				radius: 0.,
				threshold: 0.,
				edges_only: false,
			},
			EffectKind::HighPass => Self::HighPass { radius: 0. },
			EffectKind::Speckle => Self::Speckle {
				amount: 0.,
				distribution: NoiseDistribution::default(),
				monochromatic: false,
				seed: 0,
			},
			EffectKind::Dissolve => Self::Dissolve { opacity: 0., seed: 0 },
			EffectKind::MotionBlur => Self::MotionBlur {
				angle: 0.,
				distance: 0.,
				gamma: false,
			},
			EffectKind::RadialBlur => Self::RadialBlur {
				method: RadialBlurMethod::default(),
				amount: 0.,
				transform: DAffine2::IDENTITY,
				gamma: false,
			},
			EffectKind::Twirl => Self::Twirl {
				angle: 0.,
				transform: DAffine2::IDENTITY,
			},
			EffectKind::Pinch => Self::Pinch {
				amount: 0.,
				transform: DAffine2::IDENTITY,
			},
			EffectKind::Spherize => Self::Spherize {
				amount: 0.,
				cylindrical: false,
				transform: DAffine2::IDENTITY,
			},
			EffectKind::PolarCoordinates => Self::PolarCoordinates {
				inverse: false,
				transform: DAffine2::IDENTITY,
			},
			EffectKind::Warp => Self::Warp {
				style: WarpStyle::default(),
				bend: 0.,
				horizontal_distortion: 0.,
				vertical_distortion: 0.,
				vertical: false,
				transform: DAffine2::IDENTITY,
			},
			EffectKind::Ripple => Self::Ripple {
				amount: 0.,
				size: 16.,
				edge_mode: GradientSpread::Clear,
			},
			EffectKind::Wave => Self::Wave {
				wave_type: WaveType::default(),
				total_generators: 0,
				wavelength_min: 0.,
				wavelength_max: 0.,
				amplitude_min: 0.,
				amplitude_max: 0.,
				horizontal_scale: 0.,
				vertical_scale: 0.,
				edge_mode: GradientSpread::Clear,
				seed: 0,
			},
			EffectKind::Pixelate => Self::Pixelate { cell_size: 0., offset: DVec2::ZERO },
			EffectKind::ColorHalftone => Self::ColorHalftone {
				radius: 0.,
				red_angle: 0.,
				green_angle: 0.,
				blue_angle: 0.,
				offset: DVec2::ZERO,
				phase: 0.,
			},
			EffectKind::Displace => Self::Displace {
				mode: DisplaceMode::default(),
				displacement: Graphic::default(),
				angle: 0.,
				distance: 0.,
				x_displacement: Graphic::default(),
				y_displacement: Graphic::default(),
				offset: DVec2::ZERO,
				edge_mode: GradientSpread::Clear,
			},
			EffectKind::PaintOverlay => Self::PaintOverlay {
				paint: Graphic::default(),
				blend_mode: BlendMode::default(),
				opacity: 0.,
			},
			EffectKind::Desaturate => Self::Adjustment(Adjustment::Desaturate { method: Default::default() }),
			EffectKind::GammaCorrection => Self::Adjustment(Adjustment::GammaCorrection { gamma: 0., inverse: false }),
			EffectKind::MakeOpaque => Self::Adjustment(Adjustment::MakeOpaque { strength: 0. }),
			EffectKind::BrightnessContrast => Self::Adjustment(Adjustment::BrightnessContrast {
				brightness: 0.,
				contrast: 0.,
				use_classic: false,
				classic_pivot: 0.,
			}),
			EffectKind::Levels => Self::Adjustment(Adjustment::Levels(Default::default())),
			EffectKind::Curves => Self::Adjustment(Adjustment::Curves(Default::default())),
			EffectKind::BlackAndWhite => Self::Adjustment(Adjustment::BlackAndWhite(Default::default())),
			EffectKind::HueSaturation => Self::Adjustment(Adjustment::HueSaturation(Default::default())),
			EffectKind::Invert => Self::Adjustment(Adjustment::Invert),
			EffectKind::Threshold => Self::Adjustment(Adjustment::Threshold { min_luminance: 0., max_luminance: 0. }),
			EffectKind::GradientMap => Self::Adjustment(Adjustment::GradientMap {
				gradient: Default::default(),
				reverse: false,
			}),
			EffectKind::Vibrance => Self::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: 0. }),
			EffectKind::ChannelMixer => Self::Adjustment(Adjustment::ChannelMixer(Default::default())),
			EffectKind::SelectiveColor => Self::Adjustment(Adjustment::SelectiveColor(Default::default())),
			EffectKind::Posterize => Self::Adjustment(Adjustment::Posterize { levels: 0 }),
			EffectKind::Exposure => Self::Adjustment(Adjustment::Exposure {
				exposure: 0.,
				offset: 0.,
				gamma_correction: 0.,
			}),
			EffectKind::ColorBalance => Self::Adjustment(Adjustment::ColorBalance(Default::default())),
			EffectKind::PhotoFilter => Self::Adjustment(Adjustment::PhotoFilter {
				color: Color::TRANSPARENT,
				density: 0.,
				preserve_luminosity: false,
			}),
			EffectKind::ColorLookup => Self::Adjustment(Adjustment::ColorLookup { lut_file: Default::default() }),
			EffectKind::Solarize => Self::Adjustment(Adjustment::Solarize),
		}
	}

	/// Visits each parameter with the attribute it rides and its implicit default, the one listing that writing and reading rows share.
	/// For PSD interop, the defaults are those of layer styles, so imported ones that leave a setting out read the same.
	fn visit_parameters(&mut self, visitor: &mut impl ParameterVisitor) {
		let shadow_color = Color::from(SRGBA8::new(0, 0, 0, 0xbf));
		let glow_color = Color::from(SRGBA8::new(0xff, 0xff, 0xbe, 0xbf));

		match self {
			Self::Blur { radius_mask, radius, box_blur, gamma } => {
				visitor.parameter("radius", radius, 0.);
				visitor.parameter("radius_mask", radius_mask, Graphic::default());
				visitor.parameter("box_blur", box_blur, false);
				visitor.parameter("gamma", gamma, false);
			}
			Self::DropShadow {
				color,
				blend_mode,
				angle,
				distance,
				spread,
				size,
				contour,
				knockout,
			} => {
				visitor.parameter("color", color, shadow_color);
				visitor.parameter("blend_mode", blend_mode, BlendMode::Multiply);
				visitor.parameter("angle", angle, 120.);
				visitor.parameter("distance", distance, 5.);
				visitor.parameter("spread", spread, 0.);
				visitor.parameter("size", size, 5.);
				visitor.parameter("contour", contour, TransferCurve::default());
				visitor.parameter("knockout", knockout, true);
			}
			Self::InnerShadow {
				color,
				blend_mode,
				angle,
				distance,
				choke,
				size,
				contour,
			} => {
				visitor.parameter("color", color, shadow_color);
				visitor.parameter("blend_mode", blend_mode, BlendMode::Multiply);
				visitor.parameter("angle", angle, 120.);
				visitor.parameter("distance", distance, 5.);
				visitor.parameter("choke", choke, 0.);
				visitor.parameter("size", size, 5.);
				visitor.parameter("contour", contour, TransferCurve::default());
			}
			Self::OuterGlow {
				color,
				blend_mode,
				technique,
				spread,
				size,
				range,
				contour,
				noise,
				jitter,
				seed,
			} => {
				visitor.parameter("color", color, Graphic::from(glow_color));
				visitor.parameter("blend_mode", blend_mode, BlendMode::Screen);
				visitor.parameter("technique", technique, GlowTechnique::default());
				visitor.parameter("spread", spread, 0.);
				visitor.parameter("size", size, 5.);
				visitor.parameter("range", range, 50.);
				visitor.parameter("contour", contour, TransferCurve::default());
				visitor.parameter("noise", noise, 0.);
				visitor.parameter("jitter", jitter, 0.);
				visitor.parameter("seed", seed, 0);
			}
			Self::InnerGlow {
				color,
				blend_mode,
				technique,
				source,
				choke,
				size,
				range,
				contour,
				noise,
				jitter,
				seed,
			} => {
				visitor.parameter("color", color, Graphic::from(glow_color));
				visitor.parameter("blend_mode", blend_mode, BlendMode::Screen);
				visitor.parameter("technique", technique, GlowTechnique::default());
				visitor.parameter("source", source, GlowSource::default());
				visitor.parameter("choke", choke, 0.);
				visitor.parameter("size", size, 5.);
				visitor.parameter("range", range, 50.);
				visitor.parameter("contour", contour, TransferCurve::default());
				visitor.parameter("noise", noise, 0.);
				visitor.parameter("jitter", jitter, 0.);
				visitor.parameter("seed", seed, 0);
			}
			Self::Satin {
				color,
				blend_mode,
				angle,
				distance,
				size,
				invert,
				contour,
			} => {
				visitor.parameter("color", color, Color::from(SRGBA8::new(0, 0, 0, 0x80)));
				visitor.parameter("blend_mode", blend_mode, BlendMode::Multiply);
				visitor.parameter("angle", angle, 19.);
				visitor.parameter("distance", distance, 11.);
				visitor.parameter("size", size, 14.);
				visitor.parameter("invert", invert, true);
				visitor.parameter("contour", contour, TransferCurve::default());
			}
			Self::Outline {
				paint,
				blend_mode,
				weight,
				align,
				contour_gradient,
			} => {
				visitor.parameter("paint", paint, Graphic::from(Color::BLACK));
				visitor.parameter("blend_mode", blend_mode, BlendMode::Normal);
				visitor.parameter("weight", weight, 3.);
				visitor.parameter("align", align, StrokeAlign::Outside);
				visitor.parameter("contour_gradient", contour_gradient, false);
			}
			Self::BevelAndEmboss {
				style,
				technique,
				depth,
				direction,
				size,
				soften,
				angle,
				altitude,
				highlight_color,
				highlight_blend_mode,
				shadow_color,
				shadow_blend_mode,
				texture,
				texture_depth,
				slope_range,
				gloss_antialiased,
				slope_antialiased,
				gloss_contour,
				slope_contour,
			} => {
				visitor.parameter("style", style, BevelStyle::default());
				visitor.parameter("technique", technique, BevelTechnique::default());
				visitor.parameter("depth", depth, 100.);
				visitor.parameter("direction", direction, BevelDirection::default());
				visitor.parameter("size", size, 5.);
				visitor.parameter("soften", soften, 0.);
				visitor.parameter("angle", angle, 120.);
				visitor.parameter("altitude", altitude, 30.);
				visitor.parameter("highlight_color", highlight_color, Color::from(SRGBA8::new(0xff, 0xff, 0xff, 0xbf)));
				visitor.parameter("highlight_blend_mode", highlight_blend_mode, BlendMode::Screen);
				visitor.parameter("shadow_color", shadow_color, Color::from(SRGBA8::new(0, 0, 0, 0xbf)));
				visitor.parameter("shadow_blend_mode", shadow_blend_mode, BlendMode::Multiply);
				visitor.parameter("texture", texture, Graphic::default());
				visitor.parameter("texture_depth", texture_depth, 100.);
				visitor.parameter("slope_range", slope_range, 100.);
				visitor.parameter("gloss_antialiased", gloss_antialiased, false);
				visitor.parameter("slope_antialiased", slope_antialiased, false);
				visitor.parameter("gloss_contour", gloss_contour, TransferCurve::default());
				visitor.parameter("slope_contour", slope_contour, TransferCurve::default());
			}
			Self::PaintOverlay { paint, blend_mode, opacity } => {
				visitor.parameter("paint", paint, Graphic::from(Color::BLACK));
				visitor.parameter("blend_mode", blend_mode, BlendMode::default());
				visitor.parameter("opacity", opacity, 100.);
			}
			Self::Mask { mask, mode, density, feather, invert } => {
				visitor.parameter("mask", mask, Graphic::default());
				visitor.parameter("mode", mode, MaskMode::default());
				visitor.parameter("density", density, 100.);
				visitor.parameter("feather", feather, 0.);
				visitor.parameter("invert", invert, false);
			}
			Self::Feather { distance } => visitor.parameter("distance", distance, 10.),
			Self::ConvolutionKernel {
				kernel,
				columns,
				scale,
				offset,
				apply_to_alpha,
			} => {
				visitor.parameter("kernel", kernel, List::new_from_elements(vec![0., 0., 0., 0., 1., 0., 0., 0., 0.]));
				visitor.parameter("columns", columns, 3);
				visitor.parameter("scale", scale, 1.);
				visitor.parameter("offset", offset, 0.);
				visitor.parameter("apply_to_alpha", apply_to_alpha, false);
			}
			// For PSD interop, the defaults are those of the filters' dialogs
			Self::Emboss { angle, height, amount } => {
				visitor.parameter("angle", angle, 135.);
				visitor.parameter("height", height, 3.);
				visitor.parameter("amount", amount, 100.);
			}
			Self::FindEdges => {}
			Self::MinimumMaximum { radius, mode } => {
				visitor.parameter("radius", radius, 1.);
				visitor.parameter("mode", mode, MinimumMaximumMode::default());
			}
			Self::Sharpen {
				amount,
				radius,
				threshold,
				edges_only,
			} => {
				visitor.parameter("amount", amount, 50.);
				visitor.parameter("radius", radius, 1.);
				visitor.parameter("threshold", threshold, 0.);
				visitor.parameter("edges_only", edges_only, false);
			}
			Self::HighPass { radius } => visitor.parameter("radius", radius, 10.),
			Self::Speckle {
				amount,
				distribution,
				monochromatic,
				seed,
			} => {
				visitor.parameter("amount", amount, 12.5);
				visitor.parameter("distribution", distribution, NoiseDistribution::default());
				visitor.parameter("monochromatic", monochromatic, false);
				visitor.parameter("seed", seed, 0);
			}
			Self::Dissolve { opacity, seed } => {
				visitor.parameter("opacity", opacity, 50.);
				visitor.parameter("seed", seed, 0);
			}
			Self::MotionBlur { angle, distance, gamma } => {
				visitor.parameter("angle", angle, 0.);
				visitor.parameter("distance", distance, 10.);
				visitor.parameter("gamma", gamma, false);
			}
			Self::RadialBlur { method, amount, transform, gamma } => {
				visitor.parameter("method", method, RadialBlurMethod::default());
				visitor.parameter("amount", amount, 10.);
				visitor.parameter("transform", transform, DAffine2::IDENTITY);
				visitor.parameter("gamma", gamma, false);
			}
			Self::Twirl { angle, transform } => {
				visitor.parameter("angle", angle, 50.);
				visitor.parameter("transform", transform, DAffine2::IDENTITY);
			}
			Self::Pinch { amount, transform } => {
				visitor.parameter("amount", amount, 50.);
				visitor.parameter("transform", transform, DAffine2::IDENTITY);
			}
			Self::Spherize { amount, cylindrical, transform } => {
				visitor.parameter("amount", amount, 100.);
				visitor.parameter("cylindrical", cylindrical, false);
				visitor.parameter("transform", transform, DAffine2::IDENTITY);
			}
			Self::PolarCoordinates { inverse, transform } => {
				visitor.parameter("inverse", inverse, false);
				visitor.parameter("transform", transform, DAffine2::IDENTITY);
			}
			Self::Warp {
				style,
				bend,
				horizontal_distortion,
				vertical_distortion,
				vertical,
				transform,
			} => {
				visitor.parameter("style", style, WarpStyle::default());
				visitor.parameter("vertical", vertical, false);
				// For PSD interop, the bend its warp dialog starts at
				visitor.parameter("bend", bend, 50.);
				visitor.parameter("horizontal_distortion", horizontal_distortion, 0.);
				visitor.parameter("vertical_distortion", vertical_distortion, 0.);
				visitor.parameter("transform", transform, DAffine2::IDENTITY);
			}
			Self::Ripple { amount, size, edge_mode } => {
				visitor.parameter("amount", amount, 100.);
				visitor.parameter("size", size, 16.);
				visitor.parameter("edge_mode", edge_mode, GradientSpread::Clear);
			}
			Self::Wave {
				wave_type,
				total_generators,
				wavelength_min,
				wavelength_max,
				amplitude_min,
				amplitude_max,
				horizontal_scale,
				vertical_scale,
				edge_mode,
				seed,
			} => {
				visitor.parameter("wave_type", wave_type, WaveType::default());
				visitor.parameter("total_generators", total_generators, 5);
				visitor.parameter("wavelength_min", wavelength_min, 20.);
				visitor.parameter("wavelength_max", wavelength_max, 240.);
				visitor.parameter("amplitude_min", amplitude_min, 4.);
				visitor.parameter("amplitude_max", amplitude_max, 28.);
				visitor.parameter("horizontal_scale", horizontal_scale, 100.);
				visitor.parameter("vertical_scale", vertical_scale, 100.);
				visitor.parameter("edge_mode", edge_mode, GradientSpread::Clear);
				visitor.parameter("seed", seed, 0);
			}
			Self::Displace {
				mode,
				displacement,
				angle,
				distance,
				x_displacement,
				y_displacement,
				offset,
				edge_mode,
			} => {
				visitor.parameter("mode", mode, DisplaceMode::default());
				visitor.parameter("displacement", displacement, Graphic::default());
				visitor.parameter("angle", angle, 135.);
				visitor.parameter("distance", distance, 10.);
				visitor.parameter("x_displacement", x_displacement, Graphic::default());
				visitor.parameter("y_displacement", y_displacement, Graphic::default());
				visitor.parameter("offset", offset, DVec2::splat(10.));
				visitor.parameter("edge_mode", edge_mode, GradientSpread::Clear);
			}
			Self::Pixelate { cell_size, offset } => {
				visitor.parameter("cell_size", cell_size, 10.);
				visitor.parameter("offset", offset, DVec2::ZERO);
			}
			// For PSD interop, the angles of its first three screens
			Self::ColorHalftone {
				radius,
				red_angle,
				green_angle,
				blue_angle,
				offset,
				phase,
			} => {
				visitor.parameter("radius", radius, 8.);
				visitor.parameter("red_angle", red_angle, 108.);
				visitor.parameter("green_angle", green_angle, 162.);
				visitor.parameter("blue_angle", blue_angle, 90.);
				visitor.parameter("offset", offset, DVec2::ZERO);
				visitor.parameter("phase", phase, 0.);
			}
			Self::Adjustment(adjustment) => adjustment.visit_parameters(visitor),
		}
	}
}

/// What a value needs to ride an attribute.
pub(crate) trait ParameterValue: Clone + Send + Sync + Default + Debug + PartialEq + CacheHash + 'static {}
impl<T: Clone + Send + Sync + Default + Debug + PartialEq + CacheHash + 'static> ParameterValue for T {}

/// Handles each parameter of an operation, given the attribute key it rides and its implicit default.
pub(crate) trait ParameterVisitor {
	fn parameter<T: ParameterValue>(&mut self, key: &str, value: &mut T, default: T);
}

/// Stamps each parameter that differs from its default onto a row.
struct WriteParameters<'a>(&'a mut Item<EffectKind>);

impl ParameterVisitor for WriteParameters<'_> {
	fn parameter<T: ParameterValue>(&mut self, key: &str, value: &mut T, default: T) {
		if *value != default {
			self.0.set_attribute(key, value.clone());
		}
	}
}

/// Reads each parameter from a row, or its default where the row lacks it.
struct ReadParameters<'a>(&'a Item<EffectKind>);

impl ParameterVisitor for ReadParameters<'_> {
	fn parameter<T: ParameterValue>(&mut self, key: &str, value: &mut T, default: T) {
		*value = self.0.attribute::<T>(key).cloned().unwrap_or(default);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::{Gradient, GradientStop};

	#[test]
	fn content_images_keep_the_filters_and_what_they_merge_but_not_the_pieces_cast_around_them() {
		let blur = EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let mut shadow = EffectOperation::default_for(EffectKind::DropShadow);
		if let EffectOperation::DropShadow { color, .. } = &mut shadow {
			*color = Color::RED;
		}
		let mask = EffectOperation::Mask {
			mask: Graphic::from(Color::WHITE),
			mode: MaskMode::Alpha,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let kinds = |operations: Vec<EffectOperation>| -> Vec<EffectKind> { Effects::from_operations(operations).content_image().operations().map(|operation| operation.kind()).collect() };

		// A shadow is cast from the content, unless a later filter merges it into the content's image
		assert!(kinds(vec![shadow.clone()]).is_empty());
		assert_eq!(kinds(vec![blur.clone(), shadow.clone()]), [EffectKind::Blur]);
		let merged = Effects::from_operations([shadow.clone(), blur.clone()]);
		assert!(matches!(merged.content_image(), Cow::Borrowed(_)));

		// Masks and adjustments process the content's image wherever they lie, and a shadow cast between them is left out
		assert_eq!(kinds(vec![shadow.clone(), mask.clone()]), [EffectKind::Mask]);
		let invert = EffectOperation::Adjustment(Adjustment::Invert);
		let filtered = vec![mask.clone(), shadow.clone(), blur, invert, shadow, mask];
		assert_eq!(kinds(filtered), [EffectKind::Mask, EffectKind::DropShadow, EffectKind::Blur, EffectKind::Invert, EffectKind::Mask]);
	}

	#[test]
	fn rows_round_trip_their_operations_eliding_defaults() {
		let operations = [
			EffectOperation::Blur {
				radius_mask: Default::default(),
				radius: 6.,
				box_blur: true,
				gamma: false,
			},
			EffectOperation::default_for(EffectKind::DropShadow),
			EffectOperation::InnerShadow {
				color: Color::RED,
				blend_mode: BlendMode::Normal,
				angle: 30.,
				distance: 3.,
				choke: 25.,
				size: 6.,
				contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::ONE]),
			},
			EffectOperation::OuterGlow {
				color: Graphic::from(Color::BLUE),
				blend_mode: BlendMode::Normal,
				technique: GlowTechnique::Precise,
				spread: 10.,
				size: 8.,
				range: 30.,
				contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::ONE]),
				noise: 25.,
				jitter: 10.,
				seed: 7,
			},
			EffectOperation::InnerGlow {
				color: Graphic::from(Gradient::new([0., 1.].map(|position| GradientStop {
					position,
					midpoint: 0.5,
					color: Color::from_rgbaf32_unchecked(position as f32, 1., 0., 1.),
				}))),
				blend_mode: BlendMode::Overlay,
				technique: GlowTechnique::Softer,
				source: GlowSource::Center,
				choke: 20.,
				size: 3.,
				range: 50.,
				contour: TransferCurve::default(),
				noise: 25.,
				jitter: 10.,
				seed: 7,
			},
			EffectOperation::Satin {
				color: Color::BLACK,
				blend_mode: BlendMode::Normal,
				angle: 45.,
				distance: 6.,
				size: 2.,
				invert: false,
				contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::ONE]),
			},
			EffectOperation::Outline {
				paint: Graphic::from(Color::RED),
				blend_mode: BlendMode::Normal,
				weight: 7.,
				align: StrokeAlign::Center,
				contour_gradient: true,
			},
			EffectOperation::BevelAndEmboss {
				style: BevelStyle::PillowEmboss,
				technique: BevelTechnique::ChiselSoft,
				depth: 250.,
				direction: BevelDirection::Down,
				size: 12.,
				soften: 2.,
				angle: -45.,
				altitude: 60.,
				highlight_color: Color::YELLOW,
				highlight_blend_mode: BlendMode::Overlay,
				shadow_color: Color::BLUE,
				shadow_blend_mode: BlendMode::Normal,
				texture: Graphic::from(Color::GREEN),
				texture_depth: -50.,
				slope_range: 40.,
				gloss_antialiased: true,
				slope_antialiased: true,
				gloss_contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::ONE]),
				slope_contour: TransferCurve::new(vec![DVec2::Y, DVec2::X]),
			},
			EffectOperation::PaintOverlay {
				paint: Graphic::from(Gradient::new([0., 1.].map(|position| GradientStop {
					position,
					midpoint: 0.5,
					color: Color::from_rgbaf32_unchecked(position as f32, 0., 1., 1.),
				}))),
				blend_mode: BlendMode::Multiply,
				opacity: 60.,
			},
			EffectOperation::Feather { distance: 4.5 },
			EffectOperation::Emboss {
				angle: -20.,
				height: 6.5,
				amount: 300.,
			},
			EffectOperation::Sharpen {
				amount: 120.,
				radius: 2.,
				threshold: 4.,
				edges_only: true,
			},
			EffectOperation::HighPass { radius: 3. },
			EffectOperation::Speckle {
				amount: 30.,
				distribution: NoiseDistribution::Gaussian,
				monochromatic: true,
				seed: 4,
			},
			EffectOperation::Dissolve { opacity: 25., seed: 9 },
			EffectOperation::MotionBlur {
				angle: 30.,
				distance: -12.,
				gamma: true,
			},
			EffectOperation::RadialBlur {
				method: RadialBlurMethod::Zoom,
				amount: 40.,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(2., 1.), 0.3, DVec2::new(5., -7.)),
				gamma: false,
			},
			EffectOperation::Twirl {
				angle: -200.,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(80., 40.), 0.3, DVec2::new(5., 6.)),
			},
			EffectOperation::Pinch {
				amount: -30.,
				transform: DAffine2::from_scale(DVec2::splat(50.)),
			},
			EffectOperation::Spherize {
				amount: 60.,
				cylindrical: true,
				transform: DAffine2::from_translation(DVec2::new(-3., 4.)) * DAffine2::from_angle(std::f64::consts::FRAC_PI_2),
			},
			EffectOperation::PolarCoordinates {
				inverse: true,
				transform: DAffine2::from_cols_array(&[30., 0., 10., 20., 15., 10.]),
			},
			EffectOperation::Warp {
				style: WarpStyle::Fish,
				bend: -35.,
				horizontal_distortion: 20.,
				vertical_distortion: -10.,
				vertical: true,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(120., 60.), -0.2, DVec2::new(8., -4.)),
			},
			EffectOperation::Ripple {
				amount: -250.,
				size: 32.,
				edge_mode: GradientSpread::Pad,
			},
			EffectOperation::Wave {
				wave_type: WaveType::Triangle,
				total_generators: 3,
				wavelength_min: 15.,
				wavelength_max: 60.,
				amplitude_min: 2.,
				amplitude_max: 9.,
				horizontal_scale: 100.,
				vertical_scale: 40.,
				edge_mode: GradientSpread::Repeat,
				seed: 7,
			},
			EffectOperation::Displace {
				mode: DisplaceMode::Angle,
				displacement: Graphic::from(Color::RED),
				angle: -30.,
				distance: 25.,
				x_displacement: Graphic::default(),
				y_displacement: Graphic::default(),
				offset: DVec2::splat(10.),
				edge_mode: GradientSpread::Repeat,
			},
			EffectOperation::Displace {
				mode: DisplaceMode::XAndY,
				displacement: Graphic::default(),
				angle: 135.,
				distance: 10.,
				x_displacement: Graphic::from(Color::RED),
				y_displacement: Graphic::from(Color::GREEN),
				offset: DVec2::new(25., -5.),
				edge_mode: GradientSpread::Pad,
			},
			EffectOperation::Pixelate {
				cell_size: 7.5,
				offset: DVec2::new(3., -2.5),
			},
			EffectOperation::ColorHalftone {
				radius: 12.,
				red_angle: 0.,
				green_angle: 45.,
				blue_angle: 90.,
				offset: DVec2::new(-4., 6.),
				phase: 25.,
			},
			EffectOperation::FindEdges,
			EffectOperation::MinimumMaximum {
				radius: 2.5,
				mode: MinimumMaximumMode::Maximum,
			},
			EffectOperation::convolution_kernel("0 1\n1 2", Some(4.), 12., true),
			EffectOperation::Blur {
				radius_mask: Graphic::from(Color::WHITE),
				radius: 3.,
				box_blur: false,
				gamma: true,
			},
			EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color: Color::GREEN,
				blend_mode: BlendMode::Screen,
				opacity: 100.,
			}),
		];

		for operation in operations {
			assert_eq!(Effect::new(&operation).operation(), operation);
		}

		// A solid paint decodes into the color overlay adjustment, which the Paint Overlay row also carries
		let solid = EffectOperation::PaintOverlay {
			paint: Graphic::from(Color::RED),
			blend_mode: BlendMode::Normal,
			opacity: 50.,
		};
		let solid_row = Effect::new(&solid);
		assert_eq!(solid_row.kind(), EffectKind::PaintOverlay);
		assert_eq!(
			solid_row.operation(),
			EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color: Color::RED,
				blend_mode: BlendMode::Normal,
				opacity: 50.,
			})
		);

		let default_row = Effect::new(&EffectOperation::default_for(EffectKind::DropShadow));
		assert_eq!(default_row.0.attributes().iter_any().count(), 0, "a default operation stamps no parameters");
	}

	#[test]
	fn adjustment_rows_elide_their_defaults_and_name_grouped_parameters() {
		use EffectKind::*;
		let kinds = [
			Desaturate,
			GammaCorrection,
			MakeOpaque,
			BrightnessContrast,
			Levels,
			Curves,
			BlackAndWhite,
			HueSaturation,
			Invert,
			Threshold,
			GradientMap,
			Vibrance,
			ChannelMixer,
			SelectiveColor,
			Posterize,
			Exposure,
			ColorBalance,
			PhotoFilter,
			ColorLookup,
			PaintOverlay,
			Mask,
			Feather,
			ConvolutionKernel,
			Emboss,
			FindEdges,
			MinimumMaximum,
			Solarize,
			Sharpen,
			HighPass,
			Speckle,
			Dissolve,
			MotionBlur,
			RadialBlur,
			Twirl,
			Pinch,
			Spherize,
			PolarCoordinates,
			Warp,
			Ripple,
			Wave,
			Displace,
			Pixelate,
			ColorHalftone,
		];
		for kind in kinds {
			let operation = EffectOperation::default_for(kind);
			assert_eq!(operation.kind(), kind);
			assert_eq!(Effect::new(&operation).0.attributes().iter_any().count(), 0, "{kind} stamps no defaults");
		}

		// A parameter in one of the node's groups rides the attribute named with the group's prefix
		let mut levels = EffectOperation::default_for(Levels);
		if let EffectOperation::Adjustment(Adjustment::Levels(settings)) = &mut levels {
			settings.blue.midtones = 1.5;
		}
		let row = Effect::new(&levels);
		assert_eq!(row.0.attribute::<f64>("blue_midtones"), Some(&1.5));
		assert_eq!(row.operation(), levels);
	}

	#[test]
	fn displacements_draw_only_the_maps_their_mode_reads() {
		let [displacement, x_displacement, y_displacement] = [Color::RED, Color::GREEN, Color::BLUE].map(Graphic::from);
		let displace = |mode, distance| EffectOperation::Displace {
			mode,
			displacement: displacement.clone(),
			angle: 135.,
			distance,
			x_displacement: x_displacement.clone(),
			y_displacement: y_displacement.clone(),
			offset: DVec2::new(0., distance),
			edge_mode: GradientSpread::Clear,
		};

		assert!(displace(DisplaceMode::Angle, 10.).drawn_paints().eq([&displacement]));
		assert!(displace(DisplaceMode::XAndY, 10.).drawn_paints().eq([&x_displacement, &y_displacement]));

		// Without a distance, each mode changes nothing and draws no maps
		for mode in [DisplaceMode::Angle, DisplaceMode::XAndY] {
			let operation = displace(mode, 0.);
			assert!(operation.changes_nothing() && operation.drawn_paints().next().is_none(), "{operation:?}");
		}
	}

	#[test]
	fn effects_that_change_nothing_reach_nowhere() {
		let shadow = EffectOperation::DropShadow {
			color: Color::TRANSPARENT,
			blend_mode: BlendMode::Normal,
			angle: 180.,
			distance: 10.,
			spread: 20.,
			size: 5.,
			contour: TransferCurve::default(),
			knockout: true,
		};
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};

		let invisible = Effects::from_operations([shadow.clone()]);
		assert!(invisible.changes_nothing());
		assert_eq!(invisible.reach(), 0., "an invisible shadow shouldn't grow the area its content renders across");

		let blurred = Effects::from_operations([shadow, blur]);
		assert!(!blurred.changes_nothing());
		assert_eq!(blurred.reach(), 12., "only the blur reaches past the content");
	}

	#[test]
	fn lengths_that_arent_finite_decode_as_zero() {
		let row = Effect::new(&EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Normal,
			angle: 90.,
			distance: f64::NAN,
			spread: 3.,
			size: f64::INFINITY,
			contour: TransferCurve::default(),
			knockout: true,
		});

		let EffectOperation::DropShadow { distance, spread, size, .. } = row.operation() else {
			panic!("the row changed kind")
		};
		assert_eq!((distance, spread, size), (0., 3., 0.));
	}

	#[test]
	fn contour_gradient_positions_land_on_the_gradients_samples() {
		// An outline of 3 aligned outside spans from 3.5 past the edge to 0.5 inside it, so its middle pixel lies halfway
		let (start, span) = contour_gradient_span(3., StrokeAlign::Outside);
		assert_eq!((start, span), (3.5, 4.));
		assert_eq!(contour_gradient_position(1.5, start as f32, span as f32), 128. / 255.);
		assert_eq!(contour_gradient_position(-5., start as f32, span as f32), 1.);

		// A centered outline spans a unit more
		assert_eq!(contour_gradient_span(8., StrokeAlign::Center), (4.5, 10.));
	}

	#[test]
	fn bevel_contours_continue_straight_past_their_ends() {
		// Inner and outer bevels map the range down from the top and up from the foot, while an emboss maps its whole slope
		assert_eq!(slope_contour_input(0.75, BevelStyle::InnerBevel, 50.), 0.5);
		assert_eq!(slope_contour_input(0.25, BevelStyle::OuterBevel, 50.), 0.5);
		assert_eq!(slope_contour_input(0.3, BevelStyle::Emboss, 25.), 0.3);

		// A curve dipping below 0 near its start is held flat there, and so continues flat before it
		let dipping = TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.75, 0.), DVec2::ONE]).evaluator();
		let slopes = contour_end_slopes(&dipping);
		assert_eq!(slopes.0, 0.);
		assert_eq!(extended_contour(&dipping, slopes, -0.5), 0.);

		// A straight contour continues along its slope either way, and meets its ends there
		let straight = TransferCurve::default().evaluator();
		let slopes = contour_end_slopes(&straight);
		for x in [-0.5, 0., 1., 1.5] {
			assert!((extended_contour(&straight, slopes, x) - x).abs() < 1e-6, "the straight contour at {x}");
		}
	}

	#[test]
	fn a_glows_noise_and_jitter_that_arent_finite_decode_as_zero() {
		let row = Effect::new(&EffectOperation::InnerGlow {
			color: Graphic::from(Color::BLACK),
			blend_mode: BlendMode::Screen,
			technique: GlowTechnique::Softer,
			source: GlowSource::Edge,
			choke: 0.,
			size: 5.,
			range: 50.,
			contour: TransferCurve::default(),
			noise: f64::NAN,
			jitter: f64::INFINITY,
			seed: 3,
		});

		let EffectOperation::InnerGlow { noise, jitter, seed, .. } = row.operation() else {
			panic!("the row changed kind")
		};
		assert_eq!((noise, jitter, seed), (0., 0., 3));
	}

	#[test]
	fn a_fading_glow_paints_nothing_where_its_raw_strength_isnt_a_number() {
		let gradient = Graphic::from(Gradient::new([0., 1.].map(|position| GradientStop {
			position,
			midpoint: 0.5,
			color: Color::from_rgbaf32_unchecked(1., position as f32, 0., 1.),
		})));
		let gradient = GlowFill::of(&gradient).expect("a gradient fills a glow");

		for paint in [GlowFill::Solid(Color::BLACK), gradient] {
			assert_eq!(paint.color_at(0.5, f64::NAN, true).a(), 0.);
			assert_eq!(paint.grained_color_at(0.5, f64::NAN, true, [0.5, 0.5], &[0.25, -0.5], 1.).a(), 0.);
		}
	}

	#[test]
	fn the_expected_grained_alpha_is_its_mean_over_the_grain() {
		// The held alpha averaged over grain spread evenly from -1 to 1
		let mean = |alpha: f64, noise: f64, limit: f64| {
			let count = 100_000;
			let held = |index: usize| (alpha + noise * (2. * (index as f64 + 0.5) / count as f64 - 1.)).clamp(0., limit);
			(0..count).map(held).sum::<f64>() / count as f64
		};

		// Held at neither end, at none, at full, at both, under limits below the alpha and of none, and without noise
		let cases = [(0.5, 0.2, 1.), (0.1, 0.5, 1.), (1., 0.5, 1.), (0.5, 1., 1.), (0.8, 0.3, 0.4), (0.3, 0.6, 0.), (0.4, 0., 0.25)];
		for (alpha, noise, limit) in cases {
			let expected = expected_grained_alpha(alpha, noise, limit);
			assert!((expected - mean(alpha, noise, limit)).abs() < 1e-6, "alpha {alpha}, noise {noise}, limit {limit}: {expected}");
		}

		// On a plateau, half the grain leaves it opaque and the rest fades it evenly by up to the noise
		assert_eq!(expected_grained_alpha(1., 0.5, 1.), 0.875);
	}

	#[test]
	fn the_expected_grained_alpha_keeps_its_alpha_under_noise_too_slight_to_move_it() {
		// Held at full, at neither end, at the limit, and at none
		for (alpha, limit) in [(1., 1.), (0.5, 1.), (0.3, 0.3), (0., 1.)] {
			let expected = expected_grained_alpha(alpha, 1e-20, limit);
			assert!((expected - alpha).abs() < 1e-12, "alpha {alpha}, limit {limit}: {expected}");
		}
	}

	#[test]
	fn noise_raises_a_glow_of_a_transparent_gradient_but_not_one_of_no_opacity() {
		let transparent = |opacity: f64| {
			let stops = [0., 1.].map(|position| GradientStop {
				position,
				midpoint: 0.5,
				color: Color::RED.with_alpha(0.),
			});
			Graphic::from(Item::new_from_element(Gradient::new(stops)).with_attribute(ATTR_OPACITY, opacity))
		};
		let glows = |color: Graphic, noise: f64| {
			let outer = EffectOperation::OuterGlow {
				color: color.clone(),
				blend_mode: BlendMode::Screen,
				technique: GlowTechnique::Softer,
				spread: 0.,
				size: 5.,
				range: 50.,
				contour: TransferCurve::default(),
				noise,
				jitter: 0.,
				seed: 0,
			};
			let inner = EffectOperation::InnerGlow {
				color,
				blend_mode: BlendMode::Screen,
				technique: GlowTechnique::Softer,
				source: GlowSource::Edge,
				choke: 0.,
				size: 5.,
				range: 50.,
				contour: TransferCurve::default(),
				noise,
				jitter: 0.,
				seed: 0,
			};
			[outer, inner]
		};

		for glow in glows(transparent(1.), 0.) {
			assert!(glow.changes_nothing(), "{glow:?} without noise");
		}
		for glow in glows(transparent(1.), 100.) {
			assert!(!glow.changes_nothing(), "{glow:?} with noise");
		}
		// The paint's opacity, and a solid color's alpha, fade the glow after the noise
		for glow in glows(transparent(0.), 100.).into_iter().chain(glows(Graphic::from(Color::TRANSPARENT), 100.)) {
			assert!(glow.changes_nothing(), "{glow:?} of no opacity");
		}
	}

	#[test]
	fn a_jittered_gradient_glow_spanning_far_more_grain_than_it_samples_takes_its_expected_color() {
		use core_types::list::ATTR_GRADIENT_SPACE;
		use vector_types::gradient::GradientSpace;

		// A gradient from black to white in gamma, so a color's gray is its place along it
		let stops = [(0., Color::BLACK), (1., Color::WHITE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
		let paint = Graphic::from(Item::new_from_element(Gradient::new(stops)).with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma));
		let paint = GlowFill::of(&paint).expect("a gradient fills a glow");

		// Full strength jittered fully has a mean gray of a quarter, from which samples all moved to the end deviate the most
		let gray = |deviation_scale: f64| paint.grained_color_at(1., 1., false, [0., 1.], &[-1.; 16], deviation_scale).to_gamma_srgb_channels()[0];
		assert!((gray(1.) - 1.).abs() < 1e-3, "{}", gray(1.));
		assert!((gray(0.) - 0.25).abs() < 1e-3, "{}", gray(0.));
		assert!((gray(0.25) - (0.25 + 0.75 * 0.25)).abs() < 1e-3, "{}", gray(0.25));
	}

	#[test]
	fn shadows_fall_away_from_the_light() {
		// Light from the upper left casts the shadow down and to the right
		let offset = shadow_offset(120., 10.);
		assert!((offset - DVec2::new(5., 10. * 60_f64.to_radians().sin())).length() < 1e-9);
		assert!((shadow_offset(90., 5.) - DVec2::new(0., 5.)).length() < 1e-9);
	}

	#[test]
	fn spread_hardens_whole_units_of_the_size() {
		assert_eq!(grow_and_tent(16., 0.), (0., 16.));
		assert_eq!(grow_and_tent(16., 50.), (8., 8.));
		// Growing by 3.3 rounds to 3, and by 3.5 rounds up to 4
		assert_eq!(grow_and_tent(10., 33.), (3., 7.));
		assert_eq!(grow_and_tent(7., 50.), (4., 3.));
		assert_eq!(grow_and_tent(16., 100.), (16., 0.));
		// A tent of one unit softens like one of two
		assert_eq!(grow_and_tent(1., 0.), (0., 2.));
		assert_eq!(grow_and_tent(3., 50.), (2., 2.));
	}
}
