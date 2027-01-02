//! Constructors for the primitive shapes used by the vector generator nodes.
//!
//! Anchor order and winding direction are load-bearing, since fills rely on every generator agreeing.

mod heart;

use crate::vector::misc::{ArcType, SpiralType, bezpath_from_anchors_and_handles};
use glam::{DMat2, DVec2};
pub use heart::{HEART_SIZE, HeartProportions, heart_bezpath};
use kurbo::BezPath;
use std::f64::consts::{PI, SQRT_2, TAU};

/// Handle length of a quarter circle's cubic relative to its radius, 4(√2 − 1)/3, which puts each quarter's midpoint on the circle.
/// Other vector editors draw circles with it, so it's kept for interop over the 0.551915 that slightly lowers the largest error.
pub(crate) const HANDLE_OFFSET_FACTOR: f64 = 4. * (SQRT_2 - 1.) / 3.;

/// Relative growth per radian below which spiral arc lengths use a circle, since the closed forms divide by the growth.
const SPIRAL_CIRCLE_GROWTH: f64 = 1e-6;

/// The smallest radius of a logarithmic spiral, standing in for zero since such a spiral never reaches its center.
const LOGARITHMIC_SPIRAL_MIN_RADIUS: f64 = 1e-10;

/// The finest angular resolution of a spiral (0.01°), standing in for zero or less, which would need endless segments.
const SPIRAL_MIN_ANGULAR_RESOLUTION: f64 = 0.01 / 180. * PI;

/// Cubic parameters where the error peaks for the best fit to any smooth curve with the cubic's ends and end tangents on it.
/// To leading order that error is proportional to t²(1 − t)²((t − ½)² − q), with q = 0.0264731 equalizing its three peaks.
const SPIRAL_RIPPLE_PARAMETERS: [f64; 3] = [0.18222320647320767, 0.5, 0.8177767935267923];

/// The most anchors a generated shape can have before allocating them overflows the address space.
const MAX_SHAPE_ANCHORS: u64 = (isize::MAX as usize / size_of::<Anchor>()) as u64;

/// The failure of [`regular_polygon_bezpath`] and [`star_polygon_bezpath`].
#[derive(Debug, thiserror::Error)]
pub enum PolygonError {
	#[error("A shape with {0} sides is too large to fit in memory")]
	TooManySides(u64),
}

/// An anchor point with its optional incoming and outgoing handle positions, in absolute coordinates.
#[derive(Clone)]
struct Anchor {
	position: DVec2,
	in_handle: Option<DVec2>,
	out_handle: Option<DVec2>,
}

impl Anchor {
	fn new(position: DVec2, in_handle: Option<DVec2>, out_handle: Option<DVec2>) -> Self {
		Self { position, in_handle, out_handle }
	}

	fn without_handles(position: DVec2) -> Self {
		Self::new(position, None, None)
	}
}

fn bezpath_from_anchors(anchors: &[Anchor], closed: bool) -> BezPath {
	bezpath_from_anchors_and_handles(anchors.iter().map(|anchor| (anchor.position, anchor.in_handle, anchor.out_handle)), closed)
}

/// Stitches anchors without handles into a polyline, or a closed polygon.
pub fn polyline_bezpath(positions: impl IntoIterator<Item = DVec2>, closed: bool) -> BezPath {
	let anchors: Vec<Anchor> = positions.into_iter().map(Anchor::without_handles).collect();
	bezpath_from_anchors(&anchors, closed)
}

/// Constructs a rectangle with `corner1` and `corner2` as the two corners.
pub fn rectangle_bezpath(corner1: DVec2, corner2: DVec2) -> BezPath {
	polyline_bezpath([corner1, DVec2::new(corner2.x, corner1.y), corner2, DVec2::new(corner1.x, corner2.y)], true)
}

