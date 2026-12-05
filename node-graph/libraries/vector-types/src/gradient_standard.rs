//! Gradients with each of their two ends a contour curved between a line, a circle, and a point, drawn as SVG 2's focal radial
//! gradient (the two-point cone) between the two end circles, and extended to the settings SVG 2 can't express.
//!
//! Everything here is in gradient space, where the gradient line runs from the start point at the origin to the end point
//! at (1, 0). Each end's contour passes through its endpoint with its center on the line, and is described by its curvature
//! `α ∈ [-1, 1]`, which sets its signed radius `k = cot(απ/2)` in gradient lengths: 0 is the line perpendicular to the
//! gradient line, ±1 is the endpoint itself, and in between is a circle bowing toward (positive) or away from (negative) the
//! other endpoint. The start circle is centered at `(k₀, 0)` and the end circle at `(1 - k₁, 0)`.
//!
//! Where SVG 2 leaves the plane unpainted, so does it. A line end takes SVG 2's own limit as that end's circle flattens bowing
//! toward the other end. The Apollonian drawing of the same curvatures is in [`crate::gradient_apollonian`].

use crate::gradient::{GradientDirection, GradientForm, GradientModel, wrapped_curvature};
use crate::gradient_across::{AcrossChart, GradientAcross};
use crate::gradient_apollonian::GradientApollonian;
use glam::{DAffine2, DVec2};
use std::f64::consts::FRAC_PI_2;

/// Past this radius, in gradient lengths, the cone is drawn as its own profile along the gradient line, carried straight across it.
/// Renderers draw a cone this flat wrongly in single precision (Chromium already does at 10,000), while its circles sag from straight by
/// only about `y² / 2r`, within about 0.002 of the profile.
pub const NEAR_LINE_RADIUS: f64 = 2000.;

/// The flattest an end contour other than a line is drawn, as a radius in gradient lengths, which keeps every position renderers receive within single precision's range.
/// A curvature nearer 0 than this radius allows is drawn this flat on its own side, so only a curvature of exactly 0 is a line.
const FLATTEST_RADIUS: f64 = 1e30;

/// The narrowest a ramp along the gradient line is drawn, in gradient lengths, below which it's a step from its first to its last stop.
/// Vello draws a gradient with ends closer than 10⁻⁶ as its first stop's color.
const NARROWEST_RAMP: f64 = 1e-5;

/// The signed radius of an end contour in gradient lengths for its `curvature`: infinite for a line, 0 for a point, and otherwise at most 10³⁰ in size.
pub fn curvature_radius(curvature: f64) -> f64 {
	if curvature == 0. {
		return f64::INFINITY;
	}
	if curvature.abs() == 1. {
		return 0.;
	}

	let (sin, cos) = (curvature * FRAC_PI_2).sin_cos();
	(cos / sin).clamp(-FLATTEST_RADIUS, FLATTEST_RADIUS)
}

/// The curvature of an end contour with this signed radius in gradient lengths, the inverse of [`curvature_radius`] (giving -1 for a point).
pub fn radius_curvature(radius: f64) -> f64 {
	if radius == 0. { -1. } else { radius.recip().atan() / FRAC_PI_2 }
}

/// SVG 2's two-point conical gradient: circle `t` has its center and radius interpolated between the start and end circles,
/// both centered on the gradient line, for every real `t`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cone {
	pub start_center: f64,
	pub start_radius: f64,
	pub end_center: f64,
	pub end_radius: f64,
}

impl Cone {
	/// The largest `t` whose circle passes through `point` with a radius of at least 0, or `None` where SVG 2 leaves it unpainted.
	pub fn t(&self, point: DVec2) -> Option<f64> {
		let (delta_center, delta_radius) = (self.end_center - self.start_center, self.end_radius - self.start_radius);
		let scale = delta_center * delta_center + delta_radius * delta_radius;

		// The circles through `point` are the roots of `a t² - 2 b t + c`
		let offset = point.x - self.start_center;
		let a = delta_center * delta_center - delta_radius * delta_radius;
		let b = offset * delta_center + self.start_radius * delta_radius;
		let c = offset * offset + point.y * point.y - self.start_radius * self.start_radius;

		let valid = |t: f64| (self.start_radius + t * delta_radius >= 0.).then_some(t);
		let largest = |first: Option<f64>, second: Option<f64>| match (first, second) {
			(Some(first), Some(second)) => Some(first.max(second)),
			(first, second) => first.or(second),
		};

		// Internally tangent circles leave one finite root
		if a.abs() < 1e-12 * scale {
			return (b != 0.).then(|| c / (2. * b)).and_then(valid);
		}

		// Nested circles pass one circle through every point, which rounding mustn't lose where its two roots meet
		let discriminant = b * b - a * c;
		let discriminant = if a < 0. { discriminant.max(0.) } else { discriminant };
		if discriminant < 0. {
			return None;
		}

		// The roots `q / a` and `c / q`, found without the cancellation of subtracting nearly equal terms
		let q = b + discriminant.sqrt().copysign(if b >= 0. { 1. } else { -1. });
		let near_root = (q != 0.).then(|| c / q).and_then(valid);
		largest(valid(q / a), near_root)
	}

