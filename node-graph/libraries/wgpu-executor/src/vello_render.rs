use crate::raster_effects::{CoarseGrid, FineGrid, apply_effects, resolve_effects};
use crate::raster_kernel::adjust_raster;
use crate::{RenderError, WgpuExecutor, WgpuPipelineCache};
use core_types::NodeError;
use core_types::blending::BlendMode;
use core_types::graphene_hash::CacheHash;
use core_types::ops::Convert;
use core_types::transform::Footprint;
use glam::UVec2;
use graphic_types::{Adjustment, Effects, Graphic};
use raster_types::{CPU, GPU, Raster, Texture, TextureWeakRef, WeakCPU};
use rendering::vello_scene_builder::{EffectsGrid, EffectsRenderer, EffectsResolve, SceneImage, VelloSceneBuilder, image_downscale_factor, image_texture_size};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use vello_gpu::kurbo::Affine;
use vello_gpu::peniko;
use vello_gpu::{
	ClearSettings, IntermediateTextureError, LayersConfig, MemorySettings, RenderError as VelloRenderError, RenderSettings, RenderSize, RenderTargetConfig, Renderer, Resources, SizeU16, TargetInit,
	TextureBindings, TextureId,
};
use wgpu_sync::Queue;

/// The format of the textures Vello GPU renders the canvas into, of the image textures it samples, and of the textures handed back.
const TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Formats for content processed further, by effects or by blending from a layer, of which the first the GPU supports is used so steep changes don't bring out 8-bit banding.
/// 16-bit unorm comes first for holding every 8-bit level exactly, unlike half floats.
const PRECISE_FORMATS: &[wgpu::TextureFormat] = &[wgpu::TextureFormat::Rgba16Unorm, wgpu::TextureFormat::Rgba16Float];

/// How many renders an image's adjusted copy survives without being drawn before it is freed.
const UNUSED_IMAGE_RENDER_LIMIT: u64 = 60;

/// How many times a render with too much content for Vello GPU is halved, reaching areas 1/4096 the size of the original.
const MAX_SPLIT_DEPTH: u32 = 12;

/// The widest or tallest area a single render can draw an isolated layer across, since that is the limit of the intermediate textures Vello GPU draws layers into.
/// These grow to fit the largest layer and stay that size, so a larger limit keeps more memory after one large render. Renders larger than this are split.
pub const MAX_LAYER_RENDER_SIZE: u32 = 4096;

/// Vello GPU's renderer and GPU resources, shared by every [`VelloCanvas`] so their memory and pipelines exist once.
pub(crate) struct VelloRenderer {
	/// Locked only while a scene is rendered and submitted, so one canvas drawing its scene on the CPU doesn't hold up another's render.
	gpu: Mutex<(Renderer, Resources)>,
	alpha_conversion: AlphaConversion,
	/// The format effects groups render their content into and hand their results back in, premultiplied, so steep changes don't bring out 8-bit banding.
	precise_format: wgpu::TextureFormat,
}

/// A stream of frames rendered through the shared Vello renderer, such as the document or the overlays, keeping what its frames reuse.
#[derive(Default)]
pub struct VelloCanvas {
	/// Scenes to draw into, one for each depth of effects groups nested in a render, reused between renders to keep their allocations.
	spare_scenes: Vec<vello_gpu::Scene>,
	images: ImageTextures,
	adjusted_rasters: AdjustedRasters,
}

/// How a render's target holds what Vello GPU renders.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetAlpha {
	/// Converted to the straight alpha the rest of Graphite expects.
	Straight,
	/// Left premultiplied and gamma-encoded as Vello GPU renders it, for the effects kernels to work in, in a format it can render into.
	Premultiplied,
}

/// A render in progress: the shared renderer and GPU, the canvas whose resources it draws with, and the raster kernels that carry out its effects groups' effects.
struct RenderContext<'a> {
	renderer: &'a VelloRenderer,
	canvas: &'a mut VelloCanvas,
	executor: &'a WgpuExecutor,
	kernels: &'a WgpuPipelineCache,
}

impl VelloRenderer {
	pub(crate) fn new(device: &wgpu::Device, adapter: &wgpu::Adapter, raster_format: wgpu::TextureFormat) -> Self {
		let render_target_config = RenderTargetConfig {
			format: TEXTURE_FORMAT,
			width: 1,
			height: 1,
		};

		// Rendering into, blending, sampling with filtering, and copying are what the format needs, which the device allows beyond
		// the guarantees for the format only with adapter-specific format features enabled
		let device_features = device.features();
		let usages = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
		let precise_format = (PRECISE_FORMATS.iter().copied())
			.find(|format| {
				let format_features = match device_features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES) {
					true => adapter.get_texture_format_features(*format),
					false => format.guaranteed_format_features(device_features),
				};
				device_features.contains(format.required_features())
					&& format_features.allowed_usages.contains(usages)
					&& format_features.flags.contains(wgpu::TextureFormatFeatureFlags::BLENDABLE | wgpu::TextureFormatFeatureFlags::FILTERABLE)
			})
			.unwrap_or(TEXTURE_FORMAT);

