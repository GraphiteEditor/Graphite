//! The kernels of the effects that resample the content from elsewhere than nearby, like blurs along lines and arcs,
//! on the content's premultiplied image, as the effects' passes work with it. Their shared helpers in `wgsl/resample.wgsl` read the input past its edges as transparency.

use crate::{Lut1d, RasterKernel, Wgsl, gpu_params};
use core_types::Color;
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::resampling::{
	DISPLACEMENT_NEUTRAL_LEVEL, DisplacementField, EffectFrame, FrameWarp, HALFTONE_BOX_NUDGE, HalftoneScreen, MAX_RADIAL_SAMPLES, MotionBlurShear, PIXELATE_TIE_NUDGE, RADIAL_SAMPLES_PER_PIXEL,
	RadialBlur, RadialBlurMethod, WarpGrid, WaveType, tie_nudge,
};
use graphic_types::vector_types::GradientSpread;

/// A resampling kernel's source preceded by the helpers the resampling passes share.
fn with_resampling(kernel: &str) -> String {
	format!("{}\n{kernel}", include_str!("wgsl/resample.wgsl"))
}

/// The fewest whole samples a motion blur's box takes along its line before it reads them in runs (see [`MotionBlurRuns`]).
pub const MIN_MOTION_BLUR_RUN_SAMPLES: i64 = 64;

/// A motion blur's kernel source preceded by the helpers the resampling passes share and those following its line.
fn with_motion_line(kernel: &str) -> String {
	with_resampling(&format!("{}\n{kernel}", include_str!("wgsl/resample_motion_line.wgsl")))
}

gpu_params! {
	/// One of the three passes of a motion blur (see [`MotionBlurShear`]): the shear for `stage` 0, the box along the line for 1, and the shear back for 2,
	/// or for 3, the averages of runs of `run` samples along the line that a long box reads in place of its own (see [`MotionBlurRuns`]).
	#[derive(Clone)]
	pub struct MotionBlurPass {
		pub stage: u32,
		pub vertical: bool,
		pub slope: f32,
		pub phase: f32,
		pub box_start: f32,
		pub box_end: f32,
		pub stride: f32,
		pub run: u32,
	}
}

impl MotionBlurPass {
	/// The three passes of the motion blur the `shear` describes, in order.
	pub fn passes(shear: &MotionBlurShear) -> [Self; 3] {
		[0, 1, 2].map(|stage| Self::stage(shear, stage, 0))
	}

	/// The pass averaging runs of `run` samples along the line from each texel, which the box of [`MotionBlurRuns`] reads.
	pub fn runs(shear: &MotionBlurShear, run: u32) -> Self {
		Self::stage(shear, 3, run)
	}

	fn stage(shear: &MotionBlurShear, stage: u32, run: u32) -> Self {
		let [box_start, box_end] = shear.box_span();
		Self {
			stage,
			vertical: shear.vertical,
			slope: shear.slope as f32,
			phase: shear.phase as f32,
			box_start: box_start as f32,
			box_end: box_end as f32,
			stride: shear.stride() as f32,
			run,
		}
	}
}

impl RasterKernel for MotionBlurPass {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_motion_line(include_str!("wgsl/resample_motion.wgsl")))
	}
}

gpu_params! {
	/// The box of a long motion blur, in place of stage 1 of [`MotionBlurPass`], from the sheared texels (input 0) and the averages of runs of `run` of its samples along the line (input 1, from stage 3).
	/// It reads `runs` runs from its sample `covered` onward, which lie wholly within the box, and only the samples left at its ends one by one,
	/// so it takes the same samples with the same weights from a few reads rather than one for each.
	#[derive(Clone)]
	pub struct MotionBlurRuns {
		pub vertical: bool,
		pub slope: f32,
		pub phase: f32,
		pub box_start: f32,
		pub box_end: f32,
		pub stride: f32,
		pub run: u32,
		pub runs: u32,
		pub covered: i32,
	}
}

impl MotionBlurRuns {
	/// The box of the motion blur the `shear` describes, if it takes at least [`MIN_MOTION_BLUR_RUN_SAMPLES`] whole samples.
	pub fn new(shear: &MotionBlurShear) -> Option<Self> {
		let [box_start, box_end] = shear.box_span();
		let stride = shear.stride();

		// The samples weighing a whole stride, lying wholly within the box, as many runs of about as many of them as there are runs, with the rest read alone
		let first = ((box_start + stride / 2.) / stride).ceil() as i64;
		let last = ((box_end - stride / 2.) / stride).floor() as i64;
		let whole = last - first + 1;
		if whole < MIN_MOTION_BLUR_RUN_SAMPLES {
			return None;
		}
		let run = (whole as f64).sqrt().ceil() as i64;

		Some(Self {
			vertical: shear.vertical,
			slope: shear.slope as f32,
			phase: shear.phase as f32,
			box_start: box_start as f32,
			box_end: box_end as f32,
			stride: stride as f32,
			run: run as u32,
			runs: (whole / run) as u32,
			covered: first as i32,
		})
	}
}

