use core_types::list::Item;
use core_types::{ATTR_TRANSFORM, Color, Ctx};
use glam::{DAffine2, DVec2};
use graphic_types::raster_types::Image;
use graphic_types::resampling::MAX_WAVE_GENERATORS;
use graphic_types::{DisplaceMode, Effect, EffectOperation, Generator, Graphic, RadialBlurMethod, Vector, WarpStyle, WaveType, linked_to_content, stamp_effect};
use vector_types::{Gradient, GradientSpread};

/// Smears the input graphics along a line, as if they moved while being captured.
#[node_macro::node(category("Raster", "Filter", 1, 2), keywords("Directional Blur", "Streak Blur"), icon("NodeMotionBlur"))]
fn motion_blur<T>(
	_: impl Ctx,
	/// The content to smear.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The direction of the line each point is smeared along, counterclockwise from the right. Opposite directions smear alike.
	#[unit("°")]
	#[range]
	#[soft(-90..90)]
	angle: Item<f64>,
	/// How long the line each point is smeared along is. Negative distances smear like positive ones.
	#[unit(" px")]
	#[range]
	#[soft(0..250)]
	#[default(10.)]
	distance: Item<f64>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::MotionBlur {
			angle: *angle.element(),
			distance: *distance.element(),
			gamma: *gamma.element(),
		}),
	);
	content
}

/// Smears the input graphics along circles around a center, or along lines through it.
#[node_macro::node(category("Raster", "Filter", 1, 3), keywords("Zoom Blur", "Spin Blur", "Rotational Blur"), icon("NodeRadialBlur"), version(2))]
fn radial_blur<T>(
	_: impl Ctx,
	/// The content to smear.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// Whether the content spins around the center or zooms toward it.
	method: Item<RadialBlurMethod>,
	/// How far the content smears: the degrees each point spins through, or for a zoom, twice the percentage of its distance from the center that it smears across.
	#[range]
	#[hard(0..360)]
	#[soft(..100)]
	#[default(10.)]
	amount: Item<f64>,
	/// Places the circle the content spins along, with the center it spins around or zooms toward, measured from the origin of the content's local coordinate space. By default, it's a circle 500 px across centered at (250, 250).
	///
	/// Stretching, turning, or slanting the circle makes a spin follow ellipses rather than circles. Its size changes nothing, and a zoom only uses its center.
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::RadialBlur {
			method: *method.element(),
			amount: *amount.element(),
			transform: *transform.element(),
			gamma: *gamma.element(),
		}),
	);
	content
}

/// Turns the input graphics around the center of a circle, the most at the center and none at its edge.
#[node_macro::node(category("Raster", "Filter", 6, 1), keywords("Swirl", "Twist"), icon("NodeTwirl"))]
fn twirl<T>(
	_: impl Ctx,
	/// The content to turn.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How far the center turns, clockwise for a positive angle.
	#[unit("°")]
	#[range]
	#[soft(-999..999)]
	#[default(50.)]
	angle: Item<f64>,
	/// Places the circle the content turns within, measured from the origin of the content's local coordinate space, which stretching, turning, or slanting makes an ellipse. By default, it's a circle 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Twirl {
			angle: *angle.element(),
			transform: *transform.element(),
		}),
	);
	content
}

/// Squeezes the input graphics toward the center of a circle, or pushes them out from it.
#[node_macro::node(category("Raster", "Filter", 6, 2), keywords("Squeeze"), icon("NodePinch"))]
fn pinch<T>(
	_: impl Ctx,
	/// The content to squeeze.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How strongly the content squeezes toward the center, or pushes out from it when negative. Past 100% either way, it grows stronger until the content folds over.
	#[unit("%")]
	#[range]
	#[soft(-100..100)]
	#[default(50.)]
	amount: Item<f64>,
	/// Places the circle the content squeezes within, measured from the origin of the content's local coordinate space, which stretching, turning, or slanting makes an ellipse. By default, it's a circle 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Pinch {
			amount: *amount.element(),
			transform: *transform.element(),
		}),
	);
	content
}

