//! Renders scenes that stress Vello GPU on the machine's GPU, skipping when none is available.

use crate::WgpuExecutor;
use glam::{DAffine2, UVec2};
use rendering::vello_scene_builder::VelloSceneBuilder;
use vello_gpu::kurbo::{Affine, BezPath, Line, ParamCurve, PathSeg, Point, Rect, Stroke, Vec2};
use vello_gpu::peniko::{self, Color, Fill};

/// The executor every test shares, or `None` without a GPU.
fn executor() -> Option<&'static WgpuExecutor> {
	static EXECUTOR: std::sync::OnceLock<Option<WgpuExecutor>> = std::sync::OnceLock::new();
	EXECUTOR.get_or_init(|| futures::executor::block_on(WgpuExecutor::new())).as_ref()
}

/// Held while a test uses the shared GPU, since another test's work can delay a render's readback.
fn take_turn() -> std::sync::MutexGuard<'static, ()> {
	static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
	TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Renders the scene `draw` draws into straight-alpha RGBA8 pixels, or `None` without a GPU.
fn render(size: UVec2, draw: impl FnMut(&mut VelloSceneBuilder)) -> Option<Vec<[u8; 4]>> {
	render_timed(size, draw).map(|(pixels, _)| pixels)
}

/// Renders the scene `draw` draws into straight-alpha RGBA8 pixels, with how long the render and its readback took, or `None` without a GPU.
fn render_timed(size: UVec2, draw: impl FnMut(&mut VelloSceneBuilder)) -> Option<(Vec<[u8; 4]>, std::time::Duration)> {
	render_in_view(size, DAffine2::IDENTITY, draw)
}

/// Renders the scene `draw` draws, placed by `view`, into straight-alpha RGBA8 pixels, with how long the render and its readback took, or `None` without a GPU.
fn render_in_view(size: UVec2, view: DAffine2, mut draw: impl FnMut(&mut VelloSceneBuilder)) -> Option<(Vec<[u8; 4]>, std::time::Duration)> {
	let executor = executor()?;
	let _turn = take_turn();
	let start = std::time::Instant::now();

	let texture = match executor.render_vello(size, view, &mut draw) {
		Ok(texture) => texture,
		Err(error) => panic!("Render failed: {error}"),
	};
	let pixels = executor.read_texture_pixels(&texture).expect("Failed to read back the render");

	Some((pixels.as_chunks::<4>().0.to_vec(), start.elapsed()))
}

/// A circle drawn with four cubic segments, as Graphite's vector shapes are, rather than kurbo's tolerance-dependent count.
fn circle(center: (f64, f64), radius: f64) -> BezPath {
	const HANDLE: f64 = 0.552_284_749_830_793_4;
	let (x, y) = center;
	let (r, h) = (radius, radius * HANDLE);

	let mut path = BezPath::new();
	path.move_to((x + r, y));
	path.curve_to((x + r, y + h), (x + h, y + r), (x, y + r));
	path.curve_to((x - h, y + r), (x - r, y + h), (x - r, y));
	path.curve_to((x - r, y - h), (x - h, y - r), (x, y - r));
	path.curve_to((x + h, y - r), (x + r, y - h), (x + r, y));
	path.close_path();
	path
}

fn pixel(pixels: &[[u8; 4]], size: UVec2, x: u32, y: u32) -> [u8; 4] {
	pixels[(y * size.x + x) as usize]
}

const RED: Color = Color::from_rgb8(255, 0, 0);
const BLUE: Color = Color::from_rgb8(0, 0, 255);

#[test]
fn dense_strokes_render() {
	let size = UVec2::new(2048, 2048);
	let draw = |scene: &mut VelloSceneBuilder| {
		for i in 0..40_000 {
			let y = (i as f64 * 0.0511) % 2048.;
			scene.stroke(&Stroke::new(1.), Affine::IDENTITY, RED, None, &Line::new((0., y), (2048., y + 3.)));
		}
	};

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 1024, 1024)[3], 255);
}

#[test]
fn huge_circle_edge_lands_on_the_right_pixel() {
	let size = UVec2::new(256, 256);
	let draw = |scene: &mut VelloSceneBuilder| {
		for radius in [1e6, 1e9, 1e12] {
			scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &circle((128. - radius, 128.), radius));
		}
	};

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 120, 128)[3], 255, "inside");
	assert_eq!(pixel(&pixels, size, 136, 128)[3], 0, "outside");
}

#[test]
fn huge_curves_through_the_viewport_render_quickly() {
	let size = UVec2::new(256, 256);
	for radius in [1e13, 1e14, 1e15] {
		let draw = |scene: &mut VelloSceneBuilder| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &circle((128. - radius, 128.), radius));
			scene.stroke(&Stroke::new(4.), Affine::IDENTITY, RED, None, &circle((200. + radius, 128.), radius));
		};

		let Some((pixels, duration)) = render_timed(size, draw) else { return };
		println!("Radius {radius}: {duration:?}");
		assert!(duration.as_secs_f64() < 2., "radius {radius} took {duration:?}");
		assert_eq!(pixel(&pixels, size, 120, 128)[3], 255, "inside at radius {radius}");
		assert_eq!(pixel(&pixels, size, 160, 128)[3], 0, "outside at radius {radius}");
		assert_eq!(pixel(&pixels, size, 200, 128)[3], 255, "stroke at radius {radius}");
	}
}

#[test]
fn astronomical_fills_render_quickly() {
	let size = UVec2::new(256, 256);
	for radius in [1e18, 1e30, 1e100, 1e300] {
		let draw = |scene: &mut VelloSceneBuilder| scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &circle((0., 0.), radius));

		let Some((pixels, duration)) = render_timed(size, draw) else { return };
		println!("Fill radius {radius}: {duration:?}");
		assert!(duration.as_secs_f64() < 2., "radius {radius} took {duration:?}");
		assert_eq!(pixel(&pixels, size, 128, 128)[3], 255, "inside at radius {radius}");
	}
}

#[test]
fn astronomical_strokes_render_quickly() {
	let size = UVec2::new(256, 256);
	for radius in [1e18, 1e30, 1e100, 1e300] {
		let draw = |scene: &mut VelloSceneBuilder| scene.stroke(&Stroke::new(1e3), Affine::IDENTITY, RED, None, &circle((0., 0.), radius));

		let Some((pixels, duration)) = render_timed(size, draw) else { return };
		println!("Stroke radius {radius}: {duration:?}");
		assert!(duration.as_secs_f64() < 2., "radius {radius} took {duration:?}");
		assert_eq!(pixel(&pixels, size, 128, 128)[3], 0, "far inside at radius {radius}");
	}
}

#[test]
fn enormous_line_renders() {
	let size = UVec2::new(256, 256);
	let draw = |scene: &mut VelloSceneBuilder| scene.stroke(&Stroke::new(4.), Affine::IDENTITY, RED, None, &Line::new((-1e30, 100.), (1e30, 100.)));

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 128, 100)[3], 255);
}

#[test]
fn infinite_line_renders() {
	let size = UVec2::new(256, 256);
	let mut path = BezPath::new();
	path.move_to((-5., f64::INFINITY));
	path.line_to((5., f64::NEG_INFINITY));
	let draw = |scene: &mut VelloSceneBuilder| scene.stroke(&Stroke::new(4.), Affine::translate((128., 0.)), RED, None, &path);

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 128, 128)[3], 255);
}

/// A view at `zoom` and `tilt` that places the document point `target` at the pixel `pixel`.
fn deep_view(zoom: f64, tilt: f64, target: Point, pixel: Point) -> Affine {
	Affine::translate(pixel.to_vec2()) * Affine::rotate(tilt) * Affine::scale(zoom) * Affine::translate(-target.to_vec2())
}

#[test]
fn deep_zoomed_edges_land_on_the_right_pixel() {
	let size = UVec2::new(256, 256);
	let middle = Point::new(128., 128.);
	let (center, radius) = ((1234.5678, -987.6543), 100.);
	let path = circle(center, radius);

	// The middle of a segment, where a stroke's fitted outline strays furthest, and outward from the circle by the segment's symmetry
	let Some(PathSeg::Cubic(segment)) = path.get_seg(2) else {
		panic!("The circle's second segment is a cubic")
	};
	let on_curve = segment.eval(0.5);
	let outward = (on_curve - Point::from(center)).normalize();

	for zoom in [1e4, 1e7, 1e10] {
		for tilt in [0., 0.3, std::f64::consts::FRAC_PI_2, 2.4] {
			// The edge belongs at the middle pixel, with the shape covering what's inward of it
			for (label, target, stroke) in [("fill", on_curve, None), ("stroke", on_curve + outward, Some(Stroke::new(2.)))] {
				let view = deep_view(zoom, tilt, target, middle);
				let Some(pixels) = render(size, |scene| match &stroke {
					Some(stroke) => scene.stroke(stroke, view, RED, None, &path),
					None => scene.fill(Fill::NonZero, view, RED, None, &path),
				}) else {
					return;
				};

				// Walking inward from outside to the first mostly covered pixel
				let screen_outward = (view * (target + outward / zoom)) - middle;
				let covered_at = (-40..=40_i32).rev().find(|&distance| {
					let point = middle + screen_outward * distance as f64;
					pixel(&pixels, size, point.x as u32, point.y as u32)[3] >= 128
				});
				assert!(
					covered_at.is_some_and(|distance| distance.abs() <= 2),
					"the {label} edge at zoom {zoom} and tilt {tilt} lands {covered_at:?} pixels outward"
				);
			}
		}
	}
}

#[test]
fn deep_zoomed_images_blend_their_texels_precisely() {
	let size = UVec2::new(256, 256);

	// A red texel beside a blue one, sampled as Graphite draws images, viewed a quarter texel past the edge between them
	let image = peniko::ImageBrush::new(peniko::ImageData {
		data: [255, 0, 0, 255, 0, 0, 255, 255].to_vec().into(),
		format: peniko::ImageFormat::Rgba8,
		alpha_type: peniko::ImageAlphaType::Alpha,
		width: 2,
		height: 1,
	})
	.with_extend(peniko::Extend::Pad);
	let origin = Point::new(1234.5678, -987.6543);
	let target = origin + Vec2::new(1.25, 0.5);

	for zoom in [1e6, 1e8, 1e10] {
		let view = deep_view(zoom, 0., target, Point::new(128., 128.)) * Affine::translate(origin.to_vec2());
		let Some(pixels) = render(size, |scene| scene.draw_image(&image, view)) else { return };

		for x in [0, 128, 255] {
			let red = pixel(&pixels, size, x, 128)[0];
			assert!(red.abs_diff(64) <= 2, "the image at zoom {zoom} blends to red {red} rather than 64 at pixel {x}");
		}
	}
}

#[test]
fn nan_points_render_nothing_wrong() {
	let size = UVec2::new(256, 256);
	let mut path = BezPath::new();
	path.move_to((10., 10.));
	path.line_to((f64::NAN, 100.));
	path.line_to((100., 100.));
	path.close_path();
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &path);
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &Rect::new(200., 200., 250., 250.));
	};

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 225, 225)[3], 255);
}

#[test]
fn many_gradients_render() {
	let size = UVec2::new(1024, 1024);
	let draw = |scene: &mut VelloSceneBuilder| {
		for i in 0..250_000_u32 {
			let (x, y) = ((i % 500) as f64 * 2., (i / 500) as f64 * 2.);
			let gradient = peniko::Gradient::new_linear((x, y), (x + 2., y)).with_stops([Color::from_rgb8((i % 256) as u8, 0, 0), Color::from_rgb8(0, (i / 256 % 256) as u8, 255)]);
			scene.fill(Fill::NonZero, Affine::IDENTITY, &gradient, None, &Rect::new(x, y, x + 2., y + 2.));
		}
	};

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 500, 500)[3], 255);
}

#[test]
fn deep_layer_nesting_renders() {
	let size = UVec2::new(256, 256);
	let draw = |scene: &mut VelloSceneBuilder| {
		for _ in 0..2000 {
			scene.push_layer(Fill::NonZero, peniko::Mix::Multiply, 1., Affine::IDENTITY, &Rect::new(0., 0., 256., 256.));
		}
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &Rect::new(0., 0., 256., 256.));
		for _ in 0..2000 {
			scene.pop_layer();
		}
	};

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 128, 128)[3], 255);
}

#[test]
fn render_larger_than_the_texture_limit_is_refused() {
	let Some(executor) = executor() else { return };
	let limit = executor.context().device.limits().max_texture_dimension_2d;
	let size = UVec2::new(limit + 100, 16);
	let texture = executor.render_vello(size, DAffine2::IDENTITY, &mut |scene| {
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &Rect::new(0., 0., 1e6, 1e6))
	});
	assert!(texture.is_err());
}

#[test]
fn layer_four_times_the_layer_limit_renders_across_nested_splits() {
	let Some(executor) = executor() else { return };
	let quarter = crate::MAX_LAYER_RENDER_SIZE;
	if executor.context().device.limits().max_texture_dimension_2d < 4 * quarter {
		return;
	}

	// The layer spans the whole render, so it only fits once the render is halved twice
	let size = UVec2::new(4 * quarter, 8);
	let boundary = quarter * 3 / 2;
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.push_layer(Fill::NonZero, peniko::Mix::Normal, 0.5, Affine::IDENTITY, &Rect::new(0., 0., size.x as f64, 8.));
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &Rect::new(0., 0., boundary as f64, 8.));
		scene.fill(Fill::NonZero, Affine::IDENTITY, BLUE, None, &Rect::new(boundary as f64, 0., size.x as f64, 8.));
		scene.pop_layer();
	};

	// Each side of the seams between quarters, and of the color boundary, which must land where it was drawn
	let Some(pixels) = render(size, draw) else { return };
	for x in [quarter - 1, quarter, boundary - 1, boundary, 2 * quarter - 1, 2 * quarter, 3 * quarter - 1, 3 * quarter] {
		let [r, g, b, a] = pixel(&pixels, size, x, 4);
		let expected = if x < boundary { [255, 0, 0] } else { [0, 0, 255] };
		assert_eq!([r, g, b], expected, "color at x = {x}");
		assert!(a.abs_diff(128) <= 1, "alpha {a} at x = {x}");
	}
}

#[test]
fn huge_image_renders() {
	let size = UVec2::new(256, 256);
	let (width, height) = (70_000_u32, 4_u32);
	let data: Vec<u8> = (0..width * height).flat_map(|_| [255, 0, 0, 255]).collect();
	let image = peniko::ImageBrush::new(peniko::ImageData {
		data: data.into(),
		format: peniko::ImageFormat::Rgba8,
		alpha_type: peniko::ImageAlphaType::Alpha,
		width,
		height,
	});
	let draw = |scene: &mut VelloSceneBuilder| scene.draw_image(&image, Affine::scale_non_uniform(256. / width as f64, 64.));

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixel(&pixels, size, 128, 128)[3], 255);
}

#[test]
fn degenerate_strokes_render() {
	let size = UVec2::new(256, 256);
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.stroke(&Stroke::new(1e20), Affine::IDENTITY, RED, None, &Line::new((10., 10.), (20., 20.)));
		scene.stroke(&Stroke::new(f64::NAN), Affine::IDENTITY, RED, None, &Line::new((10., 10.), (20., 20.)));
		scene.stroke(&Stroke::new(5.), Affine::scale(0.), RED, None, &Line::new((10., 10.), (20., 20.)));
		scene.stroke(&Stroke::new(5.), Affine::scale(f64::INFINITY), RED, None, &Line::new((10., 10.), (20., 20.)));
		scene.stroke(&Stroke::new(5.), Affine::IDENTITY, RED, None, &Line::new((50., 50.), (50., 50.)));
	};

	let Some(_) = render(size, draw) else { return };
}

#[test]
fn dial_gradients_match_their_cpu_evaluation() {
	use rendering::dial_gradient::PencilParameters;

	let size = UVec2::new(200, 200);
	// Gradient space spans 4 units across the render, with the gradient line from (60, 100) to (110, 100)
	let gradient_to_pixels = Affine::new([50., 0., 0., 50., 60., 100.]);

	for dials in [(1., 0.6), (0.6, 0.6), (-0.5, 0.2952), (1., 1.), (0.5, 0.25), (0.3, -0.3)] {
		let parameters = PencilParameters::new(dials.0, dials.1);
		let ramp = peniko::Gradient::new_linear((0., 0.), (1., 0.)).with_stops([Color::from_rgb8(0, 0, 0), Color::from_rgb8(255, 255, 255)]);
		let gradient = vello_gpu::PencilGradient {
			ramp,
			geometry: parameters.to_vello(),
		};

		let draw = |scene: &mut VelloSceneBuilder| scene.fill_viewport(gradient.clone(), Some(gradient_to_pixels));

		let Some(pixels) = render(size, draw) else { return };

		let mut worst = 0_i32;
		for y in (5..195).step_by(10) {
			for x in (5..195).step_by(10) {
				let point = gradient_to_pixels.inverse() * vello_gpu::kurbo::Point::new(x as f64 + 0.5, y as f64 + 0.5);
				let t = parameters.t(glam::DVec2::new(point.x, point.y)).clamp(0., 1.);
				let expected = (t * 255.).round() as i32;
				let actual = pixel(&pixels, size, x, y)[0] as i32;
				worst = worst.max((expected - actual).abs());
			}
		}
		assert!(worst <= 3, "dials {dials:?} differ from the CPU evaluation by up to {worst} levels");
	}
}

/// Renders an opaque white square from (`min`, `min`) to (`max`, `max`) through `effects` with `fill`.
fn render_square_with_effects(effects: Vec<graphic_types::EffectOperation>, fill: f32, min: f64, max: f64, size: UVec2) -> Option<Vec<[u8; 4]>> {
	render_square_with_effects_in_view(effects, fill, min, max, size, DAffine2::IDENTITY)
}

/// Renders the white square like [`render_square_with_effects`], placed by `view`.
fn render_square_with_effects_in_view(effects: Vec<graphic_types::EffectOperation>, fill: f32, min: f64, max: f64, size: UVec2, view: DAffine2) -> Option<Vec<[u8; 4]>> {
	use rendering::{Render, RenderParams};

	let square = Rect::new(min, min, max, max);
	// Its frame, which the effects relative to its extent take
	let frame = DAffine2::from_translation(glam::DVec2::splat(min)) * DAffine2::from_scale(glam::DVec2::splat(max - min));

	// The effects' drawn paints, drawn as the renderer does for content placed in the scene's space
	let paints: Vec<graphic_types::Graphic> = (effects.iter()).flat_map(|operation| operation.drawn_paints()).cloned().collect();
	let mut draw_paint = |index: usize, scene: &mut VelloSceneBuilder| {
		if let Some(paint) = paints.get(index) {
			paint.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default().for_pattern());
		}
	};

	let effects = graphic_types::Effects::from_operations(effects);
	render_in_view(size, view, |scene| {
		scene.draw_effects(&effects, fill, Some(square), DAffine2::IDENTITY, Some(frame), false, &mut draw_paint, &mut |scene| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &square)
		});
	})
	.map(|(pixels, _)| pixels)
}

/// The light angle and distance casting a shadow or satin by `offset`.
fn angle_and_distance(offset: glam::DVec2) -> (f64, f64) {
	(offset.y.atan2(-offset.x).to_degrees(), offset.length())
}

/// A drop shadow cast by `offset`, of `size` with its `spread` percentage hardened.
fn drop_shadow(color: core_types::Color, offset: glam::DVec2, size: f64, spread: f64) -> graphic_types::EffectOperation {
	let (angle, distance) = angle_and_distance(offset);
	graphic_types::EffectOperation::DropShadow {
		color,
		blend_mode: core_types::blending::BlendMode::Normal,
		angle,
		distance,
		spread,
		size,
		contour: Default::default(),
		knockout: true,
	}
}

/// An inner shadow cast by `offset`, of `size` with its `choke` percentage hardened.
fn inner_shadow(color: core_types::Color, offset: glam::DVec2, size: f64, choke: f64) -> graphic_types::EffectOperation {
	let (angle, distance) = angle_and_distance(offset);
	graphic_types::EffectOperation::InnerShadow {
		color,
		blend_mode: core_types::blending::BlendMode::Normal,
		angle,
		distance,
		choke,
		size,
		contour: Default::default(),
	}
}

