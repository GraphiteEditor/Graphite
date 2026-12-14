//! How the effects' GPU passes are planned from their settings: blur kernels and the halvings they run on, the limits of other passes, motion blur shears, and the cells of pixelations and halftones.
//! SVG's filters size their blurs by some of these too.

use glam::{DMat2, DVec2};
use graphic_types::filters::fill_shifts;
use graphic_types::resampling::{EffectFrame, HalftoneScreen, PIXELATE_TIE_NUDGE, tie_nudge};

/// Blurs and spreads shorter than this, in pixels, leave no visible trace.
pub const NEGLIGIBLE_LENGTH: f64 = 0.01;

/// The largest Gaussian standard deviation, in pixels, convolved on the image itself rather than a halved copy.
pub const MAX_DIRECT_GAUSSIAN_SIGMA: f64 = 8.;

/// The largest box or tent half width, in pixels, convolved on the image itself rather than a halved copy.
pub const MAX_DIRECT_BOX_RADIUS: f64 = 24.;

/// The farthest texel from the center a kernel weighs, which fits every direct limit.
pub const MAX_KERNEL_REACH: usize = 24;

/// The most times an image is halved for a blur, by which point it is one pixel across.
const MAX_LEVELS: u32 = 16;

/// How many passes after jump flooding to `reach` look for nearer seeds through the neighbors one chamfer step away, which settles the near misses within about 20 pixels.
/// Since a chamfer length is the shortest path of such steps, a pixel whose neighbor along that path found the nearest seed finds it too.
pub fn chamfer_passes(reach: f64) -> usize {
	if reach > 16. { 4 } else { 2 }
}

/// A blur's kernel along one axis, sized in pixels.
#[derive(Clone, Copy, Debug)]
pub enum BlurKernel {
	Gaussian {
		sigma: f64,
	},
	Box {
		radius: f64,
	},
	/// Weighs each texel by how far short of `radius` it lies, the shape of two box blurs of that width in a row.
	Tent {
		radius: f64,
	},
}

impl BlurKernel {
	/// How many times the image is halved before the kernel runs, so the kernel stays within [`MAX_KERNEL_REACH`].
	pub fn levels(self) -> u32 {
		let (length, direct_limit) = match self {
			Self::Gaussian { sigma } => (sigma, MAX_DIRECT_GAUSSIAN_SIGMA),
			Self::Box { radius } | Self::Tent { radius } => (radius, MAX_DIRECT_BOX_RADIUS),
		};

		(length / direct_limit).log2().ceil().clamp(0., MAX_LEVELS as f64) as u32
	}

	/// The weights of the texels from the center outward for an image halved `levels` times, normalized so the symmetric kernel sums to 1.
	pub fn weights(self, levels: u32) -> Vec<f64> {
		let level_scale = (1 << levels) as f64;

		let weights: Vec<f64> = match self {
			Self::Gaussian { sigma } => {
				// Halving the image and doubling it back blur it too, so the kernel makes up only the rest of the variance
				let pyramid_variance = (4_f64.powi(levels as i32) - 1.) / 3.;
				let sigma = (sigma * sigma - pyramid_variance).max(0.).sqrt() / level_scale;
				if sigma < NEGLIGIBLE_LENGTH {
					return vec![1.];
				}

				let reach = ((3. * sigma).ceil() as usize).min(MAX_KERNEL_REACH);
				(0..=reach).map(|i| (-((i * i) as f64) / (2. * sigma * sigma)).exp()).collect()
			}
			Self::Box { radius } => {
				let radius = radius / level_scale;
				let reach = (radius.ceil() as usize).min(MAX_KERNEL_REACH);
				(0..=reach).map(|i| box_weight(radius, i)).collect()
			}
			Self::Tent { radius } => {
				let radius = radius / level_scale;
				if radius <= 1. {
					return vec![1.];
				}

				let reach = (radius.ceil() as usize).min(MAX_KERNEL_REACH);
				(0..=reach).map(|i| (radius - i as f64).max(0.)).collect()
			}
		};

		let total = weights[0] + 2. * weights[1..].iter().sum::<f64>();
		weights.into_iter().map(|weight| weight / total).collect()
	}
}

