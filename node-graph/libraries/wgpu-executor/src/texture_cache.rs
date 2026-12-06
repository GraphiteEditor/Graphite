use crate::WgpuContext;
use glam::UVec2;
use raster_types::Texture;
use std::collections::VecDeque;

pub(crate) struct TextureCache {
	/// Always sorted oldest-first by insertion/last-use order.
	textures: VecDeque<Texture>,
	max_free_bytes: u64,
}

impl TextureCache {
	pub fn new(max_free_bytes: u64) -> Self {
		Self {
			textures: VecDeque::new(),
			max_free_bytes,
		}
	}

	pub fn request_texture(&mut self, context: &WgpuContext, size: UVec2, format: wgpu::TextureFormat, mip_level_count: u32) -> Texture {
		let size = size.max(UVec2::ONE);

		if let Some(pos) = self.textures.iter().position(|texture| {
			UVec2::new(texture.width(), texture.height()) == size && texture.format() == format && texture.mip_level_count() == mip_level_count && !texture.is_shared() && !texture.is_weakly_shared()
		}) {
			let entry = self.textures.remove(pos).unwrap();
			let texture = entry.clone();
			self.textures.push_back(entry);
			return texture;
		}

		self.evict_until_fits(memory_size_estimate(size, format, mip_level_count));

		let usage = wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
		let texture: Texture = context
			.device
			.create_texture(&wgpu::TextureDescriptor {
				label: Some(&format!("cached_{}x{}", size.x, size.y)),
				size: wgpu::Extent3d {
					width: size.x,
					height: size.y,
					depth_or_array_layers: 1,
				},
				mip_level_count,
				sample_count: 1,
				dimension: wgpu::TextureDimension::D2,
				format,
				usage: usage & context.adapter.get_texture_format_features(format).allowed_usages,
				view_formats: &[],
			})
			.into();

		self.textures.push_back(texture.clone());

		texture
	}

	fn total_free_bytes(&self) -> u64 {
		self.textures.iter().filter(|texture| !texture.is_shared()).map(|texture| texture.memory_size_estimate()).sum()
	}

	fn evict_until_fits(&mut self, incoming_bytes: u64) {
		let mut free_bytes = self.total_free_bytes();
		let max_free_bytes = self.max_free_bytes;

		if free_bytes + incoming_bytes <= max_free_bytes {
			return;
		}

		for parked in [false, true] {
			self.textures.retain(|texture| {
				if free_bytes + incoming_bytes <= max_free_bytes {
					return true;
				}
				if !texture.is_shared() && texture.is_weakly_shared() == parked {
					free_bytes -= texture.memory_size_estimate();
					false
				} else {
					true
				}
			});
		}
	}
}

fn memory_size_estimate(size: UVec2, format: wgpu::TextureFormat, mip_level_count: u32) -> u64 {
	let texel_bytes = format.block_copy_size(None).unwrap_or(4) as u64;
	(0..mip_level_count)
		.map(|level| (size >> level).max(UVec2::ONE))
		.map(|level_size| level_size.x as u64 * level_size.y as u64 * texel_bytes)
		.sum()
}

trait TextureMemoryCostEstimateExt {
	fn memory_size_estimate(&self) -> u64;
}

impl TextureMemoryCostEstimateExt for wgpu::Texture {
	fn memory_size_estimate(&self) -> u64 {
		memory_size_estimate(UVec2::new(self.width(), self.height()), self.format(), self.mip_level_count())
	}
}
