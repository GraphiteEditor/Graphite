//! The Blend If node, which composites its content over what lies beneath it, given as its primary input, by the levels of both.

use crate::platform_application_io::try_wgpu_executor;
use blending_nodes::backdrop::content_item;
use core_types::blending::BlendMode;
use core_types::bounds::{BoundingBox, RenderBoundingBox};
use core_types::list::{ATTR_EDITOR_LAYER_PATH, ATTR_GRADIENT_HUE_DIRECTION, ATTR_GRADIENT_INTERPOLATION, ATTR_GRADIENT_SPACE, Item, List, NodeIdPath};
use core_types::transform::Footprint;
use core_types::{ATTR_BLEND_MODE, ATTR_EFFECTS, ATTR_OPACITY_FILL, ATTR_TRANSFORM, Color, Ctx, ExtractFootprint, NodeError};
use glam::{DAffine2, DVec2};
use graphic_types::blend_if::{BlendIfRanges, BlendRange, ChannelRanges};
use graphic_types::raster_types::{GPU, Raster};
use graphic_types::{BlendIfChannel, Effects, Graphic};
use raster_kernels::blend_if::BlendIfComposite;
use raster_nodes::raster_kernel::{raster_kernel_pipeline, run_raster_kernel};
use rendering::{Render, RenderParams};
use vector_types::{Gradient, GradientHueDirection, GradientInterpolation, GradientSettings, GradientSpace};
use wgpu_executor::shader_runtime::raster_kernel_runtime::RasterKernelInput;
use wgpu_executor::{WgpuExecutor, WgpuPipelineCache};

/// The most pixels across either side the content's composite is rendered at, beyond which it renders coarser.
const MAX_COMPOSITE_SIDE: f64 = 8192.;

