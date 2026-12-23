use core_types::context::Ctx;
use core_types::list::{Item, ItemAttributeValues};
use graphic_types::adjustment::{Adjustment, ChannelShuffle, ChannelSource};
use graphic_types::generator::{ChannelsSettings, Generator};
use graphic_types::{Effect, EffectOperation, Graphic, stamp_effect_on, with_effects_holder};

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
#[node_macro::node(
	category("Compositing", "Channels", 1, 1),
	keywords("Image to Channels", "Split Channels", "Extract Channels", "Separate Channels"),
	icon("NodeIntoChannels"),
	version(2)
)]
fn into_channels(
	_: impl Ctx,
	/// The graphic to split, read as it looks with any effects already applied to it.
	content: Item<Graphic>,
) -> Channels {
	// Each output is the content grayed to one opaque channel by a shuffle carried out wherever it's rendered or read
	let channel = |source: ChannelSource| {
		let mut channel = content.clone();
		with_effects_holder(&mut channel, |attributes| stamp_shuffle(attributes, [source, source, source, ChannelSource::One]));
		channel
	};

	Channels {
		red: channel(ChannelSource::Red),
		green: channel(ChannelSource::Green),
		blue: channel(ChannelSource::Blue),
		alpha: channel(ChannelSource::Alpha),
	}
}

/// Combines graphics into the red, green, blue, and alpha channels of one endless image. Each color channel comes from the same channel of its input as it shows over black, so a translucent input gives a dimmer channel, and the alpha comes from the alpha input's red channel in the same way. Grayscale graphics like those from 'Into Channels' recombine exactly.
///
/// The inputs line up where they lie in the document. Unconnected color channels are black, and an unconnected alpha leaves the result opaque.
#[node_macro::node(
	category("Compositing", "Channels", 1, 2),
	keywords("Channels to Image", "Merge Channels", "Combine Channels", "Join Channels"),
	icon("NodeFromChannels"),
	version(2)
)]
fn from_channels(
	_: impl Ctx,
	_primary: (),
	/// The graphic whose red channel becomes the red channel.
	#[expose]
	red: Item<Graphic>,
	/// The graphic whose green channel becomes the green channel.
	#[expose]
	green: Item<Graphic>,
	/// The graphic whose blue channel becomes the blue channel.
	#[expose]
	blue: Item<Graphic>,
	/// The graphic whose red channel becomes the alpha, from transparent where it's black to opaque where it's white. Past its edges, the result is transparent.
	#[expose]
	alpha: Item<Graphic>,
) -> Item<Graphic> {
	// An unconnected input arrives as a graphic drawing nothing, which leaves its channel at the default
	let ChannelsSettings {
		red: default_red,
		green: default_green,
		blue: default_blue,
		alpha: default_alpha,
	} = ChannelsSettings::default();
	let channel = |input: Item<Graphic>, default: Graphic| match input.element().draws_nothing() {
		true => default,
		false => Graphic::Graphic(Box::new(input)),
	};
	let settings = ChannelsSettings {
		red: channel(red, default_red),
		green: channel(green, default_green),
		blue: channel(blue, default_blue),
		alpha: channel(alpha, default_alpha),
	};

	let mut generator = Item::new_from_element(Generator::Channels);
	settings.stamp(&mut generator);
	Item::new_from_element(Graphic::Generator(generator))
}

