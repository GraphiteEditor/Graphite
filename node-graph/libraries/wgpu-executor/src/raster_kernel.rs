//! Runs the kernels of the `raster-kernels` crate on GPU rasters.

use crate::shader_runtime::raster_kernel_runtime::{RasterKernelArgs, RasterKernelInput, RasterKernelRuntime};
use crate::{RASTER_FORMAT, WgpuExecutor, WgpuPipelineCache, WgpuTextureFormat};
use core_types::ATTR_TRANSFORM;
use core_types::NodeError;
use core_types::list::Item;
use glam::{DAffine2, DMat2, DVec2, UVec2};
use graphic_types::Adjustment;
use graphic_types::generator::GeneratorPattern;
use raster_kernels::adjustments::{AdjustmentVisitor, visit_kernel};
use raster_kernels::blur::{BlurHalve, BlurHorizontal, BlurPass, BlurShape, BlurSpace, BlurUpsample, BlurVertical, MAX_BLUR_REACH, blur_extent};
use raster_kernels::generators::visit_generator_kernel;
use raster_kernels::{GpuParams, MapColor, RasterKernel, RasterKernelVisitor, ToGpuParams, map_color_module, raster_kernel_module};
use raster_types::{GPU, ImageError, Raster, Storage};
use std::any::{TypeId, type_name};

/// The format of intermediate rasters a [`RasterKernel::FILTERED`] kernel reads, half-float precision but filterable on WebGL2 unlike [`RASTER_FORMAT`].
pub const FILTERABLE_FORMAT: WgpuTextureFormat = WgpuTextureFormat::Rgba16Float;

fn run<K: ToGpuParams + 'static>(
	kernel: &K,
	wgsl: fn() -> String,
	filtered: bool,
	inputs: Vec<RasterKernelInput<'_>>,
	output_size: UVec2,
	output_format: WgpuTextureFormat,
	pipeline: &WgpuPipelineCache,
) -> Result<Raster<GPU>, NodeError> {
	let gpu_params = kernel.to_params();
	let mut params = Vec::new();
	gpu_params.write(&mut params);
	let args = RasterKernelArgs {
		kernel: TypeId::of::<K>(),
		label: type_name::<K>(),
		wgsl,
		params,
		inputs,
		lookups: gpu_params.lookups(),
		filtered,
		output_size,
		output_format,
	};
	if let Some(executor) = pipeline.executor() {
		let limit = executor.context().device.limits().max_texture_dimension_2d;
		if output_size.max_element() > limit {
			return Err(ImageError::TooLarge {
				width: output_size.x,
				height: output_size.y,
			}
			.into());
		}
	}
	Ok(pipeline.run::<RasterKernelRuntime>(&args)?)
}

fn raster_format(pipeline: &WgpuPipelineCache) -> WgpuTextureFormat {
	pipeline.executor().map_or(RASTER_FORMAT, WgpuExecutor::raster_format)
}

/// Runs `kernel` on its inputs, each placed by the affine from output pixel coordinates to its texel coordinates, into a raster of `output_size`.
pub fn run_raster_kernel<K: RasterKernel>(kernel: &K, inputs: Vec<RasterKernelInput<'_>>, output_size: UVec2, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	run_raster_kernel_with_format(kernel, inputs, output_size, raster_format(pipeline), pipeline)
}

/// Runs `kernel` like [`run_raster_kernel`] into a texture of `output_format` instead of the executor's raster format, such as a [`FILTERABLE_FORMAT`] intermediate a [`RasterKernel::FILTERED`] kernel can read.
pub fn run_raster_kernel_with_format<K: RasterKernel>(
	kernel: &K,
	inputs: Vec<RasterKernelInput<'_>>,
	output_size: UVec2,
	output_format: WgpuTextureFormat,
	pipeline: &WgpuPipelineCache,
) -> Result<Raster<GPU>, NodeError> {
	assert_eq!(inputs.len(), K::INPUTS, "{} takes {} inputs", type_name::<K>(), K::INPUTS);
	run(kernel, raster_kernel_module::<K>, K::FILTERED, inputs, output_size, output_format, pipeline)
}

/// Runs a [`MapColor`] on each pixel of `raster`, into a raster of its size.
pub fn map_raster<K: MapColor>(kernel: &K, raster: &Raster<GPU>, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	if raster.is_empty() {
		return Ok(raster.clone());
	}

	let input = RasterKernelInput {
		raster,
		output_to_texel: DAffine2::IDENTITY,
	};
	run(kernel, map_color_module::<K>, false, vec![input], raster.size(), raster_format(pipeline), pipeline).map(|mapped| mapped.with_coverage(raster.coverage()))
}

/// Carries out `adjustment` on each pixel of `raster` with its kernel.
pub fn adjust_raster(adjustment: &Adjustment, raster: Raster<GPU>, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	struct AdjustRaster<'a> {
		raster: Raster<GPU>,
		pipeline: &'a WgpuPipelineCache,
	}

	impl AdjustmentVisitor for AdjustRaster<'_> {
		type Output = Result<Raster<GPU>, NodeError>;

		fn visit<K: MapColor>(self, kernel: &K) -> Self::Output {
			map_raster(kernel, &self.raster, self.pipeline)
		}

		fn unchanged(self) -> Self::Output {
			Ok(self.raster)
		}
	}

	visit_kernel(adjustment, AdjustRaster { raster, pipeline })
}