/// Shows the content only where the levels of its own colors, and those of what lies beneath it, fall within ranges, fading it out across each range's falloffs.
/// The gray, red, green, and blue channels' ranges all apply together.
///
/// What lies beneath is the primary input, so used as a layer it reads the stack below it. It outputs that stack with the content composited over it by the ranges, blending by the content's blend mode.
#[node_macro::node(category("Graphic"), path(blending_nodes::blend_if), inspector("blend_if_inspector"), version(2))]
fn blend_if(
	ctx: impl Ctx + ExtractFootprint,
	/// What lies beneath the content, which the content composites over and the underlying ranges read the levels of.
	backdrop: List<Graphic>,
	/// The content that will be composited when rendering.
	#[expose]
	content: List<Graphic>,
	/// Hides the content where its gray level falls below this, fading it in from here to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	content_falloff_start: Item<f64>,
	/// Shows the content fully where its gray level is at least this, up to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	content_range_start: Item<f64>,
	/// Shows the content fully where its gray level is at most this, down to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	content_range_end: Item<f64>,
	/// Hides the content where its gray level rises above this, fading it in from here to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the gray level of what lies beneath it falls below this, fading it in from here to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the gray level of what lies beneath it is at least this, up to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the gray level of what lies beneath it is at most this, down to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the gray level of what lies beneath it rises above this, fading it in from here to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	underlying_falloff_end: Item<f64>,
	/// Hides the content where its red level falls below this, fading it in from here to the range start.
	#[name("(Red) Content Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_content_falloff_start: Item<f64>,
	/// Shows the content fully where its red level is at least this, up to the range end.
	#[name("(Red) Content Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_content_range_start: Item<f64>,
	/// Shows the content fully where its red level is at most this, down to the range start.
	#[name("(Red) Content Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_content_range_end: Item<f64>,
	/// Hides the content where its red level rises above this, fading it in from here to the range end.
	#[name("(Red) Content Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the red level of what lies beneath it falls below this, fading it in from here to the range start.
	#[name("(Red) Underlying Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the red level of what lies beneath it is at least this, up to the range end.
	#[name("(Red) Underlying Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the red level of what lies beneath it is at most this, down to the range start.
	#[name("(Red) Underlying Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the red level of what lies beneath it rises above this, fading it in from here to the range end.
	#[name("(Red) Underlying Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_underlying_falloff_end: Item<f64>,
	/// Hides the content where its green level falls below this, fading it in from here to the range start.
	#[name("(Green) Content Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_content_falloff_start: Item<f64>,
	/// Shows the content fully where its green level is at least this, up to the range end.
	#[name("(Green) Content Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_content_range_start: Item<f64>,
	/// Shows the content fully where its green level is at most this, down to the range start.
	#[name("(Green) Content Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_content_range_end: Item<f64>,
	/// Hides the content where its green level rises above this, fading it in from here to the range end.
	#[name("(Green) Content Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the green level of what lies beneath it falls below this, fading it in from here to the range start.
	#[name("(Green) Underlying Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the green level of what lies beneath it is at least this, up to the range end.
	#[name("(Green) Underlying Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the green level of what lies beneath it is at most this, down to the range start.
	#[name("(Green) Underlying Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the green level of what lies beneath it rises above this, fading it in from here to the range end.
	#[name("(Green) Underlying Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_underlying_falloff_end: Item<f64>,
	/// Hides the content where its blue level falls below this, fading it in from here to the range start.
	#[name("(Blue) Content Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_content_falloff_start: Item<f64>,
	/// Shows the content fully where its blue level is at least this, up to the range end.
	#[name("(Blue) Content Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_content_range_start: Item<f64>,
	/// Shows the content fully where its blue level is at most this, down to the range start.
	#[name("(Blue) Content Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_content_range_end: Item<f64>,
	/// Hides the content where its blue level rises above this, fading it in from here to the range end.
	#[name("(Blue) Content Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the blue level of what lies beneath it falls below this, fading it in from here to the range start.
	#[name("(Blue) Underlying Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the blue level of what lies beneath it is at least this, up to the range end.
	#[name("(Blue) Underlying Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the blue level of what lies beneath it is at most this, down to the range start.
	#[name("(Blue) Underlying Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the blue level of what lies beneath it rises above this, fading it in from here to the range end.
	#[name("(Blue) Underlying Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_underlying_falloff_end: Item<f64>,
	/// Which channel's ranges are shown for editing.
	_channel: Item<BlendIfChannel>,
	#[scope(try_wgpu_executor::IDENTIFIER)] executor: Item<Option<WgpuExecutor>>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<List<Graphic>, NodeError> {
	let range = |falloff_start: Item<f64>, range_start: Item<f64>, range_end: Item<f64>, falloff_end: Item<f64>| BlendRange {
		falloff_start: falloff_start.into_element(),
		range_start: range_start.into_element(),
		range_end: range_end.into_element(),
		falloff_end: falloff_end.into_element(),
	};
	let ranges = BlendIfRanges {
		content: ChannelRanges {
			gray: range(content_falloff_start, content_range_start, content_range_end, content_falloff_end),
			red: range(red_content_falloff_start, red_content_range_start, red_content_range_end, red_content_falloff_end),
			green: range(green_content_falloff_start, green_content_range_start, green_content_range_end, green_content_falloff_end),
			blue: range(blue_content_falloff_start, blue_content_range_start, blue_content_range_end, blue_content_falloff_end),
		},
		underlying: ChannelRanges {
			gray: range(underlying_falloff_start, underlying_range_start, underlying_range_end, underlying_falloff_end),
			red: range(red_underlying_falloff_start, red_underlying_range_start, red_underlying_range_end, red_underlying_falloff_end),
			green: range(green_underlying_falloff_start, green_underlying_range_start, green_underlying_range_end, green_underlying_falloff_end),
			blue: range(blue_underlying_falloff_start, blue_underlying_range_start, blue_underlying_range_end, blue_underlying_falloff_end),
		},
	};

	let mut stack = backdrop;
	let Some(content) = content_item(content) else { return Ok(stack) };

	// Ranges showing every level change nothing, and content-only ranges fade a color or gradient by its own stops, keeping it native to every renderer
	if ranges.content.show_everything() && ranges.underlying.show_everything() {
		stack.push(content);
		return Ok(stack);
	}
	if ranges.underlying.show_everything()
		&& let Some(faded) = faded_by_its_levels(&content, &ranges.content)
	{
		stack.push(faded);
		return Ok(stack);
	}

	// Without a view to render the composite in, or a GPU to render it on, the content composites as it is
	let (Some(footprint), Some(executor)) = (ctx.try_footprint().copied(), executor.into_element()) else {
		stack.push(content);
		return Ok(stack);
	};
	match composite(&stack, &content, &ranges, footprint, &executor, pipeline.element())? {
		Some(composited) => stack.push(composited),
		None => {}
	}
	Ok(stack)
}