		let settings = RenderSettings::default()
			.with_memory_settings(MemorySettings {
				layers_config: LayersConfig {
					max_texture_size: SizeU16::new(MAX_LAYER_RENDER_SIZE as u16),
					..Default::default()
				},
				..Default::default()
			})
			.with_additional_target_formats([precise_format])
			.with_layer_format(precise_format);

		Self {
			gpu: Mutex::new(Renderer::new_with(device, &render_target_config, settings)),
			alpha_conversion: AlphaConversion::new(device, raster_format),
			precise_format,
		}
	}

	/// Renders the scene `draw` draws on `canvas`, with its content placed by `view`, into `target`, a texture of `size` with straight alpha that is either `Rgba8Unorm` holding sRGB values or the executor's raster format holding linear-light values.
	/// A render with more content than Vello GPU can hold calls `draw` again for each part it splits into. Its effects groups' effects are carried out with the raster kernels of `kernels`.
	#[expect(clippy::too_many_arguments)]
	pub(crate) fn render(
		&self,
		executor: &WgpuExecutor,
		canvas: &mut VelloCanvas,
		kernels: &WgpuPipelineCache,
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
		view: Affine,
		size: UVec2,
		target: &wgpu::Texture,
	) -> Result<(), RenderError> {
		if u16::try_from(size.x).is_err() || u16::try_from(size.y).is_err() {
			return Err(RenderError::VelloLimit { size });
		}

		canvas.images.render_count += 1;
		let mut context = RenderContext {
			renderer: self,
			canvas,
			executor,
			kernels,
		};
		context.render_area(draw, view, size, target, TargetAlpha::Straight);
		canvas.images.free_unused();
		canvas.adjusted_rasters.free_unused(canvas.images.render_count);

		Ok(())
	}

	/// Renders a `scene` drawn beforehand on `canvas` into `target` (an `Rgba8Unorm` texture of the scene's size with straight alpha).
	/// Unlike [`Self::render`], it can't split the scene, so one with more content than Vello GPU can hold renders transparent.
	pub(crate) fn render_scene(&self, executor: &WgpuExecutor, canvas: &mut VelloCanvas, kernels: &WgpuPipelineCache, scene: VelloSceneBuilder, target: &wgpu::Texture) {
		canvas.images.render_count += 1;
		let max_texture_size = scene.max_texture_size();
		let mut context = RenderContext {
			renderer: self,
			canvas,
			executor,
			kernels,
		};
		if let Err(error) = context.submit(scene.finish(), max_texture_size, target, TargetAlpha::Straight) {
			log::error!("Vello GPU failed to render: {error}");
			clear(&executor.context().device, &executor.context().queue, target);
		}
		canvas.images.free_unused();
		canvas.adjusted_rasters.free_unused(canvas.images.render_count);
	}
}

impl<'a> RenderContext<'a> {
	fn device(&self) -> &'a wgpu::Device {
		&self.executor.context().device
	}

	fn queue(&self) -> &'a Queue {
		&self.executor.context().queue
	}
}

