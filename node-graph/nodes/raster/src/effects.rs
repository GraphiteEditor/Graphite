use crate::raster_kernel::raster_kernel_pipeline;
use core_types::blending::BlendMode;
use core_types::bounds::{BoundingBox, RenderBoundingBox};
use core_types::list::{ATTR_EFFECTS, ATTR_GRADIENT_HUE_DIRECTION, ATTR_GRADIENT_INTERPOLATION, ATTR_GRADIENT_SPACE, Item, List};
use core_types::transfer_curve::TransferCurve;
use core_types::transform::{Footprint, RenderQuality};
use core_types::{
	ATTR_OPACITY_FILL, ATTR_TRANSFORM, CacheHash, CloneVarArgs, Color, Context, Ctx, ExtractAll, ExtractFootprint, Interrupt, LazyInput, ModifyFootprint, Node, NodeError, OwnedContextImpl,
};
use glam::{DAffine2, DVec2};
use graphic_types::raster_types::{CPU, GPU, Raster, Storage};
use graphic_types::{Adjustment, BevelDirection, BevelStyle, BevelTechnique, Effect, EffectOperation, Effects, GlowSource, GlowTechnique, Graphic, MaskMode, Vector, linked_to_content, stamp_effect};
use raster_kernels::adjustments::{adjust_color, adjust_gradient, preserves_alpha};
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Arc, Mutex, PoisonError};
use vector_types::vector::style::{StrokeAlign, initial_gradient_transform_for_bounding_box};
use vector_types::{Gradient, GradientSettings};
use wgpu_executor::WgpuPipelineCache;
use wgpu_executor::raster_effects::{MAX_EXACT_PIXELS_WITH_MARGIN, MAX_PIXELS_WITH_MARGIN, covers, evaluate_raster_effects, evaluate_raster_effects_over, resolve_raster_effects, upload_raster};
use wgpu_executor::raster_kernel::adjust_raster;

/// Content an effect can be carried out on. A GPU raster has the effect carried out into its pixels at once, with the same kernels the renderer uses,
/// while other content has it stamped onto its effects, to be carried out wherever it's rendered or read.
pub trait ApplyEffect: Sized {
	fn apply_effect(item: Item<Self>, operation: EffectOperation, _pipeline: &WgpuPipelineCache) -> Result<Item<Self>, NodeError> {
		let mut item = item;
		stamp_effect(&mut item, Effect::new(&operation));
		Ok(item)
	}

	/// The item with an adjustment applied after everything done to it so far.
	fn apply_adjustment(item: Item<Self>, adjustment: Adjustment, pipeline: &WgpuPipelineCache) -> Result<Item<Self>, NodeError> {
		Self::apply_effect(item, EffectOperation::Adjustment(adjustment), pipeline)
	}

	/// Evaluates the `content` with the context `ctx` and carries out the effect `operation` builds for it, given the evaluated content, or `None` for only how far it reaches.
	/// Over a view, the content is evaluated over the view grown by that reach, so what lies just past the view, like the noise beyond its edges, casts into it.
	fn apply_effect_to<C: ExtractAll + CloneVarArgs + Clone, N: Node<Context<'static>, Output = Item<Self>>>(
		ctx: &C,
		content: LazyInput<'_, N>,
		operation: &dyn Fn(Option<&Item<Self>>) -> EffectOperation,
		pipeline: &WgpuPipelineCache,
	) -> Result<Item<Self>, Interrupt> {
		let grown = grown_footprint(ctx, &operation(None));
		let item = content.eval(&context_over(ctx, grown))?;
		let operation = operation(Some(&item));
		Ok(Self::apply_effect(item, operation, pipeline)?)
	}
}

/// The footprint of the context `ctx` grown by how far the effect `operation` reaches, if it has one and the effect reaches only that far.
fn grown_footprint(ctx: &impl ExtractFootprint, operation: &EffectOperation) -> Option<Footprint> {
	let footprint = ctx.try_footprint()?;
	match operation.changes_nothing() || operation.reads_beyond_reach(true) {
		true => Some(*footprint),
		false => Some(footprint.inflated(operation.reach())),
	}
}

/// The context `ctx` with its footprint replaced by `footprint`, if there is one.
fn context_over(ctx: &(impl ExtractAll + CloneVarArgs + Clone), footprint: Option<Footprint>) -> Context<'static> {
	let context = OwnedContextImpl::from(ctx.clone());
	match footprint {
		Some(footprint) => context.with_footprint(footprint),
		None => context,
	}
	.into_context()
}

/// The corners of the region of the content's space that the `footprint`'s view shows.
fn view_bounds(footprint: &Footprint) -> [DVec2; 2] {
	let bounds = footprint.viewport_bounds_in_local_space();
	[bounds.start, bounds.end]
}

impl ApplyEffect for Graphic {}
impl ApplyEffect for Vector {}
impl ApplyEffect for Raster<CPU> {}
impl ApplyEffect for String {}

/// A color has no pixels for an effect to read, so an adjustment is carried out on the color itself with its kernel's mapping.
impl ApplyEffect for Color {
	fn apply_adjustment(item: Item<Self>, adjustment: Adjustment, _: &WgpuPipelineCache) -> Result<Item<Self>, NodeError> {
		let mut item = item;
		*item.element_mut() = adjust_color(&adjustment, *item.element());
		Ok(item)
	}
}