/// A satin whose casts move by `offset` each way, of `size`.
fn satin(color: core_types::Color, offset: glam::DVec2, size: f64, invert: bool) -> graphic_types::EffectOperation {
	let (angle, distance) = angle_and_distance(offset);
	graphic_types::EffectOperation::Satin {
		color,
		blend_mode: core_types::blending::BlendMode::Normal,
		angle,
		distance,
		size,
		invert,
		contour: Default::default(),
	}
}

/// A softer outer glow of `color`, of `size` with its `spread` percentage hardened, at its full range so it falls off as its strength does.
fn outer_glow(color: core_types::Color, spread: f64, size: f64) -> graphic_types::EffectOperation {
	graphic_types::EffectOperation::OuterGlow {
		color: graphic_types::Graphic::from(color),
		blend_mode: core_types::blending::BlendMode::Normal,
		technique: Default::default(),
		spread,
		size,
		range: 100.,
		contour: Default::default(),
		noise: 0.,
		jitter: 0.,
		seed: 0,
	}
}

/// A softer inner glow of `color` from its `source`, of `size` with its `choke` percentage hardened, at its full range so it falls off as its strength does.
fn inner_glow(color: core_types::Color, source: graphic_types::GlowSource, choke: f64, size: f64) -> graphic_types::EffectOperation {
	graphic_types::EffectOperation::InnerGlow {
		color: graphic_types::Graphic::from(color),
		blend_mode: core_types::blending::BlendMode::Normal,
		technique: Default::default(),
		source,
		choke,
		size,
		range: 100.,
		contour: Default::default(),
		noise: 0.,
		jitter: 0.,
		seed: 0,
	}
}

/// The standard normal cumulative distribution, from the Abramowitz and Stegun approximation of the error function, accurate to 1e-7.
fn normal_cdf(x: f64) -> f64 {
	let z = x.abs() / std::f64::consts::SQRT_2;
	let t = 1. / (1. + 0.327_591_1 * z);
	let polynomial = t * (0.254_829_592 + t * (-0.284_496_736 + t * (1.421_413_741 + t * (-1.453_152_027 + t * 1.061_405_429))));
	let erf = 1. - polynomial * (-z * z).exp();

	if x >= 0. { 0.5 * (1. + erf) } else { 0.5 * (1. - erf) }
}

#[test]
fn gaussian_blur_follows_the_normal_distribution() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(512, 256);
	// Small kernels run directly, and larger ones on halved textures
	for sigma in [2., 6., 20.] {
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: sigma,
			box_blur: false,
			gamma: false,
		};
		// A square much larger than the blur, so across its left edge at x = 100, on a row far from its other edges, the coverage is the one-dimensional profile
		let Some(pixels) = render_square_with_effects(vec![blur], 1., 100., 400., size) else { return };

		let mut worst = 0_f64;
		for x in 40..160 {
			let expected = normal_cdf((x as f64 + 0.5 - 100.) / sigma);
			let actual = pixel(&pixels, size, x, 200)[3] as f64 / 255.;
			worst = worst.max((expected - actual).abs());
		}
		assert!(worst < 0.03, "σ {sigma} strays from the normal distribution by {worst}");
	}
}

#[test]
fn shadows_and_glows_fall_where_they_should() {
	use core_types::Color as GraphicColor;
	use glam::DVec2;

	let size = UVec2::new(128, 128);
	let black = GraphicColor::BLACK;

	// A hard drop shadow offset down and right shows past the square's bottom right corner, beneath it
	let shadow = drop_shadow(black, DVec2::new(10., 10.), 0., 0.);
	let Some(pixels) = render_square_with_effects(vec![shadow.clone()], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 50, 50), [255, 255, 255, 255], "the content covers its shadow");
	assert_eq!(pixel(&pixels, size, 85, 85), [0, 0, 0, 255], "the shadow shows past the content");
	assert_eq!(pixel(&pixels, size, 25, 25)[3], 0, "no shadow before the offset");

	// With no fill, the content vanishes and its shadow stays knocked out where the content would be
	let Some(pixels) = render_square_with_effects(vec![shadow], 0., 30., 80., size) else { return };
	assert_eq!(pixel(&pixels, size, 50, 50)[3], 0, "the shadow is knocked out by the faded content");
	assert_eq!(pixel(&pixels, size, 85, 85), [0, 0, 0, 255], "the shadow stays at full strength");

	// An inner shadow darkens the content's top left edges from inside and stays within it
	let inner_shadow = inner_shadow(black, DVec2::new(6., 6.), 0., 0.);
	let Some(pixels) = render_square_with_effects(vec![inner_shadow], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 32, 50), [0, 0, 0, 255], "inside the left edge");
	assert_eq!(pixel(&pixels, size, 50, 50), [255, 255, 255, 255], "deep inside");
	assert_eq!(pixel(&pixels, size, 78, 50), [255, 255, 255, 255], "inside the right edge, away from the offset");
	assert_eq!(pixel(&pixels, size, 25, 50)[3], 0, "outside");

	// A glow grown by its spread surrounds the content evenly
	let glow = outer_glow(GraphicColor::from_rgbaf32_unchecked(1., 0., 0., 1.), 100., 5.);
	let Some(pixels) = render_square_with_effects(vec![glow], 1., 30., 80., size) else { return };
	for (x, y) in [(27, 55), (82, 55), (55, 27), (55, 82)] {
		assert_eq!(pixel(&pixels, size, x, y), [255, 0, 0, 255], "glow at ({x}, {y})");
	}
	for (x, y) in [(23, 55), (87, 55)] {
		assert_eq!(pixel(&pixels, size, x, y)[3], 0, "past the glow at ({x}, {y})");
	}
}

#[test]
fn zooming_far_in_keeps_the_content_sharp_under_every_layer_style() {
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use glam::DVec2;
	use graphic_types::vector_types::vector::style::StrokeAlign;
	use graphic_types::{BevelDirection, BevelStyle, EffectOperation, GlowSource};

	let size = UVec2::new(1024, 1024);
	let black = GraphicColor::BLACK;
	let outline = |weight| EffectOperation::Outline {
		paint: GraphicColor::RED.into(),
		blend_mode: BlendMode::Normal,
		weight,
		align: StrokeAlign::Outside,
		contour_gradient: false,
	};
	let bevel = EffectOperation::BevelAndEmboss {
		style: BevelStyle::Emboss,
		technique: Default::default(),
		depth: 100.,
		direction: BevelDirection::Up,
		size: 5.,
		soften: 0.,
		angle: 120.,
		altitude: 30.,
		highlight_color: GraphicColor::RED,
		highlight_blend_mode: BlendMode::Normal,
		shadow_color: GraphicColor::BLUE,
		shadow_blend_mode: BlendMode::Normal,
		texture: Default::default(),
		texture_depth: 100.,
		slope_range: 100.,
		gloss_antialiased: false,
		slope_antialiased: false,
		gloss_contour: Default::default(),
		slope_contour: Default::default(),
	};
	let styles = [
		("an outer glow", vec![outer_glow(GraphicColor::RED, 0., 5.)]),
		("a drop shadow", vec![drop_shadow(black, DVec2::new(-3., 0.), 5., 0.)]),
		("an inner shadow", vec![inner_shadow(black, DVec2::new(3., 0.), 5., 0.)]),
		("an inner glow", vec![inner_glow(black, GlowSource::Edge, 0., 5.)]),
		("a satin", vec![satin(black, DVec2::new(3., 0.), 5., false)]),
		("an outline", vec![outline(5.)]),
		("a bevel", vec![bevel]),
		// The glow reaches past the margin rendered at full resolution around the view, unlike the narrow outline after it at the least zoom
		("a wide glow and a narrow outline", vec![outer_glow(GraphicColor::BLUE, 0., 100.), outline(0.5)]),
	];

	// Zoomed in so far that the effects reach past the most pixels rendered at full resolution, the square's left edge crosses the pixel in the view's middle,
	// where only that pixel lies between what's on either side of it, while the effects change evenly across the pixels beside it
	for zoom in [64., 512., 4096.] {
		let view = DAffine2::from_translation(DVec2::new(512.5, 512. - 50. * zoom)) * DAffine2::from_scale(DVec2::splat(zoom));
		for (name, effects) in &styles {
			let Some(pixels) = render_square_with_effects_in_view(effects.clone(), 1., 0., 100., size, view) else {
				return;
			};
			let row: Vec<[u8; 4]> = (500..525).map(|x| pixel(&pixels, size, x, 512)).collect();
			let step = |x: u32| (0..4).map(|channel| row[(x - 500) as usize][channel].abs_diff(row[(x + 1 - 500) as usize][channel])).max().unwrap();

			assert!(step(511).max(step(512)) > 60, "{name} at zoom {zoom} hides the edge: {row:?}");
			for x in (500..524).filter(|x| !(511..=512).contains(x)) {
				assert!(step(x) <= 8, "{name} at zoom {zoom} blurs the edge across pixel {x}: {row:?}");
			}
		}
	}
}

#[test]
fn soft_shadows_and_glows_fall_off_alike_however_far_zoomed_in() {
	use core_types::Color as GraphicColor;
	use glam::DVec2;
	use graphic_types::GlowSource;

	let size = UVec2::new(256, 256);
	let black = GraphicColor::BLACK;
	// Each sampled at distances from the square's left edge, outside it or (at positive places) inside it
	let cases = [
		("a soft glow", outer_glow(GraphicColor::RED, 0., 5.), [-0.5, -1., -2., -3., -4.]),
		("a soft drop shadow", drop_shadow(black, DVec2::new(-2., 0.), 5., 0.), [-0.5, -1.5, -3., -4.5, -6.]),
		("a soft inner glow", inner_glow(black, GlowSource::Edge, 0., 5.), [0.5, 1., 2., 3., 4.]),
	];

	// At a zoom low enough for its own pixels to hold it all, and at one so deep its fields are cast over pixels as coarse as its softening allows
	let sample = |effect: &graphic_types::EffectOperation, zoom: f64, place: f64| {
		let view = DAffine2::from_translation(DVec2::new(128.5 - place * zoom, 128. - 50. * zoom)) * DAffine2::from_scale(DVec2::splat(zoom));
		let start = std::time::Instant::now();
		let pixels = render_square_with_effects_in_view(vec![effect.clone()], 1., 0., 100., size, view)?;
		Some((pixel(&pixels, size, 128, 128), start.elapsed()))
	};
	for (name, effect, places) in &cases {
		for place in places {
			let Some((near, near_time)) = sample(effect, 16., *place) else { return };
			let Some((far, far_time)) = sample(effect, 4096., *place) else { return };
			println!("{name} at {place}: {near:?} in {near_time:?} and {far:?} in {far_time:?}");
			let differs = (0..4).map(|channel| near[channel].abs_diff(far[channel])).max().unwrap();
			assert!(differs <= 6, "{name} at {place} falls off to {near:?} near but {far:?} zoomed far in");
		}
	}
}

#[test]
fn zooming_far_in_keeps_the_hard_edges_of_what_effects_cast_sharp() {
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use glam::DVec2;
	use graphic_types::vector_types::vector::style::StrokeAlign;
	use graphic_types::{EffectOperation, GlowSource};

	let size = UVec2::new(1024, 1024);
	let black = GraphicColor::BLACK;
	let outline = EffectOperation::Outline {
		paint: GraphicColor::RED.into(),
		blend_mode: BlendMode::Normal,
		weight: 5.,
		align: StrokeAlign::Outside,
		contour_gradient: false,
	};
	// Each with an edge 5 units from the square's left edge, outside it or (at a positive place) inside it
	let cases = [
		("a glow hardened by its spread", outer_glow(GraphicColor::RED, 100., 5.), -5.),
		("a hard drop shadow cast far", drop_shadow(black, DVec2::new(-5., 0.), 0., 0.), -5.),
		("an outline", outline, -5.),
		("an inner glow hardened by its choke", inner_glow(black, GlowSource::Edge, 100., 5.), 5.),
	];

	// Zoomed in so far that the effects reach past the most pixels rendered at full resolution, with the effect's edge crossing the view's middle,
	// where it lies between even stretches either side over no more than two pixels, close to where it should
	for zoom in [512., 4096.] {
		for (name, effect, place) in &cases {
			let view = DAffine2::from_translation(DVec2::new(512.5 - place * zoom, 512. - 50. * zoom)) * DAffine2::from_scale(DVec2::splat(zoom));
			let Some(pixels) = render_square_with_effects_in_view(vec![effect.clone()], 1., 0., 100., size, view) else {
				return;
			};
			let row: Vec<[u8; 4]> = (480..545).map(|x| pixel(&pixels, size, x, 512)).collect();
			let differs = |a: [u8; 4], b: [u8; 4]| (0..4).map(|channel| a[channel].abs_diff(b[channel])).max().unwrap();
			let (first, last) = (row[0], row[row.len() - 1]);
			assert!(differs(first, last) > 200, "{name} at zoom {zoom} shows no edge: {row:?}");

			let between = row.iter().filter(|&&color| differs(color, first) > 12 && differs(color, last) > 12).count();
			assert!(between <= 2, "{name} at zoom {zoom} spreads its edge over {between} pixels: {row:?}");
			let edge = 480 + row.iter().position(|&color| differs(color, last) < differs(color, first)).unwrap();
			assert!(edge.abs_diff(512) <= 16, "{name} at zoom {zoom} places its edge at pixel {edge}: {row:?}");
		}
	}
}

