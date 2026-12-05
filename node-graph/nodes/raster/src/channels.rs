use core_types::ATTR_OPACITY_FILL;
use core_types::context::Ctx;
use core_types::list::{ATTR_EFFECTS, Item, ItemAttributeValues};
use graphic_types::adjustment::{Adjustment, ChannelMixerRow, ChannelMixerSettings};
use graphic_types::{Effect, EffectOperation, Effects, Graphic, stamp_effect_on};

/// The red, green, blue, and alpha channels of a graphic, split into separate node outputs.
#[derive(Debug, Clone, dyn_any::DynAny, node_macro::Destructure)]
pub struct Channels {
	/// The red channel of the graphic as a grayscale graphic, opaque wherever the graphic is.
	pub red: Item<Graphic>,
	/// The green channel of the graphic as a grayscale graphic, opaque wherever the graphic is.
	pub green: Item<Graphic>,
	/// The blue channel of the graphic as a grayscale graphic, opaque wherever the graphic is.
	pub blue: Item<Graphic>,
	/// The alpha channel of the graphic as an opaque grayscale graphic, from black where the graphic is transparent to white where it's opaque.
	pub alpha: Item<Graphic>,
}

/// Separates the input graphic into its red, green, blue, and alpha channels, each as an opaque grayscale graphic.
///
/// Only the alpha channel holds the graphic's transparency, so masking the graphic by one of its color channels counts that transparency once.
#[node_macro::node(category("Raster"), icon("NodeImageToChannels"), version(2))]
fn into_channels(_: impl Ctx, content: Item<Graphic>) -> Channels {
	// Each output is the content grayed to one opaque channel by adjustments carried out wherever it's rendered or read
	let channel = |grays: &[Adjustment]| {
		let mut channel = content.clone();
		with_effects_holder(&mut channel, |attributes| grays.iter().for_each(|gray| stamp_adjustment(attributes, gray.clone())));
		channel
	};
	let opaque = Adjustment::MakeOpaque { strength: 100. };

	Channels {
		red: channel(&[channel_gray([100., 0., 0.]), opaque.clone()]),
		green: channel(&[channel_gray([0., 100., 0.]), opaque.clone()]),
		blue: channel(&[channel_gray([0., 0., 100.]), opaque.clone()]),
		alpha: channel(&[Adjustment::AlphaToGray, opaque]),
	}
}

/// Gives `edit` the attributes of the item a graphic's effects go on.
/// That's the one item the graphic holds, which keeps the handling of its own kind (an image's adjustments reach even its fully transparent pixels) and stays an image for 'Flatten Raster' to take out,
/// unless the graphic's own effects or fill, which act before effects appended to the graphic, would then act after them.
fn with_effects_holder<R>(graphic: &mut Item<Graphic>, edit: impl FnOnce(&mut ItemAttributeValues) -> R) -> R {
	let envelope_has_effects = graphic.attribute::<Effects>(ATTR_EFFECTS).is_some_and(|effects| !effects.is_empty());
	let envelope_acts_first = envelope_has_effects || graphic.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) != 1.;

	if !envelope_acts_first && let Some(attributes) = lone_item_attributes(graphic.element_mut()) {
		return edit(attributes);
	}
	edit(graphic.attributes_mut())
}

/// The attributes of the one item a graphic holds, or `None` if it holds a list.
fn lone_item_attributes(graphic: &mut Graphic) -> Option<&mut ItemAttributeValues> {
	Some(match graphic {
		Graphic::Graphic(item) => item.attributes_mut(),
		Graphic::Vector(item) => item.attributes_mut(),
		Graphic::RasterCPU(item) => item.attributes_mut(),
		Graphic::RasterGPU(item) => item.attributes_mut(),
		Graphic::Color(item) => item.attributes_mut(),
		Graphic::Gradient(item) => item.attributes_mut(),
		Graphic::Generator(item) => item.attributes_mut(),
		Graphic::Text(item) => item.attributes_mut(),
		_ => return None,
	})
}

