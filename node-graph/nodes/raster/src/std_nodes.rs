use crate::adjustments::{CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, MandelbrotExterior, MandelbrotFractal, MandelbrotInterior, NoiseType};
use core_types::color::Color;
use core_types::color::{AlphaMut, LinearChannel, Luminance, RGBMut};
use core_types::context::Ctx;
use core_types::list::Item;
use core_types::math::bbox::Bbox;
use core_types::transform::Transform;
use core_types::{ATTR_TRANSFORM, NodeError};
use dyn_any::DynAny;
use glam::{DAffine2, DVec2, UVec2};
use graphene_resource::Resource;
use graphic_types::generator::{Generator, MandelbrotSettings, NoiseSettings};
use raster_types::{Bitmap, BitmapMut};
use raster_types::{CPU, Raster};
use raster_types::{Image, ImageError};
use std::fmt::Debug;
use std::hash::Hash;
use wgpu_executor::WgpuExecutor;

#[derive(Debug, DynAny)]
pub enum Error {
	IO(std::io::Error),
	Image(::image::ImageError),
}

impl From<std::io::Error> for Error {
	fn from(e: std::io::Error) -> Self {
		Error::IO(e)
	}
}

/// Two rasters that must line up pixel for pixel but differ in size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{first} and {second} must be the same size, but {first} is {}×{} pixels and {second} is {}×{}", .first_size.x, .first_size.y, .second_size.x, .second_size.y)]
pub struct SizeMismatchError {
	pub first: &'static str,
	pub first_size: UVec2,
	pub second: &'static str,
	pub second_size: UVec2,
}

#[node_macro::node(category("Raster"), icon("NodeChannelsToImage"), name("Channels to Image"), memoize, version(2), placeholder = pending_image_of_channels)]
async fn channels_to_image(
	_: impl Ctx,
	_primary: (),
	#[expose] red: Item<Raster<CPU>>,
	#[expose] green: Item<Raster<CPU>>,
	#[expose] blue: Item<Raster<CPU>>,
	#[expose] alpha: Item<Raster<CPU>>,
	#[scope(wgpu_executor::EXECUTOR_SCOPE)] executor: Item<Option<WgpuExecutor>>,
) -> Result<Item<Raster<CPU>>, NodeError> {
	image_of_channels([red, green, blue, alpha], executor.element().as_ref()).await
}

/// The image with its red, green, blue, and alpha taken from the luminances of the `channels`, each with its effects carried out, by the GPU where they need it.
async fn image_of_channels(channels: [Item<Raster<CPU>>; 4], executor: Option<&WgpuExecutor>) -> Result<Item<Raster<CPU>>, NodeError> {
	// An unconnected channel arrives as the default zero-sized raster, which counts as absent
	let present = |channel: Item<Raster<CPU>>| (channel.element().width > 0 && channel.element().height > 0).then_some(channel);
	let channels = channels.map(present);

	// All present channels must share the same dimensions
	let dimensions = |channel: &Item<Raster<CPU>>| UVec2::new(channel.element().width, channel.element().height);
	let mut present_channels = ["Red", "Green", "Blue", "Alpha"]
		.into_iter()
		.zip(&channels)
		.filter_map(|(name, channel)| Some((name, channel.as_ref()?)));
	let Some((first, first_channel)) = present_channels.next() else {
		return Ok(Item::default());
	};
	let (first_size, transform) = (dimensions(first_channel), first_channel.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM));
	if let Some((second, second_channel)) = present_channels.find(|(_, channel)| dimensions(channel) != first_size) {
		return Err(SizeMismatchError {
			first,
			first_size,
			second,
			second_size: dimensions(second_channel),
		}
		.into());
	}
	let (width, height) = (first_size.x, first_size.y);

	// A channel's effects grow it by the margin they cast past its edges, so every channel is placed within the widest margin
	let mut rendered_channels: [Option<Item<Raster<CPU>>>; 4] = Default::default();
	for (rendered, channel) in rendered_channels.iter_mut().zip(channels) {
		if let Some(channel) = channel {
			*rendered = Some(wgpu_executor::render_raster_effects(executor, channel).await.map_err(NodeError::new)?);
		}
	}
	let channels = rendered_channels;
	let margin = |channel: &Item<Raster<CPU>>| ((channel.element().width - width) / 2, (channel.element().height - height) / 2);
	let (margin_x, margin_y) = channels
		.iter()
		.flatten()
		.map(margin)
		.fold((0, 0), |(x, y), (channel_x, channel_y)| (x.max(channel_x), y.max(channel_y)));

	// Take this item's blending attributes from the first present channel, whose effects are carried out by now
	let Some(mut attributes) = channels.iter().flatten().next().map(|channel| channel.attributes().clone()) else {
		return Ok(Item::default());
	};
	let size = DVec2::new(width as f64, height as f64);
	let unit_margin = DVec2::new(margin_x as f64, margin_y as f64) / size;
	attributes.insert(
		ATTR_TRANSFORM,
		transform * DAffine2::from_translation(-unit_margin) * DAffine2::from_scale(DVec2::ONE + 2. * unit_margin),
	);

	// A channel's value at a pixel of the output, with nothing past its own edges, or `None` if the channel is absent
	let value = |channel: &Option<Item<Raster<CPU>>>, x: u32, y: u32| {
		channel.as_ref().map(|channel| {
			let (channel_margin_x, channel_margin_y) = margin(channel);
			let (x, y) = ((x + channel_margin_x).checked_sub(margin_x), (y + channel_margin_y).checked_sub(margin_y));
			x.zip(y).and_then(|(x, y)| channel.element().get_pixel(x, y)).map_or(0., |pixel| pixel.l().cast_linear_channel())
		})
	};

	// Set each output pixel's channels from the present inputs, defaulting absent color channels to 0 and absent alpha to 1
	let [red, green, blue, alpha] = &channels;
	let mut image = Image::new(width + 2 * margin_x, height + 2 * margin_y, Color::TRANSPARENT);
	for y in 0..image.height() {
		for x in 0..image.width() {
			let image_pixel = image.get_pixel_mut(x, y).unwrap();

			image_pixel.set_red(value(red, x, y).unwrap_or(0.));
			image_pixel.set_green(value(green, x, y).unwrap_or(0.));
			image_pixel.set_blue(value(blue, x, y).unwrap_or(0.));
			image_pixel.set_alpha(value(alpha, x, y).unwrap_or(1.));
		}
	}

	Ok(Item::from_parts(Raster::new_cpu(image), attributes))
}

