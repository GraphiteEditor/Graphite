//! Effects that resample the content from elsewhere than nearby, like blurs along lines and arcs, and the frames of reference that warps and displacements take.
//! A displacement's frame is the content's bounds in its own space, carried through its transform, so it moves rigidly with the content. A warp's is the square its transform places.

use crate::Graphic;
use crate::effects::{EffectOperation, Effects, collapses, effect_space, spans_along_axes};
use crate::generator::{hash_fraction, pcg3d};
use crate::masks::{MaskMode, mask_coverage};
use crate::warp::{Warp, WarpMesh};
use core_types::graphene_hash::CacheHash;
use dyn_any::DynAny;
use glam::{DAffine2, DMat2, DVec2};
use vector_types::GradientSpread;

/// How a radial blur smears the content about its center.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum RadialBlurMethod {
	/// Smears along circles around the center, as if the content were spinning.
	#[default]
	Spin,
	/// Smears along lines through the center, as if the content were rushing closer.
	Zoom,
}

/// For PSD interop, the motion blur angle and distance matching PSD's whole-degree `angle` and `distance`, with the line rounded to whole pixels as PSD rounds it.
pub fn motion_blur_from_psd(angle: i32, distance: f64) -> (f64, f64) {
	let angle = (angle as f64).to_radians();
	let end = DVec2::new((distance * angle.cos() + 0.5).trunc(), (distance * angle.sin() + 0.5).trunc());
	(end.y.atan2(end.x).to_degrees(), end.length())
}

/// For PSD interop, the degrees a spin blur's arcs span for each unit of its amount.
pub const SPIN_DEGREES_PER_AMOUNT: f64 = 1.;

/// For PSD interop, the share of each point's distance from the center that a zoom blur's lines span (half toward the center and half away), for each unit of its amount.
pub const ZOOM_FRACTION_PER_AMOUNT: f64 = 0.005;

/// How many samples a radial blur averages for each pixel along its arcs or lines, enough to follow PSD's integral of them to within a level.
pub const RADIAL_SAMPLES_PER_PIXEL: f64 = 2.;

/// The most samples a radial blur averages at one pixel, enough for all but the longest arcs.
pub const MAX_RADIAL_SAMPLES: u32 = 512;

/// The largest amount a radial blur takes: a spin around the whole circle, or a zoom from a tenth of each point's distance from the center to almost twice it.
pub const MAX_RADIAL_BLUR_AMOUNT: f64 = 360.;

/// The placement of the unit square on `bounds` in a space that `transform` maps into another, which is the frame of content with those bounds in its own space.
pub fn frame_of_bounds([min, max]: [DVec2; 2], transform: DAffine2) -> DAffine2 {
	transform * DAffine2::from_translation(min) * DAffine2::from_scale(max - min)
}

/// The frame of reference of an effect, like the content's extent or a warp's square: a parallelogram placed in the pixels the effect runs on.
/// Positions within it are measured in the effect space's units from its center along its sides, its local space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectFrame {
	/// Places the frame's unit square in the pixels.
	pub to_pixels: DAffine2,
	/// How long the frame's sides are, in the effect space.
	pub size: DVec2,
	/// The effect space's origin, which is the content's, in the frame's local space. Procedural displacements measure their patterns from it.
	pub origin: DVec2,
}

impl EffectFrame {
	/// The frame with the unit square that `placement` puts in the effect space, in the pixels that `effect_to_pixels` maps that space into. `None` where it collapses.
	pub fn new(placement: DAffine2, effect_to_pixels: DAffine2) -> Option<Self> {
		let size = DVec2::new(placement.matrix2.x_axis.length(), placement.matrix2.y_axis.length());
		let to_pixels = effect_to_pixels * placement;

		// The placement is tested alone too, since a turned space can leave a rounding residue in the product where its own determinant is 0
		if !placement.is_finite() || collapses(&placement) || collapses(&to_pixels) {
			return None;
		}

		let origin = (placement.inverse().transform_point2(DVec2::ZERO) - DVec2::splat(0.5)) * size;
		Some(Self { to_pixels, size, origin })
	}

	/// The bounding box of the frame in the pixels.
	pub fn pixel_bounds(&self) -> [DVec2; 2] {
		let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| self.to_pixels.transform_point2(corner));
		[corners.into_iter().reduce(DVec2::min).unwrap_or_default(), corners.into_iter().reduce(DVec2::max).unwrap_or_default()]
	}

	/// This frame in other pixels, which `transform` maps these pixels into.
	pub fn placed(&self, transform: DAffine2) -> Self {
		Self {
			to_pixels: transform * self.to_pixels,
			..*self
		}
	}

	/// The map from the frame's local space into the pixels.
	pub fn local_to_pixels(&self) -> DAffine2 {
		self.to_pixels * DAffine2::from_translation(DVec2::splat(0.5)) * DAffine2::from_scale(self.size.recip())
	}

	/// The map from the pixels into the frame's local space.
	pub fn pixels_to_local(&self) -> DAffine2 {
		self.local_to_pixels().inverse()
	}

	/// Half a pixel along each of the frame's sides, in its local space.
	pub fn half_pixel(&self) -> DVec2 {
		let local_to_pixels = self.local_to_pixels().matrix2;
		0.5 / DVec2::new(local_to_pixels.x_axis.length(), local_to_pixels.y_axis.length())
	}

	/// How far a pixel reaches from its center along each of the frame's sides, in its local space: half a pixel on an upright frame, and farther on a turned one, which its corners reach past.
	pub fn pixel_extent(&self) -> DVec2 {
		let pixels_to_local = self.pixels_to_local().matrix2;
		0.5 * (pixels_to_local.x_axis.abs() + pixels_to_local.y_axis.abs())
	}

	/// Whether a point in the local space lies within the frame.
	pub fn contains(&self, local: DVec2) -> bool {
		let half = self.size / 2.;
		local.x.abs() <= half.x && local.y.abs() <= half.y
	}
}

/// A radial blur's arcs or lines, in its effect space, which later transforms carry along with the content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialBlur {
	pub method: RadialBlurMethod,
	/// Places the unit circle in the effect space, measured from its origin (the content's), with the blur's center as its translation. A spin's arcs follow circles about that center in the circle's space.
	/// Its size changes nothing, so its linear part is scaled to an area of 1, and a zoom keeps only the center, since lines through a point stay so in any linear space.
	pub transform: DAffine2,
	/// The angle a spin's arcs span, in radians, or the share of each point's distance from the center that a zoom's lines span, each centered on the point.
	pub extent: f64,
	/// The inverse of the transform's linear part, carrying offsets from the center into the circle's space.
	to_circle: DMat2,
	/// The most the transform's linear part stretches a length, which bounds how much longer an arc is in the effect space than in the circle's.
	stretch: f64,
}

impl RadialBlur {
	/// The blur of `amount` (up to [`MAX_RADIAL_BLUR_AMOUNT`]) about the circle its `transform` places in the effect space, or a round one about its center where it collapses.
	pub fn new(method: RadialBlurMethod, amount: f64, transform: DAffine2) -> Self {
		let amount = amount.clamp(0., MAX_RADIAL_BLUR_AMOUNT);
		let extent = match method {
			RadialBlurMethod::Spin => (amount * SPIN_DEGREES_PER_AMOUNT).to_radians(),
			RadialBlurMethod::Zoom => amount * ZOOM_FRACTION_PER_AMOUNT,
		};

		let unit_area = transform.matrix2 * transform.matrix2.determinant().abs().sqrt().recip();
		let linear = match method {
			RadialBlurMethod::Spin if !collapses(&transform) && unit_area.is_finite() => unit_area,
			_ => DMat2::IDENTITY,
		};

		Self {
			method,
			transform: DAffine2::from_mat2_translation(linear, transform.translation),
			extent,
			to_circle: linear.inverse(),
			stretch: stretches(linear).1,
		}
	}

	/// The point the blur spins around or zooms toward, in the effect space.
	pub fn center(&self) -> DVec2 {
		self.transform.translation
	}

	/// The most the circle's space stretches a length into the effect space, which a spin's arcs are at most that much longer in.
	pub fn longest_stretch(&self) -> f64 {
		self.stretch
	}

	/// How far past the content the blur can paint, given the `corners` of the content's bounds in the effect space and how far what's `painted` reaches past them.
	/// A spin's arcs carry each point along a chord of its ellipse, and a zoom's lines carry it outward.
	pub fn reach_around(&self, corners: [DVec2; 4], painted: f64) -> f64 {
		// The farthest anything painted lies from the center in the circle's space, where the arcs are round
		let (shortest, longest) = stretches(self.transform.matrix2);
		let to_circle = |corner: DVec2| (self.to_circle * (corner - self.center())).length();
		let farthest = corners.map(to_circle).into_iter().fold(0., f64::max) + painted / shortest;

		let reach = match self.method {
			RadialBlurMethod::Spin => 2. * farthest * (self.extent.min(std::f64::consts::TAU) / 4.).sin(),
			RadialBlurMethod::Zoom => farthest * (self.extent / 2.) / (1. - self.extent / 2.),
		};
		reach * longest
	}

	/// How many samples the `point` (in the effect space) averages, spread along its arc or line by [`RADIAL_SAMPLES_PER_PIXEL`], given how many pixels each unit of the effect space spans.
	pub fn sample_count(&self, point: DVec2, pixels_per_length: f64) -> u32 {
		let length = (self.to_circle * (point - self.center())).length() * self.stretch * self.extent * pixels_per_length * RADIAL_SAMPLES_PER_PIXEL;
		if !length.is_finite() {
			return 1;
		}
		((length.ceil() + 1.) as u32).clamp(1, MAX_RADIAL_SAMPLES)
	}

	/// Sample `index` of the `count` the `point` averages, each in the middle of an equal share of its arc or line.
	pub fn sample(&self, point: DVec2, index: u32, count: u32) -> DVec2 {
		self.point_along(point, (index as f64 + 0.5) / count.max(1) as f64 - 0.5)
	}

	/// The point a share `along` the arc or line through the `point`, which centers on it, from -0.5 at one end to 0.5 at the other.
	pub fn point_along(&self, point: DVec2, along: f64) -> DVec2 {
		let offset = self.to_circle * (point - self.center());

		let moved = match self.method {
			RadialBlurMethod::Spin => DVec2::from_angle(self.extent * along).rotate(offset),
			RadialBlurMethod::Zoom => offset * (1. - self.extent * along),
		};
		self.center() + self.transform.matrix2 * moved
	}

	/// The part of its input, in pixels, that the blur reads to produce `output` (in pixels), given the map from the effect space into the pixels and how many pixels each unit of that space spans.
	pub fn source(&self, output: [DVec2; 2], effect_to_pixels: DAffine2, pixels_per_length: f64) -> [DVec2; 2] {
		let pixels_to_effect = effect_to_pixels.inverse();

		// A spin turns the region rigidly and a zoom scales it, so its boundary's samples bound all of them
		let read = traced_bounds(output, |point, include| {
			let point = pixels_to_effect.transform_point2(point);
			let steps = self.sample_count(point, pixels_per_length).clamp(2, 33) - 1;
			for step in 0..=steps {
				include(effect_to_pixels.transform_point2(self.point_along(point, step as f64 / steps as f64 - 0.5)));
			}
		});

		union(output, read)
	}
}

/// How far a ripple moves the content at 100%, for each unit of its size (how far apart its waves are).
pub const RIPPLE_AMPLITUDE_PER_SIZE: f64 = 3. / 16.;

/// For PSD interop, the sizes of PSD's Small, Medium, and Large ripples, each with the factor on its amount that gives its strength.
pub const PSD_RIPPLE_SIZES_AND_AMOUNT_FACTORS: [(f64, f64); 3] = [(8., 16. / 15.), (16., 1.), (32., 1.)];

/// The shape of each of a wave's undulations.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum WaveType {
	/// Smooth undulations.
	#[default]
	Sine,
	/// Undulations rising and falling along straight slopes.
	Triangle,
	/// Undulations jumping between their two extremes.
	Square,
}

/// For PSD interop, how much farther than itself the center of a full pinch reads from.
pub const PINCH_STRENGTH: f64 = 100. / 128.;

/// For PSD interop, the twirl angle in degrees matching PSD's whole-degree `angle`, which PSD turns by as if a radian were 57 degrees.
pub fn twirl_angle_from_psd(angle: i32) -> f64 {
	(angle as f64 / 57.).to_degrees()
}

/// The frame a warp acts within: the square from -0.5 to 0.5 that its `transform` places in the effect space, holding the ellipse it makes of the unit circle.
/// It's placed in the pixels that `effect_to_pixels` maps that space into, and is `None` where it collapses.
pub fn warp_frame(transform: DAffine2, effect_to_pixels: DAffine2) -> Option<EffectFrame> {
	EffectFrame::new(transform * DAffine2::from_translation(DVec2::splat(-0.5)), effect_to_pixels)
}

/// How many sides the polygon around a warp's ellipse has, bounding where it paints to within half a percent of the ellipse's size.
const ELLIPSE_BOUND_SIDES: usize = 32;

/// How many pixels apart a warp's frame's opposite sides lie at least for tracing the boundary of a region within it to bound what the region reads.
/// Across a thinner frame, the traced samples lie too far apart in it to follow the warp, like wrapping turning a whole revolution between two.
const MIN_TRACED_FRAME_PIXELS: f64 = 2.;

/// Where Spherize reads a point `distance` from its middle from, as a share of the way to its edge (from 0 to 1), for an `amount` bending fully at 1 or -1.
/// Below -1 it reads past the edge, and above about 2.75 it reads across the middle, where it's negative.
fn spherize_bend(distance: f64, amount: f64) -> f64 {
	match amount >= 0. {
		true => distance + amount * ((2. / std::f64::consts::PI) * distance.asin() - distance),
		false => distance - amount * ((std::f64::consts::FRAC_PI_2 * distance).sin() - distance),
	}
}

/// The most a Spherize cylinder of `amount` moves a point along its row, as a share of half its band's width, among points from `near` to `far` of the way out from the band's middle.
/// The shift grows from none at the middle to its peak, where the bend's slope is 1, then falls back to none at the edge, so it's largest at the peak or the end nearer it.
fn largest_bend_shift(amount: f64, near: f64, far: f64) -> f64 {
	let steepest = 2. / std::f64::consts::PI;
	let peak = if amount >= 0. { (1. - steepest * steepest).sqrt() } else { steepest * steepest.acos() };

	let shift = |distance: f64| (spherize_bend(distance, amount) - distance).abs();
	[near, far, peak.clamp(near, far)].into_iter().map(shift).fold(0., f64::max)
}

/// A warp within its frame (see [`warp_frame`]), which shows at each point the content from where [`FrameWarp::source`] maps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameWarp {
	/// Turns the content around the frame's center by up to an angle in radians, the most at the center and none at the edge of the ellipse inscribed in the frame, which turns as if it were a circle.
	Twirl { angle: f64 },
	/// Squeezes the content toward the frame's center within the ellipse inscribed in it, or pushes it out for a negative amount, as PSD does from -1 to 1. Past them, it grows stronger until it folds the content over, reading from past the ellipse or across its center.
	Pinch { amount: f64 },
	// For PSD interop, PSD's Normal mode is a sphere, its Horizontal Only is a cylinder, and its Vertical Only is a cylinder with the transform turned 90°
	/// Bulges the content out from the frame's center within the ellipse inscribed in it, or sinks it for a negative amount, as PSD does from -1 to 1. Past them, it grows stronger until it folds the content over (see [`spherize_bend`]).
	/// If `cylindrical`, it bends only along the frame's x axis, within a band as wide as the frame.
	Spherize { amount: f64, cylindrical: bool },
	/// Wraps the content around the frame's center, its top edge gathering at the center and its bottom edge running around the rim, or unwraps it from there if `inverse`. It clears what lies outside the frame.
	Polar { inverse: bool },
}

impl FrameWarp {
	/// The warp an operation carries out, if it's one of the frame warps, with the transform placing its frame (see [`warp_frame`]).
	pub fn of(operation: &EffectOperation) -> Option<(Self, DAffine2)> {
		Some(match *operation {
			EffectOperation::Twirl { angle, transform } => (Self::Twirl { angle: angle.to_radians() }, transform),
			EffectOperation::Pinch { amount, transform } => (Self::Pinch { amount: amount / 100. }, transform),
			EffectOperation::Spherize { amount, cylindrical, transform } => (Self::Spherize { amount: amount / 100., cylindrical }, transform),
			EffectOperation::PolarCoordinates { inverse, transform } => (Self::Polar { inverse }, transform),
			_ => return None,
		})
	}

	/// How far past the content the warp can paint in the effect space, on top of what's `painted` past the `corners` of its bounds there, given the `transform` placing its frame there.
	/// Unwrapping paints across the frame, a cylinder across its band along the rows through what's painted, and the others within its ellipse, bounded by a polygon around it.
	fn reach_around(&self, transform: DAffine2, corners: [DVec2; 4], painted: f64) -> f64 {
		// A collapsed frame paints nothing
		if collapses(&transform) {
			return 0.;
		}

		let outline: Vec<DVec2> = match *self {
			Self::Polar { inverse: true } => [DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y].map(|corner| corner - 0.5).to_vec(),
			Self::Spherize { cylindrical: true, .. } => {
				// The band's rows from the first through what's painted to the last, in the frame's unit square
				let to_unit = transform.inverse();
				let rows = corners.map(|corner| to_unit.transform_point2(corner).y);
				let spread = painted * to_unit.matrix2.row(1).length();
				let first = rows.into_iter().fold(f64::INFINITY, f64::min) - spread;
				let last = rows.into_iter().fold(f64::NEG_INFINITY, f64::max) + spread;

				vec![DVec2::new(-0.5, first), DVec2::new(0.5, first), DVec2::new(-0.5, last), DVec2::new(0.5, last)]
			}
			_ => {
				// Its corners lie half a side's turn off the axes, so those beside each axis lie on the frame's sides rather than past them
				let sides = ELLIPSE_BOUND_SIDES as f64;
				let radius = 0.5 / (std::f64::consts::PI / sides).cos();
				let corner = |index: usize| DVec2::from_angle(std::f64::consts::TAU * (index as f64 + 0.5) / sides) * radius;
				(0..ELLIPSE_BOUND_SIDES).map(corner).collect()
			}
		};

		outline.into_iter().map(|point| distance_outside(transform.transform_point2(point), corners)).fold(0., f64::max)
	}

	/// The part of its input, in pixels, that the warp reads to produce `output` (in pixels), within its `frame` there.
	pub fn source_region(&self, output: [DVec2; 2], frame: &EffectFrame) -> [DVec2; 2] {
		let (to_local, to_pixels) = (frame.pixels_to_local(), frame.local_to_pixels());

		let read = match *self {
			// Each row of a cylinder's band reads from along itself, however far the band runs past the frame
			Self::Spherize { cylindrical: true, amount } => {
				let half = frame.size.x / 2.;
				let [min, max] = local_bounds(output, to_local);
				if min.x >= half || max.x <= -half {
					return output;
				}

				// How far out from the band's middle the output reaches across it, within the band
				let (low, high) = (min.x.max(-half) / half, max.x.min(half) / half);
				let near = if low <= 0. && high >= 0. { 0. } else { low.abs().min(high.abs()) };
				let far = low.abs().max(high.abs());

				// It moves those points along their rows by at most the bend's largest shift among them, plus a pixel that interpolating reads past it
				let shift = largest_bend_shift(amount, near, far) * half;
				let reach = (to_pixels.matrix2.x_axis * shift).abs() + 1.;
				[output[0] - reach, output[1] + reach]
			}
			Self::Pinch { .. } | Self::Spherize { cylindrical: false, .. } => match self.radial_source_region(output, frame) {
				Some(read) => read,
				None => return output,
			},
			_ => {
				// Only the output within a pixel of the frame reads elsewhere, as past it the content stays as it is or clears
				let [frame_min, frame_max] = frame.pixel_bounds();
				let within = intersection(output, [frame_min - 1., frame_max + 1.]);
				if within[0].cmpgt(within[1]).any() {
					return output;
				}

				// Where the warp tears, or across a frame too thin for the traced samples to follow how fast the warp changes, the boundary doesn't bound what it reads, which may lie anywhere in the frame.
				// How thin it is is the least distance between its opposite sides, its area over the length of the longest side.
				let sides = frame.to_pixels.matrix2;
				let thin = sides.determinant().abs() / sides.x_axis.length().max(sides.y_axis.length()) < MIN_TRACED_FRAME_PIXELS;

				// Wrapping also reads across the seam where its source lies within a pixel's extent of the left or right side, which happens less than 2π extents from the seam.
				let seam_reach = DVec2::X * std::f64::consts::TAU * frame.pixel_extent().x;
				let [min, max] = local_bounds(within, to_local);
				if thin || self.tears_within([min - seam_reach, max + seam_reach]) {
					frame.pixel_bounds()
				} else {
					let read = traced_bounds(within, |point, include| include(to_pixels.transform_point2(self.source(to_local.transform_point2(point), frame.size))));
					match self {
						Self::Polar { .. } => intersection(read, frame.pixel_bounds()),
						_ => read,
					}
				}
			}
		};

		// A read that misses the frame adds nothing
		match read[0].cmple(read[1]).all() {
			true => union(output, read),
			false => output,
		}
	}

	/// The part of its input, in pixels, that a radial warp (Pinch, or Spherize as a sphere) reads to produce `output` (in pixels) within its ellipse, or `None` where the output misses the ellipse.
	/// Each point reads its offset from the center scaled, so the reads lie both along the output's directions (or the opposite ones) as far as its distances read from, and within its corners scaled alike.
	fn radial_source_region(&self, output: [DVec2; 2], frame: &EffectFrame) -> Option<[DVec2; 2]> {
		// The output's corners, and where they lie where the ellipse is the unit circle
		let half = frame.size / 2.;
		let to_circle = DAffine2::from_scale(half.recip()) * frame.pixels_to_local();
		let [min, max] = output;
		let pixel_corners = [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)];
		let corners = pixel_corners.map(|corner| to_circle.transform_point2(corner));

		// How far from the center the output spans within the ellipse, past which the content stays as it is
		let nearest = distance_outside(DVec2::ZERO, corners);
		let farthest = corners.into_iter().map(DVec2::length).fold(0., f64::max).min(1.);
		if nearest >= 1. {
			return None;
		}

