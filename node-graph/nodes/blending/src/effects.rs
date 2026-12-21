use crate::masks::single_graphic;
use core_types::blending::BlendMode;
use core_types::bounds::{BoundingBox, RenderBoundingBox};
use core_types::list::{Item, List};
use core_types::transfer_curve::TransferCurve;
use core_types::{ATTR_TRANSFORM, Color, Ctx};
use glam::{DAffine2, DVec2};
use graphic_types::raster_types::{CPU, GPU, Raster};
use graphic_types::{
	BevelDirection, BevelStyle, BevelTechnique, Effect, EffectOperation, Generator, GlowSource, GlowTechnique, Graphic, Vector, linked_to_content, paint_with_envelope_effects, stamp_effect,
};
use raster_kernels::{evaluate_color_effects, evaluate_color_parameter, evaluate_gradient_effects};
use vector_types::Gradient;
use vector_types::vector::style::{StrokeAlign, initial_gradient_transform_for_bounding_box};

/// Blurs the input graphics, whether vector shapes, images, or text.
///
/// A radius mask varies the blur across the content, such as along a gradient fading from sharp to blurry.
#[node_macro::node(category("Raster: Filter"), keywords("Gaussian Blur", "Box Blur", "Low Pass"), icon("NodeBlur"), version(3))]
fn blur<T>(
	_: impl Ctx,
	/// The content to blur.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How far the blur spreads each point of the content (where the radius mask is white, if there is one).
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..100)]
	radius: Item<f64>,
	/// Optional graphics that vary the radius by their brightness, together as one, from no blur where black or transparent to the full radius where white.
	///
	/// The radius mask moves with the content when it is transformed afterward.
	radius_mask: List<Graphic>,
	/// Use a box kernel instead of a circular Gaussian kernel, which averages evenly and leaves boxy artifacts.
	box_blur: Item<bool>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
) -> Item<T> {
	// No radius mask, or one drawing nothing, leaves the empty default out of the row, blurring the whole content evenly
	let content_placement = content.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
	let radius_mask = single_graphic(radius_mask).map(|radius_mask| linked_to_content(radius_mask, content_placement)).unwrap_or_default();

	let operation = EffectOperation::Blur {
		radius_mask,
		radius: radius.into_element(),
		box_blur: box_blur.into_element(),
		gamma: gamma.into_element(),
	};

	let mut content = content;
	stamp_effect(&mut content, Effect::new(&operation));
	content
}

/// Casts a soft shadow of the input graphics' silhouette beneath them.
#[node_macro::node(category("Raster: Effect"), keywords("Box Shadow", "Outer Shadow"), icon("NodeDropShadow"), version(2))]
fn drop_shadow<T>(
	_: impl Ctx,
	/// The content casting the shadow.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The shadow's color, with its opacity.
	#[default("#000000bf")]
	color: Item<Color>,
	/// How the shadow mixes with the colors beneath it.
	#[default(BlendMode::Multiply)]
	blend_mode: Item<BlendMode>,
	/// The direction the light comes from, which the shadow falls away from.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(120.)]
	angle: Item<f64>,
	/// How far the shadow falls from the content.
	#[unit(" px")]
	#[hard(0..)]
	#[default(5.)]
	distance: Item<f64>,
	/// How much of the size hardens the shadow by growing its edge outward, rather than softening it.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	spread: Item<f64>,
	/// How far the shadow reaches past the content's silhouette.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..250)]
	#[default(5.)]
	size: Item<f64>,
	/// Reshapes how the shadow's strength falls off across its size.
	contour: Item<TransferCurve>,
	/// Hides the shadow behind the content even where the content's fill is faded.
	#[default(true)]
	knockout: Item<bool>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::DropShadow {
			color: evaluate_color_parameter(color).into_element(),
			blend_mode: *blend_mode.element(),
			angle: *angle.element(),
			distance: *distance.element(),
			spread: *spread.element(),
			size: *size.element(),
			contour: contour.into_element(),
			knockout: *knockout.element(),
		}),
	);
	content
}

/// Casts a soft shadow inward from the edges of the input graphics, as if they were cut out of the surface.
#[node_macro::node(category("Raster: Effect"), keywords("Drop Shadow"), icon("NodeInnerShadow"), version(2))]
fn inner_shadow<T>(
	_: impl Ctx,
	/// The content the shadow falls inside.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The shadow's color, with its opacity.
	#[default("#000000bf")]
	color: Item<Color>,
	/// How the shadow mixes with the content's colors, and with what shows through where the content is faded.
	#[default(BlendMode::Multiply)]
	blend_mode: Item<BlendMode>,
	/// The direction the light comes from, which the edges facing it cast the shadow away from.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(120.)]
	angle: Item<f64>,
	/// How far the shadow falls from the edges casting it.
	#[unit(" px")]
	#[hard(0..)]
	#[default(5.)]
	distance: Item<f64>,
	/// How much of the size hardens the shadow by growing its edge inward, rather than softening it.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	choke: Item<f64>,
	/// How far the shadow reaches in from the content's edges.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..250)]
	#[default(5.)]
	size: Item<f64>,
	/// Reshapes how the shadow's strength falls off across its size.
	contour: Item<TransferCurve>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::InnerShadow {
			color: evaluate_color_parameter(color).into_element(),
			blend_mode: *blend_mode.element(),
			angle: *angle.element(),
			distance: *distance.element(),
			choke: *choke.element(),
			size: *size.element(),
			contour: contour.into_element(),
		}),
	);
	content
}