/// Bulges the input graphics out from the center of a circle, as if wrapped around a ball or an upright cylinder, or sinks them.
#[node_macro::node(
	category("Raster", "Filter", 6, 3),
	keywords("Lens Distortion", "Bulge", "Fisheye", "Cylindrical Wrap", "Spherical Wrap"),
	icon("NodeSpherize")
)]
fn spherize<T>(
	_: impl Ctx,
	/// The content to bulge.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How strongly the content bulges out, or sinks in when negative. Past 100% either way, it grows stronger until the content folds over.
	#[unit("%")]
	#[range]
	#[soft(-100..100)]
	#[default(100.)]
	amount: Item<f64>,
	/// Bulges the content only across, as if wrapped around an upright cylinder, rather than both ways around a ball.
	cylindrical: Item<bool>,
	/// Places the circle the content bulges within, measured from the origin of the content's local coordinate space, which stretching, turning, or slanting makes an ellipse. By default, it's a circle 500 px across centered at (250, 250).
	///
	/// When cylindrical, the content bends as if wrapped around a cylinder as wide as the circle, within a band that runs on endlessly along it. Turning the transform turns the cylinder.
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Spherize {
			amount: *amount.element(),
			cylindrical: *cylindrical.element(),
			transform: *transform.element(),
		}),
	);
	content
}

/// Wraps the input graphics within a square around its center, or unwraps them, clearing everything outside the square.
#[node_macro::node(
	category("Raster", "Filter", 6, 4),
	keywords("Polar to UV", "Tiny Planet", "Polar to Rectangular", "Rectangular to Polar"),
	icon("NodePolarCoordinates")
)]
fn polar_coordinates<T>(
	_: impl Ctx,
	/// The content to wrap.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// Unwraps the content from around the square's center. Unchecked, the content wraps around the center, the square's top edge gathering there and its bottom edge running around the circle within it.
	inverse: Item<bool>,
	/// Places the square the content wraps within, measured from the origin of the content's local coordinate space. The seam where its left and right edges meet runs straight up from its center. By default, it's a square 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::PolarCoordinates {
			inverse: *inverse.element(),
			transform: *transform.element(),
		}),
	);
	content
}

/// Bends the input graphics within a box into a preset shape, like an arc, a flag, or a fish, clearing everything outside the bent box.
#[node_macro::node(category("Raster", "Filter", 6, 8), icon("NodeWarp"))]
#[allow(clippy::too_many_arguments)]
fn warp<T>(
	_: impl Ctx,
	/// The content to bend.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The shape the box bends into.
	style: Item<WarpStyle>,
	/// Bends the box's left and right edges instead of its top and bottom.
	vertical: Item<bool>,
	/// How strongly the shape bends the box, the other way when negative.
	#[unit("%")]
	#[range]
	#[hard(-100..100)]
	#[default(50.)]
	bend: Item<f64>,
	/// How much taller the box's right side grows than its left, or the left than the right when negative, as if turned away in perspective.
	#[unit("%")]
	#[range]
	#[hard(-100..100)]
	horizontal_distortion: Item<f64>,
	/// How much wider the box's bottom grows than its top, or the top than the bottom when negative, as if tipped away in perspective.
	#[unit("%")]
	#[range]
	#[hard(-100..100)]
	vertical_distortion: Item<f64>,
	/// Places the box the content bends within, measured from the origin of the content's local coordinate space. By default, it's a square 500 px across centered at (250, 250).
	#[unit(" px")]
	#[default(250., 250., 500., 500.)]
	transform: Item<DAffine2>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Warp {
			style: *style.element(),
			bend: *bend.element(),
			horizontal_distortion: *horizontal_distortion.element(),
			vertical_distortion: *vertical_distortion.element(),
			vertical: *vertical.element(),
			transform: *transform.element(),
		}),
	);
	content
}

/// Moves the input graphics by crossing ripples, like the surface of a pond.
#[node_macro::node(category("Raster", "Filter", 6, 5), keywords("Wave"), icon("NodeRipple"))]
fn ripple<T>(
	_: impl Ctx,
	/// The content to ripple.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How far the ripples move the content, as a share of the most their size moves it.
	#[unit("%")]
	#[range]
	#[soft(-999..999)]
	#[default(100.)]
	amount: Item<f64>,
	/// How far apart the ripples are. Larger ripples also move the content farther. A negative size turns the ripples a half turn about the content's origin.
	#[unit(" px")]
	#[range]
	#[soft(1..64)]
	#[default(16.)]
	size: Item<f64>,
	/// What shows where the content moves in from past its bounds: its edge pixels (Pad), its mirror image (Reflect), the content from the opposite side (Repeat), or nothing (Clear). All but Clear keep the result within the bounds.
	#[default(GradientSpread::Clear)]
	edge_mode: Item<GradientSpread>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Ripple {
			amount: *amount.element(),
			size: *size.element(),
			edge_mode: *edge_mode.element(),
		}),
	);
	content
}

