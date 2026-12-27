use crate::consts::EYEDROPPER_PREVIEW_AREA_RESOLUTION;
use crate::messages::frontend::utility_types::EyedropperPreviewImage;
use crate::messages::tool::tool_messages::eyedropper_tool::PrimarySecondary;
use glam::{IVec2, UVec2};
use graphene_std::application_io::Texture;
use graphene_std::color::SRGBA8;
use std::collections::VecDeque;
use std::sync::{Arc, Weak};

/// Asks for the viewport artwork's pixels around one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ArtworkSample {
	/// The physical pixel, counted from the viewport's top left corner.
	pub pixel: UVec2,
	/// The working color to set from the pixel, or `None` to only preview it.
	pub set_color_choice: Option<PrimarySecondary>,
}

/// What the viewport displays.
#[derive(Clone, Debug)]
pub(super) struct ViewportArtwork {
	pub displayed: Texture,
	/// The artwork alone, unless that's what is displayed.
	pub without_background: Option<Texture>,
}

/// A sample waiting to be read back from the artwork that was displayed when it was requested, which is `None` where nothing was.
#[derive(Clone, Debug)]
pub(super) struct QueuedSample {
	pub sample: ArtworkSample,
	pub artwork: Option<ViewportArtwork>,
}

/// Decides which sample of the viewport artwork to read back next, with only one readback in flight at a time.
#[derive(Debug, Default)]
pub(super) struct ArtworkSampler {
	/// Every sample waiting to set a color, and at most one preview, which a later request replaces.
	queued: VecDeque<QueuedSample>,
	/// The pixel being previewed, sampled again whenever the artwork changes beneath it.
	previewed_pixel: Option<UVec2>,
	/// Upgradable for as long as a readback is in flight.
	in_flight: Weak<()>,
}

impl ArtworkSampler {
	pub fn request(&mut self, sample: ArtworkSample, artwork: Option<ViewportArtwork>) {
		self.drop_queued_preview();
		self.queued.push_back(QueuedSample { sample, artwork });

		if sample.set_color_choice.is_none() {
			self.previewed_pixel = Some(sample.pixel);
		}
	}

	pub fn stop_previewing(&mut self) {
		self.drop_queued_preview();
		self.previewed_pixel = None;
	}

	pub fn artwork_changed(&mut self, artwork: Option<ViewportArtwork>) {
		if let Some(pixel) = self.previewed_pixel {
			self.request(ArtworkSample { pixel, set_color_choice: None }, artwork);
		}
	}

	/// The next sample to read back, if none is in flight, which it is until the token given with it drops.
	pub fn start_next(&mut self) -> Option<(QueuedSample, Arc<()>)> {
		if self.in_flight.strong_count() > 0 {
			return None;
		}
		let sample = self.queued.pop_front()?;

		let in_flight = Arc::new(());
		self.in_flight = Arc::downgrade(&in_flight);
		Some((sample, in_flight))
	}

	/// Whether a sample is queued or being read back.
	#[cfg(test)]
	pub fn is_busy(&self) -> bool {
		!self.queued.is_empty() || self.in_flight.strong_count() > 0
	}

	fn drop_queued_preview(&mut self) {
		self.queued.retain(|queued| queued.sample.set_color_choice.is_some());
	}
}

/// The part of the square of pixels around a sampled one that lies within the artwork.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SampledRegion {
	pub origin: UVec2,
	pub size: UVec2,
	/// Where the region begins within the square.
	offset: UVec2,
}

impl SampledRegion {
	/// The region around the `pixel`, or `None` if it's all outside the artwork.
	pub fn around(pixel: UVec2, artwork_size: UVec2) -> Option<Self> {
		let square_start = pixel.as_ivec2() - IVec2::splat(EYEDROPPER_PREVIEW_AREA_RESOLUTION as i32 / 2);
		let square_end = square_start + IVec2::splat(EYEDROPPER_PREVIEW_AREA_RESOLUTION as i32);

		let start = square_start.max(IVec2::ZERO);
		let end = square_end.min(artwork_size.as_ivec2());

		start.cmplt(end).all().then(|| Self {
			origin: start.as_uvec2(),
			size: (end - start).as_uvec2(),
			offset: (start - square_start).as_uvec2(),
		})
	}

	/// Copies the region's RGBA `pixels` into the `preview` of the whole square.
	pub fn copy_into(&self, preview: &mut EyedropperPreviewImage, pixels: &[u8]) {
		let row_bytes = self.size.x as usize * 4;
		for (row, row_pixels) in pixels.chunks_exact(row_bytes).enumerate() {
			let start = ((self.offset.y as usize + row) * preview.width as usize + self.offset.x as usize) * 4;
			preview.data[start..start + row_bytes].copy_from_slice(row_pixels);
		}
	}
}