/// The content composited over the `stack` beneath it by the `ranges` within the view of the `footprint`, as a GPU raster the content's layer draws normally over the stack,
/// or `None` where none of the content lies in view.
fn composite(
	stack: &List<Graphic>,
	content: &Item<Graphic>,
	ranges: &BlendIfRanges,
	footprint: Footprint,
	executor: &WgpuExecutor,
	pipeline: &WgpuPipelineCache,
) -> Result<Option<Item<Graphic>>, NodeError> {
	// The view in the document's space, which the composite covers where the content (and how far its effects reach) lies
	if footprint.transform.matrix2.determinant() == 0. {
		return Ok(None);
	}
	let to_document = footprint.transform.inverse();
	let resolution = footprint.resolution.as_dvec2();
	let corners = [DVec2::ZERO, DVec2::new(resolution.x, 0.), DVec2::new(0., resolution.y), resolution].map(|corner| to_document.transform_point2(corner));
	let view = [corners.into_iter().reduce(DVec2::min).unwrap_or_default(), corners.into_iter().reduce(DVec2::max).unwrap_or_default()];
	let reach = content.attribute::<Effects>(ATTR_EFFECTS).map_or(0., Effects::reach);
	let [min, max] = match content.bounding_box(DAffine2::IDENTITY, true) {
		RenderBoundingBox::Rectangle([min, max]) => [(min - DVec2::splat(reach)).max(view[0]), (max + DVec2::splat(reach)).min(view[1])],
		RenderBoundingBox::Infinite => view,
		RenderBoundingBox::None => return Ok(None),
	};
	let size = max - min;
	if !(size.x > 0. && size.y > 0.) {
		return Ok(None);
	}

	// At the view's resolution, coarser past the largest texture the composite renders
	let scale = footprint.transform.matrix2.determinant().abs().sqrt();
	let scale = scale.min(MAX_COMPOSITE_SIDE / size.max_element());
	let pixels = (size * scale).ceil().max(DVec2::ONE).as_uvec2();
	let view_transform = DAffine2::from_scale(pixels.as_dvec2() / size) * DAffine2::from_translation(-min);
	let render_params = RenderParams {
		footprint: Footprint {
			transform: view_transform,
			resolution: pixels,
			..footprint
		},
		render_output_type: rendering::RenderOutputType::Vello,
		for_export: true,
		..Default::default()
	};
	let render = |graphic: &List<Graphic>| -> Result<Raster<GPU>, NodeError> {
		let texture = executor
			.render_vello_raster(pixels, view_transform, &mut |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &render_params))
			.map_err(NodeError::new)?;
		Ok(Raster::new_gpu(texture))
	};

	// The content draws normally into its own render, its blend mode and a fill moving it toward that mode's neutral color left to the composite
	let blend_mode: BlendMode = content.attribute_cloned_or_default(ATTR_BLEND_MODE);
	let fill = content.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.).clamp(0., 1.);
	let mut drawn = content.clone();
	drawn.remove_attribute::<BlendMode>(ATTR_BLEND_MODE);
	let strength = match blend_mode.fill_moves_layer_toward_neutral() {
		true => {
			drawn.remove_attribute::<f64>(ATTR_OPACITY_FILL);
			fill as f32
		}
		false => 1.,
	};
	let content_raster = render(&List::new_from_item(drawn))?;
	let backdrop_raster = render(stack)?;

	let kernel = BlendIfComposite {
		ranges: *ranges,
		blend_mode,
		strength,
	};
	let inputs = [&content_raster, &backdrop_raster].map(|raster| RasterKernelInput {
		raster,
		output_to_texel: DAffine2::IDENTITY,
	});
	let composited = run_raster_kernel(&kernel, inputs.into(), pixels, pipeline)?;

	// The composite belongs to the content's layer, covering the area it was rendered across
	let mut item = Item::new_from_element(Graphic::from(
		Item::new_from_element(composited).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale_angle_translation(size, 0., min)),
	));
	if let Some(layer_path) = content.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH).cloned() {
		item.set_attribute(ATTR_EDITOR_LAYER_PATH, layer_path);
	}
	Ok(Some(item))
}

