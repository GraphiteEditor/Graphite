//! The effects that resample the content from elsewhere than nearby, on the CPU: blurs along lines and arcs, and warps.
//! They mirror the renderer's GPU passes, sampling between pixels the same way.

use crate::effect_kernels::Plane;
use glam::{DAffine2, DMat2, DVec2};
use graphic_types::resampling::{EffectFrame, FrameWarp, RadialBlur};
use raster_types::parallel_rows::fill_rows;

/// Frame coverage below this is roundoff at a side that a pixel only touches.
const NEGLIGIBLE_COVERAGE: f64 = 1. / 65_536.;

/// Frame coverage below this, which no content shows through and single-precision placements can round to, counts as none for the reads leaving out what the frame touches.
const UNTOUCHED_COVERAGE: f64 = 1. / 256.;

/// How much of a pixel centered at `local` the frame (`half` its size) covers along each of its axes, ramping from 1 at `half_pixel` within a side to 0 at `half_pixel` past it.
fn frame_coverage(local: DVec2, half: DVec2, half_pixel: DVec2) -> DVec2 {
	(0.5 + (half - local.abs()) / (2. * half_pixel)).clamp(DVec2::ZERO, DVec2::ONE)
}

/// A plane the size of `plane` with each pixel within the `frame` set to `inside` at its position in the frame's local space (clamped into it), and each other pixel cleared.
/// A pixel the frame's edge cuts through fades by how much of it the frame covers.
fn across_frame(plane: &Plane<[f32; 4]>, frame: &EffectFrame, inside: impl Fn(DVec2) -> [f32; 4] + Sync) -> Plane<[f32; 4]> {
	let (half, half_pixel) = (frame.size / 2., frame.half_pixel());
	in_local_space(plane, frame, |local, _| {
		let coverage = frame_coverage(local, half, half_pixel).element_product();
		if coverage < NEGLIGIBLE_COVERAGE {
			return [0.; 4];
		}
		inside(local.clamp(-half, half)).map(|channel| channel * coverage as f32)
	})
}

/// The premultiplied pixel at a `point` in pixels interpolated as [`sample_bilinear`] does, but only between the pixels on the `frame`'s side of its edge, which it covers wholly.
/// The pixels its edge cuts through hold the content's own edge, so the reads leave them out. Where all four are, as at a corner, the nearest pixel on that side stands in.
/// Content too thin to cover any pixel wholly is instead unmixed from the transparency beside it in the pixels the frame touches, which may need [`held_at_opaque`] afterward.
fn sample_bilinear_on_side(plane: &Plane<[f32; 4]>, point: DVec2, frame: &EffectFrame) -> [f32; 4] {
	let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
	let on_side = |pixel: DVec2| frame_coverage(to_local.transform_point2(pixel + 0.5), half, extent).element_product() > 1. - UNTOUCHED_COVERAGE;
	let color_at = |pixel: DVec2| pixel_or_transparent(plane, pixel);
	let position = point - 0.5;
	let base = position.floor();
	let fraction = (position - base).as_vec2();
	let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|offset| {
		let weights = (1. - fraction) + (2. * fraction - 1.) * offset.as_vec2();
		(base + offset, weights.x * weights.y)
	});

	let (mut sum, mut total) = ([0.; 4], 0.);
	for (pixel, weight) in corners {
		if weight <= 0. || !on_side(pixel) {
			continue;
		}

		let color = color_at(pixel);
		sum = std::array::from_fn(|channel| sum[channel] + color[channel] * weight);
		total += weight;
	}
	if total > 0. {
		return sum.map(|channel| channel / total);
	}

	if let Some(pixel) = nearest_around(point, on_side) {
		return color_at(pixel);
	}

	// The frame touches a pixel unless an axis of either separates them: the frame's, along which the pixel reaches its extent, or the pixel's, along which the frame spans its bounding box
	let to_pixels = frame.local_to_pixels();
	let box_reach = to_pixels.matrix2.x_axis.abs() * half.x + to_pixels.matrix2.y_axis.abs() * half.y;
	let touches = |pixel: DVec2| {
		let along_frame = frame_coverage(to_local.transform_point2(pixel + 0.5), half, extent);
		let along_pixels = frame_coverage(pixel + 0.5 - to_pixels.translation, box_reach, DVec2::splat(0.5));
		along_frame.min(along_pixels).min_element() >= UNTOUCHED_COVERAGE
	};

	// Each pixel the frame touches mixes the content with the transparency beside it by its coverage, so that mix is undone
	let half_pixel = frame.half_pixel();
	let (mut sum, mut covered) = ([0.; 4], 0.);
	for (pixel, weight) in corners {
		if !touches(pixel) {
			continue;
		}

		let color = color_at(pixel);
		sum = std::array::from_fn(|channel| sum[channel] + color[channel] * weight);
		covered += frame_coverage(to_local.transform_point2(pixel + 0.5), half, half_pixel).element_product() as f32 * weight;
	}
	if covered <= 0. {
		return [0.; 4];
	}

	sum.map(|channel| channel / covered)
}