impl RenderContext<'_> {
	/// Renders the scene `draw` draws into `target`, a texture of `size`, splitting its area into halves while it holds more content than one render can.
	/// The target holds what Vello GPU renders with the `alpha` it asks for.
	fn render_area(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, target: &wgpu::Texture, alpha: TargetAlpha) {
		if let Err(error) = self.render_once(draw, view, size, target, alpha) {
			self.render_halves(draw, view, size, target, alpha, error, 1);
		}
	}

	/// Renders each half of the area of `target`, a texture of `size`, after rendering it whole failed with `error`, splitting again each half that still holds too much.
	#[expect(clippy::too_many_arguments)]
	fn render_halves(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, target: &wgpu::Texture, alpha: TargetAlpha, error: VelloRenderError, split_depth: u32) {
		let (device, queue) = (self.device(), self.queue());

		// Each half covers less of the scene, so it has less content and smaller layers to hold
		let too_much_to_hold = matches!(
			error,
			VelloRenderError::ResourceTextureOverflow { .. } | VelloRenderError::IntermediateTexture(IntermediateTextureError::TooLarge { .. })
		);
		if !too_much_to_hold || split_depth > MAX_SPLIT_DEPTH || size.max_element() <= 1 {
			// A failed render leaves its area transparent rather than taking down the editor
			log::error!("Vello GPU failed to render: {error}");
			clear(device, queue, target);
			return;
		}

		let halves = if size.x >= size.y {
			let left = size.x / 2;
			[(UVec2::ZERO, UVec2::new(left, size.y)), (UVec2::new(left, 0), UVec2::new(size.x - left, size.y))]
		} else {
			let top = size.y / 2;
			[(UVec2::ZERO, UVec2::new(size.x, top)), (UVec2::new(0, top), UVec2::new(size.x, size.y - top))]
		};
		let halves = halves.map(|(offset, half_size)| {
			// In the target's own format, so the half can be copied into it
			let half_target = self.executor.request_texture_with_format(half_size, target.format());
			let half_view = Affine::translate((-(offset.x as f64), -(offset.y as f64))) * view;
			let rendered = self.render_once(draw, half_view, half_size, &half_target, alpha);
			(offset, half_size, half_view, half_target, rendered)
		});

		// Content that each half still holds all of, like paints stacked across the whole area, can't be split apart
		let stalled = |rendered: &Result<(), VelloRenderError>| match (rendered, &error) {
			(
				Err(VelloRenderError::ResourceTextureOverflow { resource, required_height, .. }),
				VelloRenderError::ResourceTextureOverflow {
					resource: whole_resource,
					required_height: whole_required_height,
					..
				},
			) => resource == whole_resource && required_height >= whole_required_height,
			_ => false,
		};
		if halves.iter().all(|(.., rendered)| stalled(rendered)) {
			log::error!("Vello GPU failed to render: {error}");
			clear(device, queue, target);
			return;
		}

		for (offset, half_size, half_view, half_target, rendered) in halves {
			if let Err(half_error) = rendered {
				self.render_halves(draw, half_view, half_size, &half_target, alpha, half_error, split_depth + 1);
			}

			let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_split_copy") });
			encoder.copy_texture_to_texture(
				half_target.as_image_copy(),
				wgpu::TexelCopyTextureInfo {
					origin: wgpu::Origin3d { x: offset.x, y: offset.y, z: 0 },
					..target.as_image_copy()
				},
				wgpu::Extent3d {
					width: half_size.x,
					height: half_size.y,
					depth_or_array_layers: 1,
				},
			);
			queue.submit([encoder.finish()]);
		}
	}

	/// Renders the scene `draw` draws into `target`, a texture of `size`, in a single Vello GPU render.
	fn render_once(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, target: &wgpu::Texture, alpha: TargetAlpha) -> Result<(), VelloRenderError> {
		let (width, height) = (size.x as u16, size.y as u16);
		let max_texture_size = self.device().limits().max_texture_dimension_2d;

		// Draw the scene for this render's size and placement, which renders its effects groups as they're drawn
		let mut scene = self.canvas.spare_scenes.pop().unwrap_or_else(|| vello_gpu::Scene::new(width, height));
		scene.reset_and_resize(width, height);
		let mut builder = VelloSceneBuilder::from_vello(scene, view, max_texture_size).with_effects_renderer(self);
		draw(&mut builder);
		let drawn = builder.finish();

		self.submit(drawn, max_texture_size, target, alpha)
	}

	/// Renders a drawn scene, with the images it draws, into `target`, a texture of the scene's size, in a single Vello GPU render.
	fn submit(&mut self, (scene, images): (vello_gpu::Scene, Vec<SceneImage>), max_texture_size: u32, target: &wgpu::Texture, alpha: TargetAlpha) -> Result<(), VelloRenderError> {
		let (device, executor) = (self.device(), self.executor);
		let (width, height) = (scene.width(), scene.height());

		// Locked from here to the submission, so drawing a scene doesn't hold up other uses of the queue
		let queue = self.queue().lock();

		// Each render submits its own encoder, since Vello GPU stages its uploads for the next submission
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_render") });

		// Supply the textures of the images the scene draws, under the IDs it drew them with, holding each from the texture pool until the render is submitted
		let mut texture_bindings = TextureBindings::new();
		let mut held = Vec::new();
		for (id, image) in images.iter().enumerate() {
			let view = match image {
				// GPU textures are converted again at every render since the texture cache hands their textures out again with new contents
				SceneImage::Texture { texture: source, minified } => {
					let level_count = if *minified { source.width().max(source.height()).ilog2() + 1 } else { 1 };
					let premultiplied = executor.request_texture_with_mips(UVec2::new(source.width(), source.height()), TEXTURE_FORMAT, level_count);
					let level_view = |level: u32| {
						premultiplied.create_view(&wgpu::TextureViewDescriptor {
							base_mip_level: level,
							mip_level_count: Some(1),
							..Default::default()
						})
					};

					let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
					let loads_linear_light = source.format().is_srgb() || matches!(source.format(), crate::RASTER_FORMAT | crate::FALLBACK_RASTER_FORMAT);
					let alpha_conversion = &self.renderer.alpha_conversion;
					alpha_conversion.premultiply(device, &mut encoder, &source_view, loads_linear_light, &level_view(0));

					// Each mipmap level halves the one before it, so a minified image averages its pixels rather than skipping over them.
					// Each is halved into a texture of its own and copied into place, since WebGL sets the levels read for a whole texture, so none is drawn into while another is read.
					let mut above: Option<Texture> = None;
					for level in 1..level_count {
						let level_size = UVec2::new(premultiplied.width() >> level, premultiplied.height() >> level).max(UVec2::ONE);
						let halved = executor.request_texture_with_format(level_size, TEXTURE_FORMAT);

						// The first level reads the top one through a view of every level
						let source_view = above.as_ref().unwrap_or(&premultiplied).create_view(&wgpu::TextureViewDescriptor::default());
						alpha_conversion.halve(device, &mut encoder, &source_view, &halved.create_view(&wgpu::TextureViewDescriptor::default()));

						let destination = wgpu::TexelCopyTextureInfo {
							mip_level: level,
							..premultiplied.as_image_copy()
						};
						let extent = wgpu::Extent3d {
							width: level_size.x,
							height: level_size.y,
							depth_or_array_layers: 1,
						};
						encoder.copy_texture_to_texture(halved.as_image_copy(), destination, extent);

						// Held until the render is submitted, so the texture pool doesn't hand it out again before the copy runs
						held.extend(above.replace(halved));
					}
					held.extend(above);

					let view = premultiplied.create_view(&wgpu::TextureViewDescriptor::default());
					held.push(premultiplied);
					Some(view)
				}
				_ => self.canvas.images.prepare(executor, &queue, image, max_texture_size, &mut held),
			};

			if let Some(view) = view {
				texture_bindings.insert(TextureId(id as u64), view);
			}
		}

		// Render premultiplied, then convert to the straight alpha the rest of Graphite expects unless the target wants it premultiplied
		let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
		let premultiplied_target = (alpha == TargetAlpha::Straight).then(|| executor.request_texture(UVec2::new(width as u32, height as u32)));
		let premultiplied_view = match &premultiplied_target {
			Some(texture) => texture.create_view(&wgpu::TextureViewDescriptor::default()),
			None => target_view.clone(),
		};
		let target_init = TargetInit::Clear(ClearSettings::Viewport { color: peniko::Color::TRANSPARENT });

		// Vello GPU stages this render's uploads into resources every render shares, so another can't stage its own until this one is submitted
		let mut gpu = self.renderer.gpu.lock().unwrap_or_else(PoisonError::into_inner);
		let (renderer, resources) = &mut *gpu;
		let rendered = renderer.render(
			&scene,
			resources,
			device,
			&queue,
			&mut encoder,
			&RenderSize { width, height },
			&premultiplied_view,
			None,
			&texture_bindings,
			target_init,
		);

		if rendered.is_ok() && alpha == TargetAlpha::Straight {
			self.renderer.alpha_conversion.unpremultiply(device, &mut encoder, &premultiplied_view, &target_view, target.format());
		}

		// Submitted even after a failure, since it also prepares the textures of the scene's images
		queue.submit([encoder.finish()]);
		drop((gpu, queue));

		// Once the render that draws it is submitted, its scene is free to reuse
		self.canvas.spare_scenes.push(scene);

		rendered
	}
}