/// Stamps the adjustment onto the effects in these attributes.
fn stamp_adjustment(attributes: &mut ItemAttributeValues, adjustment: Adjustment) {
	stamp_effect_on(attributes, Effect::new(&EffectOperation::Adjustment(adjustment)));
}

/// A monochrome Channel Mixer graying each color by its red, green, and blue channels weighted by the `weights` in percent.
fn channel_gray(weights: [f64; 3]) -> Adjustment {
	let row = |[red, green, blue]: [f64; 3]| ChannelMixerRow { red, green, blue, constant: 0. };

	// The rows a monochrome mixer ignores keep the node's defaults, so they stamp nothing
	Adjustment::ChannelMixer(Box::new(ChannelMixerSettings {
		monochrome: true,
		monochrome_mix: row(weights),
		red: row([100., 0., 0.]),
		green: row([0., 100., 0.]),
		blue: row([0., 0., 100.]),
	}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::ATTR_TRANSFORM;
	use core_types::color::Color;
	use glam::{DAffine2, DVec2, UVec2};
	use raster_types::{CPU, Image, Raster};

	/// An image of `pixels` in one row, one pixel per document unit, embedded in a graphic as a wire of images embeds it.
	fn image(pixels: &[Color]) -> Item<Graphic> {
		let image = Image {
			width: pixels.len() as u32,
			height: 1,
			data: pixels.to_vec(),
		};
		let raster = Item::new_from_element(Raster::new_cpu(image)).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(pixels.len() as f64, 1.)));
		Item::new_from_element(Graphic::from(raster))
	}

	/// The image a graphic holds alone.
	fn lone_image(graphic: &Item<Graphic>) -> &Item<Raster<CPU>> {
		let Graphic::RasterCPU(raster) = graphic.element() else { panic!("expected a lone image") };
		raster
	}

	/// The graphic's rendered pixels as straight-alpha RGBA8, one pixel per document unit from its origin across a `size` view, or `None` without a GPU.
	fn rendered(graphic: &Item<Graphic>, size: UVec2) -> Option<Vec<[u8; 4]>> {
		use rendering::{Render, RenderParams};

		let executor = futures::executor::block_on(wgpu_executor::WgpuExecutor::new())?;
		let list = core_types::list::List::new_from_item(graphic.clone());
		let draw = &mut |scene: &mut rendering::vello_scene_builder::VelloSceneBuilder| list.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default());
		let texture = executor.render_vello(size, DAffine2::IDENTITY, draw).expect("the graphic should render");
		let pixels = executor.read_texture_pixels(&texture).expect("the render should read back");
		Some(pixels.as_chunks::<4>().0.to_vec())
	}

	#[test]
	fn into_channels_grays_each_channel_to_an_opaque_level() {
		use raster_kernels::adjustments::adjust_color;

		// A translucent pixel and a fully transparent one, whose hidden color its channels still gray
		let pixels = [Color::from_rgbaf32_unchecked(0.75, 0.1, 0.3, 0.6), Color::from_rgbaf32_unchecked(0.25, 0.5, 1., 0.)];
		let Channels { red, green, blue, alpha } = into_channels((), image(&pixels));

		// Each output is the image itself, still an image, with adjustments graying each pixel to one channel's gamma-encoded level, or the alpha's
		for (channel, output) in [red, green, blue, alpha].into_iter().enumerate() {
			assert_eq!(output.attributes().iter_any().count(), 0, "the envelope stays empty");
			let raster = lone_image(&output);
			assert_eq!(raster.element().data, pixels, "the pixels are left alone");
			let effects = raster.attribute::<Effects>(ATTR_EFFECTS).cloned().unwrap_or_default();

			for pixel in pixels {
				let gray = effects.operations().fold(pixel, |color, operation| match operation {
					EffectOperation::Adjustment(adjustment) => adjust_color(&adjustment, color),
					operation => panic!("{operation:?} isn't an adjustment"),
				});

				// Every channel is opaque, so only the alpha channel holds the pixel's alpha
				let level = match channel {
					3 => pixel.a(),
					_ => pixel.to_gamma_srgb_channels()[channel],
				};
				let [r, g, b, a] = gray.to_gamma_srgb_channels();
				assert!(
					[r, g, b].iter().all(|gray| (gray - level).abs() < 1e-5) && (a - 1.).abs() < 1e-6,
					"channel {channel} of {pixel:?} grays to {gray:?}"
				);
			}
		}
	}

	#[test]
	fn into_channels_renders_an_images_color_channel_opaque_across_its_rectangle() {
		// Half transparent white, then fully transparent red, then opaque black
		let Channels { red, .. } = into_channels((), image(&[Color::WHITE.with_alpha(0.5), Color::from_rgbaf32_unchecked(1., 0., 0., 0.), Color::BLACK]));

		let Some(pixels) = rendered(&red, UVec2::new(4, 1)) else { return };
		assert_eq!(pixels[0], [255; 4], "the translucent white shows its full red");
		assert_eq!(pixels[1], [255; 4], "the transparent pixel shows its hidden red");
		assert_eq!(pixels[2], [0, 0, 0, 255]);
		assert_eq!(pixels[3][3], 0, "past the image");
	}

	#[test]
	fn masking_a_graphic_by_its_own_color_channel_counts_its_transparency_once() {
		use graphic_types::{MaskMode, linked_to_content};

		// Half transparent white, whose green channel is white, so it shows the image fully
		let image = image(&[Color::WHITE.with_alpha(0.5)]);
		let Channels { green, .. } = into_channels((), image.clone());
		let mask = EffectOperation::Mask {
			mask: linked_to_content(Graphic::Graphic(Box::new(green)), DAffine2::IDENTITY),
			mode: MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		};
		let mut masked = image;
		stamp_effect_on(masked.attributes_mut(), Effect::new(&mask));

		let Some(pixels) = rendered(&masked, UVec2::new(2, 1)) else { return };
		assert!(pixels[0][..3] == [255; 3] && pixels[0][3].abs_diff(128) <= 1, "{:?}", pixels[0]);
	}

	#[test]
	fn into_channels_adjusts_a_graphic_by_its_envelope_where_its_fill_acts_first() {
		use graphic_types::EffectKind::{AlphaToGray, MakeOpaque};

		let kinds = |effects: Option<&Effects>| effects.map_or(Vec::new(), |effects| effects.effects().map(|effect| effect.kind()).collect::<Vec<_>>());

		// A placement alone leaves the image within to take the effects, so a placement left at its default acts as no placement
		let placed = image(&[Color::WHITE]).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(3., 0.)));
		let Channels { alpha, .. } = into_channels((), placed);
		assert_eq!(kinds(lone_image(&alpha).attribute(ATTR_EFFECTS)), [AlphaToGray, MakeOpaque]);

		// The envelope's fill fades the image before the effects appended to the graphic, so they go on the envelope
		let faded = image(&[Color::WHITE]).with_attribute(ATTR_OPACITY_FILL, 0.5);
		let Channels { alpha, .. } = into_channels((), faded);
		assert_eq!(kinds(alpha.attribute(ATTR_EFFECTS)), [AlphaToGray, MakeOpaque]);
		assert!(lone_image(&alpha).attribute::<Effects>(ATTR_EFFECTS).is_none(), "the image within is left alone");
	}

	#[test]
	fn into_channels_renders_an_images_alpha_opaque_across_its_rectangle() {
		// A half transparent pixel, which shows middle gray, then a fully transparent one, which shows black rather than nothing
		let Channels { alpha, .. } = into_channels((), image(&[Color::WHITE.with_alpha(0.5), Color::TRANSPARENT]));

		let Some(pixels) = rendered(&alpha, UVec2::new(3, 1)) else { return };
		assert!(pixels[0][..3].iter().all(|level| level.abs_diff(128) <= 1) && pixels[0][3] == 255, "{:?}", pixels[0]);
		assert_eq!(pixels[1], [0, 0, 0, 255]);
		assert_eq!(pixels[2][3], 0, "past the image");
	}
}
