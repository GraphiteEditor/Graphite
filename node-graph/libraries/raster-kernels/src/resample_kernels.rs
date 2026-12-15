//! The effects that resample the content from elsewhere than nearby, on the CPU: blurs along lines and arcs, and warps.
//! They mirror the renderer's GPU passes, sampling between pixels the same way.

use crate::effect_kernels::Plane;
use glam::{DAffine2, DMat2, DVec2};
use graphic_types::resampling::{
	EffectFrame, FrameWarp, HALFTONE_BOX_NUDGE, HALFTONE_SUBSAMPLES, HalftoneScreen, MAX_AVERAGED_PIXEL_COORDINATE, MAX_AVERAGED_PIXELS, MAX_COUNTED_ROWS, MAX_TIE_NUDGE_PIXELS, PIXELATE_TIE_NUDGE,
	RadialBlur, confines_to_frame, halftone_dot_radius, source_within_frame, tie_nudge,
};
use raster_types::parallel_rows::fill_rows;
use std::collections::{HashMap, HashSet};
use vector_types::GradientSpread;

/// Frame coverage below this is roundoff at a side that a pixel only touches.
const NEGLIGIBLE_COVERAGE: f64 = 1. / 65_536.;

/// Frame coverage below this, which no content shows through and single-precision placements can round to, counts as none for the reads leaving out what the frame touches.
const UNTOUCHED_COVERAGE: f64 = 1. / 256.;

/// How much of a pixel centered at `local` the frame (`half` its size) covers along each of its axes, ramping from 1 at `half_pixel` within a side to 0 at `half_pixel` past it.
fn frame_coverage(local: DVec2, half: DVec2, half_pixel: DVec2) -> DVec2 {
	(0.5 + (half - local.abs()) / (2. * half_pixel)).clamp(DVec2::ZERO, DVec2::ONE)
}

/// A plane the size of `plane` with each pixel within the `frame` set to `inside` at its position in the frame's local space (clamped into it) and its index, and each other pixel to `outside` at its position and index.
/// A pixel the frame's edge cuts through mixes the two by how much of it the frame covers, which a raster's own frame never does.
fn across_frame(plane: &Plane<[f32; 4]>, frame: &EffectFrame, inside: impl Fn(DVec2, usize) -> [f32; 4] + Sync, outside: impl Fn(DVec2, usize) -> [f32; 4] + Sync) -> Plane<[f32; 4]> {
	let (half, half_pixel) = (frame.size / 2., frame.half_pixel());
	in_local_space(plane, frame, |local, index| match sides_read(local, half, half_pixel) {
		(Some(within), None, _) => inside(within, index),
		(None, _, _) => outside(local, index),
		(Some(within), Some(past), coverage) => mix(outside(past, index), inside(within, index), coverage),
	})
}

/// Where [`across_frame`] reads a pixel centered at `local` in the local space of a frame (`half` its size), with how much of the pixel the frame covers:
/// within the frame, clamped into it, unless it covers a negligible share, and past it, unless it covers all.
fn sides_read(local: DVec2, half: DVec2, half_pixel: DVec2) -> (Option<DVec2>, Option<DVec2>, f64) {
	let coverage = frame_coverage(local, half, half_pixel).element_product();
	((coverage >= NEGLIGIBLE_COVERAGE).then(|| local.clamp(-half, half)), (coverage < 1.).then_some(local), coverage)
}

/// The centers of a plane's pixels in the `frame`'s local space, row by row.
fn local_centers(plane: &Plane<[f32; 4]>, frame: &EffectFrame) -> impl Iterator<Item = DVec2> {
	let (to_local, width) = (frame.pixels_to_local(), plane.width);
	(0..plane.width * plane.height).map(move |index| to_local.transform_point2(DVec2::new((index % width) as f64 + 0.5, (index / width) as f64 + 0.5)))
}

/// A point in the local space of a frame (`half` its size) mirrored across the sides it lies within `half_pixel` inside of, so the part of a pixel there past the frame finds what lies past it.
fn mirrored_outside(local: DVec2, half: DVec2, half_pixel: DVec2) -> DVec2 {
	if local.abs().cmpgt(half).any() {
		return local;
	}
	let mirrored = (2. * half - local.abs()).max(half.map(f64::next_up)).copysign(local);
	DVec2::select(local.abs().cmpgt(half - half_pixel), mirrored, local)
}

/// Where a pixel outside a frame (`half` its size) reads from a `source` in its local space, kept out of the frame: a source within a pixel's `extent` of it (see [`EffectFrame::pixel_extent`]) moves out past its nearest side, that far beyond, beside pixels the frame doesn't touch.
fn pushed_out_of_frame(source: DVec2, half: DVec2, extent: DVec2) -> DVec2 {
	let gap = half + extent - source.abs();
	if gap.cmple(DVec2::ZERO).any() {
		return source;
	}
	match gap.x < gap.y {
		true => DVec2::new((half.x + extent.x).copysign(source.x), source.y),
		false => DVec2::new(source.x, (half.y + extent.y).copysign(source.y)),
	}
}

/// The premultiplied pixel at a `point` in pixels interpolated as [`sample_bilinear`] does, but only between the pixels the `frame` covers wholly if `within`, or else not at all.
/// The pixels its edge cuts through hold the content's own edge, so reads kept on either side of it leave them out. Where all four are, as at a corner, the nearest pixel on that side stands in.
/// Content too thin to cover any pixel wholly is instead unmixed from what lies past the frame `beside` it in the pixels the frame touches, which may need [`held_at_opaque`] afterward.
fn sample_bilinear_on_side(plane: &Plane<[f32; 4]>, point: DVec2, frame: &EffectFrame, within: bool, beside: impl Fn() -> [f32; 4]) -> [f32; 4] {
	let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
	let on_side = |pixel: DVec2| {
		let covered = frame_coverage(to_local.transform_point2(pixel + 0.5), half, extent).element_product();
		if within { covered > 1. - UNTOUCHED_COVERAGE } else { covered < UNTOUCHED_COVERAGE }
	};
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
	if !within {
		return [0.; 4];
	}

	// The frame touches a pixel unless an axis of either separates them: the frame's, along which the pixel reaches its extent, or the pixel's, along which the frame spans its bounding box
	let to_pixels = frame.local_to_pixels();
	let box_reach = to_pixels.matrix2.x_axis.abs() * half.x + to_pixels.matrix2.y_axis.abs() * half.y;
	let touches = |pixel: DVec2| {
		let along_frame = frame_coverage(to_local.transform_point2(pixel + 0.5), half, extent);
		let along_pixels = frame_coverage(pixel + 0.5 - to_pixels.translation, box_reach, DVec2::splat(0.5));
		along_frame.min(along_pixels).min_element() >= UNTOUCHED_COVERAGE
	};

	// Each pixel the frame touches mixes the content with what lies beside it by its coverage, so that mix is undone
	let half_pixel = frame.half_pixel();
	let (mut sum, mut covered, mut touched) = ([0.; 4], 0., 0.);
	for (pixel, weight) in corners {
		if !touches(pixel) {
			continue;
		}

		let color = color_at(pixel);
		sum = std::array::from_fn(|channel| sum[channel] + color[channel] * weight);
		covered += frame_coverage(to_local.transform_point2(pixel + 0.5), half, half_pixel).element_product() as f32 * weight;
		touched += weight;
	}
	if covered <= 0. {
		return [0.; 4];
	}

	let beside = beside();
	std::array::from_fn(|channel| sum[channel] / covered - beside[channel] * (touched - covered) / covered)
}

/// The most corners a pixel clipped by the four sides of a frame can have.
const CLIPPED_CORNERS: usize = 8;

/// How much of each pixel (given by its corner) the `frame` covers: the share of its area left after clipping it by each of the frame's sides, which is none for a pixel the frame misses or only touches. O(1) per pixel.
pub(crate) fn pixel_area_within(frame: &EffectFrame) -> impl Fn(DVec2) -> f64 {
	let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
	// How far along the frame's local x and y a step across and a step down the pixels move
	let rows = [to_local.matrix2.row(0), to_local.matrix2.row(1)];

	move |pixel| {
		let center = to_local.transform_point2(pixel + 0.5);

		// Wholly within the frame, or wholly past one of its sides
		if (center.abs() + extent).cmple(half).all() {
			return 1.;
		}
		if (center.abs() - extent).cmpge(half).any() {
			return 0.;
		}

		// The pixel's corners relative to its center, clipped by one side after another, each replacing the corners past it with where the edges cross it
		let mut corners = [DVec2::ZERO; CLIPPED_CORNERS];
		corners[..4].copy_from_slice(&[DVec2::new(-0.5, -0.5), DVec2::new(0.5, -0.5), DVec2::new(0.5, 0.5), DVec2::new(-0.5, 0.5)]);
		let mut count = 4;
		for side in 0..4 {
			// How far past the side a corner lies, beyond the positive or negative end of the local axis it bounds (x for the first two sides, y for the others)
			let (axis, sign) = (side / 2, if side % 2 == 0 { 1. } else { -1. });
			let (direction, offset) = (rows[axis] * sign, sign * center[axis] - half[axis]);
			let past = |corner: DVec2| direction.dot(corner) + offset;

			let (mut clipped, mut clipped_count) = ([DVec2::ZERO; CLIPPED_CORNERS], 0);
			let mut previous = corners[count - 1];
			for &current in &corners[..count] {
				let (previous_past, current_past) = (past(previous), past(current));
				if (previous_past > 0.) != (current_past > 0.) && clipped_count < CLIPPED_CORNERS {
					clipped[clipped_count] = previous.lerp(current, previous_past / (previous_past - current_past));
					clipped_count += 1;
				}
				if current_past <= 0. && clipped_count < CLIPPED_CORNERS {
					clipped[clipped_count] = current;
					clipped_count += 1;
				}
				previous = current;
			}

			if clipped_count == 0 {
				return 0.;
			}
			(corners, count) = (clipped, clipped_count);
		}

		// The area of what's left, by the shoelace formula
		let twice_area: f64 = (0..count).map(|index| corners[index].perp_dot(corners[(index + 1) % count])).sum();
		(twice_area.abs() / 2.).min(1.)
	}
}