impl EffectsRenderer for RenderContext<'_> {
	fn renders_effects(&self) -> bool {
		self.kernels.executor().is_some()
	}

	fn render_effects(
		&mut self,
		grid: EffectsGrid,
		resolve: Option<EffectsResolve>,
		effects: &Effects,
		fill: f32,
		draw_paint: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
	) -> Vec<(Texture, BlendMode)> {
		// Rendered premultiplied at more than 8 bits, the channels the same kernels as a raster's own effects carry them out in, and handed back that way for Vello GPU to sample
		let kernels = self.kernels;
		let executor = self.executor;
		let format = self.renderer.precise_format;

		// The content, and the paint overlays' paints each with straight alpha, rendered over the pixels a texture of a size placed by a view holds
		let renderer = std::cell::RefCell::new((&mut *self, draw, draw_paint));
		let render_content_over = |size: UVec2, view: Affine| {
			let (this, draw, _) = &mut *renderer.borrow_mut();
			let content = executor.request_texture_with_format(size, format);
			this.render_area(*draw, view, size, &content, TargetAlpha::Premultiplied);
			Raster::<GPU>::new_gpu(content)
		};
		let render_paint_over = |size: UVec2, view: Affine, index: usize| {
			let (this, _, draw_paint) = &mut *renderer.borrow_mut();
			let paint = executor.request_texture_with_format(size, executor.raster_format());
			this.render_area(&mut |scene| draw_paint(index, scene), view, size, &paint, TargetAlpha::Straight);
			Ok(Raster::<GPU>::new_gpu(paint))
		};
		let mut render_paint = |index: usize, _: &Graphic| render_paint_over(grid.size, grid.view, index);

		// Shown as it is, if its effects can't be carried out
		let (shown, result) = match resolve {
			None => {
				let content = render_content_over(grid.size, grid.view);
				let result = apply_effects(
					content.clone(),
					effects.operations(),
					fill,
					grid.lengths_to_pixels,
					grid.content_origin,
					grid.frame,
					format,
					&mut render_paint,
					kernels,
				);
				(content, result)
			}
			Some(resolve) => {
				let fine = resolve.grid;
				let content = render_content_over(fine.size, fine.view);
				let mut render_fine_paint = |index: usize, _: &Graphic| render_paint_over(fine.size, fine.view, index);
				let mut render_content = |size: UVec2, fine_to_target: glam::DAffine2| Ok(render_content_over(size, Affine::new(fine_to_target.to_cols_array()) * fine.view));

				let coarse = CoarseGrid {
					size: grid.size,
					lengths_to_pixels: grid.lengths_to_pixels,
					content_origin: grid.content_origin,
					frame: grid.frame,
				};
				let fine_grid = FineGrid {
					content: content.clone(),
					lengths_to_pixels: fine.lengths_to_pixels,
					content_origin: fine.content_origin,
					frame: fine.frame,
					to_coarse: glam::DAffine2::from_cols_array(&(grid.view * fine.view.inverse()).as_coeffs()),
					margin: resolve.margin,
					max_pixels: resolve.max_pixels,
					max_side: resolve.max_side,
					render_paint: &mut render_fine_paint,
					render_content: &mut render_content,
				};
				let result = resolve_effects(coarse, fine_grid, effects.operations(), fill, format, &mut render_paint, kernels);
				(content, result)
			}
		};
		let content_texture = || shown.texture().cloned().expect("the content was rendered into a texture");
		match result {
			Ok(layers) => layers
				.into_iter()
				.map(|(layer, blend_mode)| (layer.texture().cloned().unwrap_or_else(content_texture), blend_mode))
				.collect(),
			Err(error) => {
				log::error!("Failed to carry out effects: {error}");
				vec![(content_texture(), BlendMode::Normal)]
			}
		}
	}

	fn adjust_raster(&mut self, raster: &Raster<CPU>, adjustments: &[Adjustment]) -> Option<Texture> {
		let render_count = self.canvas.images.render_count;
		match self.canvas.adjusted_rasters.prepare(raster, adjustments, render_count, self.kernels) {
			Ok(texture) => texture,
			Err(error) => {
				log::error!("Failed to carry out adjustments: {error}");
				None
			}
		}
	}

	fn render_drawn(&mut self, scene: vello_gpu::Scene, images: &[SceneImage], max_texture_size: u32) -> Result<Texture, vello_gpu::Scene> {
		let size = UVec2::new(scene.width() as u32, scene.height() as u32);
		let target = self.executor.request_texture_with_format(size, self.renderer.precise_format);

		match self.submit((scene, images.to_vec()), max_texture_size, &target, TargetAlpha::Premultiplied) {
			Ok(()) => Ok(target),
			// The render leaves its scene as it was drawn with the spare ones
			Err(error) => {
				log::error!("Vello GPU failed to render content blending by a mode, or what lies beneath it: {error}");
				let (width, height) = (size.x as u16, size.y as u16);
				Err(self.canvas.spare_scenes.pop().unwrap_or_else(|| vello_gpu::Scene::new(width, height)))
			}
		}
	}

	fn blend_onto_backdrop(&mut self, layer: &Texture, backdrop: &Texture, layer_to_backdrop: glam::DAffine2, blend_mode: BlendMode, strength: f32) -> Option<Texture> {
		use crate::raster_kernel::run_raster_kernel_with_format;
		use crate::shader_runtime::raster_kernel_runtime::RasterKernelInput;
		use raster_kernels::effects::BlendOntoBackdrop;

		let (layer, backdrop) = (Raster::<GPU>::new_gpu(layer.clone()), Raster::<GPU>::new_gpu(backdrop.clone()));
		let inputs = vec![
			RasterKernelInput {
				raster: &layer,
				output_to_texel: glam::DAffine2::IDENTITY,
			},
			RasterKernelInput {
				raster: &backdrop,
				output_to_texel: layer_to_backdrop,
			},
		];
		let kernel = BlendOntoBackdrop { blend_mode, strength };
		match run_raster_kernel_with_format(&kernel, inputs, layer.size(), self.renderer.precise_format, self.kernels) {
			Ok(blended) => blended.texture().cloned(),
			Err(error) => {
				log::error!("Failed to blend a layer by {blend_mode}: {error}");
				None
			}
		}
	}
}