impl RasterKernel for MotionBlurRuns {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(with_motion_line(include_str!("wgsl/resample_motion_runs.wgsl")))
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
		/// How many samples each texel takes, or 0 for as many as its arc or line spans.
		pub count: u32,
	}
}

/// The most samples a radial blur averages at one texel before its samples are taken in two passes, the first spanning a share of its arcs or lines and the second taking that many of its results.
pub const MAX_ONE_PASS_RADIAL_SAMPLES: f64 = 64.;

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
			count: 0,
		}
	}

	/// The passes of the radial `blur` over texels of `size`, with `effect_to_pixels` placing its effect space on them, in order.
	/// A blur whose arcs or lines span more than [`MAX_ONE_PASS_RADIAL_SAMPLES`] samples at the texel farthest from its center takes two passes:
	/// the first spans a share of each arc, and the second takes as many samples of its results along the whole arc as it has shares, as many samples in all as one pass takes at most.
	/// Turns about the same center add up, so a spin's samples lie evenly along each arc as one pass's would; a zoom's scalings multiply instead, so its samples lie nearly so.
	pub fn passes(blur: &RadialBlur, effect_to_pixels: DAffine2, size: UVec2) -> Vec<Self> {
		let pass = Self::new(blur, effect_to_pixels);

		// As many as the kernel takes at the texel center nearest the corner farthest from the center
		let circle_to_pixels = effect_to_pixels * blur.transform;
		let to_circle = circle_to_pixels.inverse();
		let size = size.as_dvec2();
		let farthest = [DVec2::ZERO, DVec2::new(size.x, 0.), DVec2::new(0., size.y), size]
			.map(|corner| to_circle.transform_point2(corner).length())
			.into_iter()
			.fold(0., f64::max);
		let most = farthest * blur.extent * pass.texels_per_length as f64 * RADIAL_SAMPLES_PER_PIXEL;
		if !most.is_finite() || most <= MAX_ONE_PASS_RADIAL_SAMPLES {
			return vec![pass];
		}

		let samples = most.min(MAX_RADIAL_SAMPLES as f64);
		let shares = samples.sqrt().ceil();
		let share = Self {
			extent: (blur.extent / shares) as f32,
			count: (samples / shares).ceil() as u32,
			..pass.clone()
		};
		let whole = Self { count: shares as u32, ..pass };
		vec![share, whole]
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

/// A pixelation kernel's source preceded by the helpers of the passes acting relative to a frame and those of the pixelations.
fn with_pixelation(kernel: &str) -> String {
	with_frame(&format!("{}\n{kernel}", include_str!("wgsl/resample_pixelation.wgsl")))
}

/// A halftone kernel's source preceded by the helpers of the pixelations and those of the screens of dots.
fn with_screens(kernel: &str) -> String {
	with_pixelation(&format!("{}\n{kernel}", include_str!("wgsl/resample_halftone_screens.wgsl")))
}

macro_rules! pixelate_kernel {
	($(#[$attribute:meta])* $name:ident, $inputs:literal, $wgsl:literal) => {
		gpu_params! {
			$(#[$attribute])*
			#[derive(Clone)]
			pub struct $name {
				pub cell_size: f32,
				pub corner: [f32; 2],
				pub nudge: [f32; 2],
				pub first: [i32; 2],
				pub count: [u32; 2],
				pub texels_to_local: [f32; 6],
				pub local_to_texels: [f32; 6],
				pub half_size: [f32; 2],
			}
		}

		impl $name {
			/// The pass of Pixelate's cells of `cell_size` with a corner at `offset` from the content's origin, along the sides of the `frame` placed in the texels, the table of averages holding the cells from `first` that `count` spans.
			pub fn new(cell_size: f64, offset: DVec2, frame: &EffectFrame, first: [i64; 2], count: [usize; 2]) -> Self {
				Self {
					cell_size: cell_size as f32,
					corner: (frame.origin + offset).as_vec2().to_array(),
					nudge: tie_nudge(cell_size, PIXELATE_TIE_NUDGE, frame).as_vec2().to_array(),
					first: first.map(|cell| cell as i32),
					count: count.map(|cells| cells as u32),
					texels_to_local: columns(frame.pixels_to_local()),
					local_to_texels: columns(frame.local_to_pixels()),
					half_size: (frame.size / 2.).as_vec2().to_array(),
				}
			}
		}

		impl RasterKernel for $name {
			const INPUTS: usize = $inputs;
			fn wgsl() -> Wgsl {
				Wgsl::function(with_pixelation(include_str!($wgsl)))
			}
		}
	};
}

pixelate_kernel!(
	/// The table of the average of the content (input 0) within each of Pixelate's cells, those within the frame in its first `count` rows and those past it in the rest, a negative alpha marking a cell holding no texels.
	PixelateAverages,
	1,
	"wgsl/resample_pixelate_averages.wgsl"
);

pixelate_kernel!(
	/// Each texel of the content (input 0) filled with its cell's average from the table (input 1) that [`PixelateAverages`] gives.
	PixelatePass,
	2,
	"wgsl/resample_pixelate.wgsl"
);

macro_rules! halftone_kernel {
	($(#[$attribute:meta])* $name:ident, $inputs:literal, $wgsl:literal) => {
		gpu_params! {
			$(#[$attribute])*
			#[derive(Clone)]
			pub struct $name {
				pub side: f32,
				pub phase: f32,
				pub neighborhood: u32,
				pub turns: [f32; 6],
				pub first: [i32; 6],
				pub count: [u32; 2],
				pub offset: [f32; 2],
				pub origin: [f32; 2],
				pub nudge: [f32; 2],
				pub texels_to_local: [f32; 6],
				pub local_to_texels: [f32; 6],
				pub half_size: [f32; 2],
			}
		}

		impl $name {
			/// The pass of the red, green, and blue `screens`, along the sides of the `frame` placed in the texels, with the table of dots holding each screen's cells from its `first` that `count` spans.
			pub fn new(screens: &[HalftoneScreen; 3], frame: &EffectFrame, first: [[i64; 2]; 3], count: [usize; 2]) -> Self {
				let [screen, ..] = screens;
				Self {
					side: screen.side as f32,
					phase: screen.phase as f32,
					neighborhood: screens.iter().map(|screen| screen.neighborhood(frame)).max().unwrap_or(1) as u32,
					turns: std::array::from_fn(|index| screens[index / 2].turn[index % 2] as f32),
					first: std::array::from_fn(|index| first[index / 2][index % 2] as i32),
					count: count.map(|cells| cells as u32),
					offset: screen.offset.as_vec2().to_array(),
					origin: frame.origin.as_vec2().to_array(),
					nudge: tie_nudge(screen.side * std::f64::consts::SQRT_2, HALFTONE_BOX_NUDGE, frame).as_vec2().to_array(),
					texels_to_local: columns(frame.pixels_to_local()),
					local_to_texels: columns(frame.local_to_pixels()),
					half_size: (frame.size / 2.).as_vec2().to_array(),
				}
			}
		}

		impl RasterKernel for $name {
			const INPUTS: usize = $inputs;
			fn wgsl() -> Wgsl {
				Wgsl::function(with_screens(include_str!($wgsl)))
			}
		}
	};
}

halftone_kernel!(
	/// The table of each screen's dots, a screen's `count` rows after another's: each dot's center in the frame's local space and its radii within the frame and past it, from the content (input 0).
	HalftoneDots,
	1,
	"wgsl/resample_halftone_dots.wgsl"
);

halftone_kernel!(
	/// The content (input 0) printed as the dots in the table (input 1) that [`HalftoneDots`] gives.
	HalftonePass,
	2,
	"wgsl/resample_halftone.wgsl"
);

gpu_params! {
	/// The tone a color halftone's dots average to, each channel of the content (input 0) over white, for dots too close together to print.
	#[derive(Clone)]
	pub struct HalftoneTone {}
}

impl RasterKernel for HalftoneTone {
	const INPUTS: usize = 1;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/resample_halftone_tone.wgsl"))
	}
}

gpu_params! {
	/// The fill's straight colors (input 0) at the full-strength content's coverage (input 1), or where the fill left none, that content's own,
	/// for a filter reading colors over white (like a halftone) to read undimmed by the fill.
	#[derive(Clone)]
	pub struct AtFullCoverage {}
}

impl RasterKernel for AtFullCoverage {
	const INPUTS: usize = 2;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/filter_at_full_coverage.wgsl"))
	}
}
