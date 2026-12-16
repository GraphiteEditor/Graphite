use crate::adjustments::{CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, MandelbrotExterior, MandelbrotFractal, MandelbrotInterior, NoiseType};
use crate::gpu_params;
use crate::raster_kernel::{KernelFrame, RasterKernel, Wgsl, raster_kernel_pipeline, raster_placement, run_raster_kernel, union_frame};
use core_types::ATTR_TRANSFORM;
use core_types::context::{Ctx, ExtractFootprint};
use core_types::list::Item;
use core_types::math::bbox::Bbox;
use core_types::transform::Transform;
use core_types::{Interrupt, NodeError};
use glam::{DAffine2, DVec2, UVec2};
use graphene_resource::Resource;
use graphic_types::generator::{GeneratorPattern, MandelbrotSettings, NoiseSettings};
use raster_types::{CPU, GPU, Raster, Storage};
use raster_types::{Image, ImageError};
use wgpu_executor::WgpuPipelineCache;
use wgpu_executor::raster_kernel::render_generator;

/// Combines four grayscale images into one image, taking its red, green, blue, and alpha channels from the brightness of each.
///
/// The channels are placed by their own transforms into the area they cover together. An empty channel gives zero, or full opacity for the alpha channel.
#[node_macro::node(category("Raster"), icon("NodeChannelsToImage"), name("Channels to Image"), memoize)]
fn channels_to_image(
	_: impl Ctx,
	_primary: (),
	/// The image whose brightness becomes the red channel.
	#[expose] red: Item<Raster<GPU>>,
	/// The image whose brightness becomes the green channel.
	#[expose] green: Item<Raster<GPU>>,
	/// The image whose brightness becomes the blue channel.
	#[expose] blue: Item<Raster<GPU>>,
	/// The image whose brightness becomes the alpha channel.
	#[expose] alpha: Item<Raster<GPU>>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<Raster<GPU>>, Interrupt> {
	// Each channel is placed by its transform into their `union_frame`, which takes the red channel's attributes with the frame as its coverage, and gives its luminance weighted by its alpha.
	// An empty channel gives zero, or full opacity for the alpha channel.
	let channels = [red, green, blue, alpha];
	if channels.iter().all(|channel| channel.element().is_empty()) {
		return Ok(Item::default());
	}

	let frame = union_frame(&channels.each_ref().map(raster_placement)).ok_or_else(|| NodeError::new("Every channel must be placed by an invertible transform"))?;
	let raster = run_raster_kernel(&CombineChannels {}, frame.kernel_inputs(&channels.each_ref().map(Item::element)), frame.size, pipeline.element())?;

	let [red, ..] = channels;
	let red_transform: DAffine2 = red.attribute_cloned_or_default(ATTR_TRANSFORM);
	let (_, attributes) = red.into_parts();
	Ok(Item::from_parts(raster.with_coverage(red_transform.inverse() * frame.transform), attributes))
}