	/// The cone between the end circles with these signed radii.
	pub fn between(start: f64, end: f64) -> Self {
		Self {
			start_center: start,
			start_radius: start.abs(),
			end_center: 1. - end,
			end_radius: end.abs(),
		}
	}

	/// Whether its end circles are too close to tell apart, as renderers can't.
	pub fn is_identical(&self) -> bool {
		(self.end_center - self.start_center).abs() < 1e-6 && (self.end_radius - self.start_radius).abs() < 1e-6
	}

	/// Whether every point lies on a circle of the cone, which happens where one end circle lies within the other without touching it.
	pub fn is_nested(&self) -> bool {
		let (delta_center, delta_radius) = (self.end_center - self.start_center, self.end_radius - self.start_radius);
		let a = delta_center * delta_center - delta_radius * delta_radius;
		a < -1e-12 * (delta_center * delta_center + delta_radius * delta_radius)
	}
}

/// A ramp along the gradient line, from `t = 0` where it crosses `x = start` to `t = 1` where it crosses `x = end`.
/// Each end is kept as exactly as it was found, and `width` (from `start` to `end`) without the cancellation of subtracting distant ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisRamp {
	pub start: f64,
	pub end: f64,
	pub width: f64,
}

impl AxisRamp {
	pub const PLAIN: Self = Self { start: 0., end: 1., width: 1. };

	pub fn new(start: f64, end: f64) -> Self {
		Self { start, end, width: end - start }
	}

	/// Whether it's too narrow to draw as a ramp, so it's drawn as a step from its first stop's color to its last stop's at `start`.
	pub fn is_step(&self) -> bool {
		self.width.abs() < NARROWEST_RAMP
	}

	/// Its end nearer the gradient's start, as `(x, t)`, which keeps positions measured from it precise near the start.
	pub fn anchor(&self) -> (f64, f64) {
		if self.end.abs() < self.start.abs() { (self.end, 1.) } else { (self.start, 0.) }
	}

	/// The position along the ramp at `x`, or a step's first or last end's [`RampEnd::t`].
	pub fn t(&self, x: f64) -> f64 {
		if self.is_step() {
			let after = (x - self.start) * self.width >= 0.;
			return if after { RampEnd::Last.t() } else { RampEnd::First.t() };
		}

		let (anchor, anchor_t) = self.anchor();
		anchor_t + (x - anchor) / self.width
	}
}

/// The side of the line `x = at` across the gradient line that a paint is kept to, leaving the other side unpainted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HalfPlane {
	pub at: f64,
	/// Whether it keeps the side before `at` along the gradient line, rather than the side after.
	pub keeps_before: bool,
}

impl HalfPlane {
	pub fn keeps(&self, x: f64) -> bool {
		if self.keeps_before { x < self.at } else { x > self.at }
	}
}

/// One of a ramp's two end stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RampEnd {
	First,
	Last,
}

impl RampEnd {
	/// The position along the ramp, past every end and repeat, that a padded ramp shows this end's color at.
	pub fn t(self) -> f64 {
		match self {
			Self::First => f64::NEG_INFINITY,
			Self::Last => f64::INFINITY,
		}
	}
}

/// How a gradient with curved end contours is drawn, in gradient space.
// TODO: Under the Repeat and Reflect spreads, SVG 2's limits at a line end are `max(x, 0)` at an end line and `min(x / ℓ₁, 1)` at a start line, which are drawn
// as under the Pad spread instead, then repeated or reflected. Likewise, every Apollonian circle past the family's infinity takes the phase of the finite position standing in for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientStandard {
	/// SVG 2's cone.
	Cone(Cone),
	/// A ramp along the gradient line, kept to `keep` if given.
	Ramp { ramp: AxisRamp, keep: Option<HalfPlane> },
	/// An end stop's color, kept to `keep` if given.
	Solid { end: RampEnd, keep: Option<HalfPlane> },
	/// A nearly flat cone's profile along the gradient line, carried straight across it: a ramp before the line across it at `split` and another after.
	Profile { split: f64, before: AxisRamp, after: AxisRamp },
	/// Identical end circles, which SVG 2 leaves unpainted.
	Nothing,
}

impl GradientStandard {
	/// How a gradient with these two curvatures is drawn.
	pub fn new(start_curvature: f64, end_curvature: f64) -> Self {
		let (start, end) = (curvature_radius(start_curvature), curvature_radius(end_curvature));

		match (start.is_infinite(), end.is_infinite()) {
			(true, true) => Self::Ramp { ramp: AxisRamp::PLAIN, keep: None },
			(false, true) => Self::end_line(start, true),
			(true, false) => Self::start_line(end, true),
			_ if start.abs().max(end.abs()) > NEAR_LINE_RADIUS => Self::profile(start, end),
			_ => Self::cone(start, end),
		}
	}

	/// SVG 2's cone between the start and end circles with these signed radii.
	fn cone(start: f64, end: f64) -> Self {
		// SVG 2 paints nothing between identical circles
		let cone = Cone::between(start, end);
		if cone.is_identical() { Self::Nothing } else { Self::Cone(cone) }
	}