/// The radii that a rectangle's corners are rounded by, in order around it from its top left. Any too large for the sides shrink to fit, all in proportion.
pub fn fitted_corner_radii(size: DVec2, corner_radii: [f64; 4]) -> [f64; 4] {
	// Capped so infinite radii still have a finite sum to shrink by
	let corner_radii = corner_radii.map(|radius| radius.max(0.).min(f64::MAX.sqrt()));

	// Scale down overlapping adjacent radii to fit, following the CSS spec: <https://drafts.csswg.org/css-backgrounds/#corner-overlap>
	let mut scale_factor: f64 = 1.;
	for i in 0..4 {
		let side_length = if i % 2 == 0 { size.x } else { size.y };
		let adjacent_corner_radius_sum = corner_radii[i] + corner_radii[(i + 1) % 4];
		if side_length < adjacent_corner_radius_sum {
			scale_factor = scale_factor.min(side_length / adjacent_corner_radius_sum);
		}
	}
	corner_radii.map(|radius| radius * scale_factor)
}

/// Constructs a rounded rectangle with `corner1` and `corner2` as the two corners and `corner_radii` as the radii of the corners: `[top_left, top_right, bottom_right, bottom_left]`.
///
/// Radii too large for the sides shrink to fit. A rounded corner always has two anchors with handles, even shrunk to nothing, and a corner without a positive radius has one anchor.
pub fn rounded_rectangle_bezpath(corner1: DVec2, corner2: DVec2, corner_radii: [f64; 4]) -> BezPath {
	use std::f64::consts::{FRAC_1_SQRT_2, PI};

	let fitted_radii = fitted_corner_radii((corner2 - corner1).abs(), corner_radii);

	// The anchors where a rounded corner's arc leaves and rejoins the straight edges, or the lone anchor of a square corner
	let corner_anchors = |corner: DVec2, toward_center: DVec2, index: usize| -> Vec<Anchor> {
		if corner_radii[index].max(0.) == 0. {
			return vec![Anchor::without_handles(corner)];
		}

		let radius = fitted_radii[index];
		let center = corner + toward_center * radius;
		let point1 = center + DVec2::from_angle(-PI * 0.25).rotate(corner - center) * FRAC_1_SQRT_2;
		let point2 = center + DVec2::from_angle(PI * 0.25).rotate(corner - center) * FRAC_1_SQRT_2;

		let handle_offset = radius * HANDLE_OFFSET_FACTOR;
		vec![
			Anchor::new(point1, None, Some(point1 + handle_offset * (corner - point1).normalize_or_zero())),
			Anchor::new(point2, Some(point2 + handle_offset * (corner - point2).normalize_or_zero()), None),
		]
	};

	let anchors = [
		corner_anchors(corner1, DVec2::new(1., 1.), 0),
		corner_anchors(DVec2::new(corner2.x, corner1.y), DVec2::new(-1., 1.), 1),
		corner_anchors(corner2, DVec2::new(-1., -1.), 2),
		corner_anchors(DVec2::new(corner1.x, corner2.y), DVec2::new(1., -1.), 3),
	]
	.concat();

	bezpath_from_anchors(&anchors, true)
}

/// Constructs an ellipse with `corner1` and `corner2` as the two corners of the bounding box.
pub fn ellipse_bezpath(corner1: DVec2, corner2: DVec2) -> BezPath {
	let size = (corner1 - corner2).abs();
	let center = (corner1 + corner2) / 2.;
	let top = DVec2::new(center.x, corner1.y);
	let bottom = DVec2::new(center.x, corner2.y);
	let left = DVec2::new(corner1.x, center.y);
	let right = DVec2::new(corner2.x, center.y);

	let handle_offset = size * HANDLE_OFFSET_FACTOR * 0.5;

	let anchors = [
		Anchor::new(top, Some(top - handle_offset * DVec2::X), Some(top + handle_offset * DVec2::X)),
		Anchor::new(right, Some(right - handle_offset * DVec2::Y), Some(right + handle_offset * DVec2::Y)),
		Anchor::new(bottom, Some(bottom + handle_offset * DVec2::X), Some(bottom - handle_offset * DVec2::X)),
		Anchor::new(left, Some(left + handle_offset * DVec2::Y), Some(left - handle_offset * DVec2::Y)),
	];

	bezpath_from_anchors(&anchors, true)
}