#[test]
fn precise_and_gradient_glows_fall_off_as_they_should() {
	use core_types::Color as GraphicColor;
	use graphic_types::vector_types::gradient::{Gradient, GradientStop};
	use graphic_types::{EffectOperation, GlowTechnique};

	let size = UVec2::new(128, 128);
	let glow = |color: graphic_types::Graphic, technique, range| EffectOperation::OuterGlow {
		color,
		blend_mode: core_types::blending::BlendMode::Normal,
		technique,
		spread: 0.,
		size: 10.,
		range,
		contour: Default::default(),
		noise: 0.,
		jitter: 0.,
		seed: 0,
	};

	// A precise glow falls evenly with the distance from the edge, through about half strength just outside it, to nothing a unit past its size
	let Some(pixels) = render_square_with_effects(vec![glow(GraphicColor::BLACK.into(), GlowTechnique::Precise, 100.)], 1., 30., 80., size) else {
		return;
	};
	let alphas: Vec<u8> = (17..30).rev().map(|x| pixel(&pixels, size, x, 55)[3]).collect();
	assert!((100..=130).contains(&alphas[0]), "about half strength just outside the edge: {alphas:?}");
	assert!(alphas.windows(2).all(|pair| pair[0] >= pair[1]), "falling away from the edge: {alphas:?}");
	assert!(alphas[5] > 40 && alphas[5] < alphas[0], "still glowing halfway: {alphas:?}");
	assert_eq!(alphas[12], 0, "nothing past the size: {alphas:?}");

	// A gradient glow, denser by its range, runs from its start at the edge, where it's strongest, toward its end farther out
	let stops = [(0., GraphicColor::RED), (1., GraphicColor::BLUE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
	let Some(pixels) = render_square_with_effects(vec![glow(Gradient::new(stops).into(), GlowTechnique::Precise, 50.)], 1., 30., 80., size) else {
		return;
	};
	let [red, _, blue, alpha] = pixel(&pixels, size, 29, 55);
	assert!(red > blue && alpha > 200, "the start by the edge: {:?}", pixel(&pixels, size, 29, 55));
	let [red, _, blue, alpha] = pixel(&pixels, size, 23, 55);
	assert!(blue > red && alpha > 0, "toward the end farther out: {:?}", pixel(&pixels, size, 23, 55));
	assert_eq!(pixel(&pixels, size, 17, 55)[3], 0, "faded out where the strength is faint");

	// A glow painted with anything other than a color or gradient paints nothing
	let vector = graphic_types::Graphic::Vector(Box::new(core_types::list::Item::new_from_element(graphic_types::Vector::default())));
	let Some(pixels) = render_square_with_effects(vec![glow(vector, GlowTechnique::Softer, 100.)], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 28, 55)[3], 0, "no glow");
}

#[test]
fn inner_glows_satins_outlines_and_bevels_fall_where_they_should() {
	use core_types::Color as GraphicColor;
	use glam::DVec2;
	use graphic_types::vector_types::gradient::{Gradient, GradientStop};
	use graphic_types::vector_types::vector::style::StrokeAlign;
	use graphic_types::{BevelDirection, BevelStyle, EffectOperation, GlowSource};

	let size = UVec2::new(128, 128);
	let black = GraphicColor::BLACK;
	let render_square = |effect| render_square_with_effects(vec![effect], 1., 30., 80., size);
	let (white, clear) = ([255, 255, 255, 255], 0);

	// A hard inner glow from the edges covers a band inside them, and one from the center covers the rest
	let inner_glow = |source| inner_glow(black, source, 100., 3.);
	let Some(pixels) = render_square(inner_glow(GlowSource::Edge)) else { return };
	assert_eq!(pixel(&pixels, size, 31, 55), [0, 0, 0, 255], "the edge glows");
	assert_eq!(pixel(&pixels, size, 55, 55), white, "the center doesn't");
	assert_eq!(pixel(&pixels, size, 25, 55)[3], clear, "nothing outside");
	let Some(pixels) = render_square(inner_glow(GlowSource::Center)) else { return };
	assert_eq!(pixel(&pixels, size, 31, 55), white, "the edge doesn't glow");
	assert_eq!(pixel(&pixels, size, 55, 55), [0, 0, 0, 255], "the center does");

	// Satin shades where the two casts of the silhouette disagree, which for a horizontal offset is a band along each side
	let satin = satin(black, DVec2::new(10., 0.), 0., false);
	let Some(pixels) = render_square(satin) else { return };
	assert_eq!(pixel(&pixels, size, 35, 55), [0, 0, 0, 255], "the left band");
	assert_eq!(pixel(&pixels, size, 55, 55), white, "the middle, where both casts cover");
	assert_eq!(pixel(&pixels, size, 75, 55), [0, 0, 0, 255], "the right band");

	// An outline outside the edge rounds the corners it grows around, and one inside stays within the content
	let outline = |align| EffectOperation::Outline {
		paint: black.into(),
		blend_mode: core_types::blending::BlendMode::Normal,
		weight: 5.,
		align,
		contour_gradient: false,
	};
	let Some(pixels) = render_square(outline(StrokeAlign::Outside)) else { return };
	assert_eq!(pixel(&pixels, size, 26, 55), [0, 0, 0, 255], "within the weight of the edge");
	assert_eq!(pixel(&pixels, size, 23, 55)[3], clear, "past the weight");
	assert_eq!(pixel(&pixels, size, 27, 27), [0, 0, 0, 255], "near the corner");
	assert!(pixel(&pixels, size, 26, 26)[3] < 128, "beyond the rounded corner, where a square would reach");
	assert_eq!(pixel(&pixels, size, 55, 55), white, "the content shows");
	let Some(pixels) = render_square(outline(StrokeAlign::Inside)) else { return };
	assert_eq!(pixel(&pixels, size, 32, 55), [0, 0, 0, 255], "inside the edge");
	assert_eq!(pixel(&pixels, size, 40, 55), white, "past the weight inside");
	assert_eq!(pixel(&pixels, size, 28, 55)[3], clear, "nothing outside");

	// A contour gradient starts at the outline's outer edge and ends at its inner edge, around the corners too
	let stops = [(0., GraphicColor::RED), (1., GraphicColor::BLUE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
	let contour_gradient = EffectOperation::Outline {
		paint: Gradient::new(stops).into(),
		blend_mode: core_types::blending::BlendMode::Normal,
		weight: 10.,
		align: StrokeAlign::Center,
		contour_gradient: true,
	};
	let at_start = |[red, _, blue, alpha]: [u8; 4]| red as i32 > blue as i32 + 100 && alpha == 255;
	let at_end = |[red, _, blue, alpha]: [u8; 4]| blue as i32 > red as i32 + 100 && alpha == 255;
	let Some(pixels) = render_square(contour_gradient) else { return };
	for (x, y) in [(25, 55), (55, 84), (27, 27)] {
		assert!(at_start(pixel(&pixels, size, x, y)), "the start at the outer edge ({x}, {y}): {:?}", pixel(&pixels, size, x, y));
	}
	for (x, y) in [(34, 55), (55, 75), (33, 33)] {
		assert!(at_end(pixel(&pixels, size, x, y)), "the end at the inner edge ({x}, {y}): {:?}", pixel(&pixels, size, x, y));
	}
	assert_eq!(pixel(&pixels, size, 55, 55), white, "the content within the outline");

	// A gradient placed from 20 to 90 runs across the content and the outline's reach outside it
	let across_outline = DAffine2::from_translation(glam::DVec2::splat(20.)) * DAffine2::from_scale(glam::DVec2::splat(70.));
	let placed = EffectOperation::Outline {
		paint: core_types::list::Item::new_from_element(Gradient::new(stops))
			.with_attribute(core_types::ATTR_TRANSFORM, across_outline)
			.into(),
		blend_mode: core_types::blending::BlendMode::Normal,
		weight: 10.,
		align: StrokeAlign::Outside,
		contour_gradient: false,
	};
	let Some(pixels) = render_square(placed) else { return };
	assert!(at_start(pixel(&pixels, size, 21, 55)), "the start at the outline's left edge: {:?}", pixel(&pixels, size, 21, 55));
	assert!(at_end(pixel(&pixels, size, 88, 55)), "the end at its right edge: {:?}", pixel(&pixels, size, 88, 55));

	// Lit from the upper left, a raised bevel's top slope catches the highlight and its bottom slope falls into shadow, which swap when it sinks
	let bevel = |style, direction| EffectOperation::BevelAndEmboss {
		style,
		technique: Default::default(),
		depth: 100.,
		direction,
		size: 5.,
		soften: 0.,
		angle: 120.,
		altitude: 30.,
		highlight_color: GraphicColor::RED,
		highlight_blend_mode: core_types::blending::BlendMode::Normal,
		shadow_color: GraphicColor::BLUE,
		shadow_blend_mode: core_types::blending::BlendMode::Normal,
		texture: Default::default(),
		texture_depth: 100.,
		slope_range: 100.,
		gloss_antialiased: false,
		slope_antialiased: false,
		gloss_contour: Default::default(),
		slope_contour: Default::default(),
	};
	let reddish = |[red, green, blue, alpha]: [u8; 4]| red > 200 && green < 128 && blue < 128 && alpha > 128;
	let bluish = |[red, green, blue, alpha]: [u8; 4]| blue > 200 && red < 128 && green < 128 && alpha > 128;
	let Some(pixels) = render_square(bevel(BevelStyle::InnerBevel, BevelDirection::Up)) else { return };
	assert!(reddish(pixel(&pixels, size, 55, 32)), "the top slope is highlighted: {:?}", pixel(&pixels, size, 55, 32));
	assert!(bluish(pixel(&pixels, size, 55, 77)), "the bottom slope is shaded: {:?}", pixel(&pixels, size, 55, 77));
	assert_eq!(pixel(&pixels, size, 55, 55), white, "the flat top inside the slopes is unlit");
	assert_eq!(pixel(&pixels, size, 55, 20)[3], clear, "nothing outside");
	let Some(pixels) = render_square(bevel(BevelStyle::InnerBevel, BevelDirection::Down)) else {
		return;
	};
	assert!(bluish(pixel(&pixels, size, 55, 32)), "a sunken top slope is shaded: {:?}", pixel(&pixels, size, 55, 32));
	assert!(reddish(pixel(&pixels, size, 55, 77)), "a sunken bottom slope is highlighted: {:?}", pixel(&pixels, size, 55, 77));

	// An outer bevel's slopes lie outside the content, beneath it
	let Some(pixels) = render_square(bevel(BevelStyle::OuterBevel, BevelDirection::Up)) else { return };
	assert!(reddish(pixel(&pixels, size, 55, 27)), "the top slope outside is highlighted: {:?}", pixel(&pixels, size, 55, 27));
	assert!(bluish(pixel(&pixels, size, 55, 82)), "the bottom slope outside is shaded: {:?}", pixel(&pixels, size, 55, 82));
	assert_eq!(pixel(&pixels, size, 55, 40), white, "the content inside is unlit");

	// A light nearly overhead lights the flat top most, which it still shades none, so even the slope facing the light gets less and is faintly shaded
	let mut overhead = bevel(BevelStyle::InnerBevel, BevelDirection::Up);
	if let EffectOperation::BevelAndEmboss { altitude, .. } = &mut overhead {
		*altitude = 88.;
	}
	let Some(pixels) = render_square(overhead) else { return };
	assert_eq!(pixel(&pixels, size, 55, 55), white, "the flat top is unlit");
	let [red, green, blue, alpha] = pixel(&pixels, size, 55, 32);
	assert!(
		alpha == 255 && blue == 255 && red == green && red < 255,
		"the top slope is faintly shaded: {:?}",
		pixel(&pixels, size, 55, 32)
	);

	// A hard chisel's slopes are straight, lit evenly across their width, and level off past it
	let mut chisel = bevel(BevelStyle::InnerBevel, BevelDirection::Up);
	if let EffectOperation::BevelAndEmboss { technique, .. } = &mut chisel {
		*technique = graphic_types::BevelTechnique::ChiselHard;
	}
	let Some(pixels) = render_square(chisel) else { return };
	assert_eq!(pixel(&pixels, size, 55, 32), pixel(&pixels, size, 55, 33), "evenly lit along the top slope");
	let [red, green, blue, _] = pixel(&pixels, size, 55, 32);
	assert!(red == 255 && green == blue && blue < 200, "the top slope is highlighted: {:?}", pixel(&pixels, size, 55, 32));
	let [red, green, blue, _] = pixel(&pixels, size, 55, 77);
	assert!(blue == 255 && red == green && red < 200, "the bottom slope is shaded: {:?}", pixel(&pixels, size, 55, 77));
	assert_eq!(pixel(&pixels, size, 55, 40), white, "level past the slope");

	// An inverted gloss contour maps the light a flat top gets at an altitude of 60° to far less than its brightness, shading it 85%
	let mut glossy = bevel(BevelStyle::InnerBevel, BevelDirection::Up);
	if let EffectOperation::BevelAndEmboss { gloss_contour, altitude, .. } = &mut glossy {
		*gloss_contour = core_types::transfer_curve::TransferCurve::new(vec![glam::DVec2::Y, glam::DVec2::X]);
		*altitude = 60.;
	}
	let Some(pixels) = render_square(glossy.clone()) else { return };
	let [red, green, blue, _] = pixel(&pixels, size, 55, 55);
	assert!(red < 60 && green < 60 && blue > 200, "the flat top is shaded blue: {:?}", pixel(&pixels, size, 55, 55));

	// With no slopes at all, the gloss contour still shades the flat surface alike
	let mut flat = glossy;
	if let EffectOperation::BevelAndEmboss { size: bevel_size, .. } = &mut flat {
		*bevel_size = 0.;
	}
	let Some(flat_pixels) = render_square(flat) else { return };
	assert_eq!(pixel(&flat_pixels, size, 55, 55), pixel(&pixels, size, 55, 55), "the flat top is shaded the same without slopes");

	// A texture brightening from left to right sinks the flat top unevenly, tilting it toward the light
	let mut textured = bevel(BevelStyle::InnerBevel, BevelDirection::Up);
	if let EffectOperation::BevelAndEmboss { texture, texture_depth, .. } = &mut textured {
		let stops = [(0., GraphicColor::BLACK), (1., GraphicColor::WHITE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
		let across_content = DAffine2::from_translation(glam::DVec2::splat(30.)) * DAffine2::from_scale(glam::DVec2::splat(50.));
		*texture = core_types::list::Item::new_from_element(Gradient::new(stops))
			.with_attribute(core_types::ATTR_TRANSFORM, across_content)
			.into();
		*texture_depth = 1000.;
	}
	let Some(pixels) = render_square(textured) else { return };
	assert_ne!(pixel(&pixels, size, 55, 55), white, "the textured top is lit");
}

#[test]
fn paint_overlays_draw_paints_by_their_own_placement() {
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use core_types::list::Item;
	use graphic_types::raster_types::{Image, Raster};
	use graphic_types::vector_types::gradient::{Gradient, GradientStop};
	use graphic_types::{EffectOperation, Graphic};

	let size = UVec2::new(128, 128);
	let overlay = |paint: Graphic| EffectOperation::PaintOverlay {
		paint,
		blend_mode: BlendMode::Normal,
		opacity: 100.,
	};
	let reddish = |[red, green, blue, alpha]: [u8; 4]| red > 200 && green < 64 && blue < 64 && alpha == 255;
	let bluish = |[red, green, blue, alpha]: [u8; 4]| blue > 200 && red < 64 && green < 64 && alpha == 255;
	let across_square = DAffine2::from_translation(glam::DVec2::splat(30.)) * DAffine2::from_scale(glam::DVec2::splat(50.));

	// A gradient from red to blue placed across the square runs from its left edge to its right edge
	let stops = [(0., GraphicColor::RED), (1., GraphicColor::BLUE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
	let gradient = Item::new_from_element(Gradient::new(stops)).with_attribute(core_types::ATTR_TRANSFORM, across_square);
	let Some(pixels) = render_square_with_effects(vec![overlay(Graphic::from(gradient))], 1., 30., 80., size) else {
		return;
	};
	assert!(reddish(pixel(&pixels, size, 31, 55)), "the start at the left edge: {:?}", pixel(&pixels, size, 31, 55));
	assert!(bluish(pixel(&pixels, size, 78, 55)), "the end at the right edge: {:?}", pixel(&pixels, size, 78, 55));
	assert_eq!(pixel(&pixels, size, 25, 55)[3], 0, "nothing outside the content");

	// An image of a red pixel beside a blue one placed across the square covers it, each pixel half of it
	let image = Image {
		width: 2,
		height: 1,
		data: vec![GraphicColor::RED, GraphicColor::BLUE],
	};
	let image = Item::new_from_element(Raster::new_cpu(image)).with_attribute(core_types::ATTR_TRANSFORM, across_square);
	let Some(pixels) = render_square_with_effects(vec![overlay(Graphic::from(image))], 1., 30., 80., size) else {
		return;
	};
	assert!(reddish(pixel(&pixels, size, 35, 40)), "the left half: {:?}", pixel(&pixels, size, 35, 40));
	assert!(bluish(pixel(&pixels, size, 75, 70)), "the right half: {:?}", pixel(&pixels, size, 75, 70));
}

#[test]
fn later_shadows_stack_over_earlier_ones_beneath_the_content() {
	use core_types::Color as GraphicColor;
	use glam::DVec2;

	let size = UVec2::new(128, 128);
	let shadow = |color, offset: f64| drop_shadow(color, DVec2::splat(offset), 0., 0.);

	// Both shadows are cast from the content rather than from each other, and the later one is on top where they overlap
	let effects = vec![shadow(GraphicColor::BLACK, 10.), shadow(GraphicColor::from_rgbaf32_unchecked(0., 0., 1., 1.), 5.)];
	let Some(pixels) = render_square_with_effects(effects, 1., 30., 80., size) else { return };
	assert_eq!(pixel(&pixels, size, 82, 82), [0, 0, 255, 255], "the later shadow is on top");
	assert_eq!(pixel(&pixels, size, 88, 88), [0, 0, 0, 255], "the earlier shadow reaches further");
	assert_eq!(pixel(&pixels, size, 93, 93)[3], 0, "no shadow of a shadow");
}

#[test]
fn nested_effects_groups_render_inside_out() {
	use core_types::Color as GraphicColor;
	use glam::DVec2;
	use graphic_types::{EffectOperation, Effects};

	let size = UVec2::new(128, 128);
	let square = Rect::new(30., 30., 80., 80.);

	// A hard shadow around a group whose content is itself a blurred square
	let shadow = Effects::from_operations([drop_shadow(GraphicColor::BLACK, DVec2::new(20., 0.), 0., 0.)]);
	let blur = Effects::from_operations([EffectOperation::Blur {
		radius_mask: Default::default(),
		radius: 3.,
		box_blur: false,
		gamma: false,
	}]);
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.draw_effects(&shadow, 1., Some(square.inflate(12., 12.)), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
			scene.draw_effects(&blur, 1., Some(square), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
				scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &square)
			});
		});
	};

	let Some(pixels) = render(size, draw) else { return };
	let edge = pixel(&pixels, size, 30, 55);
	assert!((100..=155).contains(&edge[3]), "the blur softens the edge to half coverage, not {edge:?}");
	// Ten pixels past the content's blurred edge, where the shadow is cast from ten pixels inside it
	let shadow = pixel(&pixels, size, 90, 55);
	assert!(shadow[3] >= 250 && shadow[0] <= 5, "the shadow is cast by the blurred group, not {shadow:?}");
}

#[test]
fn minified_images_average_their_pixels() {
	use raster_types::{Image, Raster};

	// Stripes half black and half white in every eight columns, drawn at an eighth of their size, where sampling only the two
	// columns nearest each pixel's center would find black
	let stripes = Image {
		width: 64,
		height: 64,
		data: (0..64 * 64)
			.map(|index| if (2..6).contains(&(index % 8)) { core_types::Color::BLACK } else { core_types::Color::WHITE })
			.collect(),
	};
	let stripes = Raster::new_cpu(stripes);
	let draw = |scene: &mut VelloSceneBuilder| scene.draw_raster(stripes.clone(), peniko::ImageSampler::new(), Affine::scale(1. / 8.));

	let size = UVec2::new(8, 8);
	let Some(pixels) = render(size, draw) else { return };
	for (index, pixel) in pixels.iter().enumerate() {
		assert!(
			(115..=140).contains(&pixel[0]) && pixel[1] == pixel[0] && pixel[2] == pixel[0] && pixel[3] == 255,
			"pixel {index} is {pixel:?} rather than the gray of its average"
		);
	}
}

#[test]
fn minified_gpu_rasters_average_their_pixels() {
	use core_types::ops::Convert;
	use core_types::transform::Footprint;
	use raster_types::{GPU, Image, Raster};

	let Some(executor) = executor() else { return };

	// Like `minified_images_average_their_pixels`, whose stripes a texture without mipmaps would show as black
	let stripes = Image {
		width: 64,
		height: 64,
		data: (0..64 * 64)
			.map(|index| if (2..6).contains(&(index % 8)) { core_types::Color::BLACK } else { core_types::Color::WHITE })
			.collect(),
	};
	let stripes: Raster<GPU> = Raster::new_cpu(stripes).convert(Footprint::DEFAULT, executor.clone());
	let texture = stripes.texture().cloned().unwrap();
	let draw = |scene: &mut VelloSceneBuilder| scene.draw_texture(texture.clone(), peniko::ImageSampler::new(), Affine::scale(1. / 8.));

	let Some(pixels) = render(UVec2::new(8, 8), draw) else { return };
	for (index, pixel) in pixels.iter().enumerate() {
		assert!((115..=140).contains(&pixel[0]) && pixel[3] == 255, "pixel {index} is {pixel:?} rather than the gray of its average");
	}
}

#[test]
fn rasters_upload_once_across_scenes_until_modified() {
	use raster_types::{Image, Raster};

	let Some(executor) = executor() else { return };
	let max_texture_size = executor.context().device.limits().max_texture_dimension_2d;
	let raster = Raster::new_cpu(Image::new(8, 8, core_types::Color::WHITE));

	// Each render draws its scene anew, as the editor does whenever the graph runs
	let scene_drawing = |raster: &Raster<raster_types::CPU>| {
		let mut scene = VelloSceneBuilder::new(64, 64, Affine::IDENTITY, max_texture_size);
		scene.draw_raster(raster.clone(), peniko::ImageSampler::new(), Affine::scale(8.));
		scene
	};

	let mut canvas = crate::VelloCanvas::default();
	for _ in 0..3 {
		executor.render_vello_scene_on_canvas(&mut canvas, scene_drawing(&raster));
	}
	assert_eq!(canvas.images.textures.len(), 1, "a clone of the same pixels reuses their texture");

	let mut modified = raster.clone();
	modified.data_mut().data[0] = core_types::Color::BLACK;
	executor.render_vello_scene_on_canvas(&mut canvas, scene_drawing(&modified));
	assert_eq!(canvas.images.textures.len(), 2, "modified pixels get a texture of their own");
}

#[test]
fn textures_of_dropped_rasters_are_freed() {
	use raster_types::{Image, Raster};

	let Some(executor) = executor() else { return };
	let max_texture_size = executor.context().device.limits().max_texture_dimension_2d;

	// Each render draws new pixels and drops the last ones, as dragging a slider on a raster node does
	let mut canvas = crate::VelloCanvas::default();
	for _ in 0..10 {
		let mut scene = VelloSceneBuilder::new(64, 64, Affine::IDENTITY, max_texture_size);
		scene.draw_raster(Raster::new_cpu(Image::new(8, 8, core_types::Color::WHITE)), peniko::ImageSampler::new(), Affine::scale(8.));
		executor.render_vello_scene_on_canvas(&mut canvas, scene);
	}
	assert_eq!(canvas.images.textures.len(), 1, "only the texture of pixels that still exist stays");
}

#[test]
fn a_rasters_evaluated_effects_match_the_rendered_effects_group() {
	use crate::WgpuPipelineCache;
	use crate::raster_effects::evaluate_raster_effects;
	use crate::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use core_types::list::ATTR_GRADIENT_FORM;
	use core_types::list::{ATTR_EFFECTS, Item};
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::transform::Footprint;
	use core_types::{ATTR_OPACITY_FILL, ATTR_TRANSFORM};
	use glam::DVec2;
	use graphic_types::adjustment::{Adjustment, LevelsRecord, LevelsSettings};
	use graphic_types::raster_types::{CPU, GPU, Image, Raster, Storage};
	use graphic_types::vector_types::gradient::{Gradient, GradientForm, GradientStop};
	use graphic_types::vector_types::vector::style::StrokeAlign;
	use graphic_types::{BevelDirection, BevelStyle, EffectOperation, Effects, GlowSource, Graphic};

	let size = UVec2::new(160, 160);
	let (min, max) = (50, 100);
	let shadow_color = GraphicColor::from_rgbaf32_unchecked(0.1, 0.2, 0.8, 0.75);
	let blur = |radius, box_blur, gamma| EffectOperation::Blur {
		radius_mask: Default::default(),
		radius,
		box_blur,
		gamma,
	};
	let bevel = |style, direction, size, soften| EffectOperation::BevelAndEmboss {
		style,
		technique: Default::default(),
		depth: 150.,
		direction,
		size,
		soften,
		angle: 120.,
		altitude: 30.,
		highlight_color: GraphicColor::from_rgbaf32_unchecked(1., 0.9, 0.2, 0.75),
		highlight_blend_mode: core_types::blending::BlendMode::Normal,
		shadow_color,
		shadow_blend_mode: core_types::blending::BlendMode::Normal,
		texture: Default::default(),
		texture_depth: 100.,
		slope_range: 100.,
		gloss_antialiased: false,
		slope_antialiased: false,
		gloss_contour: Default::default(),
		slope_contour: Default::default(),
	};
	let identity = LevelsRecord {
		shadows: 0.,
		midtones: 1.,
		highlights: 100.,
		output_minimums: 0.,
		output_maximums: 100.,
	};

	let cases = [
		vec![blur(3., false, false)],
		vec![blur(20., false, true)],
		vec![blur(5.5, true, false)],
		vec![drop_shadow(shadow_color, DVec2::new(6.5, -3.), 6., 33.)],
		vec![inner_shadow(shadow_color, DVec2::new(4., 4.), 3., 0.)],
		vec![outer_glow(shadow_color, 50., 9.), blur(2., false, false)],
		vec![inner_glow(shadow_color, GlowSource::Edge, 30., 7.)],
		vec![inner_glow(shadow_color, GlowSource::Center, 0., 8.)],
		vec![satin(shadow_color, DVec2::new(7., 3.), 6., true)],
		vec![satin(shadow_color, DVec2::new(-4., 9.), 3., false)],
		vec![EffectOperation::Outline {
			paint: shadow_color.into(),
			blend_mode: core_types::blending::BlendMode::Normal,
			weight: 6.,
			align: StrokeAlign::Outside,
			contour_gradient: false,
		}],
		vec![EffectOperation::Outline {
			paint: shadow_color.into(),
			blend_mode: core_types::blending::BlendMode::Normal,
			weight: 5.,
			align: StrokeAlign::Inside,
			contour_gradient: false,
		}],
		vec![EffectOperation::Outline {
			paint: shadow_color.into(),
			blend_mode: core_types::blending::BlendMode::Normal,
			weight: 9.,
			align: StrokeAlign::Center,
			contour_gradient: false,
		}],
		vec![bevel(BevelStyle::InnerBevel, BevelDirection::Up, 8., 0.)],
		vec![bevel(BevelStyle::OuterBevel, BevelDirection::Down, 6., 2.)],
		vec![bevel(BevelStyle::Emboss, BevelDirection::Up, 10., 0.)],
		vec![bevel(BevelStyle::PillowEmboss, BevelDirection::Up, 12., 1.)],
		// Bends alpha, so the fill must fade the content before it on both
		vec![EffectOperation::Adjustment(Adjustment::Levels(Box::new(LevelsSettings {
			composite: identity,
			red: identity,
			green: identity,
			blue: identity,
			alpha: LevelsRecord { midtones: 2.2, ..identity },
		})))],
		// An adjustment between two effects acts on the first's result, and one after the shadows leaves what lies beneath alone
		vec![
			blur(3., false, false),
			EffectOperation::Adjustment(Adjustment::Invert),
			drop_shadow(shadow_color, DVec2::new(5., 5.), 2., 0.),
			EffectOperation::Adjustment(Adjustment::Exposure {
				exposure: -0.5,
				offset: 0.,
				gamma_correction: 1.,
			}),
		],
	];

	let Some(executor) = executor() else { return };
	let pipeline = WgpuPipelineCache::default();
	executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

	// Paint overlays over a colored backdrop, their paints placed on their own since the raster and the square fit unplaced paints to different bounds
	let backdrop = EffectOperation::Adjustment(Adjustment::ColorOverlay {
		color: GraphicColor::from_rgbaf32_unchecked(0.3, 0.6, 0.2, 1.),
		blend_mode: BlendMode::Normal,
		opacity: 100.,
	});
	let gradient = |form: GradientForm, transform: DAffine2| {
		let stops = [(0., [0.9, 0.1, 0.4, 1.]), (0.5, [0.2, 0.3, 0.9, 0.5]), (1., [1., 0.9, 0.7, 1.])].map(|(position, [red, green, blue, alpha])| GradientStop {
			position,
			midpoint: 0.5,
			color: GraphicColor::from_rgbaf32_unchecked(red, green, blue, alpha),
		});
		let item = Item::new_from_element(Gradient::new(stops)).with_attribute(ATTR_TRANSFORM, transform);
		Graphic::from(item.with_attribute(ATTR_GRADIENT_FORM, form))
	};
	let linear = gradient(GradientForm::Linear, DAffine2::from_translation(DVec2::new(45., 60.)) * DAffine2::from_scale(DVec2::splat(60.)));
	let radial = gradient(GradientForm::Radial, DAffine2::from_translation(DVec2::splat(75.)) * DAffine2::from_scale(DVec2::splat(30.)));

	// A checkerboard with a pixel for each of the square's, so sampling it needs no interpolation
	let checker = Image {
		width: 50,
		height: 50,
		data: (0..2500)
			.map(|index| match (index % 50 / 5 + index / 50 / 5) % 2 {
				0 => GraphicColor::RED,
				_ => GraphicColor::from_rgbaf32_unchecked(0., 0., 1., 0.5),
			})
			.collect(),
	};
	let checker_placement = DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::splat(50.));
	let checker = Graphic::from(Item::new_from_element(Raster::new_cpu(checker)).with_attribute(ATTR_TRANSFORM, checker_placement));

	let overlay = |paint: &Graphic, blend_mode, opacity| {
		vec![
			backdrop.clone(),
			EffectOperation::PaintOverlay {
				paint: paint.clone(),
				blend_mode,
				opacity,
			},
		]
	};
	// Hard Mix's threshold and the hue of the gradient's grays turn the slightest rounding into large differences, so they take the checkerboard's exact colors instead
	let ill_conditioned = [BlendMode::HardMix, BlendMode::Hue];
	let mut paint_cases: Vec<_> = (BlendMode::list().into_iter().flatten())
		.filter(|blend_mode| !ill_conditioned.contains(blend_mode))
		.map(|&blend_mode| overlay(&linear, blend_mode, 100.))
		.collect();
	paint_cases.extend(ill_conditioned.map(|blend_mode| overlay(&checker, blend_mode, 100.)));
	paint_cases.extend([
		overlay(&linear, BlendMode::Normal, 40.),
		overlay(&radial, BlendMode::Multiply, 100.),
		overlay(&checker, BlendMode::Screen, 100.),
	]);

	for effects in cases.into_iter().chain(paint_cases) {
		for fill in [1., 0.5] {
			let Some(rendered) = render_square_with_effects(effects.clone(), fill, min as f64, max as f64, size) else {
				return;
			};

			// The same square as a raster covering the render one pixel to one pixel
			let mut image = Image::new(size.x, size.y, GraphicColor::TRANSPARENT);
			for y in min..max {
				for x in min..max {
					image.data[(y * size.x + x) as usize] = GraphicColor::WHITE;
				}
			}
			let uploaded: Raster<GPU> = Raster::new_cpu(image).convert(Footprint::DEFAULT, executor.clone());

			// The paints lie in the content's own space, the raster's unit square, where the render's are placed in the render's
			let in_raster_space = |effects: &[EffectOperation]| -> Vec<EffectOperation> {
				let to_unit_square = DAffine2::from_scale(size.as_dvec2()).inverse();
				(effects.iter().cloned())
					.map(|operation| match operation {
						EffectOperation::PaintOverlay { paint, blend_mode, opacity } => EffectOperation::PaintOverlay {
							paint: Graphic::Graphic(Box::new(Item::new_from_element(paint).with_attribute(ATTR_TRANSFORM, to_unit_square))),
							blend_mode,
							opacity,
						},
						operation => operation,
					})
					.collect()
			};
			let item = Item::new_from_element(uploaded)
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(size.as_dvec2()))
				.with_attribute(ATTR_EFFECTS, Effects::from_operations(in_raster_space(&effects)))
				.with_attribute(ATTR_OPACITY_FILL, fill as f64);
			let evaluated = evaluate_raster_effects(item, &pipeline).unwrap();
			assert!(evaluated.attribute::<Effects>(ATTR_EFFECTS).is_none(), "the effects are used up");

			// Reads the evaluated raster at the center of each render pixel through its grown coverage
			let transform: DAffine2 = evaluated.attribute_cloned_or_default(ATTR_TRANSFORM);
			assert_eq!(transform, DAffine2::from_scale(size.as_dvec2()), "the growth is in the coverage");
			let placement = transform * evaluated.element().coverage();
			let raster: Raster<CPU> = futures::executor::block_on(evaluated.into_element().convert(Footprint::DEFAULT, executor.clone()));
			let document_to_pixels = DAffine2::from_scale(DVec2::new(raster.width as f64, raster.height as f64)) * placement.inverse();

			let mut worst = 0;
			for y in 0..size.y {
				for x in 0..size.x {
					let point = document_to_pixels.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)).floor();
					let color = raster.data[(point.y as u32 * raster.width + point.x as u32) as usize];
					let [red, green, blue, alpha] = color.to_gamma_srgb_channels();
					let evaluated = [red * alpha, green * alpha, blue * alpha, alpha].map(|channel| channel * 255.);

					// Compared premultiplied, so a nearly transparent pixel's color can't dominate
					let rendered = pixel(&rendered, size, x, y);
					let rendered_alpha = rendered[3] as f32 / 255.;
					for channel in 0..4 {
						let rendered_channel = if channel == 3 { rendered[3] as f32 } else { rendered[channel] as f32 * rendered_alpha };
						worst = worst.max((evaluated[channel] - rendered_channel).abs().round() as u32);
					}
				}
			}
			// Modes that divide, or land near black where the gamma encoding is steepest, amplify the rounding of the rendered paint's eight bits
			use BlendMode::*;
			let tolerance = match effects.last() {
				Some(EffectOperation::PaintOverlay {
					blend_mode: ColorBurn | LinearBurn | ColorDodge | HardLight | VividLight | LinearLight | PinLight,
					..
				}) => 8,
				_ => 2,
			};
			assert!(worst <= tolerance, "{effects:?} at fill {fill} differs from the render by up to {worst} levels");
		}
	}
}