	/// SVG 2's cone between nearly flat end circles with these signed radii, as its profile along the gradient line carried straight across it.
	/// On the line, circle `t` passes through `x` where either edge of its diameter does, each edge moving in proportion to `t`. So each side
	/// of the apex, where the circles shrink to a point, takes one ramp: the larger of the edges' `t` for circles of a radius of at least 0.
	fn profile(start: f64, end: f64) -> Self {
		// Each edge of the circles' diameters along the gradient line runs from `2s` on the start circle to `1 - 2e` on the end circle, each
		// either an end's radius or 0, and moves by `1 - 2(s + e)`, summed first so distant edges don't lose the 1 to rounding
		let edge = |start_radius: f64, end_radius: f64| AxisRamp {
			start: 2. * start_radius,
			end: 1. - 2. * end_radius,
			width: 1. - 2. * (start_radius + end_radius),
		};
		let left = edge(start.min(0.), end.max(0.));
		let right = edge(start.max(0.), end.min(0.));
		let (start_left, start_right, delta_left) = (left.start, right.start, left.width);
		let growth = 2. * (end.abs() - start.abs());

		// An edge that moves, with its direction, whose `t` is the cone's on the side of the apex where its circles have a radius of at least 0
		let edges = [left, right].into_iter().filter(|edge| edge.width != 0.).map(|edge| (edge, edge.width));

		// With equal radii there's no apex, and the edge leading in `t` leads everywhere
		if growth == 0. {
			let leading = edges.max_by(|(a, _), (b, _)| a.t(0.).total_cmp(&b.t(0.))).map(|(ramp, _)| ramp);
			return Self::sides(0., leading, leading);
		}

		// After the apex, the valid edges are those moving the way the diameter grows, and the steeper in `t` leads, while before it the reverse holds
		let side = |after: bool| {
			let valid = edges.clone().filter(|&(_, delta)| ((delta > 0.) == (growth > 0.)) == after);
			let leading = valid.max_by(|(_, a), (_, b)| {
				let steeper = a.recip().total_cmp(&b.recip());
				if after { steeper } else { steeper.reverse() }
			});
			leading.map(|(ramp, _)| ramp)
		};

		// The apex lies where the diameter shrinks to 0
		let apex_t = -(start_right - start_left) / growth;
		let apex = start_left + apex_t * delta_left;
		if !apex.is_finite() || apex.abs() > FLATTEST_RADIUS {
			let ramp = side(apex < 0.);
			return Self::sides(0., ramp, ramp);
		}

		Self::sides(apex, side(false), side(true))
	}

	/// The ramp `before` the line across the gradient line at `split` and the one `after`, each unpainted where `None`.
	fn sides(split: f64, before: Option<AxisRamp>, after: Option<AxisRamp>) -> Self {
		let keep = |keeps_before| Some(HalfPlane { at: split, keeps_before });
		match (before, after) {
			(Some(before), Some(after)) if before == after => Self::Ramp { ramp: before, keep: None },
			(Some(before), Some(after)) => Self::Profile { split, before, after },
			(Some(ramp), None) => Self::Ramp { ramp, keep: keep(true) },
			(None, Some(ramp)) => Self::Ramp { ramp, keep: keep(false) },
			(None, None) => Self::Nothing,
		}
	}

	/// SVG 2's limit as the end contour flattens into a line, bowing `inward` toward the start or away from it, beside the start circle of signed radius `start`.
	fn end_line(start: f64, inward: bool) -> Self {
		// The start circle's crossing of the gradient line that the flattening end circles meet
		let crossing = if inward { (2. * start).max(0.) } else { (2. * start).min(0.) };
		if (crossing - 1.).abs() < 1e-9 {
			return Self::Solid {
				end: RampEnd::First,
				keep: Some(HalfPlane { at: 1., keeps_before: true }),
			};
		}

		// Unpainted past the crossing, except where it falls before the end point bowing inward
		Self::Ramp {
			ramp: AxisRamp::new(crossing, 1.),
			keep: (!inward || crossing > 1.).then_some(HalfPlane { at: crossing, keeps_before: inward }),
		}
	}

	/// SVG 2's limit as the start contour flattens into a line, bowing `inward` toward the end or away from it, beside the end circle of signed radius `end`.
	fn start_line(end: f64, inward: bool) -> Self {
		// Bowing inward, the flattening start circles meet the end circle's backward crossing, or else its forward one
		let crossing = if inward { (1. - 2. * end).min(1.) } else { (1. - 2. * end).max(1.) };
		if inward && crossing > 0. {
			return Self::Ramp {
				ramp: AxisRamp::new(0., crossing),
				keep: None,
			};
		}

		// The last stop's color fills the side of the crossing that SVG 2 paints
		Self::Solid {
			end: RampEnd::Last,
			keep: Some(HalfPlane { at: crossing, keeps_before: !inward }),
		}
	}

	/// Whether it draws as a paint masked to one side of a line: a paint kept to that side, or a profile's two sides.
	pub fn is_masked(&self) -> bool {
		matches!(self, Self::Ramp { keep: Some(_), .. } | Self::Solid { keep: Some(_), .. } | Self::Profile { .. })
	}

