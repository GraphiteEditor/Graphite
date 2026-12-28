use crate::vello_adjustments::adjustment_run_hash;
use crate::vello_effects::{EffectPasses, EffectTextures};
use crate::vello_generators::GeneratorPasses;
use crate::{RenderError, WgpuExecutor};
use core_types::blending::BlendMode;
use glam::{DAffine2, UVec2};
use graphic_types::effect_layers::EffectLayers;
use graphic_types::effects::EffectCapture;
use graphic_types::raster_types::{Image, PixelGrid, Texture, TextureWeakRef, WeakImage};
use graphic_types::{Adjustment, Effects};
use rendering::vello_scene_builder::{CoarseRender, EffectsRenderer, GeneratorTile, GlyphResources, SceneImage, VelloSceneBuilder, image_downscale_factor, image_texture_size};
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
pub(crate) const TEXTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Formats for content processed further, by effects or by blending from a layer, of which the first the GPU supports is used so steep changes don't bring out 8-bit banding.
/// 16-bit unorm comes first for holding every 8-bit level exactly, unlike half floats.
const PRECISE_FORMATS: &[wgpu::TextureFormat] = &[wgpu::TextureFormat::Rgba16Unorm, wgpu::TextureFormat::Rgba16Float];

/// How many times a render with too much content for Vello GPU is halved, reaching areas 1/4096 the size of the original.
const MAX_SPLIT_DEPTH: u32 = 12;

/// The widest or tallest area a single render can draw an isolated layer across, since that is the limit of the intermediate textures Vello GPU draws layers into.
/// These grow to fit the largest layer and stay that size, so a larger limit keeps more memory after one large render. Renders larger than this are split.
pub const MAX_LAYER_RENDER_SIZE: u32 = 4096;

/// Vello GPU's renderer and GPU resources, shared by every [`VelloCanvas`] so their memory and pipelines exist once.
pub(crate) struct VelloRenderer {
	/// Locked only while a scene is rendered and submitted or a glyph run is drawn, so one canvas drawing its scene on the CPU doesn't hold up another's render.
	gpu: Mutex<(Renderer, Resources)>,
	alpha_conversion: AlphaConversion,
	effect_passes: EffectPasses,
	generator_passes: GeneratorPasses,
	/// The format of content rendered for its effects and of the layers Vello GPU draws in, one of [`PRECISE_FORMATS`] or else [`TEXTURE_FORMAT`].
	precise_format: wgpu::TextureFormat,
}

/// A stream of frames rendered through the shared Vello renderer, such as the document or the overlays, keeping what its frames reuse.
#[derive(Default)]
pub struct VelloCanvas {
	/// Scenes to draw into, one for each depth of effects groups nested in a render, reused between renders to keep their allocations.
	spare_scenes: Vec<vello_gpu::Scene>,
	images: ImageTextures,
	effect_textures: EffectTextures,
}

/// Whether a render leaves its target with the straight alpha the rest of Graphite expects, or the premultiplied alpha the effect passes take.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetAlpha {
	Straight,
	Premultiplied,
}

/// A render in progress: the shared renderer and GPU, and the canvas whose resources it draws with.
struct RenderContext<'a> {
	renderer: &'a VelloRenderer,
	canvas: &'a mut VelloCanvas,
	executor: &'a WgpuExecutor,
	/// The first failure that left part of the render transparent.
	failure: Option<String>,
	/// Whether the scenes being drawn are the content of an effects group, which its effects may sharpen.
	drawing_effects_content: bool,
	/// Whether the scenes being drawn are an effects group's coarse content, in which effects groups render once.
	drawing_coarse_content: bool,
}