		// The output's corners scaled about the center as much as the nearest and farthest points scale theirs, which bound how much those between do
		let center = frame.local_to_pixels().transform_point2(DVec2::ZERO);
		let scales = [nearest, farthest].map(|distance| self.radial_scale(distance));
		let scaled = pixel_corners.into_iter().flat_map(|corner| scales.map(|scale| center + (corner - center) * scale));
		let within_scaled_corners = scaled.fold([DVec2::INFINITY, DVec2::NEG_INFINITY], |[low, high], point| [low.min(point), high.max(point)]);

		// The least and most distances those read from, negative across the center, at the ends or where the warp turns back between them
		let turning_points = self.radial_turning_points().into_iter().filter(|distance| (nearest..=farthest).contains(distance));
		let reads = [nearest, farthest].into_iter().chain(turning_points).map(|distance| self.radial_read(distance));
		let (least, most) = reads.fold((f64::INFINITY, f64::NEG_INFINITY), |(least, most), read| (least.min(read), most.max(read)));

		// The directions the output spans from the center: all of them around a center within it, or else those between its corners, less than half a turn apart
		let (start, span) = match nearest > 0. {
			true => {
				let middle = corners.into_iter().sum::<DVec2>() / 4.;
				let angles = corners.map(|corner| middle.perp_dot(corner).atan2(middle.dot(corner)));
				let first = angles.into_iter().fold(f64::INFINITY, f64::min);
				let last = angles.into_iter().fold(f64::NEG_INFINITY, f64::max);
				(middle.to_angle() + first, last - first)
			}
			false => (0., std::f64::consts::TAU),
		};

		// Points at the least and most distances along those directions, also pushed out so the polygon through them holds the arcs between
		let steps = (span / std::f64::consts::TAU * ELLIPSE_BOUND_SIDES as f64).ceil().max(1.);
		let outward = 1. / (span / steps / 2.).cos();
		let to_pixels = frame.local_to_pixels() * DAffine2::from_scale(half);
		let mut along_directions = [DVec2::INFINITY, DVec2::NEG_INFINITY];
		for step in 0..=steps as usize {
			let direction = DVec2::from_angle(start + span * step as f64 / steps);
			for distance in [least, least * outward, most, most * outward] {
				let point = to_pixels.transform_point2(direction * distance);
				along_directions = [along_directions[0].min(point), along_directions[1].max(point)];
			}
		}

		// Where both bounds hold, plus a pixel that interpolating reads past them
		let [low, high] = intersection(along_directions, within_scaled_corners);
		Some([low - 1., high + 1.])
	}

	/// How many times its offset from the center a radial warp (Pinch, or Spherize as a sphere) reads a point `distance` from the center at, which only rises or only falls out from the center.
	fn radial_scale(&self, distance: f64) -> f64 {
		match *self {
			Self::Pinch { amount } => 1. + amount * PINCH_STRENGTH * (1. - distance * distance).powi(2),
			// At the center, where it can't divide, its limit there (the bend's slope)
			Self::Spherize { amount, .. } if distance == 0. => match amount >= 0. {
				true => 1. + amount * (std::f64::consts::FRAC_2_PI - 1.),
				false => 1. - amount * (std::f64::consts::FRAC_PI_2 - 1.),
			},
			Self::Spherize { amount, .. } => spherize_bend(distance, amount) / distance,
			_ => 1.,
		}
	}

	/// How far from the center a radial warp (Pinch, or Spherize as a sphere) reads a point `distance` from it, both as shares of the way to the ellipse's rim, which is negative across the center.
	fn radial_read(&self, distance: f64) -> f64 {
		match *self {
			Self::Pinch { amount } => distance * (1. + amount * PINCH_STRENGTH * (1. - distance * distance).powi(2)),
			Self::Spherize { amount, .. } => spherize_bend(distance, amount),
			_ => distance,
		}
	}

	/// The distances from the center where a radial warp's read distance (see [`Self::radial_read`]) turns back, which it does only past an amount of 1 or -1.
	fn radial_turning_points(&self) -> Vec<f64> {
		match *self {
			// Where the slope 1 + s(1 - u)(1 - 5u) is zero, for its strength s and the squared distance u
			Self::Pinch { amount } => {
				let strength = amount * PINCH_STRENGTH;
				let discriminant = 16. * strength * strength - 20. * strength;
				if strength == 0. || discriminant < 0. {
					return Vec::new();
				}

				let squared_distances = [-1., 1.].map(|sign| (6. * strength + sign * discriminant.sqrt()) / (10. * strength));
				squared_distances.into_iter().filter(|squared| (0. ..=1.).contains(squared)).map(f64::sqrt).collect()
			}
			// Where the bend's slope is zero, at √(1 - d²) = (2/π)a/(a - 1) for an amount a above 1, or cos(πd/2) = (2/π)(1 + 1/a) below -1
			Self::Spherize { amount, .. } if amount > 1. => {
				let root = std::f64::consts::FRAC_2_PI * amount / (amount - 1.);
				if root <= 1. { vec![(1. - root * root).sqrt()] } else { Vec::new() }
			}
			Self::Spherize { amount, .. } if amount < -1. => vec![std::f64::consts::FRAC_2_PI * (std::f64::consts::FRAC_2_PI * (1. + 1. / amount)).acos()],
			_ => Vec::new(),
		}
	}

	/// Whether the warp tears within a region of the frame's local space (between `min` and `max`), so the region's boundary doesn't bound where its points read from.
	/// Only wrapping around the center tears, at the center and along the seam straight up from it, where the frame's left and right edges meet.
	pub fn tears_within(&self, [min, max]: [DVec2; 2]) -> bool {
		let Self::Polar { inverse: false } = self else { return false };
		min.x <= 0. && max.x >= 0. && min.y <= 0.
	}

	/// A number identifying the warp to the shaders, followed by its two settings.
	pub fn shader_parameters(&self) -> [f32; 3] {
		match *self {
			Self::Twirl { angle } => [0., angle as f32, 0.],
			Self::Pinch { amount } => [1., (amount * PINCH_STRENGTH) as f32, 0.],
			Self::Spherize { amount, cylindrical } => [2., amount as f32, cylindrical as u32 as f32],
			Self::Polar { inverse } => [3., inverse as u32 as f32, 0.],
		}
	}

	/// Where the point at `local` (in the local space of a frame `size` across) reads the content from, in the same space.
	pub fn source(&self, local: DVec2, size: DVec2) -> DVec2 {
		let half = size / 2.;
		let normalized = local / half;

		match *self {
			Self::Twirl { angle } => {
				// For PSD interop, the turn falls off with the square of the distance from the center
				let distance = normalized.length();
				if distance >= 1. {
					return local;
				}
				DVec2::from_angle(-angle * (1. - distance).powi(2)).rotate(normalized) * half
			}
			Self::Pinch { amount } => {
				let distance_squared = normalized.length_squared();
				if distance_squared >= 1. {
					return local;
				}
				local * (1. + amount * PINCH_STRENGTH * (1. - distance_squared).powi(2))
			}
			Self::Spherize { amount, cylindrical } => {
				let bend = |distance: f64| spherize_bend(distance, amount);
				match cylindrical {
					false => {
						let distance = normalized.length();
						if distance >= 1. || distance <= 0. {
							return local;
						}
						local * (bend(distance) / distance)
					}
					// It bends each row within a band as wide as the frame, running endlessly past its top and bottom
					true => {
						if normalized.x.abs() >= 1. {
							return local;
						}
						DVec2::new(normalized.x.signum() * bend(normalized.x.abs()) * half.x, local.y)
					}
				}
			}
			// The angle counterclockwise from straight down runs across, and the distance from the center runs down
			Self::Polar { inverse: false } => {
				let angle = normalized.x.atan2(normalized.y);
				DVec2::new(angle / std::f64::consts::PI, normalized.length() * 2. - 1.) * half
			}
			Self::Polar { inverse: true } => {
				let angle = normalized.x * std::f64::consts::PI;
				let distance = (normalized.y + 1.) / 2.;
				DVec2::new(angle.sin(), angle.cos()) * distance * half
			}
		}
	}
}

/// The [`Warp`] that `operation`, if a Warp, bends its square by, from its percentages, with the transform placing its square (see [`warp_frame`]).
pub fn warp_of(operation: &EffectOperation) -> Option<(Warp, DAffine2)> {
	let EffectOperation::Warp {
		style,
		bend,
		horizontal_distortion,
		vertical_distortion,
		vertical,
		transform,
	} = *operation
	else {
		return None;
	};

	let warp = Warp {
		style,
		bend: bend / 100.,
		horizontal_distortion: horizontal_distortion / 100.,
		vertical_distortion: vertical_distortion / 100.,
		vertical,
	};
	Some((warp, transform))
}

/// About how many texels long a Warp's cells are, short enough that the source each texel interpolates lies where Newton's method polishes it from, unless the grid reaches its most cells.
pub const WARP_CELL_TEXELS: f64 = 8.;

/// The most cells across or down a Warp's grid, which bounds how many triangles it draws.
pub const MAX_WARP_CELLS: u32 = 512;

/// How many steps of Newton's method polish each texel's interpolated source onto the exact patch.
pub const WARP_POLISH_STEPS: u32 = 2;

/// How far past each side of its `square`, as fractions of it, a Warp's patch runs, carrying the square's edge as it fades:
/// a pixel along each side, or where pixels are larger, the most its reach counts (see [`WARP_FADE`]).
fn warp_fade(square: &EffectFrame) -> DVec2 {
	let pixel_lengths = DVec2::new(square.to_pixels.matrix2.x_axis.length(), square.to_pixels.matrix2.y_axis.length());
	pixel_lengths.recip().min(WARP_FADE / square.size)
}

/// How far each way the edge of a Warp's `square` fades across its sides, in its local space: half its fade, which is half a pixel along each side where it fits.
/// A side the patch keeps in place fades by it as the square's own edge does.
pub fn warp_half_fade(square: &EffectFrame) -> DVec2 {
	warp_fade(square) * square.size / 2.
}

/// How many steps of Newton's method find the point of a side's curve nearest a texel.
pub const WARP_NEAREST_STEPS: u32 = 3;

/// How many times sharper than the square's own a corner of a Warp's patch may be for its fringe to miter past the corner, which reaches as many times as far past it at most.
pub const WARP_MITER_LIMIT: f64 = 2.;

/// What a fragment of a Warp's triangles draws: the patch within its square, or the fringe its edge fades across past one of the square's sides or corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarpFragment {
	Within,
	/// Past the left, right, top, or bottom side (0 to 3).
	PastSide(usize),
	/// Past the top left, top right, bottom left, or bottom right corner (0 to 3), beside its left or right side and its top or bottom one.
	PastCorner(usize),
}

/// What a fragment of a Warp's triangles shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpShade {
	/// How much of its texel the warped square covers.
	pub coverage: f64,
	/// The parameters (s, t) where it reads the content.
	pub read: DVec2,
}

/// The point at `t` of the cubic Bezier curve with these control `points`, and its first and second derivatives there. O(1).
fn cubic_at(points: [DVec2; 4], t: f64) -> [DVec2; 3] {
	let rest = 1. - t;
	let point = points[0] * (rest * rest * rest) + points[1] * (3. * t * rest * rest) + points[2] * (3. * t * t * rest) + points[3] * (t * t * t);
	let first = (points[1] - points[0]) * (3. * rest * rest) + (points[2] - points[1]) * (6. * t * rest) + (points[3] - points[2]) * (3. * t * t);
	let second = (points[2] - points[1] * 2. + points[0]) * (6. * rest) + (points[3] - points[2] * 2. + points[1]) * (6. * t);
	[point, first, second]
}

/// A Warp's patch over the part of its square a texture reads, in its texels, cut into a grid of cells that each split into two triangles,
/// and a fringe of quads past the square's sides and corners there, across which its edge fades.
/// Each triangle paints the content within the square that its texels interpolate the source of, polished onto the exact patch, with those where the patch turns over painted on top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WarpTessellation {
	/// The patch in texels, over parameters (s, t) with a unit square that's the part of the warp's square the texture reads.
	pub patch: WarpMesh,
	/// How many cells across and down the grid spans.
	pub cells: [u32; 2],
	/// Places the parameters (s, t) on the texels the content is read from.
	pub source: DAffine2,
	/// Maps the texels into the square's local space (see [`EffectFrame`]).
	pub texels_to_local: DAffine2,
	/// How far the square's edge fades each way across its sides, in its local space (see [`warp_half_fade`]).
	pub half_fade: DVec2,
	/// How far the edge fades each way across the left and right sides, and the top and bottom, in the texels square to them.
	pub fringe: DVec2,
	/// Whether the parameters' unit square reaches the warp's square's left, right, top, and bottom sides, which have fringes.
	pub sides: [bool; 4],
}

impl WarpTessellation {
	/// The tessellation of the `mesh` (as fractions of the `square`) over the part of the square that a texture `size` texels across reads.
	/// The patch keeps only that part, so its texels stay precise in 32-bit math however far the square reaches past the texture. `None` where there's nothing to draw or the square is degenerate.
	pub fn new(mesh: &WarpMesh, square: &EffectFrame, size: DVec2) -> Option<Self> {
		// The part of the square that the texture covers, with the texel past its edges that interpolating fades into
		let [texture_low, texture_high] = local_bounds([-DVec2::ONE, size + 1.], square.to_pixels.inverse());
		let (low, high) = (texture_low.max(DVec2::ZERO), texture_high.min(DVec2::ONE));
		if !(low.cmplt(high).all() && low.is_finite() && high.is_finite()) {
			return None;
		}

		let source = square.to_pixels * DAffine2::from_translation(low) * DAffine2::from_scale(high - low);
		let patch = mesh.transformed(square.to_pixels).over(low, high);

		// Cells short enough along each parameter for the longest its tangent grows over the patch
		let lengths = patch.tangent_bounds();
		let count = |length: f64| (length / WARP_CELL_TEXELS).ceil().clamp(1., MAX_WARP_CELLS as f64) as u32;
		let cells = [count(lengths.x), count(lengths.y)];

		// The fade measured square to the sides in the texels, for which each local coordinate's gradient gives how fast it changes there
		let texels_to_local = square.pixels_to_local();
		let half_fade = warp_half_fade(square);
		let gradients = DVec2::new(texels_to_local.matrix2.row(0).length(), texels_to_local.matrix2.row(1).length());

		let finite = patch.0.iter().flatten().all(|point| point.is_finite()) && source.is_finite();
		finite.then(|| Self {
			patch,
			cells,
			source,
			texels_to_local,
			half_fade,
			fringe: half_fade / gradients,
			sides: [low.x <= 0., high.x >= 1., low.y <= 0., high.y >= 1.],
		})
	}

	/// The parameters (s, t) of the grid's corner `index` (its column and row), and where the patch carries them in the texels.
	pub fn vertex(&self, [column, row]: [u32; 2]) -> (DVec2, DVec2) {
		let parameters = DVec2::new(column as f64 / self.cells[0] as f64, row as f64 / self.cells[1] as f64);
		(parameters, self.patch.point(parameters))
	}

	/// The fringe's corner at the grid's index `along` the square's side `side` (see [`WarpFragment::PastSide`]): its parameters on the side, and where it lies in the texels,
	/// on the side or at its `outer` edge, which lies twice the fade past the side, out of the square.
	pub fn fringe_vertex(&self, side: usize, along: u32, outer: bool) -> (DVec2, DVec2) {
		let axis = side / 2;
		let mut index = [along; 2];
		index[axis] = if side % 2 == 0 { 0 } else { self.cells[axis] };

		let (parameters, point) = self.vertex(index);
		if !outer {
			return (parameters, point);
		}

		// At a corner where the other side's fringe meets it, it reaches as far as the corner's quad does
		let last = self.cells[1 - axis];
		let end = (along == last) as usize;
		let (other, corner) = if axis == 0 { (2 + end, side + 2 * end) } else { (end, end + 2 * (side % 2)) };
		if (along == 0 || along == last) && self.sides[other] {
			return (parameters, point + self.corner_outward(corner)[axis]);
		}
		(parameters, point + self.outward(side, parameters[1 - axis]))
	}

	/// The corner of the fringe past the square's corner `corner` (see [`WarpFragment::PastCorner`]): its parameters there, and where it lies in the texels,
	/// past the corner by as far as the fringes of its sides reach where `outer` along each.
	pub fn corner_vertex(&self, corner: usize, outer: [bool; 2]) -> (DVec2, DVec2) {
		let (parameters, point) = self.vertex([(corner % 2) as u32 * self.cells[0], (corner / 2) as u32 * self.cells[1]]);
		let reach = self.corner_outward(corner);
		(parameters, point + (0..2).filter(|&index| outer[index]).map(|index| reach[index]).sum::<DVec2>())
	}

	/// How far the fringe past `side` reaches from its point at the parameter `along` it, in the texels: twice the fade there, out of the square.
	fn outward(&self, side: usize, along: f64) -> DVec2 {
		let [_, tangent, _] = cubic_at(self.side_curves(side).0, along);
		-self.side_normal(side, tangent) * 2. * self.fringe[side / 2]
	}

	/// How far the fringe reaches past the square's corner `corner`, past its left or right side and past its top or bottom one, in the texels: twice the fade past each side along the other's tangent,
	/// mitering so the corner's quad meets the sides' fringes along their lines, or along each side's normal where the corner turns in or is sharper than [`WARP_MITER_LIMIT`] allows.
	fn corner_outward(&self, corner: usize) -> [DVec2; 2] {
		let sides = [corner % 2, 2 + corner / 2];
		let ends = [corner / 2, corner % 2];
		let reach = sides.map(|side| 2. * self.fringe[side / 2]);

		// Each side's normal at the corner, and its tangent heading from the corner along it
		let [(normal_x, heading_x), (normal_y, heading_y)] = std::array::from_fn(|index| {
			let [_, tangent, _] = cubic_at(self.side_curves(sides[index]).0, ends[index] as f64);
			let heading = if ends[index] == 0 { tangent } else { -tangent };
			(self.side_normal(sides[index], tangent), heading.normalize_or_zero())
		});
		let sines = [normal_x.dot(heading_y), normal_y.dot(heading_x)];

		// The square's own corners, as sharp as its axes are slanted in the texels
		let axes = self.texels_to_local.matrix2;
		let square_sine = axes.determinant().abs() / (axes.row(0).length() * axes.row(1).length());

		if sines.iter().all(|&sine| sine * WARP_MITER_LIMIT >= square_sine) {
			[-heading_y * (reach[0] / sines[0]), -heading_x * (reach[1] / sines[1])]
		} else {
			[-normal_x * reach[0], -normal_y * reach[1]]
		}
	}

	/// The curve the patch bends `side` into in the texels, over the parameter along it, and the cubic of the patch's tangent across it, heading into the square.
	fn side_curves(&self, side: usize) -> ([DVec2; 4], [DVec2; 4]) {
		let points = &self.patch.0;
		match side {
			0 => (std::array::from_fn(|row| points[row][0]), std::array::from_fn(|row| (points[row][1] - points[row][0]) * 3.)),
			1 => (std::array::from_fn(|row| points[row][3]), std::array::from_fn(|row| (points[row][2] - points[row][3]) * 3.)),
			2 => (points[0], std::array::from_fn(|column| (points[1][column] - points[0][column]) * 3.)),
			_ => (points[3], std::array::from_fn(|column| (points[2][column] - points[3][column]) * 3.)),
		}
	}

	/// The unit normal of `side`'s curve where its tangent is `tangent`, facing into the square as the patch carries it, the way the sheet runs from the side where it isn't turned over.
	/// It turns with the curve alone, so it's smooth along it.
	fn side_normal(&self, side: usize, tangent: DVec2) -> DVec2 {
		let handedness = if side == 1 || side == 2 { 1. } else { -1. };
		tangent.perp().normalize_or_zero() * (handedness * self.source.matrix2.determinant().signum())
	}

	/// How much of the texel centered at `target` lies inside the curve the patch bends `side` into, along the side's axis, and the parameter along the side where it's nearest.
	/// It fades by the texel's distance from the curve where it's nearest (from the `seed` along it), measured as the square's own sides measure it, so it matches their fade where the patch keeps the side in place.
	fn side_coverage(&self, side: usize, seed: f64, target: DVec2) -> (f64, f64) {
		let (curve, _) = self.side_curves(side);
		let axis = side / 2;

		// Newton's method on where the offset from the curve meets its tangent squarely, keeping the nearest point it reaches, since it heads off past where the curve bends around the texel
		let mut along = seed.clamp(0., 1.);
		let mut nearest = (f64::INFINITY, along, DVec2::ZERO, DVec2::ZERO);
		for step_index in 0..=WARP_NEAREST_STEPS {
			let [point, first, second] = cubic_at(curve, along);
			let offset = point - target;
			if offset.length_squared() < nearest.0 {
				nearest = (offset.length_squared(), along, point, first);
			}
			if step_index == WARP_NEAREST_STEPS {
				break;
			}

			let slope = offset.dot(first);
			let curvature = first.length_squared() + offset.dot(second);
			let step = if curvature > 0. {
				slope / curvature
			} else {
				slope / first.length_squared().max(f64::MIN_POSITIVE)
			};
			along = (along - step).clamp(0., 1.);
		}

		// Farther from the nearest point found than the fringe reaches past it, the texel lies far within, or the search landed on a far part of the curve facing elsewhere, so it isn't faded
		let (nearest_squared, along, point, tangent) = nearest;
		if nearest_squared > WARP_FRINGE_PIXELS * WARP_FRINGE_PIXELS {
			return (1., along);
		}
		let distance = self.side_normal(side, tangent).dot(target - point) * self.texels_to_local.matrix2.row(axis).length();
		((0.5 + distance / (2. * self.half_fade[axis])).clamp(0., 1.), along)
	}