#[test]
fn effects_groups_carry_out_adjustments_like_their_kernels_map_colors() {
	use core_types::Color as GraphicColor;
	use core_types::list::Item;
	use graphic_types::adjustment::*;
	use graphic_types::raster_types::{Image, Raster};
	use graphic_types::{EffectOperation, Effects};
	use raster_kernels::adjustments::adjust_color;

	// Opaque colors spread across the RGB cube, one per pixel, on whole 8-bit levels as the content's 8-bit render holds them
	let size = UVec2::new(64, 64);
	let channel = |value: u32| ((value % 64) * 4) as f32 / 255.;
	let colors: Vec<GraphicColor> = (0..size.x * size.y)
		.map(|index| GraphicColor::from_gamma_srgb_channels(channel(index % 64), channel(index / 64), channel(index * 7 + index / 64 * 13), 1.))
		.collect();
	let raster = Raster::new_cpu(Image {
		width: size.x,
		height: size.y,
		data: colors.clone(),
	});

	let levels_record = |shadows, midtones, highlights| LevelsRecord {
		shadows,
		midtones,
		highlights,
		output_minimums: 0.,
		output_maximums: 100.,
	};
	let identity = levels_record(0., 1., 100.);
	let sliders = |hue, saturation, lightness| HueSaturationSliders { hue, saturation, lightness };
	let range = |sliders, falloff_start, range_start, range_end, falloff_end| HueRangeSettings {
		sliders,
		falloff_start,
		range_start,
		range_end,
		falloff_end,
	};
	let zero = sliders(0., 0., 0.);

	let runs: Vec<Vec<Adjustment>> = vec![
		vec![
			Adjustment::Levels(Box::new(LevelsSettings {
				composite: levels_record(10., 1.4, 90.),
				red: identity,
				green: levels_record(5., 0.8, 100.),
				blue: identity,
				alpha: identity,
			})),
			Adjustment::Exposure {
				exposure: 0.5,
				offset: 0.,
				gamma_correction: 1.2,
			},
			Adjustment::Invert,
		],
		vec![
			Adjustment::HueSaturation(Box::new(HueSaturationSettings {
				master: sliders(25., 30., 5.),
				colorize: false,
				colorize_sliders: zero,
				reds: range(sliders(-15., 40., 0.), 315., 345., 15., 45.),
				yellows: range(zero, 15., 45., 75., 105.),
				greens: range(zero, 75., 105., 135., 165.),
				cyans: range(zero, 135., 165., 195., 225.),
				blues: range(zero, 195., 225., 255., 285.),
				magentas: range(zero, 255., 285., 315., 345.),
			})),
			Adjustment::Desaturate { method: DesaturateMethod::LumaRec601 },
		],
		vec![Adjustment::GradientMap {
			gradient: Item::new_from_element(graphic_types::vector_types::Gradient::from(vec![
				GraphicColor::from_rgbaf32_unchecked(0.1, 0., 0.4, 1.),
				GraphicColor::from_rgbaf32_unchecked(1., 0.8, 0.2, 1.),
			])),
			reverse: false,
		}],
		vec![Adjustment::Vibrance { vibrance: 60., saturation: 20. }],
		vec![Adjustment::Threshold {
			min_luminance: 30.,
			max_luminance: 70.,
		}],
		vec![Adjustment::Posterize { levels: 3 }],
	];

	for run in runs {
		let effects = Effects::from_operations(run.iter().cloned().map(EffectOperation::Adjustment));
		let draw = |scene: &mut VelloSceneBuilder| {
			let bounds = Rect::new(0., 0., size.x as f64, size.y as f64);
			scene.draw_effects(&effects, 1., Some(bounds), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
				scene.draw_raster(raster.clone(), peniko::ImageSampler::new(), Affine::IDENTITY)
			});
		};
		let Some(gpu) = render(size, draw) else { return };

		let mut worst = 0;
		for (index, color) in colors.iter().enumerate() {
			let mapped = run.iter().fold(*color, |color, adjustment| adjust_color(adjustment, color));
			let cpu = mapped.to_gamma_srgb_channels().map(|channel| (channel * 255.).round() as i32);
			for channel in 0..3 {
				worst = worst.max((cpu[channel] - gpu[index][channel] as i32).unsigned_abs());
			}
		}
		let names = run.iter().map(|adjustment| adjustment.kind().to_string()).collect::<Vec<_>>().join(" + ");
		assert!(worst <= 1, "{names} differs from its kernels' CPU mapping by up to {worst} levels");
	}
}

#[test]
fn effects_groups_keep_the_empty_space_empty_when_an_adjustment_changes_alpha() {
	use graphic_types::adjustment::Adjustment;
	use graphic_types::{EffectOperation, Effects};

	// A half-transparent square made opaque, around which nothing should appear
	let size = UVec2::new(16, 16);
	let square = Rect::new(4., 4., 12., 12.);
	let effects = Effects::from_operations([EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 100. })]);
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.draw_effects(&effects, 1., Some(Rect::new(0., 0., 16., 16.)), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, Color::new([1., 1., 1., 0.5]), None, &square)
		});
	};

	let Some(pixels) = render(size, draw) else { return };
	assert_eq!(pixels[(8 * size.x + 8) as usize][3], 255, "the content becomes opaque");
	assert_eq!(pixels[(size.x + 1) as usize], [0; 4], "the empty space stays empty");
}

#[test]
fn evaluating_leading_adjustments_keeps_the_colors_of_transparent_pixels() {
	use crate::WgpuPipelineCache;
	use crate::raster_effects::evaluate_raster_effects;
	use crate::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;
	use core_types::Color as GraphicColor;
	use core_types::list::{ATTR_EFFECTS, Item};
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::transform::Footprint;
	use graphic_types::adjustment::Adjustment;
	use graphic_types::raster_types::{CPU, GPU, Image, Raster};
	use graphic_types::{EffectOperation, Effects};
	use raster_kernels::adjustments::adjust_color;

	let Some(executor) = executor() else { return };
	let pipeline = WgpuPipelineCache::default();
	executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

	// A color hidden under full transparency, which only the straight colors of the raster itself keep for Make Opaque to reveal
	let hidden = GraphicColor::from_rgbaf32_unchecked(0.8, 0.4, 0.2, 0.);
	let uploaded: Raster<GPU> = Raster::new_cpu(Image::new(2, 2, hidden)).convert(Footprint::DEFAULT, executor.clone());
	let effects = Effects::from_operations([Adjustment::MakeOpaque { strength: 100. }, Adjustment::Invert].map(EffectOperation::Adjustment));
	let item = Item::new_from_element(uploaded).with_attribute(ATTR_EFFECTS, effects);

	let evaluated = evaluate_raster_effects(item, &pipeline).unwrap();
	let raster: Raster<CPU> = futures::executor::block_on(evaluated.into_element().convert(Footprint::DEFAULT, executor.clone()));
	let expected = adjust_color(&Adjustment::Invert, hidden.with_alpha(1.));
	let difference = (raster.data[0].to_vec4() - expected.to_vec4()).abs().max_element();
	assert!(difference < 1e-3, "got {:?} rather than {expected:?}", raster.data[0]);
}

#[test]
fn adjusted_images_carry_out_their_adjustments_on_a_texture_of_their_pixels() {
	use core_types::Color as GraphicColor;
	use graphic_types::adjustment::{Adjustment, DesaturateMethod};
	use graphic_types::raster_types::{Image, Raster};
	use raster_kernels::adjustments::adjust_color;

	let size = UVec2::new(8, 8);
	let colors: Vec<GraphicColor> = (0..64)
		.map(|index| GraphicColor::from_gamma_srgb_channels(index as f32 / 63., 1. - index as f32 / 63., 0.5, 1.))
		.collect();
	let raster = Raster::new_cpu(Image {
		width: size.x,
		height: size.y,
		data: colors.clone(),
	});
	let run = [
		Adjustment::Invert,
		Adjustment::Vibrance { vibrance: 40., saturation: 0. },
		Adjustment::Desaturate { method: DesaturateMethod::LumaRec601 },
	];

	let mut scene = VelloSceneBuilder::new(8, 8, Affine::IDENTITY, 4096);
	assert!(
		scene.adjusted_raster(&raster, &run).is_none(),
		"a scene with no GPU to carry them out on leaves the image to its effects"
	);

	let gpu = render(size, |scene| {
		let texture = scene.adjusted_raster(&raster, &run).expect("the adjustments are carried out");
		scene.draw_texture(texture, peniko::ImageSampler::new(), Affine::IDENTITY);
	});
	let Some(gpu) = gpu else { return };

	for (index, color) in colors.iter().enumerate() {
		let mapped = run.iter().fold(*color, |color, adjustment| adjust_color(adjustment, color));
		let expected = mapped.to_gamma_srgb_channels().map(|channel| (channel * 255.).round() as i32);
		for channel in 0..3 {
			assert!(
				(expected[channel] - gpu[index][channel] as i32).abs() <= 1,
				"pixel {index} is {:?} rather than {expected:?}",
				gpu[index]
			);
		}
	}
}

#[test]
fn minified_adjusted_images_sample_their_adjusted_mipmaps() {
	use graphic_types::adjustment::Adjustment;
	use graphic_types::raster_types::{Image, Raster};

	// Quarters of red, green, blue, and white, inverted and drawn at an eighth of their size where only the smaller levels are sampled, each staying in its quarter
	let quarters = [core_types::Color::RED, core_types::Color::GREEN, core_types::Color::BLUE, core_types::Color::WHITE];
	let quarter = |x: u32, y: u32, size: u32| (x * 2 / size + 2 * (y * 2 / size)) as usize;
	let data = (0..64 * 64).map(|index| quarters[quarter(index % 64, index / 64, 64)]).collect();
	let image = Raster::new_cpu(Image { width: 64, height: 64, data });
	let draw = |scene: &mut VelloSceneBuilder| {
		let texture = scene.adjusted_raster(&image, &[Adjustment::Invert]).expect("the adjustment is carried out");
		scene.draw_texture(texture, peniko::ImageSampler::new(), Affine::scale(1. / 8.));
	};

	let inverted = [[0, 255, 255, 255], [255, 0, 255, 255], [255, 255, 0, 255], [0, 0, 0, 255]];
	let size = UVec2::new(8, 8);
	let Some(pixels) = render(size, draw) else { return };
	for y in 0..size.y {
		for x in 0..size.x {
			let (actual, expected) = (pixel(&pixels, size, x, y), inverted[quarter(x, y, size.x)]);
			let close = (0..4).all(|channel| actual[channel].abs_diff(expected[channel]) <= 1);
			assert!(close, "pixel ({x}, {y}) is {actual:?} rather than {expected:?}");
		}
	}
}