fn pending_image_of_channels(
	_primary: &(),
	_red: &Item<Raster<CPU>>,
	_green: &Item<Raster<CPU>>,
	_blue: &Item<Raster<CPU>>,
	_alpha: &Item<Raster<CPU>>,
	_executor: &Item<Option<WgpuExecutor>>,
) -> Item<Raster<CPU>> {
	Item::default()
}

#[node_macro::node(category(""), version(2), placeholder = pending_extended_image)]
async fn extend_image_to_bounds(
	_: impl Ctx,
	image: Item<Raster<CPU>>,
	bounds: Item<DAffine2>,
	#[scope(wgpu_executor::EXECUTOR_SCOPE)] executor: Item<Option<WgpuExecutor>>,
) -> Result<Item<Raster<CPU>>, (Item<Raster<CPU>>, NodeError)> {
	let image = match wgpu_executor::render_raster_effects(executor.element().as_ref(), image.clone()).await {
		Ok(rendered) => rendered,
		Err(error) => return Err((image, NodeError::new(error))),
	};
	let bounds = *bounds.element();

	let image_transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
	let image_aabb = Bbox::unit().affine_transform(image_transform).to_axis_aligned_bbox();
	let bounds_aabb = Bbox::unit().affine_transform(bounds.transform()).to_axis_aligned_bbox();
	if image_aabb.contains(bounds_aabb.start) && image_aabb.contains(bounds_aabb.end) {
		return Ok(image);
	}

	let (image_width, image_height) = (image.element().width, image.element().height);
	if image_width == 0 || image_height == 0 {
		return empty_image(bounds, Color::TRANSPARENT).map_err(|error| (image, error.into()));
	}
	if image_transform.matrix2.determinant() == 0. {
		return Ok(image);
	}

	let orig_image_scale = DVec2::new(image_width as f64, image_height as f64);
	let layer_to_image_space = DAffine2::from_scale(orig_image_scale) * image_transform.inverse();
	let bounds_in_image_space = Bbox::unit().affine_transform(layer_to_image_space * bounds).to_axis_aligned_bbox();

	let new_start = bounds_in_image_space.start.floor().min(DVec2::ZERO);
	let new_end = bounds_in_image_space.end.ceil().max(orig_image_scale);
	let new_scale = new_end - new_start;

	// Copy over original image into enlarged image.
	let mut new_image = match Image::try_new(new_scale.x as u32, new_scale.y as u32, Color::TRANSPARENT) {
		Ok(new_image) => new_image,
		Err(error) => return Err((image, error.into())),
	};
	let (image, mut attributes) = image.into_parts();
	let offset_in_new_image = (-new_start).as_uvec2();
	for y in 0..image_height {
		let old_start = y * image_width;
		let new_start = (y + offset_in_new_image.y) * new_image.width + offset_in_new_image.x;
		let old_row = &image.data[old_start as usize..(old_start + image_width) as usize];
		let new_row = &mut new_image.data[new_start as usize..(new_start + image_width) as usize];
		new_row.copy_from_slice(old_row);
	}

	// Compute new transform.
	// let layer_to_new_texture_space = (DAffine2::from_scale(1. / new_scale) * DAffine2::from_translation(new_start) * layer_to_image_space).inverse();
	let new_texture_to_layer_space = image_transform * DAffine2::from_scale(1. / orig_image_scale) * DAffine2::from_translation(new_start) * DAffine2::from_scale(new_scale);

	attributes.insert(ATTR_TRANSFORM, new_texture_to_layer_space);
	Ok(Item::from_parts(Raster::new_cpu(new_image), attributes))
}