/// Leaves `target` transparent.
fn clear(device: &wgpu::Device, queue: &Queue, target: &wgpu::Texture) {
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_clear") });
	clear_texture(&mut encoder, &target.create_view(&wgpu::TextureViewDescriptor::default()));
	queue.submit([encoder.finish()]);
}

/// Identifies the pixels behind an image texture: a blob of CPU pixels or a CPU raster.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ImageKey {
	Blob(u64),
	Raster(u64),
}

/// A premultiplied copy of an image's pixels that Vello GPU samples as an external texture.
struct ImageTexture {
	texture: TextureWeakRef,
	last_used: u64,
	/// The CPU raster pixels copied into the texture, which is freed once they're gone since they can't be drawn again.
	raster: Option<WeakCPU>,
}

/// The textures of the images recent renders drew, parked in the texture pool between renders.
#[derive(Default)]
struct ImageTextures {
	textures: HashMap<ImageKey, ImageTexture>,
	render_count: u64,
}

impl ImageTextures {
	/// A view of the premultiplied texture for `image`, uploading CPU pixels the first time they're drawn.
	fn prepare(&mut self, executor: &WgpuExecutor, queue: &wgpu::Queue, image: &SceneImage, max_texture_size: u32, held: &mut Vec<Texture>) -> Option<wgpu::TextureView> {
		let key = match image {
			SceneImage::Pixels(data) => ImageKey::Blob(data.data.id()),
			SceneImage::Raster(raster) => ImageKey::Raster(raster.buffer_id()),
			// Already premultiplied as Vello GPU samples it, so it needs no copy
			SceneImage::Premultiplied(texture) => return Some(texture.create_view(&wgpu::TextureViewDescriptor::default())),
			SceneImage::Texture { .. } => return None,
		};

		let texture = match self.textures.get(&key).and_then(|image_texture| image_texture.texture.upgrade()) {
			Some(texture) => texture,
			None => {
				let texture = match image {
					SceneImage::Pixels(data) => {
						if data.format != peniko::ImageFormat::Rgba8 {
							log::error!("Unsupported image format {:?}", data.format);
							return None;
						}

						upload_pixels(executor, queue, data.data.data(), data.width, data.height, data.alpha_type, max_texture_size)?
					}
					SceneImage::Raster(raster) => {
						let (pixels, width, height) = raster.to_flat_u8();
						upload_pixels(executor, queue, &pixels, width, height, peniko::ImageAlphaType::Alpha, max_texture_size)?
					}
					SceneImage::Texture { .. } | SceneImage::Premultiplied(_) => return None,
				};
				let raster = match image {
					SceneImage::Raster(raster) => Some(raster.downgrade()),
					SceneImage::Pixels(_) | SceneImage::Texture { .. } | SceneImage::Premultiplied(_) => None,
				};
				self.textures.insert(
					key.clone(),
					ImageTexture {
						texture: texture.downgrade(),
						last_used: 0,
						raster,
					},
				);
				texture
			}
		};

		self.textures.get_mut(&key)?.last_used = self.render_count;
		let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
		held.push(texture);
		Some(view)
	}