/// The premultiplied pixel of `plane` with its corner at `pixel`, or transparency past its edges.
fn pixel_or_transparent(plane: &Plane<[f32; 4]>, pixel: DVec2) -> [f32; 4] {
	let (x, y) = (pixel.x as i64, pixel.y as i64);
	let in_plane = x >= 0 && y >= 0 && (x as usize) < plane.width && (y as usize) < plane.height;
	if in_plane { plane.data[y as usize * plane.width + x as usize] } else { [0.; 4] }
}

/// The corner of the pixel nearest a `point` in pixels that `accepts` takes, among the 16 around the point, the first of those equally near.
fn nearest_around(point: DVec2, accepts: impl Fn(DVec2) -> bool) -> Option<DVec2> {
	let base = (point - 0.5).floor();
	let around = (-1..=2).flat_map(|y| (-1..=2).map(move |x| base + DVec2::new(x as f64, y as f64)));
	around
		.filter(|&pixel| accepts(pixel))
		.min_by(|a, b| (*a + 0.5).distance_squared(point).total_cmp(&(*b + 0.5).distance_squared(point)))
}

/// Premultiplied channels kept from going negative, scaled down to opaque past it, and with the color held within the alpha, as undoing a mix with what lies beside the content can overshoot.
fn held_at_opaque(color: [f32; 4]) -> [f32; 4] {
	let kept = color.map(|channel| channel.max(0.));
	let scaled = kept.map(|channel| channel / kept[3].max(1.));
	scaled.map(|channel| channel.min(scaled[3]))
}

/// A plane the size of `plane` with each pixel set to `value` at its position in the `frame`'s local space and its index.
fn in_local_space(plane: &Plane<[f32; 4]>, frame: &EffectFrame, value: impl Fn(DVec2, usize) -> [f32; 4] + Sync) -> Plane<[f32; 4]> {
	let to_local = frame.pixels_to_local();

	let mut result = Plane::new(plane.width, plane.height);
	fill_rows(&mut result.data, plane.width, |y, row| {
		for (x, pixel) in row.iter_mut().enumerate() {
			*pixel = value(to_local.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)), y * plane.width + x);
		}
	});
	result
}

/// The plane warped by a warp relative to the `frame`, which bends what earlier effects painted along with the content. O(width × height).
/// Polar Coordinates swaps the frame and its inscribed disc, so it reads only the pixels the frame covers wholly and clears what lies outside it.
pub fn frame_warped(plane: &Plane<[f32; 4]>, warp: &FrameWarp, frame: &EffectFrame) -> Plane<[f32; 4]> {
	let (to_pixels, half_pixel) = (frame.local_to_pixels(), frame.half_pixel());
	let half = frame.size / 2.;

	let FrameWarp::Polar { polar_to_rectangular } = *warp else {
		return in_local_space(plane, frame, |local, index| match warp.source(local, frame.size) {
			source if source == local => plane.data[index],
			source => sample_bilinear(plane, to_pixels.transform_point2(source)),
		});
	};

	// The reads lie a pixel's extent in from the frame's sides, which a turned pixel reaches farther along than half a pixel
	let inset = frame.pixel_extent().min(half);
	let sample_within = |local: DVec2| sample_bilinear_on_side(plane, to_pixels.transform_point2(local), frame);
	let converted = |local: DVec2| {
		let source = warp.source(local, frame.size);

		// Wrapping meets the frame's left and right sides at the seam straight up from the center, so it reads across them
		let read = match polar_to_rectangular {
			true => sample_within(source.clamp(-half + inset, half - inset)),
			false => {
				let [near, far, toward_far] = wrapped_across_sides(source, half, inset);
				let near_read = sample_within(near);
				if toward_far.x > 0. {
					mix(near_read, sample_within(DVec2::new(far.x, near.y)), toward_far.x)
				} else {
					near_read
				}
			}
		};

		// Only wrapping's rim fades, where its source passes the bottom side, since unwrapping reads within the inscribed disc and wrapping gathers the top side at the center
		let fade = match polar_to_rectangular {
			true => 1.,
			false => (0.5 + (half.y - source.y) / (2. * half_pixel.y)).clamp(0., 1.),
		};
		held_at_opaque(read).map(|channel| channel * fade as f32)
	};
	across_frame(plane, frame, converted)
}