#[test]
fn adjusted_images_upload_once_and_remake_one_copy_as_their_adjustments_change() {
	use graphic_types::adjustment::Adjustment;
	use graphic_types::raster_types::{Image, Raster};

	let Some(executor) = executor() else { return };
	let _turn = take_turn();
	let raster = Raster::new_cpu(Image::new(8, 8, core_types::Color::WHITE));
	let exposure = |exposure| Adjustment::Exposure {
		exposure,
		offset: 0.,
		gamma_correction: 1.,
	};
	let copies = |canvas: &crate::VelloCanvas| canvas.adjusted_rasters.rasters.values().map(|adjusted_raster| adjusted_raster.copies.len()).sum::<usize>();
	let size = UVec2::new(64, 64);
	let target = executor.request_texture(size);
	let render_runs = |canvas: &mut crate::VelloCanvas, runs: &[Vec<Adjustment>]| {
		let mut draw = |scene: &mut VelloSceneBuilder| {
			for run in runs {
				let texture = scene.adjusted_raster(&raster, run).expect("the adjustments are carried out");
				scene.draw_texture(texture, peniko::ImageSampler::new(), Affine::scale(8.));
			}
		};
		(executor.inner.vello_renderer)
			.render(executor, canvas, &executor.render_kernels(), &mut draw, Affine::IDENTITY, size, &target)
			.unwrap();
	};

	// Dragging a slider adjusts the same pixels differently in every render
	let mut canvas = crate::VelloCanvas::default();
	render_runs(&mut canvas, &[vec![exposure(0.1)]]);
	let uploaded = canvas.adjusted_rasters.rasters.values().next().unwrap().uploaded.texture().cloned();
	for amount in [0.2, 0.3] {
		render_runs(&mut canvas, &[vec![exposure(amount)]]);
	}
	assert_eq!(copies(&canvas), 1, "each new run takes over the copy the last render drew");
	assert_eq!(
		canvas.adjusted_rasters.rasters.values().next().unwrap().uploaded.texture().cloned(),
		uploaded,
		"the pixels stay uploaded"
	);

	// Two layers sharing the pixels with different adjustments need a copy each
	render_runs(&mut canvas, &[vec![exposure(0.4)], vec![Adjustment::Invert]]);
	assert_eq!(copies(&canvas), 2);
}

#[test]
fn images_reveal_the_colors_of_transparent_pixels_when_adjusted() {
	use core_types::ATTR_TRANSFORM;
	use core_types::list::{ATTR_EFFECTS, Item, List};
	use glam::DVec2;
	use graphic_types::adjustment::Adjustment;
	use graphic_types::raster_types::{Image, Raster};
	use graphic_types::{EffectOperation, Effects};
	use raster_kernels::adjustments::adjust_color;
	use rendering::{Render, RenderParams};

	// A color hidden under full transparency, which a premultiplied render of the image in an effects group would lose
	let size = UVec2::new(4, 4);
	let hidden = core_types::Color::from_rgbaf32_unchecked(0.8, 0.4, 0.2, 0.);
	let effects = Effects::from_operations([Adjustment::MakeOpaque { strength: 100. }, Adjustment::Invert].map(EffectOperation::Adjustment));
	let image = List::new_from_item(
		Item::new_from_element(Raster::new_cpu(Image::new(size.x, size.y, hidden)))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(4.)))
			.with_attribute(ATTR_EFFECTS, effects),
	);

	let Some(pixels) = render(size, |scene| image.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default())) else {
		return;
	};
	let expected = adjust_color(&Adjustment::Invert, hidden.with_alpha(1.))
		.to_gamma_srgb_channels()
		.map(|channel| (channel * 255.).round() as i32);
	for pixel in &pixels {
		assert_eq!(pixel[3], 255, "the image becomes opaque");
		for channel in 0..3 {
			assert!((pixel[channel] as i32 - expected[channel]).abs() <= 1, "{pixel:?} rather than {expected:?}");
		}
	}
}

#[test]
fn effects_groups_hand_on_their_results_at_more_than_8_bits() {
	use graphic_types::adjustment::{Adjustment, LevelsRecord, LevelsSettings};
	use graphic_types::{EffectOperation, Effects};

	// An inner group fades opaque white to 0.98% opacity, between the 8-bit levels 2/255 and 3/255, which an outer group's alpha then stretches fiftyfold
	let size = UVec2::new(16, 16);
	let levels = |alpha: LevelsRecord| {
		let identity = LevelsRecord {
			shadows: 0.,
			midtones: 1.,
			highlights: 100.,
			output_minimums: 0.,
			output_maximums: 100.,
		};
		let settings = LevelsSettings {
			composite: identity,
			red: identity,
			green: identity,
			blue: identity,
			alpha,
		};
		Effects::from_operations([EffectOperation::Adjustment(Adjustment::Levels(Box::new(settings)))])
	};
	let fade = levels(LevelsRecord {
		shadows: 0.,
		midtones: 1.,
		highlights: 100.,
		output_minimums: 0.,
		output_maximums: 0.98,
	});
	let stretch = levels(LevelsRecord {
		shadows: 0.,
		midtones: 1.,
		highlights: 2.,
		output_minimums: 0.,
		output_maximums: 100.,
	});
	let bounds = Rect::new(0., 0., 16., 16.);
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.draw_effects(&stretch, 1., Some(bounds), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
			scene.draw_effects(&fade, 1., Some(bounds), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
				scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &bounds)
			});
		});
	};

	let Some(pixels) = render(size, draw) else { return };
	let alpha = pixel(&pixels, size, 8, 8)[3] as i32;
	assert!((alpha - 125).abs() <= 4, "0.98% opacity stretched fiftyfold should be 49% opaque, not {alpha}/255");
}

#[test]
fn outlines_place_antialiased_edges_by_their_coverage() {
	use core_types::Color as GraphicColor;
	use graphic_types::EffectOperation;
	use graphic_types::vector_types::vector::style::StrokeAlign;

	// The square's left edge runs through the middle of a column of pixels, so an outline 5 pixels wide outside it ends through the middle of another
	let size = UVec2::new(128, 128);
	let outline = EffectOperation::Outline {
		paint: GraphicColor::BLACK.into(),
		blend_mode: core_types::blending::BlendMode::Normal,
		weight: 5.,
		align: StrokeAlign::Outside,
		contour_gradient: false,
	};
	let Some(pixels) = render_square_with_effects(vec![outline], 1., 30.5, 80.5, size) else { return };

	let alpha = |x| pixel(&pixels, size, x, 55)[3] as i32;
	assert_eq!(alpha(26), 255, "within the outline");
	assert!((alpha(25) - 128).abs() <= 8, "the outline's edge halves the pixel it runs through, not {}/255", alpha(25));
	assert_eq!(alpha(24), 0, "past the outline");
}

#[test]
fn wide_outlines_follow_the_distance_around_corners() {
	use core_types::Color as GraphicColor;
	use graphic_types::EffectOperation;
	use graphic_types::vector_types::vector::style::StrokeAlign;
	use vello_gpu::kurbo::{ParamCurveNearest, Shape};

	// An L with a slanted side, whose inner corner the outline's edge turns sharply around and whose outer corners it rounds
	let corners = [(100.5, 100.5), (230.5, 120.5), (200.5, 170.5), (150.5, 170.5), (150.5, 250.5), (100.5, 250.5)].map(|(x, y)| Point::new(x, y));
	let mut shape = BezPath::new();
	shape.move_to(corners[0]);
	for corner in &corners[1..] {
		shape.line_to(*corner);
	}
	shape.close_path();

	let size = UVec2::new(400, 400);
	let weight = 60.;
	let outline = graphic_types::Effects::from_operations(vec![EffectOperation::Outline {
		paint: GraphicColor::BLACK.into(),
		blend_mode: core_types::blending::BlendMode::Normal,
		weight,
		align: StrokeAlign::Outside,
		contour_gradient: false,
	}]);
	let Some(pixels) = render(size, |scene| {
		scene.draw_effects(&outline, 1., Some(shape.bounding_box()), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &shape)
		});
	}) else {
		return;
	};

	// The outline covers a pixel outside the shape as far as its center lies within the outline's weight of the shape's edge
	let edges: Vec<Line> = (0..corners.len()).map(|index| Line::new(corners[index], corners[(index + 1) % corners.len()])).collect();
	let mut worst = (0., (0, 0));
	for y in 0..size.y {
		for x in 0..size.x {
			let center = Point::new(x as f64 + 0.5, y as f64 + 0.5);
			let distance = edges.iter().map(|edge| edge.nearest(center, 1e-6).distance_sq.sqrt()).fold(f64::INFINITY, f64::min);
			if shape.winding(center) != 0 || distance < 1. {
				continue;
			}
			let expected = (weight - distance + 0.5).clamp(0., 1.);
			let error = (pixel(&pixels, size, x, y)[3] as f64 / 255. - expected).abs();
			if error > worst.0 {
				worst = (error, (x, y));
			}
		}
	}
	assert!(worst.0 < 0.4, "the outline's coverage at {:?} is off by {:.2}", worst.1, worst.0);
}

/// Renders an opaque `content` square from (`min`, `min`) to (`max`, `max`) through `effects` with `fill`, over a `backdrop` color filling the render if there is one.
fn render_square_over_backdrop(effects: Vec<graphic_types::EffectOperation>, fill: f32, backdrop: Option<Color>, content: Color, min: f64, max: f64, size: UVec2) -> Option<Vec<[u8; 4]>> {
	let square = Rect::new(min, min, max, max);
	let effects = graphic_types::Effects::from_operations(effects);
	render(size, |scene| {
		if let Some(backdrop) = backdrop {
			scene.fill(Fill::NonZero, Affine::IDENTITY, backdrop, None, &Rect::new(0., 0., size.x as f64, size.y as f64));
		}
		scene.draw_effects(&effects, fill, Some(square), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, content, None, &square)
		});
	})
}

#[test]
fn effects_blend_by_their_modes_onto_what_lies_beneath() {
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use glam::DVec2;
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);
	let (blue, green) = (GraphicColor::from_rgbaf32_unchecked(0., 0., 1., 1.), GraphicColor::from_rgbaf32_unchecked(0., 1., 0., 1.));
	let red = Color::from_rgb8(255, 0, 0);
	let close = |actual: [u8; 4], expected: [u8; 4]| actual.iter().zip(expected).all(|(&actual, expected)| actual.abs_diff(expected) <= 2);

	// A blue shadow multiplying a red backdrop leaves black where it falls past the content, which still covers the backdrop
	let mut shadow = drop_shadow(blue, DVec2::splat(10.), 0., 0.);
	if let EffectOperation::DropShadow { blend_mode, .. } = &mut shadow {
		*blend_mode = BlendMode::Multiply;
	}
	let Some(pixels) = render_square_over_backdrop(vec![shadow.clone()], 1., Some(red), Color::WHITE, 30., 80., size) else {
		return;
	};
	assert!(
		close(pixel(&pixels, size, 85, 85), [0, 0, 0, 255]),
		"the shadow multiplies the backdrop: {:?}",
		pixel(&pixels, size, 85, 85)
	);
	assert_eq!(pixel(&pixels, size, 50, 50), [255, 255, 255, 255], "the content covers it");
	assert_eq!(pixel(&pixels, size, 20, 20), [255, 0, 0, 255], "the backdrop shows elsewhere");

	// Over nothing, the multiplying shadow shows its own color
	let Some(pixels) = render_square_over_backdrop(vec![shadow], 1., None, Color::WHITE, 30., 80., size) else {
		return;
	};
	assert!(close(pixel(&pixels, size, 85, 85), [0, 0, 255, 255]), "the shadow alone: {:?}", pixel(&pixels, size, 85, 85));

	// An inner shadow multiplying within the content tints it
	let inner_shadow = EffectOperation::InnerShadow {
		color: green,
		blend_mode: BlendMode::Multiply,
		angle: 180.,
		distance: 10.,
		choke: 0.,
		size: 0.,
		contour: Default::default(),
	};
	let Some(pixels) = render_square_over_backdrop(vec![inner_shadow], 1., Some(red), Color::from_rgb8(255, 255, 0), 30., 80., size) else {
		return;
	};
	assert!(close(pixel(&pixels, size, 33, 55), [0, 255, 0, 255]), "green multiplies yellow: {:?}", pixel(&pixels, size, 33, 55));
	assert_eq!(pixel(&pixels, size, 55, 55), [255, 255, 0, 255], "the content past the shadow");
}

#[test]
fn satins_reshape_each_cast_by_the_contour_before_comparing_them() {
	use core_types::list::Item;
	use core_types::transfer_curve::TransferCurve;
	use core_types::{ATTR_TRANSFORM, Color as GraphicColor};
	use glam::DVec2;
	use graphic_types::raster_types::{Image, Raster};
	use graphic_types::{Effect, EffectOperation, stamp_effect};
	use rendering::{Render, RenderParams};

	// Columns of white content at these alphas, unsoftened, so the casts a pixel to each side of the opaque columns 1, 3, 4, 5, and 7
	// take the alphas 0.25 and 0.5, 0.5 and 1, 1 and 1, 1 and 0, and 0 and 0.25
	let alphas = [0.25, 1., 0.5, 1., 1., 1., 0., 1., 0.25];
	let opaque_columns = [1, 3, 4, 5, 7];
	let (width, height) = (alphas.len() as u32, 3);
	let data: Vec<GraphicColor> = (0..width * height).map(|index| GraphicColor::WHITE.with_alpha(alphas[(index % width) as usize])).collect();
	let corner = UVec2::new(12, 6);
	let size = UVec2::new(32, 16);

	// An arch from nothing up to full at the middle and back, 3x - 4x³ over its first half, which takes 0.25 to 0.6875 and both 0 and 1 to 0
	let arch = TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::X]);

	for (invert, strengths) in [(false, [0.3125, 1., 0., 0., 0.6875]), (true, [0.6875, 0., 1., 1., 0.3125])] {
		let satin = EffectOperation::Satin {
			color: GraphicColor::BLACK,
			blend_mode: core_types::blending::BlendMode::Normal,
			angle: 0.,
			distance: 1.,
			size: 0.,
			invert,
			contour: arch.clone(),
		};
		let placement = DAffine2::from_translation(corner.as_dvec2()) * DAffine2::from_scale(DVec2::new(width as f64, height as f64));
		let mut item = Item::new_from_element(Raster::new_cpu(Image { width, height, data: data.clone() })).with_attribute(ATTR_TRANSFORM, placement);
		stamp_effect(&mut item, Effect::new(&satin));

		// Black shading over opaque white leaves 1 minus its strength
		let graphic = graphic_types::Graphic::RasterCPU(Box::new(item));
		let Some(gpu) = render(size, |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default())) else {
			return;
		};
		for (column, strength) in opaque_columns.into_iter().zip(strengths) {
			let shaded = pixel(&gpu, size, corner.x + column, corner.y + 1);
			let expected = ((1. - strength) * 255_f64).round() as u8;
			assert!(
				shaded[0].abs_diff(expected) <= 2 && shaded[3] == 255,
				"with invert {invert}, the GPU shades column {column} to {shaded:?} rather than {expected}"
			);
		}
	}
}

#[test]
fn noise_roughens_a_glow_by_its_seed_while_a_glow_without_it_stays_smooth() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);
	let glow = |noise: f64, seed: i64| EffectOperation::OuterGlow {
		color: core_types::Color::BLACK.into(),
		blend_mode: core_types::blending::BlendMode::Normal,
		technique: Default::default(),
		spread: 0.,
		size: 10.,
		range: 100.,
		contour: Default::default(),
		noise,
		jitter: 0.,
		seed,
	};
	let column = |pixels: &[[u8; 4]]| (30..80).map(|y| pixel(pixels, size, 25, y)[3]).collect::<Vec<_>>();

	// Along the straight edge, a smooth glow is the same all the way, and a noisy one varies from pixel to pixel
	let Some(smooth) = render_square_with_effects(vec![glow(0., 0)], 1., 30., 80., size) else {
		return;
	};
	let smooth = column(&smooth);
	assert!(smooth[10..40].windows(2).all(|pair| pair[0] == pair[1]), "{smooth:?}");
	let Some(noisy) = render_square_with_effects(vec![glow(50., 0)], 1., 30., 80., size) else {
		return;
	};
	let noisy = column(&noisy);
	assert!(noisy[10..40].windows(2).filter(|pair| pair[0] != pair[1]).count() > 10, "{noisy:?}");

	// The same seed gives the same grain, and another seed other grain
	let Some(again) = render_square_with_effects(vec![glow(50., 0)], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(column(&again), noisy);
	let Some(reseeded) = render_square_with_effects(vec![glow(50., 1)], 1., 30., 80., size) else {
		return;
	};
	assert_ne!(column(&reseeded), noisy);
}

#[test]
fn masks_show_the_content_where_their_graphic_is_light_or_opaque() {
	use core_types::Color as GraphicColor;
	use core_types::list::Item;
	use glam::DVec2;
	use graphic_types::raster_types::{Image, Raster};
	use graphic_types::{EffectOperation, Graphic, MaskMode};

	let size = UVec2::new(128, 128);
	let white = [255, 255, 255, 255];

	// An image placed across the square with a pixel for each of its columns, so its left half covers the square's left half without interpolation
	let across_square = DAffine2::from_translation(DVec2::splat(30.)) * DAffine2::from_scale(DVec2::splat(50.));
	let halves = |left: GraphicColor, right: GraphicColor| {
		let data = (0..50).map(|column| if column < 25 { left } else { right }).collect();
		Graphic::from(Item::new_from_element(Raster::new_cpu(Image { width: 50, height: 1, data })).with_attribute(core_types::ATTR_TRANSFORM, across_square))
	};
	let mask = |mask, mode, density, feather, invert| EffectOperation::Mask { mask, mode, density, feather, invert };
	let render = |effects| render_square_with_effects(effects, 1., 30., 80., size);

	let Some(pixels) = render(vec![mask(halves(GraphicColor::BLACK, GraphicColor::WHITE), MaskMode::Luminance, 100., 0., false)]) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 40, 55)[3], 0, "black hides the content");
	assert_eq!(pixel(&pixels, size, 70, 55), white, "white shows it");

	let Some(pixels) = render(vec![mask(halves(GraphicColor::BLACK, GraphicColor::WHITE), MaskMode::Luminance, 100., 0., true)]) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 40, 55), white, "inverted, black shows the content");
	assert_eq!(pixel(&pixels, size, 70, 55)[3], 0, "inverted, white hides it");

	let Some(pixels) = render(vec![mask(halves(GraphicColor::BLACK, GraphicColor::WHITE), MaskMode::Luminance, 50., 0., false)]) else {
		return;
	};
	assert!(pixel(&pixels, size, 40, 55)[3].abs_diff(128) <= 1, "half the density half hides it: {:?}", pixel(&pixels, size, 40, 55));

	// By alpha, transparent hides the content where an opaque black shows it
	let Some(pixels) = render(vec![mask(halves(GraphicColor::TRANSPARENT, GraphicColor::BLACK), MaskMode::Alpha, 100., 0., false)]) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 40, 55)[3], 0, "transparent hides it");
	assert_eq!(pixel(&pixels, size, 70, 55), white, "opaque shows it");

	// Each luminance mode shows the content by its own weights of pure red, green, and blue
	for (mode, levels) in [(MaskMode::Luminance, [77, 150, 28]), (MaskMode::LuminanceSvg, [54, 182, 18])] {
		for (primary, level) in [GraphicColor::RED, GraphicColor::GREEN, GraphicColor::BLUE].into_iter().zip(levels) {
			let Some(pixels) = render(vec![mask(halves(primary, primary), mode, 100., 0., false)]) else {
				return;
			};
			let shown = pixel(&pixels, size, 55, 55)[3];
			assert!(shown.abs_diff(level) <= 1, "{mode:?} shows {shown} of the content by {primary:?} rather than {level}");
		}
	}

	// A feather softens the mask's edge at the middle of the square by a Gaussian
	let Some(pixels) = render(vec![mask(halves(GraphicColor::BLACK, GraphicColor::WHITE), MaskMode::Luminance, 100., 4., false)]) else {
		return;
	};
	for x in [48, 52, 54, 55, 58, 62] {
		let expected = normal_cdf((x as f64 + 0.5 - 55.) / 4.);
		let actual = pixel(&pixels, size, x, 55)[3] as f64 / 255.;
		assert!((expected - actual).abs() < 0.03, "at {x} the feathered mask shows {actual} rather than {expected}");
	}

	// A mask before a shadow shapes the shadow, and one after it hides the shadow too
	let shadow = drop_shadow(GraphicColor::BLACK, DVec2::new(-10., 0.), 0., 0.);
	let left_hidden = || mask(halves(GraphicColor::BLACK, GraphicColor::WHITE), MaskMode::Luminance, 100., 0., false);
	let Some(pixels) = render(vec![left_hidden(), shadow.clone()]) else { return };
	assert_eq!(pixel(&pixels, size, 50, 55), [0, 0, 0, 255], "the shown half casts its shadow over the hidden half");
	assert_eq!(pixel(&pixels, size, 40, 55)[3], 0, "the hidden half casts none");
	assert_eq!(pixel(&pixels, size, 60, 55), white, "the shown half covers its shadow");
	let Some(pixels) = render(vec![shadow, left_hidden()]) else { return };
	assert_eq!(pixel(&pixels, size, 50, 55)[3], 0, "the mask hides the shadow with the content");
	assert_eq!(pixel(&pixels, size, 25, 55)[3], 0, "and past the content, which the mask graphic doesn't cover");
	assert_eq!(pixel(&pixels, size, 60, 55), white, "the shown half stays");
}

