//! An item's effects: an ordered list of image operations on the pixels the item renders to, stored in the `ATTR_EFFECTS` attribute.
//! Each row is an [`EffectKind`] whose parameters ride its item as attributes, read as their defaults when absent.
//! Each renderer decodes the rows into [`EffectOperation`]s and carries them out its own way, at the resolution of each render.

use crate::Graphic;
use crate::adjustment::{Adjustment, ChannelShuffle};
use crate::blend_if::BlendIfRanges;
use crate::filters::{Convolution, NoiseDistribution};
use crate::masks::{MaskMode, mask_feather_sigma};
use crate::parameters::{ParameterVisitor, ReadParameters, WriteParameters};
use crate::resampling::{DisplaceMode, RadialBlurMethod, WaveType, confines_to_frame};
use crate::warp::WarpStyle;
use core_types::ATTR_TRANSFORM;
use core_types::Color;
use core_types::blending::BlendMode;
use core_types::color::SRGBA8;
use core_types::graphene_hash::CacheHash;
use core_types::list::{ATTR_EFFECTS, ATTR_OPACITY, ATTR_OPACITY_FILL, Item, ItemAttributeValues, List};
use core_types::transfer_curve::{TransferCurve, TransferCurveEvaluator};
use dyn_any::DynAny;
use glam::{DAffine2, DMat2, DVec2, DVec3};
use std::borrow::Cow;
use std::fmt::Debug;
use std::ops::Range;
use vector_types::gradient::GradientEvaluator;
use vector_types::vector::style::StrokeAlign;
use vector_types::{Gradient, GradientSettings, GradientSpread};

/// The image operation an [`Effect`] carries out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, CacheHash)]
pub enum EffectKind {
	/// Softens the content by blurring it, evenly or more where its radius mask is brighter.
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
	/// Paints a band along the content's silhouette.
	Outline,
	/// Lights the content as if raised from the surface or pressed into it, with highlights and shadows along its edges.
	BevelAndEmboss,
	/// Paints over the content within its silhouette, mixing with its colors by a blend mode. A solid color paint is the color overlay adjustment.
	PaintOverlay,
	/// Hides the content where another graphic is dark or transparent.
	Mask,
	/// Fades the content out toward its edges, reaching nothing at them.
	Feather,
	/// Sums each pixel's neighbors weighted by a kernel of numbers.
	ConvolutionKernel,
	/// Grays the content, showing its edges in relief as if lit from one side.
	Emboss,
	/// Outlines the content's edges in dark over white.
	FindEdges,
	/// Spreads each pixel's darkest or lightest neighboring colors.
	MinimumMaximum,
	/// Gives each pixel the middle value of each channel among those around it, removing specks while keeping edges.
	Median,
	/// Simplifies the content into flat strokes of color which follow its edges, keeping them sharp.
	Kuwahara,
	/// Exaggerates how much each pixel differs from a blur of those around it, or only along edges, from its four neighbors.
	Sharpen,
	/// Keeps how much each pixel differs from a blur of those around it, around middle gray.
	HighPass,
	/// Scatters random offsets across the colors, fixed in place on the content.
	Speckle,
	/// Shows a random scattering of the content fully opaque and hides the rest, more where it's more opaque.
	Dissolve,
	/// Smears the content along a line, as if it moved while being captured.
	MotionBlur,
	/// Smears the content around a center or toward it.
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
	/// Blurs what lies beneath the content within its silhouette, as if seen through frosted glass.
	BackgroundBlur,
	/// Shows the content only where its own colors, and those of what lies beneath it, fall within ranges of their channels.
	BlendIf,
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
	/// Takes each channel's level from another channel or a constant, as 'Into Channels' and 'From Channels' do.
	ShuffleChannels,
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
			Self::Median => "Median",
			Self::Kuwahara => "Kuwahara",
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
			Self::BackgroundBlur => "Background Blur",
			Self::BlendIf => "Blend If",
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
			Self::ShuffleChannels => "Shuffle Channels",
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

/// The most pixels a median's square reaches out from its center on its grid, whose cost grows with the square's area. Past it, the grid coarsens instead.
pub const MAX_MEDIAN_GRID_RADIUS: f64 = 16.;

/// The largest radius of a Kuwahara's round neighborhood on its grid. The cost grows with the neighborhood's area, however elongated, so past this the grid coarsens instead.
pub const MAX_KUWAHARA_GRID_RADIUS: f64 = 16.;

/// The standard deviation of the Gaussian averaging the edge directions a Kuwahara of `radius` follows, in the same units, so its strokes line up with the shapes around them rather than each pixel's own detail.
pub fn kuwahara_direction_sigma(radius: f64) -> f64 {
	(radius / 3.).max(1.)
}

/// How far a Kuwahara of `radius` reaches at most, along an edge where its neighborhood lengthens by all of its `stretch` percentage.
fn kuwahara_neighborhood_reach(radius: f64, stretch: f64) -> f64 {
	radius.max(0.) * (1. + stretch.clamp(0., 100.) / 100.)
}

/// One of the coverages an effect is drawn from, which a render can output in place of the effects' result, so an SVG can embed it as a map of what its filters can't work out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EffectCapture {
	/// The effect's place in its item's list, or in its run of that list once a renderer splits the list into runs.
	pub index: usize,
	/// Which of the effect's coverages, for an effect drawn from more than one.
	pub plane: usize,
}

impl EffectCapture {
	/// Not an effect's coverage but the share of each pixel within the content that its fill lets what lies beneath show through,
	/// which the parts of interior pieces blending with what lies beneath are cut to (see [`crate::effect_layers::PiecePlace::Through`]).
	pub const THROUGH_MASK: Self = Self { index: usize::MAX, plane: 0 };