#[node_macro::node(category(""))]
fn extend_image_to_bounds(
	_: impl Ctx,
	image: Item<Raster<GPU>>,
	bounds: Item<DAffine2>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<Raster<GPU>>, Interrupt> {
	let bounds = *bounds.element();
	if image.element().is_empty() {
		return Ok(image);
	}

	let (image_size, image_transform) = raster_placement(&image);
	let image_aabb = Bbox::unit().affine_transform(image_transform).to_axis_aligned_bbox();
	let bounds_aabb = Bbox::unit().affine_transform(bounds.transform()).to_axis_aligned_bbox();
	if image_transform.matrix2.determinant() == 0. || (image_aabb.contains(bounds_aabb.start) && image_aabb.contains(bounds_aabb.end)) {
		return Ok(image);
	}

	let orig_image_scale = image_size.as_dvec2();
	let layer_to_image_space = DAffine2::from_scale(orig_image_scale) * image_transform.inverse();
	let bounds_in_image_space = Bbox::unit().affine_transform(layer_to_image_space * bounds).to_axis_aligned_bbox();
	let new_start = bounds_in_image_space.start.floor().min(DVec2::ZERO);
	let new_scale = bounds_in_image_space.end.ceil().max(orig_image_scale) - new_start;
	let transform = image_transform * DAffine2::from_scale(1. / orig_image_scale) * DAffine2::from_translation(new_start) * DAffine2::from_scale(new_scale);

	let frame = KernelFrame::new(new_scale.as_uvec2(), transform, &[(image_size, image_transform)]);
	let offset = new_start.as_ivec2();
	let kernel = ExtendToBounds {
		offset_x: offset.x,
		offset_y: offset.y,
	};
	let raster = run_raster_kernel(&kernel, frame.kernel_inputs(&[image.element()]), frame.size, pipeline.element())?;

	let image_logical_transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
	let (_, attributes) = image.into_parts();
	Ok(Item::from_parts(raster.with_coverage(image_logical_transform.inverse() * transform), attributes))
}

gpu_params! {
	#[derive(Clone)]
	struct CombineChannels {}
}

impl RasterKernel for CombineChannels {
	const INPUTS: usize = 4;
	fn wgsl() -> Wgsl {
		Wgsl::body(
			r#"
			let red = input_0_at(coord);
			let green = input_1_at(coord);
			let blue = input_2_at(coord);
			let alpha = select(input_3_at(coord), vec4<f32>(1.), any(input_3_size() == vec2<i32>(0)));
			return vec4<f32>(luminance_rec_709(red) * red.a, luminance_rec_709(green) * green.a, luminance_rec_709(blue) * blue.a, luminance_rec_709(alpha) * alpha.a);
			"#,
		)
	}
}

gpu_params! {
	#[derive(Clone)]
	struct ExtendToBounds {
		offset_x: i32,
		offset_y: i32,
	}
}

impl RasterKernel for ExtendToBounds {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::body(
			r#"
			let texel = coord + vec2<i32>(offset_x, offset_y);
			if any(texel < vec2<i32>(0)) || any(texel >= input_0_size()) {
				return vec4<f32>(0.);
			}
			return input_0_load(texel);
			"#,
		)
	}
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
#[node_macro::node(category("Raster"), icon("NodeNoisePattern"), version(2))]
#[allow(clippy::too_many_arguments)]
fn noise_pattern(
	ctx: impl ExtractFootprint + Ctx,
	_primary: (),
	/// Whether the pattern is clipped to a 100 by 100 pixel square, rather than filling the whole view.
	#[default(true)] clip: Item<bool>,
	/// The number that picks which random variation of the pattern appears, so each seed gives a different pattern of the same character.
	#[hard(0..)] seed: Item<i64>,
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
	/// How many layers of noise at ever finer scales are combined, each adding smaller detail at the cost of render time. Unused when the fractal type is None.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_octaves")]
	#[default(3)]
	#[hard(1..10)]
	fractal_octaves: Item<i64>,
	/// How much finer each layer is than the one before, so 2 halves the feature size from one layer to the next.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_lacunarity")]
	#[default(2.)]
	fractal_lacunarity: Item<f64>,
	/// How strong each layer is compared to the one before, so lower values keep fine detail subtle and higher values make it rough.
	#[widget(ParsedWidgetOverride::Custom = "noise_inspector_fractal_gain")]
	#[default(0.5)]
	fractal_gain: Item<f64>,
	/// How much each layer is weakened where the layer before it is dark, from 0 for detail spread evenly to 1 for detail mostly in the bright areas.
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<Raster<GPU>>, Interrupt> {
	let (clip, seed, scale, domain_warp_amplitude) = (*clip.element(), *seed.element(), *scale.element(), *domain_warp_amplitude.element());
	let (fractal_octaves, fractal_lacunarity, fractal_gain) = (*fractal_octaves.element(), *fractal_lacunarity.element(), *fractal_gain.element());
	let (fractal_weighted_strength, fractal_ping_pong_strength, cellular_jitter) = (*fractal_weighted_strength.element(), *fractal_ping_pong_strength.element(), *cellular_jitter.element());
	let (noise_type, domain_warp_type, fractal_type) = (noise_type.into_element(), domain_warp_type.into_element(), fractal_type.into_element());
	let (cellular_distance_function, cellular_return_type) = (cellular_distance_function.into_element(), cellular_return_type.into_element());

	let footprint = ctx.footprint();
	let viewport_bounds = footprint.viewport_bounds_in_local_space();

	// TODO: Remove "clip" entirely (and its arbitrary 100x100 clipping square) once we have proper resolution-aware layer clipping
	const CLIPPING_SQUARE_SIZE: f64 = 100.;
	let logical_transform = if clip { DAffine2::from_scale(DVec2::splat(CLIPPING_SQUARE_SIZE)) } else { DAffine2::IDENTITY };

	let mut size = viewport_bounds.size();
	let mut offset = viewport_bounds.start;
	if clip {
		let image_bounds = Bbox::from_transform(logical_transform).to_axis_aligned_bbox();
		let intersection = viewport_bounds.intersect(&image_bounds);

		offset = (intersection.start - image_bounds.start).max(DVec2::ZERO);
		size = intersection.size();
	}

	// If the image would not be visible, return an empty image
	if size.x <= 0. || size.y <= 0. {
		return Ok(Item::default().with_attribute(ATTR_TRANSFORM, logical_transform));
	}

	let transform = DAffine2::from_translation(offset) * DAffine2::from_scale(size);

	let footprint_scale = footprint.scale();
	let width = (size.x * footprint_scale.x) as u32;
	let height = (size.y * footprint_scale.y) as u32;
	if width == 0 || height == 0 {
		return Ok(Item::default().with_attribute(ATTR_TRANSFORM, logical_transform));
	}

	let noise = GeneratorPattern::Noise(NoiseSettings {
		seed,
		scale,
		noise_type,
		domain_warp_type,
		domain_warp_amplitude,
		fractal_type,
		fractal_octaves,
		fractal_lacunarity,
		fractal_gain,
		fractal_weighted_strength,
		fractal_ping_pong_strength,
		cellular_distance_function,
		cellular_return_type,
		cellular_jitter,
	});
	let raster = render_generator(&noise, [offset, offset + size], UVec2::new(width, height), pipeline.element())?;

	Ok(Item::new_from_element(raster.with_coverage(logical_transform.inverse() * transform)).with_attribute(ATTR_TRANSFORM, logical_transform))
}

/// Generates a Mandelbrot-style fractal filling the plane, as brightness for a 'Gradient Map' node to color. The origin is the complex plane's, where the Mandelbrot set's main body lies just left of it.
#[node_macro::node(category("Raster"), icon("NodeMandelbrot"), version(3))]
#[allow(clippy::too_many_arguments)]
fn mandelbrot(
	ctx: impl ExtractFootprint + Ctx,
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
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<WgpuPipelineCache>,
) -> Result<Item<Raster<GPU>>, Interrupt> {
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

	// The pattern fills the plane, so it's rendered across the whole area in view at the footprint's resolution
	let footprint = ctx.footprint();
	let viewport_bounds = footprint.viewport_bounds_in_local_space();
	let size = viewport_bounds.size();
	let resolution = (size * footprint.scale()).as_uvec2();
	if !(size.x > 0. && size.y > 0.) || resolution.x == 0 || resolution.y == 0 {
		return Ok(Item::default());
	}

	let area = [viewport_bounds.start, viewport_bounds.end];
	let raster = render_generator(&GeneratorPattern::Mandelbrot(settings), area, resolution, pipeline.element())?;

	Ok(Item::new_from_element(raster.with_coverage(DAffine2::from_translation(area[0]) * DAffine2::from_scale(size))))
}

/// Type-asserts a value to be raster data.
#[node_macro::node(category("Data: Type Assertion"))]
fn as_raster(
	_: impl Ctx,
	/// The value to pass through as `Raster`, pinning down the type of a wire that could otherwise carry several kinds of content.
	value: Item<Raster<CPU>>,
) -> Item<Raster<CPU>> {
	value
}