/// How much a box of half width `radius` weighs the texel `distance` from its center, before normalizing: all of it within the box,
/// and at each end the fraction of it the box covers, so the blur grows smoothly with its radius.
pub fn box_weight(radius: f64, distance: usize) -> f64 {
	(radius + 1. - distance as f64).clamp(0., 1.)
}

/// The greatest channel value a variable box blur counts, past 1 to keep bright high dynamic range values, which `vello_masks.wgsl` matches.
pub const VARIABLE_BOX_MAX_VALUE: f32 = 16.;

/// How many steps from 0 to 1 a variable box blur counts each channel of an image of `pixels` in, up to [`VARIABLE_BOX_MAX_VALUE`].
/// The GPU's running sums of those counts then stay exact in f32 digits (see `RUNNING_SUM_DIGIT` in `vello_masks.wgsl`): 2^12 up to 8192 by 8192 pixels, halving for each doubling past it.
pub fn variable_box_scale(pixels: usize) -> f64 {
	let pixel_bits = (pixels.max(1) as f64).log2().ceil();
	2_f64.powf((38. - pixel_bits).clamp(0., 12.))
}

/// The whole-pixel shifts, nearest first, that a faint pixel looks along for a visible one within `reach` document pixels, measured through `document_to_pixels`. O(reach² log reach).
pub fn pixel_fill_shifts(reach: f64, document_to_pixels: DMat2) -> Vec<[isize; 2]> {
	let mut seen = std::collections::HashSet::new();
	let pixel_shift = |[x, y]: [i32; 2]| (document_to_pixels * DVec2::new(x as f64, y as f64)).round();
	(fill_shifts(reach.ceil() as i32).into_iter().map(pixel_shift))
		.map(|shift| [shift.x as isize, shift.y as isize])
		.filter(|&shift| seen.insert(shift))
		.collect()
}

/// The most samples a motion blur's box averages along its line at each pixel, past which its samples spread out evenly to cover it.
pub const MAX_MOTION_BLUR_SAMPLES: f64 = 1024.;

/// For PSD interop, a motion blur shears the image so its line runs along whichever axis it's closer to (the major axis), averages a box along that axis, and shears back.
/// Each shear interpolates across the minor axis with the Keys cubic kernel (a = -0.75), measured from the content's origin, which for an image is the corner PSD measures from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionBlurShear {
	/// Whether the line is closer to vertical, so the shears move columns of pixels across rows rather than rows across columns.
	pub vertical: bool,
	/// How far the line moves across the minor axis for each pixel along the major axis.
	pub slope: f64,
	/// How many pixels the line spans along the major axis.
	pub length: f64,
	/// The fraction of a pixel the shears move the column (or row) at the start of the major axis back by, so they're measured from the anchor.
	pub phase: f64,
	/// Which way along the major axis the box leans at odd lengths: 1 toward its far end, or -1 toward its near end.
	pub lean: f64,
}

impl MotionBlurShear {
	/// The shears of a line `distance` long (ignoring its sign) at `angle` (in degrees counterclockwise from the right), both in the effect space, given the map from its lengths into pixels, measured from `anchor` (in pixels).
	pub fn new(angle: f64, distance: f64, lengths_to_pixels: DMat2, anchor: DVec2) -> Option<Self> {
		let angle = angle.to_radians();
		let line = DVec2::new(angle.cos(), -angle.sin()) * distance.abs();
		let end = lengths_to_pixels * line;

		// For PSD interop, a diagonal runs along the effect space's x axis, and in the pixels, along whichever axis that one lies nearer, so opposite and turned lines agree
		let own_axis_vertical = nearer_y_axis(line).unwrap_or(false);
		let own_axis = if own_axis_vertical { DVec2::Y } else { DVec2::X };
		let vertical = nearer_y_axis(end).or_else(|| nearer_y_axis(lengths_to_pixels * own_axis)).unwrap_or(false);
		let (major, minor, anchor) = if vertical { (end.y, end.x, anchor.y) } else { (end.x, end.y, anchor.x) };
		if !(major.abs() >= 0.01 && major.is_finite() && minor.is_finite() && anchor.is_finite()) {
			return None;
		}

		// A line shorter than a pixel slants in only as it lengthens, as PSD's whole-pixel line stays straight along an axis until it reaches across
		let slope = minor / major * major.abs().min(1.);

		// The box leans toward the end of the line farther along the effect space's axis nearest it, so it leans alike however the pixels lie in that space
		let along_own_axis = if own_axis_vertical { line.y } else { line.x };
		let lean = if (major > 0.) == (along_own_axis > 0.) { 1. } else { -1. };

		Some(Self {
			vertical,
			slope,
			length: major.abs(),
			phase: (slope * anchor).rem_euclid(1.),
			lean,
		})
	}