/// The premultiplied pixel at a `point` in pixels interpolated as [`sample_bilinear`] does, with each of the four pixels weighted by the share of it within a frame (`area_within` by its corner, see [`pixel_area_within`]), so none the frame misses is read.
/// Where the frame covers none of them, the nearest it covers among the 16 around stands in, the first of those equally near.
pub(crate) fn sample_bilinear_within(plane: &Plane<[f32; 4]>, point: DVec2, area_within: impl Fn(DVec2) -> f64) -> [f32; 4] {
	let position = point - 0.5;
	let base = position.floor();
	let fraction = (position - base).as_vec2();

	let (mut sum, mut total) = ([0.; 4], 0.);
	for offset in [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE] {
		let weights = (1. - fraction) + (2. * fraction - 1.) * offset.as_vec2();
		let weight = weights.x * weights.y * area_within(base + offset) as f32;
		if weight > 0. {
			let color = pixel_or_transparent(plane, base + offset);
			sum = std::array::from_fn(|channel| sum[channel] + color[channel] * weight);
			total += weight;
		}
	}
	if total > 0. {
		return sum.map(|channel| channel / total);
	}

	nearest_around(point, |pixel| area_within(pixel) > 0.).map_or([0.; 4], |pixel| pixel_or_transparent(plane, pixel))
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

	let FrameWarp::Polar { inverse } = *warp else {
		return in_local_space(plane, frame, |local, index| match warp.source(local, frame.size) {
			source if source == local => plane.data[index],
			source => sample_bilinear(plane, to_pixels.transform_point2(source)),
		});
	};

	// The reads lie a pixel's extent in from the frame's sides, which a turned pixel reaches farther along than half a pixel
	let inset = frame.pixel_extent().min(half);
	let sample_within = |local: DVec2| sample_bilinear_on_side(plane, to_pixels.transform_point2(local), frame, true, || [0.; 4]);
	let converted = |local: DVec2, _| {
		let source = warp.source(local, frame.size);

		// Wrapping meets the frame's left and right sides at the seam straight up from the center, so it reads across them as Displace's Repeat edge mode does
		let read = match inverse {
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
		let fade = match inverse {
			true => 1.,
			false => (0.5 + (half.y - source.y) / (2. * half_pixel.y)).clamp(0., 1.),
		};
		held_at_opaque(read).map(|channel| channel * fade as f32)
	};
	across_frame(plane, frame, converted, |_, _| [0.; 4])
}

/// The plane with each pixel showing the content from where its `displacement` (given its position in the frame's local space and its index) moves it,
/// reading past the `frame` as the `edge_mode` say. Those keeping the content within the frame also keep what lies outside it there, moved by the same displacement. O(width × height).
pub fn displaced(plane: &Plane<[f32; 4]>, displacement: impl Fn(DVec2, usize) -> DVec2 + Sync, frame: &EffectFrame, edge_mode: GradientSpread) -> Plane<[f32; 4]> {
	// The reads kept on either side of the frame lie a pixel's extent from its sides, which a turned pixel reaches farther along than half a pixel
	let (to_pixels, extent) = (frame.local_to_pixels(), frame.pixel_extent());
	let half = frame.size / 2.;
	let inset = extent.min(half);
	let sample = |local: DVec2| sample_bilinear(plane, to_pixels.transform_point2(local));
	let outside = |local: DVec2, index: usize| {
		let pushed = pushed_out_of_frame(local + displacement(local, index), half, extent);
		sample_bilinear_on_side(plane, to_pixels.transform_point2(pushed), frame, false, || [0.; 4])
	};

	let source = |local: DVec2, index: usize| {
		// What the pixel reads past the frame, read at most once, for the reads of content too thin to cover any pixel wholly
		let beside = std::cell::OnceCell::new();
		let beside = || {
			let center = DVec2::new((index % plane.width) as f64 + 0.5, (index / plane.width) as f64 + 0.5);
			*beside.get_or_init(|| outside(frame.pixels_to_local().transform_point2(center), index))
		};
		let sample_within = |local: DVec2| sample_bilinear_on_side(plane, to_pixels.transform_point2(local), frame, true, beside);

		let moved = local + displacement(local, index);
		let read = match edge_mode {
			GradientSpread::Clear => return sample(source_within_frame(edge_mode, moved, frame.size, extent)),
			GradientSpread::Pad | GradientSpread::Reflect => sample_within(source_within_frame(edge_mode, moved, frame.size, extent)),
			// Within a pixel's extent of a side, a wrapped source mixes the pixels just inside it with those just inside the opposite side, as if the content repeated
			GradientSpread::Repeat => {
				let [near, far, toward_far] = wrapped_across_sides(source_within_frame(edge_mode, moved, frame.size, extent), half, inset);
				let top = mix(sample_within(near), sample_within(DVec2::new(far.x, near.y)), toward_far.x);
				let bottom = mix(sample_within(DVec2::new(near.x, far.y)), sample_within(far), toward_far.x);
				mix(top, bottom, toward_far.y)
			}
		};
		held_at_opaque(read)
	};

	match confines_to_frame(edge_mode) {
		true => across_frame(plane, frame, source, outside),
		false => in_local_space(plane, frame, source),
	}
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

/// The first and last pixel centers along each axis an average scans for the parallelogram that `region_to_pixels` places the unit square on, or `None` where it isn't finite.
/// That's a pixel more around each side, since a pixel center on the region's edge can round either way, within the window the scan keeps to.
fn scanned_pixels(region_to_pixels: DAffine2) -> Option<[DVec2; 2]> {
	let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| region_to_pixels.transform_point2(corner));
	let (min, max) = (corners.into_iter().reduce(DVec2::min)?, corners.into_iter().reduce(DVec2::max)?);
	let window = DVec2::splat(MAX_AVERAGED_PIXEL_COORDINATE);
	let start = ((min - 0.5).ceil() - 1.).max(-window);
	let end = ((max - 0.5).floor() + 1.).min(window);
	(start.x <= end.x && start.y <= end.y && min.is_finite() && max.is_finite()).then_some([start, end])
}

/// The average of the plane's premultiplied pixels with centers from `start` to `end`, each counting for the `share` it gives at its center in the frame's local space (by `pixels_to_local`), or `None` without any.
/// It's their sum over their summed shares, or over their summed alpha where that's more. Pixels past the plane's edges count as transparent. O(pixels scanned).
fn region_average(plane: &Plane<[f32; 4]>, [start, end]: [DVec2; 2], pixels_to_local: DAffine2, share: impl Fn(DVec2) -> Option<f64>) -> Option<[f32; 4]> {
	// Summed in 64 bits, since adding tens of thousands of pixels in 32 bits drifts by up to a thousandth
	let (mut sum, mut shares) = ([0_f64; 4], 0.);
	for y in start.y as i64..=end.y as i64 {
		for x in start.x as i64..=end.x as i64 {
			let Some(pixel_share) = share(pixels_to_local.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5))) else {
				continue;
			};
			if x >= 0 && y >= 0 && (x as usize) < plane.width && (y as usize) < plane.height {
				let pixel = plane.data[y as usize * plane.width + x as usize];
				sum = std::array::from_fn(|channel| sum[channel] + pixel[channel] as f64);
			}
			shares += pixel_share;
		}
	}
	(shares > 0.).then(|| sum.map(|channel| (channel / shares.max(sum[3])) as f32))
}

/// The average, as [`region_average`] takes it, of the pixels that `in_region` accepts on one side of the `frame`'s edge: `within` the frame, or past it, in the parallelogram that `region_to_pixels` places the unit square on.
/// The pixels the edge cuts through hold the content's own edge, so only those the frame covers wholly count within it (or without any, those it cuts through, each for the share it covers), and only those it covers none of count past it.
fn average_on_side(plane: &Plane<[f32; 4]>, region_to_pixels: DAffine2, frame: &EffectFrame, within: bool, in_region: impl Fn(DVec2) -> bool) -> Option<[f32; 4]> {
	let scanned = scanned_pixels(region_to_pixels)?;
	match (scanned[1] - scanned[0] + 1.).element_product() > MAX_AVERAGED_PIXELS {
		true => average_by_rows(plane, scanned, region_to_pixels, frame, within, in_region),
		false => average_testing_each(plane, scanned, frame, within, in_region),
	}
}

/// The average [`average_on_side`] takes, testing each pixel of the `scanned` range.
fn average_testing_each(plane: &Plane<[f32; 4]>, scanned: [DVec2; 2], frame: &EffectFrame, within: bool, in_region: impl Fn(DVec2) -> bool) -> Option<[f32; 4]> {
	let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
	let covered = |local: DVec2| frame_coverage(local, half, extent).element_product();
	if !within {
		return region_average(plane, scanned, to_local, |local| (in_region(local) && covered(local) < UNTOUCHED_COVERAGE).then_some(1.));
	}

	region_average(plane, scanned, to_local, |local| (in_region(local) && covered(local) > 1. - UNTOUCHED_COVERAGE).then_some(1.))
		.or_else(|| region_average(plane, scanned, to_local, |local| (in_region(local) && frame.contains(local)).then(|| covered(local))))
}

/// How many columns past the ends of a run of pixels, found from bounds in the frame's local space, its test may still accept, from rounding and the frame's coverage easing off at its corners.
const RUN_SLACK: i64 = 2;

/// How far the bounds a run is found from grow, in pixels along the frame's sides: twice the farthest a tie nudges a pixel's center ([`MAX_TIE_NUDGE_PIXELS`]), so no row its test accepts is left out.
const RUN_BOUNDS_SLACK: f64 = 2. * MAX_TIE_NUDGE_PIXELS;

/// The columns, as reals, at which a row of pixels with centers at `start` plus each column times `step` in the frame's local space lies in the rectangle from `low` to `high` there.
fn columns_within(start: DVec2, step: DVec2, [low, high]: [DVec2; 2]) -> [f64; 2] {
	let mut columns = [f64::NEG_INFINITY, f64::INFINITY];
	for axis in 0..2 {
		if low[axis] > high[axis] || (step[axis] == 0. && !(low[axis]..=high[axis]).contains(&start[axis])) {
			return [f64::INFINITY, f64::NEG_INFINITY];
		}
		if step[axis] != 0. {
			let [a, b] = [low[axis], high[axis]].map(|bound| (bound - start[axis]) / step[axis]);
			columns = [columns[0].max(a.min(b)), columns[1].min(a.max(b))];
		}
	}
	columns
}

/// The first and last of the columns from `lowest` to `highest` that `counts` accepts, which lie in one run within [`RUN_SLACK`] of the `estimate`'s ends, or `None` where it accepts none there.
/// A `marginal` row, within the estimate's bounds only by their slack, holds a run reaching an end of the estimate if any, so only the columns near its ends are searched.
fn settled_run((estimate, marginal): ([f64; 2], bool), [lowest, highest]: [i64; 2], counts: impl Fn(i64) -> bool) -> Option<[i64; 2]> {
	let column = |value: f64| value.clamp((lowest - RUN_SLACK) as f64, (highest + RUN_SLACK) as f64) as i64;
	let search_start = (column(estimate[0].ceil()) - RUN_SLACK).max(lowest);
	let search_end = (column(estimate[1].floor()) + RUN_SLACK).min(highest);
	let [skip_start, skip_end] = match marginal {
		true => [search_start + 2 * RUN_SLACK + 1, search_end - 2 * RUN_SLACK],
		false => [search_end + 1; 2],
	};

	// Found within the estimate, then followed past it where rounding left the run's ends farther out
	let mut searched = (search_start..=search_end.min(skip_start - 1)).chain(skip_end.max(skip_start)..=search_end);
	let first = searched.find(|&column| counts(column))?;
	let last = (first..=search_end).rev().find(|&column| counts(column)).unwrap_or(first);
	let first = (lowest..first).rev().take_while(|&column| counts(column)).last().unwrap_or(first);
	let last = (last + 1..=highest).take_while(|&column| counts(column)).last().unwrap_or(last);
	Some([first, last])
}

/// Each row from `start` to `end` that an average counts, with how many rows it stands for: one for each row of the plane's `height`,
/// and past it, rows in groups few enough to number at most [`MAX_COUNTED_ROWS`], each standing in by its middle one.
fn averaged_rows(start: i64, end: i64, height: i64) -> impl Iterator<Item = (i64, f64)> {
	let [before, after] = [[start, end.min(-1)], [start.max(height), end]];
	let past: i64 = [before, after].iter().map(|[first, last]| (last - first + 1).max(0)).sum();
	let group = ((past as f64 / MAX_COUNTED_ROWS).ceil() as i64).max(1);

	let groups = move |[first, last]: [i64; 2]| {
		(0..((last - first + 1).max(0) + group - 1) / group).map(move |index| {
			let top = first + index * group;
			let rows = group.min(last - top + 1);
			(top + (rows - 1) / 2, rows as f64)
		})
	};
	groups(before).chain((start.max(0)..=end.min(height - 1)).map(|y| (y, 1.))).chain(groups(after))
}

