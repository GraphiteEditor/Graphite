use crate::WgpuContext;
use core_types::runtime::Instant;
use glam::UVec2;
use raster_types::Texture;
use std::collections::VecDeque;
use std::time::Duration;

/// How recently an idle texture must have been requested for the cache to keep it past its limit, which renders taking turns within a frame or two do.
const RECENT_USE: Duration = Duration::from_secs(2);

/// A cached texture, with when it was last requested.
struct Cached {
	texture: Texture,
	last_requested: Instant,
}

pub(crate) struct TextureCache {
	/// Always sorted oldest-first by when each was last requested.
	textures: VecDeque<Cached>,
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

		if let Some(pos) = self.textures.iter().position(|Cached { texture, .. }| {
			UVec2::new(texture.width(), texture.height()) == size && texture.format() == format && texture.mip_level_count() == mip_level_count && !texture.is_shared() && !texture.is_weakly_shared()
		}) {
			let mut entry = self.textures.remove(pos).unwrap();
			entry.last_requested = Instant::now();
			let texture = entry.texture.clone();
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

		self.textures.push_back(Cached {
			texture: texture.clone(),
			last_requested: Instant::now(),
		});

		texture
	}

	/// Frees, oldest first, the idle textures past the limit that weren't requested recently, rather than leaving them for the next request to free.
	/// Those requested recently stay, since the next renders likely request them again.
	pub fn trim_stale(&mut self) {
		if let Some(cutoff) = Instant::now().checked_sub(RECENT_USE) {
			self.trim_requested_before(cutoff);
		}
	}

	/// Counts the textures in use, like those a render holds, as just requested, since caches holding them weakly reuse them without a request.
	pub fn note_in_use(&mut self) {
		let now = Instant::now();

		// Moved to the back, so the rest stay oldest-first behind them
		let (mut in_use, idle): (VecDeque<Cached>, VecDeque<Cached>) = std::mem::take(&mut self.textures).into_iter().partition(|Cached { texture, .. }| texture.is_shared());
		for cached in &mut in_use {
			cached.last_requested = now;
		}
		self.textures = idle;
		self.textures.extend(in_use);
	}

	/// Frees, oldest first, the idle textures past the limit last requested before the `cutoff`.
	pub(crate) fn trim_requested_before(&mut self, cutoff: Instant) {
		let mut free_bytes = self.total_free_bytes();
		let max_free_bytes = self.max_free_bytes;

		for parked in [false, true] {
			self.textures.retain(|Cached { texture, last_requested }| {
				let stale = !texture.is_shared() && texture.is_weakly_shared() == parked && *last_requested < cutoff;
				if free_bytes <= max_free_bytes || !stale {
					return true;
				}
				free_bytes -= texture.memory_size_estimate();
				false
			});
		}
	}

	fn total_free_bytes(&self) -> u64 {
		self.textures
			.iter()
			.filter(|Cached { texture, .. }| !texture.is_shared())
			.map(|Cached { texture, .. }| texture.memory_size_estimate())
			.sum()
	}

	fn evict_until_fits(&mut self, incoming_bytes: u64) {
		let mut free_bytes = self.total_free_bytes();
		let max_free_bytes = self.max_free_bytes;

		if free_bytes + incoming_bytes <= max_free_bytes {
			return;
		}

		for parked in [false, true] {
			self.textures.retain(|Cached { texture, .. }| {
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