/// For a source `wrapped` into a frame (`half` its size), the point just inside the side it's nearest and just inside the opposite side (`inset` in from them), along each axis,
/// and how far toward the opposite one to mix them: 0 past `inset` from the sides, rising to an even mix at a side.
fn wrapped_across_sides(wrapped: DVec2, half: DVec2, inset: DVec2) -> [DVec2; 3] {
	let (low, high) = (-half + inset, half - inset);
	let above = wrapped.cmpgt(high);
	let below = wrapped.cmplt(low);

	let near = DVec2::select(above, high, DVec2::select(below, low, wrapped));
	let far = DVec2::select(above, low, DVec2::select(below, high, wrapped));
	let toward_far = DVec2::select(above, (wrapped - high) / (2. * inset), DVec2::select(below, (low - wrapped) / (2. * inset), DVec2::ZERO));
	[near, far, toward_far]
}

/// Premultiplied channels from `a` to `b` by `t`.
fn mix(a: [f32; 4], b: [f32; 4], t: f64) -> [f32; 4] {
	std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * t as f32)
}

/// The most samples a motion blur's box averages along its line at each pixel, past which its samples spread out evenly to cover it.
pub const MAX_MOTION_BLUR_SAMPLES: f64 = 1024.;

/// For PSD interop, a motion blur shears the image so its line runs along whichever axis it's closer to (the major axis), averages a box along that axis, and shears back.
/// Each shear interpolates across the minor axis with [`keys_cubic`], measured from the content's origin, which for an image is the corner PSD measures from.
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

	/// How far the shear moves the column (or row) centered at `center` along the major axis, as whole pixels and the fraction left over.
	pub fn shift(&self, center: f64) -> (i64, f64) {
		let shift = self.slope * center - self.phase;
		let whole = shift.floor();
		(whole as i64, shift - whole)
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

	/// The box's samples, as their offsets in pixels along the major axis and their weights: the share of the box each one's stretch of the line covers.
	pub fn box_samples(&self) -> Vec<(i64, f32)> {
		let [start, end] = self.box_span();
		let stride = self.stride();

		let first = ((start + stride / 2.) / stride).floor() as i64;
		let last = ((end - stride / 2.) / stride).ceil() as i64;
		(first..=last)
			.filter_map(|index| {
				let offset = index as f64 * stride;
				let weight = end.min(offset + stride / 2.) - start.max(offset - stride / 2.);
				(weight > 0.).then_some((offset as i64, weight as f32))
			})
			.collect()
	}
}

/// Whether `vector` lies nearer the y axis than the x axis, or `None` along a diagonal, to within rounding.
fn nearer_y_axis(vector: DVec2) -> Option<bool> {
	let (x, y) = (vector.x.abs(), vector.y.abs());
	((x - y).abs() > x.max(y) * 1e-9).then_some(y > x)
}

/// The Keys cubic convolution kernel with a = -0.75, which PSD's shears interpolate with.
pub fn keys_cubic(x: f64) -> f64 {
	const A: f64 = -0.75;
	let x = x.abs();
	match x {
		_ if x < 1. => (A + 2.) * x * x * x - (A + 3.) * x * x + 1.,
		_ if x < 2. => A * x * x * x - 5. * A * x * x + 8. * A * x - 4. * A,
		_ => 0.,
	}
}

/// Premultiplied channels clipped to what they can hold: alpha from 0 to 1, and color from 0 to the alpha.
fn clipped([red, green, blue, alpha]: [f32; 4]) -> [f32; 4] {
	let alpha = alpha.clamp(0., 1.);
	[red.clamp(0., alpha), green.clamp(0., alpha), blue.clamp(0., alpha), alpha]
}