	fn free_unused(&mut self) {
		let render_count = self.render_count;
		let kept = |key: &ImageKey, image_texture: &ImageTexture| match key {
			// CPU pixels get a new blob ID at every render, so a blob this render didn't draw is unlikely to return
			ImageKey::Blob(_) => image_texture.last_used == render_count,
			ImageKey::Raster(_) => image_texture.last_used == render_count || image_texture.raster.as_ref().is_some_and(WeakCPU::is_alive),
		};

		self.textures.retain(|key, image_texture| kept(key, image_texture) && image_texture.texture.upgrade().is_some());
	}
}

/// The GPU rasters of the images recent renders drew with leading adjustments, uploaded once however their adjustments change.
#[derive(Default)]
struct AdjustedRasters {
	rasters: HashMap<u64, AdjustedRaster>,
}

/// A CPU raster's pixels on the GPU, with a copy for each run of adjustments it's drawn with.
struct AdjustedRaster {
	/// The pixels uploaded, which are freed once they're gone since they can't be drawn again.
	source: WeakCPU,
	uploaded: Raster<GPU>,
	copies: Vec<AdjustedCopy>,
}

/// A raster with a run of adjustments carried out on it.
struct AdjustedCopy {
	run_hash: u64,
	texture: Texture,
	last_used: u64,
}

impl AdjustedRasters {
	/// The texture of `raster` with the run of `adjustments` carried out on it, keyed by the raster's identity and the run's hash.
	fn prepare(&mut self, raster: &Raster<CPU>, adjustments: &[Adjustment], render_count: u64, kernels: &WgpuPipelineCache) -> Result<Option<Texture>, NodeError> {
		let Some(executor) = kernels.executor() else { return Ok(None) };

		let mut hasher = std::hash::DefaultHasher::new();
		adjustments.iter().for_each(|adjustment| adjustment.cache_hash(&mut hasher));
		let run_hash = std::hash::Hasher::finish(&hasher);

		let adjusted_raster = self.rasters.entry(raster.buffer_id()).or_insert_with(|| AdjustedRaster {
			source: raster.downgrade(),
			uploaded: raster.clone().convert(Footprint::DEFAULT, executor.clone()),
			copies: Vec::new(),
		});

		if let Some(copy) = adjusted_raster.copies.iter_mut().find(|copy| copy.run_hash == run_hash) {
			copy.last_used = render_count;
			return Ok(Some(copy.texture.clone()));
		}

		// A new run replaces the one longest unused, as when dragging a slider makes a new run every render
		let replaced = adjusted_raster
			.copies
			.iter()
			.enumerate()
			.filter(|(_, copy)| copy.last_used < render_count)
			.min_by_key(|(_, copy)| copy.last_used);
		if let Some((index, _)) = replaced {
			adjusted_raster.copies.swap_remove(index);
		}

		let mut result = adjusted_raster.uploaded.clone();
		for adjustment in adjustments {
			result = adjust_raster(adjustment, result, kernels)?;
		}
		let Some(texture) = result.texture().cloned() else { return Ok(None) };

		adjusted_raster.copies.push(AdjustedCopy {
			run_hash,
			texture: texture.clone(),
			last_used: render_count,
		});
		Ok(Some(texture))
	}

	fn free_unused(&mut self, render_count: u64) {
		let in_use = |last_used: u64| render_count - last_used < UNUSED_IMAGE_RENDER_LIMIT;

		for adjusted_raster in self.rasters.values_mut() {
			adjusted_raster.copies.retain(|copy| in_use(copy.last_used));
		}
		self.rasters.retain(|_, adjusted_raster| !adjusted_raster.copies.is_empty() && adjusted_raster.source.is_alive());
	}
}