	/// The plane of a paint overlay or outline holding its drawn paint as the GPU renders it, for an SVG that can't draw the paint whole as markup.
	pub const DRAWN_PAINT_PLANE: usize = usize::MAX;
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

/// The unit vector toward a bevel's light from its `angle` and `altitude` in degrees, with `lengths_to_target` mapping its effect space's directions into the y-down space it's lit in.
pub fn bevel_light(angle: f64, altitude: f64, lengths_to_target: DMat2) -> DVec3 {
	let (angle, altitude) = (angle.to_radians(), altitude.clamp(0., 90.).to_radians());
	let across = (lengths_to_target * DVec2::new(angle.cos(), -angle.sin())).try_normalize().unwrap_or(DVec2::X);
	(across * altitude.cos()).extend(altitude.sin())
}

/// How lit a bevel's surface sloping up by `gradient` (its rise per unit along each axis) is by the `light`, from 0 facing away from it to 1 facing it.
pub fn bevel_lit(gradient: DVec2, light: DVec3) -> f64 {
	(-gradient).extend(1.).normalize().dot(light).clamp(0., 1.)
}

/// How wide a bevel of the `style` and `size` makes its slopes, in the same units: the size, or half of it for an emboss, whose slopes rise from both sides of the edge.
pub fn bevel_span(style: BevelStyle, size: f64) -> f64 {
	match style {
		BevelStyle::InnerBevel | BevelStyle::OuterBevel => size,
		BevelStyle::Emboss | BevelStyle::PillowEmboss => size / 2.,
	}
}

/// How many texels a bevel's slopes rise across for each texel its lighting measures their gradient over, so slopes spanning many texels don't light as terraces of their half-float height.
pub const BEVEL_SLOPE_TEXELS_PER_STENCIL: f64 = 24.;

/// For PSD interop, under a gloss contour or a texture a bevel's highlight and shadow beneath the content reach no more than its height before its contour divided by this,
/// so the flat ground they shade ends at the slopes' foot. It's the same as [`GRADIENT_GLOW_FADE`].
pub const BEVEL_FOOT_FADE: f64 = 0.12;

/// The part of a bevel's height, which is centered on the edge, that the slopes it lights take up, from their foot to their top.
/// An inner bevel's slopes lie above the edge and an outer bevel's below it, each spanning half the height, while an emboss lights both halves.
pub fn slope_band(style: BevelStyle) -> (f64, f64) {
	match style {
		BevelStyle::InnerBevel => (0.5, 1.),
		BevelStyle::OuterBevel => (0., 0.5),
		BevelStyle::Emboss | BevelStyle::PillowEmboss => (0., 1.),
	}
}

/// Where a bevel's height `t` (0 at the foot of its edge-centered height and 1 at its top) falls along its contour, given the `range` percentage of the slope the contour spans.
/// For PSD interop, an inner bevel's contour spans the range down from the top, an outer bevel's spans it up from the foot, and an emboss's spans the whole slope.
/// The range is taken across the slope the style lights, which is half the height for an inner or outer bevel, so a contour of 100 spans their slope rather than twice it.
pub fn slope_contour_input(t: f64, style: BevelStyle, range: f64) -> f64 {
	let range = range.clamp(1., 100.) / 100.;
	let (foot, top) = slope_band(style);
	let slope = (t - foot) / (top - foot);
	match style {
		BevelStyle::InnerBevel => 1. - (1. - slope) / range,
		BevelStyle::OuterBevel => slope / range,
		BevelStyle::Emboss | BevelStyle::PillowEmboss => slope,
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

/// The `graphic` expressed in the own space of content placed by `placement`, for an effect with a drawn graphic that follows the content (see [`EffectOperation::drawn_paint_follows_content`]).
pub fn linked_to_content(graphic: Graphic, placement: DAffine2) -> Graphic {
	if placement == DAffine2::IDENTITY || !placement.matrix2.determinant().is_normal() {
		return graphic;
	}
	Graphic::Graphic(Box::new(Item::new_from_element(graphic).with_attribute(ATTR_TRANSFORM, placement.inverse())))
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
		operation.visit_parameters(&mut ReadParameters(&|key| self.0.attributes().get_any(key)));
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

/// An item's ordered list of effects. A pixel filter (like a blur, adjustment, mask, or feather) acts on the result of those before it, shadows and glows included, while shadows and glows are cast from the content and stack in order beneath it (or within it, for an inner shadow).
#[derive(Clone, Debug, Default, PartialEq, CacheHash)]
pub struct Effects(pub List<Effect>);

impl Effects {
	/// Creates the list of rows carrying out the given operations in order, stamped on untransformed content.
	pub fn from_operations(operations: impl IntoIterator<Item = EffectOperation>) -> Self {
		let mut effects = Self::default();
		for operation in operations {
			effects.0.push(Item::new_from_element(Effect::new(&operation)).with_attribute(ATTR_TRANSFORM, DAffine2::IDENTITY));
		}
		effects
	}

	/// The effects in the order they're carried out.
	pub fn effects(&self) -> impl Iterator<Item = &Effect> {
		self.0.iter_element_values()
	}

	/// The effects after the first `count`.
	pub fn after(&self, count: usize) -> Self {
		self.run(count.min(self.len())..self.len()).into_owned()
	}

	/// The effects decoded into the operations renderers carry out, in order.
	pub fn operations(&self) -> impl Iterator<Item = EffectOperation> + '_ {
		self.effects().map(Effect::operation)
	}

	/// Whether carrying out the effects leaves the content as it is, like a blur of no radius, so renderers can skip them.
	pub fn change_nothing(&self) -> bool {
		self.operations().all(|operation| operation.changes_nothing())
	}

	/// Whether the effects might change the content's alpha, as any but an adjustment keeping it (see [`Adjustment::may_change_alpha`]) can unless it changes nothing.
	pub fn may_change_alpha(&self) -> bool {
		self.operations().any(|operation| {
			!operation.changes_nothing()
				&& match &operation {
					EffectOperation::Adjustment(adjustment) => adjustment.may_change_alpha(),
					_ => true,
				}
		})
	}

	/// The effects of the given range of rows decoded into operations, in order.
	pub fn operations_in(&self, rows: Range<usize>) -> impl Iterator<Item = EffectOperation> + '_ {
		self.effects().skip(rows.start).take(rows.len()).map(Effect::operation)
	}

	/// How far past the content the effects together can paint, or a background blur among them reads what lies beneath, in the effect space of a run of them.
	/// It leaves out what [`Effects::reach_around`] adds from the content's bounds and what it paints past its frame, for the effects relative to its extent.
	pub fn reach(&self) -> f64 {
		self.operations().map(|operation| operation.painted_reach()).sum()
	}

	/// How far past the content the effects together paint or read from, in the effect space of a run of them, which the region they're worked out over covers.
	pub fn working_reach(&self) -> f64 {
		self.operations().map(|operation| operation.working_reach()).sum()
	}

	/// How far past the content a render of the effects must reach to draw them right (see [`EffectOperation::required_reach`]), in the effect space of a run of them.
	pub fn required_reach(&self) -> f64 {
		self.operations().map(|operation| operation.required_reach()).sum()
	}

	/// How many pixels per unit of their effect space a run of these effects renders at, at most, if any of them works on the content's own grid (see [`EffectOperation::works_on_content_grid`]).
	/// It's one, except that a median reaching past [`MAX_MEDIAN_GRID_RADIUS`] whole units, or a Kuwahara past [`MAX_KUWAHARA_GRID_RADIUS`], coarsens the grid to bound its cost.
	pub fn content_grid_resolution(&self) -> Option<f64> {
		let grid_resolution = |operation: EffectOperation| match operation {
			EffectOperation::Median { radius } => (MAX_MEDIAN_GRID_RADIUS / radius.floor()).min(1.),
			EffectOperation::Kuwahara { radius, .. } => (MAX_KUWAHARA_GRID_RADIUS / radius).min(1.),
			_ => 1.,
		};
		self.operations().filter(EffectOperation::works_on_content_grid).map(grid_resolution).reduce(f64::min)
	}

	/// Splits the rows into runs stamped in the same space, in order, each with the transform its effects were stamped at.
	/// A transform applied between two effects, or an effect on the content's own grid (which runs alone at its grid's resolution), starts a new run around the result of those before it.
	/// Effects that change nothing join the run they're in, and a run of only those takes the space of the next effect.
	pub fn runs(&self) -> Vec<(DAffine2, Range<usize>)> {
		let mut runs: Vec<(DAffine2, Range<usize>)> = Vec::new();
		let (mut run_changes_something, mut run_on_content_grid) = (false, false);
		for (index, effect) in self.effects().enumerate() {
			let stamped_transform: DAffine2 = self.0.attribute_cloned_or_default(ATTR_TRANSFORM, index);
			let operation = effect.operation();
			let (changes_something, on_content_grid) = (!operation.changes_nothing(), operation.works_on_content_grid());

			let shares_grid = !(on_content_grid && run_changes_something) && !(run_on_content_grid && changes_something);
			if let Some((transform, rows)) = runs.last_mut()
				&& shares_grid
				&& (!changes_something || !run_changes_something || same_linear_part(transform.matrix2, stamped_transform.matrix2))
			{
				if changes_something && !run_changes_something {
					*transform = stamped_transform;
				}
				rows.end = index + 1;
				run_changes_something |= changes_something;
				run_on_content_grid |= on_content_grid;
			} else {
				runs.push((stamped_transform, index..index + 1));
				(run_changes_something, run_on_content_grid) = (changes_something, on_content_grid);
			}
		}
		runs
	}

	/// Moves the transforms the effects were stamped at onto content whose `baked` transform went into its geometry, and the graphics and the circles and squares of radial blurs and warps that follow the content with them.
	pub fn rebase_stamped_transforms(&mut self, baked: DAffine2) {
		if let Some(transforms) = self.0.iter_attribute_values_mut::<DAffine2>(ATTR_TRANSFORM) {
			transforms.for_each(|transform| *transform = rebased_stamped_transform(*transform, baked));
		}

		// A graphic following the content (see `EffectOperation::drawn_paint_follows_content`) lies in its own space, which `baked` now places within the geometry
		if baked == DAffine2::IDENTITY || !baked.matrix2.determinant().is_normal() {
			return;
		}
		for effect in self.0.iter_element_values_mut() {
			let keys: &[&str] = match effect.kind() {
				EffectKind::Mask => &["mask"],
				EffectKind::Blur => &["radius_mask"],
				EffectKind::PaintOverlay | EffectKind::Outline => &["paint"],
				EffectKind::BevelAndEmboss => &["texture"],
				EffectKind::Displace => &["displacement", "x_displacement", "y_displacement"],
				_ => continue,
			};
			for key in keys {
				if let Some(graphic) = effect.0.attribute_mut::<Graphic>(key) {
					*graphic = Graphic::Graphic(Box::new(Item::new_from_element(std::mem::take(graphic)).with_attribute(ATTR_TRANSFORM, baked)));
				}
			}
		}

		// A radial blur's or warp's transform is placed from the effect space's origin, which moves by the translation `baked` took from the content
		for index in 0..self.0.len() {
			let stamped_transform = self.0.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
			if let Some(effect) = self.0.element_mut(index)
				&& matches!(
					effect.kind(),
					EffectKind::RadialBlur | EffectKind::Twirl | EffectKind::Pinch | EffectKind::Spherize | EffectKind::PolarCoordinates | EffectKind::Warp
				) {
				let transform = effect.0.attribute_mut_or_insert_default::<DAffine2>("transform");
				transform.translation += stamped_transform.matrix2 * baked.translation;
			}
		}
	}

	/// The effects of a run of rows, borrowed when the run is every row.
	pub fn run(&self, rows: Range<usize>) -> Cow<'_, Effects> {
		match rows == (0..self.len()) {
			true => Cow::Borrowed(self),
			false => Cow::Owned(Effects(rows.filter_map(|index| self.0.clone_item(index)).collect())),
		}
	}

	/// The effects with operations that `keep` accepts, in order, each still stamped where it was.
	pub fn keeping(&self, keep: impl Fn(&EffectOperation) -> bool) -> Self {
		let kept = self.effects().enumerate().filter(|(_, effect)| keep(&effect.operation())).map(|(index, _)| index);
		Effects(kept.filter_map(|index| self.0.clone_item(index)).collect())
	}

	/// How far past the content the effects together can paint along each axis of the space `content_transform` places the content in.
	pub fn reach_along_axes(&self, content_transform: DAffine2) -> DVec2 {
		self.reach_along_axes_by(content_transform, EffectOperation::painted_reach)
	}

	/// Like [`Self::reach_along_axes`], measuring how far each effect reaches in its effect space by `reach`.
	pub fn reach_along_axes_by(&self, content_transform: DAffine2, reach: impl Fn(&EffectOperation) -> f64) -> DVec2 {
		(self.runs().into_iter())
			.map(|(stamped_transform, rows)| self.operations_in(rows).map(|operation| reach(&operation)).sum::<f64>() * spans_along_axes(effect_space(content_transform, stamped_transform).matrix2))
			.sum()
	}

	/// How far a unit of each effect's lengths spans along each axis of the space `content_transform` places the content in, in order.
	pub fn length_spans(&self, content_transform: DAffine2) -> Vec<DVec2> {
		(self.runs().into_iter())
			.flat_map(|(stamped_transform, rows)| std::iter::repeat_n(spans_along_axes(effect_space(content_transform, stamped_transform).matrix2), rows.len()))
			.collect()
	}

	/// How far past the content the effects reading around each pixel (see [`EffectOperation::reads_pixels_around`]) together read, along the axis of the space `content_transform` places the content in that they read furthest along.
	pub fn read_reach(&self, content_transform: DAffine2) -> f64 {
		let reach = |operation: &EffectOperation| if operation.reads_pixels_around() { operation.working_reach() } else { 0. };
		self.reach_along_axes_by(content_transform, reach).max_element()
	}

	pub fn len(&self) -> usize {
		self.0.len()
	}

	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}
}

