//! The kernels of the effects that resample the content from elsewhere than nearby, like blurs along lines and arcs,
//! on the content's premultiplied image, as the effects' passes work with it. Their shared helpers in `wgsl/resample.wgsl` read the input past its edges as transparency.

use crate::{Lut1d, RasterKernel, Wgsl, gpu_params};
use core_types::Color;
use glam::{DAffine2, DVec2};
use graphic_types::resampling::{DISPLACEMENT_NEUTRAL_LEVEL, DisplacementField, EffectFrame, FrameWarp, MotionBlurShear, RadialBlur, RadialBlurMethod, WarpGrid, WaveType};
use graphic_types::vector_types::GradientSpread;

/// A resampling kernel's source preceded by the helpers the resampling passes share.
fn with_resampling(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/resample.wgsl"))
}

gpu_params! {
	/// One of the three passes of a motion blur (see [`MotionBlurShear`]): the shear for `stage` 0, the box along the line for 1, and the shear back for 2.
	#[derive(Clone)]
	pub struct MotionBlurPass {
		pub stage: u32,
		pub vertical: bool,
		pub slope: f32,
		pub phase: f32,
		pub box_start: f32,
		pub box_end: f32,
		pub stride: f32,
	}
}

impl MotionBlurPass {
	/// The three passes of the motion blur the `shear` describes, in order.
	pub fn passes(shear: &MotionBlurShear) -> [Self; 3] {
		let [box_start, box_end] = shear.box_span();
		[0, 1, 2].map(|stage| Self {
			stage,
			vertical: shear.vertical,
			slope: shear.slope as f32,
			phase: shear.phase as f32,
			box_start: box_start as f32,
			box_end: box_end as f32,
			stride: shear.stride() as f32,
		})
	}
}

impl RasterKernel for MotionBlurPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_resampling(include_str!("wgsl/resample_motion.wgsl")))
	}
}

gpu_params! {
	/// A radial blur along arcs about its center, or along lines through it for a `zoom`, spanning its `extent`, sampled up to `texels_per_length` texels per unit of its circle's space.
	/// `to_circle` carries texel positions into the circle's space measured from its center, and `from_circle` carries them back, each as the columns of an affine map.
	#[derive(Clone)]
	pub struct RadialBlurPass {
		pub extent: f32,
		pub zoom: bool,
		pub texels_per_length: f32,
		pub to_circle: [f32; 6],
		pub from_circle: [f32; 6],
	}
}

impl RadialBlurPass {
	/// The pass of the radial `blur`, with `effect_to_pixels` placing its effect space on the texels.
	pub fn new(blur: &RadialBlur, effect_to_pixels: DAffine2) -> Self {
		// The maps are placed here in double precision, since positions can lie far from the effect space's origin
		let circle_to_pixels = effect_to_pixels * blur.transform;
		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt() * blur.longest_stretch();

		Self {
			extent: blur.extent as f32,
			zoom: blur.method == RadialBlurMethod::Zoom,
			texels_per_length: pixels_per_length as f32,
			to_circle: circle_to_pixels.inverse().to_cols_array().map(|value| value as f32),
			from_circle: circle_to_pixels.to_cols_array().map(|value| value as f32),
		}
	}
}

impl RasterKernel for RadialBlurPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_resampling(include_str!("wgsl/resample_radial.wgsl")))
	}
}

/// A resampling kernel's source preceded by the helpers the resampling passes share and those of the passes acting relative to a frame.
fn with_frame(kernel: &str) -> String {
	with_resampling(&format!("{}\n{kernel}", include_str!("wgsl/resample_frame.wgsl")))
}

/// The columns of an affine map, in single precision.
fn columns(transform: DAffine2) -> [f32; 6] {
	transform.to_cols_array().map(|value| value as f32)
}

gpu_params! {
	/// A warp within its frame (see [`FrameWarp`]): `kind` 0 for Twirl, 1 Pinch, 2 Spherize, and 3 Polar Coordinates, with its settings in `setting` and `mode`.
	/// `texels_to_local` and `local_to_texels` carry texel positions into the frame's local space and back, each as the columns of an affine map, and `half_size` is half its size there.
	/// A texel reaches `texel_extent` along the frame's sides, and half of one spans `half_texel`.
	#[derive(Clone)]
	pub struct FrameWarpPass {
		pub kind: u32,
		pub setting: f32,
		pub mode: f32,
		pub texels_to_local: [f32; 6],
		pub local_to_texels: [f32; 6],
		pub half_size: [f32; 2],
		pub half_texel: [f32; 2],
		pub texel_extent: [f32; 2],
	}
}