/// The image as it is, drawn with its effects, until its render is read back.
fn pending_extended_image(image: &Item<Raster<CPU>>, _bounds: &Item<DAffine2>, _executor: &Item<Option<WgpuExecutor>>) -> Item<Raster<CPU>> {
	image.clone()
}

/// Creates an image filled with one color, sized in pixels by the transform's scale and placed by the transform.
fn empty_image(transform: DAffine2, color: Color) -> Result<Item<Raster<CPU>>, ImageError> {
	let width = transform.transform_vector2(DVec2::new(1., 0.)).length() as u32;
	let height = transform.transform_vector2(DVec2::new(0., 1.)).length() as u32;

	let image = Image::try_new(width, height, color)?;

	Ok(Item::new_from_element(Raster::new_cpu(image)).with_attribute(ATTR_TRANSFORM, transform))
}

/// Displays an image from a file.
///
/// Reads PNG, JPG, GIF, WEBP, TIFF, BMP, TGA, ICO, HDR, and EXR files. Light brighter than white, as HDR and EXR files can hold, is clipped to white.
#[node_macro::node(category("Raster"), icon("NodeImage"), memoize)]
fn image(
	_: impl Ctx,
	_primary: (),
	/// The image file to display.
	#[widget(ParsedWidgetOverride::Custom = "image_file")]
	resource: Item<Resource>,
) -> Result<Item<Raster<CPU>>, ImageError> {
	let resource = resource.into_element();
	if resource.is_empty() {
		return Ok(Item::default());
	}
	let image = Image::from_encoded(resource.as_ref())?;

	Ok(Item::new_from_element(Raster::new_cpu(image)))
}

/// Generates customizable procedural noise patterns.
#[node_macro::node(category("Raster"), icon("NodeNoisePattern"), version(3))]
#[allow(clippy::too_many_arguments)]
fn noise_pattern(
	_: impl Ctx,
	_primary: (),
	#[hard(0..)] seed: Item<i64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_scale")]
	#[default(10.)]
	scale: Item<f64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_noise_type")] noise_type: Item<NoiseType>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_domain_warp_type")] domain_warp_type: Item<DomainWarpType>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_domain_warp_amplitude")]
	#[default(100.)]
	domain_warp_amplitude: Item<f64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_type")] fractal_type: Item<FractalType>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_octaves")]
	#[default(3)]
	#[hard(1..10)]
	fractal_octaves: Item<i64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_lacunarity")]
	#[default(2.)]
	fractal_lacunarity: Item<f64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_gain")]
	#[default(0.5)]
	fractal_gain: Item<f64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_weighted_strength")] fractal_weighted_strength: Item<f64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_ping_pong_strength")]
	#[default(2.)]
	fractal_ping_pong_strength: Item<f64>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_cellular_distance_function")] cellular_distance_function: Item<CellularDistanceFunction>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_cellular_return_type")] cellular_return_type: Item<CellularReturnType>,
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_cellular_jitter")]
	#[default(1.)]
	cellular_jitter: Item<f64>,
) -> Item<Generator> {
	let settings = NoiseSettings {
		seed: seed.into_element(),
		scale: scale.into_element(),
		noise_type: noise_type.into_element(),
		domain_warp_type: domain_warp_type.into_element(),
		domain_warp_amplitude: domain_warp_amplitude.into_element(),
		fractal_type: fractal_type.into_element(),
		fractal_octaves: fractal_octaves.into_element(),
		fractal_lacunarity: fractal_lacunarity.into_element(),
		fractal_gain: fractal_gain.into_element(),
		fractal_weighted_strength: fractal_weighted_strength.into_element(),
		fractal_ping_pong_strength: fractal_ping_pong_strength.into_element(),
		cellular_distance_function: cellular_distance_function.into_element(),
		cellular_return_type: cellular_return_type.into_element(),
		cellular_jitter: cellular_jitter.into_element(),
	};

	let mut generator = Item::new_from_element(Generator::Noise);
	settings.stamp(&mut generator);
	generator
}

