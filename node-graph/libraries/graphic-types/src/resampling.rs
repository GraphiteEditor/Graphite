//! Effects that resample the content from elsewhere than nearby, like blurs along lines and arcs and warps within frames of reference, measured in the effect space:
//! document lengths from the content's origin, along the document's axes.

use crate::Graphic;
use crate::effects::{EffectOperation, Effects};
use crate::filters::pcg3d;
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

/// Whether a transform collapses the plane onto a line or a point, leaving nothing to act within.
pub fn collapses(transform: &DAffine2) -> bool {
	!transform.matrix2.determinant().is_normal()
}

/// The least and most a linear map stretches a length, its singular values.
pub fn stretches(linear_map: DMat2) -> (f64, f64) {
	let sum_of_squares = linear_map.x_axis.length_squared() + linear_map.y_axis.length_squared();
	let determinant = linear_map.determinant();
	let spread = (sum_of_squares * sum_of_squares - 4. * determinant * determinant).max(0.).sqrt();
	let most = ((sum_of_squares + spread) / 2.).sqrt();

	// The least is the area scale over the most, since subtracting nearly equal values could round it to zero
	let least = if most > 0. { determinant.abs() / most } else { 0. };
	(least, most)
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
}

/// The most samples a motion blur's box averages along its line at each pixel, past which its samples spread out evenly to cover it.
pub const MAX_MOTION_BLUR_SAMPLES: f64 = 1024.;

/// For PSD interop, a motion blur shears the image so its line runs along whichever axis it's closer to (the major axis), averages a box along that axis, and shears back.
/// Each shear interpolates across the minor axis with the Keys cubic, measured from the content's origin, which for an image is the corner PSD measures from.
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
}