impl FrameWarpPass {
	/// The pass of the `warp` within its `frame`, placed in the texels.
	pub fn new(warp: &FrameWarp, frame: &EffectFrame) -> Self {
		let [kind, setting, mode] = warp.shader_parameters();
		Self {
			kind: kind as u32,
			setting,
			mode,
			texels_to_local: columns(frame.pixels_to_local()),
			local_to_texels: columns(frame.local_to_pixels()),
			half_size: (frame.size / 2.).as_vec2().to_array(),
			half_texel: frame.half_pixel().as_vec2().to_array(),
			texel_extent: frame.pixel_extent().as_vec2().to_array(),
		}
	}
}

impl RasterKernel for FrameWarpPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_frame(include_str!("wgsl/resample_frame_warp.wgsl")))
	}
}

gpu_params! {
	/// A displacement relative to the content's frame (see [`DisplacementField`] and [`graphic_types::EffectOperation::displacement_maps`]), reading past the frame by its `edge_mode` (0 pad, 1 reflect, 2 repeat, 3 clear).
	/// With `field` 0, it moves each texel by the displacement maps (inputs 1, and 2 if `maps` is 2) drawn over the same pixels, each level of a map's luminance past the neutral one moving the source `first` or `second` units of the frame's local space.
	/// With `field` 1, a ripple sums the `count` plane waves in `waves` (each its direction, frequency, and phase), each moving points `strength` at most, and with 2, a wave sums the `count` generators in `waves`
	/// (each its wavelength, amplitude, and phases across and down) of the `wave_type` (0 sine, 1 triangle, 2 square), scaled by `scale`.
	/// The frame is placed as in [`FrameWarpPass`].
	#[derive(Clone)]
	pub struct DisplacePass {
		pub field: u32,
		pub edge_mode: u32,
		pub maps: u32,
		pub count: u32,
		pub wave_type: u32,
		pub strength: f32,
		pub first: [f32; 2],
		pub second: [f32; 2],
		pub scale: [f32; 2],
		pub texels_to_local: [f32; 6],
		pub local_to_texels: [f32; 6],
		pub half_size: [f32; 2],
		pub half_texel: [f32; 2],
		pub texel_extent: [f32; 2],
		pub waves: Lut1d,
	}
}

impl DisplacePass {
	fn new(frame: &EffectFrame, edge_mode: GradientSpread) -> Self {
		// The code the shader knows the edge mode by
		let edge_mode = match edge_mode {
			GradientSpread::Pad => 0,
			GradientSpread::Reflect => 1,
			GradientSpread::Repeat => 2,
			GradientSpread::Clear => 3,
		};
		Self {
			field: 0,
			edge_mode,
			maps: 0,
			count: 0,
			wave_type: 0,
			strength: 0.,
			first: [0.; 2],
			second: [0.; 2],
			scale: [0.; 2],
			texels_to_local: columns(frame.pixels_to_local()),
			local_to_texels: columns(frame.local_to_pixels()),
			half_size: (frame.size / 2.).as_vec2().to_array(),
			half_texel: frame.half_pixel().as_vec2().to_array(),
			texel_extent: frame.pixel_extent().as_vec2().to_array(),
			waves: Lut1d(vec![Color::TRANSPARENT]),
		}
	}

	/// The pass moving the content by the maps drawn over the same pixels, each with how far it moves the content where its amount is 1, in the `frame`'s local space.
	pub fn maps(movements: &[DVec2], frame: &EffectFrame, edge_mode: GradientSpread) -> Self {
		// How far the source lies from each texel for each level of a map's luminance past the neutral one
		let per_level = |movement: Option<&DVec2>| movement.map_or([0.; 2], |movement| (-*movement / DISPLACEMENT_NEUTRAL_LEVEL).as_vec2().to_array());
		Self {
			maps: movements.len().min(2) as u32,
			first: per_level(movements.first()),
			second: per_level(movements.get(1)),
			..Self::new(frame, edge_mode)
		}
	}