/// Constructs an arc by a `radius`, `start_angle` and `sweep_angle`. Angles must be in radians. The arc type makes it look like a pie or pacman.
pub fn arc_bezpath(radius: f64, start_angle: f64, sweep_angle: f64, arc_type: ArcType) -> BezPath {
	// Prevents glitches from numerical imprecision that have been observed during animation playback after about a minute
	let start_angle = start_angle % (TAU * 2.);
	let sweep_angle = sweep_angle % (TAU * 2.);

	let original_start_angle = start_angle;
	let sweep_angle_sign = sweep_angle.signum();

	let mut start_angle = 0.;
	let mut sweep_angle = sweep_angle.abs();

	if ((sweep_angle / TAU).floor() as u32).is_multiple_of(2) {
		sweep_angle %= TAU;
	} else {
		start_angle = sweep_angle % TAU;
		sweep_angle = TAU - start_angle;
	}

	sweep_angle *= sweep_angle_sign;
	start_angle *= sweep_angle_sign;
	start_angle += original_start_angle;

	let closed = arc_type == ArcType::Closed;
	let slice = arc_type == ArcType::PieSlice;

	let center = DVec2::new(0., 0.);
	let segments = (sweep_angle.abs() / (std::f64::consts::PI / 4.)).ceil().max(1.) as usize;
	let step = sweep_angle / segments as f64;
	let factor = 4. / 3. * (step / 2.).sin() / (1. + (step / 2.).cos());

	let mut anchors = Vec::with_capacity(segments);
	let mut prev_in_handle = None;
	let mut prev_end = DVec2::new(0., 0.);

	for i in 0..segments {
		let start_angle = start_angle + step * i as f64;
		let end_angle = start_angle + step;
		let start_vec = DVec2::from_angle(start_angle);
		let end_vec = DVec2::from_angle(end_angle);

		let start = center + radius * start_vec;
		let end = center + radius * end_vec;

		let handle_start = start + start_vec.perp() * radius * factor;
		let handle_end = end - end_vec.perp() * radius * factor;

		anchors.push(Anchor::new(start, prev_in_handle, Some(handle_start)));
		prev_in_handle = Some(handle_end);
		prev_end = end;
	}
	anchors.push(Anchor::new(prev_end, prev_in_handle, None));

	if slice {
		anchors.push(Anchor::without_handles(center));
	}

	bezpath_from_anchors(&anchors, closed || slice)
}

/// Constructs a regular polygon (ngon). Based on `sides` and `radius`, which is the distance from the center to any vertex.
/// Fails when it has more sides than can be allocated.
pub fn regular_polygon_bezpath(center: DVec2, sides: u64, radius: f64) -> Result<BezPath, PolygonError> {
	if sides > MAX_SHAPE_ANCHORS {
		return Err(PolygonError::TooManySides(sides));
	}

	let sides = sides.max(3);
	let angle_increment = TAU / (sides as f64);
	let positions = (0..sides).map(|i| {
		let angle = (i as f64) * angle_increment - std::f64::consts::FRAC_PI_2;
		center + radius * DVec2::new(f64::cos(angle), f64::sin(angle))
	});

	Ok(polyline_bezpath(positions, true))
}

/// Constructs a star polygon (n-star). See [`regular_polygon_bezpath`], but with interspersed vertices at an `inner_radius`.
pub fn star_polygon_bezpath(center: DVec2, sides: u64, radius: f64, inner_radius: f64) -> Result<BezPath, PolygonError> {
	// Each side has an outer and an inner anchor
	if sides > MAX_SHAPE_ANCHORS / 2 {
		return Err(PolygonError::TooManySides(sides));
	}

	let sides = sides.max(2);
	let angle_increment = 0.5 * TAU / (sides as f64);
	let positions = (0..sides * 2).map(|i| {
		let angle = (i as f64) * angle_increment - std::f64::consts::FRAC_PI_2;
		let radius = if i % 2 == 0 { radius } else { inner_radius };
		center + radius * DVec2::new(f64::cos(angle), f64::sin(angle))
	});

	Ok(polyline_bezpath(positions, true))
}

/// Constructs a line from `point1` to `point2`.
pub fn line_bezpath(point1: DVec2, point2: DVec2) -> BezPath {
	polyline_bezpath([point1, point2], false)
}