/// The plane smeared along the motion blur's line by its two shears around a box. O(width × height × samples).
pub fn motion_blurred(plane: &Plane<[f32; 4]>, shear: &MotionBlurShear) -> Plane<[f32; 4]> {
	// Pixels by their position along the major axis and across it, with transparency past the edges
	let (majors, minors) = if shear.vertical { (plane.height, plane.width) } else { (plane.width, plane.height) };
	let index = |major: i64, minor: i64| match shear.vertical {
		true => minor as usize + major as usize * plane.width,
		false => major as usize + minor as usize * plane.width,
	};
	let at = |plane: &Plane<[f32; 4]>, major: i64, minor: i64| match major >= 0 && minor >= 0 && (major as usize) < majors && (minor as usize) < minors {
		true => plane.data[index(major, minor)],
		false => [0.; 4],
	};
	let weighted_sum = |samples: &mut dyn Iterator<Item = ([f32; 4], f32)>| samples.fold([0.; 4], |sum, (sample, weight)| std::array::from_fn(|channel| sum[channel] + sample[channel] * weight));
	let each_pixel = |value: &(dyn Fn(i64, i64) -> [f32; 4] + Sync)| along_axes(plane.width, plane.height, shear.vertical, value);
	let shift = |major: i64| shear.shift(major as f64 + 0.5);

	// Each column (or row) moves across the minor axis by the fraction of its shift, leaving the whole pixels for the box to step over
	let sheared = each_pixel(&|major, minor| {
		let (_, fraction) = shift(major);
		clipped(weighted_sum(
			&mut (-1..=2).map(|offset| (at(plane, major, minor + offset), keys_cubic(offset as f64 - fraction) as f32)),
		))
	});

	// Averaged along the line, which steps across the minor axis by the whole pixels of each column's shift
	let samples = shear.box_samples();
	let total: f32 = samples.iter().map(|(_, weight)| weight).sum();
	// Samples farther along than the plane is long read only the transparency past its edges
	let samples: Vec<(i64, f32)> = samples.into_iter().filter(|(offset, _)| offset.unsigned_abs() < majors as u64).collect();
	let boxed = each_pixel(&|major, minor| {
		let (whole, _) = shift(major);
		let sum = weighted_sum(&mut samples.iter().map(|&(offset, weight)| (at(&sheared, major + offset, minor + shift(major + offset).0 - whole), weight)));
		sum.map(|channel| channel / total)
	});

	// Moved back by the fraction of the shift
	each_pixel(&|major, minor| {
		let (_, fraction) = shift(major);
		clipped(weighted_sum(
			&mut (-2..=1).map(|offset| (at(&boxed, major, minor + offset), keys_cubic(offset as f64 + fraction) as f32)),
		))
	})
}

/// A plane of `width` and `height` with pixels of `value` at their positions along the major axis and across it, which are y and x if `vertical`.
fn along_axes(width: usize, height: usize, vertical: bool, value: &(dyn Fn(i64, i64) -> [f32; 4] + Sync)) -> Plane<[f32; 4]> {
	let mut result = Plane::new(width, height);
	fill_rows(&mut result.data, width, |y, row| {
		for (x, pixel) in row.iter_mut().enumerate() {
			*pixel = if vertical { value(y as i64, x as i64) } else { value(x as i64, y as i64) };
		}
	});
	result
}

/// The premultiplied pixel at a `point` in pixels, interpolated between the four pixel centers around it, with transparency beyond the edges.
pub fn sample_bilinear(plane: &Plane<[f32; 4]>, point: DVec2) -> [f32; 4] {
	let position = point - 0.5;
	let base = position.floor();
	let fraction = (position - base).as_vec2();
	let (x, y) = (base.x as i64, base.y as i64);

	let at = |x: i64, y: i64| match x >= 0 && y >= 0 && (x as usize) < plane.width && (y as usize) < plane.height {
		true => plane.data[y as usize * plane.width + x as usize],
		false => [0.; 4],
	};
	let mix = |a: [f32; 4], b: [f32; 4], t: f32| std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * t);

	let top = mix(at(x, y), at(x + 1, y), fraction.x);
	let bottom = mix(at(x, y + 1), at(x + 1, y + 1), fraction.x);
	mix(top, bottom, fraction.y)
}

/// The plane blurred along arcs around the radial blur's center or lines through it, in the effect space that `effect_to_pixels` places on the plane's pixels.
/// `pixels_per_length` is how many pixels each unit of the effect space spans. O(width × height × samples).
pub fn radial_blurred(plane: &Plane<[f32; 4]>, blur: &RadialBlur, effect_to_pixels: DAffine2, pixels_per_length: f64) -> Plane<[f32; 4]> {
	let pixels_to_effect = effect_to_pixels.inverse();

	let mut blurred = Plane::new(plane.width, plane.height);
	fill_rows(&mut blurred.data, plane.width, |y, row| {
		for (x, pixel) in row.iter_mut().enumerate() {
			let point = pixels_to_effect.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
			let count = blur.sample_count(point, pixels_per_length);
			let mut sum = [0.; 4];
			for index in 0..count {
				let sample = sample_bilinear(plane, effect_to_pixels.transform_point2(blur.sample(point, index, count)));
				sum = std::array::from_fn(|channel| sum[channel] + sample[channel]);
			}
			*pixel = sum.map(|channel| channel / count as f32);
		}
	});
	blurred
}