/// The most that a length in one space spans along each axis of another, given the linear map between them.
pub fn spans_along_axes(linear_map: DMat2) -> DVec2 {
	DVec2::new(linear_map.row(0).length(), linear_map.row(1).length())
}

/// Whether two linear maps agree to within rounding, as two transforms meant to be the same do after a turn and its undoing.
fn same_linear_part(first: DMat2, second: DMat2) -> bool {
	let scale = first.x_axis.abs().max_element().max(first.y_axis.abs().max_element());
	first.abs_diff_eq(second, 1e-9 * scale)
}

/// Whether a transform flattens what it places onto a line or a point, so nothing can be measured within it.
pub(crate) fn collapses(transform: &DAffine2) -> bool {
	!transform.matrix2.determinant().is_normal()
}

/// For PSD interop, an outer glow filled with a gradient or roughened by noise fades out once its strength before range and contour falls below this.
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
	/// A contour gradient, with its position following the distance across the outline's width rather than its placement.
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
			// An outline has no grain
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

/// Appends an effect to the item's list, after those already applied to it, recording the item's transform at that point.
/// Like a stroke's transform, it sets the space the effect's lengths and angles are measured in, so transforms applied later carry and scale the effect.
pub fn stamp_effect<T>(item: &mut Item<T>, effect: Effect) {
	stamp_effect_on(item.attributes_mut(), effect);
}

/// Like [`stamp_effect`], given the item's attributes.
pub fn stamp_effect_on(attributes: &mut ItemAttributeValues, effect: Effect) {
	let transform = stamped_transform(attributes.get::<DAffine2>(ATTR_TRANSFORM).copied().unwrap_or_default());
	let effects = attributes.get_or_insert_default_mut::<Effects>(ATTR_EFFECTS);

	// A channel shuffle right after another merges into it, since the two make one shuffle
	if let Some(shuffle) = channel_shuffle(&effect)
		&& let Some(last) = effects.len().checked_sub(1).and_then(|index| effects.0.element_mut(index))
		&& let Some(earlier) = channel_shuffle(last)
	{
		*last = Effect::new(&EffectOperation::Adjustment(Adjustment::ShuffleChannels(earlier.then(shuffle))));
		return;
	}

	effects.0.push(Item::new_from_element(effect).with_attribute(ATTR_TRANSFORM, transform));
}

/// The channel shuffle the effect carries out, if it's one.
fn channel_shuffle(effect: &Effect) -> Option<ChannelShuffle> {
	if effect.kind() != EffectKind::ShuffleChannels {
		return None;
	}
	match effect.operation() {
		EffectOperation::Adjustment(Adjustment::ShuffleChannels(shuffle)) => Some(shuffle),
		_ => None,
	}
}

/// Gives `edit` the attributes of the item a graphic's effects go on.
/// That's the one item the graphic holds, which keeps the handling of its own kind (an image's adjustments reach even its fully transparent pixels) and stays an image for 'Flatten Raster' to take out,
/// unless the graphic's own effects or fill, which act before effects appended to the graphic, would then act after them.
pub fn with_effects_holder<R>(graphic: &mut Item<Graphic>, edit: impl FnOnce(&mut ItemAttributeValues) -> R) -> R {
	let envelope_has_effects = graphic.attribute::<Effects>(ATTR_EFFECTS).is_some_and(|effects| !effects.is_empty());
	let envelope_acts_first = envelope_has_effects || graphic.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) != 1.;

	if !envelope_acts_first && let Some(attributes) = lone_item_attributes(graphic.element_mut()) {
		return edit(attributes);
	}
	edit(graphic.attributes_mut())
}