	/// Whether the sheet heads into the square from `side` and runs out to the `parameters` across it without folding back, so the side's curve is its edge there.
	/// Along the line of parameters level with them, the sheet's speed away from the curve is a quadratic, positive throughout exactly where its Bernstein coefficients show it.
	fn unfolded_from_side(&self, side: usize, parameters: DVec2) -> bool {
		let axis = side / 2;
		let along = parameters[1 - axis].clamp(0., 1.);
		let (curve, across) = self.side_curves(side);
		let [_, tangent, _] = cubic_at(curve, along);
		let [across, ..] = cubic_at(across, along);
		let normal = self.side_normal(side, tangent);
		if across.dot(normal) <= 0. {
			return false;
		}

		// The patch's line through the parameters, across the side
		let rest = 1. - along;
		let bases = [rest * rest * rest, 3. * along * rest * rest, 3. * along * along * rest, along * along * along];
		let points = &self.patch.0;
		let line: [DVec2; 4] = match axis {
			0 => std::array::from_fn(|column| (0..4).map(|row| points[row][column] * bases[row]).sum()),
			_ => std::array::from_fn(|row| (0..4).map(|column| points[row][column] * bases[column]).sum()),
		};

		// Its speed away from the side's curve from the side to the parameters, heading into the square
		let (start, end) = (if side % 2 == 0 { 0. } else { 1. }, parameters[axis].clamp(0., 1.));
		let heading = if side % 2 == 0 { 1. } else { -1. };
		let [_, start_first, start_second] = cubic_at(line, start);
		let [_, end_first, _] = cubic_at(line, end);
		let (start_speed, end_speed) = (heading * normal.dot(start_first), heading * normal.dot(end_first));
		let middle = start_speed + (end - start) / 2. * heading * normal.dot(start_second);
		start_speed > 0. && end_speed > 0. && (middle > 0. || start_speed * end_speed > middle * middle)
	}

	/// What a `fragment` of the triangles shows at the texel centered at `target`, from the parameters (s, t) it interpolates there (polished onto the patch within the square).
	/// Within the square, it's the content its parameters read, faded by its distance past the nearer side's curve along each axis where the sheet runs out to it from that side.
	/// Past a side or corner, it's the content where the side's curve lies nearest, faded the same way. O(steps).
	pub fn shade(&self, fragment: WarpFragment, parameters: DVec2, target: DVec2) -> WarpShade {
		let local = |parameters: DVec2| (self.texels_to_local * self.source).transform_point2(parameters);
		let nearer_side = |axis: usize, parameters: DVec2| 2 * axis + (local(parameters)[axis] > 0.) as usize;
		let from_side = |side: usize, parameters: DVec2| if self.sides[side] { self.side_coverage(side, parameters[1 - side / 2], target).0 } else { 1. };

		match fragment {
			WarpFragment::Within => {
				let coverage = (0..2).map(|axis| {
					let side = nearer_side(axis, parameters);
					if !self.sides[side] {
						return 1.;
					}

					// Far past the side's curve, the sheet covers the texel along its axis, as it does where it folds back over the side from deeper within the square
					let (curve, _) = self.side_curves(side);
					let [min, max] = curve.iter().fold([DVec2::INFINITY, DVec2::NEG_INFINITY], |[min, max], &point| [min.min(point), max.max(point)]);
					let reach = self.fringe[axis];
					let far = target.cmplt(min - reach).any() || target.cmpgt(max + reach).any();
					if far || !self.unfolded_from_side(side, parameters) {
						return 1.;
					}
					self.side_coverage(side, parameters[1 - axis], target).0
				});
				WarpShade {
					coverage: coverage.product(),
					read: parameters,
				}
			}
			WarpFragment::PastSide(side) => {
				let axis = side / 2;
				let (coverage, along) = self.side_coverage(side, parameters[1 - axis], target);
				let mut read = parameters;
				read[axis] = (side % 2) as f64;
				read[1 - axis] = along;
				WarpShade {
					coverage: coverage * from_side(nearer_side(1 - axis, read), read),
					read,
				}
			}
			WarpFragment::PastCorner(corner) => {
				let read = DVec2::new((corner % 2) as f64, (corner / 2) as f64);
				WarpShade {
					coverage: from_side(corner % 2, read) * from_side(2 + corner / 2, read),
					read,
				}
			}
		}
	}

	/// The parameters (s, t) that the patch carries onto the `target` texel, polished by Newton's method from the `seed` a triangle interpolates there.
	/// Where the polish can't converge (near a fold's crease or a collapsed side) or lands farther than the seed, the seed stands. O(steps).
	pub fn polished(&self, seed: DVec2, target: DVec2) -> DVec2 {
		let cell = DVec2::ONE / DVec2::new(self.cells[0] as f64, self.cells[1] as f64);

		let mut parameters = seed;
		let mut seed_distance = f64::INFINITY;
		for step_index in 0..WARP_POLISH_STEPS {
			let [point, along_s, along_t] = self.patch.point_and_tangents(parameters);
			let residual = point - target;
			if step_index == 0 {
				seed_distance = residual.length();
			}

			let determinant = along_s.perp_dot(along_t);
			if determinant.abs() <= 1e-6 * along_s.length() * along_t.length() {
				break;
			}
			let step = DVec2::new(residual.perp_dot(along_t), along_s.perp_dot(residual)) / determinant;
			if step.abs().cmpgt(cell.abs()).any() {
				return seed;
			}
			parameters -= step;
		}

		let distance = (self.patch.point(parameters) - target).length();
		if distance <= 0.5 && distance <= seed_distance { parameters } else { seed }
	}
}

/// The most cells the search for what a Warp reads looks at.
const WARP_SOURCE_CELLS: usize = 16_384;

/// How far past where the patch carries a Warp's square its fringe reaches, in pixels, reading the content at the square's sides and corners:
/// past a corner, a pixel along each side, as many times as far as the miter limit allows, at most.
const WARP_FRINGE_PIXELS: f64 = 2. * WARP_MITER_LIMIT;

/// The bounding box, in pixels, of where the Warp of the `mesh` (as fractions of the `square`) reads from to produce the `output` region (in pixels), unclamped and possibly empty.
/// Cells of the square are kept where the box around their part of the patch meets the output or its fringe, the largest split first until small beside it, so every layer of a fold counts and the budget ends on cells of one size.
/// O(cells in the output × log of them).
fn warp_source(mesh: &WarpMesh, square: &EffectFrame, output: [DVec2; 2]) -> [DVec2; 2] {
	let in_pixels = mesh.transformed(square.to_pixels);
	let output = [output[0] - WARP_FRINGE_PIXELS, output[1] + WARP_FRINGE_PIXELS];
	let leaf_size = ((output[1] - output[0]).max_element() / 8.).max(1.);
	let source_of = |(start, end): (DVec2, DVec2)| local_bounds([start, end], square.to_pixels);

	// Cells queued by the size of their source, largest first, since the bits of a float that isn't negative order as it does
	let mut cells: Vec<(DVec2, DVec2)> = Vec::new();
	let mut queue = std::collections::BinaryHeap::new();
	let enqueue = |cells: &mut Vec<(DVec2, DVec2)>, queue: &mut std::collections::BinaryHeap<(u64, usize)>, cell: (DVec2, DVec2)| {
		let [min, max] = source_of(cell);
		cells.push(cell);
		queue.push(((max - min).max_element().max(0.).to_bits(), cells.len() - 1));
	};
	enqueue(&mut cells, &mut queue, (DVec2::ZERO, DVec2::ONE));

	let mut read = [DVec2::INFINITY, DVec2::NEG_INFINITY];
	let mut looked = 0;
	while let Some((_, index)) = queue.pop() {
		let (start, end) = cells[index];
		looked += 1;
		let [min, max] = in_pixels.over(start, end).hull_bounds();
		if !(min.cmple(output[1]).all() && max.cmpge(output[0]).all()) {
			continue;
		}

		let source = source_of((start, end));
		if (source[1] - source[0]).max_element() <= leaf_size || looked + queue.len() >= WARP_SOURCE_CELLS {
			read = union(read, source);
			continue;
		}

		let middle = (start + end) / 2.;
		for cell in [
			(start, middle),
			(DVec2::new(middle.x, start.y), DVec2::new(end.x, middle.y)),
			(DVec2::new(start.x, middle.y), DVec2::new(middle.x, end.y)),
			(middle, end),
		] {
			enqueue(&mut cells, &mut queue, cell);
		}
	}

	// Each texel interpolates the pixels around its source, or the nearest the square covers among the 16 around it, up to two past it
	[read[0] - 2., read[1] + 2.]
}

/// The part of its input, in pixels, that the Warp of the `mesh` (as fractions of the `square`) reads to produce `output` (in pixels):
/// what the patch carries there from within the square, which reads only the pixels the square covers, along with the output itself, as Polar Coordinates also counts it though it clears there.
pub fn warp_source_region(mesh: &WarpMesh, square: &EffectFrame, output: [DVec2; 2]) -> [DVec2; 2] {
	let [square_min, square_max] = square.pixel_bounds();
	let read = intersection(warp_source(mesh, square, output), [square_min - 1., square_max + 1.]);

	// A read that misses the square adds nothing
	match read[0].cmple(read[1]).all() {
		true => union(output, read),
		false => output,
	}
}

/// How many cells across and down a warp's patch splits into to bound it, so their control points hug it closely.
const WARP_REACH_CELLS: u32 = 8;

/// How far past where its patch carries its square's sides, in the effect space, a Warp's edge fades at most, which its reach counts: the pixel it fades across, at a pixel per unit or more.
const WARP_FADE: f64 = 1.;

/// How far past the parallelogram with these `corners` (the content's bounds in the effect space) the `warp` paints within the square its `transform` places there.
/// It paints within the patch over the square, so within the control points of the patch over each of many cells, and its edge fades past it by at most the fade, or past a corner, as many times as the miter limit allows. O(cells).
fn warp_reach_around(warp: &Warp, transform: DAffine2, corners: [DVec2; 4]) -> f64 {
	let placement = transform * DAffine2::from_translation(DVec2::splat(-0.5));
	if collapses(&placement) {
		return 0.;
	}

	// The warp bends the shape its square has in the effect space, as the renderers' meshes do
	let mesh = warp.mesh(DVec2::new(placement.matrix2.x_axis.length(), placement.matrix2.y_axis.length())).transformed(placement);

	// The signed distance past a convex shape is convex, so over the hull of each part's control points it's greatest at one of them
	let cell = 1. / WARP_REACH_CELLS as f64;
	let farthest = (0..WARP_REACH_CELLS * WARP_REACH_CELLS)
		.flat_map(|index| {
			let corner = cell * DVec2::new((index % WARP_REACH_CELLS) as f64, (index / WARP_REACH_CELLS) as f64);
			mesh.over(corner, corner + cell).0.into_iter().flatten()
		})
		.map(|point| signed_distance_outside(point, corners))
		.fold(f64::NEG_INFINITY, f64::max);
	(farthest + WARP_FADE * WARP_MITER_LIMIT).max(0.)
}

/// Which maps move the content in a displacement, and which ways.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum DisplaceMode {
	/// One map moves the content along an angle.
	#[default]
	Angle,
	/// One map moves the content across, and another moves it down.
	#[label("X and Y")]
	XAndY,
}

/// For PSD interop, the 8-bit level of a displacement map's luminance that moves nothing, which black lies the farthest from.
pub const DISPLACEMENT_NEUTRAL_LEVEL: f64 = 128.;

/// The share of its distance that a displacement map's premultiplied gamma-encoded `color` moves the content, by its luminance as an SVG luminance mask reads it:
/// -1 at black, none at the neutral level, and 127/128 at white. Where the map is translucent it's seen over the neutral level.
pub fn displacement_amount(color: [f32; 4]) -> f64 {
	let luminance = mask_coverage(color, MaskMode::LuminanceSvg) as f64;
	let level = luminance * 255. + DISPLACEMENT_NEUTRAL_LEVEL * (1. - color[3] as f64);
	(level - DISPLACEMENT_NEUTRAL_LEVEL) / DISPLACEMENT_NEUTRAL_LEVEL
}

/// How far from a point a displacement reads the content it shows there, in the frame's local space, given a map's premultiplied gamma-encoded `color` there and the content's `movement` at an amount of 1.
/// The content moves by that share of its movement, so the point reads from the opposite way.
pub fn map_displacement(color: [f32; 4], movement: DVec2) -> DVec2 {
	-displacement_amount(color) * movement
}

/// A displacement that moves each point within the content's frame by a procedural field of where it lies, measured along the frame's sides from the content's origin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DisplacementField {
	/// Plane waves crossing at uneven angles, each moving points along its direction like the slopes of ripples on a pond.
	/// Its own pattern, rather than PSD's, which ripples by a fixed tile of displacements.
	Ripple { wavelength: f64, amplitude: f64 },
	/// Generators each moving points across by an undulation down the frame, and down by an undulation across it, scaled by `scale` each way, which reverses it where negative.
	/// A negative wavelength mirrors a generator's undulations, and one of 0 moves nothing.
	Wave {
		wave_type: WaveType,
		total_generators: u32,
		wavelength: [f64; 2],
		amplitude: [f64; 2],
		scale: DVec2,
		seed: u32,
	},
}

/// A ripple's plane waves, each its direction in degrees, its wavelength as a share of the ripple's, and its phase as a share of a period, uneven so their crossings don't visibly repeat.
const RIPPLE_WAVES: [(f64, f64, f64); 4] = [(23., 1., 0.), (97., 0.77, 0.33), (151., 1.29, 0.71), (214., 0.89, 0.18)];

/// The longest the ripple's wave directions sum to with each turned either way, which their crossings come arbitrarily close to, so dividing by it makes the amplitude the peak.
const RIPPLE_PEAK: f64 = 2.895_901_159_147_853;

/// The most generators a wave sums, which bounds the work for each pixel.
pub const MAX_WAVE_GENERATORS: u32 = 100;

impl DisplacementField {
	/// The field an operation moves the content by, and what shows where it moves content in from past the frame, if it's a procedural displacement.
	pub fn of(operation: &EffectOperation) -> Option<(Self, GradientSpread)> {
		Some(match *operation {
			EffectOperation::Ripple { amount, size, edge_mode } => (
				Self::Ripple {
					wavelength: size,
					amplitude: size * RIPPLE_AMPLITUDE_PER_SIZE * amount / 100.,
				},
				edge_mode,
			),
			EffectOperation::Wave {
				wave_type,
				total_generators,
				wavelength_min,
				wavelength_max,
				amplitude_min,
				amplitude_max,
				horizontal_scale,
				vertical_scale,
				edge_mode,
				seed,
			} => {
				let field = Self::Wave {
					wave_type,
					total_generators: total_generators.min(MAX_WAVE_GENERATORS),
					wavelength: [wavelength_min, wavelength_max],
					amplitude: [amplitude_min, amplitude_max],
					scale: DVec2::new(horizontal_scale, vertical_scale) / 100.,
					seed,
				};
				(field, edge_mode)
			}
			_ => return None,
		})
	}

	/// The farthest the field moves any point, in the effect space, however its frame is turned or skewed.
	/// It bounds the movement along the frame's two sides added together, since those sides needn't be square to that space's axes.
	pub fn reach(&self) -> f64 {
		match *self {
			Self::Ripple { amplitude, .. } => amplitude.abs() * std::f64::consts::SQRT_2,
			Self::Wave {
				total_generators,
				wavelength,
				amplitude,
				scale,
				seed,
				..
			} => {
				let amplitudes: f64 = (0..total_generators).map(|generator| wave_generator(seed, generator, wavelength, amplitude).1.abs() as f64).sum();
				amplitudes * (scale.x.abs() + scale.y.abs())
			}
		}
	}

	/// The ripple's plane waves, each its direction, how many periods it repeats over each unit of the effect space, and its phase as a share of a period at the frame's center.
	/// The phase takes in where the content's `origin` lies in the frame's local space in double precision, so the GPU keeps it however far that origin lies.
	pub fn ripple_waves(wavelength: f64, origin: DVec2) -> impl Iterator<Item = (DVec2, f64, f64)> {
		RIPPLE_WAVES.into_iter().map(move |(angle, share, phase)| {
			let direction = DVec2::from_angle(angle.to_radians());
			let frequency = 1. / (wavelength * share);
			(direction, frequency, (phase - direction.dot(origin) * frequency).rem_euclid(1.))
		})
	}

	/// A wave's generators, each its wavelength and amplitude, and the phases of its undulations across and down as shares of a period at the frame's center, taking in `origin` like [`Self::ripple_waves`].
	pub fn wave_generators(seed: u32, generators: u32, wavelength: [f64; 2], amplitude: [f64; 2], origin: DVec2) -> impl Iterator<Item = (f32, f32, [f64; 2])> {
		(0..generators).map(move |generator| {
			let (wavelength, amplitude, [phase_across, phase_down]) = wave_generator(seed, generator, wavelength, amplitude);
			let at_center = |phase: f32, from_origin: f64| match wavelength != 0. {
				true => (phase as f64 - from_origin / wavelength as f64).rem_euclid(1.),
				false => phase as f64,
			};
			(wavelength, amplitude, [at_center(phase_across, origin.y), at_center(phase_down, origin.x)])
		})
	}

	/// The amplitude each of the ripple's waves moves points by, so together they peak at the ripple's amplitude.
	pub fn ripple_wave_amplitude(amplitude: f64) -> f64 {
		amplitude / RIPPLE_PEAK
	}

	/// How far the field moves each point `local` (in the local space of a frame with the content's origin at `origin`), with what every point shares worked out once.
	/// O(waves or generators) for each point.
	pub fn displacer(&self, origin: DVec2) -> impl Fn(DVec2) -> DVec2 + Sync {
		let field = *self;
		let waves: Vec<(DVec2, f64, f64)> = match field {
			Self::Ripple { wavelength, .. } => Self::ripple_waves(wavelength, origin).collect(),
			Self::Wave { .. } => Vec::new(),
		};
		let generators: Vec<(f32, f32, [f64; 2])> = match field {
			Self::Ripple { .. } => Vec::new(),
			Self::Wave {
				total_generators,
				wavelength,
				amplitude,
				seed,
				..
			} => Self::wave_generators(seed, total_generators, wavelength, amplitude, origin).collect(),
		};

		move |local| match field {
			Self::Ripple { amplitude, .. } => {
				let moved: DVec2 = waves
					.iter()
					.map(|&(direction, frequency, phase)| {
						let cycles = direction.dot(local) * frequency + phase;
						direction * (std::f64::consts::TAU * (cycles - cycles.floor())).cos()
					})
					.sum();
				moved * Self::ripple_wave_amplitude(amplitude)
			}
			Self::Wave { wave_type, scale, .. } => {
				let moved: DVec2 = generators
					.iter()
					.filter(|&&(wavelength, ..)| wavelength != 0.)
					.map(|&(wavelength, amplitude, [phase_across, phase_down])| {
						let across = wave_shape(wave_type, local.y / wavelength as f64 + phase_across);
						let down = wave_shape(wave_type, local.x / wavelength as f64 + phase_down);
						DVec2::new(across, down) * amplitude as f64
					})
					.sum();
				moved * scale
			}
		}
	}
}

/// A wave generator's wavelength and amplitude, and the phases of its undulations across and down as shares of a period, drawn from the `seed` between the ranges' ends.
/// In 32-bit math, which a GPU can match.
pub fn wave_generator(seed: u32, generator: u32, wavelength: [f64; 2], amplitude: [f64; 2]) -> (f32, f32, [f32; 2]) {
	let [first, second, third] = pcg3d([seed, generator, 0]).map(hash_fraction);
	let fourth = hash_fraction(pcg3d([seed, generator, 1])[0]);

	let between = |[start, end]: [f64; 2], fraction: f32| start as f32 + (end as f32 - start as f32) * fraction;
	(between(wavelength, first), between(amplitude, second), [third, fourth])
}

/// A wave's undulation at `cycles` into it, from -1 to 1, rising from 0 at its start like a sine.
pub fn wave_shape(wave_type: WaveType, cycles: f64) -> f64 {
	let phase = cycles - cycles.floor();
	match wave_type {
		WaveType::Sine => (std::f64::consts::TAU * phase).sin(),
		WaveType::Triangle => 1. - 4. * ((phase + 0.25).fract() - 0.5).abs(),
		WaveType::Square if phase < 0.5 => 1.,
		WaveType::Square => -1.,
	}
}

/// For PSD interop, the wavelength and amplitude in the effect space of a wave matching PSD's `wavelength` and `amplitude` settings for `wave_type`.
/// PSD's sine repeats over twice its wavelength, its triangle reaches half its amplitude, and its amplitudes are in 128ths of 100 pixels.
pub fn wave_lengths_from_psd(wave_type: WaveType, wavelength: f64, amplitude: f64) -> (f64, f64) {
	let amplitude = amplitude * 100. / 128.;
	match wave_type {
		WaveType::Sine => (wavelength * 2., amplitude),
		WaveType::Triangle => (wavelength, amplitude / 2.),
		WaveType::Square => (wavelength, amplitude),
	}
}

/// Whether a displacement with these `edge_mode` keeps the result within the content's frame, reading only from within it.
pub fn confines_to_frame(edge_mode: GradientSpread) -> bool {
	edge_mode != GradientSpread::Clear
}

/// Where a displacement with these `edge_mode` reads from `source` (in the local space of a frame `size` across): within the frame for those confining it, and no nearer its sides than its edge pixels' centers (`inset` in from them) when padding or reflecting.
pub fn source_within_frame(edge_mode: GradientSpread, source: DVec2, size: DVec2, inset: DVec2) -> DVec2 {
	let half = size / 2.;
	let inset = inset.min(half);
	match edge_mode {
		GradientSpread::Clear => source,
		GradientSpread::Repeat => (source + half).rem_euclid(size) - half,
		GradientSpread::Pad => source.clamp(-half + inset, half - inset),
		// Folded back and forth across the frame, which repeats over twice its size
		GradientSpread::Reflect => {
			let folded = half - ((source + half).rem_euclid(2. * size) - size).abs();
			folded.clamp(-half + inset, half - inset)
		}
	}
}

/// The most pixels a pixelation tests one by one for one of its cells or dots, past which it sums each row's run of them at once, so a vast cell at a deep zoom stays affordable.
pub const MAX_AVERAGED_PIXELS: f64 = 65_536.;

/// How many pixels from the image's origin a pixelation's averaging scans at most along each axis, past which single-precision pixel centers aren't exact, so a vast cell or dot ends its scan there.
pub const MAX_AVERAGED_PIXEL_COORDINATE: f64 = 16_777_216.;

/// How many rows past the image's top and bottom a pixelation counts for a cell or dot one by one, past which each it counts stands for those beside it, since they hold only transparency.
pub const MAX_COUNTED_ROWS: f64 = 4096.;

/// For PSD interop, the area of a disc of `radius` clipped to the square cell `side` across that it's centered in.
pub fn disc_in_cell_area(radius: f64, side: f64) -> f64 {
	let half = side / 2.;
	if radius <= half {
		return std::f64::consts::PI * radius * radius;
	}
	if radius >= half * std::f64::consts::SQRT_2 {
		return side * side;
	}

	// The disc less the four segments past the cell's sides
	let segment = radius * radius * (half / radius).acos() - half * (radius * radius - half * half).sqrt();
	std::f64::consts::PI * radius * radius - 4. * segment
}

