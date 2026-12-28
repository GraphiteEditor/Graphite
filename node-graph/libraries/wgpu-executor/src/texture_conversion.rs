use crate::{Buffer, DownloadError, WgpuContext, WgpuExecutor};
use core_types::Color;
use core_types::color::SRGBA8;
use core_types::list::{Item, List};
use core_types::ops::ConvertAsync;
use glam::UVec2;
use raster_types::{Brushwork, Image, PixelGrid, Texture};
use wgpu::Extent3d;

/// Converts a Brushwork texture to Image by downloading the underlying texture data.
///
/// Assumptions:
/// - 2D texture, mip level 0
/// - 4 bytes-per-pixel RGBA8
/// - Texture has COPY_SRC usage
struct RasterGpuToRasterCpuConverter {
	buffer: Buffer,
	width: u32,
	height: u32,
	unpadded_bytes_per_row: u32,
	padded_bytes_per_row: u32,
	_source: Texture,
}
/// The bytes in each row of a download buffer for an image `width` pixels wide, padded to the alignment copies need.
pub(crate) fn download_row_bytes(width: u32) -> u32 {
	let bytes_per_pixel = 4; // RGBA8
	(width * bytes_per_pixel).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
}

/// The buffer a texture of `width` by `height` pixels downloads into.
fn download_buffer(executor: &WgpuExecutor, width: u32, height: u32) -> Buffer {
	executor.create_buffer(&wgpu::BufferDescriptor {
		label: Some("texture_download_buffer"),
		size: download_row_bytes(width) as u64 * height as u64,
		usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
		mapped_at_creation: false,
	})
}

impl RasterGpuToRasterCpuConverter {
	fn new(executor: &WgpuExecutor, encoder: &mut wgpu::CommandEncoder, data_gpu: Brushwork) -> Self {
		let buffer = download_buffer(executor, data_gpu.data().width(), data_gpu.data().height());
		Self::with_buffer(encoder, data_gpu, buffer)
	}

	/// Copies the texture into the `buffer` made for its size, once the `encoder` is submitted.
	fn with_buffer(encoder: &mut wgpu::CommandEncoder, data_gpu: Brushwork, buffer: Buffer) -> Self {
		let size = UVec2::new(data_gpu.data().width(), data_gpu.data().height());
		Self::of_region(encoder, data_gpu.texture.clone(), UVec2::ZERO, size, buffer)
	}

	/// Copies a region of the texture into the `buffer` made for the region's size, once the `encoder` is submitted.
	fn of_region(encoder: &mut wgpu::CommandEncoder, texture: Texture, origin: UVec2, size: UVec2, buffer: Buffer) -> Self {
		let (width, height) = (size.x, size.y);
		let unpadded_bytes_per_row = width * 4;
		let padded_bytes_per_row = download_row_bytes(width);

		encoder.copy_texture_to_buffer(
			wgpu::TexelCopyTextureInfo {
				texture: &texture,
				mip_level: 0,
				origin: wgpu::Origin3d { x: origin.x, y: origin.y, z: 0 },
				aspect: wgpu::TextureAspect::All,
			},
			wgpu::TexelCopyBufferInfo {
				buffer: &buffer,
				layout: wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(padded_bytes_per_row),
					rows_per_image: Some(height),
				},
			},
			Extent3d {
				width,
				height,
				depth_or_array_layers: 1,
			},
		);