/// The content faded by the `ranges` of its own levels where it's a color or a gradient, each color or stretch of the ramp by its own levels, or `None` for other content.
fn faded_by_its_levels(content: &Item<Graphic>, ranges: &ChannelRanges) -> Option<Item<Graphic>> {
	let fade = |color: Color| {
		let [red, green, blue, _] = color.to_gamma_srgb_channels();
		color.with_alpha(color.a() * ranges.weight([red, green, blue].map(f64::from)) as f32)
	};
	// Each channel's state (hidden, partly shown, or shown) is a digit in base 3, which the ramp is cut at wherever it changes
	let region = |color: Color| {
		let [red, green, blue, _] = color.to_gamma_srgb_channels();
		(ranges.channel_weights([red, green, blue].map(f64::from)).into_iter()).fold(0_u32, |region, weight| region * 3 + u32::from(weight > 0.) + u32::from(weight >= 1.))
	};
	let fade_gradient = |item: &mut Item<Gradient>| {
		let settings = GradientSettings::from_item_attributes(item);
		let faded = match settings.interpolation {
			GradientInterpolation::Stepped => item.element().map_colors(|color| fade(*color)),
			_ => {
				item.set_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma);
				item.set_attribute(ATTR_GRADIENT_INTERPOLATION, GradientInterpolation::Linear);
				item.set_attribute(ATTR_GRADIENT_HUE_DIRECTION, GradientHueDirection::default());
				item.element().map_ramp_by_regions(settings, fade, region)
			}
		};
		*item.element_mut() = faded;
	};

	// Effects carried out on the content's pixels would read it before the fade, so content with any draws through the composite
	let has_effects = |effects: Option<&Effects>| effects.is_some_and(|effects| !effects.changes_nothing());
	if has_effects(content.attribute::<Effects>(ATTR_EFFECTS)) {
		return None;
	}

	let mut faded = content.clone();
	match faded.element_mut() {
		Graphic::Color(item) if !has_effects(item.attribute::<Effects>(ATTR_EFFECTS)) => *item.element_mut() = fade(*item.element()),
		Graphic::ColorList(list) if (0..list.len()).all(|index| !has_effects(list.attribute::<Effects>(ATTR_EFFECTS, index))) => {
			list.iter_element_values_mut().for_each(|color| *color = fade(*color));
		}
		Graphic::Gradient(item) if !has_effects(item.attribute::<Effects>(ATTR_EFFECTS)) => fade_gradient(item),
		_ => return None,
	}
	Some(faded)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Ranges showing only the content lighter than half gray.
	fn lighter_than_half() -> ChannelRanges {
		let mut ranges = ChannelRanges::default();
		(ranges.gray.falloff_start, ranges.gray.range_start) = (50., 50.);
		ranges
	}

	#[test]
	fn content_only_ranges_fade_colors_and_gradient_stops_by_their_own_levels() {
		let ranges = lighter_than_half();
		let colors = |item: &Item<Graphic>| match item.element() {
			Graphic::ColorList(list) => list.iter_element_values().copied().collect::<Vec<_>>(),
			_ => panic!("a list of colors"),
		};

		let content = Item::new_from_element(Graphic::from([Color::BLACK, Color::WHITE].into_iter().map(Item::new_from_element).collect::<List<Color>>()));
		let faded = faded_by_its_levels(&content, &ranges).expect("colors fade by their own levels");
		assert_eq!(colors(&faded), [Color::BLACK.with_alpha(0.), Color::WHITE]);

		// A gradient from black to white is cut off where it crosses half gray, keeping its light half
		let gradient = Item::new_from_element(Graphic::Gradient(Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]))));
		let faded = faded_by_its_levels(&gradient, &ranges).expect("a gradient fades along its ramp");
		let Graphic::Gradient(faded) = faded.element() else { panic!("a gradient") };
		let settings = GradientSettings::from_item_attributes(faded);
		let evaluator = faded.element().evaluator(settings);
		assert_eq!(evaluator.evaluate(0.2).a(), 0., "the dark part is hidden");
		assert_eq!(evaluator.evaluate(0.8).a(), 1., "the light part shows");

		// Content of any other kind is composited with what lies beneath instead
		let raster = Item::new_from_element(Graphic::from(Item::new_from_element(graphic_types::raster_types::Raster::new_cpu(
			graphic_types::raster_types::Image::new(1, 1, Color::WHITE),
		))));
		assert!(faded_by_its_levels(&raster, &ranges).is_none());
	}

	#[test]
	fn the_composite_shows_the_content_where_what_lies_beneath_falls_within_its_range() {
		use core_types::ops::ConvertAsync;
		use graphic_types::raster_types::CPU;
		use wgpu_executor::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;

		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// Red content over what lies beneath, in a view of 4 by 4 pixels, shown only where that is darker than 40%
			let footprint = Footprint {
				resolution: glam::UVec2::splat(4),
				..Default::default()
			};
			let mut ranges = BlendIfRanges::default();
			(ranges.underlying.gray.range_end, ranges.underlying.gray.falloff_end) = (40., 40.);
			let red = Item::new_from_element(Graphic::from(Color::RED));
			let composite_over = |beneath: Color| {
				let stack = List::new_from_element(Graphic::from(beneath));
				composite(&stack, &red, &ranges, footprint, &executor, &pipeline).unwrap().expect("the content lies in view")
			};
			let pixels = async |item: Item<Graphic>| -> Vec<Color> {
				let Graphic::RasterGPU(raster) = item.element() else { panic!("the composite is a GPU raster") };
				let raster: Raster<CPU> = raster.element().clone().convert(Footprint::DEFAULT, executor.clone()).await;
				raster.data().data.clone()
			};

			let over_black = pixels(composite_over(Color::BLACK)).await;
			assert!(over_black.iter().all(|pixel| (pixel.to_vec4() - Color::RED.to_vec4()).abs().max_element() < 2e-3), "{over_black:?}");
			let over_white = pixels(composite_over(Color::WHITE)).await;
			assert!(over_white.iter().all(|pixel| pixel.a() == 0.), "{over_white:?}");
		});
	}
}