/// How many times the interval holding a halftone dot's radius halves, which places it to within a millionth of its cell.
pub const HALFTONE_RADIUS_ITERATIONS: u32 = 20;

/// For PSD interop, the radius of a halftone dot covering the `ink` share (from 0 to 1) of the square cell `side` across that clips it.
pub fn halftone_dot_radius(ink: f64, side: f64) -> f64 {
	let largest = side / 2. * std::f64::consts::SQRT_2;
	if ink <= 0. {
		return 0.;
	}
	if ink >= 1. {
		return largest;
	}

	// The clipped area grows with the radius, so halving the interval homes in on it. O(iterations).
	let target = ink * side * side;
	let (mut low, mut high) = (0., largest);
	for _ in 0..HALFTONE_RADIUS_ITERATIONS {
		let middle = (low + high) / 2.;
		if disc_in_cell_area(middle, side) < target {
			low = middle;
		} else {
			high = middle;
		}
	}
	(low + high) / 2.
}

/// How far halftone dot centers nudge before they snap, keeping PSD's rule that ties round up and zero counts as positive.
/// Integer radii put lattice points on exact ties, which rounding in 32 or 64 bits would otherwise decide differently.
pub const HALFTONE_SNAP_NUDGE: f64 = 1. / 1024.;

/// How far, in cells (up to [`MAX_TIE_NUDGE_PIXELS`]), a point nudges toward the frame's far corner before finding its Pixelate cell, so a cell boundary on a pixel center falls the same way however rounding goes.
pub const PIXELATE_TIE_NUDGE: f64 = 1. / 1024.;

/// How far, in a halftone dot's box widths (up to [`MAX_TIE_NUDGE_PIXELS`]), a point nudges toward the frame's far corner before finding whether the box holds it, so a box side on a pixel center falls the same way however rounding goes.
pub const HALFTONE_BOX_NUDGE: f64 = 1. / 1024.;

/// The farthest, in pixels along each of the frame's sides, that a point nudges to settle a tie, so a large cell or box's nudge doesn't carry a pixel center onto its side.
pub const MAX_TIE_NUDGE_PIXELS: f64 = 1. / 16.;

/// How far a point nudges toward the frame's far corner along each of its sides, in its local space, before finding which Pixelate cell or halftone dot box `extent` across holds it.
/// It's the `share` of the extent, up to [`MAX_TIE_NUDGE_PIXELS`] in the pixels of the `frame`.
pub fn tie_nudge(extent: f64, share: f64, frame: &EffectFrame) -> DVec2 {
	DVec2::splat(extent * share).min(2. * MAX_TIE_NUDGE_PIXELS * frame.half_pixel())
}

/// The least spacing of halftone dots on screen, in pixels, below which the dots print the tone they'd average to, since too few pixels lie in each dot to ink it.
pub const MIN_HALFTONE_PITCH: f64 = 2.;

/// How many subsamples across and down a color halftone takes in each pixel to find how much of it the dots cover.
pub const HALFTONE_SUBSAMPLES: u32 = 4;

/// The farthest a halftone dot snaps from its lattice point, in the effect space, which is under one and a half units along each axis where its coordinate from the content's origin is negative.
const HALFTONE_SNAP_REACH: f64 = 1.5 * std::f64::consts::SQRT_2;

/// The most cells of a halftone's table past the nearest that a pixel looks through for dots, past which they print their tone.
/// Only frames with sides under about 10° apart need more.
pub const MAX_HALFTONE_NEIGHBORHOOD: i64 = 4;

/// The least spacing of halftone dots in the effect space, below which they print their tone, since each whole unit they snap to would gather millions to count.
pub const MIN_HALFTONE_SPACING: f64 = 1. / 1024.;

/// For PSD interop, a color halftone's screen for one channel: a square lattice of dots, one for each cell a radius times √2 across, turned by the channel's angle about its `offset`.
/// Its points are measured from the content's origin along the frame's sides, as local coordinates less the frame's `origin`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalftoneScreen {
	/// How far apart the dots are, in the effect space.
	pub side: f64,
	/// The cosine and sine of the lattice's turn.
	pub turn: DVec2,
	/// The point the lattice turns about, from the content's origin.
	pub offset: DVec2,
	/// How far the lattice's points lie past the `offset` along both of its axes, as a share of `side`.
	pub phase: f64,
	/// The lattice cell near the content that dots snap by stepping from (see [`Self::snap_fractions`]), so the steps to those near it stay few however far the `offset` lies.
	pub reference: [i64; 2],
}

impl HalftoneScreen {
	/// The screen of dots up to `radius` across for a channel at `angle` (in degrees clockwise, with the local space's y axis pointing down), turned about `offset`, with its points the `phase` share of their spacing past it along both of its axes.
	/// Its dots snap by stepping from the lattice cell nearest the point `near` (from the content's origin), which should lie near the content.
	pub fn new(radius: f64, angle: f64, offset: DVec2, phase: f64, near: DVec2) -> Self {
		let mut screen = Self {
			side: radius * std::f64::consts::SQRT_2,
			turn: DVec2::from_angle(angle.to_radians()),
			offset,
			phase,
			reference: [0; 2],
		};
		screen.reference = screen.cell_at(near);
		screen
	}

	/// The screens of the red, green, and blue channels, if the operation is a color halftone, stepping from the lattice cells nearest the center of the content's `frame`.
	pub fn of(operation: &EffectOperation, frame: &EffectFrame) -> Option<[Self; 3]> {
		let EffectOperation::ColorHalftone {
			radius,
			red_angle,
			green_angle,
			blue_angle,
			offset,
			phase,
		} = *operation
		else {
			return None;
		};
		Some([red_angle, green_angle, blue_angle].map(|angle| Self::new(radius, angle, offset, phase / 100., -frame.origin)))
	}

	/// Whether the dots print in the pixels of the `frame`, rather than the tone they'd average to.
	/// They print where they lie far enough apart on screen to ink, and few enough cells around each pixel hold those reaching it.
	pub fn prints_dots(&self, frame: &EffectFrame) -> bool {
		// The closest any two lattice points can lie on screen, at any turn of the lattice and skew of the frame
		let (least_stretch, _) = stretches(frame.local_to_pixels().matrix2);
		let pitch = self.side * least_stretch;
		pitch >= MIN_HALFTONE_PITCH && self.side >= MIN_HALFTONE_SPACING && self.neighborhood(frame) <= MAX_HALFTONE_NEIGHBORHOOD
	}

	/// How many lattice cells past the one nearest a pixel's center along the lattice's axes, then how many whole units past the nearest along the frame's sides, can hold a dot reaching the pixel, given the pixels of the `frame`.
	/// A dot snaps away from its lattice point to a whole unit, then reaches as far as its largest radius, and the pixel's subsamples reach as far as a pixel around its center.
	fn neighborhoods(&self, frame: &EffectFrame) -> [i64; 2] {
		let pixels_to_local = frame.pixels_to_local().matrix2;
		let pixel_reach = (pixels_to_local.x_axis.length() + pixels_to_local.y_axis.length()) / 2.;

		// The cell or unit `n` past the nearest along an axis lies at least `n - 0.5` of them from the pixel's center
		let cells = (HALFTONE_SNAP_REACH + pixel_reach) / self.side + std::f64::consts::FRAC_1_SQRT_2 - 0.5;
		let units = self.side * std::f64::consts::FRAC_1_SQRT_2 + pixel_reach - 0.5;
		[cells, units].map(|needed| needed.ceil().max(1.) as i64)
	}

	/// Whether the table of dots holds a cell for each whole unit from the content's origin, standing for all the dots snapping to it, where fewer units than lattice cells around a pixel hold every dot reaching it.
	/// Dots under about a unit apart snap together from lattice points up to a unit and a half away.
	pub fn snaps_together(&self, frame: &EffectFrame) -> bool {
		let [cells, units] = self.neighborhoods(frame);
		units < cells
	}

	/// How many cells of the table past the one nearest a pixel's center (see [`Self::table_cell_at`]) can hold a dot reaching the pixel, along each of its axes.
	pub fn neighborhood(&self, frame: &EffectFrame) -> i64 {
		let [cells, units] = self.neighborhoods(frame);
		cells.min(units)
	}

	/// The cell of the table of dots nearest a `point` (from the content's origin): its whole unit where the dots snap together (see [`Self::snaps_together`]), or else its lattice cell.
	pub fn table_cell_at(&self, point: DVec2, snaps_together: bool) -> [i64; 2] {
		match snaps_together {
			true => (point + 0.5).floor().to_array().map(|unit| unit as i64),
			false => self.cell_at(point),
		}
	}

	/// Where the lattice point of `cell` lies from the content's origin, before its dot snaps to a whole unit.
	pub fn lattice_point(&self, [i, j]: [i64; 2]) -> DVec2 {
		let along = self.side * (DVec2::new(i as f64, j as f64) + self.phase);
		self.offset + DVec2::new(along.x * self.turn.x - along.y * self.turn.y, along.x * self.turn.y + along.y * self.turn.x)
	}

	/// The coordinates along the lattice's axes, in cells, of a `point` from the content's origin.
	fn lattice_coordinates(&self, point: DVec2) -> DVec2 {
		let from_offset = point - self.offset;
		let along = DVec2::new(from_offset.x * self.turn.x + from_offset.y * self.turn.y, -from_offset.x * self.turn.y + from_offset.y * self.turn.x);
		along / self.side - self.phase
	}

	/// The lattice cell of the dot nearest along the lattice's axes to a `point` from the content's origin.
	pub fn cell_at(&self, point: DVec2) -> [i64; 2] {
		self.lattice_coordinates(point).round().to_array().map(|cell| cell as i64)
	}

	/// How many lattice cells have dots snapping to the whole `unit` from the content's origin. O(1 / side²).
	pub fn dots_snapping_to(&self, unit: [i64; 2]) -> u32 {
		// The points snapping to a unit lie within half a unit of it, or where it's negative, from a half to one and a half units nearer the origin
		let low = DVec2::from_array(unit.map(|unit| unit as f64 + if unit < 0 { 0.5 } else { -0.5 }));
		let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| self.lattice_coordinates(low + corner - HALFTONE_SNAP_NUDGE));
		let first = corners.into_iter().reduce(DVec2::min).unwrap_or_default().floor() - 1.;
		let last = corners.into_iter().reduce(DVec2::max).unwrap_or_default().ceil() + 1.;

		let unit = DVec2::new(unit[0] as f64, unit[1] as f64);
		let cells = (first.y as i64..=last.y as i64).flat_map(|row| (first.x as i64..=last.x as i64).map(move |column| [column, row]));
		cells.filter(|&cell| self.dot_center(cell) == unit).count() as u32
	}

	/// The center of the dot of lattice `cell`, from the content's origin, on the whole unit that for PSD interop is the nearest one (a unit farther out where that's negative).
	pub fn dot_center(&self, cell: [i64; 2]) -> DVec2 {
		let nudged = self.lattice_point(cell) + HALFTONE_SNAP_NUDGE;
		let fractions = self.snap_fractions_at(cell);

		DVec2::from_array([0, 1].map(|axis| {
			let whole = (nudged[axis] - fractions[axis] as f64 / SNAP_FRACTIONS_PER_UNIT).round();
			let past_half = if fractions[axis] >= 1 << 31 { 1. } else { 0. };
			if whole < 0. { whole + past_half - 1. } else { whole + past_half }
		}))
	}

	/// The fraction of a unit past a whole one from the content's origin that the lattice point of the `reference` cell lies at along each axis, then that each step along the lattice's first axis adds, in 32-bit fixed point.
	/// Dots snap by these, since only integer math stays exact in a shader's 32 bits far from the origin.
	pub fn snap_fractions(&self) -> [[u32; 2]; 2] {
		let fraction = |value: f64| ((value - value.floor()) * SNAP_FRACTIONS_PER_UNIT) as u64 as u32;
		let first = self.lattice_point(self.reference) + HALFTONE_SNAP_NUDGE;
		let step = self.side * self.turn;
		[[fraction(first.x), fraction(first.y)], [fraction(step.x), fraction(step.y)]]
	}

	/// The fraction of a unit, as [`Self::snap_fractions`] gives it, that the lattice point of `cell` lies past a whole one, stepped from the `reference` cell's in integers that wrap around at each unit.
	pub fn snap_fractions_at(&self, cell: [i64; 2]) -> [u32; 2] {
		let [first, step] = self.snap_fractions();
		let [i, j] = [0, 1].map(|axis| cell[axis].wrapping_sub(self.reference[axis]) as u32);
		[
			first[0].wrapping_add(i.wrapping_mul(step[0])).wrapping_sub(j.wrapping_mul(step[1])),
			first[1].wrapping_add(i.wrapping_mul(step[1])).wrapping_add(j.wrapping_mul(step[0])),
		]
	}
}

/// How many steps of the fixed point that halftone dots snap by make up a unit of the effect space, so 32 bits of them wrap around at each whole unit.
const SNAP_FRACTIONS_PER_UNIT: f64 = 4_294_967_296.;

/// For PSD interop, the angle in degrees that a color halftone screen's whole-degree `angle` turns by, a little more than it since PSD converts it to radians by a fixed-point factor.
pub fn halftone_angle_from_psd(angle: i32) -> f64 {
	(angle as f64 * 1144. / 65_536.).to_degrees()
}

/// For PSD interop, the `offset` and `phase` (in percent) of a color halftone with dots up to `radius` across that places its screens as PSD does on content `size` across with its origin at the corner of its bounds.
/// PSD turns each screen about the bounds' center, with the screen's first dot half their diagonal from there along both of its axes.
pub fn halftone_placement_from_psd(size: DVec2, radius: f64) -> (DVec2, f64) {
	let spacing = radius * std::f64::consts::SQRT_2;
	(size / 2., 100. * (-(size.length() / 2.) / spacing).rem_euclid(1.))
}

/// How many samples per side of a region its boundary is traced with to find what an effect reading from beyond its reach reads.
const TRACED_SAMPLES_PER_SIDE: usize = 64;

/// The bounding box, in pixels, of the points that `sources` gives for each of many points along the boundary of `region` (in pixels), padded to cover what the samples between them miss.
fn traced_bounds(region: [DVec2; 2], sources: impl Fn(DVec2, &mut dyn FnMut(DVec2))) -> [DVec2; 2] {
	let [min, max] = region;
	let corners = [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)];

	let mut bounds = [DVec2::INFINITY, DVec2::NEG_INFINITY];
	let mut include = |point: DVec2| {
		if point.is_finite() {
			bounds = [bounds[0].min(point), bounds[1].max(point)];
		}
	};
	for side in 0..4 {
		let (start, end) = (corners[side], corners[(side + 1) % 4]);
		for step in 0..TRACED_SAMPLES_PER_SIDE {
			sources(start.lerp(end, step as f64 / TRACED_SAMPLES_PER_SIDE as f64), &mut include);
		}
	}
	if !(bounds[0].x <= bounds[1].x && bounds[0].y <= bounds[1].y) {
		return region;
	}

	// Between neighboring samples, the traced curve strays little from the straight line through them
	let margin = 2. + 0.02 * (bounds[1] - bounds[0]).max_element();
	[bounds[0] - margin, bounds[1] + margin]
}

fn union([a_min, a_max]: [DVec2; 2], [b_min, b_max]: [DVec2; 2]) -> [DVec2; 2] {
	[a_min.min(b_min), a_max.max(b_max)]
}

/// Where two boxes overlap, which is empty (its minimum past its maximum) where they don't.
fn intersection([a_min, a_max]: [DVec2; 2], [b_min, b_max]: [DVec2; 2]) -> [DVec2; 2] {
	[a_min.max(b_min), a_max.min(b_max)]
}

/// The bounding box of a box carried through `transform`, like one in pixels carried into a frame's local space.
fn local_bounds([min, max]: [DVec2; 2], transform: DAffine2) -> [DVec2; 2] {
	let corners = [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)].map(|corner| transform.transform_point2(corner));
	[corners.into_iter().reduce(DVec2::min).unwrap_or_default(), corners.into_iter().reduce(DVec2::max).unwrap_or_default()]
}

impl EffectOperation {
	/// Whether this operation reads from anywhere in the content's frame, rather than only within its reach around each point.
	pub fn reads_across_frame(&self) -> bool {
		match self {
			Self::Ripple { edge_mode, .. } | Self::Wave { edge_mode, .. } | Self::Displace { edge_mode, .. } => confines_to_frame(*edge_mode),
			Self::Pixelate { .. } | Self::ColorHalftone { .. } => true,
			_ => false,
		}
	}

	/// How far a pixelation reads around each point along each axis of the pixels its `frame` lies in: across a Pixelate cell, or the square of each halftone dot reaching the point.
	/// Cells and squares lie along the frame's sides, which a skew leaves at any angle to each other, so each side's own extent along the axes adds up.
	fn pixelation_reach(&self, frame: &EffectFrame) -> Option<DVec2> {
		let local_to_pixels = frame.local_to_pixels().matrix2;
		let rows = [local_to_pixels.row(0), local_to_pixels.row(1)];

		// How far along each axis a unit square and a unit disc in the local space reach from their center
		let square = DVec2::from_array(rows.map(|row| row.abs().element_sum()));
		let disc = DVec2::from_array(rows.map(|row| row.length()));
		// A pixel the frame's side passes near reads around its center mirrored or clamped across that side, within its extent
		let pixel = DVec2::from_array(rows.map(|row| row.abs().dot(frame.pixel_extent())));

		let read = match *self {
			Self::Pixelate { cell_size, .. } => cell_size.max(0.) * square,
			// A dot reaching a pixel lies within its largest radius and the pixel's reach of the pixel's center, and its ink comes from its square
			Self::ColorHalftone { radius, .. } => {
				let pixels_to_local = frame.pixels_to_local().matrix2;
				let pixel_reach = (pixels_to_local.x_axis.length() + pixels_to_local.y_axis.length()) / 2.;
				(radius.max(0.) + pixel_reach) * disc + radius.max(0.) * square
			}
			_ => return None,
		};
		Some(read + pixel + 1.)
	}

	/// Whether this operation can paint anywhere in the content's frame, like a displacement moving content into corners of the frame that a turned item's own bounds leave out.
	pub fn paints_across_frame(&self) -> bool {
		matches!(self, Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } | Self::Pixelate { .. })
	}

	/// The part of its input, in pixels, that this frame-relative operation reads to produce `output` (in pixels), given the content's `frame`.
	fn source_across_frame(&self, output: [DVec2; 2], frame: &EffectFrame, pixels_per_length: f64) -> [DVec2; 2] {
		let read = match self {
			// A displacement kept within the frame reads near the output, or, wrapping, also across the frame from where the output nears its sides.
			// Outside the frame, a source moved into it is pushed back out past the nearest side, at most twice the displacement from the output.
			Self::Ripple { edge_mode, .. } | Self::Wave { edge_mode, .. } | Self::Displace { edge_mode, .. } => {
				let reach = 2. * self.displacement_reach() * pixels_per_length + 1.;
				let near = [output[0] - reach, output[1] + reach];
				let [min, max] = local_bounds(near, frame.pixels_to_local());
				let half = frame.size / 2.;
				match edge_mode {
					GradientSpread::Repeat if min.cmplt(-half).any() || max.cmpgt(half).any() => union(near, frame.pixel_bounds()),
					_ => near,
				}
			}
			// A pixelation reads the cells or dots around the output
			_ if let Some(read) = self.pixelation_reach(frame) => [output[0] - read, output[1] + read],
			_ => frame.pixel_bounds(),
		};

		// An output that misses the frame reads nothing more within it
		match read[0].cmple(read[1]).all() {
			true => union(output, read),
			false => output,
		}
	}

	/// The farthest a displacement moves any point if nothing keeps it within its frame, in the effect space, however the frame is turned or skewed.
	/// A map moves the content the farthest at black, and the frame's two sides add up however they turn.
	pub(crate) fn displacement_reach(&self) -> f64 {
		match self {
			Self::Ripple { .. } | Self::Wave { .. } => DisplacementField::of(self).map_or(0., |(field, _)| field.reach()),
			Self::Displace { .. } => self.displacement_maps().into_iter().flatten().map(|(_, movement)| movement.x.abs() + movement.y.abs()).sum(),
			_ => 0.,
		}
	}

	/// The maps a displacement reads, in the order of its drawn paints, each with how far it moves the content where its amount is 1 (see [`displacement_amount`]), in the frame's local space.
	/// That's along the angle in Angle mode, and right or down in X and Y mode.
	pub fn displacement_maps(&self) -> [Option<(&Graphic, DVec2)>; 2] {
		match self {
			Self::Displace {
				mode: DisplaceMode::Angle,
				displacement,
				angle,
				distance,
				..
			} => {
				// Counterclockwise from the right in the y-down space, as a shadow's light comes from
				let angle = angle.to_radians();
				[Some((displacement, DVec2::new(angle.cos(), -angle.sin()) * *distance)), None]
			}
			Self::Displace {
				mode: DisplaceMode::XAndY,
				x_displacement,
				y_displacement,
				offset,
				..
			} => [Some((x_displacement, DVec2::new(offset.x, 0.))), Some((y_displacement, DVec2::new(0., offset.y)))],
			_ => [None, None],
		}
	}

	/// How far past the content this operation can paint, in its effect space, given the `corners` of the content's bounds there and how far the effects before it have `painted` past them.
	/// Most reach a fixed distance, but a radial blur reaches farther from content lying farther from its center, and a warp as far as its ellipse or square lies past the content.
	fn reach_around(&self, corners: [DVec2; 4], painted: f64) -> f64 {
		match self {
			Self::RadialBlur { method, amount, transform, .. } => RadialBlur::new(*method, *amount, *transform).reach_around(corners, painted),
			_ if let Some((warp, transform)) = FrameWarp::of(self) => warp.reach_around(transform, corners, painted),
			_ if let Some((warp, transform)) = warp_of(self) => warp_reach_around(&warp, transform, corners),
			_ => self.reach_past(painted),
		}
	}

	/// Whether this is a warp acting within the frame its own transform places (see [`warp_frame`]), like a twirl or a Warp.
	pub fn is_warp(&self) -> bool {
		FrameWarp::of(self).is_some() || warp_of(self).is_some()
	}

	/// Whether this operation takes the content's frame, which displacements and lattices measure from and a median reads within, unless it changes nothing.
	pub fn takes_frame(&self) -> bool {
		match self {
			Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } | Self::Pixelate { .. } | Self::ColorHalftone { .. } | Self::Median { .. } => !self.changes_nothing(),
			Self::Twirl { .. }
			| Self::Pinch { .. }
			| Self::Spherize { .. }
			| Self::PolarCoordinates { .. }
			| Self::Warp { .. }
			| Self::MotionBlur { .. }
			| Self::RadialBlur { .. }
			| Self::DropShadow { .. }
			| Self::InnerShadow { .. }
			| Self::OuterGlow { .. }
			| Self::InnerGlow { .. }
			| Self::Satin { .. }
			| Self::Outline { .. }
			| Self::BevelAndEmboss { .. }
			| Self::PaintOverlay { .. }
			| Self::Blur { .. }
			| Self::Mask { .. }
			| Self::Feather { .. }
			| Self::ConvolutionKernel { .. }
			| Self::Emboss { .. }
			| Self::FindEdges
			| Self::MinimumMaximum { .. }
			| Self::Sharpen { .. }
			| Self::HighPass { .. }
			| Self::Speckle { .. }
			| Self::Dissolve { .. }
			| Self::BackgroundBlur { .. }
			| Self::BlendIf(_)
			| Self::Adjustment(_) => false,
		}
	}
}