	/// Whether it paints every point, rather than leaving some unpainted.
	pub fn paints_everywhere(&self) -> bool {
		match self {
			Self::Cone(cone) => cone.is_nested(),
			Self::Ramp { keep, .. } | Self::Solid { keep, .. } => keep.is_none(),
			Self::Profile { .. } => true,
			Self::Nothing => false,
		}
	}

	/// The position along the ramp at `point`, or `None` where it's unpainted. An end stop's solid color is that end's [`RampEnd::t`].
	pub fn t(&self, point: DVec2) -> Option<f64> {
		let kept = |keep: &Option<HalfPlane>| keep.is_none_or(|keep| keep.keeps(point.x));

		match self {
			Self::Cone(cone) => cone.t(point),
			Self::Ramp { ramp, keep } => kept(keep).then(|| ramp.t(point.x)),
			Self::Solid { end, keep } => kept(keep).then(|| end.t()),
			Self::Profile { split, before, after } => Some(if point.x < *split { before.t(point.x) } else { after.t(point.x) }),
			Self::Nothing => None,
		}
	}
}

/// How a gradient's contours are laid out, decided by its curvatures and model, and how its colors run, decided by its direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientShape {
	/// The linear form: both ends are lines.
	Linear,
	/// The radial form: the start is a point at the center of the end circle.
	Radial,
	/// Any other curvatures, drawn as SVG 2 draws them.
	Standard(GradientStandard),
	/// Any other curvatures, drawn as Apollonian circles.
	Apollonian(GradientApollonian),
	/// Any curvatures, with the colors running around the contours rather than from one end to the other.
	Across(GradientAcross),
}

impl GradientShape {
	/// The shape of a gradient with these curvatures, each wrapped like [`wrapped_curvature`] and a line where it isn't finite, placed by `transform`.
	/// With curvatures other than a form's, a collapsed placement (like a zero-length gradient line) leaves the last stop's color, as SVG does.
	pub fn new(start_curvature: f64, end_curvature: f64, model: GradientModel, direction: GradientDirection, transform: DAffine2) -> Self {
		let [start, end] = [start_curvature, end_curvature].map(|curvature| wrapped_curvature(curvature, 0.));
		let form = GradientForm::from_curvatures([start, end]);
		let collapsed = !transform.matrix2.determinant().recip().is_finite();

		match (form, direction) {
			(None, _) if collapsed => Self::Standard(GradientStandard::Solid { end: RampEnd::Last, keep: None }),
			(_, GradientDirection::Across) => Self::Across(GradientAcross {
				chart: AcrossChart::new(start, end, model),
				form,
			}),
			(Some(GradientForm::Linear), GradientDirection::Along) => Self::Linear,
			(Some(GradientForm::Radial), GradientDirection::Along) => Self::Radial,
			(None, GradientDirection::Along) if model == GradientModel::Apollonian => {
				// Identical end circles span no family of circles, so they draw the plain ramp
				let (start_radius, end_radius) = (curvature_radius(start), curvature_radius(end));
				if start_radius.is_finite() && end_radius.is_finite() && Cone::between(start_radius, end_radius).is_identical() {
					return Self::Standard(GradientStandard::Ramp { ramp: AxisRamp::PLAIN, keep: None });
				}

				Self::Apollonian(GradientApollonian::new(start, end))
			}
			(None, GradientDirection::Along) => Self::Standard(GradientStandard::new(start, end)),
		}
	}

	/// Whether its position can fall before the start, which a radial gradient's distance from its center and an angle around the contours can't.
	pub fn reaches_before_start(&self) -> bool {
		match self {
			Self::Radial => false,
			Self::Across(across) => !across.chart.winds(),
			Self::Linear | Self::Standard(_) | Self::Apollonian(_) => true,
		}
	}

	/// Whether its position can fall past the end, which an angle around the contours can't.
	pub fn reaches_past_end(&self) -> bool {
		!matches!(self, Self::Across(across) if across.chart.winds())
	}

	/// Whether it paints every point, rather than leaving some unpainted.
	pub fn paints_everywhere(&self) -> bool {
		match self {
			Self::Linear | Self::Radial | Self::Apollonian(_) => true,
			Self::Standard(gradient) => gradient.paints_everywhere(),
			Self::Across(across) => across.chart.paints_everywhere(),
		}
	}

