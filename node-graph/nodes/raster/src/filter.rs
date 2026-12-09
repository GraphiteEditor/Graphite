use crate::gpu_params;
use crate::raster_kernel::{RasterKernel, Wgsl, raster_kernel_pipeline, run_raster_kernel};
use core_types::Interrupt;
use core_types::context::Ctx;
use core_types::list::Item;
use glam::DAffine2;
use raster_types::{GPU, Raster, Storage};
use wgpu_executor::WgpuPipelineCache;
use wgpu_executor::shader_runtime::raster_kernel_runtime::RasterKernelInput;

/// Applies a median filter to reduce noise while preserving edges.
#[node_macro::node(category("Raster: Filter"), icon("NodeMedianFilter"), memoize)]
fn median_filter(
	_: impl Ctx,
	/// The image to be filtered.
	image_frame: Item<Raster<GPU>>,
	/// The radius of the filter kernel. Larger values remove more noise but may blur fine details.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..50)]
	radius: Item<f64>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<Raster<GPU>>, Interrupt> {
	let radius = *radius.element();

	// TODO: Scale the radius through the footprint so it acts as the document-space length its Pixels unit promises, with a
	// window that varies continuously rather than snapping to whole source pixels
	if radius < 0.5 || image_frame.element().is_empty() {
		return Ok(image_frame);
	}

	let (image, attributes) = image_frame.into_parts();
	let size = image.size();
	let kernel = MedianWindow {
		radius: (radius as u32).min(size.max_element()),
	};
	let input = RasterKernelInput {
		raster: &image,
		output_to_texel: DAffine2::IDENTITY,
	};
	let filtered_image = run_raster_kernel(&kernel, vec![input], size, pipeline.element())?;

	Ok(Item::from_parts(filtered_image.with_coverage(image.coverage()), attributes))
}

gpu_params! {
	#[derive(Clone)]
	struct MedianWindow {
		radius: u32,
	}
}

impl RasterKernel for MedianWindow {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/median_filter.wgsl"))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::transform::Footprint;
	use raster_types::{CPU, Image};
	use wgpu_executor::WgpuExecutor;
	use wgpu_executor::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;

	async fn median_of_row(executor: &WgpuExecutor, pipeline: &WgpuPipelineCache, values: &[f32], radius: f64) -> Vec<f32> {
		let data = values.iter().map(|&value| Color::from_rgbaf32_unchecked(value, value, value, 1.)).collect();
		let image = Image {
			width: values.len() as u32,
			height: 1,
			data,
		};
		let gpu: Raster<GPU> = Raster::<CPU>::new_cpu(image).convert(Footprint::DEFAULT, executor.clone());

		let filtered = median_filter((), Item::new_from_element(gpu), radius.into(), Item::new_from_element(pipeline.clone())).unwrap();
		let raster: Raster<CPU> = filtered.into_element().convert(Footprint::DEFAULT, executor.clone()).await;
		raster.data.iter().map(|color| color.r()).collect()
	}

	// Both the small window's ranking and the wider window's digit by digit search, which every backend must compile, WebGL2's GLSL ES 3.0 included
	#[test]
	fn median_picks_the_middle_value_of_each_window() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			let small = median_of_row(&executor, &pipeline, &[0.1, 0.9, 0.5], 1.).await;
			assert!((small[1] - 0.5).abs() < 1e-3, "{small:?}");

			let wide = median_of_row(&executor, &pipeline, &[0.2, 0.8, 0.4, 0.6, 0.1], 2.).await;
			assert!((wide[0] - 0.4).abs() < 1e-3 && (wide[2] - 0.4).abs() < 1e-3, "{wide:?}");
		});
	}
}