#[cfg(test)]
mod tests {
	use super::*;

	fn shear(angle: f64, distance: f64) -> MotionBlurShear {
		MotionBlurShear::new(angle, distance, DMat2::IDENTITY, DVec2::ZERO).unwrap()
	}

	/// A plane 41 pixels square, transparent but for an opaque white point in the middle, smeared by the motion blur.
	fn smeared_point(shear: MotionBlurShear) -> impl Fn(usize, usize) -> f32 {
		let mut plane = Plane::<[f32; 4]>::new(41, 41);
		plane.data[20 * 41 + 20] = [1.; 4];
		let blurred = motion_blurred(&plane, &shear);
		move |x, y| blurred.data[y * 41 + x][3]
	}

	#[test]
	fn overshot_unmixing_is_held_to_valid_premultiplied_channels() {
		assert_eq!(held_at_opaque([0.3, -0.1, 0.2, -0.2]), [0.; 4]);
		assert_eq!(held_at_opaque([0.6, 0.2, 0.1, 0.4]), [0.4, 0.2, 0.1, 0.4]);
		assert_eq!(held_at_opaque([1.5, 0.5, 1., 2.]), [0.75, 0.25, 0.5, 1.]);
	}

	#[test]
	fn boxes_span_one_pixel_more_than_the_line_leaning_forward_at_odd_lengths() {
		assert_eq!(shear(0., 10.).box_span(), [-5.5, 5.5]);
		assert_eq!(shear(0., 11.).box_span(), [-5.5, 6.5]);
		assert_eq!(shear(0., 11.).box_samples().len(), 12);

		// Between whole lengths, the end samples weigh the share of them the box covers
		let samples = shear(0., 10.5).box_samples();
		let total: f32 = samples.iter().map(|(_, weight)| weight).sum();
		assert!((total - 11.5).abs() < 1e-5);
	}

	#[test]
	fn a_motion_blur_smears_a_point_evenly_along_its_line() {
		// A vertical line ten pixels long spreads the point over eleven pixels
		let at = smeared_point(shear(90., 10.));
		for y in 15..=25 {
			assert!((at(20, y) - 1. / 11.).abs() < 1e-6, "row {y} holds {}", at(20, y));
		}
		assert_eq!(at(20, 14), 0.);
		assert_eq!(at(21, 20), 0.);

		// For PSD interop, a diagonal line seven pixels along leans forward, and shears measured from a pixel's center move it by whole pixels
		let (angle, distance) = graphic_types::resampling::motion_blur_from_psd(45, 10.);
		let at = smeared_point(MotionBlurShear::new(angle, distance, DMat2::IDENTITY, DVec2::splat(0.5)).unwrap());
		for step in -3..=4_i32 {
			let (x, y) = ((20 - step) as usize, (20 + step) as usize);
			assert!((at(x, y) - 1. / 8.).abs() < 1e-5, "({x}, {y}) holds {}", at(x, y));
		}
		assert!(at(24, 16) < 1e-6 && at(15, 25) < 1e-6);
	}