#[test]
fn feathers_fade_the_content_to_nothing_at_its_edges() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);
	let distance = 12.;
	let Some(pixels) = render_square_with_effects(vec![EffectOperation::Feather { distance }], 1., 30., 80., size) else {
		return;
	};

	// Across the left edge, on the middle row, the strength rises along the normal curve from the edge to the distance, halfway at half the distance
	for x in 30..48 {
		let depth = x as f64 + 0.5 - 30.;
		let expected = normal_cdf((depth - distance / 2.) / (distance / 6.));
		let actual = pixel(&pixels, size, x, 55)[3] as f64 / 255.;
		assert!((expected - actual).abs() < 0.03, "at {depth} in from the edge the feather keeps {actual} rather than {expected}");
	}
	assert_eq!(pixel(&pixels, size, 29, 55)[3], 0, "nothing outside");
	assert_eq!(pixel(&pixels, size, 55, 55), [255, 255, 255, 255], "the middle is untouched");
	assert!(pixel(&pixels, size, 31, 31)[3] <= 1, "the corner fades to nothing");
}

#[test]
fn feathers_fade_thin_parts_away_and_follow_the_full_strength_footprint_under_a_fill() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);
	let feather = || vec![EffectOperation::Feather { distance: 12. }];

	// A square thinner than the distance fades away entirely
	let Some(pixels) = render_square_with_effects(feather(), 1., 50., 56., size) else { return };
	assert!(pixel(&pixels, size, 53, 53)[3] <= 2, "the thin square keeps {:?}", pixel(&pixels, size, 53, 53));

	// Faded by its fill, the content is feathered as its full-strength footprint is, at the strength the fill leaves
	let Some(opaque) = render_square_with_effects(feather(), 1., 30., 80., size) else { return };
	let Some(faded) = render_square_with_effects(feather(), 0.4, 30., 80., size) else { return };
	for x in 30..48 {
		let expected = pixel(&opaque, size, x, 55)[3] as f64 * 0.4;
		let actual = pixel(&faded, size, x, 55)[3] as f64;
		assert!((expected - actual).abs() <= 2., "at {x} the faded content keeps {actual} rather than {expected}");
	}
}

#[test]
fn masked_radius_blurs_blur_as_much_as_their_map_is_bright() {
	use core_types::Color as GraphicColor;
	use graphic_types::{EffectOperation, Graphic};

	let size = UVec2::new(160, 160);
	let radius = 8.;
	let masked_by = |radius_mask: Graphic, box_blur: bool| EffectOperation::Blur {
		radius_mask,
		radius,
		box_blur,
		gamma: false,
	};
	let masked_by_color = |radius_mask: GraphicColor| masked_by(Graphic::from(radius_mask), false);
	let render = |effect| render_square_with_effects(vec![effect], 1., 50., 110., size);
	let column = |pixels: &[[u8; 4]], x: u32| pixel(pixels, size, x, 80)[3] as f64 / 255.;

	// A white map blurs fully, the same as a blur of the radius
	let Some(white) = render(masked_by_color(GraphicColor::WHITE)) else { return };
	for x in 30..70 {
		let expected = normal_cdf((x as f64 + 0.5 - 50.) / radius);
		assert!((column(&white, x) - expected).abs() < 0.03, "at {x} a white map blurs to {} rather than {expected}", column(&white, x));
	}

	// Likewise as a box blur, the same as an even box blur of the radius
	let Some(white_box) = render(masked_by(Graphic::from(GraphicColor::WHITE), true)) else { return };
	let Some(even_box) = render(masked_by(Graphic::default(), true)) else { return };
	for x in 30..70 {
		assert!(
			(column(&white_box, x) - column(&even_box, x)).abs() <= 1. / 255.,
			"at {x} a white map's box blur differs from an even one: {} against {}",
			column(&white_box, x),
			column(&even_box, x)
		);
	}

	// A black map leaves the content sharp
	let Some(black) = render(masked_by_color(GraphicColor::BLACK)) else { return };
	assert_eq!(column(&black, 49), 0.);
	assert_eq!(column(&black, 50), 1.);

	// A middle gray blurs about as much as a blur of the fraction of the radius its luminance gives, which the interpolation between levels approximates
	let gray = GraphicColor::from_gamma_srgb_channels(0.4, 0.4, 0.4, 1.);
	let Some(pixels) = render(masked_by_color(gray)) else { return };
	for x in 40..60 {
		let expected = normal_cdf((x as f64 + 0.5 - 50.) / (0.4 * radius));
		assert!(
			(column(&pixels, x) - expected).abs() < 0.06,
			"at {x} a gray map blurs to {} rather than about {expected}",
			column(&pixels, x)
		);
	}

	// A gray map's box blur averages a box of the same fraction of the radius around each pixel
	let Some(pixels) = render(masked_by(Graphic::from(gray), true)) else { return };
	let half_width = (0.4 * radius) as i64 as f64;
	for x in 40..60 {
		let expected = ((x as f64 - 50. + half_width + 1.) / (2. * half_width + 1.)).clamp(0., 1.);
		assert!(
			(column(&pixels, x) - expected).abs() < 0.08,
			"at {x} a gray map box blurs to {} rather than about {expected}",
			column(&pixels, x)
		);
	}
}

#[test]
fn blurs_without_a_radius_mask_drawing_something_blur_evenly() {
	use core_types::Color as GraphicColor;
	use core_types::list::{Item, List};
	use graphic_types::raster_types::{Image, Raster};
	use graphic_types::{Effect, EffectOperation, Graphic};

	let size = UVec2::new(160, 160);
	let blur = |radius_mask: Graphic| EffectOperation::Blur {
		radius_mask,
		radius: 8.,
		box_blur: false,
		gamma: false,
	};
	let render = |radius_mask| render_square_with_effects(vec![blur(radius_mask)], 1., 50., 110., size);

	// A radius mask left out of the row, and those the row carries that draw nothing, render the very same even blur
	let Some(plain) = render(Graphic::default()) else { return };
	let no_pixels = Graphic::from(Item::new_from_element(Raster::new_cpu(Image::new(0, 0, GraphicColor::WHITE))));
	let nested_nothing = Graphic::Graphic(Box::new(Item::new_from_element(Graphic::default())));
	for radius_mask in [Graphic::GraphicList(List::new()), no_pixels, nested_nothing] {
		assert!(Effect::new(&blur(radius_mask.clone())).0.attribute::<Graphic>("radius_mask").is_some());
		let Some(pixels) = render(radius_mask) else { return };
		assert!(pixels == plain, "a radius mask drawing nothing changes the blur");
	}
}

#[test]
fn convolution_kernels_read_colors_continuing_past_the_edges() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);

	// A difference across the white square finds no edge at its silhouette, since the colors beyond it continue, so the offset leaves middle gray within it
	let difference = EffectOperation::convolution_kernel("-1 0 1", Some(1.), 128., false);
	let Some(pixels) = render_square_with_effects(vec![difference], 1., 30., 80., size) else { return };
	for x in [30, 55, 79] {
		assert_eq!(pixel(&pixels, size, x, 55), [128, 128, 128, 255], "at x = {x}");
	}
	assert_eq!(pixel(&pixels, size, 28, 55)[3], 0, "the coverage stays as it is");

	// An empty kernel, like an identity kernel, leaves the content as it is beside other effects
	let empty = EffectOperation::convolution_kernel("", Some(1.), 0., false);
	let blur = EffectOperation::Blur {
		radius_mask: Default::default(),
		radius: 1.,
		box_blur: false,
		gamma: false,
	};
	let Some(pixels) = render_square_with_effects(vec![empty, blur], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);
}

#[test]
fn convolution_kernels_applied_to_alpha_spread_the_coverage_too() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);

	// An even average of three across spreads the square a pixel past its edge at a third of its coverage
	let average = EffectOperation::convolution_kernel("1 1 1", None, 0., true);
	let Some(pixels) = render_square_with_effects(vec![average.clone()], 1., 30., 80., size) else {
		return;
	};
	let edge = pixel(&pixels, size, 29, 55);
	assert!(edge[3].abs_diff(85) <= 1, "past the edge the coverage spreads to {edge:?}");
	assert!(pixel(&pixels, size, 30, 55)[3].abs_diff(170) <= 1);
	assert_eq!(pixel(&pixels, size, 28, 55)[3], 0);

	// The fill fades the spread result by the share of the coverage it left of the content where the content was, rather than spreading the faded content
	let Some(faded) = render_square_with_effects(vec![average], 0.5, 30., 80., size) else { return };
	assert!(pixel(&faded, size, 30, 55)[3].abs_diff(85) <= 1, "the faded edge is {:?}", pixel(&faded, size, 30, 55));
}

#[test]
fn stylize_filters_show_the_silhouette_and_move_its_coverage() {
	use graphic_types::{EffectOperation, MinimumMaximumMode};

	let size = UVec2::new(128, 128);
	let render_square = |effect| render_square_with_effects(vec![effect], 1., 30., 80., size);
	let minimum_maximum = |radius, mode| EffectOperation::MinimumMaximum { radius, mode };

	// Embossed with the light from the left, the flat inside is middle gray, and the edges show against the gray matted beyond them, dark on the left and light on the right
	let emboss = EffectOperation::Emboss {
		angle: 180.,
		height: 2.,
		amount: 100.,
	};
	let Some(pixels) = render_square(emboss) else { return };
	let inside = pixel(&pixels, size, 55, 55);
	assert!(inside[..3].iter().all(|channel| (127..=128).contains(channel)) && inside[3] == 255, "the flat inside is {inside:?}");
	assert!(pixel(&pixels, size, 30, 55)[0] < 128 && pixel(&pixels, size, 79, 55)[0] > 128, "the edges in relief");
	assert_eq!(pixel(&pixels, size, 28, 55)[3], 0, "nothing outside");

	// Finding the edges of white matted over white leaves it white, keeping its coverage
	let Some(pixels) = render_square(EffectOperation::FindEdges) else { return };
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);
	assert_eq!(pixel(&pixels, size, 30, 55), [255; 4]);
	assert_eq!(pixel(&pixels, size, 29, 55)[3], 0);

	// The neighborhood maximum of the white square shrinks it, and the minimum grows it
	let Some(pixels) = render_square(minimum_maximum(3., MinimumMaximumMode::Maximum)) else { return };
	assert_eq!(pixel(&pixels, size, 32, 55)[3], 0, "within the radius of the edge");
	assert_eq!(pixel(&pixels, size, 33, 55), [255; 4]);
	let Some(pixels) = render_square(minimum_maximum(3., MinimumMaximumMode::Minimum)) else { return };
	assert_eq!(pixel(&pixels, size, 27, 55), [255; 4], "within the radius past the edge");
	assert_eq!(pixel(&pixels, size, 26, 55)[3], 0);

	// Widened over several passes, a large radius grows the square as far
	let Some(pixels) = render_square(minimum_maximum(20., MinimumMaximumMode::Minimum)) else { return };
	assert_eq!(pixel(&pixels, size, 10, 55), [255; 4]);
	assert_eq!(pixel(&pixels, size, 9, 55)[3], 0);

	// Solarizing white folds it back down to black
	let Some(pixels) = render_square(EffectOperation::Adjustment(graphic_types::Adjustment::Solarize)) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 55, 55), [0, 0, 0, 255]);
}

#[test]
fn sharpens_and_high_passes_compare_each_pixel_against_the_blur_around_it() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);
	let render_square = |effect| render_square_with_effects(vec![effect], 1., 30., 80., size);
	let sharpen = |radius, edges_only| EffectOperation::Sharpen {
		amount: 100.,
		radius,
		threshold: 0.,
		edges_only,
	};

	// A high pass leaves flat colors at middle gray, keeping the coverage, and the colors continue past the edges so the silhouette shows no detail
	let Some(pixels) = render_square(EffectOperation::HighPass { radius: 4. }) else { return };
	for x in [30, 55, 79] {
		let shown = pixel(&pixels, size, x, 55);
		assert!(shown[..3].iter().all(|channel| channel.abs_diff(128) <= 1) && shown[3] == 255, "at {x} the high pass is {shown:?}");
	}
	assert_eq!(pixel(&pixels, size, 29, 55)[3], 0);

	// Sharpening keeps the flat white and sharpens the coverage, which stays hard rather than spreading past the edge
	let Some(pixels) = render_square(sharpen(2., false)) else { return };
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);
	assert_eq!(pixel(&pixels, size, 30, 55), [255; 4]);
	assert_eq!(pixel(&pixels, size, 29, 55)[3], 0);

	// Edges Only, comparing against the four neighbors, leaves the flat inside as it is
	let Some(pixels) = render_square(sharpen(0., true)) else { return };
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);

	// Under a fill, the sharpened result fades by the share of the coverage the fill left
	let Some(pixels) = render_square_with_effects(vec![sharpen(2., false)], 0.5, 30., 80., size) else {
		return;
	};
	assert!(pixel(&pixels, size, 55, 55)[3].abs_diff(128) <= 1, "the faded inside is {:?}", pixel(&pixels, size, 55, 55));
}

#[test]
fn speckle_and_dissolve_scatter_by_their_seeds() {
	use graphic_types::{EffectOperation, NoiseDistribution};

	let size = UVec2::new(64, 64);
	let render_square = |effect| render_square_with_effects(vec![effect], 1., 16., 48., size);
	let speckle = |seed| EffectOperation::Speckle {
		amount: 40.,
		distribution: NoiseDistribution::Uniform,
		monochromatic: false,
		seed,
	};
	let inside = |pixels: &[[u8; 4]]| (16..48).flat_map(|y| (16..48).map(move |x| (x, y))).map(|(x, y)| pixel(pixels, size, x, y)).collect::<Vec<_>>();

	// Noise over white can only darken it, scattering about half the pixels down by up to the amount and keeping the coverage
	let Some(noisy) = render_square(speckle(3)) else { return };
	let pixels = inside(&noisy);
	assert!(pixels.iter().all(|pixel| pixel[3] == 255 && pixel[0] >= 255 - 103), "the noise reaches past the amount");
	let darkened = pixels.iter().filter(|pixel| pixel[0] < 250).count();
	assert!((300..800).contains(&darkened), "{darkened} of 1024 pixels darkened");
	assert_eq!(pixel(&noisy, size, 15, 30)[3], 0, "nothing outside");

	// The same seed gives the same noise, and another seed other noise
	let Some(again) = render_square(speckle(3)) else { return };
	assert!(again == noisy);
	let Some(reseeded) = render_square(speckle(4)) else { return };
	assert!(reseeded != noisy);

	// Monochromatic noise shifts every channel alike
	let Some(gray) = render_square(EffectOperation::Speckle {
		amount: 40.,
		distribution: NoiseDistribution::Gaussian,
		monochromatic: true,
		seed: 1,
	}) else {
		return;
	};
	assert!(inside(&gray).iter().all(|pixel| pixel[0] == pixel[1] && pixel[1] == pixel[2]));

	// Dissolve shows about half the opaque content fully and hides the rest
	let Some(dissolved) = render_square(EffectOperation::Dissolve { opacity: 50., seed: 0 }) else {
		return;
	};
	let pixels = inside(&dissolved);
	assert!(pixels.iter().all(|pixel| pixel[3] == 0 || *pixel == [255; 4]));
	let shown = pixels.iter().filter(|pixel| pixel[3] == 255).count();
	assert!((380..640).contains(&shown), "{shown} of 1024 pixels shown");
}

#[test]
fn motion_blurs_smear_along_their_line_only() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(128, 128);
	let motion_blur = |angle, distance| EffectOperation::MotionBlur { angle, distance, gamma: false };

	// Smeared across by 10, the left edge ramps evenly over the line and a pixel, while the top edge stays hard
	let Some(pixels) = render_square_with_effects(vec![motion_blur(0., 10.)], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);
	let ramp: Vec<u8> = (22..40).map(|x| pixel(&pixels, size, x, 55)[3]).collect();
	assert!(ramp.windows(2).all(|pair| pair[0] <= pair[1]), "the edge ramps up: {ramp:?}");
	assert!(
		pixel(&pixels, size, 25, 55)[3] > 0 && pixel(&pixels, size, 24, 55)[3] == 0,
		"the smear reaches half the line past the edge: {ramp:?}"
	);
	assert!(pixel(&pixels, size, 30, 55)[3].abs_diff(140) < 20, "halfway along the ramp: {ramp:?}");
	assert_eq!(pixel(&pixels, size, 55, 29)[3], 0);
	assert_eq!(pixel(&pixels, size, 55, 30), [255; 4]);

	// Negative distances smear like positive ones, and opposite angles alike
	let Some(negative) = render_square_with_effects(vec![motion_blur(0., -10.)], 1., 30., 80., size) else {
		return;
	};
	assert!(negative == pixels);
	let Some(opposite) = render_square_with_effects(vec![motion_blur(180., 10.)], 1., 30., 80., size) else {
		return;
	};
	assert!(opposite == pixels);
}

#[test]
fn skewed_motion_blurs_move_with_the_contents_origin() {
	use core_types::ATTR_TRANSFORM;
	use core_types::list::{ATTR_APPEARANCE, List};
	use glam::{DMat2, DVec2, IVec2};
	use graphic_types::{Appearance, Coverage, Effect, EffectOperation, Graphic, Vector, stamp_effect};
	use rendering::{Render, RenderParams};
	use vello_gpu::kurbo::Shape;

	// A square around its origin, smeared along a slanted line, then skewed
	let mut square = Vector::item_from_bezpath(&Rect::new(-16., -16., 16., 16.).to_path(0.1));
	square.set_attribute(
		ATTR_APPEARANCE,
		Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(core_types::Color::WHITE))),
	);
	stamp_effect(
		&mut square,
		Effect::new(&EffectOperation::MotionBlur {
			angle: 30.,
			distance: 12.,
			gamma: false,
		}),
	);
	let skew = DAffine2::from_mat2(DMat2::from_cols(DVec2::X, DVec2::new(1.5, 1.)));

	let size = UVec2::new(256, 160);
	let draw_at = |origin: DVec2| {
		let graphic = Graphic::Vector(Box::new(square.clone().with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(origin) * skew)));
		render(size, |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default()))
	};

	let origin = DVec2::new(100., 70.);
	let shift = IVec2::new(7, 3);
	let (Some(before), Some(after)) = (draw_at(origin), draw_at(origin + shift.as_dvec2())) else {
		return;
	};
	let smeared = before.iter().filter(|pixel| (8..248).contains(&pixel[3])).count();
	assert!(smeared > 300, "the blur smears only {smeared} pixels");

	// Its shears are measured from its origin, so the smear moves along with it
	let mut worst = 0;
	for y in 0..size.y - shift.y as u32 {
		for x in 0..size.x - shift.x as u32 {
			let (expected, actual) = (pixel(&before, size, x, y), pixel(&after, size, x + shift.x as u32, y + shift.y as u32));
			worst = worst.max(expected.iter().zip(actual).map(|(&expected, actual)| expected.abs_diff(actual)).max().unwrap_or_default());
		}
	}
	assert!(worst <= 1, "moved by {shift}, the smear differs by up to {worst} levels");
}