/// A bound on how far a unit length in one space stretches in another, given the linear map between them.
fn stretch_bound(linear_map: DMat2) -> f64 {
	let spans = spans_along_axes(linear_map);
	(spans.x * spans.x + spans.y * spans.y).sqrt()
}

/// The least and the most a linear map stretches a unit length in any direction (its singular values).
fn stretches(linear_map: DMat2) -> (f64, f64) {
	let sum_of_squares = linear_map.x_axis.length_squared() + linear_map.y_axis.length_squared();
	let determinant = linear_map.determinant();
	let spread = (sum_of_squares * sum_of_squares - 4. * determinant * determinant).max(0.).sqrt();
	let most = ((sum_of_squares + spread) / 2.).sqrt();

	// The least is the area scale over the most, since subtracting nearly equal values could round it to zero
	let least = if most > 0. { determinant.abs() / most } else { 0. };
	(least, most)
}

/// How far a `point` lies outside the parallelogram with these `corners` in order around it, or 0 within it.
fn distance_outside(point: DVec2, corners: [DVec2; 4]) -> f64 {
	signed_distance_outside(point, corners).max(0.)
}

/// How far a `point` lies outside the parallelogram with these `corners` in order around it, or less than 0 by how far it lies within it.
fn signed_distance_outside(point: DVec2, corners: [DVec2; 4]) -> f64 {
	let to_edge = |index: usize| {
		let (start, end) = (corners[index], corners[(index + 1) % 4]);
		let along = (end - start).length_squared();
		let share = if along > 0. { ((point - start).dot(end - start) / along).clamp(0., 1.) } else { 0. };
		point.distance(start + (end - start) * share)
	};
	let distance = (0..4).map(to_edge).fold(f64::INFINITY, f64::min);

	// Within a parallelogram that doesn't collapse, the point lies on the same side of each edge
	let sides: [f64; 4] = std::array::from_fn(|index| (corners[(index + 1) % 4] - corners[index]).perp_dot(point - corners[index]));
	let within = sides.iter().all(|&side| side > 0.) || sides.iter().all(|&side| side < 0.);
	if within { -distance } else { distance }
}

/// The corners of the content's `bounds` and its `overhang` past them, in a space that `space` maps an effect space into, carried into that effect space.
/// The overhang there is as far as it can stretch, so content isn't cut short.
fn measured_in_effect_space(space: DAffine2, [min, max]: [DVec2; 2], overhang: f64) -> ([DVec2; 4], f64) {
	let to_effect = match space.matrix2.determinant().is_normal() {
		true => space.inverse(),
		false => DAffine2::from_translation(-space.translation),
	};
	let corners = [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)].map(|corner| to_effect.transform_point2(corner));
	(corners, overhang * stretch_bound(to_effect.matrix2))
}

impl Effects {
	/// How far past the content the effects of one run can paint, in their effect space, which `space` maps into the space the content's `bounds` are measured in,
	/// given how far the content already paints past them there (its `overhang`).
	pub fn run_reach_around(&self, space: DAffine2, bounds: [DVec2; 2], overhang: f64) -> f64 {
		let (corners, overhang) = measured_in_effect_space(space, bounds, overhang);
		(self.operations())
			.filter(|operation| !operation.changes_nothing())
			.fold(0., |painted, operation| painted + operation.reach_around(corners, overhang + painted))
	}

	/// How far past the content the effects together can paint along each axis of the space `content_transform` places the content in, given the content's `bounds` there,
	/// past which a radial blur reaches farther the farther they lie from its center. The content's `overhang` is how far it already paints past them, as nested effects do.
	pub fn reach_around(&self, content_transform: DAffine2, bounds: [DVec2; 2], overhang: f64) -> DVec2 {
		self.reach_around_by(content_transform, bounds, overhang, |_| true)
	}

	/// Like [`Effects::reach_around`], counting only how far those reading the pixels around each one of the image they work on read it (see [`EffectOperation::reads_pixels_around`]),
	/// along the axis they read furthest along.
	pub fn read_reach_around(&self, content_transform: DAffine2, bounds: [DVec2; 2], overhang: f64) -> f64 {
		let painted = self.reach_around_by(content_transform, bounds, overhang, EffectOperation::reads_pixels_around);
		(painted + self.read_beyond_painted(content_transform)).max_element()
	}

	/// How much farther than they paint the effects reading around each pixel read, like a kernel, along each axis of the space `content_transform` places the content in.
	/// A render holds this much past the pixels it needs right, even those in view.
	pub fn read_beyond_painted(&self, content_transform: DAffine2) -> DVec2 {
		self.reach_along_axes_by(content_transform, |operation| operation.required_reach() - operation.painted_reach())
	}

	/// Like [`Effects::reach_around`], counting only the effects that `counts` accepts, though every effect paints what those after it measure from.
	/// Each run measures the content's bounds and what's painted before it in its effect space.
	pub fn reach_around_by(&self, content_transform: DAffine2, bounds: [DVec2; 2], overhang: f64, counts: impl Fn(&EffectOperation) -> bool) -> DVec2 {
		let (mut painted, mut counted) = (DVec2::ZERO, DVec2::ZERO);

		for (stamped_transform, rows) in self.runs() {
			let space = effect_space(content_transform, stamped_transform);
			let (corners, before) = measured_in_effect_space(space, bounds, overhang + painted.max_element());
			let (mut painted_in_run, mut counted_in_run) = (before, 0.);
			for operation in self.operations_in(rows).filter(|operation| !operation.changes_nothing()) {
				let reach = operation.reach_around(corners, painted_in_run);
				painted_in_run += reach;
				if counts(&operation) {
					counted_in_run += reach;
				}
			}

			let spans = spans_along_axes(space.matrix2);
			painted += (painted_in_run - before) * spans;
			counted += counted_in_run * spans;
		}

		counted
	}

	/// Whether any of the effects takes the content's frame, which is costly to find for a stroked shape or a group.
	pub fn any_takes_frame(&self) -> bool {
		self.operations().any(|operation| operation.takes_frame())
	}

	/// Whether how far the effects reach depends on the content's bounds, as a radial blur's does on how far they lie from its center and a warp's on how far its ellipse or square lies past them.
	pub fn reach_depends_on_size(&self) -> bool {
		self.operations().any(|operation| {
			let measures_from_bounds = matches!(operation, EffectOperation::RadialBlur { .. }) || operation.is_warp();
			measures_from_bounds && !operation.changes_nothing()
		})
	}

	/// Whether any of the effects can paint anywhere in the content's frame, past the content's own bounds.
	pub fn paint_across_frame(&self) -> bool {
		self.operations().any(|operation| !operation.changes_nothing() && operation.paints_across_frame())
	}

	/// The region, in pixels, that the content has to be rendered over so the effects can produce the `visible` part of their result (in pixels), if any of them reads from beyond its reach,
	/// as a radial blur reads along its arcs and lines, a warp within its own frame, and a displacement across the content's `frame`. `effect_to_pixels` maps the effect space into the pixels.
	/// The stages before each effect may need different regions, all of which the result covers, since the effects' passes share one image.
	pub fn source_region(&self, visible: [DVec2; 2], frame: Option<&EffectFrame>, effect_to_pixels: DAffine2) -> Option<[DVec2; 2]> {
		let operations: Vec<EffectOperation> = self.operations().filter(|operation| !operation.changes_nothing()).collect();
		let reads_beyond_reach = |operation: &EffectOperation| matches!(operation, EffectOperation::RadialBlur { .. }) || operation.is_warp() || (frame.is_some() && operation.reads_across_frame());
		if !operations.iter().any(reads_beyond_reach) {
			return None;
		}

		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt();
		let spans = spans_along_axes(effect_to_pixels.matrix2);

		// Folded backward from the visible result, each effect needing what it reads to produce the region the next one needs
		let mut region = visible;
		let mut covered = visible;
		for operation in operations.iter().rev() {
			region = match (operation, frame) {
				(EffectOperation::RadialBlur { method, amount, transform, .. }, _) => RadialBlur::new(*method, *amount, *transform).source(region, effect_to_pixels, pixels_per_length),
				_ if let Some((warp, transform)) = FrameWarp::of(operation) => match warp_frame(transform, effect_to_pixels) {
					Some(square) => warp.source_region(region, &square),
					None => region,
				},
				_ if let Some((warp, transform)) = warp_of(operation) => match warp_frame(transform, effect_to_pixels) {
					Some(square) => warp_source_region(&warp.mesh(square.size), &square, region),
					None => region,
				},
				(_, Some(frame)) if operation.reads_across_frame() => operation.source_across_frame(region, frame, pixels_per_length),
				_ => {
					let reach = operation.reach() * spans;
					[region[0] - reach, region[1] + reach]
				}
			};
			covered = union(covered, region);
		}

		Some(covered)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::effects::EffectOperation;

	fn frame() -> EffectFrame {
		EffectFrame::new(frame_of_bounds([DVec2::new(100., 100.), DVec2::new(300., 200.)], DAffine2::IDENTITY), DAffine2::IDENTITY).unwrap()
	}

	#[test]
	fn frames_map_their_local_space_from_the_middle() {
		let frame = frame();
		assert!((frame.local_to_pixels().transform_point2(DVec2::ZERO) - DVec2::new(200., 150.)).length() < 1e-9);
		assert!((frame.local_to_pixels().transform_point2(DVec2::new(100., -50.)) - DVec2::new(300., 100.)).length() < 1e-9);
		assert!(frame.contains(DVec2::new(99., 49.)));
		assert!(!frame.contains(DVec2::new(101., 0.)));
		assert!(EffectFrame::new(frame_of_bounds([DVec2::ZERO, DVec2::new(0., 5.)], DAffine2::IDENTITY), DAffine2::IDENTITY).is_none());

		// Turned and scaled with its content, the frame keeps its sides' lengths in the effect space
		let turned = EffectFrame::new(frame_of_bounds([DVec2::ZERO, DVec2::new(40., 10.)], DAffine2::from_angle(0.5)), DAffine2::from_scale(DVec2::splat(2.))).unwrap();
		assert!((turned.size - DVec2::new(40., 10.)).length() < 1e-9);
		let right_middle = turned.local_to_pixels().transform_point2(DVec2::new(20., 0.));
		assert!((right_middle - DVec2::from_angle(0.5).rotate(DVec2::new(80., 10.))).length() < 1e-9, "{right_middle}");
	}

	#[test]
	fn frames_measure_from_the_contents_origin_however_its_bounds_grow() {
		let point = DVec2::new(120., 130.);
		let from_origin = |frame: EffectFrame| frame.pixels_to_local().transform_point2(point) - frame.origin;
		assert!((from_origin(frame()) - point).length() < 1e-9);

		// Bounds reaching farther from the origin move the frame's center, but not where its points lie from the origin
		let grown = EffectFrame::new(frame_of_bounds([DVec2::new(-50., 60.), DVec2::new(300., 200.)], DAffine2::IDENTITY), DAffine2::IDENTITY).unwrap();
		assert!((from_origin(grown) - point).length() < 1e-9);

		// A frame turned with its content measures along its sides, and placed in other pixels, still from the same origin
		let turned = |bounds| EffectFrame::new(frame_of_bounds(bounds, DAffine2::from_angle(0.5)), DAffine2::IDENTITY).unwrap();
		let along_sides = DAffine2::from_angle(-0.5).transform_point2(point);
		assert!((from_origin(turned([DVec2::new(100., 100.), DVec2::new(300., 200.)])) - along_sides).length() < 1e-9);
		assert!((from_origin(turned([DVec2::new(-50., 60.), DVec2::new(300., 200.)])) - along_sides).length() < 1e-9);
		let placed = frame().placed(DAffine2::from_translation(DVec2::new(7., -3.)));
		assert!((placed.pixels_to_local().transform_point2(point + DVec2::new(7., -3.)) - placed.origin - point).length() < 1e-9);
	}

	#[test]
	fn spins_sample_along_arcs_centered_on_each_point() {
		let blur = RadialBlur::new(RadialBlurMethod::Spin, 90. / SPIN_DEGREES_PER_AMOUNT, DAffine2::IDENTITY);
		let point = DVec2::new(10., 0.);
		let count = blur.sample_count(point, 1.);

		// An arc of a quarter turn at radius 10 is about 16 pixels long, sampled twice per pixel
		assert_eq!(count, 33);
		assert!((blur.sample(point, count / 2, count) - point).length() < 1e-9, "the middle sample is the point itself");
		assert!((blur.point_along(point, -0.5) - DVec2::from_angle(-std::f64::consts::FRAC_PI_4) * 10.).length() < 1e-9);

		// Each sample lies in the middle of its share of the arc, so the first lies half a share within the arc's end
		let first = DVec2::from_angle(-std::f64::consts::FRAC_PI_4 * (1. - 1. / count as f64)) * 10.;
		assert!((blur.sample(point, 0, count) - first).length() < 1e-9);

		// The samples of a whole turn spread evenly around the circle, so no two land together and they balance about the center
		let turn = RadialBlur::new(RadialBlurMethod::Spin, 360. / SPIN_DEGREES_PER_AMOUNT, DAffine2::IDENTITY);
		let count = turn.sample_count(point, 1.);
		let mean = (0..count).map(|index| turn.sample(point, index, count)).sum::<DVec2>() / count as f64;
		assert!(mean.length() < 1e-9, "the samples of a whole turn average to {mean}");
	}

	#[test]
	fn zooms_sample_along_lines_through_each_point_toward_the_center() {
		let blur = RadialBlur::new(RadialBlurMethod::Zoom, 0.5 / ZOOM_FRACTION_PER_AMOUNT, DAffine2::from_translation(DVec2::new(100., 0.)));

		// For PSD interop, the line spans from three quarters to five quarters of the point's distance from the center
		let point = DVec2::new(100., 40.);
		assert!((blur.point_along(point, -0.5) - DVec2::new(100., 50.)).length() < 1e-9);
		assert!((blur.point_along(point, 0.5) - DVec2::new(100., 30.)).length() < 1e-9);

		// Its samples lie in the middles of equal shares of the line, half a share within each end
		let count = blur.sample_count(point, 1.);
		let half_share = 10. / count as f64;
		assert!((blur.sample(point, 0, count) - DVec2::new(100., 50. - half_share)).length() < 1e-9);
		assert!((blur.sample(point, count / 2, count) - point).length() < 1e-9, "the middle sample is the point itself");
		assert!((blur.sample(point, count - 1, count) - DVec2::new(100., 30. + half_share)).length() < 1e-9);
	}

	#[test]
	fn a_spin_reads_beyond_the_visible_part_of_its_result() {
		let effects = Effects::from_operations([EffectOperation::RadialBlur {
			method: RadialBlurMethod::Spin,
			amount: 60.,
			transform: DAffine2::from_translation(DVec2::new(200., 150.)),
			gamma: false,
		}]);

		// Only the top right corner of content from (100, 100) to (300, 200) is visible, and the arcs around its middle sweep past the corner's left and bottom
		let visible = [DVec2::new(250., 100.), DVec2::new(300., 130.)];
		let [min, max] = effects.source_region(visible, None, DAffine2::IDENTITY).unwrap();
		assert!(min.x < 230. && max.y > 150., "the region reaches from {min} to {max}");
		assert!(min.x <= 250. && min.y <= 100. && max.x >= 300. && max.y >= 130., "the region covers the visible part");

		// The center lies in the effect space, so placing that space 50 pixels right moves what the spin reads along with it
		let shift = DVec2::new(50., 0.);
		let [moved_min, moved_max] = effects.source_region(visible.map(|corner| corner + shift), None, DAffine2::from_translation(shift)).unwrap();
		assert!((moved_min - (min + shift)).length() < 1e-9 && (moved_max - (max + shift)).length() < 1e-9);

		// Effects that read only within their reach need nothing beyond it
		let blur = Effects::from_operations([EffectOperation::default_for(crate::EffectKind::Blur)]);
		assert_eq!(blur.source_region(visible, Some(&frame()), DAffine2::IDENTITY), None);
	}

	#[test]
	fn spins_reach_as_far_as_they_turn_what_earlier_effects_paint_on_skewed_content() {
		use crate::effects::{Effect, shadow_offset, stamp_effect};
		use core_types::ATTR_TRANSFORM;
		use core_types::list::{ATTR_EFFECTS, Item};

		// A sharp shadow cast 50 units down, then a half turn about a center off to the side, along circles or along ellipses that are oblong, turned, and slanted
		let (angle, distance, amount) = (90., 50., 180.);
		let shadow = EffectOperation::DropShadow {
			color: core_types::Color::BLACK,
			blend_mode: Default::default(),
			angle,
			distance,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: true,
		};
		let center = DAffine2::from_translation(DVec2::new(150., -40.));
		let ellipses = [
			center,
			center * DAffine2::from_scale(DVec2::new(3., 1.)),
			center * DAffine2::from_angle(0.6) * DAffine2::from_scale(DVec2::new(1., 4.)),
			center * DAffine2::from_cols_array(&[2., 0., 1.5, 1., 0., 0.]),
		];

		// A square 100 across turned 45 degrees and squashed to a tenth of its height, with the effects stamped after the squash, or before it so the squash carries their spin
		let turn = DAffine2::from_angle(std::f64::consts::FRAC_PI_4);
		let squashed = DAffine2::from_scale(DVec2::new(1., 0.1)) * turn;
		for (stamped, transform) in [squashed, turn].into_iter().flat_map(|stamped| ellipses.map(|transform| (stamped, transform))) {
			let spin = EffectOperation::RadialBlur {
				method: RadialBlurMethod::Spin,
				amount,
				transform,
				gamma: false,
			};
			let mut item = Item::new_from_element(()).with_attribute(ATTR_TRANSFORM, stamped);
			stamp_effect(&mut item, Effect::new(&shadow));
			stamp_effect(&mut item, Effect::new(&spin));
			item.set_attribute(ATTR_TRANSFORM, squashed);
			let Some(effects) = item.attribute::<Effects>(ATTR_EFFECTS) else {
				panic!("stamping should add the effects attribute");
			};

			let space = effect_space(squashed, crate::effects::stamped_transform(stamped));
			let corners = [DVec2::ZERO, DVec2::X, DVec2::ONE, DVec2::Y].map(|corner| squashed.transform_point2(corner * 100.));
			let bounds = [corners.into_iter().reduce(DVec2::min).unwrap(), corners.into_iter().reduce(DVec2::max).unwrap()];

			// As SVG, culling, and enclosing layers measure it, and as Vello's effects group does in the effect space it's given
			let reaches = [
				effects.reach_around(squashed, bounds, 0.),
				effects.run_reach_around(space, bounds, 0.) * crate::effects::spans_along_axes(space.matrix2),
			];

			// Where the renderers' spin, turning in the effect space, carries the corners of the content and its shadow
			let blur = RadialBlur::new(RadialBlurMethod::Spin, amount, transform);
			for corner in corners {
				for cast in [DVec2::ZERO, shadow_offset(angle, distance)] {
					let point = space.inverse().transform_point2(corner) + cast;
					for step in 0..=200 {
						let spun = space.transform_point2(blur.point_along(point, step as f64 / 200. - 0.5));
						for reach in reaches {
							assert!(
								spun.cmpge(bounds[0] - reach - 1e-9).all() && spun.cmple(bounds[1] + reach + 1e-9).all(),
								"stamped at {stamped} about {transform}, the spin carries the corner {corner} cast {cast} away to {spun}, past the reach of {reach} around {bounds:?}"
							);
						}
					}
				}
			}
		}
	}

	#[test]
	fn radial_blurs_reach_farther_from_content_lying_farther_from_their_center() {
		let radial = |method, center| {
			Effects::from_operations([EffectOperation::RadialBlur {
				method,
				amount: 360.,
				transform: DAffine2::from_translation(center),
				gamma: false,
			}])
		};
		let reach = |effects: &Effects, content_transform, size| effects.reach_around(content_transform, [DVec2::ZERO, DVec2::splat(size)], 0.);
		let half_diagonal = 50. * std::f64::consts::SQRT_2;

		// A full turn about the middle of a square 100 across sweeps its corners around their whole circle, as far as the diagonal
		let spin = radial(RadialBlurMethod::Spin, DVec2::splat(50.));
		assert!((reach(&spin, DAffine2::IDENTITY, 100.).x - 2. * half_diagonal).abs() < 1e-9);

		// About the square's corner, the farthest corner lies twice as far, and from a square twice as large, twice as far again
		let about_corner = radial(RadialBlurMethod::Spin, DVec2::ZERO);
		assert!((reach(&about_corner, DAffine2::IDENTITY, 100.).x - 4. * half_diagonal).abs() < 1e-9);
		assert!((reach(&about_corner, DAffine2::IDENTITY, 200.).x - 8. * half_diagonal).abs() < 1e-9);

		// About a center far off the content, its arcs sweep as far as its farthest corner lies from the center
		let far_center = DVec2::new(1000., 0.);
		let far_reach = 2. * far_center.distance(DVec2::new(0., 100.));
		assert!((reach(&radial(RadialBlurMethod::Spin, far_center), DAffine2::IDENTITY, 100.).x - far_reach).abs() < 1e-9);

		// Scaled after it's applied, the spin measures the content in its effect space and reaches as far scaled along with it
		assert!((reach(&spin, DAffine2::from_scale(DVec2::splat(3.)), 300.) - 3. * reach(&spin, DAffine2::IDENTITY, 100.)).length() < 1e-9);

		// Moved after it's applied, its center moves along with the content's origin, so it reaches as far
		let shift = DVec2::new(40., -70.);
		let moved = spin.reach_around(DAffine2::from_translation(shift), [shift, shift + 100.], 0.);
		assert!((moved - reach(&spin, DAffine2::IDENTITY, 100.)).length() < 1e-9);

		// A zoom of 360 spans from a tenth to nineteen tenths of each point's distance, so it carries the farthest corner out ninefold
		let zoom = radial(RadialBlurMethod::Zoom, DVec2::splat(50.));
		assert!((reach(&zoom, DAffine2::IDENTITY, 100.).x - 9. * half_diagonal).abs() < 1e-6);
	}

	#[test]
	fn spins_follow_the_ellipses_of_their_transform_whatever_its_size() {
		let center = DVec2::new(20., -10.);
		let oblong = DAffine2::from_translation(center) * DAffine2::from_angle(0.5) * DAffine2::from_scale(DVec2::new(4., 1.));
		let spin = |transform| RadialBlur::new(RadialBlurMethod::Spin, 90., transform);
		let point = DVec2::new(35., 4.);

		// Each point's arc keeps to the ellipse through it, the circle through it in the transform's space
		let on_ellipse = |point: DVec2| oblong.inverse().transform_point2(point).length();
		for along in [-0.5, -0.2, 0.3, 0.5] {
			let moved = spin(oblong).point_along(point, along);
			assert!((on_ellipse(moved) - on_ellipse(point)).abs() < 1e-9, "{point} moves off its ellipse to {moved}");
		}

		// Scaling the transform evenly changes nothing, and a round transform spins as a center alone did
		let scaled = oblong * DAffine2::from_scale(DVec2::splat(7.5));
		let round = DAffine2::from_translation(center) * DAffine2::from_angle(1.) * DAffine2::from_scale(DVec2::splat(30.));
		for along in [-0.5, 0.25] {
			assert!((spin(scaled).point_along(point, along) - spin(oblong).point_along(point, along)).length() < 1e-9);
			let turned = center + DVec2::from_angle(std::f64::consts::FRAC_PI_2 * along).rotate(point - center);
			assert!((spin(round).point_along(point, along) - turned).length() < 1e-9);
		}
		assert_eq!(spin(scaled).sample_count(point, 2.), spin(oblong).sample_count(point, 2.));

		// Lines through the center stay lines through it in any linear space, so a zoom takes only the center
		let zoom = |transform| RadialBlur::new(RadialBlurMethod::Zoom, 100., transform);
		assert_eq!(zoom(oblong).point_along(point, 0.4), zoom(DAffine2::from_translation(center)).point_along(point, 0.4));
	}

	#[test]
	fn warps_reach_as_far_as_their_ellipse_or_square_lies_past_the_content() {
		let reach = |operation: EffectOperation| Effects::from_operations([operation]).reach_around(DAffine2::IDENTITY, [DVec2::ZERO, DVec2::splat(100.)], 0.).x;
		let twirl = |transform| EffectOperation::Twirl { angle: 90., transform };
		let unwrap = |transform| EffectOperation::PolarCoordinates { inverse: true, transform };

		// On the frame of content 100 across, nothing is painted past it
		let on_frame = DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::splat(100.));
		assert!(reach(twirl(on_frame)) < 1e-9 && reach(unwrap(on_frame)) < 1e-9);

		// Twice as large, the ellipse reaches 50 past the content's sides, as a polygon around it bounds it, and the square reaches as far as its corners
		let twice = DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::splat(200.));
		let twirled = reach(twirl(twice));
		assert!((50. - 1e-9..50.5).contains(&twirled), "the twirl reaches {twirled}");
		assert!((reach(unwrap(twice)) - 50. * std::f64::consts::SQRT_2).abs() < 1e-9);