/// Renders `pattern` across `area` of its own space, from its minimum to its maximum corner, into a raster of `size` pixels.
pub fn render_generator(pattern: &GeneratorPattern, area: [DVec2; 2], size: UVec2, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	struct RenderGenerator<'a> {
		size: UVec2,
		pipeline: &'a WgpuPipelineCache,
	}

	impl RasterKernelVisitor for RenderGenerator<'_> {
		type Output = Result<Raster<GPU>, NodeError>;

		fn visit<K: RasterKernel>(self, kernel: &K) -> Self::Output {
			run_raster_kernel(kernel, Vec::new(), self.size, self.pipeline)
		}
	}

	visit_generator_kernel(pattern, area, size, RenderGenerator { size, pipeline })
}

/// The kernel input of a raster the output pixels line up with.
fn unplaced_input(raster: &Raster<GPU>) -> Vec<RasterKernelInput<'_>> {
	vec![RasterKernelInput {
		raster,
		output_to_texel: DAffine2::IDENTITY,
	}]
}

/// Blurs `raster` with a Gaussian of standard deviation `radius`, or a box of half width `radius`, in pixels, reading and writing its colors in `space`.
///
/// Each pass sums premultiplied colors into an intermediate of the raster format, and a kernel reaching past [`MAX_BLUR_REACH`] runs on the image halved
/// until it fits, weighing each halved texel by how much of the image it covers, then is scaled back up along a Catmull-Rom spline.
/// Both keep the full precision and a slope changing smoothly across the halved texels, which what's lit by the slope of a wide blur, like a bevel, shows.
pub fn blur_raster(raster: &Raster<GPU>, radius: f64, box_blur: bool, space: BlurSpace, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	blur_raster_shaped(raster, radius, BlurShape::of_box(box_blur), space, pipeline)
}

/// Blurs a raster like [`blur_raster`], weighing the texels around each one by `shape`.
pub fn blur_raster_shaped(raster: &Raster<GPU>, radius: f64, shape: BlurShape, space: BlurSpace, pipeline: &WgpuPipelineCache) -> Result<Raster<GPU>, NodeError> {
	if radius < 0.1 || raster.is_empty() {
		return Ok(raster.clone());
	}

	let size = raster.size();
	let full_size = size.as_ivec2().to_array();

	let mut levels = 0;
	while blur_extent(radius, shape, 1 << levels).1 > MAX_BLUR_REACH {
		levels += 1;
	}
	let level_size = |level: u32| size.map(|side| side.div_ceil(1 << level));

	let mut source = raster.clone();
	for level in 1..=levels {
		let kernel = BlurHalve {
			space: if level == 1 { space } else { BlurSpace::Premultiplied },
			scale: 1 << (level - 1),
			full_size,
		};
		source = run_raster_kernel_with_format(&kernel, unplaced_input(&source), level_size(level), raster_format(pipeline), pipeline)?;
	}

	let (radius, reach) = blur_extent(radius, shape, 1 << levels);
	let pass = BlurPass {
		radius,
		reach,
		shape,
		space: if levels == 0 { space } else { BlurSpace::Premultiplied },
		scale: 1 << levels,
		full_size,
	};
	let horizontal = run_raster_kernel_with_format(&BlurHorizontal(pass.clone()), unplaced_input(&source), level_size(levels), raster_format(pipeline), pipeline)?;
	if levels == 0 {
		return run_raster_kernel(&BlurVertical(pass), unplaced_input(&horizontal), size, pipeline);
	}
	let vertical = run_raster_kernel_with_format(&BlurVertical(pass), unplaced_input(&horizontal), level_size(levels), raster_format(pipeline), pipeline)?;

	let upsample = BlurUpsample { scale: (1 << levels) as f32, space };
	run_raster_kernel(&upsample, unplaced_input(&vertical), size, pipeline)
}

/// The most pixels along each side of a [`union_frame`], which coarsens its grid to fit, within the texture size most WebGL2 devices support.
pub const MAX_FRAME_SIDE: u32 = 8192;

/// The output raster of a kernel over placed inputs.
pub struct KernelFrame {
	pub size: UVec2,
	/// The output item's transform, mapping the unit square onto the frame in document space.
	pub transform: DAffine2,
	/// For each input, the affine from output pixel coordinates to its texel coordinates.
	pub output_to_texel: Vec<DAffine2>,
}

impl KernelFrame {
	/// The frame of `size` pixels placed by `transform`, over `inputs` given as each raster's size and its invertible transform.
	pub fn new(size: UVec2, transform: DAffine2, inputs: &[(UVec2, DAffine2)]) -> Self {
		let output_to_document = transform * DAffine2::from_scale(1. / size.as_dvec2());
		let output_to_texel = inputs
			.iter()
			.map(|(input_size, input_transform)| DAffine2::from_scale(input_size.as_dvec2()) * input_transform.inverse() * output_to_document)
			.collect();
		Self { size, transform, output_to_texel }
	}