	/// The span of the box along the major axis around each pixel: one pixel longer than the line, and for PSD interop, half a pixel toward the end of the axis it leans to at odd lengths.
	pub fn box_span(&self) -> [f64; 2] {
		let center = self.lean * (0.5 - (0.5 - (self.length / 2.).fract()).abs());
		let half = (self.length + 1.) / 2.;
		[center - half, center + half]
	}

	/// How many pixels apart the box's samples are, so it takes no more than [`MAX_MOTION_BLUR_SAMPLES`].
	pub fn stride(&self) -> f64 {
		((self.length + 2.) / MAX_MOTION_BLUR_SAMPLES).ceil().max(1.)
	}
}

/// Whether `vector` lies nearer the y axis than the x axis, or `None` along a diagonal, to within rounding.
fn nearer_y_axis(vector: DVec2) -> Option<bool> {
	let (x, y) = (vector.x.abs(), vector.y.abs());
	((x - y).abs() > x.max(y) * 1e-9).then_some(y > x)
}

/// How many cells a pixelation's tables hold at most for each pixel of the square on the region's longer side, past which its cells far outnumber the pixels, so most are slivers holding none.
/// A lattice turned from the region's axes spans about that square, rather than the region's area.
const TABLE_BUDGET_PER_SQUARE_PIXEL: usize = 4;

/// The most cells a pixelation's tables may hold however small the region is, so the margins around a small region's cells fit.
const MIN_TABLE_BUDGET: usize = 65_536;

/// The most cells a pixelation's table counts along each side, which the GPU's single-precision parameters hold exactly.
const MAX_TABLE_CELLS_ALONG_A_SIDE: usize = 16_777_216;

/// Whether a pixelation over a region `width` by `height` pixels makes its `tables` of cells `count` across and down.
/// Past this budget Pixelate leaves the content as it is and a halftone prints its tone, since the GPU would hold far more cells than pixels in its textures.
pub fn pixelation_table_fits(count: [usize; 2], tables: usize, width: usize, height: usize) -> bool {
	let longest = width.max(height);
	let budget = longest.saturating_mul(longest).saturating_mul(TABLE_BUDGET_PER_SQUARE_PIXEL).max(MIN_TABLE_BUDGET);
	let cells = count[0].saturating_mul(count[1]).saturating_mul(tables);
	cells <= budget && count.iter().all(|&count| count <= MAX_TABLE_CELLS_ALONG_A_SIDE)
}

/// Pixelate's cells that a plane of pixels covers.
/// Columns and rows within the frame count from 0 at its near corner to its `last`, those before it count down from -1, and those past its far sides count on from one past its last.
pub struct PixelateCells {
	/// How wide each cell is, in the effect space.
	pub size: f64,
	/// Where the cells within the frame start along each of its sides, in its local space: the last boundary between cells at or before its near corner.
	pub start: DVec2,
	/// How far a point nudges toward the frame's far corner before finding its cell, in the frame's local space, as [`tie_nudge`] gives it.
	pub nudge: DVec2,
	/// The column and row of the first cell the plane covers.
	pub first: [i64; 2],
	/// How many cells across and down the plane covers.
	pub count: [usize; 2],
	/// The column and row of the frame's last cell, at its far corner.
	pub last: [i64; 2],
}

