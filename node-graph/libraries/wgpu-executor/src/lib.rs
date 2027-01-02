mod buffer;
mod context;
mod deferred_svg_images;
mod overlay_contrast;
mod pipeline;
mod raster_readback;
mod texture_cache;
pub mod texture_conversion;
mod vello_adjustments;
mod vello_effects;
mod vello_generators;
mod vello_render;

use crate::overlay_contrast::OverlayContrast;
use crate::texture_cache::TextureCache;
use crate::vello_render::VelloRenderer;
pub use crate::vello_render::{MAX_LAYER_RENDER_SIZE, VelloCanvas};
use glam::{DAffine2, UVec2};
use graphene_application_io::{ApplicationIo, EditorApi};
use std::sync::Arc;
use std::sync::{Mutex, OnceLock, PoisonError};
use wgpu::util::DeviceExt;

pub use buffer::Buffer;
pub use context::Context as WgpuContext;
pub use context::ContextBuilder as WgpuContextBuilder;
pub use deferred_svg_images::{SvgPlaceholderError, SvgPlaceholderRenders, svg_placeholders_in_view};
pub use pipeline::Pipeline as WgpuPipeline;
pub use pipeline::PipelineCache as WgpuPipelineCache;
pub use pipeline::PipelineError as WgpuPipelineError;
pub use raster_types::Texture;
pub use rendering::vello_scene_builder::VelloSceneBuilder;
pub use wgpu::Backends as WgpuBackends;
pub use wgpu::Features as WgpuFeatures;
pub use wgpu_sync::CurrentSurfaceTexture as WgpuCurrentSurfaceTexture;
pub use wgpu_sync::Instance as WgpuInstance;
pub use wgpu_sync::Queue as WgpuQueue;
pub use wgpu_sync::Surface as WgpuSurface;

#[cfg(not(target_family = "wasm"))]
const TEXTURE_CACHE_SIZE: u64 = 1024 * 1024 * 1024; // 1GB
#[cfg(target_family = "wasm")]
const TEXTURE_CACHE_SIZE: u64 = 512 * 1024 * 1024; // 512MB

#[derive(dyn_any::DynAny, Clone)]
pub struct WgpuExecutor {
	inner: Arc<WgpuExecutorInner>,
}

impl WgpuExecutor {
	pub fn context(&self) -> &WgpuContext {
		&self.inner.context
	}
}