/// A gradient has no pixels for an effect to read, so an adjustment is carried out along its ramp with its kernel's mapping.
impl ApplyEffect for Gradient {
	fn apply_adjustment(item: Item<Self>, adjustment: Adjustment, _: &WgpuPipelineCache) -> Result<Item<Self>, NodeError> {
		let mut item = item;
		let (adjusted, settings) = adjust_gradient(&adjustment, item.element(), GradientSettings::from_item_attributes(&item));
		*item.element_mut() = adjusted;

		item.set_attribute(ATTR_GRADIENT_SPACE, settings.space);
		item.set_attribute(ATTR_GRADIENT_INTERPOLATION, settings.interpolation);
		item.set_attribute(ATTR_GRADIENT_HUE_DIRECTION, settings.hue_direction);
		Ok(item)
	}
}

impl ApplyEffect for Raster<GPU> {
	fn apply_effect(item: Item<Self>, operation: EffectOperation, pipeline: &WgpuPipelineCache) -> Result<Item<Self>, NodeError> {
		let mut item = item;
		stamp_effect(&mut item, Effect::new(&operation));
		evaluate_raster_effects(item, pipeline)
	}

	fn apply_adjustment(item: Item<Self>, adjustment: Adjustment, pipeline: &WgpuPipelineCache) -> Result<Item<Self>, NodeError> {
		// With a fill to fade the content first, an adjustment changing alpha goes through the effects that apply it in that order
		let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.);
		if item.attribute::<Effects>(ATTR_EFFECTS).is_some() || (fill < 1. && !preserves_alpha(&adjustment)) {
			return Self::apply_effect(item, EffectOperation::Adjustment(adjustment), pipeline);
		}

		let (raster, attributes) = item.into_parts();
		Ok(Item::from_parts(adjust_raster(&adjustment, raster, pipeline)?, attributes))
	}

	/// Over a view, the raster holds only the view at its own resolution, with what casts into it from past its edges, so the memory it takes is bounded by the view rather than by the effect's reach.
	/// Content following the view, like a noise pattern, is evaluated over the view grown by the reach, at the view's resolution while that fits within the most pixels a raster grows to,
	/// and otherwise twice: at the view's resolution over the view, and coarser over the grown view, from which what casts into the view is resolved (see `resolve_raster_effects`).
	/// Content that doesn't follow the view, like an imported image, has its effects carried out over its own pixels, grown by a margin for what they cast past its edges.
	fn apply_effect_to<C: ExtractAll + CloneVarArgs + Clone, N: Node<Context<'static>, Output = Item<Self>>>(
		ctx: &C,
		content: LazyInput<'_, N>,
		operation: &dyn Fn(Option<&Item<Self>>) -> EffectOperation,
		pipeline: &WgpuPipelineCache,
	) -> Result<Item<Self>, Interrupt> {
		let stamped = |mut item: Item<Self>| {
			let operation = operation(Some(&item));
			stamp_effect(&mut item, Effect::new(&operation));
			item
		};

		let (Some(view), Some(grown)) = (ctx.try_footprint().copied(), grown_footprint(ctx, &operation(None))) else {
			let item = content.eval(&context_over(ctx, None))?;
			return Ok(evaluate_raster_effects(stamped(item), pipeline)?);
		};
		let needed = view_bounds(&grown);

		// An exact render holds more pixels before resolving them from coarser ones
		let max_pixels = if view.quality == RenderQuality::Full {
			MAX_EXACT_PIXELS_WITH_MARGIN
		} else {
			MAX_PIXELS_WITH_MARGIN
		};
		let pixels = grown.resolution.as_dvec2().element_product();
		if pixels <= max_pixels {
			let item = content.eval(&context_over(ctx, Some(grown)))?;
			return Ok(evaluate_raster_effects_over(stamped(item), Some(needed), pipeline)?);
		}

		let coarse = content.eval(&context_over(ctx, Some(grown.coarsened((pixels / max_pixels).sqrt()))))?;
		let fine = stamped(content.eval(&context_over(ctx, Some(view)))?);

		// Content that doesn't follow the view, or carries effects not yet carried out, can't be resolved from its coarse pixels
		let placement = |item: &Item<Self>| placement_of(item) * item.element().coverage();
		let follows_view = coarse.attribute::<Effects>(ATTR_EFFECTS).is_none() && covers(placement(&coarse), needed) && covers(placement(&fine), view_bounds(&view));
		match follows_view {
			true => Ok(resolve_raster_effects(fine, &coarse, pipeline)?),
			false => Ok(evaluate_raster_effects(fine, pipeline)?),
		}
	}
}

/// Evaluates the `content` with the context `ctx` and carries out the effect `operation` builds for it, given the evaluated content, or `None` for only how far it reaches
/// (see [`ApplyEffect::apply_effect_to`]).
pub(crate) fn apply_effect<T: ApplyEffect, N: Node<Context<'static>, Output = Item<T>>>(
	ctx: &(impl ExtractAll + CloneVarArgs + Clone),
	content: LazyInput<'_, N>,
	operation: impl Fn(Option<&Item<T>>) -> EffectOperation,
	pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	T::apply_effect_to(ctx, content, &operation, pipeline.element())
}

