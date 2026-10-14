mod buffer;
mod context;
mod pipeline;
pub mod raster_effects;
pub mod raster_kernel;
pub mod shader_runtime;
mod texture_cache;
pub mod texture_conversion;
mod vello_render;

use crate::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;
use crate::texture_cache::TextureCache;
use crate::vello_render::VelloRenderer;
pub use crate::vello_render::{MAX_LAYER_RENDER_SIZE, VelloCanvas};
use glam::{DAffine2, UVec2};
use graphene_application_io::{ApplicationIo, EditorApi};
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};
use wgpu::util::DeviceExt;

pub use buffer::Buffer;
pub use context::Context as WgpuContext;
pub use context::ContextBuilder as WgpuContextBuilder;
pub use pipeline::Pipeline as WgpuPipeline;
pub use pipeline::PipelineCache as WgpuPipelineCache;
pub use pipeline::PipelineError as WgpuPipelineError;
pub use raster_types::Texture;
pub use rendering::vello_scene_builder::VelloSceneBuilder;
pub use wgpu::Backends as WgpuBackends;
pub use wgpu::Features as WgpuFeatures;
pub use wgpu::TextureFormat as WgpuTextureFormat;
pub use wgpu_sync::CurrentSurfaceTexture as WgpuCurrentSurfaceTexture;
pub use wgpu_sync::Instance as WgpuInstance;
pub use wgpu_sync::Queue as WgpuQueue;
pub use wgpu_sync::Surface as WgpuSurface;

#[cfg(not(target_family = "wasm"))]
const TEXTURE_CACHE_SIZE: u64 = 1024 * 1024 * 1024; // 1GB
#[cfg(target_family = "wasm")]
const TEXTURE_CACHE_SIZE: u64 = 512 * 1024 * 1024; // 512MB

/// The preferred format of raster textures, holding linear-light straight-alpha values.
pub const RASTER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// The raster texture format on adapters that can't render to [`RASTER_FORMAT`], or when `GRAPHITE_RASTER_FORMAT=f16` forces it.
pub const FALLBACK_RASTER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[derive(dyn_any::DynAny, Clone)]
pub struct WgpuExecutor {
	inner: Arc<WgpuExecutorInner>,
}

impl WgpuExecutor {
	pub fn context(&self) -> &WgpuContext {
		&self.inner.context
	}

	/// The format of every raster texture this executor creates, either [`RASTER_FORMAT`] or [`FALLBACK_RASTER_FORMAT`].
	pub fn raster_format(&self) -> wgpu::TextureFormat {
		self.inner.raster_format
	}
}

#[derive(dyn_any::DynAny)]
pub struct WgpuExecutorInner {
	context: WgpuContext,
	texture_cache: std::sync::Mutex<TextureCache>,
	raster_format: wgpu::TextureFormat,
	vello_renderer: VelloRenderer,
	/// The raster kernels renders carry out effects with, which aren't bound to the executor so they don't keep it alive.
	render_kernels: WgpuPipelineCache,
	/// The canvas the node graph renders documents on.
	document_canvas: Mutex<VelloCanvas>,
}

impl std::fmt::Debug for WgpuExecutor {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("WgpuExecutor").field("context", &self.context()).finish()
	}
}

impl<'a, T: ApplicationIo<Executor = WgpuExecutor>> From<&'a EditorApi<T>> for &'a WgpuExecutor {
	fn from(editor_api: &'a EditorApi<T>) -> Self {
		editor_api.application_io.as_ref().unwrap().gpu_executor().unwrap()
	}
}