/// Constructs an arrow shape from start and end points with parametric control over dimensions.
pub fn arrow_bezpath(start: DVec2, end: DVec2, shaft_width: f64, head_width: f64, head_length: f64) -> BezPath {
	let delta = end - start;
	let length = delta.length();

	// Degenerate case: return a point
	if length < 1e-10 {
		return polyline_bezpath([start], true);
	}

	let direction = delta / length;
	let perpendicular = DVec2::new(-direction.y, direction.x);

	let half_shaft = shaft_width * 0.5;
	let half_head = head_width * 0.5;
	let head_base_distance = (length - head_length).max(0.);
	let head_base = start + direction * head_base_distance;

	// Arrow path starts at the tail, traces around the shape, and returns to the tail
	let positions = [
		start,                                  // Tail center (origin)
		start + perpendicular * half_shaft,     // Tail top
		head_base + perpendicular * half_shaft, // Head base top (shaft)
		head_base + perpendicular * half_head,  // Head base top (wide)
		end,                                    // Tip
		head_base - perpendicular * half_head,  // Head base bottom (wide)
		head_base - perpendicular * half_shaft, // Head base bottom (shaft)
		start - perpendicular * half_shaft,     // Tail bottom
	];

	polyline_bezpath(positions, true)
}

/// The failure of [`spiral_bezpath`].
#[derive(Debug, thiserror::Error)]
pub enum SpiralError {
	#[error("A spiral with this many turns at this angular resolution is too large to fit in memory")]
	TooManySegments,
}

/// Constructs a spiral winding `turns` times from `inner_radius` out to `outer_radius`, rotated to start at `start_angle`, with a cubic every `angular_resolution` (both in radians).
pub fn spiral_bezpath(inner_radius: f64, outer_radius: f64, turns: f64, start_angle: f64, angular_resolution: f64, spiral_type: SpiralType) -> Result<BezPath, SpiralError> {
	// Also replaces NaN
	let angular_resolution = angular_resolution.max(SPIRAL_MIN_ANGULAR_RESOLUTION);

	let sweep = turns * TAU;
	if sweep.is_nan() || sweep <= 0. {
		return Ok(BezPath::new());
	}

	// Slightly under a whole number of segments counts as that number, so float error in the division adds no sliver segment at the end
	let segment_count = (sweep / angular_resolution - 1e-9).ceil().max(1.);
	if segment_count >= MAX_SHAPE_ANCHORS as f64 {
		return Err(SpiralError::TooManySegments);
	}
	let segment_count = segment_count as usize;

	// Segment ends are multiples of the resolution rather than running sums, which would accumulate float error
	let segment_end = |index: usize| if index == segment_count { sweep } else { index as f64 * angular_resolution };

	let spiral = SpiralCurve::new(spiral_type, inner_radius, outer_radius, turns, start_angle);
	let mut anchors = Vec::with_capacity(segment_count + 1);
	let mut in_handle = None;
	for index in 0..segment_count {
		let [start, start_handle, end_handle, _] = spiral.segment(segment_end(index), segment_end(index + 1));
		anchors.push(Anchor::new(start, in_handle, Some(start_handle)));
		in_handle = Some(end_handle);
	}
	anchors.push(Anchor::new(spiral.point(sweep), in_handle, None));

	Ok(bezpath_from_anchors(&anchors, false))
}

/// A spiral starting at its inner radius in the direction of its start angle, its radius changing with the angle it sweeps from there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpiralCurve {
	pub spiral_type: SpiralType,
	/// The radius at the start.
	pub inner_radius: f64,
	/// The change per radian swept, added to the radius of an Archimedean spiral or to the natural log of the radius of a logarithmic one.
	pub growth_factor: f64,
	/// The direction of the start in radians, which rotates the spiral without changing its shape.
	pub start_angle: f64,
}