/// Content a paint can be fitted across, by its bounds in its own space with any text laid out by its typography, which `BoundingBox` can't see.
pub trait PaintFitBounds: BoundingBox + Sized {
	fn paint_fit_bounds(content: &Item<Self>) -> RenderBoundingBox {
		Self::bounding_box_in_item(content, DAffine2::IDENTITY, false, false)
	}
}

impl PaintFitBounds for Vector {}
impl PaintFitBounds for Raster<CPU> {}
impl PaintFitBounds for Raster<GPU> {}
impl PaintFitBounds for Color {}
impl PaintFitBounds for Gradient {}
impl PaintFitBounds for Generator {}

impl PaintFitBounds for String {
	fn paint_fit_bounds(content: &Item<Self>) -> RenderBoundingBox {
		text_bounds(content.element(), |key| content.attributes().get_any(key), DAffine2::IDENTITY)
	}
}

impl PaintFitBounds for Graphic {
	fn paint_fit_bounds(content: &Item<Self>) -> RenderBoundingBox {
		graphic_fit_bounds(content.element(), DAffine2::IDENTITY)
	}
}

/// A graphic's bounds under `transform`, laying out its text and recursing into its groups. O(items), with a layout for each text item.
fn graphic_fit_bounds(graphic: &Graphic, transform: DAffine2) -> RenderBoundingBox {
	match graphic {
		Graphic::Text(item) => text_bounds(
			item.element(),
			|key| item.attributes().get_any(key),
			transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM),
		),
		Graphic::TextList(list) => bounds_union((0..list.len()).filter_map(|index| {
			let row_transform = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
			Some(text_bounds(list.element(index)?, |key| list.attribute_any(key, index), row_transform))
		})),
		Graphic::Graphic(item) => graphic_fit_bounds(item.element(), transform * item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM)),
		Graphic::GraphicList(list) => bounds_union((0..list.len()).filter_map(|index| {
			let row_transform = transform * list.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, index);
			Some(graphic_fit_bounds(list.element(index)?, row_transform))
		})),
		other => other.bounding_box(transform, false),
	}
}

/// A text item's laid-out box placed by `transform`, sized by its typography attributes, which `attribute` reads.
fn text_bounds<'a>(text: &str, attribute: impl Fn(&str) -> Option<&'a dyn std::any::Any>, transform: DAffine2) -> RenderBoundingBox {
	let size = text_nodes::text_item_size(text, &attribute);
	let corners = [DVec2::ZERO, DVec2::new(size.x, 0.), DVec2::new(0., size.y), size].map(|corner| transform.transform_point2(corner));
	let min = corners.into_iter().reduce(DVec2::min).unwrap_or_default();
	let max = corners.into_iter().reduce(DVec2::max).unwrap_or_default();
	RenderBoundingBox::Rectangle([min, max])
}

/// The union of bounds, which is endless if any of them is.
fn bounds_union(bounds: impl Iterator<Item = RenderBoundingBox>) -> RenderBoundingBox {
	bounds.fold(RenderBoundingBox::None, |combined, bounds| match (combined, bounds) {
		(RenderBoundingBox::Infinite, _) | (_, RenderBoundingBox::Infinite) => RenderBoundingBox::Infinite,
		(RenderBoundingBox::Rectangle([min, max]), RenderBoundingBox::Rectangle([other_min, other_max])) => RenderBoundingBox::Rectangle([min.min(other_min), max.max(other_max)]),
		(RenderBoundingBox::None, bounds) | (bounds, RenderBoundingBox::None) => bounds,
	})
}

/// Places a gradient without a transform across the content's bounds or by the node's explicit transform.
fn paint_with_placement<T: PaintFitBounds>(content: &Item<T>, paint: Graphic, has_transform: Item<bool>, transform: Item<DAffine2>) -> Graphic {
	// TODO: Stop reading whether the gradient has a transform, since an absent attribute should mean the same as its default (identity).
	// Like the Fill node's, this read tells a gradient picked in a widget, which needs placing, from a wired one placed by its own transform, until paint inputs can tell those apart by type.
	let needs_transform = match &paint {
		Graphic::Gradient(item) => item.attribute::<DAffine2>(ATTR_TRANSFORM).is_none(),
		Graphic::GradientList(list) => list.iter_attribute_values::<DAffine2>(ATTR_TRANSFORM).is_none(),
		_ => false,
	};
	if !needs_transform {
		return paint;
	}

	let transform = if has_transform.into_element() {
		transform.into_element()
	} else {
		// Effect paints lie in the content's own space, like a fill's
		let [min, mut max] = match T::paint_fit_bounds(content) {
			RenderBoundingBox::Rectangle(bounds) => bounds,
			_ => [DVec2::ZERO, DVec2::ONE],
		};

		// Match Fill's nonzero bounds so the gradient transform stays invertible
		if max.x - min.x < 1e-10 {
			max.x = min.x + 1.;
		}
		if max.y - min.y < 1e-10 {
			max.y = min.y + 1.;
		}
		initial_gradient_transform_for_bounding_box([min, max])
	};

	let mut paint = paint;
	match &mut paint {
		Graphic::Gradient(item) => item.set_attribute(ATTR_TRANSFORM, transform),
		Graphic::GradientList(list) => {
			for value in list.iter_attribute_values_mut_or_default::<DAffine2>(ATTR_TRANSFORM) {
				*value = transform;
			}
		}
		_ => {}
	}
	paint
}