/// Uploads CPU pixels as a premultiplied texture, downscaling them by a whole factor if they exceed `max_texture_size`.
fn upload_pixels(executor: &WgpuExecutor, queue: &wgpu::Queue, pixels: &[u8], width: u32, height: u32, alpha_type: peniko::ImageAlphaType, max_texture_size: u32) -> Option<Texture> {
	if width == 0 || height == 0 {
		return None;
	}

	let premultiplied: Vec<u8> = match alpha_type {
		peniko::ImageAlphaType::Alpha => pixels
			.as_chunks::<4>()
			.0
			.iter()
			.flat_map(|pixel| {
				let alpha = pixel[3] as u32;
				let premultiply = |channel: u8| ((channel as u32 * alpha + 127) / 255) as u8;
				[premultiply(pixel[0]), premultiply(pixel[1]), premultiply(pixel[2]), pixel[3]]
			})
			.collect(),
		peniko::ImageAlphaType::AlphaPremultiplied => pixels.to_vec(),
	};

	// Box-average whole blocks of pixels down until both sides fit, which is exact to average since the pixels are premultiplied
	let factor = image_downscale_factor(width, height, max_texture_size);
	let (texture_width, texture_height) = image_texture_size(width, height, max_texture_size);
	let pixels = if factor == 1 { premultiplied } else { box_downscale(&premultiplied, width, height, factor) };

	// Each mipmap level halves the one before it, so a minified image averages its pixels rather than skipping over them
	let level_count = texture_width.max(texture_height).ilog2() + 1;
	let texture = executor.request_texture_with_mips(UVec2::new(texture_width, texture_height), TEXTURE_FORMAT, level_count);

	let (mut level_pixels, mut level_width, mut level_height) = (pixels, texture_width, texture_height);
	for level in 0..level_count {
		if level > 0 {
			(level_pixels, level_width, level_height) = halve_for_mipmap(&level_pixels, level_width, level_height);
		}

		queue.write_texture(
			wgpu::TexelCopyTextureInfo {
				texture: &texture,
				mip_level: level,
				origin: wgpu::Origin3d::ZERO,
				aspect: wgpu::TextureAspect::All,
			},
			&level_pixels,
			wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(4 * level_width),
				rows_per_image: Some(level_height),
			},
			wgpu::Extent3d {
				width: level_width,
				height: level_height,
				depth_or_array_layers: 1,
			},
		);
	}

	Some(texture)
}

/// Halves premultiplied RGBA8 pixels to the next mipmap level's size, which rounds down, so the last pixel of each row and column of an odd side averages three.
/// O(width × height).
fn halve_for_mipmap(pixels: &[u8], width: u32, height: u32) -> (Vec<u8>, u32, u32) {
	let (half_width, half_height) = ((width / 2).max(1), (height / 2).max(1));
	// The source pixels along one side that an output pixel averages
	let span = |index: u32, half: u32, full: u32| {
		let start = index * 2;
		let end = if index + 1 == half { full } else { start + 2 };
		start..end.clamp(start + 1, full)
	};

	let mut output = Vec::with_capacity((half_width * half_height * 4) as usize);
	for output_y in 0..half_height {
		for output_x in 0..half_width {
			let mut sums = [0_u32; 4];
			let mut count = 0;
			for y in span(output_y, half_height, height) {
				for x in span(output_x, half_width, width) {
					let index = ((y * width + x) * 4) as usize;
					sums.iter_mut().zip(&pixels[index..index + 4]).for_each(|(sum, channel)| *sum += *channel as u32);
					count += 1;
				}
			}
			output.extend(sums.map(|sum| ((sum + count / 2) / count) as u8));
		}
	}

	(output, half_width, half_height)
}

/// Averages each `factor` by `factor` block of RGBA8 pixels, letting blocks at the right and bottom edges average only the pixels they have.
fn box_downscale(pixels: &[u8], width: u32, height: u32, factor: u32) -> Vec<u8> {
	let (output_width, output_height) = (width.div_ceil(factor), height.div_ceil(factor));
	let mut output = Vec::with_capacity((output_width * output_height * 4) as usize);

	for output_y in 0..output_height {
		for output_x in 0..output_width {
			let mut sums = [0_u32; 4];
			let mut count = 0;

			for y in (output_y * factor)..((output_y + 1) * factor).min(height) {
				for x in (output_x * factor)..((output_x + 1) * factor).min(width) {
					let index = ((y * width + x) * 4) as usize;
					for (sum, channel) in sums.iter_mut().zip(&pixels[index..index + 4]) {
						*sum += *channel as u32;
					}
					count += 1;
				}
			}

			output.extend(sums.map(|sum| ((sum + count / 2) / count) as u8));
		}
	}

	output
}

fn clear_texture(encoder: &mut wgpu::CommandEncoder, view: &wgpu::TextureView) {
	encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
		label: Some("vello_gpu_clear_pass"),
		color_attachments: &[Some(wgpu::RenderPassColorAttachment {
			view,
			resolve_target: None,
			ops: wgpu::Operations {
				load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
				store: wgpu::StoreOp::Store,
			},
			depth_slice: None,
		})],
		depth_stencil_attachment: None,
		timestamp_writes: None,
		occlusion_query_set: None,
		multiview_mask: None,
	});
}

/// Full-target passes converting between straight and premultiplied alpha.
struct AlphaConversion {
	bind_group_layout: wgpu::BindGroupLayout,
	unpremultiply_pipeline: wgpu::RenderPipeline,
	/// Unpremultiplies into a linear-light target in the executor's raster format.
	unpremultiply_to_linear_pipeline: wgpu::RenderPipeline,
	premultiply_pipeline: wgpu::RenderPipeline,
	/// Averages a mipmap level from the one above it.
	halve_pipeline: wgpu::RenderPipeline,
	/// The parameters for a source whose format stores linear values.
	linear_source_parameters: wgpu::Buffer,
	/// The parameters for a source whose format decodes sRGB on load.
	srgb_source_parameters: wgpu::Buffer,
}