/// The average [`average_on_side`] takes over a region spanning too many pixels to test one by one, from `start` to `end`, that's exact for every row the plane holds.
/// Each row's run of the pixels that count is found from the bounds of the region and the frame along it, settled by the test at its ends. O(rows + pixels counted).
fn average_by_rows(plane: &Plane<[f32; 4]>, [start, end]: [DVec2; 2], region_to_pixels: DAffine2, frame: &EffectFrame, within: bool, in_region: impl Fn(DVec2) -> bool) -> Option<[f32; 4]> {
	let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
	let covered = |local: DVec2| frame_coverage(local, half, extent).element_product();
	let local_at = |x: i64, y: i64| to_local.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));

	// Bounds in the local space of the region, of the frame, and of where the pixels its edge cuts through end on its inner and outer sides
	let region_to_local = to_local * region_to_pixels;
	let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| region_to_local.transform_point2(corner));
	let region = [corners.into_iter().fold(DVec2::INFINITY, DVec2::min), corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max)];
	let [wholly_covered, touched] = [-1., 1.].map(|side| half + side * extent * (1. - 2. * UNTOUCHED_COVERAGE)).map(|reach| [-reach, reach]);
	let overlap = |[a_low, a_high]: [DVec2; 2], [b_low, b_high]: [DVec2; 2]| [a_low.max(b_low), a_high.min(b_high)];

	// Row `y`'s columns within bounds grown by the slack the test's nudge and rounding reach, and whether it lies within them only by that slack
	let slack = 2. * RUN_BOUNDS_SLACK * frame.half_pixel();
	let estimate = |y: i64, [low, high]: [DVec2; 2]| {
		let [start, step] = [local_at(0, y), to_local.matrix2.x_axis];
		let shrunk = columns_within(start, step, [low + slack, high - slack]);
		(columns_within(start, step, [low - slack, high + slack]), shrunk[0] > shrunk[1])
	};

	let (columns, width, height) = ([start.x as i64, end.x as i64], plane.width as i64, plane.height as i64);
	let pixel_at = |x: i64, y: i64| ((0..width).contains(&x) && (0..height).contains(&y)).then(|| plane.data[(y * width + x) as usize]);
	let each_row = || averaged_rows(start.y as i64, end.y as i64, height);

	// Each row's run within the frame, or its runs past the frame on each side of what the frame's edge touches
	let (mut sum, mut count) = ([0_f64; 4], 0.);
	for (y, rows) in each_row() {
		let runs = if within {
			let counts = |x| {
				let local = local_at(x, y);
				in_region(local) && covered(local) > 1. - UNTOUCHED_COVERAGE
			};
			[settled_run(estimate(y, overlap(region, wholly_covered)), columns, counts), None]
		} else {
			let Some(run) = settled_run(estimate(y, region), columns, |x| in_region(local_at(x, y))) else {
				continue;
			};
			match settled_run(estimate(y, touched), run, |x| covered(local_at(x, y)) >= UNTOUCHED_COVERAGE) {
				Some([first, last]) => [(first > run[0]).then_some([run[0], first - 1]), (last < run[1]).then_some([last + 1, run[1]])],
				None => [Some(run), None],
			}
		};

		for [first, last] in runs.into_iter().flatten() {
			count += (last - first + 1) as f64 * rows;
			if (0..height).contains(&y) {
				let row = &plane.data[(y * width) as usize..][..plane.width];
				for pixel in &row[first.clamp(0, width) as usize..(last + 1).clamp(0, width) as usize] {
					sum = std::array::from_fn(|channel| sum[channel] + pixel[channel] as f64);
				}
			}
		}
	}
	if count > 0. {
		return Some(sum.map(|channel| (channel / count.max(sum[3])) as f32));
	}
	if !within {
		return None;
	}

	// Without any pixels the frame covers wholly, those its edge cuts through, each for the share it covers
	let (mut sum, mut shares) = ([0_f64; 4], 0.);
	for (y, rows) in each_row() {
		let counts = |x| {
			let local = local_at(x, y);
			in_region(local) && frame.contains(local)
		};
		let Some([first, last]) = settled_run(estimate(y, overlap(region, [-half, half])), columns, counts) else {
			continue;
		};
		for x in first..=last {
			shares += covered(local_at(x, y)) * rows;
			if let Some(pixel) = pixel_at(x, y) {
				sum = std::array::from_fn(|channel| sum[channel] + pixel[channel] as f64);
			}
		}
	}
	(shares > 0.).then(|| sum.map(|channel| (channel / shares.max(sum[3])) as f32))
}

/// The plane with each pixel taking the average of its Pixelate cell, squares `cell_size` across along the frame's sides with a corner at `offset` from the content's origin, which continue past the frame.
/// The frame's sides cut the cells they cross, so the content's own cells average only the content.
/// A cell none of its sampled pixels lie in keeps its pixels' colors, each split between the frame's sides by the share of it the frame covers. O(width × height) per pass.
/// It's left as it is where its cells don't fit [`pixelation_table_fits`].
pub fn pixelated(plane: &Plane<[f32; 4]>, cell_size: f64, offset: DVec2, frame: &EffectFrame) -> Plane<[f32; 4]> {
	let cells = PixelateCells::new(cell_size, offset, frame, plane.width, plane.height);
	if !pixelation_table_fits(cells.count, 1, plane.width, plane.height) {
		return plane.clone();
	}
	let (to_local, half, half_pixel) = (frame.pixels_to_local(), frame.size / 2., frame.half_pixel());
	let cell_past = |local: DVec2| cells.cell_at(mirrored_outside(local, half, half_pixel), frame);

	// The cells each pixel reads within the frame and past it, in case the cells around the plane far outnumber its pixels
	let read = || {
		let mut read = HashSet::new();
		for (within, past, _) in local_centers(plane, frame).map(|local| sides_read(local, half, half_pixel)) {
			read.extend(within.map(|local| cells.cell_at(local, frame)).into_iter().chain(past.map(cell_past)));
		}
		read
	};
	let averages = CellTable::new(cells.first, cells.count, plane.data.len(), read, |cell| {
		let within = (0..2).all(|axis| (0..=cells.last[axis]).contains(&cell[axis]));
		average_on_side(plane, cells.to_pixels(cell, frame), frame, within, |local| cells.cell_at(local, frame) == cell)
	});
	let average_of = |cell: [i64; 2]| averages.get(cell).flatten();

	// Within the frame, a pixel's own color is over the share of it the frame covers, as the edge's averages take it
	let own_color_within = |index: usize| {
		let center = DVec2::new((index % plane.width) as f64 + 0.5, (index / plane.width) as f64 + 0.5);
		let coverage = frame_coverage(to_local.transform_point2(center), half, half_pixel).element_product();
		let pixel = plane.data[index];
		pixel.map(|channel| (channel as f64 / coverage.max(pixel[3] as f64)) as f32)
	};

	// Past it, what's left of the pixel's color beyond that share, so the two sides mix back to the pixel
	let own_color_past = |local: DVec2, index: usize| {
		let coverage = frame_coverage(local, half, half_pixel).element_product();
		let pixel = plane.data[index];
		if !(NEGLIGIBLE_COVERAGE..1.).contains(&coverage) {
			return pixel;
		}
		let share_within = coverage / coverage.max(pixel[3] as f64);
		pixel.map(|channel| (channel as f64 * (1. - share_within) / (1. - coverage)) as f32)
	};

	across_frame(
		plane,
		frame,
		|local, index| average_of(cells.cell_at(local, frame)).unwrap_or_else(|| own_color_within(index)),
		|local, index| average_of(cell_past(local)).unwrap_or_else(|| own_color_past(local, index)),
	)
}

/// How many cells a pixelation's tables hold at most for each pixel of the square on the region's longer side, past which its cells far outnumber the pixels, so most are slivers holding none.
/// A lattice turned from the region's axes spans about that square, rather than the region's area.
const TABLE_BUDGET_PER_SQUARE_PIXEL: usize = 4;

/// The most cells a pixelation's tables may hold however small the region is, so the margins around a small region's cells fit.
const MIN_TABLE_BUDGET: usize = 65_536;

/// The most cells a pixelation's table counts along each side, which the GPU's single-precision parameters hold exactly.
const MAX_TABLE_CELLS_ALONG_A_SIDE: usize = 16_777_216;

/// Whether a pixelation over a region `width` by `height` pixels makes its `tables` of cells `count` across and down, the same on the CPU and GPU.
/// Past this budget Pixelate leaves the content as it is and a halftone prints its tone, since the GPU would hold far more cells than pixels in its textures.
pub fn pixelation_table_fits(count: [usize; 2], tables: usize, width: usize, height: usize) -> bool {
	let longest = width.max(height);
	let budget = longest.saturating_mul(longest).saturating_mul(TABLE_BUDGET_PER_SQUARE_PIXEL).max(MIN_TABLE_BUDGET);
	let cells = count[0].saturating_mul(count[1]).saturating_mul(tables);
	cells <= budget && count.iter().all(|&count| count <= MAX_TABLE_CELLS_ALONG_A_SIDE)
}

/// The most cells a [`CellTable`] holds as a rectangle for each of the plane's pixels, past which it keeps only those the pixels read.
/// A frame stretched far along one side, or a lattice turned over a long thin plane, spans far more cells than pixels, most holding none.
const RECTANGLE_LIMIT_PER_PIXEL: usize = 4;

/// How many cells a [`CellTable`] may always hold as a rectangle, however few pixels the plane has, so the margins around a small plane's cells fit.
const MIN_RECTANGLE_LIMIT: usize = 65_536;

/// A value for each cell of a lattice that a plane's pixels read: every cell of a rectangle of them, or only those read where that rectangle far outnumbers the pixels.
enum CellTable<T> {
	/// The cells of a rectangle from `first`, `count` across and down, a row at a time.
	Rectangle {
		first: [i64; 2],
		count: [usize; 2],
		values: Vec<T>,
	},
	Read(HashMap<[i64; 2], T>),
}

impl<T: Copy> CellTable<T> {
	/// Whether a table holds every cell of a rectangle `count` across and down for a plane of `pixels`, rather than only the cells read.
	fn holds_rectangle(count: [usize; 2], pixels: usize) -> bool {
		count[0]
			.checked_mul(count[1])
			.is_some_and(|cells| cells <= pixels.saturating_mul(RECTANGLE_LIMIT_PER_PIXEL).max(MIN_RECTANGLE_LIMIT))
	}

	/// The `value` of each cell of the rectangle from `first`, `count` across and down, or where that's too many for a plane of `pixels`, of each cell it `read`s. O(cells held).
	fn new(first: [i64; 2], count: [usize; 2], pixels: usize, read: impl FnOnce() -> HashSet<[i64; 2]>, value: impl Fn([i64; 2]) -> T) -> Self {
		if !Self::holds_rectangle(count, pixels) {
			return Self::Read(read().into_iter().map(|cell| (cell, value(cell))).collect());
		}
		let values = (0..count[0] * count[1]).map(|index| value([first[0] + (index % count[0]) as i64, first[1] + (index / count[0]) as i64]));
		Self::Rectangle {
			first,
			count,
			values: values.collect(),
		}
	}

	/// The value of a `cell`, if the table holds it.
	fn get(&self, [column, row]: [i64; 2]) -> Option<T> {
		match self {
			Self::Rectangle { first, count, values } => {
				let column = usize::try_from(column.checked_sub(first[0])?).ok()?;
				let row = usize::try_from(row.checked_sub(first[1])?).ok()?;
				(column < count[0] && row < count[1]).then(|| values[row * count[0] + column])
			}
			Self::Read(values) => values.get(&[column, row]).copied(),
		}
	}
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

	/// The placement of the unit square on a `cell` in the pixels, which for the cells the frame's sides cut ends or starts at those sides.
	pub fn to_pixels(&self, cell: [i64; 2], frame: &EffectFrame) -> DAffine2 {
		// The frame's near and far sides, in cells from where those within it start
		let half = frame.size / 2.;
		let [near, far] = [-half, half].map(|side| (side - self.start) / self.size);

		let spans = [0, 1].map(|axis| {
			let index = cell[axis] as f64;
			if cell[axis] < 0 {
				let start = index + if near[axis] > 0. { 1. } else { 0. };
				[start, (start + 1.).min(near[axis])]
			} else if cell[axis] > self.last[axis] {
				[(index - 1.).max(far[axis]), index]
			} else {
				[index.max(near[axis]), (index + 1.).min(far[axis])]
			}
		});
		let [start, end] = [0, 1].map(|end| DVec2::new(spans[0][end], spans[1][end]));

		let corner = self.start + start * self.size;
		frame.local_to_pixels() * DAffine2::from_translation(corner) * DAffine2::from_scale((end - start) * self.size)
	}
}