impl WgpuExecutor {
	/// Renders the document scene `draw` draws, with its content placed by `view`, into a new texture of `size` with straight alpha.
	/// A render with more content than Vello GPU can hold calls `draw` again for each part it splits into.
	pub fn render_vello(&self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut VelloSceneBuilder)) -> Result<Texture, RenderError> {
		self.render_vello_with_format(size, view, draw, wgpu::TextureFormat::Rgba8Unorm)
	}

	/// Renders like [`Self::render_vello`], but into a new texture in [`Self::raster_format`] holding linear-light values, as a GPU raster's.
	pub fn render_vello_raster(&self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut VelloSceneBuilder)) -> Result<Texture, RenderError> {
		self.render_vello_with_format(size, view, draw, self.raster_format())
	}

	fn render_vello_with_format(&self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut VelloSceneBuilder), format: wgpu::TextureFormat) -> Result<Texture, RenderError> {
		let limit = self.context().device.limits().max_texture_dimension_2d;
		if size.x > limit || size.y > limit {
			return Err(RenderError::TextureLimit { size, limit });
		}

		let texture = self.request_texture_with_format(size, format);
		let view = vello_gpu::kurbo::Affine::new(view.to_cols_array());

		let mut canvas = self.inner.document_canvas.lock().unwrap_or_else(PoisonError::into_inner);
		self.inner.vello_renderer.render(self, &mut canvas, &self.render_kernels(), draw, view, size, &texture)?;

		Ok(texture)
	}

	/// Renders a scene drawn beforehand, on a canvas the caller owns, into a new texture of the scene's size with straight alpha.
	pub fn render_vello_scene_on_canvas(&self, canvas: &mut VelloCanvas, scene: VelloSceneBuilder) -> Texture {
		let texture = self.request_texture(UVec2::new(scene.width() as u32, scene.height() as u32));

		self.inner.vello_renderer.render_scene(self, canvas, &self.render_kernels(), scene, &texture);

		texture
	}

	/// Reads an `Rgba8Unorm` texture's pixels back to the CPU, as tightly packed rows, waiting on the GPU.
	/// Fails in a browser, which hands over the pixels only once control returns to it.
	pub fn read_texture_pixels(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, ReadbackError> {
		let device = &self.context().device;
		let (width, height) = (texture.width(), texture.height());
		let row_bytes = width * 4;
		let padded_row_bytes = row_bytes.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

		let buffer = device.create_buffer(&wgpu::BufferDescriptor {
			label: Some("texture_readback_buffer"),
			size: padded_row_bytes as u64 * height as u64,
			usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
			mapped_at_creation: false,
		});
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("texture_readback") });
		encoder.copy_texture_to_buffer(
			texture.as_image_copy(),
			wgpu::TexelCopyBufferInfo {
				buffer: &buffer,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(padded_row_bytes),
					rows_per_image: Some(height),
				},
			},
			texture.size(),
		);
		self.context().queue.lock().submit([encoder.finish()]);

		let (sender, receiver) = futures::channel::oneshot::channel();
		buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
			let _ = sender.send(result);
		});
		let _ = device.poll(wgpu::wgt::PollType::wait_indefinitely());
		// A poll on another thread can be the one running the callback, which may not have finished by the time this poll returns
		#[cfg(not(target_family = "wasm"))]
		let mapping = futures::executor::block_on(receiver).ok();
		#[cfg(target_family = "wasm")]
		let mapping = {
			let mut receiver = receiver;
			receiver.try_recv().ok().flatten()
		};
		let Some(mapping) = mapping else {
			return Err(ReadbackError::Unmapped);
		};
		mapping?;

		let mapped = buffer.slice(..).get_mapped_range()?;
		let pixels = mapped.chunks_exact(padded_row_bytes as usize).flat_map(|row| &row[..row_bytes as usize]).copied().collect();

		Ok(pixels)
	}

	pub fn pipeline_init<P: WgpuPipeline>(&self, pipeline: &WgpuPipelineCache) {
		pipeline.init::<P>(self);
	}

	/// The raster kernels a render carries out its effects groups' effects with, sharing their pipelines across renders.
	fn render_kernels(&self) -> WgpuPipelineCache {
		self.inner.render_kernels.bound_to::<RasterKernelRuntime>(self)
	}

	pub fn request_texture(&self, size: UVec2) -> Texture {
		self.request_texture_with_format(size, wgpu::TextureFormat::Rgba8Unorm)
	}

	pub fn request_texture_with_format(&self, size: UVec2, format: wgpu::TextureFormat) -> Texture {
		self.request_texture_with_mips(size, format, 1)
	}

	pub fn request_texture_with_mips(&self, size: UVec2, format: wgpu::TextureFormat, mip_level_count: u32) -> Texture {
		self.inner.texture_cache.lock().unwrap().request_texture(self.context(), size, format, mip_level_count)
	}

	pub fn create_buffer(&self, desc: &wgpu::BufferDescriptor) -> Buffer {
		self.context().device.create_buffer(desc).into()
	}

	pub fn create_buffer_init(&self, desc: &wgpu::util::BufferInitDescriptor) -> Buffer {
		self.context().device.create_buffer_init(desc).into()
	}
}

impl WgpuExecutor {
	#[cfg(not(target_family = "wasm"))]
	pub async fn new() -> Option<Self> {
		Self::with_context(WgpuContext::new().await?)
	}

	pub fn with_context(context: WgpuContext) -> Option<Self> {
		let raster_format = choose_raster_format(&context.adapter);
		let vello_renderer = VelloRenderer::new(&context.device, &context.adapter, raster_format);

		let texture_cache = TextureCache::new(TEXTURE_CACHE_SIZE);

		Some(Self {
			inner: Arc::new(WgpuExecutorInner {
				context,
				texture_cache: texture_cache.into(),
				raster_format,
				vello_renderer,
				document_canvas: Mutex::default(),
				render_kernels: WgpuPipelineCache::default(),
			}),
		})
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("No GPU is available")]
pub struct NoGpuError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RenderError {
	#[error("Render size {size} exceeds the GPU's texture size limit of {limit}")]
	TextureLimit { size: UVec2, limit: u32 },
	#[error("Render size {size} exceeds Vello GPU's limit")]
	VelloLimit { size: UVec2 },
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum ReadbackError {
	#[error("The texture's format can't be read back")]
	UnreadableFormat,
	#[error("The GPU didn't map the texture's pixels for reading")]
	Unmapped,
	#[error(transparent)]
	Map(#[from] wgpu::BufferAsyncError),
	#[error(transparent)]
	MappedRange(#[from] wgpu::MapRangeError),
}

fn choose_raster_format(adapter: &wgpu::Adapter) -> wgpu::TextureFormat {
	if std::env::var("GRAPHITE_RASTER_FORMAT").is_ok_and(|format| format == "f16") {
		return FALLBACK_RASTER_FORMAT;
	}

	if adapter.get_texture_format_features(RASTER_FORMAT).allowed_usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT) {
		RASTER_FORMAT
	} else {
		log::warn!("The GPU can't render to {RASTER_FORMAT:?}, so rasters fall back to {FALLBACK_RASTER_FORMAT:?}");
		FALLBACK_RASTER_FORMAT
	}
}
