use core_types::blending::BlendMode;
use core_types::context::Ctx;
use core_types::list::{ATTR_EFFECTS, Item, ItemAttributeValues, List};
use core_types::{ATTR_BLEND_MODE, ATTR_CLIPPING_MASK, ATTR_OPACITY, ATTR_OPACITY_FILL};
use glam::DAffine2;
use graphic_types::adjustment::{Adjustment, ChannelMixerRow, ChannelMixerSettings};
use graphic_types::{Effect, EffectOperation, Effects, Graphic, MaskMode, linked_to_content, stamp_effect_on};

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

/// Combines graphics into the red, green, blue, and alpha channels of one graphic. Each color channel comes from the same channel of its input, ignoring the input's transparency, and the alpha from the alpha input's red channel, so grayscale graphics like those from 'Into Channels' recombine exactly.
///
/// The inputs line up where they lie in the document, and the result covers them all, transparent where none lies. Unconnected color channels are black, and an unconnected alpha leaves the result opaque.
#[node_macro::node(category("Raster"), icon("NodeChannelsToImage"), version(2))]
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
	/// The graphic whose red channel becomes the alpha, from transparent where it's black to opaque where it's white. As with a mask, the result is also transparent where this graphic is, including past its edges.
	#[expose]
	alpha: Item<Graphic>,
) -> Item<Graphic> {
	// An unconnected channel arrives as a graphic drawing nothing, which counts as absent
	let present = |channel: Item<Graphic>| (!channel.element().draws_nothing()).then_some(channel);
	let [red, green, blue, alpha] = [red, green, blue, alpha].map(present);

	// The alpha masks the group as any mask graphic does, by a gray of its red channel, so its own transparency counts too
	let mask = alpha.clone().map(|mut alpha| {
		with_effects_holder(&mut alpha, |attributes| stamp_adjustment(attributes, channel_gray([100., 0., 0.])));
		alpha
	});

	// Each input made opaque, keeping only its own color channel, or none for the alpha so the group covers it too
	let opaque = |channel: Item<Graphic>, keep: Adjustment| {
		let mut channel = without_compositing(channel);
		with_effects_holder(&mut channel, |attributes| {
			stamp_adjustment(attributes, Adjustment::MakeOpaque { strength: 100. });
			stamp_adjustment(attributes, keep);
		});
		channel
	};
	let kept = [Some(0), Some(1), Some(2), None].map(kept_channel);
	let channels = [red, green, blue, alpha].into_iter().zip(kept).filter_map(|(channel, keep)| Some(opaque(channel?, keep)));

	// Each channel adds onto those before it, holding none of their channels, so the group covers every input
	let mut group = List::default();
	for (index, mut channel) in channels.enumerate() {
		if index > 0 {
			channel.set_attribute(ATTR_BLEND_MODE, BlendMode::LinearDodge);
		}
		group.push(channel);
	}
	if group.is_empty() {
		return Item::default();
	}
	let mut result = Item::new_from_element(Graphic::GraphicList(group));

	// The alpha's gray shows the group by its luminance, which for a gray is its level, or else the group is made opaque.
	// Either effect also renders the group apart from what lies beneath, so its channels add only onto each other.
	let effect = match mask {
		Some(mask) => EffectOperation::Mask {
			mask: linked_to_content(Graphic::Graphic(Box::new(mask)), DAffine2::IDENTITY),
			mode: MaskMode::Luminance,
			density: 100.,
			feather: 0.,
			invert: false,
		},
		None => EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 100. }),
	};
	stamp_effect_on(result.attributes_mut(), Effect::new(&effect));

	result
}

/// The graphic without the opacity, fill, blend mode, and clipping a channel takes no part in, on its envelope and the one item it may hold.
fn without_compositing(mut graphic: Item<Graphic>) -> Item<Graphic> {
	let strip = |attributes: &mut ItemAttributeValues| {
		attributes.remove::<f64>(ATTR_OPACITY);
		attributes.remove::<f64>(ATTR_OPACITY_FILL);
		attributes.remove::<BlendMode>(ATTR_BLEND_MODE);
		attributes.remove::<bool>(ATTR_CLIPPING_MASK);
	};
	strip(graphic.attributes_mut());
	if let Some(attributes) = lone_item_attributes(graphic.element_mut()) {
		strip(attributes);
	}
	graphic
}