impl SpiralCurve {
	/// The spiral winding `turns` times from `inner_radius` to `outer_radius`, rotated to start at `start_angle` radians.
	pub fn new(spiral_type: SpiralType, inner_radius: f64, outer_radius: f64, turns: f64, start_angle: f64) -> Self {
		let (inner_radius, total_growth) = match spiral_type {
			SpiralType::Archimedean => (inner_radius, outer_radius - inner_radius),
			SpiralType::Logarithmic => {
				let inner_radius = inner_radius.max(LOGARITHMIC_SPIRAL_MIN_RADIUS);
				let outer_radius = outer_radius.abs().max(LOGARITHMIC_SPIRAL_MIN_RADIUS);
				(inner_radius, outer_radius.ln() - inner_radius.ln())
			}
		};

		// With no turns to grow over, the spiral stays at its inner radius
		let growth_factor = total_growth / (turns * TAU);
		let growth_factor = if growth_factor.is_finite() { growth_factor } else { 0. };

		Self {
			spiral_type,
			inner_radius,
			growth_factor,
			start_angle,
		}
	}

	/// The radius at `angle` radians swept from the start.
	pub fn radius(&self, angle: f64) -> f64 {
		match self.spiral_type {
			SpiralType::Archimedean => self.inner_radius + self.growth_factor * angle,
			SpiralType::Logarithmic => self.inner_radius * (self.growth_factor * angle).exp(),
		}
	}

	/// The point at `angle` radians swept from the start.
	pub fn point(&self, angle: f64) -> DVec2 {
		self.radius(angle) * self.outward(angle)
	}

	/// The unit direction from the center to the point at `angle` radians swept from the start, which turns counterclockwise with +Y pointing down.
	fn outward(&self, angle: f64) -> DVec2 {
		let (sin, cos) = (self.start_angle + angle).sin_cos();
		DVec2::new(cos, -sin)
	}

	/// The point at `angle` radians swept from the start, and its first and second derivatives with respect to that angle.
	fn derivatives(&self, angle: f64) -> [DVec2; 3] {
		let radius = self.radius(angle);
		let (radius_rate, radius_acceleration) = match self.spiral_type {
			SpiralType::Archimedean => (self.growth_factor, 0.),
			SpiralType::Logarithmic => (self.growth_factor * radius, self.growth_factor * self.growth_factor * radius),
		};

		// The outward direction turns toward `around` as the angle grows, and `around` toward the inward direction
		let outward = self.outward(angle);
		let around = DVec2::new(outward.y, -outward.x);

		[
			radius * outward,
			radius_rate * outward + radius * around,
			(radius_acceleration - radius) * outward + 2. * radius_rate * around,
		]
	}

	/// The length along the spiral from `start` to `end` radians swept.
	fn arc_length(&self, start: f64, end: f64) -> f64 {
		let growth_factor = self.growth_factor;

		match self.spiral_type {
			SpiralType::Archimedean => {
				let middle_radius = self.radius((start + end) / 2.);
				if growth_factor.abs() <= middle_radius.abs() * SPIRAL_CIRCLE_GROWTH {
					return middle_radius.abs() * (end - start);
				}

				// An antiderivative of the arc length, in terms of the radius
				let antiderivative = |radius: f64| {
					let hypotenuse = (radius * radius + growth_factor * growth_factor).sqrt();
					(radius * hypotenuse + growth_factor * growth_factor * (radius + hypotenuse).ln()) / (2. * growth_factor)
				};
				antiderivative(self.radius(end)) - antiderivative(self.radius(start))
			}
			SpiralType::Logarithmic => {
				let factor = (1. + growth_factor * growth_factor).sqrt();
				if growth_factor.abs() < SPIRAL_CIRCLE_GROWTH {
					return self.radius((start + end) / 2.) * factor * (end - start);
				}
				(self.radius(end) - self.radius(start)) * factor / growth_factor
			}
		}
	}