impl PixelateCells {
	/// The cells `size` across, with a corner at `offset` from the content's origin, that a plane `width` by `height` pixels covers in the `frame`.
	pub fn new(size: f64, offset: DVec2, frame: &EffectFrame, width: usize, height: usize) -> Self {
		let (to_local, half) = (frame.pixels_to_local(), frame.size / 2.);
		let start = -half - (-half - (frame.origin + offset)).rem_euclid(DVec2::splat(size));
		let last = (((half - start) / size).ceil() - 1.).max(DVec2::ZERO);
		let mut cells = Self {
			size,
			start,
			nudge: tie_nudge(size, PIXELATE_TIE_NUDGE, frame),
			first: [0; 2],
			count: [1; 2],
			last: [last.x as i64, last.y as i64],
		};

		// Each axis numbers its cells in order, so the plane's corners hold the first and last it covers
		let corners = [DVec2::ZERO, DVec2::new(width as f64, 0.), DVec2::new(0., height as f64), DVec2::new(width as f64, height as f64)];
		let corner_cells = corners.map(|corner| cells.cell_at(to_local.transform_point2(corner), frame));
		for axis in 0..2 {
			let first = corner_cells.iter().map(|cell| cell[axis]).min().unwrap_or_default();
			let end = corner_cells.iter().map(|cell| cell[axis]).max().unwrap_or_default();
			cells.first[axis] = first;
			cells.count[axis] = usize::try_from(end.saturating_sub(first).saturating_add(1)).unwrap_or(usize::MAX);
		}
		cells
	}

	/// The column and row of the cell holding a point in the frame's local space, where the frame's sides belong to the cells within it.
	pub fn cell_at(&self, local: DVec2, frame: &EffectFrame) -> [i64; 2] {
		let (half, cuts) = (frame.size / 2., self.cuts_near_cells(frame));
		let cell = ((local - self.start + self.nudge) / self.size).floor();
		[0, 1].map(|axis| {
			let cell = cell[axis] as i64;
			match local[axis] {
				coordinate if coordinate < -half[axis] => (cell - cuts[axis] as i64).min(-1),
				coordinate if coordinate > half[axis] => cell.max(self.last[axis]) + 1,
				_ => cell.clamp(0, self.last[axis]),
			}
		})
	}

	/// The boundary between cells nearest the frame's near corner along each of its sides, in its local space, and the column and row of the cell starting there.
	/// Placed from there, the boundaries near the frame stay at the frame's own scale in single precision however wide the cells are.
	pub fn boundary_near_frame(&self, frame: &EffectFrame) -> (DVec2, [i64; 2]) {
		let past_start = (-frame.size / 2. - self.start).cmpgt(DVec2::splat(self.size / 2.));
		(DVec2::select(past_start, self.start + self.size, self.start), [past_start.x as i64, past_start.y as i64])
	}

	/// Whether the frame's near side cuts a cell along each of its sides, leaving its part before the side a cell of its own.
	pub fn cuts_near_cells(&self, frame: &EffectFrame) -> [bool; 2] {
		let cut = self.start.cmplt(-frame.size / 2.);
		[cut.x, cut.y]
	}
}

/// The first cell of a halftone `screen`'s table of dots that the pixels of an image `width` by `height` may lie nearest (see [`HalftoneScreen::table_cell_at`]), and how many cells across and down from it they span,
/// with one more around each side than a pixel looks through past its nearest (see [`HalftoneScreen::neighborhood`]).
pub fn halftone_cells(width: usize, height: usize, screen: &HalftoneScreen, frame: &EffectFrame) -> ([i64; 2], [usize; 2]) {
	let to_local = frame.pixels_to_local();
	let corners = [DVec2::ZERO, DVec2::new(width as f64, 0.), DVec2::new(0., height as f64), DVec2::new(width as f64, height as f64)];
	let snaps_together = screen.snaps_together(frame);
	let cells = corners.map(|corner| screen.table_cell_at(to_local.transform_point2(corner) - frame.origin, snaps_together));
	let margin = screen.neighborhood(frame).saturating_add(1);

	let first = [0, 1].map(|axis| cells.iter().map(|cell| cell[axis]).min().unwrap_or_default().saturating_sub(margin));
	let last = [0, 1].map(|axis| cells.iter().map(|cell| cell[axis]).max().unwrap_or_default().saturating_add(margin));
	(
		first,
		[0, 1].map(|axis| usize::try_from(last[axis].saturating_sub(first[axis]).saturating_add(1)).unwrap_or(usize::MAX)),
	)
}