/// A glow's, outline's, or bevel texture's paint with its own effects carried out, if it's a color or gradient.
fn glow_paint(paint: Item<Graphic>) -> Graphic {
	match paint_with_envelope_effects(paint) {
		Graphic::Color(color) => Graphic::Color(evaluate_color_effects(color)),
		Graphic::Gradient(gradient) => Graphic::Gradient(evaluate_gradient_effects(gradient)),
		Graphic::ColorList(colors) => Graphic::ColorList(colors.into_iter().map(evaluate_color_effects).collect()),
		Graphic::GradientList(gradients) => Graphic::GradientList(gradients.into_iter().map(evaluate_gradient_effects).collect()),
		paint => paint,
	}
}

/// Surrounds the input graphics with a soft glow of their silhouette.
#[node_macro::node(category("Raster: Effect"), keywords("Inner Glow"), icon("NodeOuterGlow"), version(3))]
fn outer_glow<T>(
	_: impl Ctx,
	/// The content to glow around.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The glow's color with its opacity, or a gradient that runs from the content's edge outward across the glow.
	#[default("#ffffbebf")]
	color: Item<Graphic>,
	/// How the glow mixes with the colors beneath it.
	#[default(BlendMode::Screen)]
	blend_mode: Item<BlendMode>,
	/// Whether the glow fades like a blur or evenly with the distance from the content.
	technique: Item<GlowTechnique>,
	/// How much of the size hardens the glow by growing its edge outward, rather than softening it.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	spread: Item<f64>,
	/// How far the glow reaches past the content's silhouette.
	#[unit(" px")]
	#[slider]
	#[hard(0..)]
	#[soft(..250)]
	#[default(5.)]
	size: Item<f64>,
	/// The share of the glow's strength at which it reaches full opacity, so a lower range makes it denser.
	#[unit("%")]
	#[range]
	#[hard(1..100)]
	#[default(50.)]
	range: Item<f64>,
	/// How much random grain, fixed in place on the content, scatters a gradient glow's colors along the gradient, leaving its opacity as it is.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	jitter: Item<f64>,
	/// How much the same grain roughens the glow's opacity.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	noise: Item<f64>,
	/// The random variation of the grain. The same seed always gives the same grain.
	#[hard(0..)]
	seed: Item<i64>,
	/// Reshapes how the glow's strength falls off across its size.
	contour: Item<TransferCurve>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::OuterGlow {
			color: glow_paint(color),
			blend_mode: *blend_mode.element(),
			technique: *technique.element(),
			spread: *spread.element(),
			size: *size.element(),
			range: *range.element(),
			contour: contour.into_element(),
			noise: *noise.element(),
			jitter: *jitter.element(),
			seed: *seed.element(),
		}),
	);
	content
}

/// Glows inward from the edges of the input graphics, or outward from their center.
#[node_macro::node(category("Raster: Effect"), keywords("Outer Glow"), icon("NodeInnerGlow"), version(3))]
fn inner_glow<T>(
	_: impl Ctx,
	/// The content to glow within.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The glow's color with its opacity, or a gradient that runs from the content's edges inward (or from its center outward) across the glow.
	#[default("#ffffbebf")]
	color: Item<Graphic>,
	/// How the glow mixes with the content's colors, and with what shows through where the content is faded.
	#[default(BlendMode::Screen)]
	blend_mode: Item<BlendMode>,
	/// Whether the glow fades like a blur or evenly with the distance from the content's edges.
	technique: Item<GlowTechnique>,
	/// Whether the glow starts from the edges or the center.
	source: Item<GlowSource>,
	/// How much of the size hardens the glow by growing its edge inward, rather than softening it.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	choke: Item<f64>,
	/// How far the glow reaches in from the content's edges.
	#[unit(" px")]
	#[slider]
	#[hard(0..)]
	#[soft(..250)]
	#[default(5.)]
	size: Item<f64>,
	/// The share of the glow's strength at which it reaches full opacity, so a lower range makes it denser.
	#[unit("%")]
	#[range]
	#[hard(1..100)]
	#[default(50.)]
	range: Item<f64>,
	/// How much random grain, fixed in place on the content, scatters a gradient glow's colors along the gradient, leaving its opacity as it is.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	jitter: Item<f64>,
	/// How much the same grain roughens the glow's opacity.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	noise: Item<f64>,
	/// The random variation of the grain. The same seed always gives the same grain.
	#[hard(0..)]
	seed: Item<i64>,
	/// Reshapes how the glow's strength falls off across its size.
	contour: Item<TransferCurve>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::InnerGlow {
			color: glow_paint(color),
			blend_mode: *blend_mode.element(),
			technique: *technique.element(),
			source: *source.element(),
			choke: *choke.element(),
			size: *size.element(),
			range: *range.element(),
			contour: contour.into_element(),
			noise: *noise.element(),
			jitter: *jitter.element(),
			seed: *seed.element(),
		}),
	);
	content
}