/// Where the item lies, which effect paints and maps line up with to move with it.
pub(crate) fn placement_of<T>(item: &Item<T>) -> DAffine2 {
	item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM)
}

/// The `paint` placed across the `content` like [`paint_with_placement`] does, or as it is without content, as when only asking how far an effect reaches.
fn placed_paint<T: BoundingBox>(content: Option<&Item<T>>, paint: Graphic, has_transform: &Item<bool>, transform: &Item<DAffine2>) -> Graphic {
	match content {
		Some(content) => paint_with_placement(content, paint, has_transform.clone(), transform.clone()),
		None => paint,
	}
}

/// Blurs the input graphics, whether vector shapes, images, or text.
///
/// A radius mask varies the blur across the content, such as along a gradient fading from sharp to blurry.
#[node_macro::node(category("Raster: Filter"), icon("NodeBlur"), path(blending_nodes::effects), version(3))]
fn blur<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to blur.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	// No radius mask, or one drawing nothing, leaves the empty default out of the row, blurring the whole content evenly, and one lines up with where the content lies now
	let radius_mask = single_graphic(radius_mask);
	let operation = |content: Option<&Item<T>>| EffectOperation::Blur {
		radius_mask: (radius_mask.clone())
			.map(|radius_mask| linked_to_content(radius_mask, content.map(placement_of).unwrap_or_default()))
			.unwrap_or_default(),
		radius: *radius.element(),
		box_blur: *box_blur.element(),
		gamma: *gamma.element(),
	};
	apply_effect(&ctx, content, operation, pipeline)
}

/// Casts a soft shadow of the input graphics' silhouette beneath them.
#[node_macro::node(category("Raster: Effect"), icon("NodeDropShadow"), path(blending_nodes::effects), version(2))]
fn drop_shadow<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content casting the shadow.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::DropShadow {
		color: *color.element(),
		blend_mode: *blend_mode.element(),
		angle: *angle.element(),
		distance: *distance.element(),
		spread: *spread.element(),
		size: *size.element(),
		contour: contour.into_element(),
		knockout: *knockout.element(),
	};
	apply_effect(&ctx, content, |_| operation.clone(), pipeline)
}

/// Casts a soft shadow inward from the edges of the input graphics, as if they were cut out of the surface.
#[node_macro::node(category("Raster: Effect"), icon("NodeInnerShadow"), path(blending_nodes::effects), version(2))]
fn inner_shadow<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content the shadow falls inside.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::InnerShadow {
		color: *color.element(),
		blend_mode: *blend_mode.element(),
		angle: *angle.element(),
		distance: *distance.element(),
		choke: *choke.element(),
		size: *size.element(),
		contour: contour.into_element(),
	};
	apply_effect(&ctx, content, |_| operation.clone(), pipeline)
}

/// A glow's color or gradient paint, without the wire envelope's attributes, which would nest it as a group.
fn glow_paint(paint: Item<Graphic>) -> Graphic {
	paint.into_element()
}

/// Places a gradient without a transform across the content's bounds in its own space, or by the node's explicit transform, as the Fill node does.
/// Other paints, images among them, are drawn where they're placed in the content's own space.
fn paint_with_placement<T: BoundingBox>(content: &Item<T>, paint: Graphic, has_transform: Item<bool>, transform: Item<DAffine2>) -> Graphic {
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
		let [min, mut max] = match T::bounding_box_in_item(content, DAffine2::IDENTITY, false, false) {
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

/// Surrounds the input graphics with a soft glow of their silhouette.
#[node_macro::node(category("Raster: Effect"), icon("NodeOuterGlow"), path(blending_nodes::effects), version(3))]
fn outer_glow<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to glow around.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::OuterGlow {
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
	};
	apply_effect(&ctx, content, |_| operation.clone(), pipeline)
}

/// Glows inward from the edges of the input graphics, or outward from their center.
#[node_macro::node(category("Raster: Effect"), icon("NodeInnerGlow"), path(blending_nodes::effects), version(3))]
fn inner_glow<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to glow within.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::InnerGlow {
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
	};
	apply_effect(&ctx, content, |_| operation.clone(), pipeline)
}

/// Shades the inside of the input graphics with soft, glossy bands that follow their shape.
#[node_macro::node(category("Raster: Effect"), icon("NodeSatin"), path(blending_nodes::effects), version(2))]
fn satin<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to shade.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = EffectOperation::Satin {
		color: *color.element(),
		blend_mode: *blend_mode.element(),
		angle: *angle.element(),
		distance: *distance.element(),
		size: *size.element(),
		invert: *invert.element(),
		contour: contour.into_element(),
	};
	apply_effect(&ctx, content, |_| operation.clone(), pipeline)
}

/// Paints a band along the edge of the input graphics, outside, inside, or centered on it.
#[node_macro::node(category("Raster: Effect"), icon("NodeOutline"), path(blending_nodes::effects), version(4))]
fn outline<T: ApplyEffect + BoundingBox>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to outline.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	// Stamped even with no paint, which draws nothing, so whether the content has effects doesn't depend on a value
	let operation = |content: Option<&Item<T>>| EffectOperation::Outline {
		paint: placed_paint(content, glow_paint(paint.clone()), &_has_transform, &_transform),
		blend_mode: *blend_mode.element(),
		weight: *weight.element(),
		align: *align.element(),
		contour_gradient: *contour_gradient.element(),
	};
	apply_effect(&ctx, content, operation, pipeline)
}