/// The plane printed as a color halftone: each color channel a white ground with dots of ink on its own `screens`, continuing past the `frame`, as dark as the channel is over white around each dot on the same side of the frame's edge.
/// The pixels keep their own alpha. Dots too close together on screen to print, or too many for [`pixelation_table_fits`], give way to the tone they'd average to. O(width × height × subsamples).
pub fn halftoned(plane: &Plane<[f32; 4]>, screens: &[HalftoneScreen; 3], frame: &EffectFrame) -> Plane<[f32; 4]> {
	let cells = screens.map(|screen| halftone_cells(plane.width, plane.height, &screen, frame));
	if !screens.iter().all(|screen| screen.prints_dots(frame)) || !pixelation_table_fits(halftone_table_count(&cells), 3, plane.width, plane.height) {
		return halftone_tone(plane);
	}
	let (to_local, to_pixels) = (frame.pixels_to_local(), frame.local_to_pixels());
	let pixels_to_local_matrix = to_local.matrix2;
	let neighborhoods = screens.map(|screen| screen.neighborhood(frame));
	let snaps_together = screens[0].snaps_together(frame);

	// Each dot's center and its radii within the frame and past it, found from how dark its channel is over white within the square around its center on that side of the frame's edge, with how many lattice cells' dots it stands for
	let dots: [CellTable<(DVec2, [f64; 2], u32)>; 3] = std::array::from_fn(|channel| {
		let screen = &screens[channel];
		let radius = screen.side / std::f64::consts::SQRT_2;
		let nudge = tie_nudge(2. * radius, HALFTONE_BOX_NUDGE, frame);
		let (first, count) = cells[channel];

		// The cells around the nearest to each point a pixel reads, in case the cells around the plane far outnumber its pixels
		let read = || {
			let (half, half_pixel, reach) = (frame.size / 2., frame.half_pixel(), neighborhoods[channel]);
			let points = local_centers(plane, frame).flat_map(|local| {
				let (within, past, _) = sides_read(local, half, half_pixel);
				within.into_iter().chain(past)
			});
			let nearest: HashSet<[i64; 2]> = points.map(|point| screen.table_cell_at(point - frame.origin, snaps_together)).collect();
			let around = |[column, row]: [i64; 2]| (-reach..=reach).flat_map(move |row_offset| (-reach..=reach).map(move |column_offset| [column + column_offset, row + row_offset]));
			nearest.into_iter().flat_map(around).collect()
		};

		CellTable::new(first, count, plane.data.len(), read, |cell| {
			let (center, stacked) = match snaps_together {
				true => (DVec2::new(cell[0] as f64, cell[1] as f64) + frame.origin, screen.dots_snapping_to(cell)),
				false => (screen.dot_center(cell) + frame.origin, 1),
			};
			if stacked == 0 {
				return (center, [0.; 2], 0);
			}

			let square = to_pixels * DAffine2::from_translation(center - radius) * DAffine2::from_scale(DVec2::splat(2. * radius));
			let in_square = |local: DVec2| {
				let offset = local - center + nudge;
				offset.cmpge(DVec2::splat(-radius)).all() && offset.cmplt(DVec2::splat(radius)).all()
			};
			let radius_on_side = |within: bool| {
				let average = average_on_side(plane, square, frame, within, in_square);
				let over_white = average.map_or(1., |[red, green, blue, alpha]| [red, green, blue][channel] + 1. - alpha);
				halftone_dot_radius(1. - over_white as f64, screen.side)
			};
			(center, [radius_on_side(true), radius_on_side(false)], stacked)
		})
	});

	// Each pixel's white ground, inked by the dots' radii on one side of the frame's edge
	let printed = |local: DVec2, index: usize, side: usize| {
		let alpha = plane.data[index][3];
		let subsample_step = pixels_to_local_matrix / HALFTONE_SUBSAMPLES as f64;
		let pixel_corner = local - pixels_to_local_matrix * DVec2::splat(0.5);

		// Subsamples ramp across a dot's edge so its share of the pixel changes smoothly with its radius, and dots farther than the pixel reaches have none
		let subsample_width = (subsample_step.x_axis.length() + subsample_step.y_axis.length()) / 2.;
		let pixel_reach = (pixels_to_local_matrix.x_axis.length() + pixels_to_local_matrix.y_axis.length()) / 2.;

		// Each inked dot of the cells around darkens the white ground by its share of the pixel, so where dots overlap their shares multiply
		let white: [f32; 3] = std::array::from_fn(|channel| {
			let ([column, row], reach) = (screens[channel].table_cell_at(local - frame.origin, snaps_together), neighborhoods[channel]);
			let neighbors = (-reach..=reach).flat_map(|row_offset| (-reach..=reach).map(move |column_offset| [column + column_offset, row + row_offset]));
			let mut white = 1.;
			for (center, radii, stacked) in neighbors.filter_map(|cell| dots[channel].get(cell)) {
				let radius = radii[side];
				if radius <= 0. || center.distance(local) >= radius + pixel_reach {
					continue;
				}

				// A dot smaller than a subsample covers no more of it than its own area, so it fades away as it shrinks
				let most = std::f64::consts::PI * radius * radius / (subsample_width * subsample_width);
				let mut covered = 0.;
				for down in 0..HALFTONE_SUBSAMPLES {
					for across in 0..HALFTONE_SUBSAMPLES {
						let point = pixel_corner + subsample_step * DVec2::new(across as f64 + 0.5, down as f64 + 0.5);
						covered += ((radius - center.distance(point)) / subsample_width + 0.5).clamp(0., 1.).min(most);
					}
				}
				white *= (1. - covered / (HALFTONE_SUBSAMPLES * HALFTONE_SUBSAMPLES) as f64).powi(stacked as i32);
			}
			white as f32
		});
		[white[0] * alpha, white[1] * alpha, white[2] * alpha, alpha]
	};
	across_frame(plane, frame, |local, index| printed(local, index, 0), |local, index| printed(local, index, 1))
}