	/// The pass moving the content by the procedural `field`, measured from the content's origin in the `frame`.
	pub fn field(field: &DisplacementField, frame: &EffectFrame, edge_mode: GradientSpread) -> Self {
		let entry = |values: [f64; 4]| Color::from_rgbaf32_unchecked(values[0] as f32, values[1] as f32, values[2] as f32, values[3] as f32);
		match *field {
			DisplacementField::Ripple { wavelength, amplitude } => {
				let waves: Vec<Color> = DisplacementField::ripple_waves(wavelength, frame.origin)
					.map(|(direction, frequency, phase)| entry([direction.x, direction.y, frequency, phase]))
					.collect();
				Self {
					field: 1,
					count: waves.len() as u32,
					strength: DisplacementField::ripple_wave_amplitude(amplitude) as f32,
					waves: Lut1d(waves),
					..Self::new(frame, edge_mode)
				}
			}
			DisplacementField::Wave {
				wave_type,
				total_generators,
				wavelength,
				amplitude,
				scale,
				seed,
			} => {
				let generators: Vec<Color> = DisplacementField::wave_generators(seed, total_generators, wavelength, amplitude, frame.origin)
					.map(|(wavelength, amplitude, [across, down])| entry([wavelength as f64, amplitude as f64, across, down]))
					.collect();
				let wave_type = match wave_type {
					WaveType::Sine => 0,
					WaveType::Triangle => 1,
					WaveType::Square => 2,
				};
				Self {
					field: 2,
					count: generators.len() as u32,
					wave_type,
					scale: scale.as_vec2().to_array(),
					waves: if generators.is_empty() { Lut1d(vec![Color::TRANSPARENT]) } else { Lut1d(generators) },
					..Self::new(frame, edge_mode)
				}
			}
		}
	}
}

impl RasterKernel for DisplacePass {
	const INPUTS: usize = 3;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_frame(include_str!("wgsl/resample_displace.wgsl")))
	}
}

gpu_params! {
	/// A Warp carrying the content within its square through its patch (see [`WarpGrid`]), clearing all else. `controls` holds the patch's control points in texels, row by row,
	/// `cells` how many cells across and down its grid spans, with each cell's bounds in `bounds` and the whole patch's in `hull`, and `orientation` the sign the patch turns by where it isn't turned over.
	/// The content is read where `source` (the columns of an affine map) places the parameters, from the texels the square, placed as in [`FrameWarpPass`], covers.
	#[derive(Clone)]
	pub struct WarpPass {
		pub orientation: f32,
		pub cells: [u32; 2],
		pub hull: [f32; 4],
		pub source: [f32; 6],
		pub texels_to_local: [f32; 6],
		pub local_to_texels: [f32; 6],
		pub half_size: [f32; 2],
		pub half_texel: [f32; 2],
		pub texel_extent: [f32; 2],
		pub controls: Lut1d,
		pub bounds: Lut1d,
	}
}

impl WarpPass {
	/// The pass of the Warp's `grid` within its `square`, both placed in the texels.
	pub fn new(grid: &WarpGrid, square: &EffectFrame) -> Self {
		let entry = |values: [f64; 4]| Color::from_rgbaf32_unchecked(values[0] as f32, values[1] as f32, values[2] as f32, values[3] as f32);
		let [hull_min, hull_max] = grid.hull;
		Self {
			orientation: square.to_pixels.matrix2.determinant().signum() as f32,
			cells: grid.cells,
			hull: [hull_min.x, hull_min.y, hull_max.x, hull_max.y].map(|value| value as f32),
			source: columns(square.to_pixels),
			texels_to_local: columns(square.pixels_to_local()),
			local_to_texels: columns(square.local_to_pixels()),
			half_size: (square.size / 2.).as_vec2().to_array(),
			half_texel: square.half_pixel().as_vec2().to_array(),
			texel_extent: square.pixel_extent().as_vec2().to_array(),
			controls: Lut1d(grid.patch.0.iter().flatten().map(|point| entry([point.x, point.y, 0., 0.])).collect()),
			bounds: Lut1d(grid.bounds.iter().map(|[min, max]| entry([min.x, min.y, max.x, max.y])).collect()),
		}
	}
}

impl RasterKernel for WarpPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_frame(include_str!("wgsl/resample_warp.wgsl")))
	}
}