	/// Whether SVG draws it exactly, which it does unless it's Apollonian circles (other than those between concentric end circles drawn as SVG 2's cone), or read across contours other than the linear form's.
	pub fn svg_draws_exactly(&self) -> bool {
		if let Self::Across(across) = self {
			return across.chart.svg_draws_exactly();
		}
		let Self::Apollonian(GradientApollonian { start, end, svg_stand_in, .. }) = self else {
			return true;
		};

		// Each end circle is centered at `-b / 2a`, so they share a center where these products match
		let (start_product, end_product) = (start.b * end.a, end.b * start.a);
		let concentric = (start_product - end_product).abs() <= 1e-9 * (start_product.abs() + end_product.abs());
		concentric && matches!(svg_stand_in, GradientStandard::Cone(_))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Points spread over a view around the gradient line, kept off its exact rational coordinates.
	fn sample_points() -> impl Iterator<Item = DVec2> {
		(-30..=40).flat_map(|x| (-25..=25).map(move |y| DVec2::new(x as f64 * 0.1 + 0.0013, y as f64 * 0.1 + 0.0007)))
	}

	/// The position a padded ramp shows, or `None` where unpainted.
	fn padded(t: Option<f64>) -> Option<f64> {
		t.map(|t| t.clamp(0., 1.))
	}

	/// SVG 2's cone written independently in its circles' crossings of the gradient line, which stays precise for huge circles:
	/// circle `t` spans the diameter from `left(t)` to `right(t)`, each interpolated between the end circles' own, and counts
	/// where `right(t) >= left(t)`.
	fn reference_t(start: f64, end: f64, point: DVec2) -> Option<f64> {
		let (start_left, start_right) = ((2. * start).min(0.), (2. * start).max(0.));
		let (end_left, end_right) = ((1. - 2. * end).min(1.), (1. - 2. * end).max(1.));
		let (delta_left, delta_right) = (end_left - start_left, end_right - start_right);
		let scale = (delta_left * delta_left + delta_right * delta_right) / 2.;

		// `(x - left(t))(x - right(t)) + y² = 0`, expanded in `t`
		let a = delta_left * delta_right;
		let b = -((point.x - start_left) * delta_right + (point.x - start_right) * delta_left);
		let c = (point.x - start_left) * (point.x - start_right) + point.y * point.y;
		let discriminant = b * b - 4. * a * c;
		let roots = match (a.abs() < 1e-12 * scale, discriminant >= 0.) {
			(true, _) => vec![-c / b],
			(false, true) => vec![(-b + discriminant.sqrt()) / (2. * a), (-b - discriminant.sqrt()) / (2. * a)],
			(false, false) => Vec::new(),
		};

		roots
			.into_iter()
			.filter(|t| (start_right - start_left) + t * (delta_right - delta_left) >= -1e-9)
			.max_by(|a, b| a.total_cmp(b))
	}

	/// Settings for each kind of pair of end circles, given by their signed radii, with what each is.
	const CONE_SETTINGS: [(f64, f64, &str); 6] = [
		(0., 0.75, "focal point inside the end circle, off its center"),
		(0.2, 1.5, "focal circle nested inside the end circle"),
		(2., -0.5, "end circle nested inside the start circle"),
		(0.6, 0.6, "crossing circles"),
		(-0.3, -0.3, "separate circles"),
		(0., -0.4, "focal point outside the end circle"),
	];

	#[test]
	fn cones_take_svg_2s_largest_valid_circle() {
		for (start, end, setting) in CONE_SETTINGS {
			let gradient = GradientStandard::new(radius_curvature(start), radius_curvature(end));
			let GradientStandard::Cone(cone) = gradient else {
				panic!("{setting} should draw as a cone, not {gradient:?}");
			};

			let mut unpainted = 0;
			for point in sample_points() {
				let (expected, actual) = (reference_t(start, end, point), gradient.t(point));
				match (expected, actual) {
					(Some(expected), Some(actual)) => {
						assert!((expected - actual).abs() < 1e-6 * expected.abs().max(1.), "{setting} at {point}: {actual} rather than {expected}");
					}
					(None, None) => unpainted += 1,
					_ => panic!("{setting} at {point}: {actual:?} rather than {expected:?}"),
				}
			}

			// Only circles neither inside the other leave some of the plane unpainted
			assert_eq!(unpainted > 0, !cone.is_nested(), "{setting}");
		}
	}

	#[test]
	fn a_focal_point_off_center_takes_svg_2s_largest_circle() {
		// The focus at the start point, and the end circle of radius 0.75 centered at 0.25
		let gradient = GradientStandard::new(-1., radius_curvature(0.75));
		assert!((gradient.t(DVec2::new(-0.25, 0.)).unwrap() - 0.5).abs() < 1e-12);
	}

	#[test]
	fn line_ends_are_svg_2s_limits_from_their_side() {
		const FLAT: f64 = 1e6;

		// The other end's signed radius, through circles of each size and bend and a point
		let others = (-20..=20).filter(|&step| step != 0).map(|step| curvature_radius(step as f64 * 0.049)).chain([0.]);

		for other in others {
			for inward in [true, false] {
				let flat = if inward { FLAT } else { -FLAT };
				for (limit, [start, end], which) in [
					(GradientStandard::end_line(other, inward), [other, flat], "end"),
					(GradientStandard::start_line(other, inward), [flat, other], "start"),
				] {
					let cut = match limit {
						GradientStandard::Ramp { keep, .. } | GradientStandard::Solid { keep, .. } => keep,
						_ => panic!("an {which} line should draw as a ramp or solid color, not {limit:?}"),
					};

					for point in sample_points() {
						// The cone's unpainted edge nears the cut line at a rate of the square root of its radius
						if cut.is_some_and(|cut| (point.x - cut.at).abs() < 0.02) {
							continue;
						}

						let (expected, actual) = (padded(reference_t(start, end, point)), padded(limit.t(point)));
						let context = format!("{which} line bowing inward {inward}, beside radius {other} at {point}");
						match (expected, actual) {
							(Some(expected), Some(actual)) => assert!((expected - actual).abs() < 0.01, "{context}: {actual} rather than {expected}"),
							(None, None) => {}
							_ => panic!("{context}: {actual:?} rather than {expected:?}"),
						}
					}
				}
			}
		}
	}

	#[test]
	fn the_line_settings_take_the_chosen_limits() {
		// Both lines, and an end line beside a start bowing away from it, are the plain ramp
		assert_eq!(GradientStandard::new(0., 0.), GradientStandard::Ramp { ramp: AxisRamp::PLAIN, keep: None });
		assert_eq!(GradientStandard::new(-0.3, 0.), GradientStandard::Ramp { ramp: AxisRamp::PLAIN, keep: None });

		// An end line beside a start circle reaching past the end point is cut off past the start circle's far crossing
		let start = 0.8;
		let GradientStandard::Ramp { ramp, keep: Some(keep) } = GradientStandard::new(radius_curvature(start), 0.) else {
			panic!("an end line beyond a large start circle should be cut off");
		};
		assert!((ramp.start - 2. * start).abs() < 1e-12 && ramp.end == 1.);
		assert!(keep.keeps_before && (keep.at - 2. * start).abs() < 1e-12);

		// A start line takes the ramp to the end circle's backward crossing, or the last stop past that crossing once the end circle reaches the start point
		let GradientStandard::Ramp { ramp, keep: None } = GradientStandard::new(0., radius_curvature(0.25)) else {
			panic!("a start line beside a small end circle should be a ramp");
		};
		assert!(ramp.start == 0. && (ramp.end - 0.5).abs() < 1e-12);
		let GradientStandard::Solid { end: RampEnd::Last, keep: Some(keep) } = GradientStandard::new(0., radius_curvature(2.)) else {
			panic!("a start line beside an end circle reaching the start point should be the last stop");
		};
		assert!(!keep.keeps_before && (keep.at + 3.).abs() < 1e-12);
	}

	#[test]
	fn nearly_flat_cones_draw_their_profile_along_the_line() {
		let settings = [
			(0.3, 2500.),
			(0.3, -2500.),
			(2500., 0.2),
			(-2500., 0.2),
			(-0.4, 3000.),
			(0., -2200.),
			// Both ends nearly flat: equal radii bowing apart and together, and an apex before the start at x = -3
			(-3000., 3000.),
			(3000., -3000.),
			(3000., -4000.),
		];
		for (start, end) in settings {
			let profile = GradientStandard::new(radius_curvature(start), radius_curvature(end));
			let split = match profile {
				GradientStandard::Profile { split, .. } => Some(split),
				GradientStandard::Ramp { keep, .. } => keep.map(|keep| keep.at),
				GradientStandard::Nothing => None,
				_ => panic!("({start}, {end}) should draw as its profile, not {profile:?}"),
			};

			// Within a level or two of the cone itself, except beside the apex, where the cone's circles are small and its edges lean
			for point in sample_points() {
				if split.is_some_and(|split| (point.x - split).abs() < 0.05 + 0.05 * point.y.abs()) {
					continue;
				}

				let (expected, actual) = (padded(reference_t(start, end, point)), padded(profile.t(point)));
				let context = format!("({start}, {end}) at {point}");
				match (expected, actual) {
					(Some(expected), Some(actual)) => assert!((expected - actual).abs() < 0.01, "{context}: {actual} rather than {expected}"),
					(None, None) => {}
					_ => panic!("{context}: {actual:?} rather than {expected:?}"),
				}
			}
		}

		// Codex's example, where the last stop shows everywhere
		let both_flat = GradientStandard::new(radius_curvature(-3000.), radius_curvature(3000.));
		assert_eq!(padded(both_flat.t(DVec2::new(0.5, 0.2))), Some(1.));
	}

	#[test]
	fn the_profile_of_a_flattening_end_nears_the_line_limits() {
		const FLAT: f64 = 1e9;

		// The other end's signed radius, through circles of each size and bend and a point, and the start circle reaching the end point
		let others = (-20..=20).filter(|&step| step != 0).map(|step| curvature_radius(step as f64 * 0.049)).chain([0., 0.5]);

		for other in others {
			for inward in [true, false] {
				let flat = if inward { FLAT } else { -FLAT };
				for (limit, profile, which) in [
					(GradientStandard::end_line(other, inward), GradientStandard::profile(other, flat), "end"),
					(GradientStandard::start_line(other, inward), GradientStandard::profile(flat, other), "start"),
				] {
					let cuts = [limit, profile].map(|gradient| match gradient {
						GradientStandard::Ramp { keep, .. } | GradientStandard::Solid { keep, .. } => keep.map(|keep| keep.at),
						GradientStandard::Profile { split, .. } => Some(split),
						_ => None,
					});

					for point in sample_points() {
						if cuts.iter().flatten().any(|cut| (point.x - cut).abs() < 1e-3) {
							continue;
						}

						let (expected, actual) = (padded(limit.t(point)), padded(profile.t(point)));
						let context = format!("{which} line bowing inward {inward}, beside radius {other} at {point}");
						match (expected, actual) {
							(Some(expected), Some(actual)) => assert!((expected - actual).abs() < 1e-6, "{context}: {actual} rather than {expected}"),
							(None, None) => {}
							_ => panic!("{context}: {actual:?} rather than {expected:?}"),
						}
					}
				}
			}
		}
	}

	#[test]
	fn an_end_line_through_a_start_circle_reaching_the_end_point_shows_the_first_stop() {
		let before_end_point = Some(HalfPlane { at: 1., keeps_before: true });
		assert_eq!(
			GradientStandard::end_line(0.5, true),
			GradientStandard::Solid {
				end: RampEnd::First,
				keep: before_end_point
			}
		);

		let profile = GradientStandard::profile(0.5, 1e9);
		for point in sample_points().filter(|point| (point.x - 1.).abs() > 1e-3) {
			let t = padded(profile.t(point));
			assert!(if point.x < 1. { t.is_some_and(|t| t < 1e-6) } else { t.is_none() }, "at {point}: {t:?}");
		}
	}

	#[test]
	fn internally_tangent_circles_leave_the_far_side_of_their_tangent_line_unpainted() {
		// The start circle of radius 1 and the end circle of radius 0.5 touch at the start point
		let gradient = GradientStandard::new(radius_curvature(1.), radius_curvature(0.5));
		assert_eq!(gradient.t(DVec2::new(-1., 0.)), None);
		assert!(gradient.t(DVec2::new(0.5, 0.)).is_some_and(|t| (t - 1.5).abs() < 1e-12));
	}

	#[test]
	fn nearly_flat_cones_keep_their_ramps_ends_and_widths() {
		// Equal radii of a million ramp from 2 million to the end point, reaching 1 exactly there so the Clear spread clears past it
		let gradient = GradientStandard::profile(1e6, 1e6);
		assert!((gradient.t(DVec2::new(0.75, 0.)).unwrap() - (1. + 0.25 / 1_999_999.)).abs() < 1e-15);
		assert_eq!(gradient.t(DVec2::X), Some(1.));

		// A ramp a gradient length wide, 200,000 gradient lengths before the start, stays a ramp
		let gradient = GradientStandard::profile(-1e5, 1e5);
		assert!((gradient.t(DVec2::new(-199_999.5, 0.)).unwrap() - 0.5).abs() < 1e-9);

		// Opposite radii of 10¹⁶ keep the 1 that their distant edges differ by, which makes the start's edge lead
		let at = DVec2::new(0.5, 0.);
		assert!((GradientStandard::profile(-1e16, 1e16).t(at).unwrap() - (2e16 + 0.5)).abs() < 4.);
		assert!((GradientStandard::profile(1e16, -1e16).t(at).unwrap() - 0.5).abs() < 1e-12);
	}

	#[test]
	fn extreme_curvatures_compute_finitely() {
		// Curvatures so near a line that their radii overflow when doubled, and either side of radii of 10³⁰ gradient lengths
		let extremes = [4e-309, -4e-309, 1e-300, 6e-31, -6e-31, 7e-31, -7e-31, 1e-17, -1e-17];
		let curvatures = extremes.iter().flat_map(|&extreme| {
			[
				[extreme, 0.],
				[0., extreme],
				[extreme, 0.3],
				[-0.3, extreme],
				[extreme, extreme],
				[extreme, -extreme],
				[extreme, 1. - 1e-16],
			]
		});

		for [start, end] in curvatures {
			let gradient = GradientStandard::new(start, end);
			for point in sample_points() {
				// A position may be an end stop's infinity but not a number lost to overflow
				let t = gradient.t(point);
				assert!(t.is_none_or(|t| !t.is_nan()), "curvatures ({start}, {end}) at {point}: {gradient:?}");
			}
		}
		assert_eq!((curvature_radius(4e-309), curvature_radius(-4e-309)), (FLATTEST_RADIUS, -FLATTEST_RADIUS));
	}

	#[test]
	fn curvatures_beside_zero_keep_their_side() {
		// Beside a start circle reaching past the midpoint, an end flattening from either side nears a different limit than the line
		let start = radius_curvature(0.4);
		for side in [1., -1.] {
			let beside_zero = GradientStandard::new(start, side * 1e-40);
			let flattening = GradientStandard::new(start, radius_curvature(side * 1e20));

			for point in sample_points() {
				let (expected, actual) = (padded(flattening.t(point)), padded(beside_zero.t(point)));
				let context = format!("end curvature beside 0 on side {side} at {point}");
				match (expected, actual) {
					(Some(expected), Some(actual)) => assert!((expected - actual).abs() < 1e-6, "{context}: {actual} rather than {expected}"),
					(None, None) => {}
					_ => panic!("{context}: {actual:?} rather than {expected:?}"),
				}
			}
		}
	}

	#[test]
	fn identical_circles_leave_nothing() {
		let curvature = radius_curvature(0.5);
		assert_eq!(GradientStandard::new(curvature, curvature), GradientStandard::Nothing);
	}

	#[test]
	fn the_radial_preset_draws_distance_from_its_center() {
		let gradient = GradientStandard::new(-1., 0.5);
		for point in sample_points() {
			let t = gradient.t(point).unwrap();
			assert!((t - point.length()).abs() < 1e-9, "at {point}: {t}");
		}
	}

	#[test]
	fn a_zero_length_gradient_line_leaves_the_last_stop_once_curved() {
		let collapsed = DAffine2::from_cols(DVec2::ZERO, DVec2::Y, DVec2::new(3., 4.));
		for model in [GradientModel::Standard, GradientModel::Apollonian] {
			let shape = |[start, end]: [f64; 2]| GradientShape::new(start, end, model, GradientDirection::Along, collapsed);

			assert_eq!(shape([0.3, 0.2]), GradientShape::Standard(GradientStandard::Solid { end: RampEnd::Last, keep: None }));
			// The forms keep drawing as they always have
			assert_eq!(shape([0., 0.]), GradientShape::Linear);
			assert_eq!(shape([-1., 0.5]), GradientShape::Radial);
		}
	}

	#[test]
	fn apollonian_gradients_stand_in_for_svg_with_its_own_drawing_where_that_paints_everywhere() {
		let placement = DAffine2::IDENTITY;
		let stand_in = |curvatures: [f64; 2]| match GradientShape::new(curvatures[0], curvatures[1], GradientModel::Apollonian, GradientDirection::Along, placement) {
			GradientShape::Apollonian(apollonian) => apollonian.svg_stand_in,
			shape => panic!("curvatures {curvatures:?} should draw Apollonian circles, not {shape:?}"),
		};

		// Concentric end circles draw SVG 2's own drawing, a cone or for huge ones its profile, while crossing ones draw the plain ramp however flat they are
		let plain_ramp = GradientStandard::Ramp { ramp: AxisRamp::PLAIN, keep: None };
		for concentric in [[radius_curvature(2.), radius_curvature(-1.)], [radius_curvature(3000.), radius_curvature(-2999.)]] {
			let drawn = GradientStandard::new(concentric[0], concentric[1]);
			assert!(drawn.paints_everywhere(), "{drawn:?}");
			assert_eq!(stand_in(concentric), drawn);
		}
		for crossing in [0.6, 3000.] {
			assert_eq!(stand_in([radius_curvature(crossing), radius_curvature(crossing)]), plain_ramp, "radii of {crossing}");
		}

		// Identical end circles span no family of circles, so they draw the plain ramp everywhere
		let identical = radius_curvature(0.5);
		assert_eq!(
			GradientShape::new(identical, identical, GradientModel::Apollonian, GradientDirection::Along, placement),
			GradientShape::Standard(plain_ramp)
		);

		// The forms stay native under either model
		assert_eq!(GradientShape::new(0., 0., GradientModel::Apollonian, GradientDirection::Along, placement), GradientShape::Linear);
		assert_eq!(GradientShape::new(-1., 0.5, GradientModel::Apollonian, GradientDirection::Along, placement), GradientShape::Radial);
	}

	#[test]
	fn svg_draws_every_shape_exactly_but_apollonian_circles_it_cant_draw_as_a_cone() {
		let exact = |curvatures: [f64; 2], model: GradientModel| GradientShape::new(curvatures[0], curvatures[1], model, GradientDirection::Along, DAffine2::IDENTITY).svg_draws_exactly();

		// Concentric end circles, the start centered at its radius and the end at 1 minus its own, have Apollonian circles that are SVG 2's cone
		for [start, end] in [[2., -1.], [-0.5, 1.5], [0.25, 0.75]] {
			let curvatures = [radius_curvature(start), radius_curvature(end)];
			assert!(matches!(
				GradientShape::new(curvatures[0], curvatures[1], GradientModel::Apollonian, GradientDirection::Along, DAffine2::IDENTITY),
				GradientShape::Apollonian(_)
			));
			assert!(exact(curvatures, GradientModel::Apollonian), "radii {start} and {end}");
		}

		// Crossing, nested off center, a line beside a circle, a point beside a circle, and concentric ones so large SVG draws them by their profile
		let off_center = [
			[radius_curvature(0.6), radius_curvature(0.6)],
			[radius_curvature(2.), radius_curvature(-0.5)],
			[0., radius_curvature(0.5)],
			[1., 0.3],
		];
		for curvatures in off_center.into_iter().chain([[radius_curvature(3000.), radius_curvature(-2999.)]]) {
			assert!(!exact(curvatures, GradientModel::Apollonian), "curvatures {curvatures:?}");
			assert!(exact(curvatures, GradientModel::Standard), "curvatures {curvatures:?} drawn as SVG 2 draws them");
		}

		// The forms stay native under either model
		assert!(exact([0., 0.], GradientModel::Apollonian) && exact([-1., 0.5], GradientModel::Apollonian));
	}

	#[test]
	fn radius_curvatures_invert_curvature_radii() {
		for curvature in [-0.9, -0.5, -0.1, 0.1, 0.5, 0.9] {
			assert!((radius_curvature(curvature_radius(curvature)) - curvature).abs() < 1e-12);
		}
		assert_eq!(curvature_radius(radius_curvature(0.)), 0.);
	}
}