/// Whether `vector` lies nearer the y axis than the x axis, or `None` along a diagonal, to within rounding.
fn nearer_y_axis(vector: DVec2) -> Option<bool> {
	let (x, y) = (vector.x.abs(), vector.y.abs());
	((x - y).abs() > x.max(y) * 1e-9).then_some(y > x)
}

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

	/// How far past the content the warp can paint in the effect space, on top of what's `painted` past the `corners` of its bounds there (in order around them), given the `transform` placing its frame there.
	/// Unwrapping paints across the frame, a cylinder across its band along the rows through what's painted, and the others within its ellipse, bounded by a polygon around it.
	pub fn reach_around(&self, transform: DAffine2, corners: [DVec2; 4], painted: f64) -> f64 {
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

/// The corners of a parallelogram as [`EffectOperation::reach_around`] takes them (its first, then those along its first side and its second, then the opposite one), in order around it.
pub fn corners_in_order([first, along_x, along_y, opposite]: [DVec2; 4]) -> [DVec2; 4] {
	[first, along_x, opposite, along_y]
}

impl RadialBlur {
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

impl Effects {
	/// The region, in pixels, that the content has to be rendered over so the effects can produce the `visible` part of their result (in pixels), if any of them reads from beyond its reach,
	/// as a radial blur reads along its arcs and lines, a warp within its own frame, and a displacement across the content's `frame`. `effect_to_pixels` maps the effect space into the pixels.
	/// The stages before each effect may need different regions, all of which the result covers, since the effects' passes share one image.
	pub fn source_region(&self, visible: [DVec2; 2], frame: Option<&EffectFrame>, effect_to_pixels: DAffine2) -> Option<[DVec2; 2]> {
		let operations: Vec<EffectOperation> = self.operations().filter(|operation| !operation.changes_nothing()).collect();
		if !operations.iter().any(|operation| operation.reads_beyond_reach(frame.is_some())) {
			return None;
		}

		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt();
		let spans = DVec2::new(effect_to_pixels.matrix2.row(0).length(), effect_to_pixels.matrix2.row(1).length());

		// Folded backward from the visible result, each effect needing what it reads to produce the region the next one needs
		let mut region = visible;
		let mut covered = visible;
		for operation in operations.iter().rev() {
			region = match operation {
				EffectOperation::RadialBlur { method, amount, transform, .. } => RadialBlur::new(*method, *amount, *transform).source(region, effect_to_pixels, pixels_per_length),
				_ if let Some((warp, transform)) = FrameWarp::of(operation) => match warp_frame(transform, effect_to_pixels) {
					Some(square) => warp.source_region(region, &square),
					None => region,
				},
				_ if let Some((warp, transform)) = warp_of(operation) => match warp_frame(transform, effect_to_pixels) {
					Some(square) => warp_source_region(&warp.mesh(square.size), &square, region),
					None => region,
				},
				_ if let Some(frame) = frame.filter(|_| operation.reads_across_frame()) => operation.source_across_frame(region, frame, pixels_per_length),
				_ => {
					let reach = operation.reach() * spans;
					[region[0] - reach, region[1] + reach]
				}
			};
			covered = union(covered, region);
		}

		Some(covered)
	}

	/// Whether any of the effects takes the content's frame, which is costly to find for a stroked shape or a group.
	pub fn any_takes_frame(&self) -> bool {
		self.operations().any(|operation| operation.takes_frame())
	}

	/// Whether any of the effects can paint anywhere in the content's frame, past the content's own bounds.
	pub fn paint_across_frame(&self) -> bool {
		self.operations().any(|operation| !operation.changes_nothing() && operation.paints_across_frame())
	}
}

impl EffectOperation {
	/// Whether this is a warp acting within the frame its own transform places (see [`warp_frame`]), like a twirl or a Warp.
	pub fn is_warp(&self) -> bool {
		FrameWarp::of(self).is_some() || warp_of(self).is_some()
	}

	/// Whether this operation reads from beyond its reach, as a radial blur reads along its arcs and lines, a warp within its own frame, and, for content `with_frame`, a displacement across it.
	pub fn reads_beyond_reach(&self, with_frame: bool) -> bool {
		matches!(self, EffectOperation::RadialBlur { .. }) || self.is_warp() || (with_frame && self.reads_across_frame())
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

/// A hash's top 24 bits as a fraction from 0 to 1, which an f32 holds exactly.
pub fn hash_fraction(hash: u32) -> f32 {
	(hash >> 8) as f32 / (1_u32 << 24) as f32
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

impl EffectOperation {
	/// Whether this operation reads from anywhere in the content's frame, rather than only within its reach around each point.
	pub fn reads_across_frame(&self) -> bool {
		match self {
			Self::Ripple { edge_mode, .. } | Self::Wave { edge_mode, .. } | Self::Displace { edge_mode, .. } => confines_to_frame(*edge_mode),
			Self::Pixelate { .. } | Self::ColorHalftone { .. } => true,
			_ => false,
		}
	}

	/// Whether this operation can paint anywhere in the content's frame, like a displacement moving content into corners of the frame that a turned item's own bounds leave out.
	pub fn paints_across_frame(&self) -> bool {
		matches!(self, Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } | Self::Pixelate { .. })
	}

	/// Whether this operation takes the content's frame, which displacements and lattices measure from, unless it changes nothing.
	pub fn takes_frame(&self) -> bool {
		matches!(
			self,
			Self::Ripple { .. } | Self::Wave { .. } | Self::Displace { .. } | Self::Pixelate { .. } | Self::ColorHalftone { .. }
		) && !self.changes_nothing()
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
	pub fn displacement_reach(&self) -> f64 {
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

/// About how many texels long a Warp's cells are, which each texel searches for the parameters the patch carries onto it from their middles, short enough for Newton's method to converge there, unless the grid reaches its most cells.
pub const WARP_CELL_TEXELS: f64 = 32.;

/// The most cells across or down a Warp's grid, which bounds how many each texel searches.
pub const MAX_WARP_CELLS: u32 = 16;

/// How far past where the patch carries a Warp's square its fringe reaches, in pixels, reading the content at the square's sides and corners:
/// past a corner, a pixel along each side, as many times as far as the miter limit allows, at most.
const WARP_FRINGE_PIXELS: f64 = 2. * WARP_MITER_LIMIT;

/// How many times sharper than the square's own a corner of a Warp's patch may be for its fringe to miter past the corner, which reaches as many times as far past it at most.
pub const WARP_MITER_LIMIT: f64 = 2.;

/// The most cells the search for what a Warp reads looks at.
const WARP_SOURCE_CELLS: usize = 16_384;

/// A Warp's patch carried into the pixels of its square, cut into a grid of cells, each with the bounds of its control points grown by the fringe its edge fades across.
#[derive(Clone, Debug, PartialEq)]
pub struct WarpGrid {
	/// The patch in pixels, over the square's parameters (s, t).
	pub patch: WarpMesh,
	/// How many cells across and down the grid spans.
	pub cells: [u32; 2],
	/// The bounds of each cell's control points in pixels, row by row, grown by the fringe.
	pub bounds: Vec<[DVec2; 2]>,
	/// The bounds of the whole patch's control points, grown by the fringe.
	pub hull: [DVec2; 2],
}

impl WarpGrid {
	/// The grid of the `mesh` (as fractions of the `square`) in the pixels the square is placed in.
	pub fn new(mesh: &WarpMesh, square: &EffectFrame) -> Option<Self> {
		let patch = mesh.transformed(square.to_pixels);
		if !patch.0.iter().flatten().all(|point| point.is_finite()) {
			return None;
		}

		// Cells short enough along each parameter for the longest its tangent grows over the patch
		let lengths = patch.tangent_bounds();
		let count = |length: f64| (length / WARP_CELL_TEXELS).ceil().clamp(1., MAX_WARP_CELLS as f64) as u32;
		let cells = [count(lengths.x), count(lengths.y)];

		let size = DVec2::new(cells[0] as f64, cells[1] as f64).recip();
		let grow = |[min, max]: [DVec2; 2]| [min - WARP_FRINGE_PIXELS, max + WARP_FRINGE_PIXELS];
		let bounds = (0..cells[0] * cells[1])
			.map(|index| {
				let start = DVec2::new((index % cells[0]) as f64, (index / cells[0]) as f64) * size;
				grow(patch.over(start, start + size).hull_bounds())
			})
			.collect();
		Some(Self {
			hull: grow(patch.hull_bounds()),
			patch,
			cells,
			bounds,
		})
	}
}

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

/// How far past the parallelogram with these `corners` (the content's bounds in the effect space, in order around them) the `warp` paints within the square its `transform` places there.
/// It paints within the patch over the square, so within the control points of the patch over each of many cells, and its edge fades past it by at most the fade, or past a corner, as many times as the miter limit allows. O(cells).
pub fn warp_reach_around(warp: &Warp, transform: DAffine2, corners: [DVec2; 4]) -> f64 {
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

/// The most pixels a pixelation averages for one of its cells or dots, past which it samples them evenly spread, so a vast cell at a deep zoom stays affordable.
pub const MAX_AVERAGED_PIXELS: f64 = 65_536.;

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

/// The least spacing of halftone dots in the effect space, below which they print their tone.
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
}

impl HalftoneScreen {
	/// The screen of dots up to `radius` across for a channel at `angle` (in degrees clockwise, with the local space's y axis pointing down), turned about `offset`, with its points the `phase` share of their spacing past it along both of its axes.
	pub fn new(radius: f64, angle: f64, offset: DVec2, phase: f64) -> Self {
		Self {
			side: radius * std::f64::consts::SQRT_2,
			turn: DVec2::from_angle(angle.to_radians()),
			offset,
			phase,
		}
	}

	/// The screens of the red, green, and blue channels, if the operation is a color halftone.
	pub fn of(operation: &EffectOperation) -> Option<[Self; 3]> {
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
		Some([red_angle, green_angle, blue_angle].map(|angle| Self::new(radius, angle, offset, phase / 100.)))
	}

	/// Whether the dots print in the pixels of the `frame`, rather than the tone they'd average to.
	/// They print where they lie far enough apart on screen to ink, and few enough cells around each pixel hold those reaching it.
	pub fn prints_dots(&self, frame: &EffectFrame) -> bool {
		// The closest any two lattice points can lie on screen, at any turn of the lattice and skew of the frame
		let (least_stretch, _) = stretches(frame.local_to_pixels().matrix2);
		let pitch = self.side * least_stretch;
		pitch >= MIN_HALFTONE_PITCH && self.side >= MIN_HALFTONE_SPACING && self.neighborhood(frame) <= MAX_HALFTONE_NEIGHBORHOOD
	}

	/// How many lattice cells past the one nearest a pixel's center along the lattice's axes can hold a dot reaching the pixel, given the pixels of the `frame`.
	/// A dot snaps away from its lattice point to a whole unit, then reaches as far as its largest radius, and the pixel's subsamples reach as far as a pixel around its center.
	pub fn neighborhood(&self, frame: &EffectFrame) -> i64 {
		let pixels_to_local = frame.pixels_to_local().matrix2;
		let pixel_reach = (pixels_to_local.x_axis.length() + pixels_to_local.y_axis.length()) / 2.;

		// The cell `n` past the nearest along an axis lies at least `n - 0.5` of them from the pixel's center
		let cells = (HALFTONE_SNAP_REACH + pixel_reach) / self.side + std::f64::consts::FRAC_1_SQRT_2 - 0.5;
		cells.ceil().max(1.) as i64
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

	/// The center of the dot of lattice `cell`, from the content's origin, on the whole unit that for PSD interop is the nearest one (a unit farther out where that's negative).
	pub fn dot_center(&self, cell: [i64; 2]) -> DVec2 {
		let nudged = self.lattice_point(cell) + HALFTONE_SNAP_NUDGE;
		nudged.map(|coordinate| {
			let whole = coordinate.floor();
			let past_half = if coordinate - whole >= 0.5 { 1. } else { 0. };
			if whole < 0. { whole + past_half - 1. } else { whole + past_half }
		})
	}

	/// The first lattice cell that the pixels of an image `width` by `height` in the `frame` may lie nearest, and how many cells across and down from it they span,
	/// with one more around each side than a pixel looks through past its nearest (see [`Self::neighborhood`]).
	pub fn cells(&self, width: f64, height: f64, frame: &EffectFrame) -> ([i64; 2], [usize; 2]) {
		let to_local = frame.pixels_to_local();
		let corners = [DVec2::ZERO, DVec2::new(width, 0.), DVec2::new(0., height), DVec2::new(width, height)];
		let cells = corners.map(|corner| self.cell_at(to_local.transform_point2(corner) - frame.origin));
		let margin = self.neighborhood(frame).saturating_add(1);

		let first = [0, 1].map(|axis| cells.iter().map(|cell| cell[axis]).min().unwrap_or_default().saturating_sub(margin));
		let last = [0, 1].map(|axis| cells.iter().map(|cell| cell[axis]).max().unwrap_or_default().saturating_add(margin));
		(
			first,
			[0, 1].map(|axis| usize::try_from(last[axis].saturating_sub(first[axis]).saturating_add(1)).unwrap_or(usize::MAX)),
		)
	}
}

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

/// The most cells a pixelation's tables hold, past which Pixelate leaves the content as it is and a halftone prints its tone, since they'd far outnumber the pixels.
pub const MAX_PIXELATION_TABLE_CELLS: usize = 4_194_304;

/// The first Pixelate cell of `cell_size` with a corner at `offset` (from the content's origin) that the pixels of an image `width` by `height` in the `frame` may lie in, past it or within it, and how many cells across and down from it they span.
pub fn pixelate_cells(cell_size: f64, offset: DVec2, width: f64, height: f64, frame: &EffectFrame) -> ([i64; 2], [usize; 2]) {
	let to_local = frame.pixels_to_local();
	let corners = [DVec2::ZERO, DVec2::new(width, 0.), DVec2::new(0., height), DVec2::new(width, height)];
	let cells = corners.map(|corner| ((to_local.transform_point2(corner) - frame.origin - offset) / cell_size).floor());

	let first = cells.into_iter().reduce(DVec2::min).unwrap_or_default() - 1.;
	let last = cells.into_iter().reduce(DVec2::max).unwrap_or_default() + 1.;
	let count = (last - first + 1.).max(DVec2::ONE);
	if !(first.is_finite() && count.is_finite()) || count.x * count.y > MAX_PIXELATION_TABLE_CELLS as f64 {
		return ([0; 2], [usize::MAX; 2]);
	}
	([first.x as i64, first.y as i64], [count.x as usize, count.y as usize])
}

impl EffectOperation {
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
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn motion_blurs_run_along_the_axis_nearest_their_line_and_lean_alike_either_way() {
		// A line 10 long at 30 degrees runs along x, rising 0.577 across y for each pixel, and the opposite angle shears the same way
		let shear = MotionBlurShear::new(30., 10., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert!(!shear.vertical && (shear.slope + 30_f64.to_radians().tan()).abs() < 1e-9);
		assert!((MotionBlurShear::new(210., 10., DMat2::IDENTITY, DVec2::ZERO).unwrap().slope - shear.slope).abs() < 1e-12);

		// Steeper than a diagonal, it runs along y, and a negative distance smears like a positive one
		let steep = MotionBlurShear::new(80., -10., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert!(steep.vertical);

		// The box spans a pixel more than the line, centered at even lengths and leaning half a pixel at odd ones
		let even = MotionBlurShear::new(0., 4., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert_eq!(even.box_span(), [-2.5, 2.5]);
		let odd = MotionBlurShear::new(0., 3., DMat2::IDENTITY, DVec2::ZERO).unwrap();
		assert_eq!(odd.box_span(), [-1.5, 2.5]);

		// No line changes nothing
		assert!(MotionBlurShear::new(0., 0., DMat2::IDENTITY, DVec2::ZERO).is_none());
	}

	#[test]
	fn radial_blurs_reach_farther_from_content_lying_farther_from_their_center() {
		let square = |center: DVec2| [DVec2::new(-1., -1.), DVec2::new(1., -1.), DVec2::new(-1., 1.), DVec2::new(1., 1.)].map(|corner| center + corner);
		let spin = RadialBlur::new(RadialBlurMethod::Spin, 90., DAffine2::IDENTITY);
		let near = spin.reach_around(square(DVec2::new(10., 0.)), 0.);
		let far = spin.reach_around(square(DVec2::new(100., 0.)), 0.);
		assert!(far > 9. * near && near > 0., "{near} then {far}");

		// A quarter turn carries a point 100 away along a chord of length 100√2 at most, half of it each way
		let reach = spin.reach_around([DVec2::new(100., 0.); 4], 0.);
		assert!((reach - 2. * 100. * (std::f64::consts::FRAC_PI_8).sin()).abs() < 1e-9, "{reach}");

		// A zoom of 10 spans a twentieth of each distance, half of it outward
		let zoom = RadialBlur::new(RadialBlurMethod::Zoom, 10., DAffine2::IDENTITY);
		assert!((zoom.reach_around([DVec2::new(100., 0.); 4], 0.) - 100. * 0.025 / 0.975).abs() < 1e-9);
	}

	/// The corners of the box from `min` to `max` as [`Effects::reach_around`] takes them.
	fn box_corners([min, max]: [DVec2; 2]) -> [DVec2; 4] {
		[min, DVec2::new(max.x, min.y), DVec2::new(min.x, max.y), max]
	}

	#[test]
	fn warps_reach_as_far_as_their_ellipse_or_square_lies_past_the_content() {
		let reach = |operation: EffectOperation| Effects::from_operations([operation]).reach_around(box_corners([DVec2::ZERO, DVec2::splat(100.)]));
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
			assert_eq!(polar.reach_around(box_corners(visible)), 0.);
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

		for transform in [upright, slanted] {
			for warp in folding_warps(transform) {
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
	fn frames_map_their_local_space_from_the_middle() {
		// A frame 40 by 20 at (10, 30) in the effect space, on pixels at twice the scale
		let placement = DAffine2::from_translation(DVec2::new(10., 30.)) * DAffine2::from_scale(DVec2::new(40., 20.));
		let frame = EffectFrame::new(placement, DAffine2::from_scale(DVec2::splat(2.))).unwrap();
		assert_eq!(frame.size, DVec2::new(40., 20.));
		assert_eq!(frame.local_to_pixels().transform_point2(DVec2::ZERO), DVec2::new(60., 80.));
		assert_eq!(frame.pixels_to_local().transform_point2(DVec2::new(20., 60.)), DVec2::new(-20., -10.));
		assert_eq!(frame.half_pixel(), DVec2::splat(0.25));

		// The content's origin lies left of and above the frame's middle
		assert_eq!(frame.origin, DVec2::new(-30., -40.));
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
			let corners = [DVec2::ZERO, DVec2::X, DVec2::Y, DVec2::ONE].map(|corner| placement.transform_point2(corner));
			let reach = Effects::from_operations([operation.clone()]).reach_around(corners);

			let actual = farthest(&operation, corners_in_order(corners));
			assert!(actual <= reach + 1e-9, "{style:?} at {bend} reaches {actual}, past the reach of {reach}");
			assert!(reach <= 1.15 * actual + 3., "{style:?} at {bend} reaches {actual}, far short of the reach of {reach}");
		}

		// The identity places a square 1 across at the content's corner, and a transform collapsing it onto a line paints nothing, clearing everything
		let reach = |operation: EffectOperation| Effects::from_operations([operation]).reach_around(box_corners([DVec2::ZERO, DVec2::splat(100.)]));
		let identity = reach(warp_effect(Arc, 50., DAffine2::IDENTITY));
		assert!(identity < 8., "the square 1 across reaches {identity}");
		let collapsed = warp_effect(Arc, 50., DAffine2::from_scale(DVec2::new(100., 0.)));
		assert!(!collapsed.changes_nothing() && reach(collapsed) == 0.);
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
	fn warp_grids_hold_the_patch_within_their_cells_bounds() {
		use crate::warp::{Warp, WarpStyle};

		let square = warp_frame(DAffine2::from_translation(DVec2::new(200., 150.)) * DAffine2::from_scale(DVec2::new(200., 100.)), DAffine2::IDENTITY).unwrap();
		let warp = Warp {
			style: WarpStyle::Twist,
			bend: 0.8,
			horizontal_distortion: 0.3,
			vertical_distortion: -0.2,
			vertical: false,
		};
		let grid = WarpGrid::new(&warp.mesh(square.size), &square).unwrap();
		assert!(grid.cells.iter().all(|&cells| (1..=MAX_WARP_CELLS).contains(&cells)));

		// Each point of the patch lies within the bounds of the cell holding its parameters
		for index in 0..=40 * 40 {
			let st = DVec2::new((index % 41) as f64, (index / 41) as f64) / 40.;
			let cell = (st * DVec2::new(grid.cells[0] as f64, grid.cells[1] as f64))
				.floor()
				.min(DVec2::new(grid.cells[0] as f64 - 1., grid.cells[1] as f64 - 1.));
			let [min, max] = grid.bounds[cell.y as usize * grid.cells[0] as usize + cell.x as usize];
			let point = grid.patch.point(st);
			assert!(point.cmpge(min).all() && point.cmple(max).all(), "{st} lands at {point}, outside its cell's bounds from {min} to {max}");
		}
	}

	#[test]
	fn halftone_dots_cover_their_share_of_the_cell() {
		let side = 8. * std::f64::consts::SQRT_2;
		for ink in [0.1, 0.5, 0.75, 0.95] {
			let covered = disc_in_cell_area(halftone_dot_radius(ink, side), side);
			assert!((covered - ink * side * side).abs() < 1e-3, "ink {ink} covers {covered}");
		}

		// Full ink reaches the cell corners, and none draws no dot
		assert!((halftone_dot_radius(1., side) - 8.).abs() < 1e-9);
		assert_eq!(halftone_dot_radius(0., side), 0.);
	}

	#[test]
	fn psd_halftone_angles_turn_a_little_farther() {
		assert!((halftone_angle_from_psd(90) - 90.0142).abs() < 1e-4);
		assert_eq!(halftone_angle_from_psd(0), 0.);
	}

	#[test]
	fn halftone_dots_snap_to_the_nearest_whole_unit_and_one_farther_out_where_negative() {
		let screen = HalftoneScreen::new(4., 0., DVec2::new(10.4, -10.4), 0.);
		assert_eq!(screen.dot_center([0, 0]), DVec2::new(10., -11.));
		assert_eq!(screen.cell_at(screen.lattice_point([3, -2])), [3, -2]);
	}

	#[test]
	fn pixelate_cells_span_the_image_with_a_cell_to_spare_each_way() {
		let frame = EffectFrame::new(DAffine2::from_scale(DVec2::splat(100.)), DAffine2::IDENTITY).unwrap();
		let (first, count) = pixelate_cells(10., DVec2::ZERO, 100., 100., &frame);
		assert_eq!((first, count), ([-1, -1], [13, 13]));

		// Cells too small for the table leave the content as it is
		assert_eq!(pixelate_cells(1e-3, DVec2::ZERO, 100., 100., &frame).1, [usize::MAX; 2]);
	}
}