	/// The kernel inputs placing `rasters`, in the order of the frame's inputs.
	pub fn kernel_inputs<'a>(&self, rasters: &[&'a Raster<GPU>]) -> Vec<RasterKernelInput<'a>> {
		rasters
			.iter()
			.zip(&self.output_to_texel)
			.map(|(raster, output_to_texel)| RasterKernelInput {
				raster,
				output_to_texel: *output_to_texel,
			})
			.collect()
	}
}

/// A raster item's size in pixels and the placement of its pixels, its `ATTR_TRANSFORM` composed with its coverage, as [`union_frame`] and [`KernelFrame::new`] take each input.
pub fn raster_placement(raster: &Item<Raster<GPU>>) -> (UVec2, DAffine2) {
	let transform: DAffine2 = raster.attribute_cloned_or_default(ATTR_TRANSFORM);
	(raster.element().size(), transform * raster.element().coverage())
}

/// The frame covering the union of `inputs`, each a raster's size and transform, on the finest of their pixel grids.
///
/// The grid's axes follow the first input's, with the smallest pixel step along each that any input has, anchored at the first input's origin.
/// Each side is capped at [`MAX_FRAME_SIDE`] pixels. Empty inputs are ignored. `None` without a non-empty input or with a non-invertible one.
pub fn union_frame(inputs: &[(UVec2, DAffine2)]) -> Option<KernelFrame> {
	let placed = inputs.iter().copied().filter(|(size, _)| size.x > 0 && size.y > 0).collect::<Vec<_>>();
	let first = placed.first()?.1;
	if placed.iter().any(|(_, transform)| transform.matrix2.determinant() == 0.) {
		return None;
	}

	let axes = DMat2::from_cols(first.matrix2.x_axis.normalize(), first.matrix2.y_axis.normalize());
	let to_axes = axes.inverse();

	let corners = placed
		.iter()
		.flat_map(|(_, transform)| [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| to_axes * transform.transform_point2(corner)));
	let (min, max) = corners.fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(min, max), corner| (min.min(corner), max.max(corner)));

	let step = placed
		.iter()
		.map(|(size, transform)| {
			let to_texels = DMat2::from_diagonal(size.as_dvec2()) * transform.matrix2.inverse() * axes;
			1. / DVec2::new(to_texels.x_axis.length(), to_texels.y_axis.length())
		})
		.fold(DVec2::INFINITY, DVec2::min);

	let anchor = to_axes * first.translation;
	let start = anchor + ((min - anchor) / step + 1e-6).floor() * step;
	let end = anchor + ((max - anchor) / step - 1e-6).ceil() * step;
	let cells = ((end - start) / step).round().max(DVec2::ONE);

	let max_side = DVec2::splat(MAX_FRAME_SIDE as f64);
	let oversized = cells.cmpgt(max_side);
	let start = DVec2::select(oversized, min, start);
	let step = DVec2::select(oversized, (max - min) / max_side, step);
	let cells = cells.min(max_side);

	let transform = DAffine2::from_mat2_translation(axes * DMat2::from_diagonal(cells * step), axes * start);
	Some(KernelFrame::new(cells.as_uvec2(), transform, inputs))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::shader_runtime::raster_kernel_runtime::RasterKernelArgs;
	use core_types::Color;
	use core_types::blending::BlendMode;
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::transfer_curve::TransferCurve;
	use core_types::transform::Footprint;
	use graphene_resource::Resource;
	use graphic_types::adjustment::*;
	use graphic_types::generator::{
		CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, MandelbrotExterior, MandelbrotFractal, MandelbrotInterior, MandelbrotSettings, NoiseSettings, NoiseType,
	};
	use graphic_types::vector_types::{Gradient, GradientStop};
	use raster_kernels::adjustments::adjust_color;
	use raster_kernels::mandelbrot::{MandelbrotSetup, resolves_in_32_bits};
	use raster_types::{CPU, Image};

	fn levels_record(shadows: f64, midtones: f64, highlights: f64) -> LevelsRecord {
		LevelsRecord {
			shadows,
			midtones,
			highlights,
			output_minimums: 5.,
			output_maximums: 95.,
		}
	}

	fn hue_range(range_start: f64) -> HueRangeSettings {
		HueRangeSettings {
			sliders: HueSaturationSliders {
				hue: 20.,
				saturation: -30.,
				lightness: 10.,
			},
			falloff_start: range_start - 30.,
			range_start,
			range_end: range_start + 30.,
			falloff_end: range_start + 60.,
		}
	}

	/// One of each adjustment, with settings away from their defaults.
	fn adjustments() -> Vec<Adjustment> {
		let curve = TransferCurve::new(vec![DVec2::new(0., 0.1), DVec2::new(0.4, 0.6), DVec2::new(1., 0.9)]);
		let inks = SelectiveColorInks {
			cyan: 20.,
			magenta: -30.,
			yellow: 10.,
			black: 5.,
		};
		let shifts = ColorBalanceShifts {
			cyan_red: 30.,
			magenta_green: -20.,
			yellow_blue: 10.,
		};
		let gradient = Gradient::new([
			GradientStop {
				position: 0.,
				midpoint: 0.5,
				color: Color::BLUE,
			},
			GradientStop {
				position: 1.,
				midpoint: 0.5,
				color: Color::RED,
			},
		]);

		vec![
			Adjustment::Desaturate {
				method: DesaturateMethod::LightnessOkLab,
			},
			Adjustment::GammaCorrection { gamma: 1.8, inverse: false },
			Adjustment::MakeOpaque { strength: 100. },
			Adjustment::MakeOpaque { strength: 40. },
			Adjustment::BrightnessContrast {
				brightness: 40.,
				contrast: 30.,
				use_classic: false,
				classic_pivot: 127.,
			},
			Adjustment::BrightnessContrast {
				brightness: -30.,
				contrast: 20.,
				use_classic: true,
				classic_pivot: 127.,
			},
			Adjustment::Levels(Box::new(LevelsSettings {
				composite: levels_record(10., 1.3, 90.),
				red: levels_record(5., 0.8, 100.),
				green: levels_record(0., 1., 100.),
				blue: levels_record(0., 1.5, 80.),
				alpha: levels_record(0., 1., 100.),
			})),
			Adjustment::Curves(Box::new(CurvesSettings {
				composite: curve.clone(),
				red: curve.clone(),
				green: TransferCurve::new(Vec::new()),
				blue: curve.clone(),
				alpha: TransferCurve::new(Vec::new()),
			})),
			Adjustment::BlackAndWhite(BlackAndWhiteSettings {
				use_tint: true,
				tint: Color::from_rgbaf32_unchecked(0.9, 0.8, 0.6, 1.),
				reds: 40.,
				yellows: 60.,
				greens: 40.,
				cyans: 60.,
				blues: 20.,
				magentas: 80.,
			}),
			Adjustment::HueSaturation(Box::new(HueSaturationSettings {
				master: HueSaturationSliders {
					hue: 30.,
					saturation: 20.,
					lightness: -10.,
				},
				colorize: false,
				colorize_sliders: HueSaturationSliders {
					hue: 0.,
					saturation: 25.,
					lightness: 0.,
				},
				reds: hue_range(345.),
				yellows: hue_range(45.),
				greens: hue_range(105.),
				cyans: hue_range(165.),
				blues: hue_range(225.),
				magentas: hue_range(285.),
			})),
			Adjustment::Invert,
			Adjustment::Solarize,
			Adjustment::GradientMap {
				gradient: Item::new_from_element(gradient),
				reverse: true,
			},
			Adjustment::Vibrance { vibrance: 50., saturation: 20. },
			Adjustment::ChannelMixer(Box::new(ChannelMixerSettings {
				monochrome: false,
				monochrome_mix: ChannelMixerRow {
					red: 40.,
					green: 40.,
					blue: 20.,
					constant: 0.,
				},
				red: ChannelMixerRow {
					red: 80.,
					green: 20.,
					blue: 0.,
					constant: 5.,
				},
				green: ChannelMixerRow {
					red: 0.,
					green: 90.,
					blue: 10.,
					constant: 0.,
				},
				blue: ChannelMixerRow {
					red: 10.,
					green: 0.,
					blue: 100.,
					constant: -5.,
				},
			})),
			Adjustment::SelectiveColor(Box::new(SelectiveColorSettings {
				mode: RelativeAbsolute::Relative,
				reds: inks,
				yellows: inks,
				greens: inks,
				cyans: inks,
				blues: inks,
				magentas: inks,
				whites: inks,
				neutrals: inks,
				blacks: inks,
			})),
			Adjustment::Exposure {
				exposure: 0.5,
				offset: 0.02,
				gamma_correction: 1.2,
			},
			Adjustment::ColorBalance(ColorBalanceSettings {
				shadows: shifts,
				midtones: shifts,
				highlights: shifts,
				preserve_luminosity: true,
			}),
			Adjustment::PhotoFilter {
				color: Color::from_rgbaf32_unchecked(0.9, 0.5, 0.1, 1.),
				density: 40.,
				preserve_luminosity: true,
			},
			Adjustment::ColorLookup {
				lut_file: Resource::new(b"LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n0.9 0.8 0.7\n".to_vec()),
			},
			Adjustment::ColorOverlay {
				color: Color::from_rgbaf32_unchecked(0.2, 0.6, 0.4, 1.),
				blend_mode: BlendMode::Multiply,
				opacity: 60.,
			},
		]
	}

	/// Colors spread over the cube, kept away from the steps a threshold or posterize would land on.
	fn colors() -> Vec<Color> {
		let channel = |index: usize| 0.07 + 0.29 * index as f32;
		(0..64)
			.map(|index| Color::from_rgbaf32_unchecked(channel(index % 4), channel(index / 4 % 4), channel(index / 16), 0.6 + 0.1 * (index % 4) as f32))
			.collect()
	}

	#[test]
	fn each_adjustment_kernel_agrees_on_the_gpu_with_its_cpu_mapping() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			let colors = colors();
			let image: Raster<GPU> = Raster::new_cpu(Image {
				width: 8,
				height: 8,
				data: colors.clone(),
			})
			.convert(Footprint::DEFAULT, executor.clone());

			for adjustment in adjustments() {
				let adjusted = adjust_raster(&adjustment, image.clone(), &pipeline).unwrap();
				let adjusted: Raster<CPU> = adjusted.convert(Footprint::DEFAULT, executor.clone()).await;

				for (color, actual) in colors.iter().zip(&adjusted.data().data) {
					let expected = adjust_color(&adjustment, *color);
					let difference = (expected.to_vec4() - actual.to_vec4()).abs().max_element();
					assert!(difference < 0.01, "{}: {color:?} became {actual:?} on the GPU but {expected:?} on the CPU", adjustment.kind());
				}
			}
		});
	}

	#[test]
	fn every_blend_mode_overlays_alike_on_the_cpu_and_gpu() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// A row of grays from black to white, overlaid by colors across both halves of the modes splitting at middle gray, like Vivid Light,
			// with Hard Mix left out for its steep ramp where the channels sum to one
			let steps = 11;
			let backdrops: Vec<Color> = (0..steps)
				.map(|step| step as f32 / (steps - 1) as f32)
				.map(|value| Color::from_rgbaf32_unchecked(value, value, value, 1.))
				.collect();
			let image: Raster<GPU> = Raster::new_cpu(Image {
				width: steps,
				height: 1,
				data: backdrops.clone(),
			})
			.convert(Footprint::DEFAULT, executor.clone());

			let modes = BlendMode::list().into_iter().flatten().copied();
			for blend_mode in modes.filter(|blend_mode| *blend_mode != BlendMode::HardMix) {
				for source in [0., 0.1, 0.25, 0.4, 0.6, 0.75, 0.9, 1.] {
					let adjustment = Adjustment::ColorOverlay {
						color: Color::from_rgbaf32_unchecked(source, source * 0.8, source * 0.6, 1.),
						blend_mode,
						opacity: 100.,
					};
					let adjusted = adjust_raster(&adjustment, image.clone(), &pipeline).unwrap();
					let adjusted: Raster<CPU> = adjusted.convert(Footprint::DEFAULT, executor.clone()).await;

					for (color, actual) in backdrops.iter().zip(&adjusted.data().data) {
						let expected = adjust_color(&adjustment, *color);
						let difference = (expected.to_vec4() - actual.to_vec4()).abs().max_element();
						assert!(difference < 2e-3, "{blend_mode} of {source} over {color:?} gives {actual:?} on the GPU but {expected:?} on the CPU");
					}
				}
			}
		});
	}

	#[test]
	fn blend_if_shows_the_content_by_its_own_levels_and_those_beneath_it() {
		use graphic_types::blend_if::BlendIfRanges;
		use raster_kernels::blend_if::BlendIfComposite;

		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// Middle gray over black, white, nothing, and half gray, then white over white
			let gray = Color::from_gamma_srgb_channels(0.5, 0.5, 0.5, 1.);
			let half_gray = Color::from_gamma_srgb_channels(0.5, 0.5, 0.5, 1.);
			let content = [gray, gray, gray, gray, Color::WHITE];
			let backdrop = [Color::BLACK, Color::WHITE, Color::TRANSPARENT, half_gray, Color::WHITE];
			let upload = |colors: &[Color]| -> Raster<GPU> {
				Raster::new_cpu(Image {
					width: colors.len() as u32,
					height: 1,
					data: colors.to_vec(),
				})
				.convert(Footprint::DEFAULT, executor.clone())
			};
			let (content, backdrop) = (upload(&content), upload(&backdrop));

			// Shown where what lies beneath is lighter than 40% and the content darker than 60%
			let mut ranges = BlendIfRanges::default();
			(ranges.underlying.gray.falloff_start, ranges.underlying.gray.range_start) = (40., 40.);
			(ranges.content.gray.range_end, ranges.content.gray.falloff_end) = (60., 60.);
			let composite = |blend_mode: BlendMode| {
				let kernel = BlendIfComposite { ranges, blend_mode, strength: 1. };
				let inputs = [&content, &backdrop].map(|raster| RasterKernelInput {
					raster,
					output_to_texel: DAffine2::IDENTITY,
				});
				run_raster_kernel(&kernel, inputs.into(), content.size(), &pipeline).unwrap()
			};

			let normal: Raster<CPU> = composite(BlendMode::Normal).convert(Footprint::DEFAULT, executor.clone()).await;
			let alphas: Vec<f32> = normal.data().data.iter().map(|color| (color.a() * 100.).round() / 100.).collect();
			assert_eq!(
				alphas,
				[0., 1., 1., 1., 0.],
				"hidden over black, shown over white, nothing, and the gray, and hidden where the content is white"
			);
			let shown = normal.data().data[1];
			assert!(
				(shown.to_vec4() - gray.to_vec4()).abs().max_element() < 2e-3,
				"the content draws as it is in the normal mode: {shown:?}"
			);

			// The content blends by its mode where it shows, here multiplying the half gray beneath it
			let multiplied: Raster<CPU> = composite(BlendMode::Multiply).convert(Footprint::DEFAULT, executor.clone()).await;
			let [red, ..] = multiplied.data().data[3].to_gamma_srgb_channels();
			assert!((red - 0.25).abs() < 4e-3, "half gray multiplied by half gray: {red}");
		});
	}

	fn noise(seed: i64, noise_type: NoiseType, fractal_type: FractalType) -> GeneratorPattern {
		GeneratorPattern::Noise(NoiseSettings {
			seed,
			scale: 10.,
			noise_type,
			domain_warp_type: DomainWarpType::None,
			domain_warp_amplitude: 0.,
			fractal_type,
			fractal_octaves: 3,
			fractal_lacunarity: 2.,
			fractal_gain: 0.5,
			fractal_weighted_strength: 0.,
			fractal_ping_pong_strength: 2.,
			cellular_distance_function: CellularDistanceFunction::Euclidean,
			cellular_return_type: CellularReturnType::Nearest,
			cellular_jitter: 1.,
		})
	}

	/// The pattern rendered across `area` into `size` pixels, read back.
	async fn render(executor: &WgpuExecutor, pipeline: &WgpuPipelineCache, pattern: &GeneratorPattern, area: [DVec2; 2], size: u32) -> Vec<Color> {
		let raster = render_generator(pattern, area, UVec2::splat(size), pipeline).unwrap();
		let raster: Raster<CPU> = raster.convert(Footprint::DEFAULT, executor.clone()).await;
		raster.data().data.clone()
	}

	#[test]
	fn noise_values_show_as_the_gray_at_that_gamma_encoded_level() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// White noise spreads its values evenly from 0 to 1, so their gamma-encoded grays average to middle gray, rather than to its linear light
			let pattern = noise(3, NoiseType::WhiteNoise, FractalType::None);
			let pixels = render(&executor, &pipeline, &pattern, [DVec2::ZERO, DVec2::splat(64.)], 64).await;
			let mean = pixels.iter().map(|color| color.to_gamma_srgb_channels()[0]).sum::<f32>() / pixels.len() as f32;
			assert!((mean - 0.5).abs() < 0.03, "the grays average to {mean}");
			assert!(pixels.iter().all(|color| color.r() == color.g() && color.g() == color.b() && color.a() == 1.));
		});
	}

	#[test]
	fn renders_of_overlapping_areas_agree_where_they_overlap() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// One pixel per unit across 0 to 32, and again across 16 to 48, as two neighboring tiles of a render would sample it
			let pattern = noise(7, NoiseType::OpenSimplex2, FractalType::FBm);
			let whole = render(&executor, &pipeline, &pattern, [DVec2::ZERO, DVec2::splat(32.)], 32).await;
			let shifted = render(&executor, &pipeline, &pattern, [DVec2::splat(16.), DVec2::splat(48.)], 32).await;
			for y in 0..16 {
				for x in 0..16 {
					assert_eq!(whole[(y + 16) * 32 + x + 16], shifted[y * 32 + x]);
				}
			}
		});
	}

	#[test]
	fn white_noise_is_the_same_wherever_and_however_finely_it_is_sampled() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// Each unit cell keeps its value when sampled four times as finely
			let white_noise = |seed| noise(seed, NoiseType::WhiteNoise, FractalType::None);
			let area = [DVec2::ZERO, DVec2::splat(4.)];
			let coarse = render(&executor, &pipeline, &white_noise(3), area, 4).await;
			let fine = render(&executor, &pipeline, &white_noise(3), area, 16).await;
			for y in 0..16 {
				for x in 0..16 {
					assert_eq!(fine[y * 16 + x], coarse[(y / 4) * 4 + x / 4]);
				}
			}

			// The values spread across the whole range, and another seed gives others
			let luminances: Vec<f32> = coarse.iter().map(|color| color.r()).collect();
			assert!(luminances.iter().any(|&value| value < 0.5) && luminances.iter().any(|&value| value > 0.5));
			assert_ne!(render(&executor, &pipeline, &white_noise(4), area, 4).await, coarse);
		});
	}

	/// Translates `source` to the shading language of every backend, with the GLSL ES the web build's WebGL2 backend runs written for each entry point.
	fn translate(source: &str) {
		let module = naga::front::wgsl::parse_str(source).unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
		let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty())
			.validate(&module)
			.unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));

		// GLSL ES 3.0
		let options = naga::back::glsl::Options {
			version: naga::back::glsl::Version::Embedded { version: 300, is_webgl: true },
			..Default::default()
		};
		for (shader_stage, entry_point) in [(naga::ShaderStage::Vertex, "vertex"), (naga::ShaderStage::Fragment, "fragment")] {
			let pipeline_options = naga::back::glsl::PipelineOptions {
				shader_stage,
				entry_point: entry_point.to_string(),
				multiview: None,
			};
			let mut glsl = String::new();
			let written = naga::back::glsl::Writer::new(&mut glsl, &module, &info, &options, &pipeline_options, naga::proc::BoundsCheckPolicies::default()).and_then(|mut writer| writer.write());
			assert!(written.is_ok(), "the {entry_point} entry point doesn't translate to GLSL: {written:?}");
		}

		// HLSL, which Direct3D compiles natively and ANGLE's D3D11 backend compiles by way of GLSL
		let mut hlsl = String::new();
		let written = naga::back::hlsl::Writer::new(&mut hlsl, &Default::default(), &Default::default()).write(&module, &info, None);
		assert!(written.is_ok(), "the shader doesn't translate to HLSL: {written:?}");

		// MSL for Metal, without the bindings a pipeline's layout would map, and SPIR-V for Vulkan
		let options = naga::back::msl::Options {
			fake_missing_bindings: true,
			..Default::default()
		};
		let written = naga::back::msl::write_string(&module, &info, &options, &Default::default());
		assert!(written.is_ok(), "the shader doesn't translate to MSL: {:?}", written.err());

		let written = naga::back::spv::write_vec(&module, &info, &Default::default(), None);
		assert!(written.is_ok(), "the shader doesn't translate to SPIR-V: {:?}", written.err());
	}

	/// The whole shader module the kernel rendering `pattern` runs with, as the runtime compiles it.
	fn generator_shader_source(pattern: &GeneratorPattern) -> String {
		struct ShaderSource;

		impl RasterKernelVisitor for ShaderSource {
			type Output = String;

			fn visit<K: RasterKernel>(self, kernel: &K) -> String {
				let gpu_params = kernel.to_params();
				let mut params = Vec::new();
				gpu_params.write(&mut params);
				let args = RasterKernelArgs {
					kernel: TypeId::of::<K>(),
					label: type_name::<K>(),
					wgsl: raster_kernel_module::<K>,
					params: params.clone(),
					inputs: Vec::new(),
					lookups: gpu_params.lookups(),
					filtered: K::FILTERED,
					output_size: UVec2::ONE,
					output_format: crate::RASTER_FORMAT,
				};
				crate::shader_runtime::raster_kernel_runtime::shader_source(&args, crate::shader_runtime::raster_kernel_runtime::slots(params.len()))
			}
		}

		visit_generator_kernel(pattern, [DVec2::ZERO, DVec2::ONE], UVec2::ONE, ShaderSource)
	}

	// Each generator's module on its own, as a pipeline compiles it
	#[test]
	fn every_generator_shader_translates_for_every_backend() {
		let patterns = [
			noise(0, NoiseType::Perlin, FractalType::FBm),
			noise(0, NoiseType::WhiteNoise, FractalType::None),
			GeneratorPattern::Mandelbrot(MandelbrotSettings::default()),
		];
		for pattern in patterns {
			translate(&generator_shader_source(&pattern));
		}
	}

	/// The Mandelbrot `settings` rendered across `area` of the pattern's space into `size` by `size` pixels, and the CPU's samples at the same pixels' centers,
	/// following the same reference orbit, each as its gamma-encoded level.
	async fn mandelbrot_levels(executor: &WgpuExecutor, pipeline: &WgpuPipelineCache, settings: &MandelbrotSettings, area: [DVec2; 2], size: u32) -> (Vec<u8>, Vec<u8>) {
		let drawn = render(executor, pipeline, &GeneratorPattern::Mandelbrot(settings.clone()), area, size).await;
		let drawn = drawn.iter().map(|color| (color.to_gamma_srgb_channels()[0].clamp(0., 1.) * 255.).round() as u8).collect();

		let setup = MandelbrotSetup::new(settings);
		let plane_area = area.map(|point| setup.plane_point(point));
		let texel = ((plane_area[1] - plane_area[0]) / size as f64).min_element();
		let reference = setup.reference_orbit(plane_area, texel).filter(|reference| reference.values.len() >= 2);
		let interior_test = setup.has_interior_test() && resolves_in_32_bits(plane_area, texel);
		let pixel_size = (area[1] - area[0]) / size as f64;
		let sampled = (0..size * size)
			.map(|index| {
				let center = area[0] + (DVec2::new((index % size) as f64, (index / size) as f64) + 0.5) * pixel_size;
				let brightness = setup.sample(setup.plane_point(center), reference.as_ref(), interior_test);
				(brightness.clamp(0., 1.) * 255.).round() as u8
			})
			.collect();

		(drawn, sampled)
	}

	/// How many levels apart are by more than 2, and the most any are apart.
	fn level_differences(drawn: &[u8], sampled: &[u8]) -> (usize, u8) {
		let differences = drawn.iter().zip(sampled).map(|(drawn, sampled)| drawn.abs_diff(*sampled));
		(differences.clone().filter(|&difference| difference > 2).count(), differences.max().unwrap_or(0))
	}

	#[test]
	fn every_mandelbrot_setting_renders_on_the_gpu_like_on_the_cpu() {
		use core_types::choice_type::ChoiceTypeStatic;

		fn every<T: ChoiceTypeStatic + 'static>() -> impl Iterator<Item = T> {
			T::list().iter().flat_map(|section| section.iter().map(|(variant, _)| *variant))
		}

		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// A power-of-two scale, so the pixels compared line up at the power-of-two zooms below
			let scale = 1024.;

			// Each fractal, interior, and exterior, and every other setting away from its default
			let base = || MandelbrotSettings { scale, ..Default::default() };
			let variations = (every::<MandelbrotFractal>().map(|fractal| MandelbrotSettings { fractal, ..base() }))
				.chain(every::<MandelbrotExterior>().map(|exterior| MandelbrotSettings { exterior, ..base() }))
				.chain(every::<MandelbrotInterior>().map(|interior| MandelbrotSettings { interior, ..base() }))
				.chain([50., 100.].map(|mandelbrot_to_julia| MandelbrotSettings { mandelbrot_to_julia, ..base() }))
				.chain([3., 2.5].map(|power| MandelbrotSettings { power, ..base() }))
				.chain([32, 1000].map(|iterations| MandelbrotSettings { iterations, ..base() }))
				.chain([MandelbrotSettings {
					mandelbrot_to_julia: 100.,
					julia_slice: DVec2::new(0.285, 0.01),
					..base()
				}])
				.chain([0., 50.].map(|mandelbrot_to_julia| MandelbrotSettings {
					mandelbrot_slice: DVec2::new(0.3, -0.2),
					mandelbrot_to_julia,
					..base()
				}))
				.chain([MandelbrotExterior::Tendrils, MandelbrotExterior::Rays].map(|exterior| MandelbrotSettings { exterior, frequency: 2, ..base() }));

			// The plane from -2 to 2 across the pixels compared, where 32-bit rounding may tip points on the set's ragged edge into escaping at another iteration
			let area = [DVec2::splat(-2. * scale), DVec2::splat(2. * scale)];
			for settings in variations {
				let (drawn, sampled) = mandelbrot_levels(&executor, &pipeline, &settings, area, 64).await;
				let (mismatched, _) = level_differences(&drawn, &sampled);
				assert!(mismatched <= 120, "{mismatched} pixels differ from the CPU's samples with {settings:?}");
			}

			// Pixels 2^-28 of a unit of the plane across, too fine for 32-bit floats without a reference orbit, on the edge of the set's second largest bulb
			let corner = DVec2::new(-1.25 * scale, 0.);
			let (drawn, sampled) = mandelbrot_levels(&executor, &pipeline, &base(), [corner, corner + 64. * scale / 2_f64.powi(28)], 64).await;
			let (_, worst) = level_differences(&drawn, &sampled);
			assert!(worst <= 2, "deep zooms differ from the CPU's samples by up to {worst} levels");
		});
	}

	#[test]
	fn deep_mandelbrot_renders_follow_their_reference_orbits_like_the_cpu() {
		futures::executor::block_on(async {
			let Some(executor) = WgpuExecutor::new().await else { return };
			let pipeline = WgpuPipelineCache::default();
			executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

			// Pixels 2^-32 of a unit of the plane across, on the edges of the sets with powers of 2 and 2.5 at 256 iterations, and across the seam of the Tricorn's with a power of 2.5
			// on the negative real axis. Rounding, especially by Direct3D's transcendental functions, may tip a few points on the edges into escaping at another iteration.
			let views = [
				(MandelbrotFractal::ClassicMandelbrot, 2., DVec2::new(0.139_355_853_002_853_52, 0.613_550_669_256_420_2)),
				(MandelbrotFractal::ClassicMandelbrot, 2.5, DVec2::new(0.172_648_565_655_390_94, 0.688_459_272_724_629_5)),
				(MandelbrotFractal::Tricorn, 2.5, DVec2::new(-0.863_244_635_611_779_1, 0.)),
			];
			for (fractal, power, center) in views {
				let settings = MandelbrotSettings {
					fractal,
					power,
					scale: 1.,
					..Default::default()
				};
				let (pixels, texel) = (64, 2_f64.powi(-32));
				let corner = center - texel * (pixels / 2) as f64;
				let area = [corner, corner + texel * pixels as f64];

				let setup = MandelbrotSetup::new(&settings);
				assert!(
					setup.reference_orbit(area, texel).is_some_and(|reference| reference.values.len() >= 2),
					"{fractal:?} with a power of {power} has no reference orbit"
				);

				let (drawn, sampled) = mandelbrot_levels(&executor, &pipeline, &settings, area, pixels).await;
				let (mismatched, _) = level_differences(&drawn, &sampled);
				assert!(mismatched <= 128, "{mismatched} pixels differ from the CPU's samples for {fractal:?} with a power of {power}");
			}
		});
	}
}
