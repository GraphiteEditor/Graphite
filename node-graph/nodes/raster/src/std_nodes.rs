use crate::adjustments::{CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, MandelbrotExterior, MandelbrotFractal, MandelbrotInterior, NoiseType};
use core_types::context::Ctx;
use core_types::list::Item;
use dyn_any::DynAny;
use glam::DVec2;
use graphene_resource::Resource;
use graphic_types::generator::{Generator, MandelbrotSettings, NoiseSettings};
use raster_types::{Image, ImageError, PixelGrid};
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

/// Displays an image from a file.
///
/// Reads PNG, JPG, GIF, WEBP, TIFF, BMP, TGA, ICO, HDR, and EXR files. Light brighter than white, as HDR and EXR files can hold, is clipped to white.
#[node_macro::node(category("Value", 3, 3), icon("NodeImage"), memoize, version(2))]
fn image(
	_: impl Ctx,
	_primary: (),
	/// The image file to display.
	#[widget(ParsedWidgetOverride::Custom = "image_file")]
	resource: Item<Resource>,
) -> Result<Item<Image>, ImageError> {
	let resource = resource.into_element();
	if resource.is_empty() {
		return Ok(Item::default());
	}
	let image = PixelGrid::from_encoded(resource.as_ref())?;

	Ok(Item::new_from_element(Image::new(image)))
}

/// Generates customizable procedural noise patterns.
#[node_macro::node(
	category("Raster", "Generator", 1, 2),
	keywords("Fractal Noise", "Cellular Noise", "Worley Noise", "Clouds", "Voronoi Noise", "Coherent Noise", "Perlin Noise", "Simplex Noise"),
	icon("NodeNoisePattern"),
	version(3)
)]
#[allow(clippy::too_many_arguments)]
fn noise_pattern(
	_: impl Ctx,
	_primary: (),
	/// The number that picks which random variation of the pattern appears, so each seed gives a different pattern of the same character.
	#[hard(0..)]
	seed: Item<i64>,
	/// The size of the pattern's features in document units, so larger values give broader, smoother shapes. White Noise ignores this, giving each square of one document unit its own value.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_scale")]
	#[default(10.)]
	scale: Item<f64>,
	/// The algorithm generating the pattern: smooth blobs (Perlin and the OpenSimplex2 types), cells like stones or scales (Cellular), softer grid-aligned blobs (Value types), or random static (White Noise).
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_noise_type")]
	noise_type: Item<NoiseType>,
	/// The noise used to push the pattern's positions around, swirling it into flowing, marbled shapes, or None to leave it undistorted. White Noise is never warped.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_domain_warp_type")]
	domain_warp_type: Item<DomainWarpType>,
	/// Roughly how far, in document units, the domain warp pushes positions around, so larger values swirl the pattern more.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_domain_warp_amplitude")]
	#[default(100.)]
	domain_warp_amplitude: Item<f64>,
	/// How layers of the noise at ever finer scales are combined: Fractional Brownian Motion adds natural detail, Ridged forms sharp creases, and Ping Pong folds values into bands. The Domain Warp Only types layer the warp instead of the noise.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_type")]
	fractal_type: Item<FractalType>,
	/// How many layers at ever finer scales are combined, each adding smaller detail at the cost of render time. Unless the fractal type is a Domain Warp Only type, more layers also weaken the domain warp.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_octaves")]
	#[default(3)]
	#[hard(1..10)]
	fractal_octaves: Item<i64>,
	/// How much finer each layer is than the one before, so 2 halves the feature size from one layer to the next.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_lacunarity")]
	#[default(2.)]
	fractal_lacunarity: Item<f64>,
	/// How strong each layer is compared to the one before, so lower values keep fine detail subtle and higher values make it rough. Unless the fractal type is a Domain Warp Only type, higher values also weaken the domain warp.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_gain")]
	#[default(0.5)]
	fractal_gain: Item<f64>,
	/// How much each layer is weakened where the layer before it is dark, from 0 for detail spread evenly to 1 for detail mostly in the bright areas. The Domain Warp Only fractal types ignore this.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_weighted_strength")]
	fractal_weighted_strength: Item<f64>,
	/// How many times values fold back and forth with the Ping Pong fractal type, so higher values give more, thinner bands.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_ping_pong_strength")]
	#[default(2.)]
	fractal_ping_pong_strength: Item<f64>,
	/// How distance to each cell's center point is measured with Cellular noise, which shapes the cells: round (Euclidean), angular and diamond-like (Manhattan), or in between (Hybrid).
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_cellular_distance_function")]
	cellular_distance_function: Item<CellularDistanceFunction>,
	/// What value each spot takes with Cellular noise: one flat random value per cell (Cell Value), or a shading from its distances to the nearest (F1) and next nearest (F2) cell centers, combined as each option shows.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_cellular_return_type")]
	cellular_return_type: Item<CellularReturnType>,
	/// How far each cell's center point strays randomly from a regular grid with Cellular noise, from identical square cells at 0 to natural, irregular cells at 1. Values above 1 can cause artifacts.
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
#[node_macro::node(category("Raster", "Generator", 1, 1), keywords("Fractal", "Julia Set"), icon("NodeMandelbrot"), version(3))]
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

// TODO: Remove this node
/// Type-asserts a value to be image data.
#[node_macro::node(category(""), version(2))]
fn as_image(
	_: impl Ctx,
	/// The value to pass through as `Image`, pinning down the type of a wire that could otherwise carry several kinds of content.
	value: Item<Image>,
) -> Item<Image> {
	value
}