	#[test]
	fn motion_blurs_flip_and_turn_with_the_pixels_their_effect_space_lies_in() {
		// A plane 31 pixels square holding a few points off its middle
		const SIZE: usize = 31;
		let mut plane = Plane::<[f32; 4]>::new(SIZE, SIZE);
		for (x, y, value) in [(9, 12, 1.), (17, 20, 0.6), (22, 8, 1.), (14, 14, 0.3)] {
			plane.data[y * SIZE + x] = [value; 4];
		}
		let centers = || (0..SIZE * SIZE).map(|index| DVec2::new((index % SIZE) as f64 + 0.5, (index / SIZE) as f64 + 0.5));
		let index_at = |center: DVec2| center.y as usize * SIZE + center.x as usize;

		// Pixels the effect space lies flipped across, flipped down, turned a half, and turned a quarter each way in, about the plane's middle
		let middle = DVec2::splat(SIZE as f64 / 2.);
		let placements = [
			DMat2::from_diagonal(DVec2::new(-1., 1.)),
			DMat2::from_diagonal(DVec2::new(1., -1.)),
			DMat2::from_diagonal(DVec2::splat(-1.)),
			DMat2::from_cols(DVec2::Y, -DVec2::X),
			DMat2::from_cols(-DVec2::Y, DVec2::X),
		];

		// Lines an odd number of pixels long along their major axis, so their boxes lean a whole half pixel, with shears measured from the plane's corner
		let slanted_distance = 9. / 30_f64.to_radians().cos();
		let diagonal_distance = 9. * std::f64::consts::SQRT_2;
		let lines = [
			(0., 5.),
			(180., 5.),
			(90., 7.),
			(30., slanted_distance),
			(-60., slanted_distance),
			(45., diagonal_distance),
			(-135., diagonal_distance),
		];
		for (angle, distance) in lines {
			let upright = motion_blurred(&plane, &shear(angle, distance));

			for effect_to_pixels in placements {
				let placed = |point: DVec2| effect_to_pixels * (point - middle) + middle;
				let mut placed_plane = Plane::<[f32; 4]>::new(SIZE, SIZE);
				centers().for_each(|center| placed_plane.data[index_at(placed(center))] = plane.data[index_at(center)]);

				// The blur of the placed pixels is the upright blur, placed
				let placed_shear = MotionBlurShear::new(angle, distance, effect_to_pixels, placed(DVec2::ZERO)).unwrap();
				let blurred = motion_blurred(&placed_plane, &placed_shear);
				for center in centers() {
					let (expected, actual) = (upright.data[index_at(center)][3], blurred.data[index_at(placed(center))][3]);
					assert!(
						(expected - actual).abs() < 1e-4,
						"a line at {angle} degrees through pixels placed by {effect_to_pixels} holds {actual} rather than {expected} at {center}"
					);
				}
			}
		}

		// The box leans toward the same end of the line in the effect space, which is the major axis's near end in flipped pixels
		let flipped = MotionBlurShear::new(0., 11., DMat2::from_diagonal(DVec2::new(-1., 1.)), DVec2::ZERO).unwrap();
		assert_eq!(flipped.box_span(), [-6.5, 5.5]);
		assert_eq!(shear(180., 11.).box_span(), shear(0., 11.).box_span(), "opposite directions smear alike");
	}

