use crate::{CompleteRenderError, DownloadError, VelloSceneBuilder, WgpuExecutor};
use core_types::transform::Footprint;
use glam::{DAffine2, UVec2};
use raster_types::{Brushwork, Texture};
use rendering::CanvasImage;
use rendering::deferred_image::{DeferredImage, DeferredImagePlacement, EffectMap, EffectMapPlacement, MAX_DEFERRED_IMAGE_PIXELS, substitute_deferred_image, substitute_effect_map};

/// The maps and images the GPU rendered, even in part, for the placeholders of an SVG, with the first failure to render one in view.
pub struct SvgPlaceholderRenders {
	effect_maps: Vec<(EffectMapPlacement, Texture)>,
	deferred_images: Vec<(DeferredImagePlacement, Texture)>,
	failure: Option<SvgPlaceholderError>,
}

/// Why a map or image for an SVG's placeholder failed, telling what it was for.
#[derive(Debug, Clone, thiserror::Error)]
pub enum SvgPlaceholderError {
	#[error("Failed to render a map of an effect's coverage for an SVG filter")]
	MapRender(#[source] CompleteRenderError),
	#[error("Failed to render an image of content SVG can't draw")]
	ImageRender(#[source] CompleteRenderError),
	#[error("Failed to read back a map of an effect's coverage for an SVG filter")]
	MapDownload(#[source] DownloadError),
	#[error("Failed to read back an image of content SVG can't draw")]
	ImageDownload(#[source] DownloadError),
}

impl SvgPlaceholderRenders {
	/// Whether nothing was rendered and nothing failed to, as when every placeholder is out of view.
	pub fn is_empty(&self) -> bool {
		self.effect_maps.is_empty() && self.deferred_images.is_empty() && self.failure.is_none()
	}
}

/// Whether any of the maps and images an SVG of the view `footprint` takes from the GPU lie in view, needing a GPU to fill their placeholders.
pub fn svg_placeholders_in_view(effect_maps: &[EffectMap], deferred_images: &[DeferredImage], footprint: Footprint) -> bool {
	let (document_to_view, view_size) = (footprint.transform, footprint.resolution.as_dvec2());
	effect_maps.iter().any(|map| map.layout(document_to_view, view_size, MAX_DEFERRED_IMAGE_PIXELS).is_some())
		|| deferred_images.iter().any(|deferred| deferred.layout(document_to_view, view_size, MAX_DEFERRED_IMAGE_PIXELS).is_some())
}

/// Logs the `error` with its cause, keeping it as the `failure` if it's the first.
fn record_failure(failure: &mut Option<SvgPlaceholderError>, error: SvgPlaceholderError) {
	match std::error::Error::source(&error) {
		Some(cause) => log::error!("{error}: {cause}"),
		None => log::error!("{error}"),
	}
	failure.get_or_insert(error);
}

impl WgpuExecutor {
	/// Renders the maps and images an SVG of the view `footprint` takes from the GPU. Those out of view keep their placeholders.
	pub fn render_svg_placeholders(&self, effect_maps: &[EffectMap], deferred_images: &[DeferredImage], footprint: Footprint) -> SvgPlaceholderRenders {
		let max_pixels = MAX_DEFERRED_IMAGE_PIXELS.min(self.context().device.limits().max_texture_dimension_2d);
		let mut failure = None;

		let effect_maps = effect_maps
			.iter()
			.filter_map(|map| {
				let layout = map.layout(footprint.transform, footprint.resolution.as_dvec2(), max_pixels)?;
				let texture = self.render_svg_placeholder(
					layout.size,
					layout.document_to_pixels,
					&mut |scene| map.draw(scene, &layout),
					SvgPlaceholderError::MapRender,
					&mut failure,
				)?;
				Some((layout.placement, texture))
			})
			.collect();

		let deferred_images = deferred_images
			.iter()
			.filter_map(|deferred| {
				let layout = deferred.layout(footprint.transform, footprint.resolution.as_dvec2(), max_pixels)?;
				let texture = self.render_svg_placeholder(
					layout.size,
					layout.document_to_pixels,
					&mut |scene| deferred.draw(scene, &layout),
					SvgPlaceholderError::ImageRender,
					&mut failure,
				)?;
				Some((layout.placement, texture))
			})
			.collect();

		SvgPlaceholderRenders {
			effect_maps,
			deferred_images,
			failure,
		}
	}

	/// Renders the map or image for one placeholder, keeping as the `failure` the first error, which `placeholder_error` tells the purpose of.
	/// A render Vello GPU left partly transparent is kept for a view to show, though its failure still fails an export.
	fn render_svg_placeholder(
		&self,
		size: UVec2,
		view: DAffine2,
		draw: &mut dyn FnMut(&mut VelloSceneBuilder),
		placeholder_error: fn(CompleteRenderError) -> SvgPlaceholderError,
		failure: &mut Option<SvgPlaceholderError>,
	) -> Option<Texture> {
		match self.render_vello_and_failure(size, view, draw) {
			Ok((texture, partial_failure)) => {
				// Vello GPU already logged what it left transparent
				if let Some(partial_failure) = partial_failure {
					failure.get_or_insert_with(|| placeholder_error(CompleteRenderError::Incomplete(partial_failure)));
				}
				Some(texture)
			}
			Err(error) => {
				record_failure(failure, placeholder_error(error.into()));
				None
			}
		}
	}

	/// Reads back the `renders`, putting each in `svg` in place of its placeholder. Images referenced by their IDs are added to `image_data`.
	/// Fails with the first map or image that failed to render, even in part, or to read back, after putting in place all it can.
	pub async fn substitute_svg_placeholders(&self, svg: &mut String, image_data: &mut Vec<(u64, CanvasImage)>, renders: SvgPlaceholderRenders) -> Result<(), SvgPlaceholderError> {
		let SvgPlaceholderRenders {
			effect_maps,
			deferred_images,
			failure,
		} = renders;
		let maps_failure = self.resolve_effect_maps(svg, effect_maps).await.err();
		let images_failure = self.resolve_deferred_svg_images(svg, image_data, deferred_images).await.err();

		match failure.or(maps_failure).or(images_failure) {
			Some(failure) => Err(failure),
			None => Ok(()),
		}
	}

	/// Renders the maps of effects' coverages that an SVG of the view `footprint` takes, with where its filters place each.
	/// Maps out of view, or that fail to render, keep their placeholders.
	pub fn render_effect_maps(&self, effect_maps: &[EffectMap], footprint: Footprint) -> Vec<(EffectMapPlacement, Texture)> {
		self.render_svg_placeholders(effect_maps, &[], footprint).effect_maps
	}

	/// Reads back the maps of effects' coverages, putting each in `svg` in place of its placeholder.
	/// Fails with the first that fails to read back, after putting in place all that didn't.
	async fn resolve_effect_maps(&self, svg: &mut String, maps: Vec<(EffectMapPlacement, Texture)>) -> Result<(), SvgPlaceholderError> {
		let mut failure = None;
		for (placement, texture) in maps {
			match self.try_download(Brushwork::new(texture)).await {
				Ok(map) => substitute_effect_map(svg, &placement, &map),
				Err(error) => record_failure(&mut failure, SvgPlaceholderError::MapDownload(error)),
			}
		}
		failure.map_or(Ok(()), Err)
	}

	/// Renders images of the content an SVG of the view `footprint` describes defers to the GPU, with where the SVG draws each.
	/// Content out of view, or that fails to render, keeps the markup standing in for it.
	pub fn render_deferred_svg_images(&self, deferred_images: &[DeferredImage], footprint: Footprint) -> Vec<(DeferredImagePlacement, Texture)> {
		self.render_svg_placeholders(&[], deferred_images, footprint).deferred_images
	}

	/// Reads back the images of deferred content, putting each in `svg` in place of the markup standing in for its content. Images referenced by their IDs are added to `image_data`.
	/// Fails with the first that fails to read back, after putting in place all that didn't.
	pub async fn resolve_deferred_svg_images(&self, svg: &mut String, image_data: &mut Vec<(u64, CanvasImage)>, images: Vec<(DeferredImagePlacement, Texture)>) -> Result<(), SvgPlaceholderError> {
		let mut failure = None;
		for (placement, texture) in images {
			match self.try_download(Brushwork::new(texture)).await {
				Ok(image) => substitute_deferred_image(svg, image_data, &placement, &image),
				Err(error) => record_failure(&mut failure, SvgPlaceholderError::ImageDownload(error)),
			}
		}
		failure.map_or(Ok(()), Err)
	}
}