		Self {
			buffer,
			width,
			height,
			unpadded_bytes_per_row,
			padded_bytes_per_row,
			// Keep source texture alive
			_source: texture,
		}
	}

	async fn convert(self, device: &wgpu::Device) -> Result<Image, DownloadError> {
		let buffer_slice = self.buffer.slice(..);
		let (sender, receiver) = futures::channel::oneshot::channel();
		buffer_slice.map_async(wgpu::MapMode::Read, move |result| {
			let _ = sender.send(result);
		});

		#[cfg(not(target_family = "wasm"))]
		let map_result = {
			let _ = device.poll(wgpu::wgt::PollType::wait_indefinitely());
			receiver.await
		};

		// A WebGL2 fence only signals once control returns to the browser's event loop, so a wait can't block until the map completes
		#[cfg(target_family = "wasm")]
		let map_result = {
			let mut receiver = receiver;
			loop {
				let _ = device.poll(wgpu::wgt::PollType::Poll);
				match receiver.try_recv() {
					Ok(Some(result)) => break Ok(result),
					Ok(None) => {
						if !yield_to_event_loop().await {
							break Err(futures::channel::oneshot::Canceled);
						}
					}
					Err(canceled) => break Err(canceled),
				}
			}
		};

		let Ok(map_result) = map_result else {
			return Err(DownloadError::Canceled {
				width: self.width,
				height: self.height,
			});
		};
		map_result?;

		let view = buffer_slice.get_mapped_range()?;

		let row_stride = self.padded_bytes_per_row as usize;
		let row_bytes = self.unpadded_bytes_per_row as usize;
		let mut cpu_data: Vec<Color> = Vec::with_capacity((self.width * self.height) as usize);
		for row in 0..self.height as usize {
			let start = row * row_stride;
			let row_slice = &view[start..start + row_bytes];
			for &[red, green, blue, alpha] in row_slice.as_chunks::<4>().0 {
				cpu_data.push(SRGBA8::new(red, green, blue, alpha).into());
			}
		}

		drop(view);
		self.buffer.unmap();
		let cpu_image = PixelGrid {
			data: cpu_data,
			width: self.width,
			height: self.height,
		};

		Ok(Image::new(cpu_image))
	}
}

/// Resumes in a later task of the browser's event loop, returning false if one couldn't be scheduled.
#[cfg(target_family = "wasm")]
async fn yield_to_event_loop() -> bool {
	use futures::task::AtomicWaker;
	use std::sync::Arc;
	use std::sync::atomic::{AtomicBool, Ordering};
	use web_sys::wasm_bindgen::JsCast;
	use web_sys::wasm_bindgen::closure::Closure;

	#[derive(Default)]
	struct Timeout {
		fired: AtomicBool,
		waker: AtomicWaker,
	}
	let timeout = Arc::new(Timeout::default());

	// Only the shared flag is held across the wait below, keeping the future `Send` as `ConvertAsync` requires
	let scheduled = {
		let timeout = Arc::clone(&timeout);
		let callback = Closure::once_into_js(move || {
			timeout.fired.store(true, Ordering::Release);
			timeout.waker.wake();
		});
		web_sys::window().is_some_and(|window| window.set_timeout_with_callback(callback.unchecked_ref()).is_ok())
	};
	if !scheduled {
		return false;
	}

	std::future::poll_fn(|context| {
		timeout.waker.register(context.waker());
		if timeout.fired.load(Ordering::Acquire) {
			std::task::Poll::Ready(true)
		} else {
			std::task::Poll::Pending
		}
	})
	.await
}

/// Converts a `List<Brushwork>` to `List<Image>` by downloading texture data in one go then asynchronously maps all buffers and processes the results.
impl ConvertAsync<List<Image>, WgpuExecutor> for List<Brushwork> {
	async fn convert(self, executor: WgpuExecutor) -> List<Image> {
		let device = &executor.context().device;
		let queue = &executor.context().queue;

		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("batch_texture_download_encoder"),
		});

		let mut converters = Vec::new();
		let mut rows_meta = Vec::new();

		for row in self {
			let (element, attributes) = row.into_parts();
			converters.push(RasterGpuToRasterCpuConverter::new(&executor, &mut encoder, element));
			rows_meta.push(Item::from_parts((), attributes));
		}

		queue.submit([encoder.finish()]);

		let mut map_futures = Vec::new();
		for converter in converters {
			map_futures.push(converter.convert(device));
		}

		let map_results = futures::future::try_join_all(map_futures)
			.await
			.map_err(|_| "Failed to receive map result")
			.expect("Buffer mapping communication failed");

		map_results
			.into_iter()
			.zip(rows_meta)
			.map(|(element, row)| {
				let (_, attributes) = row.into_parts();
				Item::from_parts(element, attributes)
			})
			.collect()
	}
}