		// The identity places a circle 1 across at the content's corner, and a transform collapsing it onto a line paints nothing, which changes nothing unless it clears what's outside
		assert!(reach(twirl(DAffine2::IDENTITY)) < 0.51);
		let collapsed = DAffine2::from_scale(DVec2::new(100., 0.));
		assert!(twirl(collapsed).changes_nothing() && reach(twirl(collapsed)) == 0.);
		assert!(!unwrap(collapsed).changes_nothing() && reach(unwrap(collapsed)) == 0.);

		// A band bends only across its rows, so upright or turned a quarter, one as wide as the content paints nothing past it however short its square, and one twice as wide reaches 50 past its sides
		let band = |width: f64, angle: f64| EffectOperation::Spherize {
			amount: 100.,
			cylindrical: true,
			transform: DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_angle(angle) * DAffine2::from_scale(DVec2::new(width, 20.)),
		};
		for angle in [0., std::f64::consts::FRAC_PI_2] {
			assert!(reach(band(100., angle)) < 1e-9);
			assert!((reach(band(200., angle)) - 50.).abs() < 1e-9);
		}
	}

	#[test]
	fn squares_collapsed_onto_a_line_stay_collapsed_in_a_turned_space() {
		// A square of no area, which turning leaves a rounding residue of area in
		let singular = DAffine2::from_cols_array(&[100., 200., 300., 600., 0., 0.]);
		let turned = DAffine2::from_angle(0.1);
		assert!(warp_frame(singular, turned).is_none());

		// Polar Coordinates clears everything there, reading nothing past the view and painting nothing past the content
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		for inverse in [false, true] {
			let polar = Effects::from_operations([EffectOperation::PolarCoordinates { inverse, transform: singular }]);
			assert_eq!(polar.source_region(visible, None, turned), Some(visible));
			assert_eq!(polar.reach_around(turned, visible, 0.), DVec2::ZERO);
		}
	}

	#[test]
	fn warps_read_nothing_more_for_a_view_missing_their_frame() {
		// A view 100 across, with each warp's square 100 across lying far to its left
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		let far_left = DAffine2::from_translation(DVec2::new(-9950., 50.)) * DAffine2::from_scale(DVec2::splat(100.));
		let warps = [
			EffectOperation::Twirl { angle: 90., transform: far_left },
			EffectOperation::Pinch { amount: 1000., transform: far_left },
			EffectOperation::Spherize {
				amount: -300.,
				cylindrical: false,
				transform: far_left,
			},
			EffectOperation::Spherize {
				amount: 100.,
				cylindrical: true,
				transform: far_left,
			},
			warp_effect(crate::warp::WarpStyle::Arc, 90., far_left),
		];
		for warp in warps {
			let region = Effects::from_operations([warp.clone()]).source_region(visible, None, DAffine2::IDENTITY);
			assert_eq!(region, Some(visible), "{warp:?} reads beyond the view");
		}
	}

	/// Whether the region a warp's `operation` needs for the `visible` part of its result (with the effect space on the pixels) holds where each of many points across that part reads from.
	fn source_region_holds_every_read(operation: &EffectOperation, visible: [DVec2; 2]) -> Result<(), String> {
		let Some([min, max]) = Effects::from_operations([operation.clone()]).source_region(visible, None, DAffine2::IDENTITY) else {
			return Err("no region".to_string());
		};
		let Some((warp, transform)) = FrameWarp::of(operation) else {
			return Err(format!("{operation:?} is no warp"));
		};
		let Some(frame) = warp_frame(transform, DAffine2::IDENTITY) else {
			return Err(format!("{operation:?} collapses"));
		};

		for (x, y) in (0..=200).flat_map(|y| (0..=200).map(move |x| (x, y))) {
			let point = visible[0] + (visible[1] - visible[0]) * DVec2::new(x as f64, y as f64) / 200.;
			let local = frame.pixels_to_local().transform_point2(point);
			let source = warp.source(local, frame.size);
			// Neither Polar Coordinates past its frame, which clears, nor a point reading itself reads anything
			if (matches!(warp, FrameWarp::Polar { .. }) && !frame.contains(local)) || source == local {
				continue;
			}
			let read = frame.local_to_pixels().transform_point2(source);
			if read.cmplt(min).any() || read.cmpgt(max).any() {
				return Err(format!("{point} reads {read}, past the region from {min} to {max}"));
			}
		}
		Ok(())
	}

	#[test]
	fn bands_read_along_their_rows_however_far_they_run_past_the_frame() {
		let visible = [DVec2::ZERO, DVec2::new(100., 1000.)];
		let band = |amount, transform| EffectOperation::Spherize { amount, cylindrical: true, transform };

		// A band 1000 wide with its square far below the view, and one 2000 wide turned an eighth, crossing the view far from its square's middle, each bent at any strength
		let upright = DAffine2::from_translation(DVec2::new(500., 2000.)) * DAffine2::from_scale(DVec2::new(1000., 10.));
		let turned = DAffine2::from_translation(DVec2::new(500., 900.)) * DAffine2::from_angle(std::f64::consts::FRAC_PI_4) * DAffine2::from_scale(DVec2::new(2000., 4.));
		for (amount, transform) in [100., -100., -300., 400., 1000.].into_iter().flat_map(|amount| [upright, turned].map(|transform| (amount, transform))) {
			if let Err(error) = source_region_holds_every_read(&band(amount, transform), visible) {
				panic!("{amount} {transform}: {error}");
			}
		}
	}

	#[test]
	fn wrapping_within_a_frame_too_thin_to_trace_reads_across_it() {
		// A square a thirtieth of a pixel wide and 1000 tall, which successive traced samples across the view would cross a whole revolution apart
		let unwrap = EffectOperation::PolarCoordinates {
			inverse: true,
			transform: DAffine2::from_translation(DVec2::new(31.5 - (2. / 63.) / 4., -400.)) * DAffine2::from_scale(DVec2::new(2. / 63., 1000.)),
		};
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		if let Err(error) = source_region_holds_every_read(&unwrap, visible) {
			panic!("{error}");
		}

		// The view's middle column reads from as far up as the square's middle
		let Some([min, _]) = Effects::from_operations([unwrap]).source_region(visible, None, DAffine2::IDENTITY) else {
			panic!("the wrap should read beyond the view");
		};
		assert!(min.y <= -400., "the region starts at {min}");

		// Slanted so both its sides are long, it's as thin between its slanted sides
		let slanted = EffectOperation::PolarCoordinates {
			inverse: true,
			transform: DAffine2::from_cols_array(&[2. / 63., 4., 0., 1000., 31.5 - (2. / 63.) / 4., -400.]),
		};
		if let Err(error) = source_region_holds_every_read(&slanted, visible) {
			panic!("slanted: {error}");
		}
	}

	#[test]
	fn wrapping_reads_across_the_seam_for_views_just_beside_it() {
		// A square from 0 to 100 with its seam running straight up from its middle, and views ending just left of the seam and starting just right of it
		let wrap = Effects::from_operations([EffectOperation::PolarCoordinates {
			inverse: false,
			transform: DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::splat(100.)),
		}]);
		let left = [DVec2::ZERO, DVec2::new(49.5, 100.)];
		let right = [DVec2::new(50.5, 0.), DVec2::splat(100.)];

		// Beside the seam, each mixes in reads just inside the square's opposite side
		let (Some([_, left_max]), Some([right_min, _])) = (wrap.source_region(left, None, DAffine2::IDENTITY), wrap.source_region(right, None, DAffine2::IDENTITY)) else {
			panic!("the wrap should read beyond the views");
		};
		assert!(left_max.x >= 100., "the view left of the seam reads only up to {left_max}");
		assert!(right_min.x <= 0., "the view right of the seam reads only from {right_min}");
	}

	#[test]
	fn wide_bands_read_only_as_far_as_they_move_the_rows_in_view() {
		// A band 100,000 wide about the view's middle, which near there moves rows under a fifth of the view's width, though a fifth of its half width farther out
		let band = EffectOperation::Spherize {
			amount: 100.,
			cylindrical: true,
			transform: DAffine2::from_cols_array(&[100_000., 0., 0., 100., 50., 50.]),
		};
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		if let Err(error) = source_region_holds_every_read(&band, visible) {
			panic!("{error}");
		}

		let Some([min, max]) = Effects::from_operations([band]).source_region(visible, None, DAffine2::IDENTITY) else {
			panic!("the band should read beyond the view");
		};
		assert!(
			min.cmpge(DVec2::splat(-25.)).all() && max.cmple(DVec2::splat(125.)).all(),
			"the region from {min} to {max} reaches far past where the rows move"
		);
	}

	#[test]
	fn slanted_bands_read_only_as_far_as_they_move_their_rows() {
		// A band 100 wide slanted almost along the view's rows, with its square far left of the view, which moves each row at most 0.21 of its half width
		let band = EffectOperation::Spherize {
			amount: 100.,
			cylindrical: true,
			transform: DAffine2::from_cols_array(&[100., 0., 10_000., 100., -100_000., -1000.]),
		};
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		if let Err(error) = source_region_holds_every_read(&band, visible) {
			panic!("{error}");
		}

		let Some([min, max]) = Effects::from_operations([band]).source_region(visible, None, DAffine2::IDENTITY) else {
			panic!("the band should read beyond the view");
		};
		assert!(
			min.cmpge(DVec2::splat(-15.)).all() && max.cmple(DVec2::splat(115.)).all(),
			"the region from {min} to {max} reaches far past where the rows move"
		);
	}

	/// Pinches and spheres past full strength, which fold the content over, reading from past the ellipse or across its center, within the circle that `transform` places.
	fn folding_warps(transform: DAffine2) -> [EffectOperation; 7] {
		let pinch = |amount| EffectOperation::Pinch { amount, transform };
		let sphere = |amount| EffectOperation::Spherize {
			amount,
			cylindrical: false,
			transform,
		};
		[pinch(1000.), pinch(300.), pinch(-500.), pinch(-1000.), sphere(-300.), sphere(600.), sphere(1000.)]
	}

	#[test]
	fn warps_past_full_strength_read_from_past_their_ellipse_within_their_source_region() {
		// Circles 40 across about the middle of a view 100 across, upright or turned and slanted, seen whole, across the rim's right side, off the center, or about it
		let upright = DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::splat(40.));
		let slanted = DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_angle(0.7) * DAffine2::from_cols_array(&[40., 0., 15., 25., 0., 0.]);
		let views = [
			[DVec2::ZERO, DVec2::splat(100.)],
			[DVec2::new(62., 40.), DVec2::new(75., 60.)],
			[DVec2::new(55., 55.), DVec2::new(65., 62.)],
			[DVec2::new(45., 44.), DVec2::new(52., 58.)],
		];
		let full_strength = |transform| {
			let sphere = EffectOperation::Spherize {
				amount: -100.,
				cylindrical: false,
				transform,
			};
			[EffectOperation::Pinch { amount: 100., transform }, sphere]
		};

		for transform in [upright, slanted] {
			for warp in folding_warps(transform).into_iter().chain(full_strength(transform)) {
				for visible in views {
					if let Err(error) = source_region_holds_every_read(&warp, visible) {
						panic!("{warp:?} seen from {} to {}: {error}", visible[0], visible[1]);
					}
				}
			}
		}

		// Each reads from past the rim or across the center, along the line through it
		for operation in folding_warps(upright) {
			let Some((warp, _)) = FrameWarp::of(&operation) else { continue };
			let reads = (0..=1000).map(|step| warp.source(DVec2::new(step as f64 / 1000., 0.), DVec2::splat(2.)).x);
			let (least, most) = reads.fold((f64::INFINITY, f64::NEG_INFINITY), |(least, most), read| (least.min(read), most.max(read)));
			assert!(least < -0.1 || most > 1.1, "{operation:?} reads only from {least} to {most} of the way to the rim");
		}
	}

	#[test]
	fn warps_past_full_strength_read_only_as_far_as_they_move_what_is_in_view() {
		// A view 100 across about the middle of a circle 100,000 across, read from no more than 10 times as far from its middle as it reaches, rather than from across the circle
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		let reach = 10. * 50. * std::f64::consts::SQRT_2;
		for warp in folding_warps(DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::splat(100_000.))) {
			if let Err(error) = source_region_holds_every_read(&warp, visible) {
				panic!("{warp:?}: {error}");
			}

			let Some([min, max]) = Effects::from_operations([warp.clone()]).source_region(visible, None, DAffine2::IDENTITY) else {
				panic!("{warp:?} should read beyond the view");
			};
			assert!(
				min.cmpge(DVec2::splat(50. - reach)).all() && max.cmple(DVec2::splat(50. + reach)).all(),
				"{warp:?} reads from {min} to {max}, far past where it moves what's in view"
			);
		}
	}

	#[test]
	fn warps_within_oblong_ellipses_read_only_as_far_as_they_move_what_is_in_view() {
		// A view 100 across about the middle of an ellipse 100,000 wide and 100 tall, spanning every direction and distance from its center, where each point reads its offset from the center scaled at most as much as the center's
		let visible = [DVec2::ZERO, DVec2::splat(100.)];
		let transform = DAffine2::from_translation(DVec2::splat(50.)) * DAffine2::from_scale(DVec2::new(100_000., 100.));
		let sphere = |amount| EffectOperation::Spherize {
			amount,
			cylindrical: false,
			transform,
		};
		let warps_and_center_scales = [
			(EffectOperation::Pinch { amount: 1., transform }, 1. + 0.01 * PINCH_STRENGTH),
			(EffectOperation::Pinch { amount: 1000., transform }, 1. + 10. * PINCH_STRENGTH),
			(sphere(-50.), 1. + 0.5 * (std::f64::consts::FRAC_PI_2 - 1.)),
			(sphere(600.), 1. + 6. * (std::f64::consts::FRAC_2_PI - 1.)),
		];

		for (warp, center_scale) in warps_and_center_scales {
			if let Err(error) = source_region_holds_every_read(&warp, visible) {
				panic!("{warp:?}: {error}");
			}

			let Some([min, max]) = Effects::from_operations([warp.clone()]).source_region(visible, None, DAffine2::IDENTITY) else {
				panic!("{warp:?} should read beyond the view");
			};
			let reach = 50. * f64::max(center_scale.abs(), 1.) + 1.5;
			assert!(
				min.cmpge(DVec2::splat(50. - reach)).all() && max.cmple(DVec2::splat(50. + reach)).all(),
				"{warp:?} reads from {min} to {max}, far past where it moves what's in view"
			);
		}
	}

	#[test]
	fn cylinders_turned_a_quarter_bend_columns_within_a_band_as_tall_as_the_frame() {
		let transform = DAffine2::from_translation(DVec2::new(30., -20.)) * DAffine2::from_angle(0.4) * DAffine2::from_scale(DVec2::new(80., 50.));
		let quarter_turned = transform * DAffine2::from_angle(std::f64::consts::FRAC_PI_2);
		let (Some(frame), Some(turned_frame)) = (warp_frame(transform, DAffine2::IDENTITY), warp_frame(quarter_turned, DAffine2::IDENTITY)) else {
			panic!("neither frame collapses");
		};

		for amount in [1., -0.6] {
			let cylinder = FrameWarp::Spherize { amount, cylindrical: true };

			// Each column within a band as tall as the unturned frame, running endlessly across, bends along itself
			let bent_column = |point: DVec2| {
				let local = frame.pixels_to_local().transform_point2(point);
				let half = frame.size / 2.;
				let normalized = local.y / half.y;
				let source = match normalized.abs() < 1. {
					true => DVec2::new(local.x, spherize_bend(normalized.abs(), amount).copysign(normalized) * half.y),
					false => local,
				};
				frame.local_to_pixels().transform_point2(source)
			};

			for (x, y) in (-20..=20).flat_map(|y| (-20..=20).map(move |x| (x, y))) {
				let point = DVec2::new(x as f64, y as f64) * 7.3;
				let local = turned_frame.pixels_to_local().transform_point2(point);
				let read = turned_frame.local_to_pixels().transform_point2(cylinder.source(local, turned_frame.size));
				let expected = bent_column(point);
				assert!((read - expected).length() < 1e-6, "{amount}: {point} reads {read} rather than {expected}");
			}
		}
	}

	#[test]
	fn radial_blurs_reach_a_finite_distance_about_extremely_oblong_ellipses() {
		let corners = [DVec2::ZERO, DVec2::new(100., 0.), DVec2::splat(100.), DVec2::new(0., 100.)];
		let blur = RadialBlur::new(RadialBlurMethod::Spin, 90., DAffine2::from_scale(DVec2::new(2e8, 1.)));
		for painted in [0., 5.] {
			let reach = blur.reach_around(corners, painted);
			assert!(reach.is_finite(), "reaches {reach} past what's painted {painted} past the content");
		}
	}

	fn warp_effect(style: crate::warp::WarpStyle, bend: f64, transform: DAffine2) -> EffectOperation {
		EffectOperation::Warp {
			style,
			bend,
			horizontal_distortion: 0.,
			vertical_distortion: 0.,
			vertical: false,
			transform,
		}
	}

	/// The transform placing a Warp's square on the unit square that `placement` places, as on the frame of content it places.
	fn square_on(placement: DAffine2) -> DAffine2 {
		placement * DAffine2::from_translation(DVec2::splat(0.5))
	}

	/// The Warp's mesh (as fractions of its square) and the transform placing its square's unit square, which spans 0 to 1.
	fn warp_mesh_and_placement(operation: &EffectOperation) -> (WarpMesh, DAffine2) {
		let (warp, transform) = warp_of(operation).unwrap();
		let placement = transform * DAffine2::from_translation(DVec2::splat(-0.5));
		(warp.mesh(DVec2::new(placement.matrix2.x_axis.length(), placement.matrix2.y_axis.length())), placement)
	}

	#[test]
	fn warp_effects_reach_as_far_as_their_bent_square_lies_past_the_content() {
		use crate::warp::WarpStyle::*;

		// The farthest past the box's corners that the patch carries a point of its square, found from a dense grid of them, which the fade past it adds to
		let farthest = |operation: &EffectOperation, corners: [DVec2; 4]| {
			let (mesh, placement) = warp_mesh_and_placement(operation);
			(0..201 * 201)
				.map(|index| DVec2::new((index % 201) as f64, (index / 201) as f64) / 200.)
				.map(|uv| distance_outside(placement.transform_point2(mesh.point(uv)), corners))
				.fold(0., f64::max)
		};

		// Banners upright and turned, bent either way within squares on their frames, reach past their bounds as far as the bend carries the square, and not much farther
		let banner = DVec2::new(400., 100.);
		let styles = [Arc, ArcLower, ArcUpper, Arch, Bulge, ShellLower, ShellUpper, Flag, Wave, Fish, Rise, Fisheye, Inflate, Squeeze, Twist];
		let placements = [
			DAffine2::from_scale(banner),
			DAffine2::from_angle(0.7) * DAffine2::from_scale(banner),
			DAffine2::from_angle(-2.) * DAffine2::from_scale(DVec2::new(100., 400.)),
		];
		for (style, placement, bend) in styles
			.into_iter()
			.flat_map(|style| placements.into_iter().flat_map(move |placement| [50., -50.].map(|bend| (style, placement, bend))))
		{
			let operation = warp_effect(style, bend, square_on(placement));
			let [min, max] = local_bounds([DVec2::ZERO, DVec2::ONE], placement);
			let reach = Effects::from_operations([operation.clone()]).reach_around(DAffine2::IDENTITY, [min, max], 0.).x;

			let actual = farthest(&operation, [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)]);
			assert!(actual <= reach + 1e-9, "{style:?} at {bend} reaches {actual}, past the reach of {reach}");
			assert!(reach <= 1.15 * actual + 3., "{style:?} at {bend} reaches {actual}, far short of the reach of {reach}");
		}

		// The identity places a square 1 across at the content's corner, and a transform collapsing it onto a line paints nothing, clearing everything
		let reach = |operation: EffectOperation| Effects::from_operations([operation]).reach_around(DAffine2::IDENTITY, [DVec2::ZERO, DVec2::splat(100.)], 0.).x;
		let identity = reach(warp_effect(Arc, 50., DAffine2::IDENTITY));
		assert!(identity < 8., "the square 1 across reaches {identity}");
		let collapsed = warp_effect(Arc, 50., DAffine2::from_scale(DVec2::new(100., 0.)));
		assert!(!collapsed.changes_nothing() && reach(collapsed) == 0.);
	}

	#[test]
	fn warp_effects_in_a_row_reach_as_far_as_the_second_carries_what_the_first_bends() {
		use crate::warp::WarpStyle::*;

		// A banner turned off the axes, which the first warp bends far past its square yet within its bounds, and the second bends what then lies within the square
		let size = DVec2::new(400., 100.);
		for angle in [0.3, std::f64::consts::FRAC_PI_4, 2.] {
			let placement = DAffine2::from_angle(angle) * DAffine2::from_scale(size);
			let bounds = local_bounds([DVec2::ZERO, DVec2::ONE], placement);

			for (first, second) in [Arch, ArcUpper, Squeeze, Rise]
				.into_iter()
				.flat_map(|first| [Twist, ShellLower, Flag, Arc].map(|second| (first, second)))
			{
				for (first_bend, second_bend) in [(80., -50.), (-50., 80.)] {
					let (first_warp, second_warp) = (warp_effect(first, first_bend, square_on(placement)), warp_effect(second, second_bend, square_on(placement)));
					let reach = Effects::from_operations([first_warp.clone(), second_warp.clone()]).reach_around(DAffine2::IDENTITY, bounds, 0.);

					// Where the second warp carries each point the first bends, or where it lies outside the square, which the reach counts though the warp clears it
					let ((first_mesh, _), (second_mesh, _)) = (warp_mesh_and_placement(&first_warp), warp_mesh_and_placement(&second_warp));
					for index in 0..101 * 101 {
						let uv = DVec2::new((index % 101) as f64, (index / 101) as f64) / 100.;
						let bent = first_mesh.point(uv);
						let within_square = bent.cmpge(DVec2::ZERO).all() && bent.cmple(DVec2::ONE).all();
						let point = placement.transform_point2(if within_square { second_mesh.point(bent) } else { bent });
						assert!(
							point.cmpge(bounds[0] - reach - 1e-9).all() && point.cmple(bounds[1] + reach + 1e-9).all(),
							"turned {angle}, {first:?} at {first_bend} then {second:?} at {second_bend} carries {uv} to {point}, past the reach of {reach} around {bounds:?}"
						);
					}
				}
			}
		}
	}

	#[test]
	fn warp_effects_stretched_after_they_bend_reach_as_far_as_their_bend_stretches() {
		// A square 100 across bent into an arc within a square on it, then stretched four times as wide, which keeps the square's arcs, stretched with it
		let arc = warp_effect(crate::warp::WarpStyle::Arc, 50., square_on(DAffine2::from_scale(DVec2::splat(100.))));
		let effects = Effects::from_operations([arc]);
		let reach = |stretch: DVec2| effects.reach_around(DAffine2::from_scale(stretch), [DVec2::ZERO, DVec2::splat(100.) * stretch], 0.);

		let stretch = DVec2::new(4., 1.);
		let (unstretched, stretched) = (reach(DVec2::ONE), reach(stretch));
		assert!(
			(stretched - unstretched * stretch).abs().max_element() < 1e-9,
			"stretched, it reaches {stretched} rather than {}",
			unstretched * stretch
		);
		assert!(stretched.x > 4. * 70., "the arc's ends reach {} past the stretched square's sides", stretched.x);
	}

	#[test]
	fn warp_effects_within_slanted_squares_reach_only_as_far_as_their_fade_past_the_patch() {
		// A fisheye within a square 100 across and a tenth of a unit tall, slanted so its sides run nearly along each other, on content around it
		let transform = DAffine2::from_cols_array(&[100., 0., 100., 0.1, 100., 50.]);
		let fisheye = warp_effect(crate::warp::WarpStyle::Fisheye, 100., transform);
		let bounds = [DVec2::ZERO, DVec2::new(200., 100.)];
		let reach = Effects::from_operations([fisheye.clone()]).reach_around(DAffine2::IDENTITY, bounds, 0.).x;

		// The farthest past the content that the patch carries a point of the square
		let (mesh, placement) = warp_mesh_and_placement(&fisheye);
		let corners = [bounds[0], DVec2::new(200., 0.), bounds[1], DVec2::new(0., 100.)];
		let drawn = (0..201 * 201)
			.map(|index| DVec2::new((index % 201) as f64, (index / 201) as f64) / 200.)
			.map(|uv| distance_outside(placement.transform_point2(mesh.point(uv)), corners))
			.fold(0., f64::max);

		// And the farthest its fringe paints past it at a pixel per unit, where each side's curve fades out and past each corner, where both sides' fades meet
		let square = warp_frame(transform, DAffine2::IDENTITY).unwrap();
		let tessellation = WarpTessellation::new(&warp_of(&fisheye).unwrap().0.mesh(square.size), &square, bounds[1]).unwrap();
		let past_sides = (0..4).flat_map(|side| (0..=200).map(move |index| (side, index as f64 / 200.))).map(|(side, along)| {
			let [point, tangent, _] = cubic_at(tessellation.side_curves(side).0, along);
			point - tessellation.side_normal(side, tangent) * tessellation.fringe[side / 2]
		});
		let past_corners = (0..4).map(|corner| {
			let [across, down] = tessellation.corner_outward(corner);
			tessellation.corner_vertex(corner, [false; 2]).1 + (across + down) / 2.
		});
		let faded = past_sides.chain(past_corners).map(|point| distance_outside(point, corners)).fold(0., f64::max);

		let painted = drawn.max(faded);
		assert!(faded > drawn, "its fringe fades only {faded} past the content, short of the patch's {drawn}");
		assert!(
			painted <= reach + 1e-9 && reach <= 1.15 * painted + 3.,
			"it paints up to {painted} past the content, with a reach of {reach}"
		);
	}

	#[test]
	fn warp_effects_read_wherever_their_patch_carries_the_view_from() {
		use crate::warp::WarpStyle;

		// Only the top of an arc bent far above its square from (100, 100) to (300, 200) is in view, which it carries from the square's top half
		let transform = DAffine2::from_translation(DVec2::new(200., 150.)) * DAffine2::from_scale(DVec2::new(200., 100.));
		let arc = warp_effect(WarpStyle::Arc, 90., transform);
		let visible = [DVec2::new(150., 0.), DVec2::new(250., 60.)];
		let [min, max] = Effects::from_operations([arc.clone()]).source_region(visible, None, DAffine2::IDENTITY).unwrap();

		let square = warp_frame(transform, DAffine2::IDENTITY).unwrap();
		let mesh = warp_of(&arc).unwrap().0.mesh(square.size);
		for index in 0..41 * 41 {
			let uv = DVec2::new((index % 41) as f64, (index / 41) as f64) / 40.;
			let landed = square.to_pixels.transform_point2(mesh.point(uv));
			if landed.cmpge(visible[0]).all() && landed.cmple(visible[1]).all() {
				let source = square.to_pixels.transform_point2(uv);
				assert!(
					source.cmpge(min).all() && source.cmple(max).all(),
					"{uv} lands in view at {landed} but reads from {source}, outside {min} to {max}"
				);
			}
		}
		assert!(max.y < 175., "the region reads to {max}, past the square's bottom quarter");

		// Below the square, a flag reads no farther down than the fade past its bottom side
		let flag = warp_of(&warp_effect(WarpStyle::Flag, 30., transform)).unwrap().0.mesh(square.size);
		let [_, read] = warp_source(&flag, &square, [DVec2::new(150., 200.), DVec2::new(250., 240.)]);
		assert!(read.y < 204., "below the square, it reads down to {read}");
	}

	#[test]
	fn warp_effects_read_the_pixels_around_each_source_they_interpolate() {
		use crate::warp::WarpStyle;

		// A view beginning a quarter pixel right of where each warp carries its square's middle, along which the search splits its cells
		let transform = DAffine2::from_translation(DVec2::new(100., 50.)) * DAffine2::from_scale(DVec2::new(200., 100.));
		let square = warp_frame(transform, DAffine2::IDENTITY).unwrap();
		let visible = [DVec2::new(100.25, 10.), DVec2::new(190., 90.)];
		for style in [WarpStyle::Flag, WarpStyle::Fisheye] {
			let mesh = warp_of(&warp_effect(style, 50., transform)).unwrap().0.mesh(square.size);
			let [min, max] = warp_source(&mesh, &square, visible);

			// Each point landing in view reads at most the 16 pixels around its source, the nearest the square covers among them standing in where it covers none of the four nearest
			for index in 0..801 * 201 {
				let uv = DVec2::new((index % 801) as f64 / 800., (index / 801) as f64 / 200.);
				let landed = square.to_pixels.transform_point2(mesh.point(uv));
				if landed.cmpge(visible[0]).all() && landed.cmple(visible[1]).all() {
					let source = square.to_pixels.transform_point2(uv);
					let base = (source - 0.5).floor();
					let (first, last) = (base - 0.5, base + 2.5);
					assert!(
						first.cmpge(min).all() && last.cmple(max).all(),
						"{style:?} carries {uv} into view at {landed}, reading the pixels centered from {first} to {last}, past {min} to {max}"
					);
				}
			}
		}
	}

	#[test]
	fn warp_effects_zoomed_far_in_read_little_more_than_the_view_shows() {
		use crate::warp::WarpStyle;

		// A view 200 pixels across of the arc's middle at a zoom of 1000, a fifth of a document unit across, which reads from about as small a part of the square lower down
		let transform = DAffine2::from_translation(DVec2::new(200., 150.)) * DAffine2::from_scale(DVec2::new(200., 100.));
		let square = warp_frame(transform, DAffine2::from_scale(DVec2::splat(1000.)) * DAffine2::from_translation(-DVec2::new(190., 120.))).unwrap();
		let mesh = warp_of(&warp_effect(WarpStyle::Arc, 50., transform)).unwrap().0.mesh(square.size);
		let visible = [DVec2::ZERO, DVec2::splat(200.)];
		let [min, max] = warp_source(&mesh, &square, visible);
		assert!((max - min).max_element() < 600., "the region spans {min} to {max}");

		// Each point of the square near the region that the patch carries into view reads from within it
		let to_unit = square.to_pixels.inverse();
		let (near_min, near_max) = (to_unit.transform_point2(min - (max - min)), to_unit.transform_point2(max + (max - min)));
		for index in 0..101 * 101 {
			let uv = near_min + (near_max - near_min) * DVec2::new((index % 101) as f64, (index / 101) as f64) / 100.;
			let landed = square.to_pixels.transform_point2(mesh.point(uv));
			let within_square = uv.cmpge(DVec2::ZERO).all() && uv.cmple(DVec2::ONE).all();
			if within_square && landed.cmpge(visible[0]).all() && landed.cmple(visible[1]).all() {
				let source = square.to_pixels.transform_point2(uv);
				assert!(
					source.cmpge(min - 1e-6).all() && source.cmple(max + 1e-6).all(),
					"{uv} lands in view at {landed} but reads from {source}, outside {min} to {max}"
				);
			}
		}
	}

	#[test]
	fn warp_tessellations_polish_their_sources_onto_the_exact_patch() {
		use crate::warp::WarpStyle;

		let transform = DAffine2::from_translation(DVec2::new(200., 150.)) * DAffine2::from_scale(DVec2::new(200., 100.));
		let square = warp_frame(transform, DAffine2::IDENTITY).unwrap();
		let mesh = warp_of(&warp_effect(WarpStyle::Fish, 60., transform)).unwrap().0.mesh(square.size);
		let tessellation = WarpTessellation::new(&mesh, &square, DVec2::new(400., 300.)).unwrap();
		assert!(tessellation.cells.iter().all(|&cells| (1..=MAX_WARP_CELLS).contains(&cells)));

		// A seed a few hundredths of a cell off lands back on the parameters the texel's point comes from
		let cell = DVec2::ONE / DVec2::new(tessellation.cells[0] as f64, tessellation.cells[1] as f64);
		for parameters in [DVec2::new(0.3, 0.4), DVec2::new(0.9, 0.1), DVec2::new(1.005, 0.5)] {
			let texel = tessellation.patch.point(parameters);
			let polished = tessellation.polished(parameters + cell * 0.03, texel);
			assert!((polished - parameters).length() < 1e-6, "{parameters} polishes to {polished}");
		}

		// A seed more than a cell off, or one on a patch collapsed to a line that can't reach the texel, stands as it is
		let far = DVec2::new(0.3, 0.4) + cell * 3.;
		assert_eq!(tessellation.polished(far, tessellation.patch.point(DVec2::new(0.3, 0.4))), far);
		let collapsed = WarpMesh([WarpMesh::identity().0[0]; 4]);
		let flat = WarpTessellation::new(&collapsed, &square, DVec2::new(400., 300.)).unwrap();
		let seed = DVec2::new(0.5, 0.5);
		assert_eq!(flat.polished(seed, flat.patch.point(seed) + DVec2::new(0., 5.)), seed);

		// Without a bend, the patch carries each point to where it reads the content from, a texture's view zoomed far in included
		let zoomed = square.placed(DAffine2::from_scale(DVec2::splat(1000.)) * DAffine2::from_translation(-DVec2::new(180., 130.)));
		for (square, size) in [(square, DVec2::new(400., 300.)), (zoomed, DVec2::new(400., 300.)), (zoomed, DVec2::new(3., 2.))] {
			let tessellation = WarpTessellation::new(&WarpMesh::identity(), &square, size).unwrap();
			for parameters in [DVec2::ZERO, DVec2::ONE, DVec2::splat(0.3)] {
				let (read, landed) = (tessellation.source.transform_point2(parameters), tessellation.patch.point(parameters));
				assert!((read - landed).length() < 1e-6, "{parameters} reads {read} but lands at {landed}");
			}
		}
	}

	#[test]
	fn twirls_turn_the_ellipse_in_the_frame_as_if_it_were_a_circle() {
		let warp = FrameWarp::Twirl { angle: std::f64::consts::FRAC_PI_2 };
		let size = DVec2::new(200., 100.);

		// Past the ellipse inscribed in the frame nothing turns, and halfway out the turn is a quarter of the full angle, squashed with the ellipse
		assert_eq!(warp.source(DVec2::new(70., 40.), size), DVec2::new(70., 40.));
		let source = warp.source(DVec2::new(50., 0.), size);
		let turned = DVec2::from_angle(-std::f64::consts::FRAC_PI_8) * 0.5 * size / 2.;
		assert!((source - turned).length() < 1e-9, "{source}");

		// For PSD interop, a radian turns 57 degrees
		assert!((twirl_angle_from_psd(57) - 1_f64.to_degrees()).abs() < 1e-9);
	}

	#[test]
	fn pinches_read_farthest_out_at_the_center() {
		let warp = FrameWarp::Pinch { amount: 1. };
		let size = DVec2::splat(200.);

		let near_center = DVec2::new(1., 0.);
		let source = warp.source(near_center, size);
		assert!((source.x - (1. + PINCH_STRENGTH * (1. - 1e-4_f64).powi(2))).abs() < 1e-9, "{source}");
		assert_eq!(warp.source(DVec2::new(80., 70.), size), DVec2::new(80., 70.));
	}

	#[test]
	fn polar_coordinates_wrap_and_unwrap_as_inverses() {
		let size = DVec2::new(100., 80.);
		let wrap = FrameWarp::Polar { inverse: false };
		let unwrap = FrameWarp::Polar { inverse: true };

		// The center shows the top edge, straight down from it the middle, and to its right three quarters across
		assert!((wrap.source(DVec2::ZERO, size).y + 40.).abs() < 1e-9);
		assert!(wrap.source(DVec2::new(0., 20.), size).x.abs() < 1e-9);
		assert!((wrap.source(DVec2::new(25., 0.), size).x - 25.).abs() < 1e-9);
		for point in [DVec2::new(10., -20.), DVec2::new(-30., 15.), DVec2::new(45., 39.)] {
			let round_trip = wrap.source(unwrap.source(point, size), size);
			assert!((round_trip - point).length() < 1e-9, "{point} comes back as {round_trip}");
		}
	}

	#[test]
	fn displacement_maps_move_nothing_at_the_neutral_level() {
		let neutral = (DISPLACEMENT_NEUTRAL_LEVEL / 255.) as f32;
		assert!(displacement_amount([neutral, neutral, neutral, 1.]).abs() < 1e-5);

		// For PSD interop, white moves 127 levels' worth one way and black 128 the other, and a transparent map moves nothing
		assert!((displacement_amount([1., 1., 1., 1.]) - 127. / 128.).abs() < 1e-5);
		assert!((displacement_amount([0., 0., 0., 1.]) + 1.).abs() < 1e-5);
		assert_eq!(displacement_amount([0., 0., 0., 0.]), 0.);

		// A color moves the content by its luminance, as an SVG luminance mask reads it, and a pixel reads from the opposite way
		let red = displacement_amount([1., 0., 0., 1.]);
		assert!((red - (0.2125 * 255. - DISPLACEMENT_NEUTRAL_LEVEL) / DISPLACEMENT_NEUTRAL_LEVEL).abs() < 1e-5);
		assert_eq!(map_displacement([1., 0., 0., 1.], DVec2::new(10., -4.)), DVec2::new(10., -4.) * -red);
	}

	#[test]
	fn angled_displacements_move_lighter_areas_along_the_angle() {
		let displace = |mode, angle| EffectOperation::Displace {
			mode,
			displacement: Graphic::default(),
			angle,
			distance: 10.,
			x_displacement: Graphic::default(),
			y_displacement: Graphic::default(),
			offset: DVec2::new(3., -5.),
			edge_mode: GradientSpread::Clear,
		};
		let movements = |operation: &EffectOperation| operation.displacement_maps().map(|map| map.map(|(_, movement)| movement));

		// At 135°, lighter areas move the content up and to the left in the y-down space
		let [Some(up_left), None] = movements(&displace(DisplaceMode::Angle, 135.)) else {
			panic!("Angle mode reads one map")
		};
		assert!((up_left - DVec2::splat(-10. / std::f64::consts::SQRT_2)).length() < 1e-9);

		// X and Y mode moves the content right by one map and down by the other, ignoring the angle
		assert_eq!(movements(&displace(DisplaceMode::XAndY, 135.)), [Some(DVec2::new(3., 0.)), Some(DVec2::new(0., -5.))]);
	}

	#[test]
	fn ripples_peak_at_their_amplitude() {
		// The longest the waves' directions sum to, each turned either way
		let longest = (0..1 << RIPPLE_WAVES.len())
			.map(|signs: u32| {
				let turned = |(index, &(angle, ..)): (usize, &(f64, f64, f64))| DVec2::from_angle(angle.to_radians()) * if signs >> index & 1 == 1 { 1. } else { -1. };
				RIPPLE_WAVES.iter().enumerate().map(turned).sum::<DVec2>().length()
			})
			.fold(0., f64::max);
		assert!((longest - RIPPLE_PEAK).abs() < 1e-12, "{longest}");
	}

	#[test]
	fn ripples_move_the_content_at_most_their_amplitude() {
		let field = DisplacementField::Ripple { wavelength: 12., amplitude: 3. };
		let displacer = field.displacer(DVec2::ZERO);
		let moved: Vec<f64> = (0..400).map(|index| displacer(DVec2::new(index as f64 * 0.7, index as f64 * 1.3)).length()).collect();

		assert!(moved.iter().all(|&distance| distance <= 3. + 1e-9), "a ripple moves the content past its amplitude");
		assert!(moved.iter().any(|&distance| distance > 1.), "ripples barely move the content");
	}

	#[test]
	fn waves_undulate_across_by_where_points_lie_down() {
		let field = DisplacementField::Wave {
			wave_type: WaveType::Sine,
			total_generators: 1,
			wavelength: [40., 40.],
			amplitude: [5., 5.],
			scale: DVec2::new(1., 0.),
			seed: 3,
		};
		let (_, _, [phase_across, _]) = wave_generator(3, 0, [40., 40.], [5., 5.]);
		let displacer = field.displacer(DVec2::ZERO);

		// Only the vertical position moves a point, across, by the sine of the share of the wavelength it lies down
		for y in [0., 7., 25.] {
			let moved = displacer(DVec2::new(13., y));
			let expected = 5. * (std::f64::consts::TAU * (y / 40. + phase_across as f64)).sin();
			assert!((moved - DVec2::new(expected, 0.)).length() < 1e-5, "{moved} at {y}");
			assert_eq!(displacer(DVec2::new(91., y)), moved);
		}
		assert!(field.reach() >= 5.);
	}

	#[test]
	fn waves_reverse_by_negative_scales_and_amplitudes_and_mirror_by_negative_wavelengths() {
		let wave = |[wavelength_min, wavelength_max]: [f64; 2], [amplitude_min, amplitude_max]: [f64; 2], [horizontal_scale, vertical_scale]: [f64; 2]| EffectOperation::Wave {
			wave_type: WaveType::Sine,
			total_generators: 3,
			wavelength_min,
			wavelength_max,
			amplitude_min,
			amplitude_max,
			horizontal_scale,
			vertical_scale,
			edge_mode: GradientSpread::Clear,
			seed: 7,
		};
		let field = |operation: &EffectOperation| DisplacementField::of(operation).unwrap().0;
		let plain = wave([20., 60.], [2., 6.], [100., 100.]);
		let plain_field = field(&plain);
		let moved = plain_field.displacer(DVec2::ZERO);
		let points = [DVec2::new(13., -4.), DVec2::new(-27.5, 31.), DVec2::new(0.25, 8.)];

		// Scales below 0 reverse the movement each way, and past 100% strengthen it
		let scaled_field = field(&wave([20., 60.], [2., 6.], [-50., 200.]));
		let scaled = scaled_field.displacer(DVec2::ZERO);
		for point in points {
			assert!((scaled(point) - moved(point) * DVec2::new(-0.5, 2.)).length() < 1e-9, "{point}");
		}

		// Negative amplitudes move the content the opposite way, as far
		let opposite = wave([20., 60.], [-2., -6.], [100., 100.]);
		let opposite_field = field(&opposite);
		let reversed = opposite_field.displacer(DVec2::ZERO);
		for point in points {
			assert!((reversed(point) + moved(point)).length() < 1e-9, "{point}");
		}
		assert_eq!(opposite.reach(), plain.reach());

		// Negative wavelengths mirror the undulations through the content's origin
		let mirrored_field = field(&wave([-20., -60.], [2., 6.], [100., 100.]));
		let mirrored = mirrored_field.displacer(DVec2::ZERO);
		for point in points {
			assert!((mirrored(point) - moved(-point)).length() < 1e-9, "{point}");
		}

		// Wavelengths of 0 move nothing
		let flat = wave([0., 0.], [2., 6.], [100., 100.]);
		assert!(flat.changes_nothing());
		assert_eq!(field(&flat).displacer(DVec2::ZERO)(points[0]), DVec2::ZERO);
	}

	#[test]
	fn ripples_of_negative_size_turn_a_half_turn_and_of_no_size_change_nothing() {
		let ripple = |size| EffectOperation::Ripple {
			amount: 150.,
			size,
			edge_mode: GradientSpread::Clear,
		};
		let field = |operation: &EffectOperation| DisplacementField::of(operation).unwrap().0;
		let (plain_field, turned_field) = (field(&ripple(12.)), field(&ripple(-12.)));
		let (moved, turned) = (plain_field.displacer(DVec2::ZERO), turned_field.displacer(DVec2::ZERO));

		// Turned a half turn about the content's origin, a point moves the opposite way to its opposite point
		for point in [DVec2::new(13., -4.), DVec2::new(-27.5, 31.), DVec2::new(0.25, 8.)] {
			assert!((turned(point) + moved(-point)).length() < 1e-9, "{point}");
		}
		assert!(!ripple(-12.).changes_nothing());
		assert_eq!(ripple(-12.).reach(), ripple(12.).reach());
		assert!(ripple(0.).changes_nothing());
	}

	#[test]
	fn fields_keep_their_phases_however_far_the_contents_origin_lies() {
		// Content 2^24 units from its origin, past where single precision tells units apart, measured from the frame's center with phases taking in the origin
		let origin = DVec2::new(-16_777_248., 5.);
		let triangle = DisplacementField::Wave {
			wave_type: WaveType::Triangle,
			total_generators: 2,
			wavelength: [16., 40.],
			amplitude: [8., 8.],
			scale: DVec2::ONE,
			seed: 0,
		};
		let ripple = DisplacementField::Ripple { wavelength: 12., amplitude: 3. };

		// Mirrored by negative wavelengths too
		let mirrored_triangle = DisplacementField::Wave {
			wave_type: WaveType::Triangle,
			total_generators: 2,
			wavelength: [-16., -40.],
			amplitude: [-8., 8.],
			scale: DVec2::ONE,
			seed: 0,
		};
		let mirrored_ripple = DisplacementField::Ripple { wavelength: -12., amplitude: -3. };

		for field in [triangle, ripple, mirrored_triangle, mirrored_ripple] {
			let (from_origin, from_center) = (field.displacer(DVec2::ZERO), field.displacer(origin));
			for local in [DVec2::new(-29.5, 3.), DVec2::new(0.25, -7.), DVec2::new(30., 12.5)] {
				let (expected, moved) = (from_origin(local - origin), from_center(local));
				assert!((moved - expected).length() < 1e-6, "{field:?} moves {local} by {moved} rather than {expected}");
			}
		}
	}

	#[test]
	fn wave_shapes_rise_from_zero_like_a_sine() {
		for wave_type in [WaveType::Sine, WaveType::Triangle, WaveType::Square] {
			let [start, quarter, three_quarters] = [0.001, 0.25, 0.75].map(|cycles| wave_shape(wave_type, cycles));
			assert!((0. ..1.01).contains(&start) && quarter > 0.99 && three_quarters < -0.99, "{wave_type:?}");
		}
		assert!((wave_shape(WaveType::Triangle, 0.125) - 0.5).abs() < 1e-9);

		// For PSD interop, its sine repeats over twice its wavelength, and its triangle reaches half its amplitude
		assert_eq!(wave_lengths_from_psd(WaveType::Sine, 10., 128.), (20., 100.));
		assert_eq!(wave_lengths_from_psd(WaveType::Triangle, 10., 128.), (10., 50.));
	}

	#[test]
	fn edge_mode_wrap_clamp_or_mirror_into_the_frame() {
		let size = DVec2::new(100., 50.);
		let half_pixel = DVec2::splat(0.5);
		let point = DVec2::new(60., -30.);

		assert_eq!(source_within_frame(GradientSpread::Clear, point, size, half_pixel), point);
		assert!((source_within_frame(GradientSpread::Repeat, point, size, half_pixel) - DVec2::new(-40., 20.)).length() < 1e-9);
		assert_eq!(source_within_frame(GradientSpread::Pad, point, size, half_pixel), DVec2::new(49.5, -24.5));
		assert!((source_within_frame(GradientSpread::Reflect, point, size, half_pixel) - DVec2::new(40., -20.)).length() < 1e-9);

		// Past a whole frame beyond a side, the mirrored copy turns back again, and within half a pixel of a side, it reads the edge pixels
		assert!((source_within_frame(GradientSpread::Reflect, DVec2::new(170., 95.), size, half_pixel) - DVec2::new(-30., -5.)).length() < 1e-9);
		assert_eq!(source_within_frame(GradientSpread::Reflect, DVec2::new(50.2, -25.3), size, half_pixel), DVec2::new(49.5, -24.5));
	}

	#[test]
	fn halftone_dots_cover_their_share_of_the_cell() {
		let side = 8. * std::f64::consts::SQRT_2;
		for ink in [0.1, 0.5, 0.75, 0.95] {
			let covered = disc_in_cell_area(halftone_dot_radius(ink, side), side);
			assert!((covered - ink * side * side).abs() < 1e-3, "ink {ink} covers {covered}");
		}

		// Full ink reaches the cell's corners, and none draws no dot
		assert!((halftone_dot_radius(1., side) - 8.).abs() < 1e-9);
		assert_eq!(halftone_dot_radius(0., side), 0.);
	}

	/// For PSD interop, the screen at `angle` of dots up to `radius` across on content `size` across with its origin at its frame's corner, and the lattice cell along both axes of its first dot, half the frame's diagonal from its center.
	fn psd_screen(radius: f64, angle: f64, size: DVec2) -> (HalftoneScreen, i64) {
		let (offset, phase) = halftone_placement_from_psd(size, radius);
		let screen = HalftoneScreen::new(radius, angle, offset, phase / 100., size / 2.);
		(screen, (-(size.length() / 2.) / screen.side - screen.phase).round() as i64)
	}

	#[test]
	fn psd_halftone_dots_sit_on_whole_units_from_the_frame_corner() {
		let size = DVec2::new(50., 30.);
		let (screen, first) = psd_screen(6., 108., size);

		for [column, row] in [[0, 0], [3, 4], [7, 2]] {
			let from_corner = screen.dot_center([first + column, first + row]);
			assert_eq!(from_corner, from_corner.round(), "({column}, {row}) lies at {from_corner}");
		}

		// The lattice starts at the corner of the turned square that bounds the frame, so its first dot lies past the frame, a unit farther out where negative
		let first_dot = screen.dot_center([first; 2]);
		let turn = DVec2::from_angle(108_f64.to_radians());
		let unsnapped = DVec2::new(-turn.x + turn.y, -turn.y - turn.x) * (size.length() / 2.) + size / 2.;
		assert_eq!(
			first_dot,
			unsnapped.map(|coordinate| if coordinate < 0. { (coordinate - 0.5).floor() } else { (coordinate + 0.5).floor() })
		);
	}

	#[test]
	fn halftone_neighborhoods_hold_every_dot_reaching_a_pixel() {
		// Dots from a tenth of a unit to 8 units across, at enough pixels to each unit to print, on content with its origin at its frame's corner.
		// Those under about a unit apart snap together into whole units from lattice points up to a unit and a half away.
		let size = DVec2::splat(4.);
		let framed = |pixels_per_unit: f64| {
			let effect_to_pixels = DAffine2::from_scale(DVec2::splat(pixels_per_unit)) * DAffine2::from_translation(DVec2::splat(2.));
			EffectFrame::new(DAffine2::from_scale(size), effect_to_pixels).unwrap()
		};
		let mut searches = std::collections::HashSet::new();
		for (radius, pixels_per_unit, angle) in [
			(0.05, 40., 0.),
			(0.05, 40., 108.),
			(0.1, 32., 108.),
			(0.25, 12., 30.),
			(0.5, 4., 108.),
			(1., 4., 108.),
			(2., 4., 108.),
			(4., 4., 108.),
		] {
			let frame = framed(pixels_per_unit);
			let (psd, _) = psd_screen(radius, angle, size);

			// Screens placed as PSD places them, and elsewhere
			for screen in [psd, HalftoneScreen::new(radius, angle, DVec2::new(-1.3, 2.7), 0.37, size / 2.)] {
				assert!(screen.prints_dots(&frame), "dots of radius {radius} at {pixels_per_unit} pixels to each unit print");
				let (snaps_together, neighborhood, pixel_reach) = (screen.snaps_together(&frame), screen.neighborhood(&frame), 1. / pixels_per_unit);
				searches.insert(snaps_together);

				// Pixels over the frame and 2 units past each side, against the dots of all the lattice cells that could reach them
				let far = ((HALFTONE_SNAP_REACH + radius + pixel_reach) / screen.side).ceil() as i64 + 2;
				for (x, y) in (0..32).flat_map(|y| (0..32).map(move |x| (x, y))) {
					let point = DVec2::new(x as f64, y as f64) * 0.2513 - 2. + pixel_reach / 2.;
					let nearest = screen.table_cell_at(point, snaps_together);
					let [column, row] = screen.cell_at(point);

					let mut stacked = std::collections::HashMap::<[i64; 2], u32>::new();
					let mut reached = std::collections::HashSet::new();
					for cell in (-far..=far).flat_map(|row_offset| (-far..=far).map(move |column_offset| [column + column_offset, row + row_offset])) {
						let center = screen.dot_center(cell);
						let unit = center.to_array().map(|unit| unit as i64);
						*stacked.entry(unit).or_default() += 1;

						if center.distance(point) >= radius + pixel_reach {
							continue;
						}
						reached.insert(unit);
						let table_cell = if snaps_together { unit } else { cell };
						assert!(
							(0..2).all(|axis| (table_cell[axis] - nearest[axis]).abs() <= neighborhood),
							"a dot of radius {radius} at {center} reaches the pixel at {point} from {table_cell:?}, past the {neighborhood} cells around {nearest:?}"
						);
					}

					// Each whole unit with dots reaching the pixel stands for as many as snap to it, all of which lie in the window
					for unit in reached.into_iter().filter(|_| snaps_together) {
						assert_eq!(screen.dots_snapping_to(unit), stacked[&unit], "at radius {radius}, the dots snapping to {unit:?}");
					}
				}
			}
		}
		assert_eq!(searches.len(), 2, "the dots are found from whole units and from lattice cells");

		// 98 dots of radius 0.05 snap to the unit at (-1, 1) from the frame's corner, under a fiftieth of a unit from a pixel past its side
		let (screen, _) = psd_screen(0.05, 0., size);
		let point = DVec2::new(-0.9875, 1.0125);
		assert_eq!(screen.table_cell_at(point, screen.snaps_together(&framed(40.))), [-1, 1]);
		assert_eq!(screen.dots_snapping_to([-1, 1]), 98);
	}

	#[test]
	fn halftones_print_their_tone_where_a_skew_brings_their_lattice_under_two_pixels_apart() {
		let size = DVec2::new(40., 30.);
		let placement = DAffine2::from_translation(DVec2::splat(2.)) * DAffine2::from_scale(size);
		let screen = HalftoneScreen::new(0.85, 45., DVec2::ZERO, 0., DVec2::ZERO);

		// At 2 pixels to each unit, lattice points 1.2 units apart lie 2.4 pixels apart
		let unskewed = EffectFrame::new(placement, DAffine2::from_scale(DVec2::splat(2.))).unwrap();
		assert!(screen.prints_dots(&unskewed));

		// Skewed by 45°, each side still spans at least 2 pixels per unit, but the lattice points lie 1.7 pixels apart along one of its axes
		let skewed = EffectFrame::new(placement, DAffine2::from_cols_array(&[2., 0., 2., 2., 0., 0.])).unwrap();
		assert!(!screen.prints_dots(&skewed));
	}

	#[test]
	fn halftone_dots_far_from_the_frame_corner_snap_alike_in_single_precision() {
		use glam::Vec2;

		// A frame 8001 across, where single precision places a dot to within a thousandth of a unit, too coarsely to tell which side of a tie it lies on
		let size = DVec2::splat(8001.);
		let (screen, first) = psd_screen(8., 108., size);
		let [first_fractions, step] = [screen.snap_fractions_at([first; 2]), screen.snap_fractions()[1]];
		let (side, turn, first_point) = (screen.side as f32, screen.turn.as_vec2(), screen.lattice_point([first; 2]).as_vec2());
		let snap = |coordinate: f64| if coordinate < 0. { (coordinate - 0.5).floor() } else { (coordinate + 0.5).floor() };

		let (anchor, count) = (size.length() / 2., (size.length() / screen.side) as i64);
		for (i, j) in (0..count).flat_map(|j| (0..count).map(move |i| (i, j))) {
			let center = screen.dot_center([first + i, first + j]);

			// The steps a shader takes from the first dot, placing this one in single precision and finding its fraction of a unit in integers
			let along = Vec2::new(i as f32 * side, j as f32 * side);
			let from_corner = first_point + Vec2::new(along.x * turn.x - along.y * turn.y, along.x * turn.y + along.y * turn.x) + HALFTONE_SNAP_NUDGE as f32;
			let (column, row) = (i as u32, j as u32);
			let fractions = [
				first_fractions[0].wrapping_add(column.wrapping_mul(step[0])).wrapping_sub(row.wrapping_mul(step[1])),
				first_fractions[1].wrapping_add(column.wrapping_mul(step[1])).wrapping_add(row.wrapping_mul(step[0])),
			];
			let snapped = [0, 1].map(|axis| {
				let whole = (from_corner[axis] - fractions[axis] as f32 / SNAP_FRACTIONS_PER_UNIT as f32).round();
				let past_half = if fractions[axis] >= 1 << 31 { 1. } else { 0. };
				(if whole < 0. { whole + past_half - 1. } else { whole + past_half }) as f64
			});
			assert_eq!(DVec2::from_array(snapped), center, "cell ({i}, {j})");

			// Away from a tie, that's the whole unit the dot lies nearest, where PSD places it
			let (u, v) = (-anchor + i as f64 * screen.side, -anchor + j as f64 * screen.side);
			let exact = DVec2::new(u * screen.turn.x - v * screen.turn.y, u * screen.turn.y + v * screen.turn.x) + size / 2. + HALFTONE_SNAP_NUDGE;
			for axis in 0..2 {
				let from_tie = (exact[axis] - exact[axis].floor() - 0.5).abs();
				assert!(center[axis] == snap(exact[axis]) || from_tie < 1e-5, "cell ({i}, {j}) at {exact} snaps to {center}");
			}
		}
	}

	#[test]
	fn halftone_dots_hundreds_of_millions_of_cells_from_their_offset_snap_to_the_whole_unit_nearest_them() {
		// Dots of radius 3 over content around the content's origin, on a screen turned about a point 10^9 units away along both axes
		let screen = HalftoneScreen::new(3., 108., DVec2::splat(-1e9), 0., DVec2::ZERO);
		let snap = |coordinate: f64| if coordinate < 0. { (coordinate - 0.5).floor() } else { (coordinate + 0.5).floor() };

		// Away from a tie, each dot over the content sits on the whole unit its lattice point lies nearest, or a unit farther out where that's negative
		let [column, row] = screen.cell_at(DVec2::ZERO);
		for cell in (-10..=10).flat_map(|row_offset| (-10..=10).map(move |column_offset| [column + column_offset, row + row_offset])) {
			let (exact, center) = (screen.lattice_point(cell) + HALFTONE_SNAP_NUDGE, screen.dot_center(cell));
			for axis in 0..2 {
				let from_tie = (exact[axis] - exact[axis].floor() - 0.5).abs();
				assert!(center[axis] == snap(exact[axis]) || from_tie < 1e-5, "cell {cell:?} at {exact} snaps to {center}");
			}
		}
		assert_eq!(screen.dot_center([151_330_164, -297_002_178]), DVec2::new(17., -7.), "the dot at (16.58, -6.12)");
	}

	#[test]
	fn psd_halftone_angles_turn_a_little_farther() {
		assert!((halftone_angle_from_psd(90) - 90.0142).abs() < 1e-4);
		assert_eq!(halftone_angle_from_psd(0), 0.);
	}

	/// A frame 600 units square with sides along (1, 0) and (cos 30°, sin 30°), so its cells and squares reach farther across than their diagonals are long.
	fn skewed_frame() -> (DAffine2, EffectFrame) {
		let placement = DAffine2::from_cols(DVec2::new(600., 0.), DVec2::from_angle(30_f64.to_radians()) * 600., DVec2::splat(100.));
		(placement, EffectFrame::new(placement, DAffine2::IDENTITY).unwrap())
	}

	#[test]
	fn pixelates_on_skewed_frames_read_the_whole_cell_around_each_point_in_view() {
		let (_, frame) = skewed_frame();
		let (to_pixels, half, cell_size) = (frame.local_to_pixels(), frame.size / 2., 150.);

		// Cells from the frame's corner, as PSD's Mosaic places them
		let effects = Effects::from_operations([EffectOperation::Pixelate {
			cell_size,
			offset: -half - frame.origin,
		}]);

		// A point in view just inside a corner of its cell, which reaches the cell's opposite corner 280 pixels across
		for cell in [DVec2::ZERO, DVec2::ONE, DVec2::new(2., 1.)] {
			let corner = cell * cell_size - half;
			let point = to_pixels.transform_point2(corner + 0.5);
			let [min, max] = effects.source_region([point, point], Some(&frame), DAffine2::IDENTITY).unwrap();
			for offset in [DVec2::X, DVec2::Y, DVec2::ONE] {
				let reached = to_pixels.transform_point2(corner + offset * cell_size);
				assert!(
					reached.cmpge(min).all() && reached.cmple(max).all(),
					"{point} reads from {min} to {max}, not its cell's corner at {reached}"
				);
			}
		}
	}

	#[test]
	fn color_halftones_on_skewed_frames_read_the_square_of_each_dot_reaching_a_point_in_view() {
		let (_, frame) = skewed_frame();
		let (to_local, to_pixels) = (frame.pixels_to_local(), frame.local_to_pixels());
		let pixel_reach = (to_local.matrix2.x_axis.length() + to_local.matrix2.y_axis.length()) / 2.;
		let radius = 40.;

		for angle in [0., 45., 108.] {
			let halftone = EffectOperation::ColorHalftone {
				radius,
				red_angle: angle,
				green_angle: angle,
				blue_angle: angle,
				offset: DVec2::new(30., -70.),
				phase: 40.,
			};
			let [screen, ..] = HalftoneScreen::of(&halftone, &frame).unwrap();
			let effects = Effects::from_operations([halftone]);

			// Points across the middle of the frame, each against the squares of the dots near enough to ink it
			for (x, y) in (0..12).flat_map(|y| (0..12).map(move |x| (x, y))) {
				let point = DVec2::new(400. + 20. * x as f64, 220. + 10. * y as f64);
				let [min, max] = effects.source_region([point, point], Some(&frame), DAffine2::IDENTITY).unwrap();
				let local = to_local.transform_point2(point);
				let [column, row] = screen.cell_at(local - frame.origin);
				for cell in (-2..=2).flat_map(|row_offset| (-2..=2).map(move |column_offset| [column + column_offset, row + row_offset])) {
					let center = screen.dot_center(cell) + frame.origin;
					if center.distance(local) >= radius + pixel_reach {
						continue;
					}
					for offset in [DVec2::new(-1., -1.), DVec2::new(1., -1.), DVec2::new(-1., 1.), DVec2::ONE] {
						let reached = to_pixels.transform_point2(center + offset * radius);
						assert!(
							reached.cmpge(min).all() && reached.cmple(max).all(),
							"at {angle} degrees, {point} reads from {min} to {max}, not its dot's square at {reached}"
						);
					}
				}
			}
		}
	}

	#[test]
	fn pixelates_on_skewed_frames_reach_a_whole_cell_past_what_earlier_effects_paint() {
		let (placement, _) = skewed_frame();
		let shadow = EffectOperation::DropShadow {
			color: core_types::Color::BLACK,
			blend_mode: Default::default(),
			angle: 0.,
			distance: 0.,
			spread: 0.,
			size: 10.,
			contour: Default::default(),
			knockout: true,
		};
		let pixelate = EffectOperation::Pixelate { cell_size: 50., offset: DVec2::ZERO };

		// The cell holding the shadow's farthest paint spans 50 units along each side, so 93.3 across and 25 down past it
		let bounds = local_bounds([DVec2::ZERO, DVec2::ONE], placement);
		let reach = |operations: Vec<EffectOperation>| Effects::from_operations(operations).reach_around(DAffine2::IDENTITY, bounds, 0.);
		let (shadowed, pixelated) = (reach(vec![shadow.clone()]), reach(vec![shadow, pixelate]));
		let cell = 50. * DVec2::new(1. + 30_f64.to_radians().cos(), 30_f64.to_radians().sin());
		assert!((pixelated - shadowed).cmpge(cell - 1e-9).all(), "the cells reach {} past the shadow, not {cell}", pixelated - shadowed);
	}
}