/// Generates a Mandelbrot-style fractal filling the plane, as brightness for a 'Gradient Map' node to color. The origin is the complex plane's, where the Mandelbrot set's main body lies just left of it.
#[node_macro::node(category("Raster"), icon("NodeMandelbrot"), version(3))]
#[allow(clippy::too_many_arguments)]
fn mandelbrot(
	_: impl Ctx,
	_primary: (),
	/// Which fractal is iterated, the Mandelbrot set or one of its variations.
	fractal: Item<MandelbrotFractal>,
	/// What the brightness outside the set comes from.
	exterior: Item<MandelbrotExterior>,
	/// What the brightness inside the set comes from.
	interior: Item<MandelbrotInterior>,
	/// How many tendrils or rays appear for each turn around the set with the Tendrils or Rays exterior, or around each bulb's center with the Rays interior.
	#[widget(ParsedWidgetOverride::Custom = "mandelbrot_inspector_frequency")]
	#[default(1)]
	#[hard(1..64)]
	frequency: Item<i64>,
	/// How many units span one unit of the complex plane. The Mandelbrot set is about 2.5 of the plane's units across.
	#[default(100.)]
	#[hard(0..)]
	scale: Item<f64>,
	/// The most iterations before a point counts as inside the set. Higher values resolve finer detail along its edge, especially when zoomed in, but take longer to render.
	#[default(256)]
	#[hard(1..10000)]
	iterations: Item<i64>,
	/// The exponent each iteration raises a point's value to, which changes the fractal's shape. Powers that aren't integers tear the set along a seam, and render more slowly when zoomed in far.
	#[default(2.)]
	#[hard(1..32)]
	#[soft(2..8)]
	power: Item<f64>,
	/// How far the slice through the fractal turns from the Mandelbrot end, the selected fractal's own set at 0%, to the Julia end, the Julia set chosen by the Julia Slice at 100%, passing through hybrid shapes between them.
	#[name("Mandelbrot-to-Julia")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	mandelbrot_to_julia: Item<f64>,
	/// Which slice of the fractal the Mandelbrot end shows, chosen by where each point's orbit starts. Moved off the origin, it bends the selected fractal's set away from its classic shape. Its effect fades out as Mandelbrot-to-Julia rises.
	#[widget(ParsedWidgetOverride::Custom = "mandelbrot_inspector_mandelbrot_slice")]
	mandelbrot_slice: Item<DVec2>,
	/// Which slice of the fractal the Julia end shows, chosen by the point added each iteration. A point of the selected fractal's set gives that point's Julia set, and points near the set's edge often give intricate ones. Its effect fades in as Mandelbrot-to-Julia rises.
	#[widget(ParsedWidgetOverride::Custom = "mandelbrot_inspector_julia_slice")]
	#[default(-0.8, 0.156)]
	julia_slice: Item<DVec2>,
) -> Item<Generator> {
	let settings = MandelbrotSettings {
		fractal: fractal.into_element(),
		exterior: exterior.into_element(),
		interior: interior.into_element(),
		frequency: frequency.into_element(),
		scale: scale.into_element(),
		iterations: iterations.into_element(),
		power: power.into_element(),
		mandelbrot_to_julia: mandelbrot_to_julia.into_element(),
		mandelbrot_slice: mandelbrot_slice.into_element(),
		julia_slice: julia_slice.into_element(),
	};

	let mut generator = Item::new_from_element(Generator::Mandelbrot);
	settings.stamp(&mut generator);
	generator
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn channels_stay_aligned_when_effects_grow_only_one() {
		use graphic_types::{Effect, EffectOperation, Graphic, stamp_effect};

		let Some(executor) = futures::executor::block_on(WgpuExecutor::for_tests()) else { return };
		let gray = |value: f32| {
			let image = Image::new(8, 8, Color::from_rgbaf32_unchecked(value, value, value, 1.));
			Item::new_from_element(Raster::new_cpu(image)).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(8.)))
		};

		// Only the red channel is blurred, which grows it by the blur's margin
		let mut red = gray(1.);
		stamp_effect(
			&mut red,
			Effect::new(&EffectOperation::Blur {
				radius_mask: Graphic::default(),
				radius: 1.,
				box_blur: false,
				gamma: false,
			}),
		);
		let image = futures::executor::block_on(image_of_channels([red, gray(0.5), gray(0.25), gray(1.)], Some(&executor))).unwrap();

		// The other channels are placed within the same margin, and the whole image keeps its place in the document
		let raster = image.element();
		assert!(raster.width > 8 && raster.height > 8, "the image grows to hold the blur, rather than coming out empty");
		let transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
		let to_pixels = DAffine2::from_scale(DVec2::new(raster.width as f64, raster.height as f64)) * transform.inverse();
		let center = to_pixels.transform_point2(DVec2::splat(4.)).as_uvec2();
		let pixel = raster.get_pixel(center.x, center.y).unwrap();
		assert!((pixel.g() - 0.5).abs() < 1e-6 && (pixel.b() - 0.25).abs() < 1e-6, "the unblurred channels line up: {pixel:?}");
	}
}