impl AlphaConversion {
	fn new(device: &wgpu::Device, raster_format: wgpu::TextureFormat) -> Self {
		use wgpu::util::DeviceExt;

		let shader = device.create_shader_module(wgpu::include_wgsl!("vello_alpha.wgsl"));

		let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("vello_alpha_bind_group_layout"),
			entries: &[
				wgpu::BindGroupLayoutEntry {
					binding: 0,
					visibility: wgpu::ShaderStages::FRAGMENT,
					ty: wgpu::BindingType::Texture {
						sample_type: wgpu::TextureSampleType::Float { filterable: false },
						view_dimension: wgpu::TextureViewDimension::D2,
						multisampled: false,
					},
					count: None,
				},
				wgpu::BindGroupLayoutEntry {
					binding: 1,
					visibility: wgpu::ShaderStages::FRAGMENT,
					ty: wgpu::BindingType::Buffer {
						ty: wgpu::BufferBindingType::Uniform,
						has_dynamic_offset: false,
						min_binding_size: None,
					},
					count: None,
				},
			],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("vello_alpha_pipeline_layout"),
			bind_group_layouts: &[Some(&bind_group_layout)],
			immediate_size: 0,
		});

		let create_pipeline = |label: &str, entry_point: &str, format: wgpu::TextureFormat| {
			device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(label),
				layout: Some(&pipeline_layout),
				vertex: wgpu::VertexState {
					module: &shader,
					entry_point: Some("vertex"),
					compilation_options: Default::default(),
					buffers: &[],
				},
				fragment: Some(wgpu::FragmentState {
					module: &shader,
					entry_point: Some(entry_point),
					compilation_options: Default::default(),
					targets: &[Some(wgpu::ColorTargetState {
						format,
						blend: None,
						write_mask: wgpu::ColorWrites::ALL,
					})],
				}),
				primitive: wgpu::PrimitiveState {
					topology: wgpu::PrimitiveTopology::TriangleList,
					..Default::default()
				},
				depth_stencil: None,
				multisample: wgpu::MultisampleState::default(),
				multiview_mask: None,
				cache: None,
			})
		};

		let create_parameters = |label: &str, source_is_srgb: u32| {
			device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: Some(label),
				contents: bytemuck::bytes_of(&[source_is_srgb, 0, 0, 0]),
				usage: wgpu::BufferUsages::UNIFORM,
			})
		};

		Self {
			unpremultiply_pipeline: create_pipeline("vello_unpremultiply_pipeline", "unpremultiply", TEXTURE_FORMAT),
			unpremultiply_to_linear_pipeline: create_pipeline("vello_unpremultiply_to_linear_pipeline", "unpremultiply_to_linear", raster_format),
			premultiply_pipeline: create_pipeline("vello_premultiply_pipeline", "premultiply", TEXTURE_FORMAT),
			halve_pipeline: create_pipeline("vello_halve_pipeline", "halve", TEXTURE_FORMAT),
			linear_source_parameters: create_parameters("vello_alpha_linear_source", 0),
			srgb_source_parameters: create_parameters("vello_alpha_srgb_source", 1),
			bind_group_layout,
		}
	}

	fn unpremultiply(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, target: &wgpu::TextureView, target_format: wgpu::TextureFormat) {
		let pipeline = if target_format == TEXTURE_FORMAT {
			&self.unpremultiply_pipeline
		} else {
			&self.unpremultiply_to_linear_pipeline
		};
		self.run(device, encoder, pipeline, &self.linear_source_parameters, source, target);
	}

	fn premultiply(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, source_is_srgb: bool, target: &wgpu::TextureView) {
		let parameters = if source_is_srgb { &self.srgb_source_parameters } else { &self.linear_source_parameters };
		self.run(device, encoder, &self.premultiply_pipeline, parameters, source, target);
	}

	fn halve(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, target: &wgpu::TextureView) {
		self.run(device, encoder, &self.halve_pipeline, &self.linear_source_parameters, source, target);
	}

	fn run(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline, parameters: &wgpu::Buffer, source: &wgpu::TextureView, target: &wgpu::TextureView) {
		let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("vello_alpha_bind_group"),
			layout: &self.bind_group_layout,
			entries: &[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: wgpu::BindingResource::TextureView(source),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: parameters.as_entire_binding(),
				},
			],
		});

		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("vello_alpha_pass"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view: target,
				resolve_target: None,
				ops: wgpu::Operations {
					load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
					store: wgpu::StoreOp::Store,
				},
				depth_slice: None,
			})],
			depth_stencil_attachment: None,
			timestamp_writes: None,
			occlusion_query_set: None,
			multiview_mask: None,
		});
		pass.set_pipeline(pipeline);
		pass.set_bind_group(0, &bind_group, &[]);
		pass.draw(0..3, 0..1);
	}
}

#[cfg(test)]
mod tests;