impl VelloRenderer {
	pub(crate) fn new(device: &wgpu::Device, adapter: &wgpu::Adapter) -> Self {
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
			alpha_conversion: AlphaConversion::new(device),
			effect_passes: EffectPasses::new(device, adapter),
			generator_passes: GeneratorPasses::default(),
			precise_format,
		}
	}

	/// Renders the scene `draw` draws on `canvas`, with its content placed by `view`, into `target` (an `Rgba8Unorm` texture of `size` with straight alpha).
	/// A render with more content than Vello GPU can hold calls `draw` again for each part it splits into. Gives the first failure that left a part transparent.
	pub(crate) fn render(
		&self,
		executor: &WgpuExecutor,
		canvas: &mut VelloCanvas,
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
		view: Affine,
		size: UVec2,
		target: &wgpu::Texture,
	) -> Result<Option<String>, RenderError> {
		if u16::try_from(size.x).is_err() || u16::try_from(size.y).is_err() {
			return Err(RenderError::VelloLimit { size });
		}

		canvas.images.render_count += 1;
		let mut context = RenderContext {
			renderer: self,
			canvas,
			executor,
			failure: None,
			drawing_effects_content: false,
			drawing_coarse_content: false,
		};
		context.render_area(draw, view, size, target, TargetAlpha::Straight);
		let failure = context.failure;
		canvas.images.free_unused();
		canvas.effect_textures.finish_render();
		executor.trim_texture_cache();

		Ok(failure)
	}

	/// Renders a `scene` drawn beforehand on `canvas` into `target` (an `Rgba8Unorm` texture of the scene's size with straight alpha).
	/// Unlike [`Self::render`], it can't split the scene, so one with more content than Vello GPU can hold renders transparent.
	pub(crate) fn render_scene(&self, executor: &WgpuExecutor, canvas: &mut VelloCanvas, scene: VelloSceneBuilder, target: &wgpu::Texture) {
		canvas.images.render_count += 1;
		let max_texture_size = scene.max_texture_size();
		let mut context = RenderContext {
			renderer: self,
			canvas,
			executor,
			failure: None,
			drawing_effects_content: false,
			drawing_coarse_content: false,
		};
		let (scene, images) = scene.finish();
		if let Err(error) = context.submit(&scene, images, max_texture_size, target, TargetAlpha::Straight, true) {
			log::error!("Vello GPU failed to render: {error}");
			clear(&executor.context().device, &executor.context().queue, target);
		}
		canvas.images.free_unused();
		canvas.effect_textures.finish_render();
		executor.trim_texture_cache();
	}

	/// Whether the GPU can render into the formats the effect passes work in, without which content draws without its effects.
	pub(crate) fn renders_effects(&self) -> bool {
		self.effect_passes.renders_working_formats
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
	fn render_area(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, target: &wgpu::Texture, target_alpha: TargetAlpha) {
		if let Err(error) = self.render_once(draw, view, size, target, target_alpha) {
			self.render_halves(draw, view, size, target, target_alpha, error, 1);
		}
	}

	/// Renders each half of the area of `target`, a texture of `size`, after rendering it whole failed with `error`, splitting again each half that still holds too much.
	#[expect(clippy::too_many_arguments)]
	fn render_halves(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, target: &wgpu::Texture, target_alpha: TargetAlpha, error: VelloRenderError, split_depth: u32) {
		let (device, queue) = (self.device(), self.queue());

		// Each half covers less of the scene, so it has less content and smaller layers to hold
		let too_much_to_hold = matches!(
			error,
			VelloRenderError::ResourceTextureOverflow { .. } | VelloRenderError::IntermediateTexture(IntermediateTextureError::TooLarge { .. })
		);
		if !too_much_to_hold || split_depth > MAX_SPLIT_DEPTH || size.max_element() <= 1 {
			// A failed render leaves its area transparent rather than taking down the editor
			log::error!("Vello GPU failed to render: {error}");
			self.failure.get_or_insert_with(|| error.to_string());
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
		let executor = self.executor;
		let halves = halves.map(|(offset, half_size)| {
			let half_target = executor.request_texture_with_format(half_size, target.format());
			let half_view = Affine::translate((-(offset.x as f64), -(offset.y as f64))) * view;
			let rendered = self.render_once(draw, half_view, half_size, &half_target, target_alpha);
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
			self.failure.get_or_insert_with(|| error.to_string());
			clear(device, queue, target);
			return;
		}

		for (offset, half_size, half_view, half_target, rendered) in halves {
			if let Err(half_error) = rendered {
				self.render_halves(draw, half_view, half_size, &half_target, target_alpha, half_error, split_depth + 1);
			}

			let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_split_copy") });
			encoder.copy_texture_to_texture(
				half_target.as_image_copy(),
				wgpu::TexelCopyTextureInfo {
					origin: wgpu::Origin3d { x: offset.x, y: offset.y, z: 0 },
					..target.as_image_copy()
				},
				half_target.size(),
			);
			queue.submit([encoder.finish()]);
		}
	}

	/// Renders the scene `draw` draws into `target`, a texture of `size`, in a single Vello GPU render.
	fn render_once(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, target: &wgpu::Texture, target_alpha: TargetAlpha) -> Result<(), VelloRenderError> {
		let max_texture_size = self.device().limits().max_texture_dimension_2d;
		let max_size = max_texture_size.min(u16::MAX as u32);
		let (mut scene, mut images, apron) = self.draw_scene(draw, view, size, max_texture_size, largest_apron(size, max_size));

		// Content reading what lies beneath it past the scene's edges stops its drawing for one grown by as much, of which the target takes the middle
		if let Some(apron) = apron
			&& let Some(grown_size) = grown_render_size(size, apron, max_size)
		{
			self.discard_scene(scene, images);
			let grown_view = Affine::translate((apron as f64, apron as f64)) * view;
			let (scene, images, _) = self.draw_scene(draw, grown_view, grown_size, max_texture_size, 0);

			let grown_target = self.executor.request_texture_with_format(grown_size, target.format());
			let rendered = self.submit(&scene, images, max_texture_size, &grown_target, target_alpha, true);
			self.canvas.spare_scenes.push(scene);

			let mut encoder = self.device().create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_grown_copy") });
			encoder.copy_texture_to_texture(
				wgpu::TexelCopyTextureInfo {
					origin: wgpu::Origin3d { x: apron, y: apron, z: 0 },
					..grown_target.as_image_copy()
				},
				target.as_image_copy(),
				wgpu::Extent3d {
					width: size.x,
					height: size.y,
					depth_or_array_layers: 1,
				},
			);
			self.queue().submit([encoder.finish()]);
			return rendered;
		}

		// Later content reading farther past the edges than a grown render holds leaves the scene to draw again, reading only what it holds
		if apron.is_some() {
			self.discard_scene(scene, images);
			(scene, images, _) = self.draw_scene(draw, view, size, max_texture_size, 0);
		}

		let rendered = self.submit(&scene, images, max_texture_size, target, target_alpha, true);
		// Once the render that draws it is submitted, the scene is free to reuse
		self.canvas.spare_scenes.push(scene);
		rendered
	}

	/// Draws the scene `draw` draws for a render of `size` placed by `view`, which renders its effects groups as they're drawn.
	/// It stops at the first content reading what lies beneath it past its edges by at most `largest_apron` pixels, then returns how far past them all of it reads.
	fn draw_scene(&mut self, draw: &mut dyn FnMut(&mut VelloSceneBuilder), view: Affine, size: UVec2, max_texture_size: u32, largest_apron: u32) -> (vello_gpu::Scene, Vec<SceneImage>, Option<u32>) {
		let (width, height) = (size.x as u16, size.y as u16);
		let mut scene = self.canvas.spare_scenes.pop().unwrap_or_else(|| vello_gpu::Scene::new(width, height));
		scene.reset_and_resize(width, height);

		let (drawing_effects_content, drawing_coarse_content) = (self.drawing_effects_content, self.drawing_coarse_content);
		let glyph_resources: &VelloRenderer = self.renderer;
		let mut builder = VelloSceneBuilder::from_vello(scene, view, max_texture_size)
			.with_glyph_resources(glyph_resources)
			.with_effects_renderer(self)
			.stopping_for_an_apron_up_to(largest_apron)
			.drawing_effects_content(drawing_effects_content)
			.drawing_coarse_content(drawing_coarse_content);
		draw(&mut builder);
		let apron = (!builder.drew_everything()).then(|| builder.backdrop_apron());
		let (scene, images) = builder.finish();
		(scene, images, apron)
	}

	/// Sets aside a drawn scene without rendering it, freeing the effects results it draws for reuse.
	fn discard_scene(&mut self, scene: vello_gpu::Scene, images: Vec<SceneImage>) {
		for image in images {
			if let SceneImage::Rendered(texture) = image {
				self.canvas.effect_textures.release(texture);
			}
		}
		self.canvas.spare_scenes.push(scene);
	}

	/// Renders a drawn scene, with the images it draws, into `target`, a texture of the scene's size, in a single Vello GPU render.
	/// The effects results it draws are freed for reuse after it, even if it fails when `release_failed`.
	fn submit(
		&mut self,
		scene: &vello_gpu::Scene,
		images: Vec<SceneImage>,
		max_texture_size: u32,
		target: &wgpu::Texture,
		target_alpha: TargetAlpha,
		release_failed: bool,
	) -> Result<(), VelloRenderError> {
		let device = self.device();
		let (width, height) = (scene.width(), scene.height());
		let size = UVec2::new(width as u32, height as u32);

		// Locked from here to the submission, so drawing a scene doesn't hold up other uses of the queue
		let queue = self.queue().lock();

		// Each render submits its own encoder, since Vello GPU stages its uploads for the next submission
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_render") });

		// Supply the textures of the images the scene draws, under the IDs it drew them with
		let mut texture_bindings = TextureBindings::new();
		let mut held = Vec::new();
		for (id, image) in images.iter().enumerate() {
			let view = match image {
				SceneImage::Texture(source) => {
					let premultiplied = self.executor.request_texture(UVec2::new(source.width(), source.height()));
					let view = premultiplied.create_view(&wgpu::TextureViewDescriptor::default());
					let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
					self.renderer.alpha_conversion.premultiply(device, &mut encoder, &source_view, source.format().is_srgb(), &view);
					held.push(premultiplied);
					Some(view)
				}
				_ => self
					.canvas
					.images
					.prepare(self.executor, &queue, &mut encoder, &mut self.canvas.effect_textures, self.renderer, image, max_texture_size, &mut held),
			};

			// Adjustments draw a copy of the texture they're carried out on
			let view = match image {
				SceneImage::Raster { raster, adjustments } if !adjustments.is_empty() => view.and_then(|_| {
					let effects = (&self.renderer.effect_passes, &mut self.canvas.effect_textures);
					self.canvas
						.images
						.prepare_adjusted(self.executor, &queue, effects, raster, adjustments, max_texture_size, self.renderer.precise_format, &mut held)
				}),
				_ => view,
			};

			if let Some(view) = view {
				texture_bindings.insert(TextureId(id as u64), view);
			}
		}

		// Vello GPU renders premultiplied, which is converted to straight alpha unless the target wants it premultiplied
		let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
		let premultiplied_target = (target_alpha == TargetAlpha::Straight).then(|| self.executor.request_texture(size));
		let premultiplied_view = match &premultiplied_target {
			Some(texture) => texture.create_view(&wgpu::TextureViewDescriptor::default()),
			None => target_view.clone(),
		};
		let target_init = TargetInit::Clear(ClearSettings::Viewport { color: peniko::Color::TRANSPARENT });

		// Vello GPU stages this render's uploads into resources every render shares, so another can't stage its own until this one is submitted
		let mut gpu = self.renderer.gpu.lock().unwrap_or_else(PoisonError::into_inner);
		let (renderer, resources) = &mut *gpu;
		let rendered = renderer.render(
			scene,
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

		if rendered.is_ok() && target_alpha == TargetAlpha::Straight {
			self.renderer.alpha_conversion.unpremultiply(device, &mut encoder, &premultiplied_view, &target_view);
		}

		// Submitted even after a failure, since it also prepares the textures of the scene's images
		queue.submit([encoder.finish()]);
		drop((gpu, queue));
		self.executor.note_textures_in_use();

		// Once the render that draws them is submitted, its effects results are free to reuse, unless a failed render leaves them still to draw
		if rendered.is_ok() || release_failed {
			for image in images {
				if let SceneImage::Rendered(texture) = image {
					self.canvas.effect_textures.release(texture);
				}
			}
		}

		rendered
	}
}

impl GlyphResources for VelloRenderer {
	fn with_resources(&self, draw: &mut dyn FnMut(&mut Resources)) {
		// Glyph runs are drawn without the atlas cache, so they only touch the CPU-side outline caches the lock guards
		let mut gpu = self.gpu.lock().unwrap_or_else(PoisonError::into_inner);
		draw(&mut gpu.1);
	}
}

impl EffectsRenderer for RenderContext<'_> {
	fn renders_effects(&self) -> bool {
		self.renderer.effect_passes.renders_working_formats
	}

	fn render_effects(
		&mut self,
		size: UVec2,
		view: Affine,
		effects: &Effects,
		layers: &EffectLayers,
		fill: f32,
		opacity: f32,
		effect_to_pixels: DAffine2,
		frame: Option<graphic_types::resampling::EffectFrame>,
		backdrop: Option<(&wgpu::Texture, Affine)>,
		capture: Option<EffectCapture>,
		coarse_render: Option<&CoarseRender>,
		draw_paint: &mut dyn FnMut(usize, &mut VelloSceneBuilder),
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
	) -> Vec<(wgpu::Texture, BlendMode)> {
		let drawing_outer_content = std::mem::replace(&mut self.drawing_effects_content, true);
		let content_texture = self.canvas.effect_textures.acquire(self.executor, size, self.renderer.precise_format);
		self.render_area(draw, view, size, &content_texture, TargetAlpha::Premultiplied);

		// The content again, coarser and wider, for the effects reading around each pixel there
		let coarse_content = coarse_render.map(|coarse_render| {
			let texture = self.canvas.effect_textures.acquire(self.executor, coarse_render.size, self.renderer.precise_format);
			let drawing_outer_coarse_content = std::mem::replace(&mut self.drawing_coarse_content, true);
			self.render_area(draw, coarse_render.view, coarse_render.size, &texture, TargetAlpha::Premultiplied);
			self.drawing_coarse_content = drawing_outer_coarse_content;
			texture
		});

		// The effects' drawn paints, each rendered over the same pixels as the content
		let paint_count = effects.operations().map(|operation| operation.drawn_paints().count()).sum();
		let paint_textures: Vec<wgpu::Texture> = (0..paint_count)
			.map(|index| {
				let paint_texture = self.canvas.effect_textures.acquire(self.executor, size, self.renderer.precise_format);
				self.render_area(&mut |scene| draw_paint(index, scene), view, size, &paint_texture, TargetAlpha::Premultiplied);
				paint_texture
			})
			.collect();
		self.drawing_effects_content = drawing_outer_content;

		let queue = self.queue().lock();
		let effect_textures = &mut self.canvas.effect_textures;
		let effect_passes = &self.renderer.effect_passes;
		let results = effect_passes.apply(
			self.executor,
			&queue,
			effect_textures,
			&content_texture,
			effects,
			layers,
			fill,
			opacity,
			effect_to_pixels,
			frame,
			&paint_textures,
			backdrop,
			capture,
			coarse_content.as_ref().zip(coarse_render),
		);
		effect_textures.release(content_texture);
		coarse_content.into_iter().for_each(|coarse_content| effect_textures.release(coarse_content));
		paint_textures.into_iter().for_each(|paint_texture| effect_textures.release(paint_texture));

		results
	}

	fn render_backdrop(&mut self, scene: &vello_gpu::Scene, images: &[SceneImage], max_texture_size: u32) -> Option<wgpu::Texture> {
		let size = UVec2::new(scene.width() as u32, scene.height() as u32);
		let backdrop = self.canvas.effect_textures.acquire(self.executor, size, self.renderer.precise_format);

		// A failed render leaves the scene to go on drawing what it drew, so the results it draws stay in use
		match self.submit(scene, images.to_vec(), max_texture_size, &backdrop, TargetAlpha::Premultiplied, false) {
			Ok(()) => Some(backdrop),
			Err(error) => {
				log::error!("Vello GPU failed to render what lies beneath content reading it: {error}");
				self.failure.get_or_insert_with(|| error.to_string());
				self.canvas.effect_textures.release(backdrop);
				None
			}
		}
	}
}

/// The widest apron of pixels past each edge that a render of `size` can grow by and still fit a texture of `max_size`.
fn largest_apron(size: UVec2, max_size: u32) -> u32 {
	max_size.saturating_sub(size.max_element()) / 2
}

/// The size of a render of `size` grown by an `apron` of pixels past each edge, or `None` without one or if it's too large for a texture of `max_size`.
fn grown_render_size(size: UVec2, apron: u32, max_size: u32) -> Option<UVec2> {
	(apron > 0 && apron <= largest_apron(size, max_size)).then(|| size + UVec2::splat(2 * apron))
}

/// Leaves `target` transparent.
fn clear(device: &wgpu::Device, queue: &Queue, target: &wgpu::Texture) {
	let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("vello_gpu_clear") });
	clear_texture(&mut encoder, &target.create_view(&wgpu::TextureViewDescriptor::default()));
	queue.submit([encoder.finish()]);
}