/// Raises the input graphics into a lit relief, with highlights on the slopes facing the light and shadows on those facing away.
#[node_macro::node(name("Bevel & Emboss"), category("Raster: Effect"), icon("NodeBevelAndEmboss"), path(blending_nodes::effects), version(3))]
fn bevel_and_emboss<T: ApplyEffect + BoundingBox>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to raise.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let operation = |content: Option<&Item<T>>| EffectOperation::BevelAndEmboss {
		style: *style.element(),
		technique: *technique.element(),
		depth: *depth.element(),
		direction: *direction.element(),
		size: *size.element(),
		soften: *soften.element(),
		angle: *angle.element(),
		altitude: *altitude.element(),
		highlight_color: *highlight_color.element(),
		highlight_blend_mode: *highlight_blend_mode.element(),
		shadow_color: *shadow_color.element(),
		shadow_blend_mode: *shadow_blend_mode.element(),
		texture: placed_paint(content, glow_paint(texture.clone()), &_has_texture_transform, &_texture_transform),
		texture_depth: *texture_depth.element(),
		slope_range: *slope_range.element(),
		gloss_antialiased: *gloss_antialiased.element(),
		slope_antialiased: *slope_antialiased.element(),
		gloss_contour: gloss_contour.element().clone(),
		slope_contour: slope_contour.element().clone(),
	};
	apply_effect(&ctx, content, operation, pipeline)
}

/// Paints over the input graphics within their shape, mixing the paint with their colors by a blend mode.
#[node_macro::node(category("Raster: Effect"), icon("NodeColorOverlay"), path(blending_nodes::effects), version(3))]
fn paint_overlay<T: ApplyEffect + BoundingBox>(
	_: impl Ctx,
	/// The content to paint over.
	#[implementations(Raster<CPU>, Graphic, Vector, Raster<GPU>, Color, Gradient, String)]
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	let (blend_mode, opacity) = (blend_mode.into_element(), opacity.into_element());

	// The paint is the element alone, since the wire envelope's attributes would nest it as a group
	Ok(match paint.into_element() {
		Graphic::None(_) | Graphic::NoneList(_) => content,
		// A solid paint mixes the same into every pixel, as an adjustment
		Graphic::Color(color) => {
			let color = *color.element();
			T::apply_adjustment(content, Adjustment::ColorOverlay { color, blend_mode, opacity }, pipeline.element())?
		}
		paint => {
			let paint = paint_with_placement(&content, paint, _has_transform, _transform);
			T::apply_effect(content, EffectOperation::PaintOverlay { paint, blend_mode, opacity }, pipeline.element())?
		}
	})
}

/// The graphics on a wire as one graphic, or `None` if they draw nothing, like an unconnected input.
fn single_graphic(graphics: List<Graphic>) -> Option<Graphic> {
	let graphic = match graphics.len() {
		0 => return None,
		// A lone graphic keeps whatever its wire put on its envelope, like a transform or opacity, by nesting within it
		1 => {
			let item = graphics.clone_item(0)?;
			let enveloped = item.attributes().iter_any().next().is_some();
			match enveloped {
				true => Graphic::Graphic(Box::new(item)),
				false => item.into_element(),
			}
		}
		_ => Graphic::GraphicList(graphics),
	};
	(!matches!(graphic, Graphic::None(_) | Graphic::NoneList(_))).then_some(graphic)
}

/// Hides the input graphics where the mask graphic is dark or transparent, showing them where it is white or opaque.
///
/// A mask applied before shadows and glows shapes them, and one applied after them hides them as well.
#[node_macro::node(category("Graphic"), icon("NodeMask"), path(blending_nodes::masks), version(2))]
fn mask<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to mask.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
	/// The graphics that show the content by their brightness or opacity, together as one.
	///
	/// The mask moves with the content when it is transformed afterward.
	#[expose]
	mask: List<Graphic>,
	/// Whether the mask's luminance or its alpha shows the content.
	mode: Item<MaskMode>,
	/// How fully the mask hides the content, so at 50% the parts it hides show at half strength.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	density: Item<f64>,
	/// How far the mask's edges are softened.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..250)]
	feather: Item<f64>,
	/// Shows the content where the mask would hide it, and hides it where the mask would show it.
	invert: Item<bool>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	// No mask leaves the content as it is
	let Some(mask) = single_graphic(mask) else {
		return content.eval(&OwnedContextImpl::from(ctx).into_context());
	};

	// Lined up with where the content lies now, to move with it
	let operation = |content: Option<&Item<T>>| EffectOperation::Mask {
		mask: linked_to_content(mask.clone(), content.map(placement_of).unwrap_or_default()),
		mode: *mode.element(),
		density: *density.element(),
		feather: *feather.element(),
		invert: *invert.element(),
	};
	apply_effect(&ctx, content, operation, pipeline)
}