/// Shades the inside of the input graphics with soft, glossy bands that follow their shape.
#[node_macro::node(category("Raster: Effect"), keywords("Gloss"), icon("NodeSatin"), version(2))]
fn satin<T>(
	_: impl Ctx,
	/// The content to shade.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The shading's color, with its opacity.
	#[default("#00000080")]
	color: Item<Color>,
	/// How the shading mixes with the content's colors, and with what shows through where the content is faded.
	#[default(BlendMode::Multiply)]
	blend_mode: Item<BlendMode>,
	/// The direction the two casts of the content's silhouette are moved along, one each way, which the bands run across.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(19.)]
	angle: Item<f64>,
	/// How far each cast of the silhouette is moved, which sets how far apart the bands are.
	#[unit(" px")]
	#[hard(0..)]
	#[default(11.)]
	distance: Item<f64>,
	/// How soft the bands are.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..250)]
	#[default(14.)]
	size: Item<f64>,
	/// Reshapes how each cast of the silhouette falls off across its size, before the two are compared.
	contour: Item<TransferCurve>,
	/// Shade where the bands overlap rather than where they don't.
	#[default(true)]
	invert: Item<bool>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Satin {
			color: evaluate_color_parameter(color).into_element(),
			blend_mode: *blend_mode.element(),
			angle: *angle.element(),
			distance: *distance.element(),
			size: *size.element(),
			invert: *invert.element(),
			contour: contour.into_element(),
		}),
	);
	content
}

/// Paints a band along the edge of the input graphics, outside, inside, or centered on it.
#[node_macro::node(category("Raster: Effect"), keywords("Border", "Stroke", "Contour Gradient", "Shape Burst"), icon("NodeOutline"), version(4))]
fn outline<T: PaintFitBounds>(
	_: impl Ctx,
	/// The content to outline.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The color, gradient, image, or other graphic to paint the outline with.
	#[default(Color::BLACK)]
	paint: Item<Graphic>,
	/// How the outline mixes with the colors beneath it, or with the content's colors inside its edge.
	blend_mode: Item<BlendMode>,
	/// How thick the outline is.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..100)]
	#[default(3.)]
	weight: Item<f64>,
	/// Whether the outline is drawn outside the edge, inside it, or centered on it.
	#[default(StrokeAlign::Outside)]
	align: Item<StrokeAlign>,
	/// Runs a gradient paint across the outline's width, from its outer edge to its inner edge, rather than by the gradient's own placement.
	contour_gradient: Item<bool>,
	#[widget(ParsedWidgetOverride::Hidden)] _has_transform: Item<bool>,
	#[widget(ParsedWidgetOverride::Hidden)] _transform: Item<DAffine2>,
) -> Item<T> {
	let paint = paint_with_placement(&content, glow_paint(paint), _has_transform, _transform);

	// Stamped even with no paint, which draws nothing, so whether the content has effects doesn't depend on a value
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Outline {
			paint,
			blend_mode: *blend_mode.element(),
			weight: *weight.element(),
			align: *align.element(),
			contour_gradient: *contour_gradient.element(),
		}),
	);
	content
}