#[derive(dyn_any::DynAny)]
pub struct WgpuExecutorInner {
	context: WgpuContext,
	texture_cache: std::sync::Mutex<TextureCache>,
	vello_renderer: VelloRenderer,
	/// The canvas the node graph renders documents on.
	document_canvas: Mutex<VelloCanvas>,
	/// The pass [`WgpuExecutor::draw_contrasting_marks`] runs, made when first used.
	overlay_contrast: OnceLock<OverlayContrast>,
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
		Ok(self.render_vello_and_failure(size, view, draw)?.0)
	}

	/// Like [`Self::render_vello`], but failing rather than leaving transparent a part Vello GPU fails to render, for a render read back as data.
	pub fn try_render_vello(&self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut VelloSceneBuilder)) -> Result<Texture, CompleteRenderError> {
		match self.render_vello_and_failure(size, view, draw)? {
			(_, Some(failure)) => Err(CompleteRenderError::Incomplete(failure)),
			(texture, None) => Ok(texture),
		}
	}

	/// The texture [`Self::render_vello`] renders, with the first failure that left part of it transparent.
	fn render_vello_and_failure(&self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut VelloSceneBuilder)) -> Result<(Texture, Option<String>), RenderError> {
		let limit = self.context().device.limits().max_texture_dimension_2d;
		if size.x > limit || size.y > limit {
			return Err(RenderError::TextureLimit { size, limit });
		}

		let texture = self.request_texture(size);
		let view = vello_gpu::kurbo::Affine::new(view.to_cols_array());

		let mut canvas = self.inner.document_canvas.lock().unwrap_or_else(PoisonError::into_inner);
		let failure = self.inner.vello_renderer.render(self, &mut canvas, draw, view, size, &texture)?;

		Ok((texture, failure))
	}

	/// Renders a scene drawn beforehand, on a canvas the caller owns, into a new texture of the scene's size with straight alpha.
	pub fn render_vello_scene_on_canvas(&self, canvas: &mut VelloCanvas, scene: VelloSceneBuilder) -> Texture {
		let texture = self.request_texture(UVec2::new(scene.width() as u32, scene.height() as u32));

		self.inner.vello_renderer.render_scene(self, canvas, scene, &texture);

		texture
	}

	/// A copy of `artwork` drawn over by `pins` and then `marks`, each of the marks' pixels in the color contrasting with what's beneath it, so they show over any color.
	/// That color is the inverse of what's beneath, with each channel moved to half its range from there where the inverse lies nearer. Over nothing it's white.
	/// It's `None` without any of the three.
	pub fn draw_contrasting_marks(&self, artwork: Option<&Texture>, pins: Option<&Texture>, marks: Option<&Texture>) -> Option<Texture> {
		let pass = self.inner.overlay_contrast.get_or_init(|| OverlayContrast::new(&self.context().device));
		pass.run(self, artwork, pins, marks)
	}

	/// Reads a texture's pixels back to the CPU, as tightly packed rows of the bytes its format stores, waiting on the GPU.
	/// Fails in a browser, which hands over the pixels only once control returns to it.
	pub fn read_texture_pixels(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, ReadbackError> {
		let device = &self.context().device;
		let (width, height) = (texture.width(), texture.height());
		let Some(pixel_bytes) = texture.format().block_copy_size(None) else {
			return Err(ReadbackError::UnreadableFormat);
		};
		let row_bytes = width * pixel_bytes;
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

	pub fn request_texture(&self, size: UVec2) -> Texture {
		self.request_texture_with_format(size, wgpu::TextureFormat::Rgba8Unorm)
	}

	pub fn request_texture_with_format(&self, size: UVec2, format: wgpu::TextureFormat) -> Texture {
		self.request_texture_with_mips(size, format, 1)
	}

	pub fn request_texture_with_mips(&self, size: UVec2, format: wgpu::TextureFormat, mip_level_count: u32) -> Texture {
		self.inner.texture_cache.lock().unwrap().request_texture(self.context(), size, format, mip_level_count)
	}

	/// Counts the texture cache's textures in use as just requested (see [`TextureCache::note_in_use`]).
	pub(crate) fn note_textures_in_use(&self) {
		self.inner.texture_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).note_in_use();
	}

	/// Frees the texture cache's idle textures past its limit that no render has used recently, as a render finishes (see [`TextureCache::trim_stale`]).
	pub(crate) fn trim_texture_cache(&self) {
		self.inner.texture_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner).trim_stale();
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

	/// The executor GPU tests run on, on the context [`WgpuContext::for_tests`] makes, or `None` without a GPU.
	#[cfg(not(target_family = "wasm"))]
	pub async fn for_tests() -> Option<Self> {
		Self::with_context(WgpuContext::for_tests().await?)
	}

	pub fn with_context(context: WgpuContext) -> Option<Self> {
		let vello_renderer = VelloRenderer::new(&context.device, &context.adapter);

		let texture_cache = TextureCache::new(TEXTURE_CACHE_SIZE);

		Some(Self {
			inner: Arc::new(WgpuExecutorInner {
				context,
				texture_cache: texture_cache.into(),
				vello_renderer,
				document_canvas: Mutex::default(),
				overlay_contrast: OnceLock::new(),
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

/// Why a render read back as data failed, which unlike one for display fails where Vello GPU leaves part of it transparent.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CompleteRenderError {
	#[error(transparent)]
	Render(#[from] RenderError),
	#[error("Vello GPU failed to render: {0}")]
	Incomplete(String),
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum DownloadError {
	#[error("Downloading a {width} by {height} image takes a {buffer_size} byte buffer, past the GPU's limit of {limit} bytes")]
	BufferTooLarge { width: u32, height: u32, buffer_size: u64, limit: u64 },
	#[error("The GPU couldn't make the buffer to download a {width} by {height} image: {reason}")]
	BufferUnmade { width: u32, height: u32, reason: String },
	#[error("The download of a {width} by {height} image was canceled before the GPU mapped its buffer")]
	Canceled { width: u32, height: u32 },
	#[error(transparent)]
	Map(#[from] wgpu::BufferAsyncError),
	#[error(transparent)]
	MappedRange(#[from] wgpu::MapRangeError),
}

/// Why an image's effects couldn't be carried out on its pixels.
#[derive(Debug, thiserror::Error)]
pub enum BakeError {
	#[error("The effects on a {width} by {height} image can't be carried out while its transform leaves it no area or isn't finite")]
	NoArea { width: u32, height: u32 },
	#[error("The effects on a {width} by {height} image can't be carried out, since this GPU can't render into the formats they work in")]
	UnsupportedFormats { width: u32, height: u32 },
	#[error("The effects on a {width} by {height} image reach too far to render")]
	ReachTooFar { width: u32, height: u32 },
	#[error("The effects on a {width} by {height} image reach too far past each pixel to render it in tiles the GPU can hold")]
	ReachPastTiles { width: u32, height: u32 },
	#[error("The GPU's textures and buffers can't hold a tile of a {width} by {height} image's render with its effects")]
	TileTooLarge { width: u32, height: u32 },
	#[error(transparent)]
	Image(#[from] raster_types::ImageError),
	#[error(transparent)]
	Render(#[from] CompleteRenderError),
	#[error(transparent)]
	Download(#[from] DownloadError),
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
