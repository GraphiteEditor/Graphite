mod consts;
mod convert;
mod kernel;
mod pipeline;
mod region;
mod render;
mod stroke;

use brush_types::BrushCache;
use core_types::list::{ATTR_COLOR, ATTR_DIAMETER, ATTR_FLOW, ATTR_HARDNESS, Item, List};
use core_types::{ATTR_TRANSFORM, Ctx, ExtractFootprint};
use glam::DAffine2;
use graphic_types::Graphic;
use pipeline::{BasicBrushPipeline, BasicBrushPipelineArgs};
use raster_types::{GPU, Raster};
use wgpu_executor::{WgpuExecutor, WgpuPipelineCache, WgpuPipelineError};

/// Paints brush strokes, as bundled by **Brush Strokes** nodes, into an image rendered at the resolution of the current view so they stay sharp as you zoom in.
#[node_macro::node(category("Raster"), icon("NodeBasicBrush"))]
fn basic_brush(
	ctx: impl Ctx + ExtractFootprint,
	/// The brush strokes to paint, including those nested in groups, each with its own color, diameter, hardness, and flow. Any other graphics are ignored.
	strokes: List<Graphic>,
	#[widget(ParsedWidgetOverride::Hidden)] _cache: Item<BrushCache>,
	#[scope(basic_brush_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<List<Raster<GPU>>, WgpuPipelineError> {
	let (cache, pipeline) = (_cache.into_element(), pipeline.into_element());
	let mut stack = vec![strokes.into_iter()];
	let mut strokes = Vec::new();
	while let Some(top) = stack.last_mut() {
		let Some(item) = top.next() else {
			stack.pop();
			continue;
		};
		let color = item.attribute_cloned_or(ATTR_COLOR, crate::DEFAULT_COLOR);
		let diameter = item.attribute_cloned_or(ATTR_DIAMETER, crate::DEFAULT_DIAMETER);
		let hardness = item.attribute_cloned_or(ATTR_HARDNESS, crate::DEFAULT_HARDNESS / 100.);
		let flow = item.attribute_cloned_or(ATTR_FLOW, crate::DEFAULT_FLOW / 100.);
		match item.into_element() {
			Graphic::StrokeList(list) => strokes.extend(
				list.into_iter()
					.map(Item::into_element)
					.filter(|stroke| !stroke.is_empty() && stroke.is_valid())
					.map(|stroke| stroke::StyledStroke {
						color,
						diameter,
						hardness,
						flow,
						stroke,
					}),
			),
			Graphic::Graphic(item) => stack.push(List::new_from_item(*item).into_iter()),
			Graphic::GraphicList(nested) => stack.push(nested.into_iter()),
			_ => {}
		}
	}

	let mut logical_bounds = None;
	for stroke in &strokes {
		stroke::union(&mut logical_bounds, stroke::bounds(stroke, 1.));
	}
	let logical_transform = logical_bounds.as_ref().map_or(DAffine2::IDENTITY, |bounds| bounds.to_transform());

	let args = BasicBrushPipelineArgs {
		footprint: *ctx.footprint(),
		strokes: &strokes,
		cache: &cache,
	};
	let Some((texture, transform)) = pipeline.run::<BasicBrushPipeline>(&args)? else {
		return Ok(if logical_bounds.is_some() {
			List::new_from_item(Item::<Raster<GPU>>::default().with_attribute(ATTR_TRANSFORM, logical_transform))
		} else {
			List::new()
		});
	};
	let raster = Raster::<GPU>::new_gpu(texture).with_coverage(logical_transform.inverse() * transform);
	Ok(List::new_from_item(Item::new_from_element(raster).with_attribute(ATTR_TRANSFORM, logical_transform)))
}

#[node_macro::node(transient, inject_scope)]
fn basic_brush_pipeline(
	_ctx: impl Ctx,
	#[scope(ProtoNodeIdentifier::new("graphene_std::platform_application_io::WgpuExecutorNode"))] executor: Item<WgpuExecutor>,
	#[data] pipeline: WgpuPipelineCache,
) -> Item<WgpuPipelineCache> {
	executor.into_element().pipeline_init::<BasicBrushPipeline>(pipeline);
	Item::new_from_element(pipeline.clone())
}