/// Raises the input graphics into a lit relief, with highlights on the slopes facing the light and shadows on those facing away.
#[node_macro::node(name("Bevel & Emboss"), category("Raster: Effect"), keywords("Chisel"), icon("NodeBevelAndEmboss"), version(3))]
fn bevel_and_emboss<T: PaintFitBounds>(
	_: impl Ctx,
	/// The content to raise.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// Where the slope lies: inside the edge, outside it, across it, or across it with the edge pressed in.
	style: Item<BevelStyle>,
	/// Whether the slope is rounded like a blur, or straight and following the content's details.
	technique: Item<BevelTechnique>,
	/// How steep the slope is.
	#[unit("%")]
	#[range]
	#[hard(0..)]
	#[soft(..1000)]
	#[default(100.)]
	depth: Item<f64>,
	/// Whether the slope rises out of the surface or sinks into it.
	direction: Item<BevelDirection>,
	/// How wide the slope is.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..250)]
	#[default(5.)]
	size: Item<f64>,
	/// How much the shading is blurred.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..16)]
	soften: Item<f64>,
	/// The direction the light comes from.
	#[unit("°")]
	#[slider(wrap)]
	#[soft(-180..180)]
	#[default(120.)]
	angle: Item<f64>,
	/// How high above the surface the light is, from the horizon to straight overhead.
	#[unit("°")]
	#[range]
	#[hard(0..90)]
	#[default(30.)]
	altitude: Item<f64>,
	/// The highlight's color, with its opacity.
	#[default("#ffffffbf")]
	highlight_color: Item<Color>,
	/// How the highlight mixes with the colors beneath it.
	#[default(BlendMode::Screen)]
	highlight_blend_mode: Item<BlendMode>,
	/// The shadow's color, with its opacity.
	#[default("#000000bf")]
	shadow_color: Item<Color>,
	/// How the shadow mixes with the colors beneath it.
	#[default(BlendMode::Multiply)]
	shadow_blend_mode: Item<BlendMode>,
	/// A graphic with lightness that sinks the surface into a relief, like a pattern pressed into it.
	texture: Item<Graphic>,
	/// How deep the texture's lightest parts sink, as a share of the slope's width, or how high they rise when negative.
	#[unit("%")]
	#[range]
	#[soft(-1000..1000)]
	#[default(100.)]
	texture_depth: Item<f64>,
	/// How much of the slope the slope contour spans: down from the top of an inner bevel, or up from the foot of an outer one. An emboss's always spans its whole slope. At 100%, a straight one leaves the slope as it is.
	#[unit("%")]
	#[range]
	#[hard(1..100)]
	#[default(100.)]
	slope_range: Item<f64>,
	/// Samples the gloss contour across each pixel, smoothing its steep parts.
	gloss_antialiased: Item<bool>,
	/// Samples the slope contour across each pixel, smoothing its steep parts.
	slope_antialiased: Item<bool>,
	/// Reshapes how lit the slope is, from where it faces away from the light to where it faces it, for glossy or metallic sheens.
	gloss_contour: Item<TransferCurve>,
	/// Reshapes the slope's profile, for ridges, grooves, and rounded or stepped edges.
	slope_contour: Item<TransferCurve>,
	#[widget(ParsedWidgetOverride::Hidden)] _has_texture_transform: Item<bool>,
	#[widget(ParsedWidgetOverride::Hidden)] _texture_transform: Item<DAffine2>,
) -> Item<T> {
	let texture = paint_with_placement(&content, glow_paint(texture), _has_texture_transform, _texture_transform);

	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::BevelAndEmboss {
			style: *style.element(),
			technique: *technique.element(),
			depth: *depth.element(),
			direction: *direction.element(),
			size: *size.element(),
			soften: *soften.element(),
			angle: *angle.element(),
			altitude: *altitude.element(),
			highlight_color: evaluate_color_parameter(highlight_color).into_element(),
			highlight_blend_mode: *highlight_blend_mode.element(),
			shadow_color: evaluate_color_parameter(shadow_color).into_element(),
			shadow_blend_mode: *shadow_blend_mode.element(),
			texture,
			texture_depth: *texture_depth.element(),
			slope_range: *slope_range.element(),
			gloss_antialiased: *gloss_antialiased.element(),
			slope_antialiased: *slope_antialiased.element(),
			gloss_contour: gloss_contour.into_element(),
			slope_contour: slope_contour.into_element(),
		}),
	);
	content
}

/// Paints over the input graphics within their shape, mixing the paint with their colors by a blend mode.
#[node_macro::node(
	category("Raster: Effect"),
	keywords("Color Overlay", "Gradient Overlay", "Pattern Overlay", "Recolor"),
	icon("NodeColorOverlay"),
	version(3)
)]
fn paint_overlay<T: PaintFitBounds>(
	_: impl Ctx,
	/// The content to paint over.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The color, gradient, image, or other graphic to paint with.
	#[default(Color::BLACK)]
	paint: Item<Graphic>,
	/// How the paint mixes with the content's colors, and with what shows through where the content is faded.
	blend_mode: Item<BlendMode>,
	/// How strongly the paint shows.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	opacity: Item<f64>,
	#[widget(ParsedWidgetOverride::Hidden)] _has_transform: Item<bool>,
	#[widget(ParsedWidgetOverride::Hidden)] _transform: Item<DAffine2>,
) -> Item<T> {
	// Only the wire envelope's effects carry over, since its other attributes would nest the paint as a group
	let paint = match paint_with_envelope_effects(paint) {
		Graphic::None(_) | Graphic::NoneList(_) => return content,
		// A solid paint becomes a bare color, so its own opacity fades the color's alpha
		Graphic::Color(color) => Graphic::from(evaluate_color_parameter(color).into_element()),
		paint => paint_with_placement(&content, paint, _has_transform, _transform),
	};

	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::PaintOverlay {
			paint,
			blend_mode: blend_mode.into_element(),
			opacity: opacity.into_element(),
		}),
	);
	content
}

#[cfg(test)]
mod test {
	use core_types::blending::BlendMode;
	use core_types::list::{ATTR_EFFECTS, Item};
	use core_types::{ATTR_GRADIENT_END_CURVATURE, ATTR_GRADIENT_START_CURVATURE, ATTR_TRANSFORM, Color};
	use glam::{DAffine2, DVec2};
	use graphic_types::raster_types::{CPU, PixelGrid, Raster};
	use graphic_types::{Effects, Graphic};
	use vector_types::{Gradient, GradientForm};