/// Softens the edges of the input graphics inward, fading them out to nothing at their outlines.
///
/// The fade follows the outlines around curves and corners, and parts thinner than the distance fade away entirely.
#[node_macro::node(category("Raster: Filter"), path(blending_nodes::masks))]
fn feather<T: ApplyEffect>(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The content to feather.
	#[implementations(
		Context -> Item<Raster<CPU>>,
		Context -> Item<Graphic>,
		Context -> Item<Vector>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<String>,
	)]
	content: impl Node<Context<'static>, Output = Item<T>>,
	/// How far in from the edges the fade reaches full strength.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..100)]
	#[default(10.)]
	distance: Item<f64>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<T>, Interrupt> {
	apply_effect(&ctx, content, |_| EffectOperation::Feather { distance: *distance.element() }, pipeline)
}

/// Uploads an image to the GPU and carries out its effects into the pixels, at the image's own resolution, for what comes next to run on the GPU right away.
#[node_macro::node(category("Raster"), icon("NodeUploadTexture"))]
fn eager(
	_: impl Ctx,
	/// The image to upload, with any effects it carries.
	image: Item<Raster<CPU>>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<Raster<GPU>>, Interrupt> {
	Ok(upload_raster(image, pipeline.element())?)
}

/// The `input_adapter` row uploading a CPU raster wire for an input that only takes GPU rasters, by the same steps as the Eager node.
/// The upload is kept until the wire carries other pixels or effects, so it's made once however often the consuming node runs.
#[node_macro::node(category("_Adapters"), skip_impl)]
fn upload_item(_: impl Ctx, value: Item<Raster<CPU>>, pipeline: Item<WgpuPipelineCache>, #[data] cache: Arc<Mutex<Option<(u64, Item<Raster<GPU>>)>>>) -> Result<Item<Raster<GPU>>, Interrupt> {
	Ok(uploaded(cache, &value, || upload_raster(value.clone(), pipeline.element()))?)
}

/// The `List` counterpart of `upload_item`.
#[node_macro::node(category("_Adapters"), skip_impl)]
fn upload_list(_: impl Ctx, value: List<Raster<CPU>>, pipeline: Item<WgpuPipelineCache>, #[data] cache: Arc<Mutex<Option<(u64, List<Raster<GPU>>)>>>) -> Result<List<Raster<GPU>>, Interrupt> {
	let upload = || value.clone().into_iter().map(|item| upload_raster(item, pipeline.element())).collect::<Result<List<_>, _>>();
	Ok(uploaded(cache, &value, upload)?)
}

/// The `input_adapter` row passing a GPU raster wire through, taking the pipeline only since every row under one identifier takes the same inputs.
#[node_macro::node(category("_Adapters"), skip_impl)]
fn pass_raster<'i, T: 'i + Send>(_: impl Ctx, value: T, _pipeline: Item<WgpuPipelineCache>) -> T {
	value
}

/// The result of `upload` for `source`, reusing the last one if it was for the same pixels and effects.
fn uploaded<S: CacheHash, T: Clone>(cache: &Mutex<Option<(u64, T)>>, source: &S, upload: impl FnOnce() -> Result<T, NodeError>) -> Result<T, NodeError> {
	let mut hasher = DefaultHasher::new();
	source.cache_hash(&mut hasher);
	let hash = hasher.finish();

	let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
	if let Some((_, result)) = cache.as_ref().filter(|(cached_hash, _)| *cached_hash == hash) {
		return Ok(result.clone());
	}

	let result = upload()?;
	*cache = Some((hash, result.clone()));
	Ok(result)
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::ATTR_TRANSFORM;
	use core_types::Node;
	use core_types::context::OwnedContextImpl;
	use core_types::list::ATTR_EFFECTS;
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::poll::Poll;
	use core_types::transform::Footprint;
	use core_types::value::PrecomputedItemNode;
	use glam::{DAffine2, DVec2, UVec2};
	use graphic_types::Effects;
	use graphic_types::raster_types::{Image, Storage};
	use wgpu_executor::WgpuExecutor;
	use wgpu_executor::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;

	/// A hard black shadow two document pixels to the right, which reaches a pixel farther for the falloff a softer one would have.
	fn shadow() -> EffectOperation {
		EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Normal,
			angle: 180.,
			distance: 2.,
			spread: 0.,
			size: 0.,
			contour: TransferCurve::default(),
			knockout: true,
		}
	}

	#[test]
	fn a_cpu_raster_is_stamped_and_a_gpu_raster_carried_out() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			let cpu = Raster::new_cpu(Image::new(4, 4, Color::WHITE));
			let gpu: Raster<GPU> = cpu.clone().convert(Footprint::DEFAULT, executor.clone());
			let transform = DAffine2::from_scale(DVec2::splat(4.));

			// The CPU raster keeps its pixels and carries the effect
			let stamped = Raster::<CPU>::apply_effect(Item::new_from_element(cpu).with_attribute(ATTR_TRANSFORM, transform), shadow(), &pipeline).unwrap();
			assert_eq!(stamped.attribute::<Effects>(ATTR_EFFECTS).map(Effects::len), Some(1));
			assert_eq!((stamped.element().width, stamped.element().height), (4, 4));

			// The GPU raster grows by the three pixels the shadow reaches to each side and grows its coverage to hold them, keeping its transform
			let carried_out = Raster::<GPU>::apply_effect(Item::new_from_element(gpu).with_attribute(ATTR_TRANSFORM, transform), shadow(), &pipeline).unwrap();
			assert!(carried_out.attribute::<Effects>(ATTR_EFFECTS).is_none());
			assert_eq!(carried_out.element().size(), UVec2::splat(10));
			let item_transform: DAffine2 = carried_out.attribute_cloned_or_default(ATTR_TRANSFORM);
			assert_eq!(item_transform, transform);
			let placement = item_transform * carried_out.element().coverage();
			assert_eq!(placement.transform_point2(DVec2::ZERO), DVec2::splat(-3.));
			assert_eq!(placement.transform_point2(DVec2::ONE), DVec2::splat(7.));
		});
	}

	/// The color of the raster's pixel at a point in the document, through its transform and coverage, or transparent outside its pixels.
	async fn color_at(item: &Item<Raster<GPU>>, point: DVec2, executor: &WgpuExecutor) -> Color {
		let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
		let placement = transform * item.element().coverage();
		let raster: Raster<CPU> = item.element().clone().convert(Footprint::DEFAULT, executor.clone()).await;

		let pixel = (DAffine2::from_scale(DVec2::new(raster.width as f64, raster.height as f64)) * placement.inverse())
			.transform_point2(point)
			.floor();
		if pixel.x < 0. || pixel.y < 0. || pixel.x >= raster.width as f64 || pixel.y >= raster.height as f64 {
			return Color::TRANSPARENT;
		}
		raster.data[(pixel.y as u32 * raster.width + pixel.x as u32) as usize]
	}

	fn assert_color(actual: Color, expected: Color) {
		let channels = |color: Color| [color.r(), color.g(), color.b(), color.a()];
		let close = channels(actual).into_iter().zip(channels(expected)).all(|(actual, expected)| (actual - expected).abs() < 0.01);
		assert!(close, "{actual:?} should be {expected:?}");
	}

	#[test]
	fn carrying_out_effects_keeps_the_transform_and_the_pixels_in_place() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			let gpu: Raster<GPU> = Raster::new_cpu(Image::new(4, 4, Color::WHITE)).convert(Footprint::DEFAULT, executor.clone());
			let transform = DAffine2::from_translation(DVec2::new(10., 20.)) * DAffine2::from_scale(DVec2::splat(4.));

			let carried_out = Raster::<GPU>::apply_effect(Item::new_from_element(gpu).with_attribute(ATTR_TRANSFORM, transform), shadow(), &pipeline).unwrap();

			assert_eq!(carried_out.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM), transform);
			assert_ne!(carried_out.element().coverage(), DAffine2::IDENTITY);
			// The content stays over [10, 14] and its shadow reaches two document pixels to the right of it
			assert_color(color_at(&carried_out, DVec2::new(12.5, 22.5), &executor).await, Color::WHITE);
			assert_color(color_at(&carried_out, DVec2::new(15.5, 22.5), &executor).await, Color::BLACK);
			assert_color(color_at(&carried_out, DVec2::new(9.5, 22.5), &executor).await, Color::TRANSPARENT);
		});
	}

	#[test]
	fn effects_measure_and_place_through_a_rasters_coverage() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// The pixels cover the middle of the item's unit square, the document area [2, 6], at one pixel per document pixel where the transform alone would suggest two per pixel
			let coverage = DAffine2::from_translation(DVec2::splat(0.25)) * DAffine2::from_scale(DVec2::splat(0.5));
			let transform = DAffine2::from_scale(DVec2::splat(8.));
			let gpu: Raster<GPU> = Raster::new_cpu(Image::new(4, 4, Color::WHITE)).convert(Footprint::DEFAULT, executor.clone());
			let item = Item::new_from_element(gpu.with_coverage(coverage)).with_attribute(ATTR_TRANSFORM, transform);

			let carried_out = Raster::<GPU>::apply_effect(item, shadow(), &pipeline).unwrap();

			assert_eq!(carried_out.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM), transform);
			assert_eq!(carried_out.element().size(), UVec2::splat(10));
			assert_color(color_at(&carried_out, DVec2::new(3.5, 4.5), &executor).await, Color::WHITE);
			// The two document pixel offset lands the shadow over [4, 8], which it would only half reach if measured through the transform alone
			assert_color(color_at(&carried_out, DVec2::new(7.5, 4.5), &executor).await, Color::BLACK);
			assert_color(color_at(&carried_out, DVec2::new(1.5, 4.5), &executor).await, Color::TRANSPARENT);
		});
	}

	#[test]
	fn adjusting_a_raster_follows_its_earlier_effects_and_stays_stamped_until_uploaded() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// A white square in the middle of a transparent image, placed one pixel per document unit, then blurred
			let mut image = Image::new(20, 20, Color::TRANSPARENT);
			for y in 5..15 {
				for x in 5..15 {
					image.data[y * 20 + x] = Color::WHITE;
				}
			}
			let transform = DAffine2::from_scale(DVec2::splat(20.));
			let item = Item::new_from_element(Raster::new_cpu(image)).with_attribute(ATTR_TRANSFORM, transform);
			let blurred = Raster::<CPU>::apply_effect(
				item,
				EffectOperation::Blur {
					radius_mask: Default::default(),
					radius: 1.,
					box_blur: false,
					gamma: false,
				},
				&pipeline,
			)
			.unwrap();

			// The pixels wait for the stamps, with the adjustment after the blur
			let adjusted = Raster::<CPU>::apply_adjustment(blurred, Adjustment::MakeOpaque { strength: 100. }, &pipeline).unwrap();
			assert_eq!(adjusted.attribute::<Effects>(ATTR_EFFECTS).map(Effects::len), Some(2));
			assert_eq!(adjusted.element().data[0], Color::TRANSPARENT);

			// Just outside the square, the blur's faint white becomes opaque white, where making it opaque first would have blurred in black
			let uploaded = super::eager((), adjusted, Item::new_from_element(pipeline.clone())).unwrap();
			assert_color(color_at(&uploaded, DVec2::new(4.5, 10.5), &executor).await, Color::WHITE);
		});
	}

	#[test]
	fn a_gpu_raster_is_adjusted_at_once_in_place_of_a_stamp() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			let coverage = DAffine2::from_translation(DVec2::splat(0.25)) * DAffine2::from_scale(DVec2::splat(0.5));
			let gpu: Raster<GPU> = Raster::new_cpu(Image::new(2, 2, Color::WHITE)).convert(Footprint::DEFAULT, executor.clone());
			let item = Item::new_from_element(gpu.with_coverage(coverage)).with_attribute(ATTR_OPACITY_FILL, 0.5_f64);

			let adjusted = Raster::<GPU>::apply_adjustment(item, Adjustment::Invert, &pipeline).unwrap();
			assert!(adjusted.attribute::<Effects>(ATTR_EFFECTS).is_none());
			assert_eq!(adjusted.element().coverage(), coverage, "the pixels stay where they were");
			assert_eq!(adjusted.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.), 0.5, "the fill stays for the render");
			let raster: Raster<CPU> = adjusted.into_element().convert(Footprint::DEFAULT, executor.clone()).await;
			assert_color(raster.data[0], Color::BLACK);
		});
	}

	/// Content following the view, like a noise pattern: a raster over whatever footprint it's evaluated with, white where the document lies left of the origin.
	struct LeftHalfPlane(WgpuExecutor);

	impl Node<Context<'static>> for LeftHalfPlane {
		type Output = Item<Raster<GPU>>;
		fn eval(&self, context: &Context<'static>) -> Poll<Item<Raster<GPU>>> {
			let footprint = *context.try_footprint().expect("evaluated over a view");
			let to_document = footprint.transform.inverse();
			let size = footprint.resolution;
			let white = |x: u32, y: u32| to_document.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)).x < 0.;
			let data = (0..size.y)
				.flat_map(|y| (0..size.x).map(move |x| if white(x, y) { Color::WHITE } else { Color::TRANSPARENT }))
				.collect();
			let image = Image { width: size.x, height: size.y, data };

			let raster: Raster<GPU> = Raster::new_cpu(image).convert(Footprint::DEFAULT, self.0.clone());
			Poll::Final(Item::new_from_element(raster).with_attribute(ATTR_TRANSFORM, to_document * DAffine2::from_scale(size.as_dvec2())))
		}
	}

	/// The view of the document from `min` to `max` at `density` pixels to a document pixel.
	fn view(min: DVec2, max: DVec2, density: f64) -> Footprint {
		Footprint {
			transform: DAffine2::from_scale(DVec2::splat(density)) * DAffine2::from_translation(-min),
			resolution: ((max - min) * density).round().as_uvec2(),
			..Footprint::DEFAULT
		}
	}

	/// A red glow hardened by its spread, reaching `size` document pixels from the content's edge.
	fn hard_glow(size: f64) -> EffectOperation {
		EffectOperation::OuterGlow {
			color: Graphic::from(Color::RED),
			blend_mode: BlendMode::Normal,
			technique: GlowTechnique::Softer,
			spread: 100.,
			size,
			range: 100.,
			contour: TransferCurve::default(),
			noise: 0.,
			jitter: 0.,
			seed: 0,
		}
	}

	#[test]
	fn content_just_past_the_view_casts_into_it() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// The content lies wholly left of the view, which its glow reaches four document pixels into
			let content = LeftHalfPlane(executor.clone());
			let status = core_types::Status::new();
			let context = OwnedContextImpl::default().with_footprint(view(DVec2::ZERO, DVec2::splat(16.), 1.)).into_context();
			let glow = hard_glow(4.);
			let glowing = Raster::<GPU>::apply_effect_to(&context, LazyInput::new(&content, &status, 0), &|_| glow.clone(), &pipeline).unwrap();

			assert_color(color_at(&glowing, DVec2::new(1.5, 8.5), &executor).await, Color::RED);
			assert_color(color_at(&glowing, DVec2::new(3.5, 8.5), &executor).await, Color::RED);
			assert_color(color_at(&glowing, DVec2::new(6.5, 8.5), &executor).await, Color::TRANSPARENT);
		});
	}

	#[test]
	fn a_view_is_resolved_at_its_own_resolution_from_coarser_content_around_it() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// A view of the glow's hard edge four document pixels right of the content, at 64 pixels to a document pixel,
			// and the content around it as far as the glow reaches at 8, as a view too large to hold at full resolution is resolved
			let content = LeftHalfPlane(executor.clone());
			let (min, max) = (DVec2::new(3.5, 0.), DVec2::new(4.5, 1.));
			let context = |footprint: Footprint| OwnedContextImpl::default().with_footprint(footprint).into_context();
			let mut fine = content.eval(&context(view(min, max, 64.))).value().unwrap();
			let coarse = content.eval(&context(view(min - 5., max + 5., 8.))).value().unwrap();
			stamp_effect(&mut fine, Effect::new(&hard_glow(4.)));

			let resolved = resolve_raster_effects(fine, &coarse, &pipeline).unwrap();
			assert!(resolved.attribute::<Effects>(ATTR_EFFECTS).is_none());
			assert_eq!(resolved.element().size(), UVec2::splat(64), "only the view, at its own resolution");

			// The edge lies where the glow ends, within a coarse pixel, and sharp across the fine ones
			assert_color(color_at(&resolved, DVec2::new(3.8, 0.5), &executor).await, Color::RED);
			assert_color(color_at(&resolved, DVec2::new(4.2, 0.5), &executor).await, Color::TRANSPARENT);
			let raster: Raster<CPU> = resolved.element().clone().convert(Footprint::DEFAULT, executor.clone()).await;
			let partial = (0..64).filter(|&x| (0.02..0.98).contains(&raster.data[(32 * 64 + x) as usize].a())).count();
			assert!(partial <= 2, "the edge spreads over {partial} pixels");
		});
	}

	#[test]
	fn a_long_motion_blur_is_resolved_along_its_line() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// A view four document pixels right of the content's edge at 64 pixels to a document pixel, and the content around it as far as the blur reaches at 8
			let content = LeftHalfPlane(executor.clone());
			let (min, max) = (DVec2::new(3.5, 0.), DVec2::new(4.5, 1.));
			let context = |footprint: Footprint| OwnedContextImpl::default().with_footprint(footprint).into_context();
			let mut fine = content.eval(&context(view(min, max, 64.))).value().unwrap();
			let coarse = content.eval(&context(view(min - 12., max + 12., 8.))).value().unwrap();
			let motion_blur = EffectOperation::MotionBlur {
				angle: 0.,
				distance: 20.,
				gamma: false,
			};
			stamp_effect(&mut fine, Effect::new(&motion_blur));

			let resolved = resolve_raster_effects(fine, &coarse, &pipeline).unwrap();
			assert_eq!(resolved.element().size(), UVec2::splat(64), "only the view, at its own resolution");

			// Smeared 20 document pixels along x, the edge fades evenly across them, by a twentieth for each document pixel from it
			let raster: Raster<CPU> = resolved.element().clone().convert(Footprint::DEFAULT, executor.clone()).await;
			for x in 0..64 {
				let expected = (10. - (min.x + (x as f64 + 0.5) / 64.)) / 20.;
				let alpha = raster.data[(32 * 64 + x) as usize].a() as f64;
				assert!((alpha - expected).abs() < 2. / 255., "{alpha} at pixel {x}, rather than {expected}");
			}
		});
	}

	#[test]
	fn paint_overlay_multiplies_a_color_into_the_content() {
		let image_color = Color::from_rgbaf32_unchecked(0.7, 0.6, 0.5, 0.4);

		let result = super::paint_overlay(
			(),
			Item::new_from_element(image_color),
			Item::new_from_element(Graphic::from(Color::GREEN)),
			BlendMode::Multiply.into(),
			100_f64.into(),
			Item::default(),
			Item::default(),
			Item::default(),
		);

		// Multiplying by green keeps only the green channel, and the content keeps its own alpha
		assert_eq!(result.unwrap().into_element(), Color::from_rgbaf32_unchecked(0., image_color.g(), 0., image_color.a()));
	}

	#[test]
	fn the_input_adapter_uploads_a_raster_once_until_its_pixels_or_effects_change() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);
			let pipeline = Item::new_from_element(pipeline);

			let cache = Default::default();
			let upload = |item: &Item<Raster<CPU>>| super::upload_item((), &cache, item.clone(), pipeline.clone()).unwrap();

			let plain = Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::WHITE)));
			let first = upload(&plain);
			assert_eq!(upload(&plain).element().texture(), first.element().texture(), "the same pixels stay uploaded");

			// Stamps carried out before anything reads the pixels, leaving none behind
			let inverted = Raster::<CPU>::apply_adjustment(plain, Adjustment::Invert, pipeline.element()).unwrap();
			let second = upload(&inverted);
			assert_ne!(second.element().texture(), first.element().texture(), "other effects are uploaded anew");
			assert!(second.attribute::<Effects>(ATTR_EFFECTS).is_none());
			let raster: Raster<CPU> = second.into_element().convert(Footprint::DEFAULT, executor.clone()).await;
			assert_color(raster.data[0], Color::BLACK);
		});
	}

	#[test]
	fn the_input_adapter_keeps_its_upload_when_the_footprint_changes() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			let raster = Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::WHITE)));
			let adapter = UploadItemNode::new(PrecomputedItemNode::new(raster), PrecomputedItemNode::new(Item::new_from_element(pipeline)));

			let upload_under = |translation: DVec2| {
				let footprint = Footprint {
					transform: DAffine2::from_translation(translation),
					..Footprint::DEFAULT
				};
				let context = OwnedContextImpl::default().with_footprint(footprint).into_context();
				let Poll::Final(uploaded) = adapter.eval(&context) else {
					panic!("the upload should finish at once")
				};
				uploaded
			};

			let first = upload_under(DVec2::ZERO);
			let panned = upload_under(DVec2::new(500., -300.));
			assert_eq!(panned.element().texture(), first.element().texture(), "panning shouldn't upload the raster again");
		});
	}
}