/// Moves the input graphics across by undulations down them, and down by undulations across them, summed over generators of random wavelengths, amplitudes, and phases.
#[node_macro::node(category("Raster", "Filter", 6, 6), keywords("Ripple"), icon("NodeWave"))]
#[allow(clippy::too_many_arguments)]
fn wave<T>(
	_: impl Ctx,
	/// The content to undulate.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The shape of each undulation.
	wave_type: Item<WaveType>,
	/// How many generators of undulations add together.
	#[hard(1..100)]
	#[default(5)]
	total_generators: Item<i64>,
	/// The shortest distance over which a generator's undulations repeat. A negative distance mirrors them.
	#[unit(" px")]
	#[range]
	#[soft(1..999)]
	#[default(20.)]
	wavelength_min: Item<f64>,
	/// The longest distance over which a generator's undulations repeat. A negative distance mirrors them.
	#[unit(" px")]
	#[range]
	#[soft(1..999)]
	#[default(240.)]
	wavelength_max: Item<f64>,
	/// The least distance a generator moves the content. A negative distance moves it the opposite way.
	#[unit(" px")]
	#[range]
	#[soft(0..999)]
	#[default(4.)]
	amplitude_min: Item<f64>,
	/// The most distance a generator moves the content. A negative distance moves it the opposite way.
	#[unit(" px")]
	#[range]
	#[soft(0..999)]
	#[default(28.)]
	amplitude_max: Item<f64>,
	/// The share of the generators' movement across that the content keeps, which a negative share reverses.
	#[unit("%")]
	#[range]
	#[soft(-100..100)]
	#[default(100.)]
	horizontal_scale: Item<f64>,
	/// The share of the generators' movement down that the content keeps, which a negative share reverses.
	#[unit("%")]
	#[range]
	#[soft(-100..100)]
	#[default(100.)]
	vertical_scale: Item<f64>,
	/// What shows where the content moves in from past its bounds: its edge pixels (Pad), its mirror image (Reflect), the content from the opposite side (Repeat), or nothing (Clear). All but Clear keep the result within the bounds.
	#[default(GradientSpread::Clear)]
	edge_mode: Item<GradientSpread>,
	/// The seed for the random wavelengths, amplitudes, and phases of the generators. The same seed always gives the same undulations.
	#[hard(0..)]
	seed: Item<i64>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Wave {
			wave_type: *wave_type.element(),
			total_generators: (*total_generators.element()).clamp(0, MAX_WAVE_GENERATORS as i64) as u32,
			wavelength_min: *wavelength_min.element(),
			wavelength_max: *wavelength_max.element(),
			amplitude_min: *amplitude_min.element(),
			amplitude_max: *amplitude_max.element(),
			horizontal_scale: *horizontal_scale.element(),
			vertical_scale: *vertical_scale.element(),
			edge_mode: *edge_mode.element(),
			seed: *seed.element() as u32,
		}),
	);
	content
}