/// Converts single GPU raster to CPU by downloading texture data
impl ConvertAsync<Image, WgpuExecutor> for Brushwork {
	async fn convert(self, executor: WgpuExecutor) -> Image {
		let device = &executor.context().device;
		let queue = &executor.context().queue;

		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("single_texture_download_encoder"),
		});

		let converter = RasterGpuToRasterCpuConverter::new(&executor, &mut encoder, self);

		queue.submit([encoder.finish()]);

		converter.convert(device).await.expect("Failed to download texture data")
	}
}

impl WgpuExecutor {
	/// Downloads a region within the texture, which holds the pixels as of this call rather than when the future is polled.
	pub fn download_region(&self, texture: Texture, origin: UVec2, size: UVec2) -> impl Future<Output = Result<Image, DownloadError>> + use<> {
		let WgpuContext { device, queue, .. } = self.context();
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("texture_region_download_encoder"),
		});
		let converter = RasterGpuToRasterCpuConverter::of_region(&mut encoder, texture, origin, size, download_buffer(self, size.x, size.y));
		queue.submit([encoder.finish()]);

		let device = device.clone();
		async move { converter.convert(&device).await }
	}

	/// Downloads the GPU raster's pixels, failing rather than panicking when the GPU can't make or map the buffer they're copied into.
	pub async fn try_download(&self, raster: Brushwork) -> Result<Image, DownloadError> {
		let device = &self.context().device;
		let (width, height) = (raster.data().width(), raster.data().height());
		let buffer_size = download_row_bytes(width) as u64 * height as u64;
		let limit = device.limits().max_buffer_size;
		if buffer_size > limit {
			return Err(DownloadError::BufferTooLarge { width, height, buffer_size, limit });
		}

		// Popped in the reverse order they're pushed, before awaiting either, since the scopes can't be held across an await
		let out_of_memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
		let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
		let buffer = download_buffer(self, width, height);
		let (validation, out_of_memory) = (validation.pop(), out_of_memory.pop());
		if let Some(error) = validation.await.or(out_of_memory.await) {
			return Err(DownloadError::BufferUnmade {
				width,
				height,
				reason: error.to_string(),
			});
		}

		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
			label: Some("fallible_texture_download_encoder"),
		});
		let converter = RasterGpuToRasterCpuConverter::with_buffer(&mut encoder, raster, buffer);
		self.context().queue.submit([encoder.finish()]);

		converter.convert(device).await
	}
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
	use super::*;
	use futures::executor::block_on;

	#[test]
	fn a_region_downloads_the_pixels_it_covers_as_of_the_call() {
		let Some(executor) = block_on(WgpuExecutor::for_tests()) else { return };
		let size = UVec2::new(100, 70);
		let texture = executor.request_texture(size);

		// Colors of varied alpha that tell apart every pixel, with none fully transparent, whose colors aren't kept
		let pixel_at = |x: u32, y: u32| [x as u8, y as u8, (x + y) as u8, 255 - x as u8];
		let write = |pixels: &[u8]| {
			executor.context().queue.write_texture(
				texture.as_image_copy(),
				pixels,
				wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some(4 * size.x),
					rows_per_image: Some(size.y),
				},
				texture.size(),
			);
		};
		let pixels: Vec<u8> = (0..size.y).flat_map(|y| (0..size.x).flat_map(move |x| pixel_at(x, y))).collect();

		for (origin, region_size) in [(UVec2::ZERO, UVec2::splat(11)), (UVec2::new(37, 21), UVec2::splat(11)), (UVec2::new(94, 68), UVec2::new(6, 2))] {
			write(&pixels);
			let download = executor.download_region(texture.clone(), origin, region_size);
			write(&vec![0; pixels.len()]);

			let (downloaded, width, height) = block_on(download).expect("the region downloads").to_flat_u8();
			let expected: Vec<u8> = (0..region_size.y).flat_map(|y| (0..region_size.x).flat_map(move |x| pixel_at(origin.x + x, origin.y + y))).collect();
			assert_eq!((width, height), (region_size.x, region_size.y));
			assert_eq!(downloaded, expected, "{region_size} at {origin}");
		}
	}
}