/// The tone a color halftone's dots average to, each channel over white and kept at its pixel's alpha, for dots too close together to print.
fn halftone_tone(plane: &Plane<[f32; 4]>) -> Plane<[f32; 4]> {
	plane.map(|[red, green, blue, alpha]| {
		let over_white = |channel: f32| (channel + 1. - alpha) * alpha;
		[over_white(red), over_white(green), over_white(blue), alpha]
	})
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

/// How many cells across and down a halftone's table holds for each channel, as many as the most that any channel's `cells` from [`halftone_cells`] span, which both renderers budget for.
pub fn halftone_table_count(cells: &[([i64; 2], [usize; 2]); 3]) -> [usize; 2] {
	[0, 1].map(|axis| cells.iter().map(|(_, count)| count[axis]).max().unwrap_or(1))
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
		use graphic_types::EffectOperation;

		// Opaque paint fills a plane wider than the square from 5 to 25, below which wrapping reads for the corners past its inscribed ellipse
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = vec![[1.; 4]; 30 * 30];
		let wrap = EffectOperation::PolarCoordinates {
			inverse: false,
			transform: DAffine2::from_translation(DVec2::splat(15.)) * DAffine2::from_scale(DVec2::splat(20.)),
		};
		let (warp, frame) = warp_in_plane(&wrap);
		let wrapped = frame_warped(&plane, &warp, &frame);

		assert_eq!(wrapped.data[5 * 30 + 5][3], 0., "the frame's corner reads past it");
		assert!(wrapped.data[15 * 30 + 15][3] > 0.99, "the center reads the frame's top row");
		assert_eq!(wrapped.data[0], [0.; 4], "what lies outside the frame is cleared");

		// Unwrapping across a square from 5.5 to 24.5 fills it, half covering the pixels its sides cut through and clearing those beyond
		let unwrap = EffectOperation::PolarCoordinates {
			inverse: true,
			transform: DAffine2::from_translation(DVec2::splat(15.)) * DAffine2::from_scale(DVec2::splat(19.)),
		};
		let (warp, frame) = warp_in_plane(&unwrap);
		let unwrapped = frame_warped(&plane, &warp, &frame);
		let [beyond, edge, within] = [4, 5, 6].map(|x| unwrapped.data[15 * 30 + x][3]);
		assert!((within - 1.).abs() < 1e-6 && (edge - 0.5).abs() < 1e-6 && beyond == 0., "{beyond}, {edge}, {within}");
	}

	#[test]
	fn warps_bend_what_lies_past_their_frame_along_with_the_content() {
		use graphic_types::EffectOperation;

		// Paint varying only across fills a plane taller than the frame from (5, 5) to (25, 35)
		let mut plane = Plane::<[f32; 4]>::new(30, 40);
		plane.data = (0..30 * 40).map(|index| [(index % 30) as f32 / 30., 0., 0., 1.]).collect();
		let transform = DAffine2::from_translation(DVec2::new(15., 20.)) * DAffine2::from_scale(DVec2::new(20., 30.));

		// A cylinder bends every row of its band across the same way, above and below the frame too, with no seam, and leaves what lies beside the band as it is
		let spherize = EffectOperation::Spherize {
			amount: 80.,
			cylindrical: true,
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

	/// The share of the pixel with its corner at `pixel` within the `frame`, from the lengths of the frame's part of the rows across the pixel.
	fn pixel_area_by_rows(frame: &EffectFrame, pixel: DVec2) -> f64 {
		let (to_local, half) = (frame.pixels_to_local(), frame.size / 2.);

		// The length of the part of the row across the pixel where both of the frame's local axes lie within it, each moving by `slope` along the row
		let row_length = |y: f64| {
			let start = to_local.transform_point2(DVec2::new(pixel.x, y));
			let (mut first, mut last) = (0_f64, 1_f64);
			for axis in 0..2 {
				let slope = to_local.matrix2.row(axis).x;
				if slope == 0. {
					if start[axis].abs() > half[axis] {
						return 0.;
					}
					continue;
				}

				let [low, high] = [-half[axis], half[axis]].map(|bound| (bound - start[axis]) / slope);
				first = first.max(low.min(high));
				last = last.min(low.max(high));
			}
			(last - first).max(0.)
		};

		// The rows where that length changes its slope (or jumps, along a level side): through the frame's corners, and where its sides cross the pixel's left and right edges
		let corners = [DVec2::new(-1., -1.), DVec2::new(1., -1.), DVec2::ONE, DVec2::new(-1., 1.)].map(|corner| frame.local_to_pixels().transform_point2(corner * half));
		let mut breaks = vec![pixel.y, pixel.y + 1.];
		for (index, &corner) in corners.iter().enumerate() {
			let next = corners[(index + 1) % 4];
			breaks.push(corner.y);
			if next.x != corner.x {
				breaks.extend([pixel.x, pixel.x + 1.].map(|edge| corner.y + (next.y - corner.y) * (edge - corner.x) / (next.x - corner.x)));
			}
		}
		breaks.retain(|y| (pixel.y..=pixel.y + 1.).contains(y));
		breaks.sort_by(f64::total_cmp);

		// Between them the length changes evenly, so its value midway through each span gives the span's area exactly
		breaks.windows(2).map(|span| row_length((span[0] + span[1]) / 2.) * (span[1] - span[0])).sum()
	}

	#[test]
	fn the_share_of_each_pixel_within_slanted_and_turned_frames_is_its_area_within_them() {
		use graphic_types::resampling::warp_frame;

		for transform in slanted_and_turned_squares() {
			let frame = warp_frame(transform, glam::DAffine2::IDENTITY).unwrap();
			let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
			let area_within = pixel_area_within(&frame);

			// The pixels near the frame's sides, among them all those its sides cut through
			let pixels = (0..180).flat_map(|y| (0..180).map(move |x| DVec2::new(x as f64, y as f64)));
			let near_sides = pixels.filter(|&pixel| {
				let center = to_local.transform_point2(pixel + 0.5).abs();
				!(center + 2. * extent).cmple(half).all() && !(center - 2. * extent).cmpge(half).any()
			});
			for pixel in near_sides {
				let (area, expected) = (area_within(pixel), pixel_area_by_rows(&frame, pixel));
				assert!((area - expected).abs() < 1e-9, "{pixel} has {area} within {transform} rather than {expected}");
			}
		}

		// The pixel just past the slanted square's left side, which its corner nearest the square misses by 0.03, has none within it
		let frame = warp_frame(slanted_and_turned_squares()[0], glam::DAffine2::IDENTITY).unwrap();
		assert_eq!(pixel_area_within(&frame)(DVec2::new(69., 89.)), 0.);
	}

	#[test]
	fn polar_coordinates_read_nothing_wholly_past_a_slanted_square() {
		use graphic_types::EffectOperation;

		// Clear content but for opaque red at the pixel wholly past the slanted square's left side, a fifth of which plain interpolation reads where (45, 70) wraps from
		let mut plane = Plane::<[f32; 4]>::new(180, 180);
		plane.data[89 * 180 + 69] = [1., 0., 0., 1.];
		assert!(sample_bilinear(&plane, DVec2::new(69.533, 88.71))[3] > 0.2);

		for inverse in [false, true] {
			let transform = slanted_and_turned_squares()[0];
			let (warp, frame) = warp_in_plane(&EffectOperation::PolarCoordinates { inverse, transform });
			let warped = frame_warped(&plane, &warp, &frame);
			for (index, pixel) in warped.data.iter().enumerate() {
				let (x, y) = (index % 180, index / 180);
				assert_eq!(*pixel, [0.; 4], "({x}, {y}) shows {pixel:?} with inverse {inverse}");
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

		for inverse in [false, true] {
			let (warp, frame) = warp_in_plane(&EffectOperation::PolarCoordinates { inverse, transform });
			let warped = frame_warped(&plane, &warp, &frame);
			for (index, pixel) in warped.data.iter().enumerate() {
				let (x, y) = (index % 20, index / 20);
				assert_eq!(*pixel, [0.; 4], "({x}, {y}) shows {pixel:?} with inverse {inverse}");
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

		for inverse in [false, true] {
			let transform = slanted_and_turned_squares()[0];
			let (warp, frame) = warp_in_plane(&EffectOperation::PolarCoordinates { inverse, transform });
			let warped = frame_warped(&plane, &warp, &frame);
			let (to_local, half, half_pixel, extent) = (frame.pixels_to_local(), frame.size / 2., frame.half_pixel(), frame.pixel_extent());

			// Each pixel wholly within the square shows only the white, faded only around wrapping's rim, where its source nears or passes the square's bottom side
			for (index, pixel) in warped.data.iter().enumerate() {
				let (x, y) = (index % 180, index / 180);
				let local = to_local.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
				if (local.abs() + extent).cmpgt(half).any() {
					continue;
				}

				let expected = match inverse {
					true => 1.,
					false => (0.5 + (half.y - warp.source(local, frame.size).y) / (2. * half_pixel.y)).clamp(0., 1.) as f32,
				};
				assert!(
					pixel.iter().all(|channel| (channel - expected).abs() < 1e-6),
					"({x}, {y}) shows {pixel:?} rather than {expected} with inverse {inverse}"
				);
			}
		}
	}

	#[test]
	fn displacements_kept_within_the_frame_keep_what_lies_past_it_outside() {
		// Opaque green content in a frame 10 square, amid red paint fading in from the left
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = (0..30 * 30)
			.map(|index| {
				let (x, y) = (index % 30, index / 30);
				let alpha = (x as f32 + 0.5) / 30.;
				if (10..20).contains(&x) && (10..20).contains(&y) {
					[0., 1., 0., 1.]
				} else {
					[alpha, 0., 0., alpha]
				}
			})
			.collect();
		let frame = EffectFrame::new(DAffine2::from_translation(DVec2::splat(10.)) * DAffine2::from_scale(DVec2::splat(10.)), DAffine2::IDENTITY).unwrap();
		let moved = displaced(&plane, |_, _| DVec2::new(3., 0.), &frame, GradientSpread::Pad);
		let at = |x: usize, y: usize| moved.data[y * 30 + x];

		// The paint outside moves with the displacement, and where it would read the content it reads the paint just past the frame's nearest side
		assert!((at(2, 5)[3] - 5.5 / 30.).abs() < 1e-6);
		assert!((at(8, 15)[3] - 9.5 / 30.).abs() < 1e-6, "{:?}", at(8, 15));
		assert_eq!(at(8, 15)[1], 0., "no content moves out of the frame");
		assert_eq!(at(19, 15), [0., 1., 0., 1.], "the content repeats its edge pixels within the frame");
	}

	#[test]
	fn displacements_reflecting_past_the_frame_mirror_the_content_at_its_sides() {
		use glam::DAffine2;

		// Opaque red ramping across a plane, with a frame 10 square
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = (0..30 * 30).map(|index| [(index % 30) as f32 / 30., 0., 0., 1.]).collect();
		let frame = EffectFrame::new(DAffine2::from_translation(DVec2::splat(10.)) * DAffine2::from_scale(DVec2::splat(10.)), DAffine2::IDENTITY).unwrap();
		let moved = displaced(&plane, |_, _| DVec2::new(3., 0.), &frame, GradientSpread::Reflect);
		let red = |plane: &Plane<[f32; 4]>, x: usize| plane.data[15 * 30 + x][0];

		// Reading past the right side turns back across it, so the edge pixel shows up twice in a row, rather than wrapping to the left side
		for (x, source) in [(12, 15), (16, 19), (17, 19), (18, 18), (19, 17)] {
			assert!(
				(red(&moved, x) - red(&plane, source)).abs() < 1e-6,
				"pixel {x} shows {} rather than pixel {source}'s {}",
				red(&moved, x),
				red(&plane, source)
			);
		}
	}

	#[test]
	fn displacements_kept_within_a_frame_cutting_through_pixels_read_nothing_of_its_edge_past_it() {
		// Opaque content in a frame from 10.3 to 20.3 across, so its antialiased edge fills a third of the pixel the frame's right side cuts through
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = (0..30 * 30)
			.map(|index| {
				let (x, y) = (index % 30, index / 30);
				let covered = ((x as f32 + 1.).min(20.3) - (x as f32).max(10.3)).clamp(0., 1.);
				if (10..20).contains(&y) { [covered; 4] } else { [0.; 4] }
			})
			.collect();
		let frame = EffectFrame::new(DAffine2::from_translation(DVec2::new(10.3, 10.)) * DAffine2::from_scale(DVec2::splat(10.)), DAffine2::IDENTITY).unwrap();

		// Reading inward, the pixels wholly past the frame read just past its side, where nothing lies
		for edge_mode in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
			let moved = displaced(&plane, |_, _| DVec2::new(-3., 0.), &frame, edge_mode);
			for x in 21..30 {
				assert_eq!(moved.data[15 * 30 + x], [0.; 4], "pixel {x} reads the content's edge with {edge_mode:?}");
			}

			// And the pixels wholly within it read only the opaque content, rather than its edge
			for x in 11..20 {
				assert!(
					moved.data[15 * 30 + x][3] > 0.999,
					"pixel {x} reads the content's edge with {edge_mode:?}: {:?}",
					moved.data[15 * 30 + x]
				);
			}
		}
	}

	#[test]
	fn displacements_kept_within_a_frame_a_hair_off_the_pixels_keep_what_lies_past_it_in_place() {
		// Red paint ramping across, around a frame from 10 to 20.0005 across, which a rounded placement could leave rather than 20
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = (0..30 * 30).map(|index| [(index % 30) as f32 / 30., 0., 0., 1.]).collect();
		let frame = EffectFrame::new(DAffine2::from_translation(DVec2::splat(10.)) * DAffine2::from_scale(DVec2::new(10.0005, 10.)), DAffine2::IDENTITY).unwrap();

		// Moved nowhere, the pixel just past the frame's side keeps its own paint rather than reading the next one's
		let moved = displaced(&plane, |_, _| DVec2::ZERO, &frame, GradientSpread::Pad);
		assert!((moved.data[15 * 30 + 20][0] - 20. / 30.).abs() < 1e-3, "{:?}", moved.data[15 * 30 + 20]);
	}

	#[test]
	fn displacements_moving_nothing_keep_content_covering_no_pixel_wholly_as_it_is() {
		for ([left, right], plane, frame) in thin_strips() {
			for edge_mode in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
				let moved = displaced(&plane, |_, _| DVec2::ZERO, &frame, edge_mode);
				for (index, (moved, original)) in moved.data.iter().zip(&plane.data).enumerate() {
					assert!(
						(moved[3] - original[3]).abs() < 1e-5,
						"pixel {index} of the strip from {left} to {right} fades from {} to {} with {edge_mode:?}",
						original[3],
						moved[3]
					);
				}
			}
		}
	}

	#[test]
	fn displacements_moving_nothing_keep_blurs_of_content_covering_no_pixel_wholly_as_they_are() {
		use crate::effect_kernels::BlurKernel;

		// A box blur spreads each strip's paint two pixels past its frame
		for ([left, right], plane, frame) in thin_strips() {
			let blurred = plane.blurred(BlurKernel::Box { radius: 2. }, BlurKernel::Box { radius: 2. });

			for edge_mode in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
				let moved = displaced(&blurred, |_, _| DVec2::ZERO, &frame, edge_mode);
				for (index, (moved, original)) in moved.data.iter().zip(&blurred.data).enumerate() {
					assert!(
						moved.iter().zip(original).all(|(moved, original)| (moved - original).abs() < 1e-5),
						"pixel {index} of the blurred strip from {left} to {right} changes from {original:?} to {moved:?} with {edge_mode:?}"
					);
				}
			}
		}
	}

	/// Opaque white strips 10 tall in planes 30 pixels square, with their frames, none covering a pixel across wholly:
	/// a pixel wide a quarter off the pixels, half a pixel wide within one, 0.3 wide across two, and 1.5 wide.
	fn thin_strips() -> impl Iterator<Item = ([f64; 2], Plane<[f32; 4]>, EffectFrame)> {
		[(10.25, 11.25), (10.25, 10.75), (10.85, 11.15), (10.25, 11.75)].into_iter().map(|(left, right)| {
			let mut plane = Plane::<[f32; 4]>::new(30, 30);
			plane.data = (0..30 * 30)
				.map(|index| {
					let (x, y) = ((index % 30) as f64, index / 30);
					let covered = ((x + 1.).min(right) - x.max(left)).clamp(0., 1.) as f32;
					if (10..20).contains(&y) { [covered; 4] } else { [0.; 4] }
				})
				.collect();
			let placement = glam::DAffine2::from_translation(DVec2::new(left, 10.)) * glam::DAffine2::from_scale(DVec2::new(right - left, 10.));
			let frame = EffectFrame::new(placement, glam::DAffine2::IDENTITY).unwrap();
			([left, right], plane, frame)
		})
	}

	/// A plane 30 pixels square of opaque content filling a frame 10 square turned 45 degrees about its middle, antialiased by 16 subsamples along each axis of each pixel.
	fn turned_square() -> (Plane<[f32; 4]>, EffectFrame) {
		let placement = DAffine2::from_translation(DVec2::splat(15.))
			* DAffine2::from_angle(std::f64::consts::FRAC_PI_4)
			* DAffine2::from_scale(DVec2::splat(10.))
			* DAffine2::from_translation(DVec2::splat(-0.5));
		let frame = EffectFrame::new(placement, DAffine2::IDENTITY).unwrap();
		let to_local = frame.pixels_to_local();

		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = (0..30 * 30)
			.map(|index| {
				let corner = DVec2::new((index % 30) as f64, (index / 30) as f64);
				let subsample = |sample: usize| corner + (DVec2::new((sample % 16) as f64, (sample / 16) as f64) + 0.5) / 16.;
				let covered = (0..256).filter(|&sample| frame.contains(to_local.transform_point2(subsample(sample)))).count();
				[covered as f32 / 256.; 4]
			})
			.collect();
		(plane, frame)
	}

	/// The indices of the pixels of a plane 30 square that the turned `frame` covers none of, since their centers lie past a side by more than they reach along it.
	fn pixels_past_turned_frame(frame: &EffectFrame) -> Vec<usize> {
		let (to_local, half, extent) = (frame.pixels_to_local(), frame.size / 2., frame.pixel_extent());
		(0..30 * 30)
			.filter(|index| {
				let center = to_local.transform_point2(DVec2::new((index % 30) as f64 + 0.5, (index / 30) as f64 + 0.5));
				(center.abs() - half).cmpge(extent).any()
			})
			.collect()
	}

	#[test]
	fn displacements_kept_within_a_turned_frame_read_nothing_of_its_edge_past_it() {
		let (plane, frame) = turned_square();

		// Reading toward the middle, the pixels the frame covers none of read only what lies past it, where nothing does
		for edge_mode in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
			let moved = displaced(&plane, |local, _| -3. * local.normalize_or_zero(), &frame, edge_mode);
			for index in pixels_past_turned_frame(&frame) {
				assert_eq!(moved.data[index], [0.; 4], "pixel {index} reads the content's edge with {edge_mode:?}");
			}
		}
	}

	#[test]
	fn displacements_kept_within_a_turned_frame_leave_no_holes_past_it_and_no_fades_within_it() {
		// Opaque white content filling a frame 40 square turned 30 degrees, over a shadow of half alpha filling the plane, antialiased by 16 subsamples along each axis of each pixel
		let placement =
			DAffine2::from_translation(DVec2::new(48.3, 48.)) * DAffine2::from_angle(30_f64.to_radians()) * DAffine2::from_scale(DVec2::splat(40.)) * DAffine2::from_translation(DVec2::splat(-0.5));
		let frame = EffectFrame::new(placement, DAffine2::IDENTITY).unwrap();
		let (to_local, to_pixels, half, extent) = (frame.pixels_to_local(), frame.local_to_pixels(), frame.size / 2., frame.pixel_extent());
		let mut plane = Plane::<[f32; 4]>::new(96, 96);
		plane.data = (0..96 * 96)
			.map(|index| {
				let corner = DVec2::new((index % 96) as f64, (index / 96) as f64);
				let subsample = |sample: usize| corner + (DVec2::new((sample % 16) as f64, (sample / 16) as f64) + 0.5) / 16.;
				let covered = (0..256).filter(|&sample| frame.contains(to_local.transform_point2(subsample(sample)))).count() as f32 / 256.;
				[covered, covered, covered, covered + 0.5 * (1. - covered)]
			})
			.collect();

		for amplitude in [4., 25.] {
			let displacement = move |local: DVec2, _| DVec2::new(amplitude * (local.y * 0.21 + 1.).sin(), amplitude * (local.x * 0.17 + 2.).sin());
			for edge_mode in [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect] {
				let moved = displaced(&plane, displacement, &frame, edge_mode);
				for (x, y) in (4..92).flat_map(|y| (4..92).map(move |x| (x, y))) {
					let local = to_local.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
					let pixel = moved.data[y * 96 + x];

					// Past the frame, each pixel reading from within the plane finds the shadow beside the frame rather than a hole
					let source = to_pixels.transform_point2(pushed_out_of_frame(local + displacement(local, 0), half, extent));
					let in_plane = source.cmpgt(DVec2::splat(3.)).all() && source.cmplt(DVec2::splat(93.)).all();
					if (local.abs() - half).cmpge(extent).any() && in_plane {
						assert!(
							(pixel[3] - 0.5).abs() < 1e-3 && pixel[0] < 1e-3,
							"({x}, {y}) past the frame shows {pixel:?} with {edge_mode:?} by {amplitude}"
						);
					}

					// Wholly within it, each reads only the opaque content
					if (half - local.abs()).cmpge(extent).all() {
						assert!(pixel[3] > 0.999, "({x}, {y}) within the frame fades to {pixel:?} with {edge_mode:?} by {amplitude}");
					}
				}
			}
		}
	}

	#[test]
	fn pixelate_cells_past_a_turned_frame_average_nothing_of_its_edge() {
		let (plane, frame) = turned_square();

		for offset in [DVec2::ZERO, DVec2::new(1.3, -0.4)] {
			let pixelated = pixelated(&plane, 3., offset, &frame);
			for index in pixels_past_turned_frame(&frame) {
				assert_eq!(pixelated.data[index], [0.; 4], "pixel {index} averages the content's edge with cells offset by {offset}");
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

	/// A frame `size` across from `corner` in a plane with a pixel to each unit, with the content's origin at its corner.
	fn frame_from_corner(corner: DVec2, size: DVec2) -> EffectFrame {
		EffectFrame::new(DAffine2::from_scale(size), DAffine2::from_translation(corner)).unwrap()
	}

	/// For PSD interop, the screens at `angles` of dots up to `radius` across on content with its origin at its `frame`'s corner.
	fn psd_screens(radius: f64, angles: [f64; 3], frame: &EffectFrame) -> [HalftoneScreen; 3] {
		let (offset, phase) = graphic_types::resampling::halftone_placement_from_psd(frame.size, radius);
		angles.map(|angle| HalftoneScreen::new(radius, angle, offset, phase / 100., -frame.origin))
	}

	#[test]
	fn pixelate_cells_take_the_mean_of_their_pixels_on_their_side_of_the_frame() {
		// A frame 3 pixels square in a plane 4 across, in cells 2 wide from its corner, as PSD's Mosaic places them, so its last row and column of cells are partial
		let mut plane = Plane::<[f32; 4]>::new(4, 4);
		plane.data = (0..16).map(|index| [index as f32 / 16.; 4]).collect();
		let frame = frame_from_corner(DVec2::ZERO, DVec2::splat(3.));
		let pixelated = pixelated(&plane, 2., DVec2::ZERO, &frame);
		let at = |x: usize, y: usize| pixelated.data[y * 4 + x][0];

		assert!((at(0, 0) - (0. + 1. + 4. + 5.) / 4. / 16.).abs() < 1e-6);
		assert!((at(2, 0) - (2. + 6.) / 2. / 16.).abs() < 1e-6);
		assert!((at(2, 2) - 10. / 16.).abs() < 1e-6);

		// Past the frame's far sides, the rest of those cells take the mean of what lies there
		assert!((at(3, 0) - (3. + 7.) / 2. / 16.).abs() < 1e-6);
		assert_eq!(at(3, 3), 15. / 16.);
	}

	#[test]
	fn pixelate_cells_start_at_their_offset_from_the_contents_origin_and_the_frames_near_sides_cut_them() {
		// A frame 6 pixels across, with the content's origin at its corner, in cells 2 wide with their sides at odd pixels
		let mut plane = Plane::<[f32; 4]>::new(6, 1);
		plane.data = (0..6).map(|index| [index as f32 / 8.; 4]).collect();
		let frame = frame_from_corner(DVec2::ZERO, DVec2::new(6., 1.));

		// The frame's near side cuts the cell from -1 to 1, and its far side the cell from 5 to 7, leaving a pixel in each
		for offset in [DVec2::new(1., 0.), DVec2::new(-3., 0.)] {
			let pixelated = pixelated(&plane, 2., offset, &frame);
			let shown = pixelated.data.iter().map(|pixel| pixel[0] * 8.).collect::<Vec<_>>();
			assert_eq!(shown, [0., 1.5, 1.5, 3.5, 3.5, 5.], "the cells offset by {offset} show {shown:?}");
		}
	}

	#[test]
	fn pixelate_cells_past_a_frame_cutting_through_pixels_average_nothing_of_its_edge() {
		// Opaque content in a frame from 10.3 to 20.3 across, so its antialiased edge fills a third of the pixel the frame's right side cuts through, in the cell just past it
		let mut plane = Plane::<[f32; 4]>::new(30, 30);
		plane.data = (0..30 * 30)
			.map(|index| {
				let (x, y) = (index % 30, index / 30);
				let covered = ((x as f32 + 1.).min(20.3) - (x as f32).max(10.3)).clamp(0., 1.);
				if (10..20).contains(&y) { [covered; 4] } else { [0.; 4] }
			})
			.collect();
		let frame = frame_from_corner(DVec2::new(10.3, 10.), DVec2::splat(10.));

		let pixelated = pixelated(&plane, 3., DVec2::ZERO, &frame);
		for x in 21..30 {
			assert_eq!(pixelated.data[15 * 30 + x], [0.; 4], "pixel {x} averages the content's edge");
		}
	}

	#[test]
	fn pixelate_cells_within_a_frame_cutting_through_pixels_average_nothing_of_its_edge() {
		// Opaque content in a frame from 10.3 to 30.3 across, so its antialiased edge fills most of the pixel the frame's left side cuts through, in its first column of cells
		let mut plane = Plane::<[f32; 4]>::new(40, 40);
		plane.data = (0..40 * 40)
			.map(|index| {
				let (x, y) = (index % 40, index / 40);
				let covered = ((x as f32 + 1.).min(30.3) - (x as f32).max(10.3)).clamp(0., 1.);
				if (10..30).contains(&y) { [covered; 4] } else { [0.; 4] }
			})
			.collect();
		let frame = frame_from_corner(DVec2::new(10.3, 10.), DVec2::splat(20.));

		let pixelated = pixelated(&plane, 7.3, DVec2::ZERO, &frame);
		for (x, y) in (10..30).flat_map(|y| (11..30).map(move |x| (x, y))) {
			assert_eq!(pixelated.data[y * 40 + x], [1.; 4], "pixel ({x}, {y}) averages the content's edge");
		}
	}

	#[test]
	fn pixelate_cells_holding_only_pixels_the_frame_cuts_through_average_those() {
		// Content in a frame from 10.3 to 10.9 across, narrower than a pixel, so the frame covers none wholly: red in the upper half of its one cell and blue in the lower
		let mut plane = Plane::<[f32; 4]>::new(20, 10);
		plane.data = (0..20 * 10)
			.map(|index| match (index % 20, index / 20) {
				(10, 0..5) => [0.6, 0., 0., 0.6],
				(10, _) => [0., 0., 0.6, 0.6],
				_ => [0.; 4],
			})
			.collect();
		let frame = frame_from_corner(DVec2::new(10.3, 0.), DVec2::new(0.6, 10.));

		// The cell averages its pixels over the 0.7 of each the frame's ramps cover, and each pixel shows that by its 0.7, keeping the content's 0.6 alpha
		let pixelated = pixelated(&plane, 10., DVec2::ZERO, &frame);
		for y in 0..10 {
			let pixel = pixelated.data[y * 20 + 10];
			let close = pixel.iter().zip([0.3, 0., 0.3, 0.6]).all(|(channel, expected)| (channel - expected).abs() < 1e-6);
			assert!(close, "row {y} shows {pixel:?}");
		}
	}

	#[test]
	fn pixelate_cells_cut_by_the_frames_far_side_keep_the_contents_edge() {
		// Opaque content in frames from 10.3 across, in cells leaving none of the pixels on their side of the frame's edge in the last column or just past it.
		// That's the last to 30.3 in cells of 6.6, the one past it to 29.3 in cells of 10, and both to 30.3 in cells of 1.5.
		for (end, cell_size) in [(30.3, 6.6), (29.3, 10.), (30.3, 1.5)] {
			let mut plane = Plane::<[f32; 4]>::new(40, 10);
			plane.data = (0..40 * 10)
				.map(|index| {
					let x = (index % 40) as f32;
					[((x + 1.).min(end as f32) - x.max(10.3)).clamp(0., 1.); 4]
				})
				.collect();
			let frame = frame_from_corner(DVec2::new(10.3, 0.), DVec2::new(end - 10.3, 10.));

			// Flat content averages to itself, so the pixels the frame's sides cut through keep the content's edge
			let pixelated = pixelated(&plane, cell_size, DVec2::ZERO, &frame);
			for (x, y) in (0..10).flat_map(|y| (0..40).map(move |x| (x, y))) {
				let (expected, actual) = (plane.data[y * 40 + x], pixelated.data[y * 40 + x]);
				let close = actual.iter().zip(expected).all(|(channel, expected)| (channel - expected).abs() < 1e-6);
				assert!(close, "to {end} in cells of {cell_size}, pixel ({x}, {y}) shows {actual:?} rather than {expected:?}");
			}
		}
	}

	#[test]
	fn pixelate_cells_hundreds_of_pixels_wide_hold_the_pixels_up_to_their_boundaries() {
		// Cells 512 pixels wide over red and then blue halves, each half one cell
		let mut plane = Plane::<[f32; 4]>::new(1024, 1);
		plane.data = (0..1024).map(|x| if x < 512 { [1., 0., 0., 1.] } else { [0., 0., 1., 1.] }).collect();
		let frame = frame_from_corner(DVec2::ZERO, DVec2::new(1024., 1.));

		let pixelated = pixelated(&plane, 512., DVec2::ZERO, &frame);
		for x in [0, 511, 512, 1023] {
			assert_eq!(pixelated.data[x], plane.data[x], "pixel {x} shows another cell");
		}
	}

	#[test]
	fn averages_over_a_vast_region_scan_no_more_than_a_window_of_the_image() {
		use graphic_types::resampling::MAX_AVERAGED_PIXELS;

		// A region 10^15 pixels across, like a huge Pixelate cell past the frame's corner, tests about as many pixels as a smaller one does
		let plane = Plane::<[f32; 4]>::new(4, 4);
		let frame = EffectFrame::new(DAffine2::from_scale(DVec2::splat(4.)), DAffine2::IDENTITY).unwrap();
		let region = DAffine2::from_translation(DVec2::splat(-5e14)) * DAffine2::from_scale(DVec2::splat(1e15));
		let tests = std::cell::Cell::new(0.);
		let average = average_on_side(&plane, region, &frame, false, |_| {
			tests.set(tests.get() + 1.);
			assert!(tests.get() <= 4. * MAX_AVERAGED_PIXELS, "the scan tests more pixels than its window holds");
			true
		});
		assert!(average.is_some());
	}

	#[test]
	fn halftone_dots_past_a_frame_cutting_through_pixels_ink_nothing_of_its_edge() {
		// Black content in a frame from 16.3 to 48.3 across, amid white paint, so the pixel the frame's right side cuts through holds a third of the content's edge
		let mut plane = Plane::<[f32; 4]>::new(64, 64);
		plane.data = (0..64 * 64)
			.map(|index| {
				let (x, y) = ((index % 64) as f32, index / 64);
				let covered = if (16..48).contains(&y) { ((x + 1.).min(48.3) - x.max(16.3)).clamp(0., 1.) } else { 0. };
				[1. - covered, 1. - covered, 1. - covered, 1.]
			})
			.collect();
		let frame = frame_from_corner(DVec2::new(16.3, 16.), DVec2::splat(32.));
		let screens = psd_screens(4. * std::f64::consts::SQRT_2, [0., 90., 180.], &frame);
		let halftone = halftoned(&plane, &screens, &frame);

		// Past the frame the paint is white, so its dots take no ink, however near the content's edge
		for (x, y) in (0..64).flat_map(|y| (49..64).map(move |x| (x, y))) {
			assert_eq!(halftone.data[y * 64 + x], [1.; 4], "pixel ({x}, {y}) is inked");
		}
	}

	#[test]
	fn halftone_dots_print_what_lies_past_the_frame() {
		let mut plane = Plane::<[f32; 4]>::new(64, 64);
		plane.data = vec![[0.5, 0.5, 0.5, 1.]; 64 * 64];
		let frame = frame_from_corner(DVec2::splat(16.), DVec2::splat(32.));
		let screens = psd_screens(4. * std::f64::consts::SQRT_2, [0., 90., 180.], &frame);
		let halftone = halftoned(&plane, &screens, &frame);

		// Red's dots lie 8, 17, and 25 pixels across and down, and the paint past the frame prints half inked, as does the dot the frame's side crosses
		let mean_red = |columns: std::ops::Range<usize>, rows: std::ops::Range<usize>| {
			let count = columns.len() * rows.len();
			rows.flat_map(|y| columns.clone().map(move |x| (x, y))).map(|(x, y)| halftone.data[y * 64 + x][0]).sum::<f32>() / count as f32
		};
		for (columns, rows) in [(4..12, 13..29), (13..21, 13..29)] {
			let mean = mean_red(columns.clone(), rows.clone());
			assert!((mean - 0.5).abs() < 0.04, "columns {columns:?} and rows {rows:?} average {mean}");
		}
		assert!(halftone.data[8 * 64 + 8][0] < 0.05 && halftone.data[13 * 64 + 4][0] > 0.95, "the paint past the frame prints dots");
	}

	#[test]
	fn halftone_dots_ink_their_share_of_a_flat_color() {
		let mut plane = Plane::<[f32; 4]>::new(64, 64);
		plane.data = vec![[0.5, 0.5, 0.5, 1.]; 64 * 64];
		let frame = frame_from_corner(DVec2::ZERO, DVec2::splat(64.));
		// Dots 8 pixels apart, square to the frame, so the window below holds whole cells
		let screens = psd_screens(4. * std::f64::consts::SQRT_2, [0., 90., 180.], &frame);
		let halftone = halftoned(&plane, &screens, &frame);

		// Away from the edges, half of each channel's white ground is inked
		let data = &halftone.data;
		let interior = (16..48).flat_map(|y| (16..48).map(move |x| data[y * 64 + x]));
		let sums = interior.fold([0.; 4], |sum: [f32; 4], pixel| std::array::from_fn(|channel| sum[channel] + pixel[channel]));
		for (channel, sum) in sums.into_iter().take(3).enumerate() {
			let mean = sum / (32 * 32) as f32;
			assert!((mean - 0.5).abs() < 0.02, "channel {channel} averages {mean}");
		}
	}

	#[test]
	fn halftone_screens_turn_about_their_offset_and_slide_by_their_phase() {
		// Flat gray in a frame 40 pixels square with the content's origin at its corner, printed as half-inked dots on upright screens 5.66 pixels apart
		let mut plane = Plane::<[f32; 4]>::new(40, 40);
		plane.data = vec![[0.5, 0.5, 0.5, 1.]; 40 * 40];
		let frame = frame_from_corner(DVec2::ZERO, DVec2::splat(40.));

		// With no phase, a dot sits on the offset and inks the pixel beside it, and half a step past it along both axes, that pixel lies between four dots
		for (offset, phase, inked) in [(DVec2::splat(20.), 0., true), (DVec2::splat(20.), 0.5, false), (DVec2::splat(12.), 0., true)] {
			let halftone = halftoned(&plane, &[HalftoneScreen::new(4., 0., offset, phase, -frame.origin); 3], &frame);
			let [x, y] = (offset - 1.).to_array().map(|coordinate| coordinate as usize);
			let (pixel, expected) = (halftone.data[y * 40 + x], if inked { [0., 0., 0., 1.] } else { [1.; 4] });
			assert!(close(pixel, expected), "with the offset {offset} and phase {phase}, pixel ({x}, {y}) shows {pixel:?}");
		}
	}

	#[test]
	fn halftone_dot_boxes_hundreds_of_pixels_wide_hold_no_pixel_before_their_near_side() {
		// Dots of radius 256 square to a frame 1024 across, seen through a window holding the dot at the frame's center and the column of pixels just before its box's near side
		let size = DVec2::splat(1024.);
		let screens = psd_screens(256., [0.; 3], &frame_from_corner(DVec2::ZERO, size));
		let center = screens[0].dot_center(screens[0].cell_at(size / 2.));
		let window = center - DVec2::new(260., 3.);
		let frame = frame_from_corner(-window, size);

		// White but for that column, which only the box of the dot before it holds, and that dot lies outside the window
		let (width, height) = (264, 6);
		let column = (center.x - 257. - window.x) as usize;
		let mut plane = Plane::<[f32; 4]>::new(width, height);
		plane.data = (0..width * height).map(|index| if index % width == column { [0., 0., 0., 1.] } else { [1.; 4] }).collect();

		let halftone = halftoned(&plane, &screens, &frame);
		for (index, pixel) in halftone.data.iter().enumerate() {
			assert_eq!(*pixel, [1.; 4], "pixel ({}, {}) is inked", index % width, index / width);
		}
	}

	/// Whether two colors agree to within a millionth in each channel.
	fn close(a: [f32; 4], b: [f32; 4]) -> bool {
		a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
	}

	#[test]
	fn pixelate_cells_of_more_pixels_than_an_average_tests_one_by_one_take_the_mean_of_every_one() {
		// Cells 280 pixels across over opaque black and white columns a pixel wide, so each row of the first cell holds 140 of each
		let mut plane = Plane::<[f32; 4]>::new(300, 300);
		plane.data = (0..300 * 300).map(|index| if index % 2 == 0 { [0., 0., 0., 1.] } else { [1.; 4] }).collect();
		let frame = frame_from_corner(DVec2::ZERO, DVec2::splat(300.));

		let pixelated = pixelated(&plane, 280., DVec2::ZERO, &frame);
		for (x, y) in [(0, 0), (140, 139), (279, 279)] {
			let pixel = pixelated.data[y * 300 + x];
			assert!(close(pixel, [0.5, 0.5, 0.5, 1.]), "pixel ({x}, {y}) shows {pixel:?}");
		}
	}

	#[test]
	fn averages_by_rows_match_averages_testing_each_pixel() {
		// Translucent stripes and ramps, under a frame turned and skewed off the pixels, so its sides cut through them
		let size = 1000;
		let mut plane = Plane::<[f32; 4]>::new(size, size);
		plane.data = (0..size * size)
			.map(|index| {
				let (x, y) = ((index % size) as f32, (index / size) as f32);
				let alpha = 0.4 + 0.6 * ((x * 0.37).sin() * (y * 0.23).cos()).abs();
				[alpha * x / size as f32, alpha * y / size as f32, alpha * (x % 2.), alpha]
			})
			.collect();
		let placement = DAffine2::from_cols(DVec2::new(600., 140.), DVec2::new(-200., 520.), DVec2::ZERO);
		let frame = EffectFrame::new(placement, DAffine2::from_translation(DVec2::new(180.3, 90.7))).unwrap();
		let to_pixels = frame.local_to_pixels();

		// Pixelate cells from the frame's corner within the frame, cut by its far side, past one side, and past corners, then dot squares straddling its sides
		let cells = &PixelateCells::new(300., DVec2::ZERO, &frame, size, size);
		let pixelate_cells = [[0, 0], [1, 1], [3, 1], [-1, -1], [3, 3]].map(|cell| {
			let within = (0..2).all(|axis| (0..=cells.last[axis]).contains(&cell[axis]));
			(
				cells.to_pixels(cell, &frame),
				within,
				Box::new(move |local: DVec2| cells.cell_at(local, &frame) == cell) as Box<dyn Fn(DVec2) -> bool>,
			)
		});
		let half = frame.size / 2.;
		let squares = [DVec2::new(half.x, 0.), DVec2::new(-half.x, -half.y), DVec2::new(0., half.y)].into_iter().flat_map(|center| {
			let square = to_pixels * DAffine2::from_translation(center - 140.) * DAffine2::from_scale(DVec2::splat(280.));
			let in_square = move |local: DVec2| (local - center).abs().cmplt(DVec2::splat(140.)).all();
			[true, false].map(|within| (square, within, Box::new(in_square) as Box<dyn Fn(DVec2) -> bool>))
		});

		for (index, (region, within, in_region)) in pixelate_cells.into_iter().chain(squares).enumerate() {
			let scanned = scanned_pixels(region).unwrap();
			assert!(
				(scanned[1] - scanned[0] + 1.).element_product() > MAX_AVERAGED_PIXELS,
				"region {index} spans few enough pixels to test one by one"
			);

			let by_rows = average_by_rows(&plane, scanned, region, &frame, within, &in_region);
			let testing_each = average_testing_each(&plane, scanned, &frame, within, &in_region);
			let agree = match (by_rows, testing_each) {
				(Some(by_rows), Some(testing_each)) => close(by_rows, testing_each),
				(by_rows, testing_each) => by_rows == testing_each,
			};
			assert!(agree, "region {index} averages {by_rows:?} by rows rather than {testing_each:?}");
		}
	}

	#[test]
	fn averages_by_rows_within_a_frame_covering_no_pixel_wholly_take_those_it_cuts_through() {
		// A frame 0.6 pixels wide and 300 tall, red in its upper half and blue in its lower, which covers 0.7 of each pixel down its column
		let mut plane = Plane::<[f32; 4]>::new(20, 300);
		plane.data = (0..20 * 300)
			.map(|index| match (index % 20, index / 20) {
				(10, 0..150) => [0.6, 0., 0., 0.6],
				(10, _) => [0., 0., 0.6, 0.6],
				_ => [0.; 4],
			})
			.collect();
		let frame = EffectFrame::new(DAffine2::from_translation(DVec2::new(10.3, 0.)) * DAffine2::from_scale(DVec2::new(0.6, 300.)), DAffine2::IDENTITY).unwrap();

		// A region wider than the plane around the whole frame, averaging the column over the 0.7 of each pixel it covers
		let region = DAffine2::from_translation(DVec2::new(-200., 0.)) * DAffine2::from_scale(DVec2::new(400., 300.));
		let scanned = scanned_pixels(region).unwrap();
		let expected = [3. / 7., 0., 3. / 7., 6. / 7.];
		for average in [
			average_by_rows(&plane, scanned, region, &frame, true, |_| true),
			average_testing_each(&plane, scanned, &frame, true, |_| true),
		] {
			assert!(average.is_some_and(|average| close(average, expected)), "the column averages {average:?} rather than {expected:?}");
		}
	}

	#[test]
	fn averages_by_rows_hold_the_rows_a_tie_nudge_brings_into_their_regions() {
		// Regions with their near side a 32nd of a pixel past a row's centers, which a tie's nudge of a 16th of a pixel brings within them, over opaque white but for that row in black
		let compare = |case: &str, frame: &EffectFrame, region: DAffine2, within: bool, in_region: &dyn Fn(DVec2) -> bool| {
			let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| region.transform_point2(corner));
			let [low, high] = [corners.into_iter().fold(DVec2::INFINITY, DVec2::min), corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max)];
			let row = (low.y - 0.5).floor();
			let before = low.y - (row + 0.5);
			assert!(before > 0. && before < MAX_TIE_NUDGE_PIXELS, "{case} has its near side {before} pixels past the row");

			let (width, height) = (high.x.ceil() as usize + 2, high.y.ceil() as usize + 2);
			let mut plane = Plane::<[f32; 4]>::new(width, height);
			plane.data = (0..width * height).map(|index| if index / width == row as usize { [0., 0., 0., 1.] } else { [1.; 4] }).collect();

			let scanned = scanned_pixels(region).unwrap();
			assert!(
				(scanned[1] - scanned[0] + 1.).element_product() > MAX_AVERAGED_PIXELS,
				"{case} spans few enough pixels to test one by one"
			);
			let by_rows = average_by_rows(&plane, scanned, region, frame, within, in_region);
			let testing_each = average_testing_each(&plane, scanned, frame, within, in_region);
			let agree = by_rows.zip(testing_each).is_some_and(|(by_rows, testing_each)| close(by_rows, testing_each));
			assert!(agree, "{case} averages {by_rows:?} by rows rather than {testing_each:?}");
		};
		let in_square = |center: DVec2, radius: f64, frame: &EffectFrame| {
			let nudge = tie_nudge(2. * radius, HALFTONE_BOX_NUDGE, frame);
			move |local: DVec2| {
				let offset = local - center + nudge;
				offset.cmpge(DVec2::splat(-radius)).all() && offset.cmplt(DVec2::splat(radius)).all()
			}
		};
		let square = |center: DVec2, radius: f64, frame: &EffectFrame| frame.local_to_pixels() * DAffine2::from_translation(center - radius) * DAffine2::from_scale(DVec2::splat(2. * radius));

		// A frame 1000 units across at 2 pixels to each unit from (10.53125, 10.53125), seen through a window from the `window` pixel
		let framed_from = |window: DVec2| {
			let effect_to_pixels = DAffine2::from_translation(DVec2::splat(10.53125) - window) * DAffine2::from_scale(DVec2::splat(2.));
			EffectFrame::new(DAffine2::from_scale(DVec2::splat(1000.)), effect_to_pixels).unwrap()
		};

		// The box of the dot of radius 127 nearest the frame's center on an upright screen placed as PSD places it, which starts 778.53125 pixels down
		let frame = framed_from(DVec2::splat(770.));
		let [screen, ..] = psd_screens(127., [0.; 3], &frame);
		let center = screen.dot_center(screen.cell_at(frame.size / 2.)) + frame.origin;
		compare("the dot's box", &frame, square(center, 127., &frame), true, &in_square(center, 127., &frame));

		// The Pixelate cell 128 units across at (3, 3) from the frame's corner, which starts there too, and the one at (3, -1) past the frame's top side
		for (cell, window) in [([3, 3], DVec2::splat(770.)), ([3, -1], DVec2::new(770., -250.))] {
			let frame = framed_from(window);
			let cells = PixelateCells::new(128., DVec2::ZERO, &frame, 1, 1);
			let within = (0..2).all(|axis| (0..=cells.last[axis]).contains(&cell[axis]));
			compare(&format!("the cell at {cell:?}"), &frame, cells.to_pixels(cell, &frame), within, &|local| {
				cells.cell_at(local, &frame) == cell
			});
		}

		// A dot's box within a frame 0.6 pixels wide, which covers no pixel wholly, so the average takes those it cuts through
		let frame = EffectFrame::new(
			DAffine2::from_translation(DVec2::new(5.15, -80.734375)) * DAffine2::from_scale(DVec2::new(0.3, 300.)),
			DAffine2::from_scale(DVec2::splat(2.)),
		)
		.unwrap();
		compare(
			"the box within a frame cutting through pixels",
			&frame,
			square(DVec2::ZERO, 65., &frame),
			true,
			&in_square(DVec2::ZERO, 65., &frame),
		);
	}

	#[test]
	fn averages_by_rows_test_few_pixels_of_a_row_only_the_slack_brings_into_their_region() {
		// A frame 1000 units across at 4096 pixels to each unit, seen through a window from its pixel 1572863.375, with the box of the dot of radius 127 nearest its center on an upright screen placed as PSD places it
		let effect_to_pixels = DAffine2::from_translation(DVec2::splat(-1_572_863.375)) * DAffine2::from_scale(DVec2::splat(4096.));
		let frame = EffectFrame::new(DAffine2::from_scale(DVec2::splat(1000.)), effect_to_pixels).unwrap();
		let [screen, ..] = psd_screens(127., [0.; 3], &frame);
		let center = screen.dot_center(screen.cell_at(frame.size / 2.)) + frame.origin;
		let region = frame.local_to_pixels() * DAffine2::from_translation(center - 127.) * DAffine2::from_scale(DVec2::splat(254.));

		// Row 0 lies past the farthest a tie nudges its centers into the box, but within the slack its run is found from
		let before = region.transform_point2(DVec2::ZERO).y - 0.5;
		assert!(before > MAX_TIE_NUDGE_PIXELS && before <= RUN_BOUNDS_SLACK, "the box starts {before} pixels past row 0");

		let nudge = tie_nudge(254., HALFTONE_BOX_NUDGE, &frame);
		let row_0_tests = std::cell::Cell::new(0);
		let in_box = |local: DVec2| {
			if (frame.local_to_pixels().transform_point2(local).y - 0.5).abs() < 1e-3 {
				row_0_tests.set(row_0_tests.get() + 1);
			}
			let offset = local - center + nudge;
			offset.cmpge(DVec2::splat(-127.)).all() && offset.cmplt(DVec2::splat(127.)).all()
		};

		let plane = Plane {
			width: 64,
			height: 64,
			data: vec![[1.; 4]; 64 * 64],
		};
		assert!(
			average_by_rows(&plane, scanned_pixels(region).unwrap(), region, &frame, true, in_box).is_some(),
			"the box holds no pixels"
		);

		// It's tested only near the ends of its estimate
		let tests = row_0_tests.get();
		assert!(tests > 0 && tests <= 2 * (2 * RUN_SLACK as usize + 1), "row 0 takes {tests} tests");
	}

	#[test]
	fn halftones_in_nearly_collapsed_frames_print_their_tone() {
		// A frame with sides 10^-21 radians apart, which a pixel spans so many units of that the windows of dots around it saturate
		let lean = 1e-21_f64;
		let frame = EffectFrame::new(DAffine2::from_cols(DVec2::new(40., 0.), DVec2::new(lean.cos(), lean.sin()) * 40., DVec2::ZERO), DAffine2::IDENTITY).unwrap();
		let screens = psd_screens(8., [108., 162., 90.], &frame);

		let mut plane = Plane::<[f32; 4]>::new(64, 64);
		plane.data = (0..64 * 64).map(|index| [(index % 64) as f32 / 64., (index / 64) as f32 / 64., 0.5, 1.]).collect();
		assert!(halftoned(&plane, &screens, &frame).data == halftone_tone(&plane).data, "the halftone prints dots");
	}

	#[test]
	fn pixelates_with_far_more_cells_than_their_table_budget_leave_the_content_as_it_is() {
		// A plane of 100 by 100 pixels in a frame stretched to 100 by 10^9 units, so cells 2 units across span 50 columns and 5 × 10^8 rows of cells, nearly all holding no pixel
		let mut plane = Plane::<[f32; 4]>::new(100, 100);
		plane.data = (0..100 * 100).map(|index| [(index % 100) as f32 / 100., (index / 100) as f32 / 100., 0.5, 1.]).collect();
		let frame = EffectFrame::new(DAffine2::from_scale(DVec2::new(100., 1e9)), DAffine2::from_scale(DVec2::new(1., 1e-7))).unwrap();
		let cells = PixelateCells::new(2., DVec2::ZERO, &frame, 100, 100);
		assert!(!pixelation_table_fits(cells.count, 1, 100, 100), "the budget holds all {:?} cells around the plane", cells.count);

		let changed = pixelated(&plane, 2., DVec2::ZERO, &frame)
			.data
			.iter()
			.zip(&plane.data)
			.position(|(result, expected)| result != expected);
		assert_eq!(changed, None, "Pixelate changes the content at this pixel");
	}

	#[test]
	fn pixelates_of_turned_frames_over_long_thin_planes_keep_only_the_cells_their_pixels_read() {
		// A strip 4000 by 4 pixels within a frame turned an eighth, so cells 2 units across span about the square on its length, nearly all holding no pixel
		let (width, height) = (4000, 4);
		let mut plane = Plane::<[f32; 4]>::new(width, height);
		plane.data = (0..width * height)
			.map(|index| [((index % width) as f32 * 0.37).sin().abs(), (index / width) as f32 / 4., 0.5, 1.])
			.collect();
		let placement = DAffine2::from_translation(DVec2::new(2000., 2.))
			* DAffine2::from_angle(std::f64::consts::FRAC_PI_4)
			* DAffine2::from_translation(DVec2::splat(-3000.))
			* DAffine2::from_scale(DVec2::splat(6000.));
		let frame = EffectFrame::new(placement, DAffine2::IDENTITY).unwrap();
		let cells = PixelateCells::new(2., DVec2::ZERO, &frame, width, height);
		assert!(
			!CellTable::<()>::holds_rectangle(cells.count, plane.data.len()),
			"the table holds all {:?} cells around the strip",
			cells.count
		);
		assert!(
			pixelation_table_fits(cells.count, 1, width, height),
			"the budget leaves out the {:?} cells around the strip",
			cells.count
		);

		// Its start shows the cells of a short window into the same frame, which holds every cell around it
		let window = 200;
		let mut start = Plane::<[f32; 4]>::new(window, height);
		start.data = (0..height).flat_map(|y| plane.data[y * width..y * width + window].iter().copied()).collect();
		let (strip, start) = (pixelated(&plane, 2., DVec2::ZERO, &frame), pixelated(&start, 2., DVec2::ZERO, &frame));
		for (x, y) in (0..height).flat_map(|y| (0..window - 10).map(move |x| (x, y))) {
			let (long, short) = (strip.data[y * width + x], start.data[y * window + x]);
			assert!(close(long, short), "pixel ({x}, {y}) shows {long:?} in the strip rather than {short:?}");
		}
	}

	#[test]
	fn halftone_dots_far_under_a_unit_apart_ink_each_pixel_they_snap_together_to_reach() {
		// Opaque black over a frame 4 units across and 2 units past each side, at 40 pixels to each unit, with dots of radius 0.05 on upright screens.
		// Lattice points up to a unit and a half away snap together onto each whole unit, where the 98 at (-1, 1) from the frame's corner fill their dot.
		let size = 320;
		let mut plane = Plane::<[f32; 4]>::new(size, size);
		plane.data = vec![[0., 0., 0., 1.]; size * size];
		let frame = EffectFrame::new(
			DAffine2::from_scale(DVec2::splat(4.)),
			DAffine2::from_scale(DVec2::splat(40.)) * DAffine2::from_translation(DVec2::splat(2.)),
		)
		.unwrap();
		let screens = psd_screens(0.05, [0.; 3], &frame);
		let halftone = halftoned(&plane, &screens, &frame);

		// Pixels just past and within the frame by a unit, nearest a unit, show the ink of its dots, and a pixel midway between units shows the white ground
		for ([x, y], ink) in [([40, 120], true), ([120, 120], true), ([200, 160], true), ([60, 140], false), ([140, 100], false)] {
			let pixel = halftone.data[y * size + x];
			let expected = if ink { [0., 0., 0., 1.] } else { [1.; 4] };
			assert!(close(pixel, expected), "pixel ({x}, {y}) shows {pixel:?} rather than {expected:?}");
		}
	}

	#[test]
	fn halftones_over_long_thin_planes_keep_only_the_dots_their_pixels_read() {
		// A strip 20,000 by 2 pixels, under screens turned an eighth with dots 2.8 pixels apart, which span about the square on its length
		let (width, height) = (20_000, 2);
		let mut plane = Plane::<[f32; 4]>::new(width, height);
		plane.data = (0..width * height).map(|index| [0.1 + 0.8 * ((index % width) as f32 * 0.1).sin().abs(), 0.5, 0.3, 1.]).collect();
		let frame = frame_from_corner(DVec2::ZERO, DVec2::new(width as f64, height as f64));
		let screens = psd_screens(2., [45., 108., 162.], &frame);
		for screen in &screens {
			let (_, count) = halftone_cells(width, height, screen, &frame);
			assert!(!CellTable::<()>::holds_rectangle(count, plane.data.len()), "the table holds all {count:?} dots around the strip");
		}

		// Its start prints as a short window into the same frame does, which holds every dot around it
		let window = 200;
		let mut start = Plane::<[f32; 4]>::new(window, height);
		start.data = (0..height).flat_map(|y| plane.data[y * width..y * width + window].iter().copied()).collect();
		let (strip, start) = (halftoned(&plane, &screens, &frame), halftoned(&start, &screens, &frame));
		for (x, y) in (0..height).flat_map(|y| (0..window - 10).map(move |x| (x, y))) {
			let (long, short) = (strip.data[y * width + x], start.data[y * window + x]);
			assert!(close(long, short), "pixel ({x}, {y}) shows {long:?} in the strip rather than {short:?}");
		}
	}
}