	#[test]
	fn a_blur_stamps_its_radius_mask_only_when_it_draws_something() {
		use core_types::list::{ATTR_EFFECTS, List};
		use graphic_types::{EffectOperation, Effects};

		let content = Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE)));
		let rows = |radius_mask: List<Graphic>| {
			let blurred = super::blur((), content.clone(), 4_f64.into(), radius_mask, true.into(), true.into());
			blurred.attribute::<Effects>(ATTR_EFFECTS).cloned().unwrap_or_default()
		};
		let stamps_radius_mask = |effects: &Effects| effects.effects().map(|effect| effect.0.attribute::<Graphic>("radius_mask").is_some()).collect::<Vec<_>>();

		// Without a radius mask, or with one drawing nothing, the row leaves it out and the whole content blurs by the radius
		let no_pixels = Graphic::RasterCPU(Box::new(Item::new_from_element(Raster::new_cpu(PixelGrid::new(0, 0, Color::BLACK)))));
		for radius_mask in [List::new(), List::new_from_element(no_pixels)] {
			let effects = rows(radius_mask);
			let even = EffectOperation::Blur {
				radius_mask: Graphic::default(),
				radius: 4.,
				box_blur: true,
				gamma: true,
			};
			assert_eq!(stamps_radius_mask(&effects), [false]);
			assert_eq!(effects.operations().collect::<Vec<_>>(), [even]);
		}

		// A radius mask varies it, keeping the box and gamma choices
		let effects = rows(List::new_from_element(Graphic::from(Color::WHITE)));
		let varied: Vec<_> = effects.operations().collect();
		assert_eq!(stamps_radius_mask(&effects), [true]);
		assert!(
			matches!(
				varied.as_slice(),
				[operation @ EffectOperation::Blur {
					radius: 4.,
					box_blur: true,
					gamma: true,
					..
				}] if operation.varies_blur_radius()
			),
			"{varied:?}"
		);
	}

	/// The single pixel of the raster `item` with its effects carried out on the GPU and read back, or `None` without a GPU.
	fn rendered_pixel(item: Item<Raster<CPU>>) -> Option<Color> {
		let executor = futures::executor::block_on(wgpu_executor::WgpuExecutor::for_tests())?;
		let rendered = futures::executor::block_on(executor.read_back(item)).expect("the effects render");
		Some(rendered.element().data[0])
	}

	#[test]
	fn paint_overlay_multiplies_a_color_into_the_content() {
		let image_color = Color::from_rgbaf32_unchecked(0.7, 0.6, 0.5, 0.4);
		let image = PixelGrid::new(1, 1, image_color);

		let result = super::paint_overlay(
			(),
			Item::new_from_element(Raster::new_cpu(image)),
			Item::new_from_element(Graphic::from(Color::GREEN)),
			BlendMode::Multiply.into(),
			100_f64.into(),
			false.into(),
			DAffine2::IDENTITY.into(),
		);
		let Some(color) = rendered_pixel(result) else { return };

		// Multiplying by green keeps only the green channel. It blends within the content's share, so the translucent content keeps its own alpha.
		let expected = Color::from_rgbaf32_unchecked(0., image_color.g(), 0., image_color.a());
		assert!((color.to_vec4() - expected.to_vec4()).abs().max_element() < 0.01, "{color:?} against {expected:?}");
	}

	#[test]
	fn paint_overlay_fades_a_color_paint_by_its_own_opacity() {
		use core_types::ATTR_OPACITY;

		let paint = Graphic::Color(Item::new_from_element(Color::BLACK).with_attribute(ATTR_OPACITY, 0.5_f64));
		let result = super::paint_overlay(
			(),
			Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE))),
			Item::new_from_element(paint),
			BlendMode::Normal.into(),
			100_f64.into(),
			false.into(),
			DAffine2::IDENTITY.into(),
		);
		let Some(color) = rendered_pixel(result) else { return };

		assert!(color.r() > 0.05 && color.r() < 0.95, "half the black paint leaves {color:?}");
	}

	#[test]
	fn drop_shadow_fades_its_color_by_the_colors_own_opacity() {
		use core_types::ATTR_OPACITY;
		use core_types::transfer_curve::TransferCurve;
		use graphic_types::EffectOperation;

		let number = |value: f64| Item::new_from_element(value);
		let shadowed = super::drop_shadow(
			(),
			Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE))),
			Item::new_from_element(Color::BLACK).with_attribute(ATTR_OPACITY, 0.5_f64),
			BlendMode::Normal.into(),
			number(120.),
			number(5.),
			number(0.),
			number(5.),
			Item::new_from_element(TransferCurve::default()),
			true.into(),
		);

		let operation = shadowed.attribute::<Effects>(ATTR_EFFECTS).and_then(|effects| effects.operations().next());
		let Some(EffectOperation::DropShadow { color, .. }) = operation else {
			panic!("expected a drop shadow, got {operation:?}")
		};
		assert_eq!(color, Color::BLACK.with_alpha(0.5));
	}

	type PaintEffectNode<T> = fn(Item<T>, Graphic, bool, DAffine2) -> Item<T>;

	fn paint_effect_nodes<T: super::PaintFitBounds>() -> [(&'static str, PaintEffectNode<T>); 3] {
		[
			("Paint Overlay", |content, paint, has_transform, transform| {
				let paint = Item::new_from_element(paint);
				super::paint_overlay((), content, paint, BlendMode::Normal.into(), 100_f64.into(), has_transform.into(), transform.into())
			}),
			("Outline", |content, paint, has_transform, transform| {
				let paint = Item::new_from_element(paint);
				let align = Item::new_from_element(vector_types::vector::style::StrokeAlign::Outside);
				super::outline((), content, paint, BlendMode::Normal.into(), 3_f64.into(), align, false.into(), has_transform.into(), transform.into())
			}),
			("Bevel & Emboss", |content, texture, has_transform, transform| {
				let curve = || Item::new_from_element(core_types::transfer_curve::TransferCurve::default());
				let (number, color) = (|value: f64| Item::new_from_element(value), || Item::new_from_element(Color::BLACK));
				super::bevel_and_emboss(
					(),
					content,
					Default::default(),
					Default::default(),
					number(100.),
					Default::default(),
					number(5.),
					number(0.),
					number(120.),
					number(30.),
					color(),
					Default::default(),
					color(),
					Default::default(),
					Item::new_from_element(texture),
					number(100.),
					number(100.),
					false.into(),
					false.into(),
					curve(),
					curve(),
					has_transform.into(),
					transform.into(),
				)
			}),
		]
	}

	fn drawn_paint<T>(content: Item<T>) -> Option<Graphic> {
		content.attribute::<Effects>(ATTR_EFFECTS)?.operations().next()?.drawn_paints().next().cloned()
	}

	fn gradient_paints(transform: Option<DAffine2>, form: GradientForm) -> [Graphic; 2] {
		let [start_curvature, end_curvature] = form.curvatures();
		let mut gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]))
			.with_attribute(ATTR_GRADIENT_START_CURVATURE, start_curvature)
			.with_attribute(ATTR_GRADIENT_END_CURVATURE, end_curvature);
		if let Some(transform) = transform {
			gradient.set_attribute(ATTR_TRANSFORM, transform);
		}
		[Graphic::from(gradient.clone()), Graphic::GradientList([gradient.clone(), gradient].into_iter().collect())]
	}

	#[test]
	fn bare_gradient_paints_fit_the_content_in_its_own_space() {
		let content_transform = DAffine2::from_cols(DVec2::new(80., 20.), DVec2::new(-10., 40.), DVec2::new(30., 50.));
		let content = Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE))).with_attribute(ATTR_TRANSFORM, content_transform);
		// Like a fill, the paint lies in the content's own space, where the image is the unit square, so the content's placement doesn't enter the fit
		let automatic_transform = DAffine2::from_translation(DVec2::new(0., 0.5));
		let unused_transform = DAffine2::from_translation(DVec2::new(300., 400.));

		for (name, painted) in paint_effect_nodes() {
			for form in [GradientForm::Linear, GradientForm::Radial] {
				for (paint, expected) in gradient_paints(None, form).into_iter().zip(gradient_paints(Some(automatic_transform), form)) {
					assert_eq!(drawn_paint(painted(content.clone(), paint, false, unused_transform)), Some(expected), "{name}, {form:?}");
				}
			}
		}
	}

	#[test]
	fn bare_gradient_paints_fit_text_by_its_laid_out_box() {
		use core_types::ATTR_FONT_SIZE;
		use vector_types::vector::style::initial_gradient_transform_for_bounding_box;

		let position = DVec2::new(100., 20.);
		let text = Item::new_from_element(String::from("Placed type"))
			.with_attribute(ATTR_FONT_SIZE, 48_f64)
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(position));
		let size = text_nodes::text_item_size(text.element(), |key| text.attributes().get_any(key));
		assert!(size.min_element() > 1., "{size}");
		let fitted = |offset: DVec2| gradient_paints(Some(initial_gradient_transform_for_bounding_box([offset, offset + size])), GradientForm::Linear);

		// Text as the content itself, fitted in its own space
		for (name, painted) in paint_effect_nodes::<String>() {
			for (paint, expected) in gradient_paints(None, GradientForm::Linear).into_iter().zip(fitted(DVec2::ZERO)) {
				assert_eq!(drawn_paint(painted(text.clone(), paint, false, DAffine2::IDENTITY)), Some(expected), "{name}");
			}
		}

		// Text nested in a group, at its own place within the group but not under the group's transform
		let offset = DVec2::new(5., 7.);
		let rows = [Item::new_from_element(Graphic::Text(text.clone()))].into_iter().collect();
		let group = Item::new_from_element(Graphic::GraphicList(rows)).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(offset));
		for (name, painted) in paint_effect_nodes::<Graphic>() {
			for (paint, expected) in gradient_paints(None, GradientForm::Linear).into_iter().zip(fitted(position)) {
				assert_eq!(drawn_paint(painted(group.clone(), paint, false, DAffine2::IDENTITY)), Some(expected), "{name}");
			}
		}
	}

	#[test]
	fn bare_gradient_paints_use_the_explicit_transform() {
		let content = Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE)));
		let transform = DAffine2::from_scale_angle_translation(DVec2::new(50., 20.), 0.4, DVec2::new(30., 40.));

		for (name, painted) in paint_effect_nodes() {
			for (paint, expected) in gradient_paints(None, GradientForm::Linear).into_iter().zip(gradient_paints(Some(transform), GradientForm::Linear)) {
				assert_eq!(drawn_paint(painted(content.clone(), paint, true, transform)), Some(expected), "{name}");
			}
		}
	}

	#[test]
	fn gradient_paints_fit_degenerate_vector_bounds_without_adding_form() {
		use graphic_types::Vector;
		use vector_types::vector::algorithms::shapes::line_bezpath;

		let start = DVec2::new(30., 40.);
		let content_transform = DAffine2::from_translation(DVec2::new(5., 10.));
		let cases = [(DVec2::new(30., 80.), DVec2::new(30., 60.), 1.), (DVec2::new(70., 40.), DVec2::new(30., 40.5), 40.)];
		let gradient = Gradient::from(vec![Color::BLACK, Color::WHITE]);

		for (name, painted) in paint_effect_nodes() {
			for (end, origin, scale) in cases {
				let content = Vector::item_from_bezpath(&line_bezpath(start, end)).with_attribute(ATTR_TRANSFORM, content_transform);
				let expected_transform = DAffine2::from_scale_angle_translation(DVec2::splat(scale), 0., origin);
				let expected = Graphic::from(Item::new_from_element(gradient.clone()).with_attribute(ATTR_TRANSFORM, expected_transform));
				assert_eq!(drawn_paint(painted(content, Graphic::from(gradient.clone()), false, DAffine2::IDENTITY)), Some(expected), "{name}");
			}
		}
	}

	#[test]
	fn gradient_paints_keep_existing_transforms() {
		let content = Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE)));
		let transform = DAffine2::from_translation(DVec2::new(30., 40.));
		let own_transform = DAffine2::from_scale(DVec2::new(2., 3.));
		let mixed = Graphic::GradientList(
			[
				Item::new_from_element(Gradient::default()).with_attribute(ATTR_TRANSFORM, own_transform),
				Item::new_from_element(Gradient::default()),
			]
			.into_iter()
			.collect(),
		);
		let paints = gradient_paints(Some(own_transform), GradientForm::Radial)
			.into_iter()
			.chain(gradient_paints(Some(DAffine2::IDENTITY), GradientForm::Linear))
			.chain([mixed]);

		for (name, painted) in paint_effect_nodes() {
			for paint in paints.clone() {
				for has_transform in [false, true] {
					assert_eq!(drawn_paint(painted(content.clone(), paint.clone(), has_transform, transform)), Some(paint.clone()), "{name}");
				}
			}
		}
	}

	#[test]
	fn image_paints_are_untouched_by_placement() {
		let content = Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE)));
		let transform = DAffine2::from_scale_angle_translation(DVec2::splat(50.), 0.4, DVec2::new(30., 40.));
		let bare = Item::new_from_element(Raster::new_cpu(PixelGrid::new(2, 3, Color::GREEN)));
		let placed = bare.clone().with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(2., 3.)));
		let paints = [Graphic::from(bare.clone()), Graphic::from(placed.clone()), Graphic::RasterCPUList([bare, placed].into_iter().collect())];

		for (name, painted) in paint_effect_nodes() {
			for paint in &paints {
				for has_transform in [false, true] {
					assert_eq!(drawn_paint(painted(content.clone(), paint.clone(), has_transform, transform)), Some(paint.clone()), "{name}");
				}
			}
		}
	}

	#[test]
	fn gradient_paints_without_content_bounds_use_fills_unit_box() {
		let transform = DAffine2::from_translation(DVec2::new(0., 0.5));
		for (name, painted) in paint_effect_nodes() {
			for content in [Graphic::default(), Graphic::from(Color::WHITE)] {
				for (paint, expected) in gradient_paints(None, GradientForm::Linear).into_iter().zip(gradient_paints(Some(transform), GradientForm::Linear)) {
					assert_eq!(
						drawn_paint(painted(Item::new_from_element(content.clone()), paint, false, DAffine2::IDENTITY)),
						Some(expected),
						"{name}"
					);
				}
			}
		}
	}

	#[test]
	fn paint_overlay_fades_a_color_paint_by_its_own_blend_ifs() {
		use graphic_types::blend_if::BlendIfRanges;
		use graphic_types::{Effect, EffectOperation, stamp_effect};

		// A black paint shown only where its gray is at least half, so it paints nothing
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.falloff_start = 50.;
		hides_darks.content.gray.range_start = 50.;
		let mut paint = Item::new_from_element(Color::BLACK);
		stamp_effect(&mut paint, Effect::new(&EffectOperation::BlendIf(Box::new(hides_darks))));

		let result = super::paint_overlay(
			(),
			Item::new_from_element(Raster::new_cpu(PixelGrid::new(1, 1, Color::WHITE))),
			Item::new_from_element(Graphic::from(paint)),
			BlendMode::Normal.into(),
			100_f64.into(),
			false.into(),
			DAffine2::IDENTITY.into(),
		);
		let Some(color) = rendered_pixel(result) else { return };

		assert!(color.r() > 0.99, "the hidden black paint leaves {color:?}");
	}
}