/// How many cells across and down a halftone's table holds for each channel, as many as the most that any channel's `cells` from [`halftone_cells`] span.
pub fn halftone_table_count(cells: &[([i64; 2], [usize; 2]); 3]) -> [usize; 2] {
	[0, 1].map(|axis| cells.iter().map(|(_, count)| count[axis]).max().unwrap_or(1))
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::DAffine2;

	#[test]
	fn kernel_weights_sum_to_one() {
		for kernel in [
			BlurKernel::Gaussian { sigma: 3. },
			BlurKernel::Gaussian { sigma: 40. },
			BlurKernel::Box { radius: 5.5 },
			BlurKernel::Box { radius: 100. },
		] {
			let levels = kernel.levels();
			let weights = kernel.weights(levels);
			let total = weights[0] + 2. * weights[1..].iter().sum::<f64>();

			assert!((total - 1.).abs() < 1e-9, "{kernel:?} weights sum to {total}");
			assert!(weights.len() <= MAX_KERNEL_REACH + 1, "{kernel:?} reaches {} texels", weights.len());
		}
	}

	#[test]
	fn small_kernels_run_without_halving() {
		assert_eq!(BlurKernel::Gaussian { sigma: MAX_DIRECT_GAUSSIAN_SIGMA }.levels(), 0);
		assert_eq!(
			BlurKernel::Gaussian {
				sigma: MAX_DIRECT_GAUSSIAN_SIGMA * 1.01
			}
			.levels(),
			1
		);
		assert_eq!(BlurKernel::Box { radius: 1. }.levels(), 0);
	}

	#[test]
	fn tents_weigh_texels_by_how_far_short_of_the_radius_they_lie() {
		// For PSD interop, a size of 16 weighs the texels 16, 15, ..., 1 from the center outward
		let weights = BlurKernel::Tent { radius: 16. }.weights(0);
		assert_eq!(weights.len(), 17);
		for (distance, &weight) in weights.iter().enumerate() {
			assert!((weight - (16 - distance) as f64 / 256.).abs() < 1e-12, "texel {distance} weighs {weight}");
		}
	}

	fn shear(angle: f64, distance: f64) -> MotionBlurShear {
		MotionBlurShear::new(angle, distance, DMat2::IDENTITY, DVec2::ZERO).unwrap()
	}

	#[test]
	fn boxes_span_one_pixel_more_than_the_line_leaning_forward_at_odd_lengths() {
		assert_eq!(shear(0., 10.).box_span(), [-5.5, 5.5]);
		assert_eq!(shear(0., 11.).box_span(), [-5.5, 6.5]);

		// The box leans toward the same end of the line in the effect space, which is the major axis's near end in flipped pixels
		let flipped = MotionBlurShear::new(0., 11., DMat2::from_diagonal(DVec2::new(-1., 1.)), DVec2::ZERO).unwrap();
		assert_eq!(flipped.box_span(), [-6.5, 5.5]);
		assert_eq!(shear(180., 11.).box_span(), shear(0., 11.).box_span(), "opposite directions smear alike");
	}

	#[test]
	fn opposite_directions_shear_alike_even_along_diagonals() {
		for (angle, opposite) in [(0., 180.), (30., -150.), (45., -135.), (-45., 135.)] {
			let (forward, backward) = (shear(angle, 10.), shear(opposite, 10.));
			let boxes_match = forward.box_span().into_iter().zip(backward.box_span()).all(|(forward, backward)| (forward - backward).abs() < 1e-12);
			assert_eq!(forward.vertical, backward.vertical, "lines at {angle} and {opposite} degrees run along different axes");
			assert!((forward.slope - backward.slope).abs() < 1e-12, "lines at {angle} and {opposite} degrees slant differently");
			assert!(boxes_match, "lines at {angle} and {opposite} degrees have different boxes");
		}

		// For PSD interop, whole-pixel diagonal lines run along x in either direction
		for psd_angle in [45, -135] {
			let (angle, distance) = graphic_types::resampling::motion_blur_from_psd(psd_angle, 11.);
			assert!(!shear(angle, distance).vertical, "PSD's line at {psd_angle} degrees runs along y");
		}

		// Pixels turned a quarter, with or without rounding, put diagonals along the pixel axis the effect space's x turns onto
		for turn in [DMat2::from_angle(std::f64::consts::FRAC_PI_2), DMat2::from_cols(DVec2::Y, -DVec2::X)] {
			for angle in [45., -45., 135., -135.] {
				let vertical = MotionBlurShear::new(angle, 10., turn, DVec2::ZERO).is_some_and(|turned| turned.vertical);
				assert!(vertical, "a line at {angle} degrees through pixels turned by {turn} runs along x");
			}
		}
	}

	#[test]
	fn huge_motion_blurs_spread_their_samples_out() {
		let shear = shear(0., 5000.);
		let [start, end] = shear.box_span();
		assert!((end - start) / shear.stride() <= MAX_MOTION_BLUR_SAMPLES);
	}

	#[test]
	fn negative_distances_smear_as_positive_ones_do() {
		use graphic_types::EffectOperation;

		// Through turned and unevenly scaled pixels, measured from an anchor off their corner
		let lengths_to_pixels = DMat2::from_angle(0.3) * DMat2::from_diagonal(DVec2::new(1.5, 0.8));
		let anchor = DVec2::new(3.2, -1.);
		let blur = |angle, distance| EffectOperation::MotionBlur { angle, distance, gamma: false };
		for (angle, distance) in [(0., 12.), (30., 7.5), (-70., 90.)] {
			let shears = [distance, -distance].map(|distance| MotionBlurShear::new(angle, distance, lengths_to_pixels, anchor));
			assert_eq!(shears[0], shears[1], "lines {distance} long at {angle} degrees shear differently");

			assert!(!blur(angle, -distance).changes_nothing());
			assert_eq!(blur(angle, -distance).reach(), blur(angle, distance).reach());
		}
		assert!(blur(0., 0.).changes_nothing());
	}

	#[test]
	fn pixelation_tables_fit_the_cells_around_the_square_on_the_regions_longer_side() {
		// A plane of 100 by 100 pixels in a frame stretched to 100 by 10^9 units, so cells 2 units across span 50 columns and 5 × 10^8 rows of cells, nearly all holding no pixel
		let frame = EffectFrame::new(DAffine2::from_scale(DVec2::new(100., 1e9)), DAffine2::from_scale(DVec2::new(1., 1e-7))).unwrap();
		let cells = PixelateCells::new(2., DVec2::ZERO, &frame, 100, 100);
		assert!(!pixelation_table_fits(cells.count, 1, 100, 100), "the budget holds all {:?} cells around the plane", cells.count);

		// A strip 4000 by 4 pixels within a frame turned an eighth, so cells 2 units across span about the square on its length
		let (width, height) = (4000, 4);
		let placement = DAffine2::from_translation(DVec2::new(2000., 2.))
			* DAffine2::from_angle(std::f64::consts::FRAC_PI_4)
			* DAffine2::from_translation(DVec2::splat(-3000.))
			* DAffine2::from_scale(DVec2::splat(6000.));
		let frame = EffectFrame::new(placement, DAffine2::IDENTITY).unwrap();
		let cells = PixelateCells::new(2., DVec2::ZERO, &frame, width, height);
		assert!(
			pixelation_table_fits(cells.count, 1, width, height),
			"the budget leaves out the {:?} cells around the strip",
			cells.count
		);
	}
}
