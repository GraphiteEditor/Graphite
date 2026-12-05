use crate::WgpuExecutor;
use core_types::transform::Footprint;
use raster_types::{Raster, Texture};
use rendering::CanvasImage;
use rendering::deferred_image::{DeferredImage, DeferredImagePlacement, EffectMap, EffectMapPlacement, MAX_DEFERRED_IMAGE_PIXELS, substitute_deferred_image, substitute_effect_map};

/// The maps and images the GPU rendered for the placeholders of an SVG, with the first failure to render one in view, whose placeholder stays.
pub struct SvgPlaceholderRenders {
	effect_maps: Vec<(EffectMapPlacement, Texture)>,
	deferred_images: Vec<(DeferredImagePlacement, Texture)>,
	failure: Option<anyhow::Error>,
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

/// Logs the `error`, keeping it as the `failure` if it's the first.
fn record_failure(failure: &mut Option<anyhow::Error>, error: anyhow::Error) {
	log::error!("{error:#}");
	failure.get_or_insert(error);
}

impl WgpuExecutor {
	/// Renders and reads back the maps and images an SVG of the view `footprint` takes from the GPU, putting each in `svg` in place of its placeholder.
	/// Images drawn to canvases are added to `image_data`. Fails if any in view fails to render or read back, after putting in place all that didn't.
	pub async fn resolve_svg(
		&self,
		svg: &mut String,
		image_data: &mut Vec<(u64, CanvasImage)>,
		effect_maps: &[EffectMap],
		deferred_images: &[DeferredImage],
		footprint: Footprint,
	) -> anyhow::Result<()> {
		let renders = self.render_svg_placeholders(effect_maps, deferred_images, footprint);
		self.substitute_svg_placeholders(svg, image_data, renders).await
	}

	/// Renders the maps and images an SVG of the view `footprint` takes from the GPU. Those out of view keep their placeholders.
	pub fn render_svg_placeholders(&self, effect_maps: &[EffectMap], deferred_images: &[DeferredImage], footprint: Footprint) -> SvgPlaceholderRenders {
		let max_pixels = MAX_DEFERRED_IMAGE_PIXELS.min(self.context().device.limits().max_texture_dimension_2d);
		let mut failure = None;

		let effect_maps = effect_maps
			.iter()
			.filter_map(|map| {
				let layout = map.layout(footprint.transform, footprint.resolution.as_dvec2(), max_pixels)?;
				match self.render_vello(layout.size, layout.document_to_pixels, &mut |scene| map.draw(scene, &layout)) {
					Ok(texture) => Some((layout.placement, texture)),
					Err(error) => {
						record_failure(&mut failure, error.context("Failed to render a map of an effect's coverage for an SVG filter"));
						None
					}
				}
			})
			.collect();

		let deferred_images = deferred_images
			.iter()
			.filter_map(|deferred| {
				let layout = deferred.layout(footprint.transform, footprint.resolution.as_dvec2(), max_pixels)?;
				match self.render_vello(layout.size, layout.document_to_pixels, &mut |scene| deferred.draw(scene, &layout)) {
					Ok(texture) => Some((layout.placement, texture)),
					Err(error) => {
						record_failure(&mut failure, error.context("Failed to render an image of content SVG can't draw"));
						None
					}
				}
			})
			.collect();

		SvgPlaceholderRenders {
			effect_maps,
			deferred_images,
			failure,
		}
	}

	/// Reads back the `renders`, putting each in `svg` in place of its placeholder. Images drawn to canvases are added to `image_data`.
	/// Fails with the first map or image that failed to render or read back, after putting in place all that didn't.
	pub async fn substitute_svg_placeholders(&self, svg: &mut String, image_data: &mut Vec<(u64, CanvasImage)>, renders: SvgPlaceholderRenders) -> anyhow::Result<()> {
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
	async fn resolve_effect_maps(&self, svg: &mut String, maps: Vec<(EffectMapPlacement, Texture)>) -> anyhow::Result<()> {
		let mut failure = None;
		for (placement, texture) in maps {
			match self.try_download(Raster::new_gpu(texture)).await {
				Ok(map) => substitute_effect_map(svg, &placement, &map),
				Err(error) => {
					record_failure(&mut failure, error.context("Failed to read back a map of an effect's coverage for an SVG filter"));
				}
			}
		}
		failure.map_or(Ok(()), Err)
	}

	/// Renders images of the content an SVG of the view `footprint` describes defers to the GPU, with where the SVG draws each.
	/// Content out of view, or that fails to render, keeps the markup standing in for it.
	pub fn render_deferred_svg_images(&self, deferred_images: &[DeferredImage], footprint: Footprint) -> Vec<(DeferredImagePlacement, Texture)> {
		self.render_svg_placeholders(&[], deferred_images, footprint).deferred_images
	}

	/// Reads back the images of deferred content, putting each in `svg` in place of the markup standing in for its content. Images drawn to canvases are added to `image_data`.
	/// Fails with the first that fails to read back, after putting in place all that didn't.
	pub async fn resolve_deferred_svg_images(&self, svg: &mut String, image_data: &mut Vec<(u64, CanvasImage)>, images: Vec<(DeferredImagePlacement, Texture)>) -> anyhow::Result<()> {
		let mut failure = None;
		for (placement, texture) in images {
			match self.try_download(Raster::new_gpu(texture)).await {
				Ok(image) => substitute_deferred_image(svg, image_data, &placement, &image),
				Err(error) => {
					record_failure(&mut failure, error.context("Failed to read back an image of content SVG can't draw"));
				}
			}
		}
		failure.map_or(Ok(()), Err)
	}
}