#[test]
fn radial_blurs_spin_and_zoom_about_their_center_and_reach_where_the_content_lies() {
	use graphic_types::{EffectOperation, RadialBlurMethod};

	let size = UVec2::new(128, 128);
	let radial_blur = |method, amount, center: glam::DVec2| EffectOperation::RadialBlur {
		method,
		amount,
		transform: DAffine2::from_translation(center),
		gamma: false,
	};

	// Spun about its own middle, the square's middle stays, and its corners sweep past its edges
	let Some(pixels) = render_square_with_effects(vec![radial_blur(RadialBlurMethod::Spin, 30., glam::DVec2::splat(55.))], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);
	assert!(pixel(&pixels, size, 75, 28)[3] > 0, "the spin sweeps the corners past the top edge");
	assert!(pixel(&pixels, size, 31, 31)[3] < 255, "the corners thin out");

	// Spun a quarter turn about the scene's origin, far from the square, it carries the square along an arc well past its bounds, which the effects group reaches
	let Some(pixels) = render_square_with_effects(vec![radial_blur(RadialBlurMethod::Spin, 90., glam::DVec2::ZERO)], 1., 30., 80., size) else {
		return;
	};
	assert!(pixel(&pixels, size, 77, 7)[3] > 0, "the arc reaches up toward the x axis");

	// Zoomed toward its middle, the square spreads out from its edges
	let Some(pixels) = render_square_with_effects(vec![radial_blur(RadialBlurMethod::Zoom, 20., glam::DVec2::splat(55.))], 1., 30., 80., size) else {
		return;
	};
	assert_eq!(pixel(&pixels, size, 55, 55), [255; 4]);
	assert!(pixel(&pixels, size, 29, 55)[3] > 0 && pixel(&pixels, size, 29, 55)[3] < 255, "the zoom spreads the edge");
}

/// A render's pixels, each as its RGBA bytes.
type Pixels = Vec<[u8; 4]>;

/// The renders of a white square from 30 to 80 without effects and with each of `effects`.
fn square_without_and_with(effects: impl IntoIterator<Item = graphic_types::EffectOperation>, size: UVec2) -> Option<(Pixels, Vec<Pixels>)> {
	let plain = render_square_with_effects(Vec::new(), 1., 30., 80., size)?;
	let warped = effects
		.into_iter()
		.map(|effect| render_square_with_effects(vec![effect], 1., 30., 80., size))
		.collect::<Option<Vec<_>>>()?;
	Some((plain, warped))
}

#[test]
fn frame_warps_change_only_what_lies_within_their_ellipse() {
	use graphic_types::EffectOperation;

	// A circle 60 across about the square's middle, which reaches past its sides' middles but not its corners
	let size = UVec2::new(112, 112);
	let transform = DAffine2::from_translation(glam::DVec2::splat(55.)) * DAffine2::from_scale(glam::DVec2::splat(60.));
	let sphere = |cylindrical| EffectOperation::Spherize { amount: 100., cylindrical, transform };
	let warps = [EffectOperation::Twirl { angle: 300., transform }, EffectOperation::Pinch { amount: 100., transform }, sphere(false)];
	let Some((plain, warped)) = square_without_and_with(warps.clone(), size) else { return };

	for (warp, pixels) in warps.iter().zip(&warped) {
		// Past the ellipse, the content stays as it is, and the square's opaque middle stays opaque however it moves within it
		for (x, y) in [(31, 31), (78, 78), (10, 55), (100, 100)] {
			assert_eq!(pixel(pixels, size, x, y), pixel(&plain, size, x, y), "{warp:?} changes ({x}, {y}) past its ellipse");
		}
		assert_eq!(pixel(pixels, size, 55, 55), [255; 4], "{warp:?}");
	}

	// Twirled, the square's sides turn round within the circle, where it crosses them
	let twirled = &warped[0];
	let changed = (0..size.y)
		.flat_map(|y| (0..size.x).map(move |x| (x, y)))
		.filter(|&(x, y)| pixel(twirled, size, x, y) != pixel(&plain, size, x, y))
		.count();
	assert!(changed > 50, "the twirl changes only {changed} pixels");
}

#[test]
fn polar_coordinates_clear_everything_outside_their_square_and_unwrap_across_it() {
	use graphic_types::EffectOperation;

	// A square from 10 to 110, larger than the content from 30 to 80
	let size = UVec2::new(128, 128);
	let transform = DAffine2::from_translation(glam::DVec2::splat(60.)) * DAffine2::from_scale(glam::DVec2::splat(100.));
	let Some((_, warped)) = square_without_and_with([true, false].map(|inverse| EffectOperation::PolarCoordinates { inverse, transform }), size) else {
		return;
	};
	let (unwrapped, wrapped) = (&warped[0], &warped[1]);

	// Unwrapped, the top rows show the square's center, which the content covers, painting far past the content's bounds, and past the square nothing shows
	for x in [12, 20, 60, 100, 108] {
		assert!(pixel(unwrapped, size, x, 13)[3] > 200, "({x}, 13) shows {:?}", pixel(unwrapped, size, x, 13));
	}
	assert_eq!(pixel(unwrapped, size, 5, 5)[3], 0);
	assert_eq!(pixel(unwrapped, size, 120, 60)[3], 0);

	// Wrapped, the center shows the square's top edge, which lies past the content, and the rim its bottom edge
	assert_eq!(pixel(wrapped, size, 60, 60)[3], 0);
	assert_eq!(pixel(wrapped, size, 5, 5)[3], 0);
}

#[test]
fn frame_warps_within_a_collapsed_transform_change_nothing_unless_they_clear_it() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(112, 112);
	let collapsed = DAffine2::from_scale(glam::DVec2::new(100., 0.));
	let warps = [
		EffectOperation::Twirl { angle: 90., transform: collapsed },
		EffectOperation::Pinch { amount: 50., transform: collapsed },
		EffectOperation::PolarCoordinates { inverse: false, transform: collapsed },
	];
	let Some((plain, warped)) = square_without_and_with(warps, size) else { return };
	assert!(warped[0] == plain && warped[1] == plain);
	assert!(warped[2].iter().all(|pixel| pixel[3] == 0), "Polar Coordinates clears everything outside its collapsed square");
}

#[test]
fn gpu_rasters_carry_out_frame_warps_into_their_pixels_growing_to_hold_what_they_paint_past_them() {
	use crate::WgpuPipelineCache;
	use crate::raster_effects::evaluate_raster_effects;
	use crate::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;
	use core_types::ATTR_TRANSFORM;
	use core_types::list::{ATTR_EFFECTS, Item};
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::transform::Footprint;
	use graphic_types::raster_types::Storage;
	use graphic_types::raster_types::{CPU, GPU, Image, Raster};
	use graphic_types::{EffectOperation, Effects};

	let Some(executor) = executor() else { return };
	let pipeline = WgpuPipelineCache::default();
	executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

	// A white image 20 across at (40, 40), unwrapped within a square 60 across about its middle, which reaches 20 past each of its sides
	let uploaded: Raster<GPU> = Raster::new_cpu(Image::new(20, 20, core_types::Color::WHITE)).convert(Footprint::DEFAULT, executor.clone());
	let placement = DAffine2::from_translation(glam::DVec2::splat(40.)) * DAffine2::from_scale(glam::DVec2::splat(20.));
	let unwrap = EffectOperation::PolarCoordinates {
		inverse: true,
		transform: DAffine2::from_translation(glam::DVec2::splat(10.)) * DAffine2::from_scale(glam::DVec2::splat(60.)),
	};
	let item = Item::new_from_element(uploaded)
		.with_attribute(ATTR_TRANSFORM, placement)
		.with_attribute(ATTR_EFFECTS, Effects::from_operations([unwrap]));

	let evaluated = evaluate_raster_effects(item, &pipeline).unwrap();
	let raster = evaluated.element();
	let coverage = raster.coverage();
	// Its coverage is measured in units of the image, 20 across, and the margin reaches as far as the square's corners lie past the image's
	assert!(
		coverage.matrix2.x_axis.x >= 3.,
		"the raster grows to at least its square's width, not {} times the image's",
		coverage.matrix2.x_axis.x
	);

	// The top row of the square shows its center, which the image covers, all the way across, with the square lying as far in from the raster's sides as the margin reaches past its own
	let size = raster.size();
	let cpu: Raster<CPU> = futures::executor::block_on(evaluated.into_element().convert(Footprint::DEFAULT, executor.clone()));
	let inset = (size.x - 20) / 2 - 20;
	let row = inset as usize + 1;
	for x in [inset + 2, size.x / 2, size.x - inset - 3] {
		let color = cpu.data[row * size.x as usize + x as usize];
		assert!(color.a() > 0.8, "({x}, {row}) shows {color:?}");
	}
}

#[test]
fn displacements_kept_within_the_frame_leave_uniform_content_as_it_is() {
	use graphic_types::vector_types::GradientSpread;
	use graphic_types::{EffectOperation, WaveType};

	let size = UVec2::new(112, 112);
	let ripple = |edge_mode| EffectOperation::Ripple { amount: 300., size: 16., edge_mode };
	let wave = |edge_mode| EffectOperation::Wave {
		wave_type: WaveType::Triangle,
		total_generators: 5,
		wavelength_min: 20.,
		wavelength_max: 60.,
		amplitude_min: 4.,
		amplitude_max: 12.,
		horizontal_scale: 100.,
		vertical_scale: 100.,
		edge_mode,
		seed: 3,
	};
	let modes = [GradientSpread::Pad, GradientSpread::Reflect, GradientSpread::Repeat];
	let displacements = modes.into_iter().flat_map(|mode| [ripple(mode), wave(mode)]);
	let Some((plain, displaced)) = square_without_and_with(displacements, size) else { return };

	// The white square reads only within itself, so it stays as it was
	for pixels in &displaced {
		let worst = pixels
			.iter()
			.zip(&plain)
			.map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or_default())
			.max()
			.unwrap_or_default();
		assert!(worst <= 2, "a displacement kept within the frame changes uniform content by {worst} levels");
	}
}

#[test]
fn clear_displacements_move_the_contents_edges_past_its_bounds() {
	use graphic_types::vector_types::GradientSpread;
	use graphic_types::{EffectOperation, WaveType};

	let size = UVec2::new(112, 112);
	let ripple = EffectOperation::Ripple {
		amount: 300.,
		size: 16.,
		edge_mode: GradientSpread::Clear,
	};
	let wave = EffectOperation::Wave {
		wave_type: WaveType::Sine,
		total_generators: 5,
		wavelength_min: 20.,
		wavelength_max: 60.,
		amplitude_min: 4.,
		amplitude_max: 12.,
		horizontal_scale: 100.,
		vertical_scale: 100.,
		edge_mode: GradientSpread::Clear,
		seed: 3,
	};
	let Some((plain, displaced)) = square_without_and_with([ripple, wave], size) else { return };

	for pixels in &displaced {
		// Somewhere past the square's sides the content moves in, and somewhere within them it moves away
		let outside = (0..size.y)
			.flat_map(|y| (0..size.x).map(move |x| (x, y)))
			.filter(|&(x, y)| !(30..80).contains(&x) || !(30..80).contains(&y));
		let painted_outside = outside.filter(|&(x, y)| pixel(pixels, size, x, y)[3] > 128).count();
		let cleared_inside = (30..80).flat_map(|y| (30..80).map(move |x| (x, y))).filter(|&(x, y)| pixel(pixels, size, x, y)[3] < 128).count();
		assert!(painted_outside > 20 && cleared_inside > 20, "{painted_outside} pixels painted outside, {cleared_inside} cleared inside");
		assert_eq!(pixel(pixels, size, 2, 2), pixel(&plain, size, 2, 2));
	}
}

#[test]
fn displacement_maps_move_the_content_by_their_luminance_along_the_angle() {
	use graphic_types::vector_types::GradientSpread;
	use graphic_types::{DisplaceMode, EffectOperation, Graphic};

	let size = UVec2::new(112, 112);
	let displace = |map: core_types::Color, mode, angle| EffectOperation::Displace {
		mode,
		displacement: Graphic::from(map),
		angle,
		distance: 10.,
		x_displacement: Graphic::from(map),
		y_displacement: Graphic::from(map),
		offset: glam::DVec2::new(10., -10.),
		edge_mode: GradientSpread::Clear,
	};
	let effects = [
		displace(core_types::Color::WHITE, DisplaceMode::Angle, 0.),
		displace(core_types::Color::BLACK, DisplaceMode::Angle, 0.),
		displace(core_types::Color::WHITE, DisplaceMode::XAndY, 0.),
	];
	let Some((_, displaced)) = square_without_and_with(effects, size) else { return };

	// A white map moves the square almost 10 right, and a black one 10 left
	let (right, left, right_and_up) = (&displaced[0], &displaced[1], &displaced[2]);
	assert!(pixel(right, size, 87, 55)[3] > 200 && pixel(right, size, 37, 55)[3] < 50, "the square moves right");
	assert!(pixel(left, size, 22, 55)[3] > 200 && pixel(left, size, 72, 55)[3] < 50, "the square moves left");

	// In X and Y mode, the second map moves it by the offset's negative height, up
	assert!(pixel(right_and_up, size, 87, 22)[3] > 200 && pixel(right_and_up, size, 87, 75)[3] < 50, "the square moves right and up");
}

#[test]
fn gpu_rasters_take_their_own_extent_as_the_frame_of_displacements() {
	use crate::WgpuPipelineCache;
	use crate::raster_effects::evaluate_raster_effects;
	use crate::shader_runtime::raster_kernel_runtime::RasterKernelRuntime;
	use core_types::ATTR_TRANSFORM;
	use core_types::list::{ATTR_EFFECTS, Item};
	use core_types::ops::{Convert, ConvertAsync};
	use core_types::transform::Footprint;
	use graphic_types::raster_types::{CPU, GPU, Image, Raster};
	use graphic_types::vector_types::GradientSpread;
	use graphic_types::{EffectOperation, Effects};

	let Some(executor) = executor() else { return };
	let pipeline = WgpuPipelineCache::default();
	executor.pipeline_init::<RasterKernelRuntime>(&pipeline);

	// A white image 40 across, rippled with its edge pixels padding what moves in, which keeps it as it was and grows it none
	let uploaded: Raster<GPU> = Raster::new_cpu(Image::new(40, 40, core_types::Color::WHITE)).convert(Footprint::DEFAULT, executor.clone());
	let ripple = EffectOperation::Ripple {
		amount: 500.,
		size: 16.,
		edge_mode: GradientSpread::Pad,
	};
	let placement = DAffine2::from_translation(glam::DVec2::splat(10.)) * DAffine2::from_scale(glam::DVec2::splat(40.));
	let item = Item::new_from_element(uploaded)
		.with_attribute(ATTR_TRANSFORM, placement)
		.with_attribute(ATTR_EFFECTS, Effects::from_operations([ripple]));

	let evaluated = evaluate_raster_effects(item, &pipeline).unwrap();
	assert_eq!(evaluated.element().size(), UVec2::new(40, 40));
	let cpu: Raster<CPU> = futures::executor::block_on(evaluated.into_element().convert(Footprint::DEFAULT, executor.clone()));
	assert!(cpu.data.iter().all(|color| color.a() > 0.99), "the padded ripple leaves no gaps");
}

#[test]
fn warps_without_bend_leave_their_square_as_it_is_and_clear_all_else() {
	use graphic_types::{EffectOperation, WarpStyle};

	// A square from 20 to 90 holding the content from 30 to 80, and one holding only its middle
	let size = UVec2::new(112, 112);
	let warp = |transform| EffectOperation::Warp {
		style: WarpStyle::Arc,
		bend: 0.,
		horizontal_distortion: 0.,
		vertical_distortion: 0.,
		vertical: false,
		transform,
	};
	let around = DAffine2::from_translation(glam::DVec2::splat(55.)) * DAffine2::from_scale(glam::DVec2::splat(70.));
	let within = DAffine2::from_translation(glam::DVec2::splat(55.)) * DAffine2::from_scale(glam::DVec2::splat(20.));
	let collapsed = DAffine2::from_scale(glam::DVec2::new(100., 0.));
	let Some((plain, warped)) = square_without_and_with([warp(around), warp(within), warp(collapsed)], size) else {
		return;
	};

	let worst = warped[0]
		.iter()
		.zip(&plain)
		.map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or_default())
		.max()
		.unwrap_or_default();
	assert!(worst <= 2, "an unbent warp around the content changes it by {worst} levels");

	// Within the middle square the content stays, and past it the warp clears it
	assert_eq!(pixel(&warped[1], size, 55, 55), [255; 4]);
	assert_eq!(pixel(&warped[1], size, 35, 55)[3], 0);
	assert!(warped[2].iter().all(|pixel| pixel[3] == 0), "a collapsed square clears everything");
}

#[test]
fn warps_bend_the_content_into_their_style_past_its_bounds() {
	use graphic_types::{EffectOperation, WarpStyle};

	// The content's own frame bent into an arc, which lifts its corners past its top and its middle bottom up
	let size = UVec2::new(112, 112);
	let transform = DAffine2::from_translation(glam::DVec2::splat(55.)) * DAffine2::from_scale(glam::DVec2::splat(50.));
	let warp = |style, bend| EffectOperation::Warp {
		style,
		bend,
		horizontal_distortion: 0.,
		vertical_distortion: 0.,
		vertical: false,
		transform,
	};
	let Some((_, warped)) = square_without_and_with([warp(WarpStyle::Arc, 50.), warp(WarpStyle::Flag, 50.)], size) else {
		return;
	};

	// The arc's ends swing out past the square's left and right sides, and its middle stays opaque
	let arc = &warped[0];
	let painted_outside = (0..size.y)
		.flat_map(|y| (0..size.x).map(move |x| (x, y)))
		.filter(|&(x, y)| !(29..81).contains(&x) && pixel(arc, size, x, y)[3] > 128)
		.count();
	assert!(painted_outside > 50, "the arc paints only {painted_outside} pixels past the square");
	assert_eq!(pixel(arc, size, 55, 45), [255; 4]);

	// The flag waves its top and bottom edges up and down
	let flag = &warped[1];
	let column_top = |x: u32| (0..size.y).find(|&y| pixel(flag, size, x, y)[3] > 128);
	let (left, right) = (column_top(40), column_top(70));
	assert!(left.zip(right).is_some_and(|(left, right)| left.abs_diff(right) > 4), "the flag's top lies at {left:?} and {right:?}");
}

/// The square from 30 to 80 drawn by `draw` with `effects`, its frame being its own bounds.
fn render_drawn_square_with_effects(effects: Vec<graphic_types::EffectOperation>, size: UVec2, mut draw: impl FnMut(&mut VelloSceneBuilder)) -> Option<Vec<[u8; 4]>> {
	let square = Rect::new(30., 30., 80., 80.);
	let frame = DAffine2::from_translation(glam::DVec2::splat(30.)) * DAffine2::from_scale(glam::DVec2::splat(50.));
	let effects = graphic_types::Effects::from_operations(effects);
	render(size, |scene| {
		scene.draw_effects(&effects, 1., Some(square), DAffine2::IDENTITY, Some(frame), false, &mut |_, _| {}, &mut draw)
	})
}

#[test]
fn pixelates_fill_each_cell_with_its_average_cut_by_the_contents_edges() {
	use graphic_types::EffectOperation;

	// Red on the left of 57 and blue on its right, broken into cells 10 across from the content's origin
	let size = UVec2::new(112, 112);
	let draw = |scene: &mut VelloSceneBuilder| {
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &Rect::new(30., 30., 57., 80.));
		scene.fill(Fill::NonZero, Affine::IDENTITY, BLUE, None, &Rect::new(57., 30., 80., 80.));
	};
	let pixelate = |cell_size, offset| EffectOperation::Pixelate { cell_size, offset };
	let Some(pixels) = render_drawn_square_with_effects(vec![pixelate(10., glam::DVec2::ZERO)], size, draw) else {
		return;
	};

	// The cell from 50 to 60 mixes them evenly through, while those to either side keep their own
	let mixed = pixel(&pixels, size, 51, 55);
	assert_eq!(mixed, pixel(&pixels, size, 58, 55));
	// Seven tenths of it are red and three blue, averaged as the effects keep their channels, gamma-encoded
	assert!(
		mixed[0].abs_diff(178) <= 2 && mixed[2].abs_diff(76) <= 2 && mixed[3] == 255,
		"the cell mixes red and blue into {mixed:?}"
	);
	assert_eq!(pixel(&pixels, size, 45, 45), [255, 0, 0, 255]);
	assert_eq!(pixel(&pixels, size, 65, 65), [0, 0, 255, 255]);

	// Past the content's edges nothing is painted, and an offset moves the grid
	assert_eq!(pixel(&pixels, size, 25, 55)[3], 0);
	let Some(shifted) = render_drawn_square_with_effects(vec![pixelate(10., glam::DVec2::new(5., 0.))], size, draw) else {
		return;
	};
	assert_eq!(pixel(&shifted, size, 56, 55), pixel(&shifted, size, 63, 55));
	assert_ne!(pixel(&shifted, size, 56, 55), pixel(&shifted, size, 51, 55));
}