/// Stamps a shuffle taking red, green, blue, and alpha from the given `sources` onto the effects in these attributes.
fn stamp_shuffle(attributes: &mut ItemAttributeValues, sources: [ChannelSource; 4]) {
	let shuffle = Adjustment::ShuffleChannels(ChannelShuffle::from_sources(sources));
	stamp_effect_on(attributes, Effect::new(&EffectOperation::Adjustment(shuffle)));
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::color::Color;
	use core_types::list::{ATTR_EFFECTS, List};
	use core_types::{ATTR_OPACITY_FILL, ATTR_TRANSFORM};
	use glam::{DAffine2, DVec2, UVec2};
	use graphic_types::Effects;
	use raster_types::{Image, PixelGrid};

	/// An image of `pixels` in one row, one pixel per document unit, embedded in a graphic as a wire of images embeds it.
	fn image(pixels: &[Color]) -> Item<Graphic> {
		let image = PixelGrid {
			width: pixels.len() as u32,
			height: 1,
			data: pixels.to_vec(),
		};
		let raster = Item::new_from_element(Image::new(image)).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(pixels.len() as f64, 1.)));
		Item::new_from_element(Graphic::from(raster))
	}

	/// The image a graphic holds alone.
	fn lone_image(graphic: &Item<Graphic>) -> &Item<Image> {
		let Graphic::Image(raster) = graphic.element() else { panic!("expected a lone image") };
		raster
	}

	/// The graphic's rendered pixels as straight-alpha RGBA8, one pixel per document unit from its origin across a `size` view, or `None` without a GPU.
	fn rendered(graphic: &Item<Graphic>, size: UVec2) -> Option<Vec<[u8; 4]>> {
		use rendering::{Render, RenderParams};

		let executor = futures::executor::block_on(wgpu_executor::WgpuExecutor::for_tests())?;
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
		use graphic_types::EffectKind::ShuffleChannels;

		let kinds = |effects: Option<&Effects>| effects.map_or(Vec::new(), |effects| effects.effects().map(|effect| effect.kind()).collect::<Vec<_>>());

		// A placement alone leaves the image within to take the effects, so a placement left at its default acts as no placement
		let placed = image(&[Color::WHITE]).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(3., 0.)));
		let Channels { alpha, .. } = into_channels((), placed);
		assert_eq!(kinds(lone_image(&alpha).attribute(ATTR_EFFECTS)), [ShuffleChannels]);

		// The envelope's fill fades the image before the effects appended to the graphic, so they go on the envelope
		let faded = image(&[Color::WHITE]).with_attribute(ATTR_OPACITY_FILL, 0.5);
		let Channels { alpha, .. } = into_channels((), faded);
		assert_eq!(kinds(alpha.attribute(ATTR_EFFECTS)), [ShuffleChannels]);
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

	/// A square image of `size` pixels filled with one straight color, placed at `x` with one pixel per document unit, embedded in a graphic as a wire of images embeds it.
	fn filled(size: u32, color: Color, x: f64) -> Item<Graphic> {
		let placement = DAffine2::from_scale_angle_translation(DVec2::splat(size as f64), 0., DVec2::new(x, 0.));
		Item::new_from_element(Graphic::from(
			Item::new_from_element(Image::new(PixelGrid::new(size, size, color))).with_attribute(ATTR_TRANSFORM, placement),
		))
	}

	#[test]
	fn from_channels_outputs_one_generator_holding_its_inputs() {
		let gray = |value: f32| filled(2, Color::from_rgbaf32_unchecked(value, value, value, 1.), 0.);
		let settings = |result: Item<Graphic>| {
			let Graphic::Generator(generator) = result.into_element() else { panic!("expected a generator") };
			assert_eq!(*generator.element(), Generator::Channels);
			ChannelsSettings::decode(&|key| generator.attributes().get_any(key))
		};

		// Each input rides the generator as it is
		let inputs = settings(from_channels((), (), gray(0.25), gray(0.5), gray(0.75), gray(1.)));
		assert_eq!(inputs.red, Graphic::Graphic(Box::new(gray(0.25))));
		assert_eq!(inputs.alpha, Graphic::Graphic(Box::new(gray(1.))));

		// Unconnected inputs leave the colors black and the alpha opaque
		let unconnected = settings(from_channels((), (), Item::default(), Item::default(), Item::default(), Item::default()));
		assert_eq!(unconnected, ChannelsSettings::default());
	}

	#[test]
	fn from_channels_dims_a_channel_by_its_inputs_transparency() {
		use core_types::ATTR_OPACITY;

		// White at half opacity gives half red, as it shows over black
		let mut red = filled(2, Color::WHITE, 0.);
		red.set_attribute(ATTR_OPACITY, 0.5);
		let result = from_channels((), (), red, Item::default(), Item::default(), Item::default());

		let Some(pixels) = rendered(&result, UVec2::splat(2)) else { return };
		assert!(pixels[0][0].abs_diff(128) <= 1 && pixels[0][1..] == [0, 0, 255], "{:?}", pixels[0]);
	}

	#[test]
	fn into_channels_and_back_from_channels_reproduces_the_image_with_its_partial_alpha() {
		// Colors across each channel, with every third pixel half transparent
		let data = (0..64)
			.map(|index| {
				let (x, y) = ((index % 8) as f32, (index / 8) as f32);
				let alpha = if index % 3 == 0 { 0.5 } else { 1. };
				Color::from_gamma_srgb_channels(x / 7., y / 7., (x + y) / 14., alpha)
			})
			.collect();
		let raster = Item::new_from_element(Image::new(PixelGrid { width: 8, height: 8, data })).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(8.)));
		let image = Item::new_from_element(Graphic::from(raster));

		let Channels { red, green, blue, alpha } = into_channels((), image.clone());
		let recombined = from_channels((), (), red, green, blue, alpha);

		let size = UVec2::splat(8);
		let (Some(original), Some(recombined)) = (rendered(&image, size), rendered(&recombined, size)) else {
			return;
		};
		for (index, (original, recombined)) in original.iter().zip(&recombined).enumerate() {
			let stray = original.iter().zip(recombined).map(|(original, recombined)| original.abs_diff(*recombined)).max().unwrap_or_default();
			assert!(stray <= 2, "pixel {index} renders as {recombined:?} rather than {original:?}");
		}
	}

	#[test]
	fn from_channels_lines_up_its_inputs_where_they_lie_in_the_document() {
		// Red and green overlap by half, and a half gray alpha starts a pixel in from the red
		let half_gray = Color::from_gamma_srgb_channels(0.5, 0.5, 0.5, 1.);
		let result = from_channels((), (), filled(4, Color::WHITE, 0.), filled(4, Color::WHITE, 2.), Item::default(), filled(4, half_gray, 1.));

		let size = UVec2::new(8, 4);
		let Some(pixels) = rendered(&result, size) else { return };
		let at = |x: u32| pixels[(size.x + x) as usize];
		let half_shown = |[red, green, blue, alpha]: [u8; 4], expected: [u8; 3]| [red, green, blue] == expected && alpha.abs_diff(128) <= 1;
		assert_eq!(at(0)[3], 0, "outside the alpha");
		assert!(half_shown(at(1), [255, 0, 0]), "red alone, half shown: {:?}", at(1));
		assert!(half_shown(at(3), [255, 255, 0]), "red and green: {:?}", at(3));
		assert_eq!(at(5)[3], 0, "outside the alpha");
	}

	#[test]
	fn from_channels_reads_a_translucent_alpha_as_a_mask_does() {
		// White at half opacity as the alpha shows the red channel half
		let result = from_channels((), (), filled(2, Color::WHITE, 0.), Item::default(), Item::default(), filled(2, Color::WHITE.with_alpha(0.5), 0.));

		let Some(pixels) = rendered(&result, UVec2::splat(2)) else { return };
		assert!(pixels[0][..3] == [255, 0, 0] && pixels[0][3].abs_diff(128) <= 1, "{:?}", pixels[0]);
	}

	/// Red over the left four of a 12 by 4 render and green over the right four, past the red's rectangle, without an alpha.
	fn red_and_green_apart() -> Item<Graphic> {
		from_channels((), (), filled(4, Color::WHITE, 0.), filled(4, Color::WHITE, 8.), Item::default(), Item::default())
	}

	#[test]
	fn from_channels_covers_a_green_input_shifted_past_the_red() {
		// Over a gray beneath, which the channels don't add onto
		let beneath = filled(12, Color::from_gamma_srgb_channels(0.5, 0.5, 0.5, 1.), 0.);
		let group: List<Graphic> = [beneath, red_and_green_apart()].into_iter().collect();

		let size = UVec2::new(12, 4);
		let Some(pixels) = rendered(&Item::new_from_element(Graphic::GraphicList(group)), size) else {
			return;
		};
		assert_eq!(pixels[(size.x + 1) as usize], [255, 0, 0, 255]);
		assert_eq!(pixels[(size.x + 10) as usize], [0, 255, 0, 255]);
	}

	#[test]
	fn from_channels_without_an_alpha_is_opaque_black_where_no_color_lies() {
		let size = UVec2::new(12, 4);
		let Some(pixels) = rendered(&red_and_green_apart(), size) else { return };
		assert_eq!(pixels[(size.x + 1) as usize], [255, 0, 0, 255]);
		assert_eq!(pixels[(size.x + 6) as usize], [0, 0, 0, 255], "between the inputs");
	}
}