/// A Channel Mixer keeping only the red, green, or blue channel by its `index`, or none for black.
fn kept_channel(index: Option<usize>) -> Adjustment {
	let row = |row_index: usize| {
		let weight = |channel: usize| if index == Some(row_index) && channel == row_index { 100. } else { 0. };
		ChannelMixerRow {
			red: weight(0),
			green: weight(1),
			blue: weight(2),
			constant: 0.,
		}
	};

	Adjustment::ChannelMixer(Box::new(ChannelMixerSettings {
		monochrome: false,
		monochrome_mix: ChannelMixerRow {
			red: 40.,
			green: 40.,
			blue: 20.,
			constant: 0.,
		},
		red: row(0),
		green: row(1),
		blue: row(2),
	}))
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
	use glam::{DVec2, UVec2};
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

	/// A square image of `size` pixels filled with one straight color, placed at `x` with one pixel per document unit, embedded in a graphic as a wire of images embeds it.
	fn filled(size: u32, color: Color, x: f64) -> Item<Graphic> {
		let placement = DAffine2::from_scale_angle_translation(DVec2::splat(size as f64), 0., DVec2::new(x, 0.));
		Item::new_from_element(Graphic::from(
			Item::new_from_element(Raster::new_cpu(Image::new(size, size, color))).with_attribute(ATTR_TRANSFORM, placement),
		))
	}

	#[test]
	fn from_channels_groups_each_input_keeping_only_its_own_channel() {
		use core_types::ATTR_OPACITY;
		use graphic_types::EffectKind::{ChannelMixer, MakeOpaque, Mask};

		let gray = |value: f32| filled(2, Color::from_rgbaf32_unchecked(value, value, value, 1.), 0.);
		let kinds = |effects: Option<&Effects>| effects.map_or(Vec::new(), |effects| effects.effects().map(|effect| effect.kind()).collect::<Vec<_>>());
		let members = |graphic: &Item<Graphic>| match graphic.element() {
			Graphic::GraphicList(group) => group.clone(),
			element => panic!("expected a group, found {element:?}"),
		};

		// Each input in turn, made opaque with only its own channel, its opacity left out, and those after the first added on, all masked by the alpha
		let mut red = gray(0.25);
		red.set_attribute(ATTR_OPACITY, 0.5);
		let result = from_channels((), (), red, gray(0.5), gray(0.75), gray(1.));
		let group = members(&result);
		assert_eq!(group.len(), 4);
		for (index, member) in (0..group.len()).filter_map(|index| group.clone_item(index)).enumerate() {
			let blend_mode = member.attribute_cloned_or_default::<BlendMode>(ATTR_BLEND_MODE);
			assert_eq!(blend_mode, if index == 0 { BlendMode::Normal } else { BlendMode::LinearDodge });
			assert_eq!(member.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.), 1.);
			let Graphic::RasterCPU(raster) = member.element() else { panic!("expected an image") };
			assert_eq!(kinds(raster.attribute(ATTR_EFFECTS)), [MakeOpaque, ChannelMixer]);
		}
		assert_eq!(kinds(result.attribute(ATTR_EFFECTS)), [Mask]);

		// Without the alpha, the group is made opaque, and the alpha alone gives black it masks
		let opaque = from_channels((), (), gray(0.25), Item::default(), Item::default(), Item::default());
		assert_eq!((members(&opaque).len(), kinds(opaque.attribute(ATTR_EFFECTS))), (1, vec![MakeOpaque]));
		let alpha = from_channels((), (), Item::default(), Item::default(), Item::default(), gray(0.5));
		assert_eq!((members(&alpha).len(), kinds(alpha.attribute(ATTR_EFFECTS))), (1, vec![Mask]));
		assert!(from_channels((), (), Item::default(), Item::default(), Item::default(), Item::default()).element().draws_nothing());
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
		let raster = Item::new_from_element(Raster::new_cpu(Image { width: 8, height: 8, data })).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(8.)));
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
	fn from_channels_leaves_what_no_input_covers_transparent() {
		let size = UVec2::new(12, 4);
		let Some(pixels) = rendered(&red_and_green_apart(), size) else { return };
		assert_eq!(pixels[(size.x + 1) as usize], [255, 0, 0, 255]);
		assert_eq!(pixels[(size.x + 6) as usize][3], 0, "between the inputs");
	}
}