/// The attributes of the one item a graphic holds, or `None` if it holds a list.
fn lone_item_attributes(graphic: &mut Graphic) -> Option<&mut ItemAttributeValues> {
	Some(match graphic {
		Graphic::Graphic(item) => item.attributes_mut(),
		Graphic::Vector(item) => item.attributes_mut(),
		Graphic::Image(item) => item.attributes_mut(),
		Graphic::Brushwork(item) => item.attributes_mut(),
		Graphic::Color(item) => item.attributes_mut(),
		Graphic::Gradient(item) => item.attributes_mut(),
		Graphic::Generator(item) => item.attributes_mut(),
		Graphic::Text(item) => item.attributes_mut(),
		_ => return None,
	})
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

/// The part of a content transform a coverage or effect records, its linear part, since the content's position cancels out wherever it's used.
pub fn stamped_transform(content_transform: DAffine2) -> DAffine2 {
	DAffine2::from_mat2(content_transform.matrix2)
}

/// The space effects stamped at `stamped_transform` are carried out in, placed by the content's current `content_transform`.
/// Its origin is the content's, and its lengths are as viewed when stamped, carried and scaled by any transform applied since.
pub fn effect_space(content_transform: DAffine2, stamped_transform: DAffine2) -> DAffine2 {
	let stamped_linear = stamped_transform.matrix2;

	// Content left as it was stamped measures exactly as viewed, which the product with the inverse only approximates
	let since_stamped = if content_transform.matrix2 == stamped_linear || !stamped_linear.determinant().is_normal() {
		DMat2::IDENTITY
	} else {
		content_transform.matrix2 * stamped_linear.inverse()
	};
	DAffine2::from_mat2_translation(since_stamped, content_transform.translation)
}

/// The transform a coverage or effect was stamped at, moved onto content whose `baked` transform went into its geometry, so it keeps measuring in the same space.
pub fn rebased_stamped_transform(stamped_transform: DAffine2, baked: DAffine2) -> DAffine2 {
	match baked.matrix2.determinant().is_normal() {
		true => DAffine2::from_mat2(stamped_transform.matrix2 * baked.matrix2.inverse()),
		false => stamped_transform,
	}
}

/// An effect's parameters decoded from its row, the form that renderers carry it out from. Lengths are in its [`effect_space`].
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
		/// How the shadow mixes with what lies beneath the content.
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
		/// How the shadow mixes with the content and what shows through it.
		blend_mode: BlendMode,
		angle: f64,
		distance: f64,
		/// The percentage of the size that hardens into a grow inward from the edges rather than softening.
		choke: f64,
		size: f64,
		contour: TransferCurve,
	},
	OuterGlow {
		/// A solid color with the glow's opacity, or a gradient running from the content's edge outward.
		color: Graphic,
		/// How the glow mixes with what lies beneath the content.
		blend_mode: BlendMode,
		technique: GlowTechnique,
		spread: f64,
		size: f64,
		/// The percentage of the glow's strength it reaches full opacity at.
		range: f64,
		contour: TransferCurve,
		/// The percentage of full opacity a random grain fixed to the content adds to or takes from the glow's opacity.
		noise: f64,
		/// The percentage of a gradient's length the same grain moves each pixel's color along it, leaving its opacity as it is.
		jitter: f64,
		/// The random variation of the grain. The same seed always gives the same grain.
		seed: i64,
	},
	InnerGlow {
		/// A solid color with the glow's opacity, or a gradient running from the content's edge inward (or from its center outward).
		color: Graphic,
		/// How the glow mixes with the content and what shows through it.
		blend_mode: BlendMode,
		technique: GlowTechnique,
		source: GlowSource,
		/// The percentage of the size that hardens into a grow inward from the edges rather than softening.
		choke: f64,
		size: f64,
		range: f64,
		contour: TransferCurve,
		/// The percentage of full opacity a random grain fixed to the content adds to or takes from the glow's opacity.
		noise: f64,
		/// The percentage of a gradient's length the same grain moves each pixel's color along it, leaving its opacity as it is.
		jitter: f64,
		/// The random variation of the grain. The same seed always gives the same grain.
		seed: i64,
	},
	Satin {
		color: Color,
		/// How the shading mixes with the content and what shows through it.
		blend_mode: BlendMode,
		/// The direction each of the two casts of the silhouette is moved along, one each way, in degrees counterclockwise from the right.
		angle: f64,
		distance: f64,
		size: f64,
		invert: bool,
		contour: TransferCurve,
	},
	Outline {
		/// A solid color with the outline's opacity, a gradient, or any graphic, placed in the space the content's item is.
		paint: Graphic,
		/// How the outline mixes with what lies beneath it, or with the content for the part inside its edge.
		blend_mode: BlendMode,
		weight: f64,
		align: StrokeAlign,
		/// Whether a gradient paint runs across the outline's width rather than by its own placement.
		contour_gradient: bool,
	},
	BevelAndEmboss {
		style: BevelStyle,
		technique: BevelTechnique,
		/// The percentage that scales how steep the slopes are.
		depth: f64,
		direction: BevelDirection,
		/// How wide the slopes are.
		/// For PSD interop, an importer maps a Smooth inner bevel's Size 0 (a one-pixel step at any depth) to Size 0.5 at Depth 200%.
		size: f64,
		/// How much the highlights and shadows are blurred.
		soften: f64,
		/// The direction the light comes from, in degrees counterclockwise from the right.
		angle: f64,
		/// How high the light is above the surface, in degrees from flat to straight overhead.
		altitude: f64,
		/// With the highlight's opacity.
		highlight_color: Color,
		/// How the highlight mixes with the colors beneath it.
		highlight_blend_mode: BlendMode,
		/// With the shadow's opacity.
		shadow_color: Color,
		/// How the shadow mixes with the colors beneath it.
		shadow_blend_mode: BlendMode,
		/// A graphic with lightness that sinks the surface, or none.
		texture: Graphic,
		/// The percentage of the slopes' width that the texture's lightest parts sink by, raising them when negative.
		texture_depth: f64,
		/// The percentage of the slopes the slope contour spans.
		slope_range: f64,
		/// Whether the gloss contour is sampled across each pixel, smoothing its steep parts.
		gloss_antialiased: bool,
		/// Whether the slope contour is sampled across each pixel, smoothing its steep parts.
		slope_antialiased: bool,
		/// Reshapes how lit the slopes are, from facing away from the light to facing it.
		gloss_contour: TransferCurve,
		/// Reshapes the slopes' profile.
		slope_contour: TransferCurve,
	},
	/// Paints over the content with a paint other than a solid color, since a solid one decodes into the color overlay adjustment instead.
	PaintOverlay {
		/// Placed in the space the content's item is.
		paint: Graphic,
		blend_mode: BlendMode,
		/// Percent.
		opacity: f64,
	},
	/// Multiplies the content by how much the mask graphic shows it, after what lies beneath the content joins it.
	Mask {
		/// Lies in the content's own space, so it moves with the content.
		mask: Graphic,
		mode: MaskMode,
		/// The percentage of how much the mask hides that it keeps.
		density: f64,
		/// How much the mask is softened, which [`mask_feather_sigma`] makes a Gaussian's standard deviation.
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
	/// Carried out on the content's own grid of pixels (see [`Self::works_on_content_grid`]), then resampled to the view.
	Median {
		/// How many pixels the square neighborhood reaches out from its center, of which the whole pixels count.
		radius: f64,
	},
	/// Carried out on the content's own grid of pixels (see [`Self::works_on_content_grid`]), then resampled to the view.
	Kuwahara {
		/// How many pixels the neighborhood reaches out from its center where it's round.
		radius: f64,
		/// Percent, from averaging the whole neighborhood to picking its most even part.
		sharpness: f64,
		/// Percent, from round neighborhoods to ones along edges up to twice as long and half as wide.
		stretch: f64,
		gamma: bool,
	},
	Sharpen {
		/// Percent.
		amount: f64,
		/// The standard deviation of the Gaussian blur the content is compared against, which Edges Only ignores.
		radius: f64,
		/// On a scale of 0 to 255.
		threshold: f64,
		/// Whether the content is compared against its four nearest neighbors only along edges, by how steep the content's Sobel gradient is, rather than against the blur.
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
	/// Each map is placed in the space the content's item is, and is transparent past its edges, which moves nothing.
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
	/// Blurs the backdrop beneath the content within the content's silhouette, beneath the content and its effects.
	BackgroundBlur {
		/// The standard deviation of the Gaussian, or the half width of the box.
		radius: f64,
		/// Whether to average a box of pixels rather than weighting them by a Gaussian.
		box_blur: bool,
		/// Whether to blend the colors with their gamma encoding rather than in linear light.
		gamma: bool,
	},
	/// Fades the content by how its own colors fall within ranges, as its fill does, and everything it draws by how the colors beneath fall within others, as its opacity does.
	BlendIf(Box<BlendIfRanges>),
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
			Self::Median { .. } => EffectKind::Median,
			Self::Kuwahara { .. } => EffectKind::Kuwahara,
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
			Self::BackgroundBlur { .. } => EffectKind::BackgroundBlur,
			Self::BlendIf(_) => EffectKind::BlendIf,
			Self::Adjustment(adjustment) => adjustment.kind(),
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

	/// Whether this operation leaves the content as it is, like a blur of no radius or a shadow of no opacity.
	pub fn changes_nothing(&self) -> bool {
		match self {
			Self::Blur { radius, .. } | Self::BackgroundBlur { radius, .. } => *radius <= 0.,
			Self::DropShadow { color, .. } | Self::InnerShadow { color, .. } | Self::Satin { color, .. } => color.a() <= 0.,
			Self::OuterGlow { color, noise, .. } | Self::InnerGlow { color, noise, .. } => GlowFill::of(color).is_none_or(|fill| fill.is_invisible(*noise)),
			Self::Outline { paint, weight, contour_gradient, .. } => *weight <= 0. || OutlineFill::of(paint, *contour_gradient).is_none_or(|fill| fill.is_invisible()),
			// A gloss contour shades even flat ground, so a bevel without slopes still draws it
			Self::BevelAndEmboss {
				highlight_color,
				shadow_color,
				size,
				gloss_contour,
				..
			} => (highlight_color.a() <= 0. && shadow_color.a() <= 0.) || (*size <= 0. && gloss_contour.is_identity()),
			Self::PaintOverlay { opacity, .. } => *opacity <= 0.,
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
			Self::Adjustment(Adjustment::ColorOverlay { color, opacity, .. }) => color.a() <= 0. || *opacity <= 0.,
			Self::Adjustment(Adjustment::MakeOpaque { strength }) => *strength <= 0.,
			Self::Mask { density, .. } => *density <= 0.,
			Self::Feather { distance } => *distance <= 0.,
			Self::ConvolutionKernel { .. } => self.convolution().is_none(),
			Self::Emboss { .. } | Self::FindEdges | Self::HighPass { .. } | Self::Dissolve { .. } | Self::Adjustment(_) => false,
			Self::Speckle { amount, .. } => *amount <= 0.,
			// The four neighbors lie a fixed distance away, so only the blur needs a radius
			Self::Sharpen { amount, radius, edges_only, .. } => *amount <= 0. || (!*edges_only && *radius <= 0.),
			Self::MinimumMaximum { radius, .. } => *radius <= 0.,
			// A neighborhood fades to nothing at its edge, so one reaching a pixel at most reads the pixel alone
			Self::Kuwahara { radius, stretch, .. } => kuwahara_neighborhood_reach(*radius, *stretch) <= 1.,
			// Only whole pixels count, so one of less than a pixel reads the pixel alone
			Self::Median { radius } => *radius < 1.,
			Self::BlendIf(ranges) => ranges.content.show_everything() && ranges.underlying.show_everything(),
		}
	}

	/// Whether this is a blur varying its radius by a radius mask that draws something, rather than blurring the whole content evenly.
	pub fn varies_blur_radius(&self) -> bool {
		matches!(self, Self::Blur { radius_mask, .. } if !radius_mask.draws_nothing())
	}

	/// Whether this operation paints nothing past the content, whatever it reads there, like an inner shadow finding the edges it casts from.
	pub fn paints_only_within_content(&self) -> bool {
		match self {
			Self::InnerShadow { .. } | Self::InnerGlow { .. } | Self::Satin { .. } | Self::Mask { .. } | Self::Feather { .. } | Self::BackgroundBlur { .. } => true,
			Self::Outline { align, .. } => *align == StrokeAlign::Inside,
			Self::BevelAndEmboss { style, .. } => *style == BevelStyle::InnerBevel,
			_ => false,
		}
	}

	/// Whether this operation reads the pixels around each one of the image the effects before it leave, like a blur or a warp, rather than casting from the content's shape or changing each pixel alone.
	pub fn reads_pixels_around(&self) -> bool {
		match self {
			Self::Blur { .. } | Self::MotionBlur { .. } | Self::RadialBlur { .. } | Self::Pixelate { .. } | Self::ColorHalftone { .. } => true,
			Self::Twirl { .. } | Self::Pinch { .. } | Self::Spherize { .. } | Self::PolarCoordinates { .. } | Self::Warp { .. } | Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } => {
				true
			}
			Self::ConvolutionKernel { .. }
			| Self::Emboss { .. }
			| Self::FindEdges
			| Self::MinimumMaximum { .. }
			| Self::Median { .. }
			| Self::Kuwahara { .. }
			| Self::Sharpen { .. }
			| Self::HighPass { .. } => true,
			// Cast from the content's shape, reading a mask's or the backdrop's own image or a feather's map, or changing each pixel alone
			Self::DropShadow { .. }
			| Self::InnerShadow { .. }
			| Self::OuterGlow { .. }
			| Self::InnerGlow { .. }
			| Self::Satin { .. }
			| Self::Outline { .. }
			| Self::BevelAndEmboss { .. }
			| Self::Feather { .. } => false,
			Self::PaintOverlay { .. } | Self::Mask { .. } | Self::BackgroundBlur { .. } | Self::Speckle { .. } | Self::Dissolve { .. } | Self::BlendIf(_) | Self::Adjustment(_) => false,
		}
	}

	/// Whether this operation is carried out on the content's own grid of pixels, one to each unit of its effect space, and the result resampled to the view, since it doesn't commute with resampling.
	/// So it looks the same at every zoom, and on an image at its own size when stamped, it reads the image's pixels.
	pub fn works_on_content_grid(&self) -> bool {
		matches!(self, Self::Median { .. } | Self::Kuwahara { .. }) && !self.changes_nothing()
	}

	/// How far past the content this operation paints, which is nowhere for an operation that changes nothing, a mask, a feather, or a filter that keeps or shrinks the content's coverage.
	pub fn painted_reach(&self) -> f64 {
		let keeps_coverage = matches!(
			self,
			Self::Mask { .. }
				| Self::Feather { .. }
				| Self::ConvolutionKernel { apply_to_alpha: false, .. }
				| Self::Emboss { .. }
				| Self::FindEdges
				| Self::MinimumMaximum {
					mode: MinimumMaximumMode::Maximum,
					..
				}
				// Its coverage is the window's middle one, which past the content's bounds comes from a window at least half beyond them
				| Self::Median { .. }
				// It leaves what's outside the content's frame as it is
				| Self::Kuwahara { .. }
				| Self::Sharpen { .. }
				| Self::HighPass { .. }
		);
		if self.changes_nothing() || keeps_coverage { 0. } else { self.reach() }
	}

	/// How far past the content this operation paints or reads from, which the region it's worked out over covers, and nowhere for an operation that changes nothing.
	pub fn working_reach(&self) -> f64 {
		if self.changes_nothing() { 0. } else { self.reach() }
	}

	/// How far past the content a render must reach for this operation to come out right: as far as it paints, or for one reading around each pixel, as far as it reads.
	pub fn required_reach(&self) -> f64 {
		if self.reads_pixels_around() { self.working_reach() } else { self.painted_reach() }
	}

	/// How far past the content this operation can paint, or reads from, in its effect space.
	pub fn reach(&self) -> f64 {
		match self {
			// A box reaches its half width, and the pixel past it for a fractional one, while a Gaussian fades out over three standard deviations
			Self::Blur { radius, box_blur: true, .. } | Self::BackgroundBlur { radius, box_blur: true, .. } => radius.max(0.) + 1.,
			// A background blur reads as far past the content as its Gaussian reaches
			Self::Blur { radius, .. } | Self::BackgroundBlur { radius, .. } => 3. * radius.max(0.),
			// An inner shadow paints within the content but reads this far out to find the edges it casts from.
			// Shadows and glows end within their size, past which a precise glow fades over one more unit.
			Self::DropShadow { distance, size, .. } | Self::InnerShadow { distance, size, .. } => distance.abs() + size.max(0.) + 1.,
			Self::OuterGlow { size, .. } => size.max(0.) + 1.,
			Self::InnerGlow { size, .. } => size.max(0.) + 1.,
			Self::Satin { distance, size, .. } => distance.abs() + size.max(0.) + 1.,
			Self::Outline { weight, .. } => weight.max(0.) + 1.,
			Self::BevelAndEmboss { size, soften, .. } => size.max(0.) + soften.max(0.) + 2.,
			// A mask paints nothing past the content, but its feather reads the mask this far past it
			Self::Mask { feather, .. } => 3. * mask_feather_sigma(*feather),
			// A feather paints nothing past the content, but finds edges up to this far past it, which a render cut short there would miss
			Self::Feather { distance } => distance.max(0.) + 1.,
			Self::ConvolutionKernel { .. } | Self::Emboss { .. } => self.convolution().map_or(0., |convolution| convolution.read_reach()),
			// The Sobel taps' diagonal, then a faint pixel's nearest visible color within the square of a pixel around that, plus two pixels for rounding and copies between pixels
			Self::Sharpen { edges_only: true, .. } => 2. * std::f64::consts::SQRT_2 + 2.,
			Self::Sharpen { radius, .. } | Self::HighPass { radius } => 3. * radius.max(0.) + 1.,
			// The Sobel taps' diagonal, which a rotation can turn along an axis, plus two pixels for rounding and copies between pixels
			Self::FindEdges => std::f64::consts::SQRT_2 + 2.,
			Self::MinimumMaximum { radius, .. } => radius.max(0.).ceil() + 1.,
			Self::Median { radius } => radius.max(0.).floor() + 1.,
			// Its longest neighborhood, or the gradients of the pixels averaged into its direction, plus a pixel for rounding, each pixel as large as its grid coarsens to
			Self::Kuwahara { radius, stretch, .. } => {
				let pixel = (radius / MAX_KUWAHARA_GRID_RADIUS).max(1.);
				kuwahara_neighborhood_reach(*radius, *stretch).max(3. * kuwahara_direction_sigma(*radius) + pixel * std::f64::consts::SQRT_2) + pixel
			}
			// The line reaches half its length each way, past which its box leans half a pixel and its shears interpolate two pixels
			Self::MotionBlur { distance, .. } => distance.abs() / 2. + 3.,
			// They reach as far as `Effects::reach_around` measures from where the content lies
			Self::RadialBlur { .. } | Self::Twirl { .. } | Self::Pinch { .. } | Self::Spherize { .. } | Self::PolarCoordinates { .. } | Self::Warp { .. } => 0.,
			// Interpolating reads a pixel past the farthest a displacement moves the content, unless it keeps the result within the frame
			Self::Ripple { edge_mode, .. } | Self::Wave { edge_mode, .. } | Self::Displace { edge_mode, .. } if confines_to_frame(*edge_mode) => 0.,
			Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } => self.displacement_reach() + 1.,
			// Within the frame they paint the content's own cells or dots, reading a cell's or a dot's area around each point there, which `Effects::source_region` finds
			Self::Pixelate { .. } | Self::ColorHalftone { .. } => 0.,
			Self::PaintOverlay { .. } | Self::Speckle { .. } | Self::Dissolve { .. } | Self::BlendIf(_) | Self::Adjustment(_) => 0.,
		}
	}

	/// How far past the content this operation paints as [`Self::painted_reach`] measures it, in the effect space, given how far the effects before it have `painted` past the content's frame.
	/// What they painted there is carried along by a displacement kept within the frame, which moves it outside the frame, spread across Pixelate's cells holding it, and softened by a Kuwahara.
	pub fn reach_past(&self, painted: f64) -> f64 {
		match self {
			Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } if painted > 0. => self.displacement_reach() + 1.,
			// The cell holding it spreads it a cell along each of the frame's sides, which add up to at most two cells however a skew angles them
			Self::Pixelate { cell_size, .. } if painted > 0. => 2. * cell_size.max(0.),
			Self::Kuwahara { .. } if painted > 0. => self.reach(),
			_ => self.painted_reach(),
		}
	}

	/// The graphics this operation paints with that renderers draw over the content's pixels on their own, in order: a paint overlay's paint, an outline's drawn paint, a bevel's texture, a mask's graphic, a blur's radius mask, or a displacement's maps.
	/// Only a displacement draws more than one, and an operation that changes nothing draws none, since renderers skip it.
	pub fn drawn_paints(&self) -> impl Iterator<Item = &Graphic> {
		let paints = match self {
			_ if self.changes_nothing() => [None, None],
			Self::PaintOverlay { paint, .. } => [Some(paint), None],
			Self::Outline { paint, contour_gradient, .. } => match OutlineFill::of(paint, *contour_gradient) {
				Some(OutlineFill::Drawn(paint)) => [Some(paint), None],
				_ => [None, None],
			},
			Self::BevelAndEmboss { texture, .. } => [(!matches!(texture, Graphic::None(_) | Graphic::NoneList(_))).then_some(texture), None],
			Self::Mask { mask, .. } => [Some(mask), None],
			Self::Blur { radius_mask, .. } => [self.varies_blur_radius().then_some(radius_mask), None],
			Self::Displace { .. } => self.displacement_maps().map(|map| map.map(|(map, _)| map)),
			_ => [None, None],
		};
		paints.into_iter().flatten()
	}

	/// Whether the graphics this operation draws with are placed in the content's own space, so they move with the content, rather than in the space the content's item is placed in.
	/// A paint lies there as given, like a fill's, while a mask's graphic or a displacement map is expressed relative to the content's placement at the time with [`linked_to_content`].
	pub fn drawn_paint_follows_content(&self) -> bool {
		matches!(
			self,
			Self::Mask { .. } | Self::Blur { .. } | Self::PaintOverlay { .. } | Self::Outline { .. } | Self::BevelAndEmboss { .. } | Self::Displace { .. }
		)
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
			Self::Blur { radius, .. } | Self::BackgroundBlur { radius, .. } => finite(radius),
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
				slope_range,
				texture_depth,
				..
			} => [depth, size, soften, angle, altitude, slope_range, texture_depth].into_iter().for_each(finite),
			Self::Mask { density, feather, .. } => [density, feather].into_iter().for_each(finite),
			Self::Feather { distance } => finite(distance),
			Self::Emboss { angle, height, amount } => [angle, height, amount].into_iter().for_each(finite),
			Self::MinimumMaximum { radius, .. } | Self::Median { radius } | Self::HighPass { radius } => finite(radius),
			Self::Kuwahara { radius, sharpness, stretch, .. } => [radius, sharpness, stretch].into_iter().for_each(finite),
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
			Self::PaintOverlay { .. } | Self::ConvolutionKernel { .. } | Self::FindEdges | Self::BlendIf(_) | Self::Adjustment(_) => {}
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
			EffectKind::PaintOverlay => Self::PaintOverlay {
				paint: Graphic::default(),
				blend_mode: BlendMode::default(),
				opacity: 0.,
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
			EffectKind::Median => Self::Median { radius: 0. },
			EffectKind::Kuwahara => Self::Kuwahara {
				radius: 0.,
				sharpness: 0.,
				stretch: 0.,
				gamma: false,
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
			EffectKind::Pixelate => Self::Pixelate { cell_size: 0., offset: DVec2::ZERO },
			EffectKind::ColorHalftone => Self::ColorHalftone {
				radius: 0.,
				red_angle: 0.,
				green_angle: 0.,
				blue_angle: 0.,
				offset: DVec2::ZERO,
				phase: 0.,
			},
			EffectKind::BackgroundBlur => Self::BackgroundBlur {
				radius: 0.,
				box_blur: false,
				gamma: false,
			},
			EffectKind::BlendIf => Self::BlendIf(Box::default()),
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
			EffectKind::ShuffleChannels => Self::Adjustment(Adjustment::ShuffleChannels(ChannelShuffle::IDENTITY)),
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
			Self::BackgroundBlur { radius, box_blur, gamma } => {
				visitor.parameter("radius", radius, 10.);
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
			Self::Median { radius } => visitor.parameter("radius", radius, 0.),
			Self::Kuwahara { radius, sharpness, stretch, gamma } => {
				visitor.parameter("radius", radius, 6.);
				visitor.parameter("sharpness", sharpness, 50.);
				visitor.parameter("stretch", stretch, 100.);
				visitor.parameter("gamma", gamma, false);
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
			Self::BlendIf(ranges) => ranges.visit_parameters(visitor),
			Self::Adjustment(adjustment) => adjustment.visit_parameters(visitor),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::{Gradient, GradientStop};

	#[test]
	fn box_blurs_reach_their_half_width_and_a_pixel_while_gaussians_reach_three_radii() {
		let blur = |box_blur| EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: 6.,
			box_blur,
			gamma: false,
		};
		let background_blur = |box_blur| EffectOperation::BackgroundBlur { radius: 6., box_blur, gamma: false };

		// Whether it blurs the content or what lies beneath it, a blur reaches as far as its kernel reads
		for (box_blur, reach) in [(true, 7.), (false, 18.)] {
			assert_eq!(blur(box_blur).reach(), reach, "box: {box_blur}");
			assert_eq!(background_blur(box_blur).reach(), reach, "box: {box_blur}");
		}
	}

	#[test]
	fn rows_round_trip_their_operations_eliding_defaults() {
		let operations = [
			EffectOperation::Blur {
				radius_mask: Graphic::default(),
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
				blend_mode: BlendMode::Lighten,
				technique: GlowTechnique::Precise,
				spread: 10.,
				size: 8.,
				range: 75.,
				contour: TransferCurve::default(),
				noise: 25.,
				jitter: 0.,
				seed: 7,
			},
			EffectOperation::InnerGlow {
				color: Graphic::from(Color::GREEN),
				blend_mode: BlendMode::Screen,
				technique: GlowTechnique::Precise,
				source: GlowSource::Center,
				choke: 20.,
				size: 3.,
				range: 50.,
				contour: TransferCurve::default(),
				noise: 0.,
				jitter: 60.,
				seed: 0,
			},
			EffectOperation::Satin {
				color: Color::BLACK,
				blend_mode: BlendMode::ColorBurn,
				angle: 45.,
				distance: 6.,
				size: 2.,
				invert: false,
				contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::ONE]),
			},
			EffectOperation::Outline {
				paint: Graphic::from(Color::RED),
				blend_mode: BlendMode::Difference,
				weight: 7.,
				align: StrokeAlign::Center,
				contour_gradient: false,
			},
			EffectOperation::Outline {
				paint: Graphic::from(Gradient::new([0., 1.].map(|position| GradientStop {
					position,
					midpoint: 0.5,
					color: Color::from_rgbaf32_unchecked(1., position as f32, 0., 1.),
				}))),
				blend_mode: BlendMode::Multiply,
				weight: 4.,
				align: StrokeAlign::Inside,
				contour_gradient: true,
			},
			EffectOperation::BevelAndEmboss {
				style: BevelStyle::PillowEmboss,
				technique: BevelTechnique::ChiselHard,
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
				gloss_contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::X]),
				gloss_antialiased: true,
				slope_contour: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 0.25), DVec2::ONE]),
				slope_antialiased: true,
				slope_range: 50.,
				texture: Graphic::from(Gradient::default()),
				texture_depth: -250.,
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
			EffectOperation::Mask {
				mask: Graphic::from(Color::WHITE),
				mode: MaskMode::Alpha,
				density: 40.,
				feather: 3.5,
				invert: true,
			},
			EffectOperation::Feather { distance: 4.5 },
			EffectOperation::Blur {
				radius_mask: Graphic::from(Color::WHITE),
				radius: 7.5,
				box_blur: true,
				gamma: true,
			},
			EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color: Color::GREEN,
				blend_mode: BlendMode::Screen,
				opacity: 100.,
			}),
			EffectOperation::convolution_kernel("-1 0 1\n-2 0 2\n-1 0 1", Some(4.), 128., false),
			EffectOperation::convolution_kernel("0 -1 0\n-1 8 -1\n0 -1 0", None, 0., true),
			EffectOperation::Emboss {
				angle: -30.,
				height: 4.5,
				amount: 250.,
			},
			EffectOperation::FindEdges,
			EffectOperation::MinimumMaximum {
				radius: 2.5,
				mode: MinimumMaximumMode::Minimum,
			},
			EffectOperation::MinimumMaximum {
				radius: 7.,
				mode: MinimumMaximumMode::Maximum,
			},
			EffectOperation::Median { radius: 3.5 },
			EffectOperation::Kuwahara {
				radius: 3.5,
				sharpness: 80.,
				stretch: 25.,
				gamma: true,
			},
			EffectOperation::Adjustment(Adjustment::Solarize),
			EffectOperation::Sharpen {
				amount: 180.,
				radius: 2.5,
				threshold: 4.,
				edges_only: false,
			},
			EffectOperation::HighPass { radius: 3.5 },
			EffectOperation::Sharpen {
				amount: 100.,
				radius: 1.,
				threshold: 0.,
				edges_only: true,
			},
			EffectOperation::Speckle {
				amount: 40.,
				distribution: NoiseDistribution::Gaussian,
				monochromatic: true,
				seed: 7,
			},
			EffectOperation::Dissolve { opacity: 25., seed: 3 },
			EffectOperation::MotionBlur {
				angle: -30.,
				distance: 25.5,
				gamma: true,
			},
			EffectOperation::RadialBlur {
				method: RadialBlurMethod::Zoom,
				amount: 40.,
				transform: DAffine2::from_translation(DVec2::new(10., -25.)),
				gamma: false,
			},
			EffectOperation::default_for(EffectKind::RadialBlur),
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
			EffectOperation::BlendIf(Box::new({
				let mut ranges = BlendIfRanges::default();
				ranges.content.gray.range_start = 25.;
				ranges.underlying.red.falloff_end = 80.;
				ranges
			})),
		];

		for operation in &operations {
			assert_eq!(Effect::new(operation).operation(), *operation);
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

		// Blend If's ranges ride attributes named like its node's inputs
		let blend_if = operations.iter().find(|operation| operation.kind() == EffectKind::BlendIf).unwrap();
		let row = Effect::new(blend_if);
		assert_eq!(row.0.attribute::<f64>("content_range_start"), Some(&25.));
		assert_eq!(row.0.attribute::<f64>("red_underlying_falloff_end"), Some(&80.));
		assert_eq!(row.0.attributes().iter_any().count(), 2);
	}

	#[test]
	fn a_blur_row_without_a_radius_mask_decodes_as_an_even_blur() {
		let blur = |radius_mask: Graphic| EffectOperation::Blur {
			radius_mask,
			radius: 5.,
			box_blur: false,
			gamma: false,
		};

		// An empty radius mask is elided from the row, which reads back as empty
		let row = Effect::new(&blur(Graphic::default()));
		assert!(row.0.attribute::<Graphic>("radius_mask").is_none());
		assert_eq!(row.operation(), blur(Graphic::default()));

		// So the row decodes the same as one carrying an empty radius mask, or one that draws nothing, all blurring evenly with nothing drawn
		let mut carrying_empty = row.clone();
		carrying_empty.0.set_attribute("radius_mask", Graphic::default());
		let mut carrying_nothing = row.clone();
		carrying_nothing.0.set_attribute("radius_mask", Graphic::GraphicList(List::new()));
		for row in [row, carrying_empty, carrying_nothing] {
			let operation = row.operation();
			assert!(!operation.varies_blur_radius() && operation.drawn_paints().next().is_none(), "{operation:?}");
		}

		// A radius mask drawing something varies the blur and draws as its paint
		let masked = blur(Graphic::from(Color::WHITE));
		assert!(Effect::new(&masked).0.attribute::<Graphic>("radius_mask").is_some());
		assert!(masked.varies_blur_radius() && masked.drawn_paints().eq([&Graphic::from(Color::WHITE)]));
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
	fn lengths_that_arent_finite_decode_as_zero() {
		let row = Effect::new(&EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Multiply,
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

	#[test]
	fn precise_glows_fall_through_half_strength_at_the_grown_edge() {
		assert_eq!(precise_falloff(8., 8., 16.), 0.5);
		assert!((precise_falloff(1., 0., 16.) - 16. / 34.).abs() < 1e-12);
		assert_eq!(precise_falloff(17., 0., 16.), 0.);
		assert_eq!(precise_falloff(0., 16., 16.), 1.);
	}

	#[test]
	fn bevel_contours_continue_straight_past_their_ends() {
		// A contour of the whole range spans the slope each style lights, which lies above the edge for an inner bevel and below it for an outer one
		assert_eq!(slope_contour_input(0.5, BevelStyle::InnerBevel, 100.), 0.);
		assert_eq!(slope_contour_input(1., BevelStyle::InnerBevel, 100.), 1.);
		assert_eq!(slope_contour_input(0., BevelStyle::OuterBevel, 100.), 0.);
		assert_eq!(slope_contour_input(0.5, BevelStyle::OuterBevel, 100.), 1.);

		// Inner and outer bevels map the range down from the top and up from the foot, while an emboss maps its whole slope
		assert_eq!(slope_contour_input(0.75, BevelStyle::InnerBevel, 50.), 0.);
		assert_eq!(slope_contour_input(0.25, BevelStyle::OuterBevel, 50.), 1.);
		assert_eq!(slope_contour_input(0.3, BevelStyle::Emboss, 25.), 0.3);

		// Mapping the slope back out of a straight contour of the whole range leaves the height as it was, as the shader does with the same band
		for style in [BevelStyle::InnerBevel, BevelStyle::OuterBevel, BevelStyle::Emboss] {
			let (foot, top) = slope_band(style);
			for along in [0., 0.5, 1.] {
				let t = foot + along * (top - foot);
				let shaped = foot + slope_contour_input(t, style, 100.) * (top - foot);
				assert!((shaped - t).abs() < 1e-12, "{style:?} at a height of {t} became {shaped}");
			}
		}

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
	fn curved_slope_contours_shape_the_slope_they_span() {
		// A cone, rising to its peak halfway along and back down, as `bevel_surface_at` reads it from the contour's samples
		let cone = TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::X]).evaluator();
		let slopes = contour_end_slopes(&cone);
		let surface_at = |t: f64, style: BevelStyle, range: f64| {
			let (foot, top) = slope_band(style);
			foot + (top - foot) * extended_contour(&cone, slopes, slope_contour_input(t, style, range))
		};
		let close = |surface: f64, expected: f64| (surface - expected).abs() < 1e-6;

		// Across the slope each style lights, the cone lifts the middle to the top and brings both ends back to the foot
		assert!(close(surface_at(0.5, BevelStyle::InnerBevel, 100.), 0.5));
		assert!(close(surface_at(0.75, BevelStyle::InnerBevel, 100.), 1.));
		assert!(close(surface_at(1., BevelStyle::InnerBevel, 100.), 0.5));
		assert!(close(surface_at(0., BevelStyle::OuterBevel, 100.), 0.));
		assert!(close(surface_at(0.25, BevelStyle::OuterBevel, 100.), 0.5));
		assert!(close(surface_at(0.5, BevelStyle::OuterBevel, 100.), 0.));
		assert!(close(surface_at(0.5, BevelStyle::Emboss, 100.), 1.));

		// A contour of the whole range leaves the surface on the slope it shapes, rather than carrying it off the slope the style lights
		for style in [BevelStyle::InnerBevel, BevelStyle::OuterBevel, BevelStyle::Emboss] {
			let (foot, top) = slope_band(style);
			for step in 0..=20 {
				let t = foot + (top - foot) * f64::from(step) / 20.;
				let surface = surface_at(t, style, 100.);
				assert!(surface >= foot - 1e-6 && surface <= top + 1e-6, "{style:?} at a height of {t} left its slope at {surface}");
			}
		}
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
	fn only_effects_that_show_change_something() {
		assert!(Effects::from_operations([EffectOperation::default_for(EffectKind::Blur)]).change_nothing());
		assert!(!Effects::from_operations([EffectOperation::default_for(EffectKind::DropShadow)]).change_nothing());
	}

	#[test]
	fn effects_on_content_left_as_stamped_measure_exactly_as_viewed() {
		// An image's pixel scale times its inverse rounds away from the identity, which would otherwise set up an effect space of its own
		let content = DAffine2::from_scale_angle_translation(DVec2::new(4000., 3000.), 10_f64.to_radians(), DVec2::new(250., 100.));
		let space = effect_space(content, stamped_transform(content));
		assert_eq!(space.matrix2, DMat2::IDENTITY);
		assert_eq!(space.translation, content.translation);

		// A transform applied since stamping carries the space along
		let scaled = DAffine2::from_scale(DVec2::splat(0.5)) * content;
		let space = effect_space(scaled, stamped_transform(content));
		assert!(space.matrix2.abs_diff_eq(DMat2::from_diagonal(DVec2::splat(0.5)), 1e-12));
	}

	#[test]
	fn runs_join_effects_stamped_rounding_apart_and_those_changing_nothing() {
		let blur = |radius: f64| EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius,
			box_blur: false,
			gamma: false,
		};
		let mut item = Item::new_from_element(());
		let mut stamp_at = |transform: DAffine2, operation: EffectOperation| {
			item.set_attribute(ATTR_TRANSFORM, transform);
			stamp_effect(&mut item, Effect::new(&operation));
		};

		// A turn and its undoing land back where they started only to within rounding, and a blur of no radius changes nothing wherever it's stamped
		let turned_back = DAffine2::from_angle(30_f64.to_radians()) * DAffine2::from_angle(-30_f64.to_radians());
		stamp_at(DAffine2::IDENTITY, blur(2.));
		stamp_at(turned_back, blur(3.));
		stamp_at(DAffine2::from_scale(DVec2::splat(2.)), blur(0.));
		stamp_at(DAffine2::from_scale(DVec2::splat(2.)), blur(4.));

		let Some(effects) = item.attribute::<Effects>(ATTR_EFFECTS) else {
			panic!("stamping should add the effects attribute");
		};
		let runs: Vec<_> = effects.runs().into_iter().map(|(_, rows)| rows).collect();
		assert_eq!(runs, vec![0..3, 3..4]);
	}

	#[test]
	fn effects_painting_only_within_the_content_paint_nothing_past_it() {
		// An inner shadow reads past the content to find the edges it casts from, but paints only within it
		let (inner_shadow, drop_shadow) = (EffectOperation::default_for(EffectKind::InnerShadow), EffectOperation::default_for(EffectKind::DropShadow));
		let painted = |effects: Effects| effects.reach_around_by(DAffine2::IDENTITY, [DVec2::ZERO; 2], 0., |operation| !operation.paints_only_within_content());
		assert!(Effects::from_operations([inner_shadow.clone()]).reach() > 0.);
		assert_eq!(painted(Effects::from_operations([inner_shadow.clone()])), DVec2::ZERO);
		assert_eq!(painted(Effects::from_operations([inner_shadow, drop_shadow.clone()])), DVec2::splat(drop_shadow.reach()));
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
			Solarize,
			ShuffleChannels,
			PaintOverlay,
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
	fn paints_keep_the_effects_stamped_on_their_wire_envelope() {
		let invert = Effect::new(&EffectOperation::Adjustment(Adjustment::Invert));
		let desaturate = Effect::new(&EffectOperation::Adjustment(Adjustment::Desaturate { method: Default::default() }));
		let operations = |item_effects: Option<&Effects>| item_effects.map(|effects| effects.operations().collect::<Vec<_>>()).unwrap_or_default();

		// A color keeps its own effects first, then takes the envelope's
		let mut color = Item::new_from_element(Color::RED);
		stamp_effect(&mut color, desaturate.clone());
		let mut envelope = Item::new_from_element(Graphic::Color(color));
		stamp_effect(&mut envelope, invert.clone());
		let Graphic::Color(color) = paint_with_envelope_effects(envelope) else {
			panic!("the color paint should stay a color")
		};
		assert_eq!(operations(color.attribute::<Effects>(ATTR_EFFECTS)), [desaturate.operation(), invert.operation()]);

		// Each row of a list of colors takes them, and other paints nest as a group carrying them
		let mut envelope = Item::new_from_element(Graphic::ColorList(List::new_from_element(Color::RED)));
		stamp_effect(&mut envelope, invert.clone());
		let Graphic::ColorList(list) = paint_with_envelope_effects(envelope) else {
			panic!("the list of colors should stay a list of colors")
		};
		assert_eq!(operations(list.clone_item(0).as_ref().and_then(|row| row.attribute::<Effects>(ATTR_EFFECTS))), [invert.operation()]);
		let mut envelope = Item::new_from_element(Graphic::VectorList(List::new_from_element(crate::Vector::default())));
		stamp_effect(&mut envelope, invert.clone());
		let Graphic::Graphic(group) = paint_with_envelope_effects(envelope) else {
			panic!("the vector paint should nest as a group")
		};
		assert_eq!(operations(group.attribute::<Effects>(ATTR_EFFECTS)), [invert.operation()]);

		// Without effects, the paint is the element alone, and no paint stays none
		let envelope = Item::new_from_element(Graphic::Color(Item::new_from_element(Color::RED)));
		assert!(matches!(paint_with_envelope_effects(envelope), Graphic::Color(color) if color.attribute::<Effects>(ATTR_EFFECTS).is_none()));
		let mut envelope = Item::new_from_element(Graphic::default());
		stamp_effect(&mut envelope, invert);
		assert!(matches!(paint_with_envelope_effects(envelope), Graphic::None(_)));
	}

	#[test]
	fn a_mask_paints_nothing_past_the_content_but_its_feather_reads_past_it() {
		let mask = EffectOperation::Mask {
			mask: Graphic::Color(Item::new_from_element(Color::WHITE)),
			mode: MaskMode::default(),
			density: 100.,
			feather: 4.,
			invert: false,
		};
		assert_eq!(mask.painted_reach(), 0.);
		assert_eq!(mask.working_reach(), 3. * mask_feather_sigma(4.));

		let effects = Effects::from_operations([mask]);
		assert_eq!((effects.reach(), effects.working_reach()), (0., 3. * mask_feather_sigma(4.)));
		// Unlike a convolution, which a render must read past the view for, the feather leaves edges past the view to what fits
		assert_eq!(effects.required_reach(), 0.);
	}

	#[test]
	fn a_convolution_paints_nothing_past_the_content_but_reads_past_it() {
		let sharpen = EffectOperation::convolution_kernel("0 -1 0\n-1 5 -1\n0 -1 0", Some(1.), 0., false);
		assert_eq!(sharpen.painted_reach(), 0.);

		// Weighing the coverage too, a kernel can spread it past the content
		let spread = EffectOperation::convolution_kernel("1 1 1", None, 0., true);
		assert_eq!(spread.painted_reach(), spread.reach());

		// Its farthest copy a pixel away, a faint pixel's nearest visible color within the square around that, turned any way, and two pixels for rounding and copies between pixels
		let reach = 1. + std::f64::consts::SQRT_2 + 2.;
		assert_eq!((sharpen.working_reach(), sharpen.required_reach()), (reach, reach));

		// The stylize and sharpen filters keep or shrink the coverage too, while a Minimum grows it
		let keeping = [
			EffectOperation::Emboss {
				angle: 135.,
				height: 3.,
				amount: 100.,
			},
			EffectOperation::FindEdges,
			EffectOperation::MinimumMaximum {
				radius: 3.,
				mode: MinimumMaximumMode::Maximum,
			},
			EffectOperation::Median { radius: 3.5 },
			EffectOperation::Kuwahara {
				radius: 3.5,
				sharpness: 50.,
				stretch: 100.,
				gamma: false,
			},
			EffectOperation::Sharpen {
				amount: 100.,
				radius: 3.,
				threshold: 0.,
				edges_only: false,
			},
			EffectOperation::HighPass { radius: 3. },
			EffectOperation::Sharpen {
				amount: 100.,
				radius: 1.,
				threshold: 0.,
				edges_only: true,
			},
		];
		assert!(keeping.iter().all(|operation| operation.painted_reach() == 0. && operation.working_reach() > 0.));
		let minimum = EffectOperation::MinimumMaximum {
			radius: 3.,
			mode: MinimumMaximumMode::Minimum,
		};
		assert_eq!(minimum.painted_reach(), 4.);
		assert_eq!(Effects::from_operations([sharpen]).read_reach(DAffine2::IDENTITY), reach);
	}

	#[test]
	fn a_median_works_on_the_content_grid_coarsened_past_its_largest_radius() {
		let median = |radius| Effects::from_operations([EffectOperation::Median { radius }]);
		assert_eq!(median(0.5).content_grid_resolution(), None, "less than a whole pixel changes nothing");
		assert_eq!(median(5.9).content_grid_resolution(), Some(1.));
		assert_eq!(median(64.).content_grid_resolution(), Some(MAX_MEDIAN_GRID_RADIUS / 64.));
		assert_eq!(Effects::from_operations([EffectOperation::FindEdges]).content_grid_resolution(), None);
	}

	#[test]
	fn a_kuwahara_works_on_the_content_grid_coarsened_past_its_largest_radius() {
		let kuwahara = |radius, stretch| EffectOperation::Kuwahara {
			radius,
			sharpness: 50.,
			stretch,
			gamma: false,
		};
		let resolution = |radius| Effects::from_operations([kuwahara(radius, 100.)]).content_grid_resolution();
		assert_eq!(resolution(0.), None, "no radius changes nothing");
		assert_eq!(resolution(MAX_KUWAHARA_GRID_RADIUS), Some(1.));
		assert_eq!(resolution(40.), Some(MAX_KUWAHARA_GRID_RADIUS / 40.));

		// One reaching a pixel at most reads the pixel alone, and any farther reads its neighbors
		for (radius, stretch) in [(0., 100.), (1e-50, 100.), (0.5, 100.), (0.8, 25.), (1., 0.)] {
			assert!(kuwahara(radius, stretch).changes_nothing(), "a radius of {radius} stretched by {stretch}% changes nothing");
		}
		assert!(!kuwahara(0.6, 100.).changes_nothing() && !kuwahara(1.1, 0.).changes_nothing());

		// Twice as far along an edge fully stretched, plus a pixel for rounding, each as large as the grid's
		assert_eq!(kuwahara(10., 0.).working_reach(), 10. + std::f64::consts::SQRT_2 + 1.);
		assert_eq!(kuwahara(10., 100.).working_reach(), 21.);
		assert_eq!(kuwahara(160., 0.).working_reach(), 160. + 10. * std::f64::consts::SQRT_2 + 10.);
		assert_eq!(kuwahara(160., 100.).working_reach(), 330.);

		// It softens what earlier effects painted past the content's frame, but paints nothing past it on its own
		assert_eq!((kuwahara(10., 100.).reach_past(0.), kuwahara(10., 100.).reach_past(5.)), (0., 21.));
	}

	#[test]
	fn each_median_runs_alone_at_its_own_grid_resolution() {
		let median = |radius| EffectOperation::Median { radius };
		let nothing = median(0.);
		let effects = Effects::from_operations([nothing.clone(), median(1.), median(64.), nothing, EffectOperation::FindEdges, median(2.)]);

		// Effects changing nothing join a median's run, but nothing else does
		let runs: Vec<_> = effects.runs().into_iter().map(|(_, rows)| rows).collect();
		assert_eq!(runs, vec![0..2, 2..4, 4..5, 5..6]);
		let resolutions: Vec<_> = runs.into_iter().map(|rows| effects.run(rows).content_grid_resolution()).collect();
		assert_eq!(resolutions, [Some(1.), Some(MAX_MEDIAN_GRID_RADIUS / 64.), None, Some(1.)]);
	}

	#[test]
	fn baking_the_content_placement_into_its_geometry_keeps_its_mask_in_place() {
		fn nested_placement(graphic: &Graphic) -> DAffine2 {
			match graphic {
				Graphic::Graphic(item) => item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM) * nested_placement(item.element()),
				_ => DAffine2::IDENTITY,
			}
		}
		let masked_by = |mask: Graphic| {
			Effects::from_operations([EffectOperation::Mask {
				mask,
				mode: MaskMode::default(),
				density: 100.,
				feather: 0.,
				invert: false,
			}])
		};
		let mask_of = |effects: &Effects| match effects.operations().next() {
			Some(EffectOperation::Mask { mask, .. }) => mask,
			_ => panic!("the row should stay a mask"),
		};

		// A mask drawn at (5, 7) beside content placed by `placement`, which then goes into the content's geometry, leaving it unplaced
		let placement = DAffine2::from_scale_angle_translation(DVec2::splat(2.), 0.5, DVec2::new(200., 100.));
		let drawn_at = DAffine2::from_translation(DVec2::new(5., 7.));
		let mask = Graphic::Graphic(Box::new(Item::new_from_element(Graphic::default()).with_attribute(ATTR_TRANSFORM, drawn_at)));
		let mut effects = masked_by(linked_to_content(mask.clone(), placement));
		effects.rebase_stamped_transforms(placement);
		assert!(nested_placement(&mask_of(&effects)).abs_diff_eq(drawn_at, 1e-9));

		// Each of a displacement's maps follows the content the same way, whichever its mode reads
		let mut effects = Effects::from_operations([EffectOperation::Displace {
			mode: DisplaceMode::Angle,
			displacement: linked_to_content(mask.clone(), placement),
			angle: 135.,
			distance: 10.,
			x_displacement: linked_to_content(mask.clone(), placement),
			y_displacement: linked_to_content(mask.clone(), placement),
			offset: DVec2::splat(10.),
			edge_mode: GradientSpread::Clear,
		}]);
		effects.rebase_stamped_transforms(placement);
		let Some(EffectOperation::Displace {
			displacement,
			x_displacement,
			y_displacement,
			..
		}) = effects.operations().next()
		else {
			panic!("the row should stay a displacement")
		};
		for map in [displacement, x_displacement, y_displacement] {
			assert!(nested_placement(&map).abs_diff_eq(drawn_at, 1e-9));
		}

		// A blur's radius mask follows the content the same way
		let blur = EffectOperation::Blur {
			radius_mask: linked_to_content(mask, placement),
			radius: 4.,
			box_blur: false,
			gamma: false,
		};
		let mut effects = Effects::from_operations([blur]);
		effects.rebase_stamped_transforms(placement);
		let Some(EffectOperation::Blur { radius_mask, .. }) = effects.operations().next() else {
			panic!("the row should stay a blur")
		};
		assert!(nested_placement(&radius_mask).abs_diff_eq(drawn_at, 1e-9));

		// A gradient without a transform lies at the identity in the content's own space, so it follows the content like any other graphic
		let gradient = Graphic::Gradient(Item::new_from_element(Gradient::default()));
		let mut effects = masked_by(gradient);
		effects.rebase_stamped_transforms(placement);
		assert!(nested_placement(&mask_of(&effects)).abs_diff_eq(placement, 1e-9));
	}

	#[test]
	fn baking_the_content_placement_into_its_geometry_keeps_radial_blur_and_warp_transforms_in_place() {
		// Stamped on stretched and turned content, which `placement` then moves before going into the content's geometry
		let stamped = DAffine2::from_scale_angle_translation(DVec2::new(1.5, 0.5), 0.1, DVec2::ZERO);
		let placement = DAffine2::from_scale_angle_translation(DVec2::new(2., 3.), 0.5, DVec2::new(200., 100.));
		let transform = DAffine2::from_scale_angle_translation(DVec2::new(30., 12.), -0.4, DVec2::new(5., 7.));

		let operations = [
			EffectOperation::RadialBlur {
				method: RadialBlurMethod::Spin,
				amount: 10.,
				transform,
				gamma: false,
			},
			EffectOperation::RadialBlur {
				method: RadialBlurMethod::Zoom,
				amount: 10.,
				transform,
				gamma: false,
			},
			EffectOperation::Twirl { angle: 90., transform },
			EffectOperation::Pinch { amount: 50., transform },
			EffectOperation::Spherize {
				amount: 50.,
				cylindrical: false,
				transform,
			},
			EffectOperation::Warp {
				style: WarpStyle::Arc,
				bend: 50.,
				horizontal_distortion: 0.,
				vertical_distortion: 0.,
				vertical: false,
				transform,
			},
		];
		for operation in operations {
			let mut effects = Effects::from_operations([operation.clone()]);
			effects.0.set_attribute(ATTR_TRANSFORM, 0, stamped);

			// Where the circle's center and the ends of its axes lie in the space the content is placed in
			let placed = |effects: &Effects, content_transform: DAffine2| {
				let transform = match effects.operations().next() {
					Some(
						EffectOperation::RadialBlur { transform, .. }
						| EffectOperation::Twirl { transform, .. }
						| EffectOperation::Pinch { transform, .. }
						| EffectOperation::Spherize { transform, .. }
						| EffectOperation::PolarCoordinates { transform, .. }
						| EffectOperation::Warp { transform, .. },
					) => transform,
					_ => panic!("the row should stay the same effect"),
				};
				let space = effect_space(content_transform, effects.0.attribute_cloned_or_default(ATTR_TRANSFORM, 0));
				[DVec2::ZERO, DVec2::X, DVec2::Y].map(|point| (space * transform).transform_point2(point))
			};

			let before = placed(&effects, placement);
			effects.rebase_stamped_transforms(placement);
			let after = placed(&effects, DAffine2::IDENTITY);
			for (before, after) in before.into_iter().zip(after) {
				assert!(after.abs_diff_eq(before, 1e-9), "{operation:?}: {before} moved to {after}");
			}
		}
	}
}
