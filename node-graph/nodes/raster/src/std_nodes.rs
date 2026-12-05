use crate::adjustments::{CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, MandelbrotExterior, MandelbrotFractal, MandelbrotInterior, NoiseType};
use core_types::ATTR_TRANSFORM;
use core_types::color::Color;
use core_types::context::Ctx;
use core_types::list::Item;
use core_types::math::bbox::Bbox;
use core_types::transform::Transform;
use dyn_any::DynAny;
use glam::{DAffine2, DVec2};
use graphene_resource::Resource;
use graphic_types::generator::{Generator, MandelbrotSettings, NoiseSettings};
use raster_kernels::evaluate_raster_effects;
use raster_types::{CPU, Raster};
use raster_types::{Image, ImageError};
use std::fmt::Debug;
use std::hash::Hash;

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

#[node_macro::node(transient)]
fn extend_image_to_bounds(_: impl Ctx, image: Item<Raster<CPU>>, bounds: Item<DAffine2>) -> Result<Item<Raster<CPU>>, (Item<Raster<CPU>>, ImageError)> {
	let image = evaluate_raster_effects(image);
	let bounds = *bounds.element();

	let image_transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
	let image_aabb = Bbox::unit().affine_transform(image_transform).to_axis_aligned_bbox();
	let bounds_aabb = Bbox::unit().affine_transform(bounds.transform()).to_axis_aligned_bbox();
	if image_aabb.contains(bounds_aabb.start) && image_aabb.contains(bounds_aabb.end) {
		return Ok(image);
	}

	let (image_width, image_height) = (image.element().width, image.element().height);
	if image_width == 0 || image_height == 0 {
		return empty_image(bounds, Color::TRANSPARENT).map_err(|error| (image, error));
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
		Err(error) => return Err((image, error)),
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