/// Identifies the pixels behind an image texture: a blob of CPU pixels or an image.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ImageKey {
	Blob(u64),
	Raster(u64),
}

/// A premultiplied copy of an image's pixels that Vello GPU samples as an external texture.
struct ImageTexture {
	texture: TextureWeakRef,
	last_used: u64,
	/// The image's pixels copied into the texture, which is freed once they're gone since they can't be drawn again.
	raster: Option<WeakImage>,
	/// Copies with runs of adjustments carried out on them, one for each run the image is drawn with.
	adjusted: Vec<AdjustedTexture>,
	/// The raster's straight linear colors in 32-bit floats that adjustments are carried out from, kept while any adjusted copy is.
	adjustment_source: Option<TextureWeakRef>,
}

/// A copy of an image's texture with a run of adjustments carried out on it, made over for another run.
struct AdjustedTexture {
	texture: TextureWeakRef,
	run_hash: u64,
	last_used: u64,
}

/// The textures of the images recent renders drew, parked in the texture pool between renders.
#[derive(Default)]
struct ImageTextures {
	textures: HashMap<ImageKey, ImageTexture>,
	generator_tiles: HashMap<GeneratorTile, TextureWeakRef>,
	render_count: u64,
}

impl ImageTextures {
	/// A view of the premultiplied texture for `image`, uploading CPU pixels or rendering a generator's tile the first time they're drawn.
	#[expect(clippy::too_many_arguments)]
	fn prepare(
		&mut self,
		executor: &WgpuExecutor,
		queue: &wgpu::Queue,
		encoder: &mut wgpu::CommandEncoder,
		effect_textures: &mut EffectTextures,
		renderer: &VelloRenderer,
		image: &SceneImage,
		max_texture_size: u32,
		held: &mut Vec<Texture>,
	) -> Option<wgpu::TextureView> {
		let key = match image {
			SceneImage::Pixels(data) => ImageKey::Blob(data.data.id()),
			SceneImage::Raster { raster, .. } => ImageKey::Raster(raster.buffer_id()),
			SceneImage::GeneratorTile { pattern, tile } => {
				let texture = match self.generator_tiles.get(tile).and_then(TextureWeakRef::upgrade) {
					Some(texture) => texture,
					None => {
						let texture = GeneratorPasses::tile_texture(executor, GeneratorTile::SAMPLES);
						let (corner, texel) = tile.corner_and_texel();
						renderer.generator_passes.render_tile(executor, queue, encoder, held, &texture, pattern, corner, texel);
						renderer.effect_passes.record_mipmaps(executor, encoder, effect_textures, &texture);
						self.generator_tiles.insert(*tile, texture.downgrade());
						texture
					}
				};
				let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
				held.push(texture);
				return Some(view);
			}
			// Effects results are premultiplied already
			SceneImage::Rendered(texture) => return Some(texture.create_view(&wgpu::TextureViewDescriptor::default())),
			SceneImage::Texture(_) => return None,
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
					SceneImage::Raster { raster, .. } => {
						let (pixels, width, height) = raster.to_flat_u8();
						upload_pixels(executor, queue, &pixels, width, height, peniko::ImageAlphaType::Alpha, max_texture_size)?
					}
					SceneImage::Rendered(_) | SceneImage::Texture(_) | SceneImage::GeneratorTile { .. } => return None,
				};
				let raster = match image {
					SceneImage::Raster { raster, .. } => Some(raster.downgrade()),
					SceneImage::Pixels(_) | SceneImage::Texture(_) | SceneImage::Rendered(_) | SceneImage::GeneratorTile { .. } => None,
				};
				self.textures.insert(
					key.clone(),
					ImageTexture {
						texture: texture.downgrade(),
						last_used: 0,
						raster,
						adjusted: Vec::new(),
						adjustment_source: None,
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

	/// A view of the copy of the texture of the `raster` already prepared, with the `run` of adjustments carried out on it, in the `precise_format`.
	#[expect(clippy::too_many_arguments)]
	fn prepare_adjusted(
		&mut self,
		executor: &WgpuExecutor,
		queue: &wgpu::Queue,
		effects: (&EffectPasses, &mut EffectTextures),
		raster: &Image,
		run: &[Adjustment],
		max_texture_size: u32,
		precise_format: wgpu::TextureFormat,
		held: &mut Vec<Texture>,
	) -> Option<wgpu::TextureView> {
		let (effect_passes, effect_textures) = effects;
		let run: Vec<&Adjustment> = run.iter().collect();
		let run_hash = adjustment_run_hash(&run);
		let render_count = self.render_count;
		let image_texture = self.textures.get_mut(&ImageKey::Raster(raster.buffer_id()))?;
		let image = image_texture.texture.upgrade()?;

		// A run seen before has its copy
		let seen = (image_texture.adjusted.iter_mut()).find(|copy| copy.run_hash == run_hash).and_then(|copy| {
			copy.last_used = render_count;
			copy.texture.upgrade()
		});
		if let Some(copy) = seen {
			let view = copy.create_view(&wgpu::TextureViewDescriptor::default());
			held.push(copy);
			return Some(view);
		}
		image_texture.adjusted.retain(|copy| copy.run_hash != run_hash);

		// A run that changes no color draws the texture itself
		let prepared = effect_textures.prepare_adjustments(executor, queue, &run);
		if prepared.is_empty() {
			return Some(image.create_view(&wgpu::TextureViewDescriptor::default()));
		}

		// A new run takes over the copy longest unused, as when dragging a slider makes a new run every render
		let reusable = (image_texture.adjusted.iter().enumerate())
			.filter(|(_, copy)| copy.last_used < render_count)
			.min_by_key(|(_, copy)| copy.last_used)
			.map(|(index, _)| index);
		if let Some(index) = reusable {
			image_texture.adjusted.swap_remove(index);
		}
		let copy = executor.request_texture_with_mips(UVec2::new(image.width(), image.height()), precise_format, image.mip_level_count());

		// Adjusting the raster's own colors, rather than its 8-bit premultiplied texture, keeps faint colors from banding and steps landing as on the CPU
		let source = match image_texture.adjustment_source.as_ref().and_then(TextureWeakRef::upgrade) {
			Some(source) => Some(source),
			None => {
				let source = upload_adjustment_source(executor, queue, raster.data(), max_texture_size);
				image_texture.adjustment_source = source.as_ref().map(Texture::downgrade);
				source
			}
		};
		let (source, straight_linear) = match &source {
			Some(source) => (source, true),
			None => (&image, false),
		};

		effect_passes.adjust_image(executor, queue, effect_textures, source, straight_linear, &prepared, &copy);
		image_texture.adjusted.push(AdjustedTexture {
			texture: copy.downgrade(),
			run_hash,
			last_used: render_count,
		});

		let view = copy.create_view(&wgpu::TextureViewDescriptor::default());
		held.push(copy);
		Some(view)
	}

	fn free_unused(&mut self) {
		let render_count = self.render_count;
		let kept = |key: &ImageKey, image_texture: &ImageTexture| match key {
			// CPU pixels get a new blob ID at every render, so a blob this render didn't draw is unlikely to return
			ImageKey::Blob(_) => image_texture.last_used == render_count,
			ImageKey::Raster(_) => image_texture.last_used == render_count || image_texture.raster.as_ref().is_some_and(WeakImage::is_alive),
		};

		self.textures.retain(|key, image_texture| kept(key, image_texture) && image_texture.texture.upgrade().is_some());
		self.generator_tiles.retain(|_, texture| texture.upgrade().is_some());

		self.textures.values_mut().for_each(|image_texture| {
			image_texture.adjusted.retain(|copy| copy.texture.upgrade().is_some());
			if image_texture.adjusted.is_empty() {
				image_texture.adjustment_source = None;
			}
		});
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
	let pixels = match factor {
		1 => premultiplied,
		_ => box_downscale(&premultiplied, width, height, factor).into_iter().map(|average| average.round() as u8).collect(),
	};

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

/// Averages each `factor` by `factor` block of RGBA pixels, letting blocks at the right and bottom edges average only the pixels they have.
fn box_downscale<Channel: Copy + Into<f32>>(pixels: &[Channel], width: u32, height: u32, factor: u32) -> Vec<f32> {
	let (output_width, output_height) = (width.div_ceil(factor), height.div_ceil(factor));
	let mut output = Vec::with_capacity((output_width * output_height * 4) as usize);

	for output_y in 0..output_height {
		for output_x in 0..output_width {
			let mut sums = [0_f32; 4];
			let mut count = 0;

			for y in (output_y * factor)..((output_y + 1) * factor).min(height) {
				for x in (output_x * factor)..((output_x + 1) * factor).min(width) {
					let index = ((y * width + x) * 4) as usize;
					for (sum, &channel) in sums.iter_mut().zip(&pixels[index..index + 4]) {
						*sum += channel.into();
					}
					count += 1;
				}
			}

			output.extend(sums.map(|sum| sum / count as f32));
		}
	}

	output
}

/// Uploads a raster's straight linear colors as one level of 32-bit floats, the size [`upload_pixels`] makes them, so adjustments read the CPU's exact values.
/// A raster too large for one texture is averaged down to fit on premultiplied gamma-encoded channels, as [`upload_pixels`] averages them.
fn upload_adjustment_source(executor: &WgpuExecutor, queue: &wgpu::Queue, image: &PixelGrid<core_types::Color>, max_texture_size: u32) -> Option<Texture> {
	let (width, height) = (image.width, image.height);
	if width == 0 || height == 0 {
		return None;
	}

	let factor = image_downscale_factor(width, height, max_texture_size);
	let (texture_width, texture_height) = image_texture_size(width, height, max_texture_size);
	let downscaled: Vec<f32>;
	let texels: &[f32] = if factor == 1 {
		bytemuck::cast_slice(&image.data)
	} else {
		let premultiplied: Vec<f32> = (image.data.iter())
			.flat_map(|color| {
				let [r, g, b, a] = color.to_gamma_srgb_channels();
				[r * a, g * a, b * a, a]
			})
			.collect();
		let averaged = box_downscale(&premultiplied, width, height, factor);
		downscaled = (averaged.as_chunks::<4>().0.iter())
			.flat_map(|&[r, g, b, a]| {
				if a <= 0. {
					return [0.; 4];
				}
				let color = core_types::Color::from_gamma_srgb_channels(r / a, g / a, b / a, a);
				[color.r(), color.g(), color.b(), a]
			})
			.collect();
		&downscaled
	};
	let format = wgpu::TextureFormat::Rgba32Float;

	let size = wgpu::Extent3d {
		width: texture_width,
		height: texture_height,
		depth_or_array_layers: 1,
	};
	let texture = executor.request_texture_with_format(UVec2::new(texture_width, texture_height), format);
	queue.write_texture(
		wgpu::TexelCopyTextureInfo {
			texture: &texture,
			mip_level: 0,
			origin: wgpu::Origin3d::ZERO,
			aspect: wgpu::TextureAspect::All,
		},
		bytemuck::cast_slice(texels),
		wgpu::TexelCopyBufferLayout {
			offset: 0,
			bytes_per_row: Some(16 * texture_width),
			rows_per_image: Some(texture_height),
		},
		size,
	);

	Some(texture)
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
	premultiply_pipeline: wgpu::RenderPipeline,
	/// The parameters for a source whose format stores linear values.
	linear_source_parameters: wgpu::Buffer,
	/// The parameters for a source whose format decodes sRGB on load.
	srgb_source_parameters: wgpu::Buffer,
}

impl AlphaConversion {
	fn new(device: &wgpu::Device) -> Self {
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

		let create_pipeline = |label: &str, entry_point: &str| {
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
						format: TEXTURE_FORMAT,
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
			unpremultiply_pipeline: create_pipeline("vello_unpremultiply_pipeline", "unpremultiply"),
			premultiply_pipeline: create_pipeline("vello_premultiply_pipeline", "premultiply"),
			linear_source_parameters: create_parameters("vello_alpha_linear_source", 0),
			srgb_source_parameters: create_parameters("vello_alpha_srgb_source", 1),
			bind_group_layout,
		}
	}

	fn unpremultiply(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, target: &wgpu::TextureView) {
		self.run(device, encoder, &self.unpremultiply_pipeline, &self.linear_source_parameters, source, target);
	}

	fn premultiply(&self, device: &wgpu::Device, encoder: &mut wgpu::CommandEncoder, source: &wgpu::TextureView, source_is_srgb: bool, target: &wgpu::TextureView) {
		let parameters = if source_is_srgb { &self.srgb_source_parameters } else { &self.linear_source_parameters };
		self.run(device, encoder, &self.premultiply_pipeline, parameters, source, target);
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