	#[test]
	fn opposite_directions_smear_alike_even_along_diagonals() {
		// A white square on a transparent plane, with hard edges that smear far off under a box shifted along its line
		const SIZE: usize = 31;
		let mut plane = Plane::<[f32; 4]>::new(SIZE, SIZE);
		for index in (0..SIZE * SIZE).filter(|index| (10..21).contains(&(index % SIZE)) && (10..21).contains(&(index / SIZE))) {
			plane.data[index] = [1.; 4];
		}

		for (angle, opposite) in [(0., 180.), (30., -150.), (45., -135.), (-45., 135.)] {
			let (forward, backward) = (shear(angle, 10.), shear(opposite, 10.));
			let boxes_match = forward.box_span().into_iter().zip(backward.box_span()).all(|(forward, backward)| (forward - backward).abs() < 1e-12);
			assert_eq!(forward.vertical, backward.vertical, "lines at {angle} and {opposite} degrees run along different axes");
			assert!((forward.slope - backward.slope).abs() < 1e-12, "lines at {angle} and {opposite} degrees slant differently");
			assert!(boxes_match, "lines at {angle} and {opposite} degrees have different boxes");

			let (forward, backward) = (motion_blurred(&plane, &forward), motion_blurred(&plane, &backward));
			let worst = (forward.data.iter().zip(&backward.data))
				.flat_map(|(forward, backward)| (0..4).map(|channel| (forward[channel] - backward[channel]).abs()))
				.fold(0_f32, f32::max);
			assert!(worst < 1e-5, "lines at {angle} and {opposite} degrees smear the square up to {} levels apart", worst * 255.);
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
		assert!(shear.box_samples().len() as f64 <= MAX_MOTION_BLUR_SAMPLES + 1.);
		let total: f32 = shear.box_samples().iter().map(|(_, weight)| weight).sum();
		assert!((total - 5001.).abs() < 0.01);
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

	/// The warp an operation carries out, in the frame its transform places in a plane with a pixel to each unit of the effect space.
	fn warp_in_plane(operation: &graphic_types::EffectOperation) -> (FrameWarp, EffectFrame) {
		let (warp, transform) = FrameWarp::of(operation).unwrap();
		(warp, graphic_types::resampling::warp_frame(transform, glam::DAffine2::IDENTITY).unwrap())
	}

	#[test]
	fn warps_read_transparency_past_their_frame() {
		use glam::DAffine2;
		use graphic_types::EffectOperation;

		// Opaque paint fills a plane wider than the square from 5 to 25, below which wrapping reads for the corners past its inscribed ellipse
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = vec![[1.; 4]; 30 * 30];
		let wrap = EffectOperation::PolarCoordinates {
			polar_to_rectangular: false,
			transform: DAffine2::from_translation(DVec2::splat(15.)) * DAffine2::from_scale(DVec2::splat(20.)),
		};
		let (warp, frame) = warp_in_plane(&wrap);
		let wrapped = frame_warped(&plane, &warp, &frame);

		assert_eq!(wrapped.data[5 * 30 + 5][3], 0., "the frame's corner reads past it");
		assert!(wrapped.data[15 * 30 + 15][3] > 0.99, "the center reads the frame's top row");
		assert_eq!(wrapped.data[0], [0.; 4], "what lies outside the frame is cleared");

		// Unwrapping across a square from 5.5 to 24.5 fills it, half covering the pixels its sides cut through and clearing those beyond
		let unwrap = EffectOperation::PolarCoordinates {
			polar_to_rectangular: true,
			transform: DAffine2::from_translation(DVec2::splat(15.)) * DAffine2::from_scale(DVec2::splat(19.)),
		};
		let (warp, frame) = warp_in_plane(&unwrap);
		let unwrapped = frame_warped(&plane, &warp, &frame);
		let [beyond, edge, within] = [4, 5, 6].map(|x| unwrapped.data[15 * 30 + x][3]);
		assert!((within - 1.).abs() < 1e-6 && (edge - 0.5).abs() < 1e-6 && beyond == 0., "{beyond}, {edge}, {within}");
	}

	#[test]
	fn warps_bend_what_lies_past_their_frame_along_with_the_content() {
		use glam::DAffine2;
		use graphic_types::{EffectOperation, SpherizeMode};

		// Paint varying only across fills a plane taller than the frame from (5, 5) to (25, 35)
		let mut plane = Plane::<[f32; 4]>::new(30, 40);
		plane.data = (0..30 * 40).map(|index| [(index % 30) as f32 / 30., 0., 0., 1.]).collect();
		let transform = DAffine2::from_translation(DVec2::new(15., 20.)) * DAffine2::from_scale(DVec2::new(20., 30.));

		// A cylinder bends every row of its band across the same way, above and below the frame too, with no seam, and leaves what lies beside the band as it is
		let spherize = EffectOperation::Spherize {
			amount: 80.,
			mode: SpherizeMode::Cylinder,
			transform,
		};
		let (warp, frame) = warp_in_plane(&spherize);
		let bent = frame_warped(&plane, &warp, &frame);
		for x in 0..30 {
			assert_eq!(bent.data[2 * 30 + x], bent.data[20 * 30 + x], "column {x} bends above the frame as within it");
			assert_eq!(bent.data[38 * 30 + x], bent.data[20 * 30 + x], "column {x} bends below the frame as within it");
		}
		assert_ne!(bent.data[20 * 30 + 9], plane.data[20 * 30 + 9], "the band bends");
		assert_eq!(bent.data[20 * 30 + 27], plane.data[20 * 30 + 27], "beside the band, the paint stays as it is");

		// A twirl leaves what lies past its ellipse as it is
		let (warp, frame) = warp_in_plane(&EffectOperation::Twirl { angle: 120., transform });
		let twirled = frame_warped(&plane, &warp, &frame);
		assert_eq!(twirled.data[2 * 30 + 10], plane.data[2 * 30 + 10]);
		assert_ne!(twirled.data[20 * 30 + 12], plane.data[20 * 30 + 12], "the ellipse twirls");
	}

	/// The transforms of warps' squares in a plane 180 pixels square, cutting through pixels at every offset along their sides:
	/// one 80 across with its sides meeting at 16 degrees, one 100 across turned 30 degrees, and an oblong turned and slanted.
	fn slanted_and_turned_squares() -> [glam::DAffine2; 3] {
		use glam::DAffine2;

		[
			DAffine2::from_cols_array(&[80., 0., 76.8, 22.4, 80.2, 80.3]),
			DAffine2::from_translation(DVec2::new(90.3, 89.6)) * DAffine2::from_angle(30_f64.to_radians()) * DAffine2::from_scale(DVec2::splat(100.)),
			DAffine2::from_translation(DVec2::new(88.7, 91.2)) * DAffine2::from_angle(0.6) * DAffine2::from_cols_array(&[110., 0., 30., 60., 0., 0.]),
		]
	}

	#[test]
	fn polar_coordinates_read_nothing_wholly_past_a_slanted_square() {
		use graphic_types::EffectOperation;

		// Clear content but for opaque red at the pixel wholly past the slanted square's left side, a fifth of which plain interpolation reads where (45, 70) wraps from
		let mut plane = Plane::<[f32; 4]>::new(180, 180);
		plane.data[89 * 180 + 69] = [1., 0., 0., 1.];
		assert!(sample_bilinear(&plane, DVec2::new(69.533, 88.71))[3] > 0.2);

		for polar_to_rectangular in [false, true] {
			let transform = slanted_and_turned_squares()[0];
			let (warp, frame) = warp_in_plane(&EffectOperation::PolarCoordinates { polar_to_rectangular, transform });
			let warped = frame_warped(&plane, &warp, &frame);
			for (index, pixel) in warped.data.iter().enumerate() {
				let (x, y) = (index % 180, index / 180);
				assert_eq!(*pixel, [0.; 4], "({x}, {y}) shows {pixel:?} with polar to rectangular {polar_to_rectangular}");
			}
		}
	}

	#[test]
	fn polar_coordinates_read_nothing_past_a_square_too_small_to_cover_a_pixel() {
		use glam::DAffine2;
		use graphic_types::EffectOperation;

		// A square 0.4 across turned 45 degrees, ending about 0.017 above the pixel from (10, 11), which only red fills, though the pixel's extent along the square's axes reaches it
		let transform = DAffine2::from_translation(DVec2::new(10.5, 10.7)) * DAffine2::from_angle(std::f64::consts::FRAC_PI_4) * DAffine2::from_scale(DVec2::splat(0.4));
		let mut plane = Plane::<[f32; 4]>::new(20, 20);
		plane.data[11 * 20 + 10] = [1., 0., 0., 1.];

		for polar_to_rectangular in [false, true] {
			let (warp, frame) = warp_in_plane(&EffectOperation::PolarCoordinates { polar_to_rectangular, transform });
			let warped = frame_warped(&plane, &warp, &frame);
			for (index, pixel) in warped.data.iter().enumerate() {
				let (x, y) = (index % 20, index / 20);
				assert_eq!(*pixel, [0.; 4], "({x}, {y}) shows {pixel:?} with polar to rectangular {polar_to_rectangular}");
			}
		}
	}

	#[test]
	fn polar_coordinates_read_opaque_content_straddling_a_slanted_squares_sides_as_opaque() {
		use graphic_types::EffectOperation;

		// Opaque white paint straddling the slanted square's sides, but for red at the pixel wholly past its left side
		let mut plane = Plane::<[f32; 4]>::new(180, 180);
		plane.data = vec![[1.; 4]; 180 * 180];
		plane.data[89 * 180 + 69] = [1., 0., 0., 1.];

		for polar_to_rectangular in [false, true] {
			let transform = slanted_and_turned_squares()[0];
			let (warp, frame) = warp_in_plane(&EffectOperation::PolarCoordinates { polar_to_rectangular, transform });
			let warped = frame_warped(&plane, &warp, &frame);
			let (to_local, half, half_pixel, extent) = (frame.pixels_to_local(), frame.size / 2., frame.half_pixel(), frame.pixel_extent());

			// Each pixel wholly within the square shows only the white, faded only around wrapping's rim, where its source nears or passes the square's bottom side
			for (index, pixel) in warped.data.iter().enumerate() {
				let (x, y) = (index % 180, index / 180);
				let local = to_local.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
				if (local.abs() + extent).cmpgt(half).any() {
					continue;
				}

				let expected = match polar_to_rectangular {
					true => 1.,
					false => (0.5 + (half.y - warp.source(local, frame.size).y) / (2. * half_pixel.y)).clamp(0., 1.) as f32,
				};
				assert!(
					pixel.iter().all(|channel| (channel - expected).abs() < 1e-6),
					"({x}, {y}) shows {pixel:?} rather than {expected} with polar to rectangular {polar_to_rectangular}"
				);
			}
		}
	}

	#[test]
	fn bilinear_samples_fade_to_transparency_past_the_edges() {
		let mut plane = Plane::<[f32; 4]>::new(2, 1);
		plane.data = vec![[1.; 4], [0.5; 4]];

		assert_eq!(sample_bilinear(&plane, DVec2::new(1., 0.5)), [0.75; 4]);
		assert_eq!(sample_bilinear(&plane, DVec2::new(0., 0.5)), [0.5; 4]);
	}
}