/// A preview of the canvas with no artwork over it.
pub(super) fn transparent_preview() -> EyedropperPreviewImage {
	EyedropperPreviewImage {
		data: vec![0; (EYEDROPPER_PREVIEW_AREA_RESOLUTION * EYEDROPPER_PREVIEW_AREA_RESOLUTION * 4) as usize].into(),
		width: EYEDROPPER_PREVIEW_AREA_RESOLUTION,
		height: EYEDROPPER_PREVIEW_AREA_RESOLUTION,
	}
}

pub(super) fn center_pixel(preview: &EyedropperPreviewImage) -> [u8; 4] {
	let center = (preview.height / 2 * preview.width + preview.width / 2) as usize * 4;
	preview.data.get(center..).and_then(|pixels| pixels.first_chunk()).copied().unwrap_or_default()
}

/// The color to pick from a pixel of the artwork alone, given how the viewport displays it.
/// Transparency displays as a checkerboard, except around artboards where there's no document, so no color either.
pub(super) fn sampled_color(artwork: [u8; 4], displayed: [u8; 4]) -> Option<SRGBA8> {
	let [red, green, blue, alpha] = artwork;
	let [.., displayed_alpha] = displayed;
	match (alpha, displayed_alpha) {
		(0, 0) => None,
		(0, _) => Some(SRGBA8::TRANSPARENT),
		_ => Some(SRGBA8::new(red, green, blue, alpha)),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn preview_of(x: u32) -> ArtworkSample {
		ArtworkSample {
			pixel: UVec2::new(x, 0),
			set_color_choice: None,
		}
	}

	fn pick_of(x: u32, choice: PrimarySecondary) -> ArtworkSample {
		ArtworkSample {
			set_color_choice: Some(choice),
			..preview_of(x)
		}
	}

	/// The samples read back one after another until none is queued.
	fn drain(sampler: &mut ArtworkSampler) -> Vec<ArtworkSample> {
		std::iter::from_fn(|| sampler.start_next().map(|(queued, _)| queued.sample)).collect()
	}

	#[test]
	fn previews_requested_during_a_readback_coalesce_into_the_latest() {
		let mut sampler = ArtworkSampler::default();
		sampler.request(preview_of(1), None);
		let (first, in_flight) = sampler.start_next().unwrap();
		assert_eq!(first.sample, preview_of(1));

		for x in 2..10 {
			sampler.request(preview_of(x), None);
			assert!(sampler.start_next().is_none(), "only one readback is in flight at a time");
		}

		drop(in_flight);
		assert_eq!(drain(&mut sampler), [preview_of(9)]);
	}

	#[test]
	fn picks_outlast_later_previews_and_the_end_of_previewing() {
		let picks = [pick_of(2, PrimarySecondary::Primary), pick_of(4, PrimarySecondary::Secondary)];

		let mut sampler = ArtworkSampler::default();
		sampler.request(preview_of(1), None);
		sampler.request(picks[0], None);
		sampler.stop_previewing();
		sampler.request(preview_of(3), None);
		sampler.request(picks[1], None);
		sampler.stop_previewing();

		assert_eq!(drain(&mut sampler), picks);
	}

	#[test]
	fn changed_artwork_is_sampled_again_only_while_previewing() {
		let mut sampler = ArtworkSampler::default();
		sampler.artwork_changed(None);
		assert_eq!(drain(&mut sampler), []);

		sampler.request(preview_of(1), None);
		sampler.request(preview_of(2), None);
		drain(&mut sampler);
		sampler.artwork_changed(None);
		assert_eq!(drain(&mut sampler), [preview_of(2)]);

		sampler.stop_previewing();
		sampler.artwork_changed(None);
		assert_eq!(drain(&mut sampler), []);
	}

	#[test]
	fn regions_past_the_artworks_edges_are_cut_to_it() {
		let artwork_size = UVec2::new(100, 50);
		let region = |x, y| SampledRegion::around(UVec2::new(x, y), artwork_size).map(|region| (region.origin.to_array(), region.size.to_array(), region.offset.to_array()));

		assert_eq!(region(30, 20), Some(([25, 15], [11, 11], [0, 0])));
		assert_eq!(region(0, 2), Some(([0, 0], [6, 8], [5, 3])));
		assert_eq!(region(99, 49), Some(([94, 44], [6, 6], [0, 0])));

		// Artwork from before the viewport grew can end short of the pixel
		assert_eq!(region(103, 20), Some(([98, 15], [2, 11], [0, 0])));
		assert_eq!(region(200, 20), None);
	}

	#[test]
	fn regions_land_in_place_within_an_otherwise_transparent_preview() {
		let region = SampledRegion::around(UVec2::ZERO, UVec2::splat(2)).unwrap();
		let pixels: Vec<u8> = (1..=16).collect();

		let mut preview = transparent_preview();
		region.copy_into(&mut preview, &pixels);

		let pixel = |x: usize, y: usize| &preview.data[(y * preview.width as usize + x) * 4..][..4];
		assert_eq!([pixel(5, 5), pixel(6, 5), pixel(5, 6), pixel(6, 6)].concat(), pixels);
		assert_eq!(preview.data.iter().filter(|&&byte| byte != 0).count(), pixels.len());
	}
}