	/// The control points of the cubic closest to the spiral from `start` to `end` radians swept, its ends and end tangents on the spiral.
	/// Its two handle lengths are solved so its largest distance from the spiral, which shrinks as the sixth power of the span, is as small as possible.
	fn segment(&self, start: f64, end: f64) -> [DVec2; 4] {
		let span = end - start;
		let [start_point, start_velocity, _] = self.derivatives(start);
		let [end_point, end_velocity, _] = self.derivatives(end);
		let (start_tangent, end_tangent) = (start_velocity.normalize_or(DVec2::X), end_velocity.normalize_or(DVec2::X));
		let cubic = |lengths: DVec2| [start_point, start_point + lengths.x * start_tangent, end_point - lengths.y * end_tangent, end_point];

		// Both handles at a third of the arc length is the fallback where the fit fails, and past a half turn where it finds spurious solutions
		let arc_third = DVec2::splat(self.arc_length(start, end) / 3.);
		if span > PI * (1. + 1e-9) {
			return cubic(arc_third);
		}

		// Coarse samples of the spiral seed each search for the spiral angle nearest a point on the cubic
		let samples: [(f64, DVec2); 9] = std::array::from_fn(|index| {
			let angle = start + span * index as f64 / 8.;
			(angle, self.point(angle))
		});

		// The signed distance from the cubic at `t` to the spiral, and its slope in each handle length. `nearest` carries the angle found to the next search.
		let error_and_slope = |lengths: DVec2, t: f64, nearest: &mut Option<f64>| {
			let s = 1. - t;
			let (start_weight, end_weight) = (3. * s * s * t, 3. * s * t * t);
			let point = (s * s * s + start_weight) * start_point + start_weight * lengths.x * start_tangent + (t * t * t + end_weight) * end_point - end_weight * lengths.y * end_tangent;

			let guess = nearest.unwrap_or_else(|| {
				let closest = samples.iter().min_by(|(_, a), (_, b)| a.distance_squared(point).total_cmp(&b.distance_squared(point)));
				closest.map_or(start, |&(angle, _)| angle)
			});
			let angle = self.nearest_angle(point, guess, start, end);
			*nearest = Some(angle);

			let [position, velocity, _] = self.derivatives(angle);
			let normal = velocity.normalize_or(DVec2::X).perp();
			let slope = DVec2::new(start_weight * normal.dot(start_tangent), -end_weight * normal.dot(end_tangent));
			(normal.dot(point - position), slope)
		};

		// Errors this small are float noise with nothing left to improve
		let noise_floor = 1e-13 * (start_point.length() + end_point.length());

		// Newton's method on the handle lengths, first from the fallback (which finds the better of two solutions on steep spirals), then from a circle's lengths
		let circle_factor = 4. / 3. * (span / 4.).tan();
		let initial_guesses = [arc_third, circle_factor * DVec2::new(start_velocity.length(), end_velocity.length())];
		'guesses: for mut lengths in initial_guesses {
			let mut nearest = [None; 3];

			for _ in 0..8 {
				let [(error_a, slope_a), (error_middle, slope_middle), (error_b, slope_b)] =
					std::array::from_fn(|index| error_and_slope(lengths, SPIRAL_RIPPLE_PARAMETERS[index], &mut nearest[index]));

				// The largest error is smallest when its three peaks alternate in sign with equal size
				let residual = DVec2::new(error_a + error_middle, error_middle + error_b);
				let step = if residual.abs().element_sum() <= noise_floor {
					DVec2::ZERO
				} else {
					DMat2::from_cols(slope_a + slope_middle, slope_middle + slope_b).transpose().inverse() * residual
				};
				if !step.is_finite() {
					continue 'guesses;
				}

				// Neither handle changes by more than half its length in one step, which keeps both positive
				let step = step * (0.5 * lengths / step.abs()).min_element().min(1.);
				lengths -= step;

				if step.abs().element_sum() <= 1e-9 * lengths.element_sum() {
					return cubic(lengths);
				}
			}
		}

		cubic(arc_third)
	}

	/// The angle within `start..end` radians swept where the spiral comes nearest to `point`, searched from `guess`.
	fn nearest_angle(&self, point: DVec2, guess: f64, start: f64, end: f64) -> f64 {
		let max_step = (end - start) / 4.;

		let mut angle = guess;
		for _ in 0..6 {
			let [position, velocity, acceleration] = self.derivatives(angle);
			let offset = position - point;

			// Newton's method on the squared distance, or Gauss-Newton where that distance isn't convex
			let speed_squared = velocity.length_squared();
			let second_derivative = speed_squared + offset.dot(acceleration);
			let step = offset.dot(velocity) / if second_derivative > 0.25 * speed_squared { second_derivative } else { speed_squared };
			if !step.is_finite() {
				break;
			}

			angle = (angle - step.clamp(-max_step, max_step)).clamp(start, end);
		}

		angle
	}
}