#[test]
fn color_halftones_print_dots_as_dark_as_each_channel() {
	use graphic_types::EffectOperation;

	let size = UVec2::new(112, 112);
	let fill_with = |color: Color| {
		move |scene: &mut VelloSceneBuilder| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, color, None, &Rect::new(30., 30., 80., 80.));
		}
	};
	let halftone = |radius| EffectOperation::ColorHalftone {
		radius,
		red_angle: 108.,
		green_angle: 162.,
		blue_angle: 90.,
		offset: glam::DVec2::ZERO,
		phase: 0.,
	};

	// White prints no ink, and black inks the whole ground
	let Some(white) = render_drawn_square_with_effects(vec![halftone(4.)], size, fill_with(Color::WHITE)) else {
		return;
	};
	assert!((30..80).all(|x| pixel(&white, size, x, 55) == [255; 4]), "white stays white");
	let Some(black) = render_drawn_square_with_effects(vec![halftone(4.)], size, fill_with(Color::BLACK)) else {
		return;
	};
	let black_mean = (34..76).map(|x| pixel(&black, size, x, 55)[0] as f64).sum::<f64>() / 42.;
	assert!(black_mean < 40., "black inks nearly all of it, leaving {black_mean} on average");

	// Middle gray prints dots of ink with white between them, darker on average than white and lighter than black
	let Some(gray) = render_drawn_square_with_effects(vec![halftone(4.)], size, fill_with(Color::from_rgb8(128, 128, 128))) else {
		return;
	};
	let reds: Vec<u8> = (32..78).flat_map(|y| (32..78).map(move |x| (x, y))).map(|(x, y)| pixel(&gray, size, x, y)[0]).collect();
	let (darkest, lightest) = (reds.iter().min().copied().unwrap_or_default(), reds.iter().max().copied().unwrap_or_default());
	let mean = reds.iter().map(|&red| red as f64).sum::<f64>() / reds.len() as f64;
	assert!(darkest < 40 && lightest > 215, "the dots range from {darkest} to {lightest}");
	assert!((60. ..200.).contains(&mean), "they average {mean}");

	// Dots too close together to print show the tone they'd average to
	let Some(tone) = render_drawn_square_with_effects(vec![halftone(0.5)], size, fill_with(Color::from_rgb8(128, 128, 128))) else {
		return;
	};
	assert_eq!(pixel(&tone, size, 50, 50), pixel(&tone, size, 61, 67));
}

/// Straight 8-bit gamma-encoded channels premultiplied, as the CPU's layer blending takes them.
fn premultiplied_levels([red, green, blue, alpha]: [u8; 4]) -> [f32; 4] {
	let alpha = alpha as f32 / 255.;
	[red as f32 / 255. * alpha, green as f32 / 255. * alpha, blue as f32 / 255. * alpha, alpha]
}

/// A premultiplied pixel as straight 8-bit levels, unrounded.
fn straight_levels([red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
	let unpremultiplied = |channel: f32| if alpha > 0. { channel / alpha * 255. } else { 0. };
	[unpremultiplied(red), unpremultiplied(green), unpremultiplied(blue), alpha * 255.]
}

#[test]
fn layers_in_modes_vello_lacks_blend_onto_what_lies_beneath_as_on_the_cpu() {
	use core_types::blending::BlendMode;
	use raster_kernels::layer_blending::blend_layer_pixel;

	let size = UVec2::new(64, 32);
	let opaque_backdrop = [51, 153, 115, 255];
	let translucent_backdrop = [217, 26, 128, 128];
	let layer = [217, 77, 153, 191];
	let color = |[red, green, blue, alpha]: [u8; 4]| Color::from_rgba8(red, green, blue, alpha);

	let reading = BlendMode::list().into_iter().flatten().copied().filter(BlendMode::reads_backdrop).map(|blend_mode| (blend_mode, 1.));
	let below_full_fill = [BlendMode::ColorDodge, BlendMode::ColorBurn, BlendMode::LinearDodge, BlendMode::HardMix].map(|blend_mode| (blend_mode, 0.4));
	for (blend_mode, fill) in reading.chain(below_full_fill) {
		// An opaque backdrop on the left, a translucent one on the right, and the layer over both
		let Some(pixels) = render(size, |scene| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, color(opaque_backdrop), None, &Rect::new(0., 0., 32., 32.));
			scene.fill(Fill::NonZero, Affine::IDENTITY, color(translucent_backdrop), None, &Rect::new(32., 0., 64., 32.));
			scene.push_blend_layer(blend_mode, fill, 1., Some((Affine::IDENTITY, &Rect::new(0., 0., 64., 32.))));
			scene.fill(Fill::NonZero, Affine::IDENTITY, color(layer), None, &Rect::new(8., 8., 56., 24.));
			scene.pop_layer();
		}) else {
			return;
		};

		for (backdrop, x) in [(opaque_backdrop, 16), (translucent_backdrop, 48)] {
			let expected = straight_levels(blend_layer_pixel(premultiplied_levels(layer), premultiplied_levels(backdrop), blend_mode, fill));
			let rendered = pixel(&pixels, size, x, 16);
			for channel in 0..4 {
				assert!(
					(rendered[channel] as f32 - expected[channel]).abs() <= 3.,
					"{blend_mode} at fill {fill} over {backdrop:?}: {rendered:?} rather than {expected:?}"
				);
			}
		}
	}
}

#[test]
fn layers_in_modes_vello_lacks_draw_normally_where_nothing_beneath_can_be_read() {
	use core_types::blending::BlendMode;

	let size = UVec2::new(16, 16);
	let square = Rect::new(0., 0., 16., 16.);

	// Inside an isolated layer of Vello's own, a Linear Dodge layer draws normally, faded by the fill it would otherwise move toward black
	let Some(pixels) = render(size, |scene| {
		scene.fill(Fill::NonZero, Affine::IDENTITY, BLUE, None, &square);
		scene.push_layer(Fill::NonZero, peniko::Mix::Multiply, 1., Affine::IDENTITY, &square);
		scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &square);
		scene.push_blend_layer(BlendMode::LinearDodge, 0.5, 1., Some((Affine::IDENTITY, &square)));
		scene.fill(Fill::NonZero, Affine::IDENTITY, RED, None, &square);
		scene.pop_layer();
		scene.pop_layer();
	}) else {
		return;
	};

	// Half the red over the white, multiplied onto the blue, where adding it to the white would leave the blue whole
	let [red, green, blue, alpha] = pixel(&pixels, size, 8, 8);
	assert!(red == 0 && green == 0 && blue.abs_diff(128) <= 2 && alpha == 255, "{:?}", [red, green, blue, alpha]);
}

#[test]
fn shadows_in_modes_vello_lacks_blend_onto_what_lies_beneath() {
	use core_types::blending::BlendMode;

	// A gray backdrop with a white square casting a hard Linear Burn shadow of half gray down and to the right
	let size = UVec2::new(64, 64);
	let gray = core_types::Color::from_rgbaf32_unchecked(0.5, 0.5, 0.5, 1.);
	let mut shadow = drop_shadow(gray, glam::DVec2::splat(16.), 0., 0.);
	if let graphic_types::EffectOperation::DropShadow { blend_mode, .. } = &mut shadow {
		*blend_mode = BlendMode::LinearBurn;
	}
	let effects = graphic_types::Effects::from_operations([shadow]);
	let square = Rect::new(8., 8., 32., 32.);
	let backdrop = Color::from_rgb8(153, 153, 153);
	let Some(pixels) = render(size, |scene| {
		scene.fill(Fill::NonZero, Affine::IDENTITY, backdrop, None, &Rect::new(0., 0., 64., 64.));
		scene.draw_effects(&effects, 1., Some(square), DAffine2::IDENTITY, None, false, &mut |_, _| {}, &mut |scene| {
			scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &square)
		});
	}) else {
		return;
	};

	// Linear Burn of the backdrop by the shadow's gray, which normal compositing would leave lighter
	let expected = (153. / 255. + 188. / 255. - 1.) * 255.;
	let shaded = pixel(&pixels, size, 44, 44);
	assert!((shaded[0] as f32 - expected).abs() <= 3., "{shaded:?} rather than {expected}");
}

#[test]
fn a_clipping_base_clips_by_its_blur_but_not_by_its_shadow() {
	use core_types::list::{Item, List};
	use core_types::{ATTR_CLIPPING_MASK, ATTR_OPACITY_FILL, Color as GraphicColor};
	use graphic_types::{Appearance, Coverage, Effect, EffectOperation, Graphic, Vector, stamp_effect};
	use rendering::{Render, RenderParams};
	use vello_gpu::kurbo::Shape;

	let size = UVec2::new(128, 128);
	let square = |color: GraphicColor, rect: Rect| {
		let mut item = Vector::item_from_bezpath(&rect.to_path(0.1));
		item.set_attribute(
			core_types::list::ATTR_APPEARANCE,
			Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(color))),
		);
		item
	};

	// A white base its fill hides, with a red square twice its size clipped to it, as siblings in a list of vectors and as layers of a stack
	let render_clipped = |effect: &EffectOperation, as_layers: bool| {
		let mut base = square(GraphicColor::WHITE, Rect::new(40., 40., 80., 80.)).with_attribute(ATTR_OPACITY_FILL, 0.);
		stamp_effect(&mut base, Effect::new(effect));
		let clipped = square(GraphicColor::RED, Rect::new(20., 20., 100., 100.)).with_attribute(ATTR_CLIPPING_MASK, true);

		let graphic = match as_layers {
			true => {
				let layer = |item: Item<Vector>| Item::new_from_element(Graphic::VectorList(List::new_from_item(item)));
				Graphic::GraphicList([layer(base), layer(clipped)].into_iter().collect())
			}
			false => Graphic::VectorList([base, clipped].into_iter().collect()),
		};
		render(size, |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default()))
	};

	let blur = EffectOperation::Blur {
		radius_mask: Graphic::default(),
		radius: 4.,
		box_blur: false,
		gamma: false,
	};
	let shadow = drop_shadow(GraphicColor::BLACK, glam::DVec2::new(10., 10.), 0., 0.);
	for (name, as_layers) in [("vectors", false), ("layers", true)] {
		let Some(pixels) = render_clipped(&blur, as_layers) else { return };
		assert_eq!(
			pixel(&pixels, size, 60, 60),
			[255, 0, 0, 255],
			"{name}: the clipped square shows fully within the base, unfaded by its fill"
		);
		let past_edge = pixel(&pixels, size, 82, 60);
		assert!(past_edge[0] > 200 && past_edge[3] > 0, "{name}: and past its edge, where its blur reaches: {past_edge:?}");

		let Some(pixels) = render_clipped(&shadow, as_layers) else { return };
		assert_eq!(pixel(&pixels, size, 60, 60), [255, 0, 0, 255], "{name}: the clipped square shows fully within the base");
		assert_eq!(pixel(&pixels, size, 85, 85), [0, 0, 0, 255], "{name}: but not over the shadow the base casts");
	}
}

#[test]
fn endless_layers_clip_to_the_shape_beneath_them() {
	use core_types::list::{ATTR_APPEARANCE, Item, List};
	use core_types::{ATTR_CLIPPING_MASK, Color as GraphicColor};
	use graphic_types::vector_types::gradient::Gradient;
	use graphic_types::{Appearance, Coverage, Graphic, Vector};
	use rendering::{Render, RenderParams};
	use vello_gpu::kurbo::Shape;

	let size = UVec2::new(128, 128);
	let mut square = Vector::item_from_bezpath(&Rect::new(30., 30., 80., 80.).to_path(0.1));
	square.set_attribute(
		ATTR_APPEARANCE,
		Appearance::new_single(Coverage::new_fill(), Graphic::ColorList(List::new_from_element(GraphicColor::WHITE))),
	);
	let base = Item::new_from_element(Graphic::VectorList(List::new_from_item(square)));

	// Layers of a color and a gradient, each clipped to a square beneath it
	let layers = [
		("color", Graphic::from(Item::new_from_element(GraphicColor::RED).with_attribute(ATTR_CLIPPING_MASK, true))),
		(
			"gradient",
			Graphic::from(Item::new_from_element(Gradient::from(vec![GraphicColor::RED, GraphicColor::BLUE])).with_attribute(ATTR_CLIPPING_MASK, true)),
		),
	];
	for (name, layer) in layers {
		let graphic = Graphic::GraphicList([base.clone(), Item::new_from_element(layer)].into_iter().collect());
		let Some(pixels) = render(size, |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default())) else {
			return;
		};

		assert_eq!(pixel(&pixels, size, 55, 55)[3], 255, "{name}: the layer shows within the square");
		for (x, y) in [(10, 10), (100, 55), (55, 100), (120, 120)] {
			assert_eq!(pixel(&pixels, size, x, y)[3], 0, "{name}: the layer is clipped away at ({x}, {y}), past the square");
		}
	}
}

#[test]
fn a_wide_bevel_is_lit_smoothly_across_its_slope() {
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use glam::DVec2;
	use graphic_types::{BevelDirection, BevelStyle, EffectOperation};

	// So wide that the blur softening its height runs on the image halved several times, whose slope the light follows
	let bevel = EffectOperation::BevelAndEmboss {
		style: BevelStyle::InnerBevel,
		technique: Default::default(),
		depth: 100.,
		direction: BevelDirection::Up,
		size: 400.,
		soften: 0.,
		angle: 120.,
		altitude: 30.,
		highlight_color: GraphicColor::WHITE,
		highlight_blend_mode: BlendMode::Normal,
		shadow_color: GraphicColor::BLACK,
		shadow_blend_mode: BlendMode::Normal,
		texture: Default::default(),
		texture_depth: 100.,
		slope_range: 100.,
		gloss_antialiased: false,
		slope_antialiased: false,
		gloss_contour: Default::default(),
		slope_contour: Default::default(),
	};
	let size = UVec2::new(800, 800);
	let zoom = 1.14;
	let view = DAffine2::from_translation(DVec2::splat(400. - 300. * zoom)) * DAffine2::from_scale(DVec2::splat(zoom));

	for (name, effects) in [("alone", vec![bevel.clone()]), ("after a wide glow", vec![outer_glow(GraphicColor::RED, 0., 400.), bevel])] {
		let Some(pixels) = render_square_with_effects_in_view(effects, 1., 0., 600., size, view) else {
			return;
		};

		// Across the shadowed slope, the light changes smoothly from pixel to pixel rather than stepping at the halved image's texels
		for y in [450, 550, 650] {
			let row: Vec<i32> = (450..700).map(|x| pixel(&pixels, size, x, y)[0] as i32).collect();
			let roughest = row.windows(3).map(|three| (three[0] - 2 * three[1] + three[2]).abs()).max().unwrap();
			assert!(roughest <= 2, "the bevel {name} is lit in steps along row {y}: {row:?}");
		}
	}
}

#[test]
fn wide_effects_lit_or_reshaped_by_their_slope_change_smoothly() {
	use core_types::Color as GraphicColor;
	use core_types::blending::BlendMode;
	use core_types::transfer_curve::TransferCurve;
	use glam::DVec2;
	use graphic_types::{BevelDirection, BevelStyle, BevelTechnique, EffectOperation, GlowSource, GlowTechnique};

	// Wide enough that the blurs softening their fields run on the image halved, and that their fields are cast over coarser pixels when zoomed in,
	// while a contour rising and falling steeply across their strength shows how smoothly that changes
	let size = 200.;
	let hump = TransferCurve::new(vec![DVec2::new(0., 0.), DVec2::new(0.5, 1.), DVec2::new(1., 0.)]);
	let contoured = |mut operation: EffectOperation| {
		match &mut operation {
			EffectOperation::DropShadow { contour, .. }
			| EffectOperation::InnerShadow { contour, .. }
			| EffectOperation::OuterGlow { contour, .. }
			| EffectOperation::InnerGlow { contour, .. }
			| EffectOperation::Satin { contour, .. } => *contour = hump.clone(),
			_ => unreachable!(),
		}
		operation
	};
	let bevel = |style, technique| EffectOperation::BevelAndEmboss {
		style,
		technique,
		depth: 100.,
		direction: BevelDirection::Up,
		size,
		soften: 0.,
		angle: 120.,
		altitude: 30.,
		highlight_color: GraphicColor::WHITE,
		highlight_blend_mode: BlendMode::Normal,
		shadow_color: GraphicColor::BLACK,
		shadow_blend_mode: BlendMode::Normal,
		texture: Default::default(),
		texture_depth: 100.,
		slope_range: 100.,
		gloss_antialiased: false,
		slope_antialiased: false,
		gloss_contour: Default::default(),
		slope_contour: Default::default(),
	};
	let mut precise_glow = contoured(outer_glow(GraphicColor::RED, 0., size));
	if let EffectOperation::OuterGlow { technique, .. } = &mut precise_glow {
		*technique = GlowTechnique::Precise;
	}
	let black = GraphicColor::BLACK;
	let effects = [
		("a smooth inner bevel", bevel(BevelStyle::InnerBevel, BevelTechnique::Smooth)),
		("a smooth outer bevel", bevel(BevelStyle::OuterBevel, BevelTechnique::Smooth)),
		("a smooth emboss", bevel(BevelStyle::Emboss, BevelTechnique::Smooth)),
		("a smooth pillow emboss", bevel(BevelStyle::PillowEmboss, BevelTechnique::Smooth)),
		("a hard chisel bevel", bevel(BevelStyle::InnerBevel, BevelTechnique::ChiselHard)),
		("a soft chisel emboss", bevel(BevelStyle::Emboss, BevelTechnique::ChiselSoft)),
		("a contoured drop shadow", contoured(drop_shadow(black, DVec2::new(20., 20.), size, 0.))),
		("a contoured inner shadow", contoured(inner_shadow(black, DVec2::new(20., 20.), size, 0.))),
		("a contoured softer outer glow", contoured(outer_glow(GraphicColor::RED, 0., size))),
		("a contoured precise outer glow", precise_glow),
		("a contoured inner glow", contoured(inner_glow(black, GlowSource::Edge, 0., size))),
		("a contoured satin", contoured(satin(black, DVec2::new(40., 20.), size, false))),
	];

	// The square spans 0 to 400. At 100% it lies in the middle of the view, and at 800% its left edge crosses the view's middle,
	// so either side of the edge is sampled along the rows, keeping clear of the edge itself and of the square's corners
	let view_size = UVec2::new(1000, 1000);
	let views = [
		(1., DAffine2::from_translation(DVec2::splat(300.)), [(10, 292), (308, 692), (708, 990)]),
		(8., DAffine2::from_translation(DVec2::new(500., 500. - 200. * 8.)) * DAffine2::from_scale(DVec2::splat(8.)), [(10, 492), (508, 990), (508, 990)]),
	];

	let mut failures = Vec::new();
	for (name, effect) in &effects {
		for (zoom, view, spans) in &views {
			let Some(pixels) = render_square_with_effects_in_view(vec![effect.clone()], 1., 0., 400., view_size, *view) else {
				return;
			};

			// How many pixels along the rows bend sharply from their neighbors in any channel, as they do at every coarse texel when they change in steps
			let (mut rough, mut total) = (0, 0);
			for y in [420, 500, 580] {
				for &(start, end) in spans {
					let row: Vec<[u8; 4]> = (start..end).map(|x| pixel(&pixels, view_size, x, y)).collect();
					for three in row.windows(3) {
						let bend = (0..4).map(|channel| (three[0][channel] as i32 - 2 * three[1][channel] as i32 + three[2][channel] as i32).abs()).max().unwrap();
						rough += (bend > 2) as usize;
						total += 1;
					}
				}
			}
			if rough * 100 > total {
				failures.push(format!("{name} at zoom {zoom} bends sharply at {rough} of {total} pixels"));
			}
		}
	}
	assert!(failures.is_empty(), "{failures:#?}");
}