/// Moves each point of the input graphics by how light a map is there. Middle gray (level 128 of 255) moves nothing, and the maps' transparent areas count as middle gray.
///
/// In Angle mode, lighter areas of the Displacement map move the content along the angle, and darker areas move it the opposite way. In X and Y mode, lighter areas of the X Displacement map move it right and those of the Y Displacement map move it down, while darker areas move it left or up. These directions follow the content's own axes, turning with it.
#[node_macro::node(
	category("Raster", "Filter", 6, 7),
	keywords("Distort", "Displacement Map", "Liquify"),
	icon("NodeDisplace"),
	inspector("displace_inspector")
)]
#[allow(clippy::too_many_arguments)]
fn displace<T>(
	_: impl Ctx,
	/// The content to move.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// Whether one map moves the content along an angle, or one moves it across and another down.
	mode: Item<DisplaceMode>,
	/// The image, gradient, or other graphic that moves the content along the angle in Angle mode, drawn where it's placed. Past its edges, nothing moves.
	displacement: Item<Graphic>,
	/// The direction that lighter areas of the map move the content, counterclockwise from the right.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(135.)]
	angle: Item<f64>,
	/// How far the map's white areas move the content along the angle, and its black areas the opposite way. Negative values reverse the direction.
	#[unit(" px")]
	#[default(10.)]
	distance: Item<f64>,
	/// The image, gradient, or other graphic that moves the content across in X and Y mode, drawn where it's placed. Past its edges, nothing moves.
	x_displacement: Item<Graphic>,
	/// The image, gradient, or other graphic that moves the content down in X and Y mode, drawn where it's placed. Past its edges, nothing moves.
	y_displacement: Item<Graphic>,
	/// How far the X Displacement map's white areas move the content right (and its black areas left), and the Y Displacement map's white areas move it down (and its black areas up). Negative values reverse each direction.
	#[unit(" px")]
	#[default(10., 10.)]
	offset: Item<DVec2>,
	/// What shows where the content moves in from past its bounds: its edge pixels (Pad), its mirror image (Reflect), the content from the opposite side (Repeat), or nothing (Clear). All but Clear keep the result within the bounds.
	#[default(GradientSpread::Clear)]
	edge_mode: Item<GradientSpread>,
) -> Item<T> {
	// Only each wire envelope's effects carry over, since its other attributes would nest the map as a group
	let [displacement, x_displacement, y_displacement] = [displacement, x_displacement, y_displacement].map(graphic_types::paint_with_envelope_effects);

	// Without a map for its mode to read, nothing moves
	let mode = *mode.element();
	let unwired = |map: &Graphic| matches!(map, Graphic::None(_) | Graphic::NoneList(_));
	let reads_nothing = match mode {
		DisplaceMode::Angle => unwired(&displacement),
		DisplaceMode::XAndY => unwired(&x_displacement) && unwired(&y_displacement),
	};
	if reads_nothing {
		return content;
	}

	// Like a mask, each map lines up with where it lies now, then moves with the content
	let placement = content.attribute_cloned_or_default(ATTR_TRANSFORM);
	let [displacement, x_displacement, y_displacement] = [displacement, x_displacement, y_displacement].map(|map| linked_to_content(map, placement));

	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Displace {
			mode,
			displacement,
			angle: *angle.element(),
			distance: *distance.element(),
			x_displacement,
			y_displacement,
			offset: *offset.element(),
			edge_mode: *edge_mode.element(),
		}),
	);
	content
}

/// Breaks the input graphics into a grid of square cells, each filled with the average color of the content within it.
#[node_macro::node(category("Raster", "Filter", 5, 1), keywords("Mosaic"), icon("NodePixelate"))]
fn pixelate<T>(
	_: impl Ctx,
	/// The content to break into cells.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How wide and tall each cell is. The content's edges cut short the cells they cross.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(2..200)]
	#[default(10.)]
	cell_size: Item<f64>,
	/// Where a corner of the grid of cells lies, measured from the content's origin.
	#[unit(" px")]
	offset: Item<DVec2>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::Pixelate {
			cell_size: *cell_size.element(),
			offset: *offset.element(),
		}),
	);
	content
}

/// Prints each color channel of the input graphics as dots of ink on a white ground, each channel on its own turned screen of dots, larger where the channel is darker.
#[node_macro::node(category("Raster", "Filter", 5, 2), keywords("CMYK Dither", "Comic Book Dither"), icon("NodeColorHalftone"))]
#[allow(clippy::too_many_arguments)]
fn color_halftone<T>(
	_: impl Ctx,
	/// The content to print.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// The radius of a dot where its channel is black, which fills its cell. Each channel's dots lie this times √2 apart.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(4..127)]
	#[default(8.)]
	radius: Item<f64>,
	/// How far clockwise the red channel's screen of dots turns.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(108.)]
	red_angle: Item<f64>,
	/// How far clockwise the green channel's screen of dots turns.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(162.)]
	green_angle: Item<f64>,
	/// How far clockwise the blue channel's screen of dots turns.
	#[unit("°")]
	#[range]
	#[soft(-180..180)]
	#[default(90.)]
	blue_angle: Item<f64>,
	/// The point each channel's screen of dots turns about, measured from the content's origin.
	#[unit(" px")]
	offset: Item<DVec2>,
	/// How far each channel's screen of dots slides along both of its axes, as a share of the spacing between dots. At 0%, each screen has a dot at the Offset.
	#[unit("%")]
	#[range]
	#[soft(0..100)]
	phase: Item<f64>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::ColorHalftone {
			radius: *radius.element(),
			red_angle: *red_angle.element(),
			green_angle: *green_angle.element(),
			blue_angle: *blue_angle.element(),
			offset: *offset.element(),
			phase: *phase.element(),
		}),
	);
	content
}
