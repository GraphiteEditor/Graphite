//! Geometry of the Gradient tool's gizmos, in gradient space, where the gradient line runs from the start point at the origin to the end
//! point at (1, 0). Each end's contour passes through its endpoint with its center on the line, set by its curvature, as described
//! in [`graphene_std::vector::gradient_standard`].

use glam::{DAffine2, DVec2};
use graphene_std::vector::gradient_standard::{curvature_radius, radius_curvature};
use std::f64::consts::{FRAC_PI_2, PI};

/// The farthest a drawn contour bows from its chords between the points it's drawn through, in viewport pixels.
const CONTOUR_SAG_TOLERANCE: f64 = 0.25;

/// The most chords a contour is drawn with.
const CONTOUR_MAX_CHORDS: usize = 1024;

/// One of the gradient line's two ends, each with its own contour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientEnd {
	Start,
	End,
}

impl GradientEnd {
	/// Its index in a `[start, end]` pair of curvatures.
	pub fn index(self) -> usize {
		match self {
			Self::Start => 0,
			Self::End => 1,
		}
	}

	/// Its endpoint in gradient space.
	pub fn endpoint(self) -> DVec2 {
		match self {
			Self::Start => DVec2::ZERO,
			Self::End => DVec2::X,
		}
	}

	/// Which way along the gradient line points toward the other end, which a positive curvature bows this end's contour toward.
	fn inward(self) -> f64 {
		match self {
			Self::Start => 1.,
			Self::End => -1.,
		}
	}
}

/// The center of this end's contour in gradient space for its `curvature`, or `None` for a line.
pub fn contour_center(end: GradientEnd, curvature: f64) -> Option<DVec2> {
	let radius = curvature_radius(curvature);
	radius.is_finite().then(|| end.endpoint() + DVec2::new(end.inward() * radius, 0.))
}

/// The curvature that centers this end's contour at `axis_position` along the gradient line, as dragging its center dot there does.
pub fn center_curvature(end: GradientEnd, axis_position: f64) -> f64 {
	radius_curvature((axis_position - end.endpoint().x) * end.inward())
}

/// The curvature of this end's contour through `point`, the circle through it and the endpoint with its center on the gradient line,
/// which is the line across the gradient line where `point` lies across from the endpoint. `None` at the endpoint itself.
pub fn rim_curvature(end: GradientEnd, point: DVec2) -> Option<f64> {
	let offset = point - end.endpoint();
	let distance_squared = offset.length_squared();

	// The inverse of the radius `|offset|² / 2 offset.x`, which stays finite where the radius doesn't
	(distance_squared > 0.).then(|| (2. * offset.x * end.inward() / distance_squared).atan() / FRAC_PI_2)
}

/// The signed radius that resizes this end's contour (from its `curvature`) to bring the place on its rim nearest `grabbed` as near `pointer` as it gets,
/// both in the space `unit_to_viewport` maps to, and where that place lands there. `None` for a line or a point, which no resizing moves a place on.
pub fn rim_resized_toward(end: GradientEnd, curvature: f64, grabbed: DVec2, pointer: DVec2, unit_to_viewport: DAffine2) -> Option<(f64, DVec2)> {
	let radius = curvature_radius(curvature);
	if !radius.is_finite() || radius == 0. {
		return None;
	}
	let inward = DVec2::new(end.inward(), 0.);

	// Each circle through the endpoint is the others scaled about it, so the place keeps its angle around them from the endpoint, measured at the center
	let to_endpoint = -radius * inward;
	let to_grabbed = unit_to_viewport.inverse().transform_point2(grabbed) - end.endpoint() - radius * inward;
	let angle = to_endpoint.perp_dot(to_grabbed).atan2(to_endpoint.dot(to_grabbed));

	// At that angle, the place lies the radius times this from the endpoint, a line the pointer projects onto
	let direction = unit_to_viewport.transform_vector2(inward - DVec2::from_angle(angle).rotate(inward));
	let endpoint = unit_to_viewport.transform_point2(end.endpoint());
	let resized = (pointer - endpoint).dot(direction) / direction.length_squared();
	resized.is_finite().then(|| (resized, endpoint + resized * direction))
}

/// Whether a gradient with these curvatures has a focus to move: a point for its start contour and a circle for its end contour.
pub fn has_focus(curvatures: [f64; 2]) -> bool {
	let end_radius = curvature_radius(curvatures[1]);
	curvature_radius(curvatures[0]) == 0. && end_radius.is_finite() && end_radius != 0.
}

/// A gradient line in the gradient space of the line it replaces, with the curvature it gives the end contour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefocusedLine {
	pub start: DVec2,
	pub end: DVec2,
	pub end_curvature: f64,
}

/// The line of a gradient whose start point (its focus) moves to `focus` while its end circle from `end_curvature` stays put: from the focus through the
/// circle's center to its far side, with the end curvature keeping that circle. A focus on the center keeps `direction`. `None` unless the end is a circle.
pub fn refocused_line(focus: DVec2, end_curvature: f64, direction: DVec2) -> Option<RefocusedLine> {
	let radius = curvature_radius(end_curvature);
	if !radius.is_finite() || radius == 0. {
		return None;
	}
	let (center, size) = (DVec2::new(1. - radius, 0.), radius.abs());

	let to_center = center - focus;
	let distance = to_center.length();
	let direction = if distance > 0. { to_center / distance } else { direction.try_normalize()? };

	Some(RefocusedLine {
		start: focus,
		end: center + direction * size,
		end_curvature: radius_curvature(size / (distance + size)),
	})
}

/// The transform placing a gradient along `line`, given in the gradient space of the `old` transform. Its frame turns and scales uniformly within
/// that space, so a contour that's a circle there keeps its shape, even where `old` stretches it into an ellipse.
pub fn transform_along(old: DAffine2, line: RefocusedLine) -> DAffine2 {
	let x_axis = line.end - line.start;
	old * DAffine2::from_cols(x_axis, x_axis.perp(), line.start)
}

/// One side of the gradient line, across which its perpendicular axis points one way or the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineSide {
	Positive,
	Negative,
}

impl LineSide {
	/// Which way across the gradient line its perpendicular axis points to reach this side.
	pub fn sign(self) -> f64 {
		match self {
			Self::Positive => 1.,
			Self::Negative => -1.,
		}
	}
}

/// The semi-minor axis to this side of this end's circle from its `curvature`, from the circle's center a radius across the gradient line to where
/// a handle stretching the gradient across its line sits, in gradient space. `None` for a line or a point.
pub fn aspect_axis(end: GradientEnd, curvature: f64, side: LineSide) -> Option<[DVec2; 2]> {
	let radius = curvature_radius(curvature).abs();
	let center = contour_center(end, curvature).filter(|_| radius > 0.)?;
	Some([center, center + DVec2::new(0., side.sign() * radius)])
}

/// The transform stretched across its line so the point `handle` in its gradient space lies as far across the line as `pointer` does
/// (in the transform's output space), keeping the line and how far its perpendicular axis leans along it. `None` where it would collapse.
pub fn stretched_transform(transform: DAffine2, handle: DVec2, pointer: DVec2) -> Option<DAffine2> {
	let x_axis = transform.matrix2.x_axis;
	let along = x_axis.try_normalize()?;
	let across = along.perp();

	// The handle lies `handle.y` times the perpendicular axis's span across the line
	let span_across = (pointer - transform.translation).dot(across) / handle.y;
	if !(span_across.abs() > 1e-9 * x_axis.length()) {
		return None;
	}

	let y_axis = along * transform.matrix2.y_axis.dot(along) + across * span_across;
	Some(DAffine2::from_cols(x_axis, y_axis, transform.translation))
}

/// The smallest factor `transform` scales any length by, the least singular value of its linear part.
fn least_scale(transform: DAffine2) -> f64 {
	let [x_axis, y_axis] = [transform.matrix2.x_axis, transform.matrix2.y_axis];
	let determinant = transform.matrix2.determinant().abs();

	// Of the singular values `√(mean ± √(mean² - determinant²))`, the least is the determinant over the greatest, which avoids cancellation
	let mean = (x_axis.length_squared() + y_axis.length_squared()) / 2.;
	let greatest = (mean + (mean * mean - determinant * determinant).max(0.).sqrt()).sqrt();
	if greatest > 0. { determinant / greatest } else { 0. }
}

/// Points through which this end's contour is drawn in the viewport, from `unit_to_viewport`, as far as `reach` viewport pixels from
/// its endpoint along it (or around the whole circle if that's shorter). Empty for a point, or where the transform collapses.
pub fn contour_polyline(end: GradientEnd, curvature: f64, unit_to_viewport: DAffine2, reach: f64) -> Vec<DVec2> {
	let radius = curvature_radius(curvature);
	let endpoint = end.endpoint();

	let least_scale = least_scale(unit_to_viewport);
	if radius == 0. || least_scale <= 0. {
		return Vec::new();
	}

	// A line runs straight across the gradient line through the endpoint
	if radius.is_infinite() {
		let Some(direction) = unit_to_viewport.transform_vector2(DVec2::Y).try_normalize() else {
			return Vec::new();
		};
		let viewport_endpoint = unit_to_viewport.transform_point2(endpoint);
		return vec![viewport_endpoint - direction * reach, viewport_endpoint + direction * reach];
	}

	// Sweep from the endpoint both ways around the circle, by the angle reaching `reach` pixels at the least scale
	let size = radius.abs();
	let sweep = (reach / (size * least_scale)).min(PI);

	// Uniform steps small enough that each chord stays within the sag tolerance, even at twice the longest axis's scale (which bounds the greatest)
	let viewport_radius_bound = size * unit_to_viewport.matrix2.x_axis.length().max(unit_to_viewport.matrix2.y_axis.length()) * 2.;
	let step = (8. * CONTOUR_SAG_TOLERANCE / viewport_radius_bound).sqrt();
	let chords_each_way = ((sweep / step).ceil() as usize).clamp(4, CONTOUR_MAX_CHORDS / 2);
	let chords = 2 * chords_each_way;

	// Measured from the endpoint rather than the center, the points stay precise on huge circles
	(0..=chords)
		.map(|index| {
			let angle = sweep * (2. * index as f64 / chords as f64 - 1.);
			let half_sine = (angle / 2.).sin();
			let offset = DVec2::new(2. * end.inward() * radius * half_sine * half_sine, size * angle.sin());
			unit_to_viewport.transform_point2(endpoint + offset)
		})
		.collect()
}

/// The distance from `point` to the nearest place on the polyline through `points`, or `None` if it has none.
pub fn distance_to_polyline(points: &[DVec2], point: DVec2) -> Option<f64> {
	if let [only] = points {
		return Some(only.distance(point));
	}

	points
		.windows(2)
		.map(|pair| {
			let (start, end) = (pair[0], pair[1]);
			let along = (point - start).dot(end - start) / (end - start).length_squared();
			let nearest = if along.is_finite() { start.lerp(end, along.clamp(0., 1.)) } else { start };
			nearest.distance(point)
		})
		.min_by(f64::total_cmp)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Curvatures through circles of each size and bend, both lines, and the points.
	fn curvatures() -> impl Iterator<Item = f64> {
		(-20..=20).map(|step| step as f64 * 0.05)
	}

	#[test]
	fn a_rim_dragged_to_a_point_takes_the_curvature_of_the_circle_through_it() {
		for end in [GradientEnd::Start, GradientEnd::End] {
			for point in [DVec2::new(0.3, 0.4), DVec2::new(-0.7, 1.2), DVec2::new(2.5, -0.25), DVec2::new(0.5, 3.)] {
				let curvature = rim_curvature(end, point).unwrap();

				// The contour of that curvature passes through the point, centered on the gradient line
				let center = contour_center(end, curvature).unwrap();
				assert!(center.y == 0.);
				let radius = center.distance(end.endpoint());
				assert!((center.distance(point) - radius).abs() < 1e-9 * radius.max(1.), "{end:?} through {point}: curvature {curvature}");
			}

			// Straight across from the endpoint is the line, and either side of it bends toward that side
			let across = end.endpoint() + DVec2::Y;
			assert_eq!(rim_curvature(end, across), Some(0.));
			let inward = DVec2::new(end.inward() * 0.1, 0.);
			assert!(rim_curvature(end, across + inward).unwrap() > 0.);
			assert!(rim_curvature(end, across - inward).unwrap() < 0.);

			// The endpoint is on every contour, so it sets none
			assert_eq!(rim_curvature(end, end.endpoint()), None);
		}
	}

	#[test]
	fn a_rim_dragged_along_its_own_contour_keeps_its_curvature() {
		for end in [GradientEnd::Start, GradientEnd::End] {
			for curvature in curvatures().filter(|curvature| curvature.abs() != 1.) {
				for point in contour_polyline(end, curvature, DAffine2::IDENTITY, 3.) {
					// Every point but the endpoint sets the curvature back, as a line's points beside the endpoint do
					if point.distance(end.endpoint()) < 1e-6 {
						continue;
					}
					let found = rim_curvature(end, point).unwrap();
					assert!((found - curvature).abs() < 1e-9, "{end:?} curvature {curvature} at {point}: {found}");
				}
			}
		}
	}

	#[test]
	fn a_center_dragged_along_the_line_takes_the_curvature_centered_there() {
		for end in [GradientEnd::Start, GradientEnd::End] {
			for curvature in curvatures().filter(|&curvature| curvature != 0.) {
				let center = contour_center(end, curvature).unwrap();
				let found = center_curvature(end, center.x);

				// A point is both -1 and 1, which the drag settles at -1
				let expected = if curvature.abs() == 1. { -1. } else { curvature };
				assert!((found - expected).abs() < 1e-9, "{end:?} curvature {curvature}: {found}");
			}

			// Toward the other end bows toward it, and onto the endpoint is a point
			assert!(center_curvature(end, 0.5) > 0.);
			assert!(center_curvature(end, end.endpoint().x - end.inward()) < 0.);
			assert_eq!(center_curvature(end, end.endpoint().x), -1.);
		}

		// The start contour centered at the end point, and the end contour at the start point, are each the circle of radius 1 between them
		assert!((center_curvature(GradientEnd::Start, 1.) - 0.5).abs() < 1e-12);
		assert!((center_curvature(GradientEnd::End, 0.) - 0.5).abs() < 1e-12);
	}

	/// The center and radius of the end circle of a gradient along `line`, in the gradient space `line` is given in.
	fn end_circle(line: RefocusedLine) -> (DVec2, f64) {
		let radius = curvature_radius(line.end_curvature);
		(line.start.lerp(line.end, 1. - radius), radius.abs() * line.start.distance(line.end))
	}

	#[test]
	fn a_moved_focus_keeps_the_end_circle_in_place() {
		// The end circle of radius 0.75 centered at 0.25, with foci inside it, outside it, and behind its center
		let end_curvature = radius_curvature(0.75);
		let (center, radius) = (DVec2::new(0.25, 0.), 0.75);
		for focus in [DVec2::new(0.1, 0.3), DVec2::new(-0.2, -0.4), DVec2::new(3., 2.), DVec2::new(0.9, 0.), DVec2::new(-5., 0.)] {
			let line = refocused_line(focus, end_curvature, DVec2::X).unwrap();
			assert_eq!(line.start, focus);

			let (new_center, new_radius) = end_circle(line);
			assert!(new_center.distance(center) < 1e-12 && (new_radius - radius).abs() < 1e-12, "focus {focus}: {line:?}");

			// The line runs on through the center to the circle's far side
			assert!((line.end.distance(focus) - (focus.distance(center) + radius)).abs() < 1e-12, "focus {focus}: {line:?}");
		}

		// A focus off the circle's line still aims the line through its center
		let line = refocused_line(DVec2::new(0.25, 2.), end_curvature, DVec2::X).unwrap();
		assert!(line.end.abs_diff_eq(DVec2::new(0.25, -0.75), 1e-12));
	}

	#[test]
	fn a_focus_on_the_center_keeps_the_direction_and_makes_the_radial_form() {
		let end_curvature = radius_curvature(0.75);
		let line = refocused_line(contour_center(GradientEnd::End, end_curvature).unwrap(), end_curvature, DVec2::new(0., 2.)).unwrap();
		assert_eq!(line.end_curvature, 0.5);
		assert!(line.end.abs_diff_eq(DVec2::new(0.25, 0.75), 1e-12));
		assert_eq!(
			graphene_std::vector::style::GradientForm::from_curvatures([-1., line.end_curvature]),
			Some(graphene_std::vector::style::GradientForm::Radial)
		);

		// Only an end circle has a focus to move around
		assert!(has_focus([-1., 0.5]) && has_focus([1., -0.3]));
		assert!(!has_focus([0., 0.5]) && !has_focus([-1., 0.]) && !has_focus([-1., 1.]));
		assert_eq!(refocused_line(DVec2::ZERO, 0., DVec2::X), None);
	}

	#[test]
	fn a_refocused_transform_keeps_an_elliptical_end_contour_in_place() {
		// A radial gradient squashed to half its height and skewed, whose focus moves off its line
		let old = DAffine2::from_cols(DVec2::new(100., 20.), DVec2::new(-5., 50.), DVec2::new(30., 40.));
		let line = refocused_line(DVec2::new(0.3, 0.4), 0.5, DVec2::X).unwrap();
		let new = transform_along(old, line);

		// The end contour's points land on the same ellipse before and after (within its chords' sag), though spread differently around it
		let before = contour_polyline(GradientEnd::End, 0.5, old, 1e6);
		let after = contour_polyline(GradientEnd::End, line.end_curvature, new, 1e6);
		for point in after {
			assert!(distance_to_polyline(&before, point).unwrap() <= CONTOUR_SAG_TOLERANCE, "{point} left the ellipse");
		}
		assert!(new.transform_point2(DVec2::ZERO).abs_diff_eq(old.transform_point2(DVec2::new(0.3, 0.4)), 1e-9));
	}

	/// Asserts that an aspect axis exists and matches the `expected` center and handle, within rounding.
	fn assert_axis_near(axis: Option<[DVec2; 2]>, expected: [DVec2; 2]) {
		let Some(axis) = axis else { panic!("expected the axis {expected:?}, but there was none") };
		assert!(axis.iter().zip(expected).all(|(point, expected)| point.abs_diff_eq(expected, 1e-12)), "{axis:?} isn't {expected:?}");
	}

	#[test]
	fn each_end_circle_has_an_aspect_handle_a_radius_to_either_side_of_its_center() {
		use LineSide::{Negative, Positive};

		// The radial form's end circle around the start point, but not its start point
		assert_axis_near(aspect_axis(GradientEnd::End, 0.5, Positive), [DVec2::ZERO, DVec2::Y]);
		assert_axis_near(aspect_axis(GradientEnd::End, 0.5, Negative), [DVec2::ZERO, -DVec2::Y]);
		assert_eq!(aspect_axis(GradientEnd::Start, -1., Positive), None);

		// Each of two crossing circles, and a huge nearly flat one
		let radius = curvature_radius(0.6);
		assert_axis_near(aspect_axis(GradientEnd::Start, 0.6, Positive), [DVec2::new(radius, 0.), DVec2::new(radius, radius)]);
		assert_axis_near(aspect_axis(GradientEnd::End, 0.6, Negative), [DVec2::new(1. - radius, 0.), DVec2::new(1. - radius, -radius)]);
		assert!(aspect_axis(GradientEnd::End, 1e-3, Positive).is_some_and(|[_, handle]| handle.y > 100.));

		// Lines and points have none
		for end in [GradientEnd::Start, GradientEnd::End] {
			for curvature in [0., 1., -1.] {
				for side in [Positive, Negative] {
					assert_eq!(aspect_axis(end, curvature, side), None, "{end:?} curvature {curvature} {side:?}");
				}
			}
		}
	}

	#[test]
	fn stretching_moves_each_aspect_handle_across_the_line_and_keeps_the_line() {
		// A skewed gradient, its perpendicular axis leaning along the line
		let transform = DAffine2::from_cols(DVec2::new(80., 60.), DVec2::new(-50., 70.), DVec2::new(10., 20.));
		let along = transform.matrix2.x_axis.normalize();

		// The radial form's handles and those of two crossing circles of different sizes, each pulled to its own side of the line
		let axes = [(GradientEnd::End, 0.5), (GradientEnd::Start, 0.6), (GradientEnd::End, 0.3)];
		let handles = axes
			.into_iter()
			.flat_map(|(end, curvature)| [LineSide::Positive, LineSide::Negative].map(|side| (aspect_axis(end, curvature, side).unwrap()[1], side)));
		for (handle, side) in handles {
			let pointer = transform.transform_point2(DVec2::new(0.4, side.sign() * 0.7));
			let stretched = stretched_transform(transform, handle, pointer).unwrap();
			assert!(stretched.matrix2.determinant() * transform.matrix2.determinant() > 0., "the gradient shouldn't mirror");
			for point in [DVec2::ZERO, DVec2::X] {
				assert!(stretched.transform_point2(point).abs_diff_eq(transform.transform_point2(point), 1e-9));
			}

			// The handle lands as far across the line as the pointer, sliding only across it, and the lean along the line stays
			let (old_handle, new_handle) = (transform.transform_point2(handle), stretched.transform_point2(handle));
			assert!(((new_handle - transform.translation).dot(along.perp()) - (pointer - transform.translation).dot(along.perp())).abs() < 1e-9);
			assert!((new_handle - old_handle).dot(along).abs() < 1e-9);
			assert!((stretched.matrix2.y_axis.dot(along) - transform.matrix2.y_axis.dot(along)).abs() < 1e-9);

			// Onto the line, it would collapse
			assert_eq!(stretched_transform(transform, handle, transform.transform_point2(DVec2::new(0.5, 0.))), None);
		}
	}

	#[test]
	fn contours_are_drawn_through_their_endpoints_out_to_their_reach() {
		let unit_to_viewport = DAffine2::from_scale_angle_translation(DVec2::new(200., 100.), 0.3, DVec2::new(40., 60.));
		for end in [GradientEnd::Start, GradientEnd::End] {
			let endpoint = unit_to_viewport.transform_point2(end.endpoint());

			// A point draws nothing, and a line is one long chord through the endpoint
			assert!(contour_polyline(end, 1., unit_to_viewport, 500.).is_empty());
			let line = contour_polyline(end, 0., unit_to_viewport, 500.);
			assert_eq!(line.len(), 2);
			assert!(distance_to_polyline(&line, endpoint).unwrap() < 1e-9);

			// A small circle is drawn whole, closing on itself, and a huge one only as far as its reach, nearly straight
			let small = contour_polyline(end, 0.5, unit_to_viewport, 500.);
			assert!(small.first().unwrap().distance(*small.last().unwrap()) < 1e-6);
			let huge = contour_polyline(end, 1e-6, unit_to_viewport, 500.);
			let farthest = huge.iter().map(|point| point.distance(endpoint)).fold(0., f64::max);
			assert!((400. ..=1000.).contains(&farthest), "a huge circle should reach about 500 pixels, not {farthest}");

			for polyline in [small, huge] {
				assert!(distance_to_polyline(&polyline, endpoint).unwrap() < 1e-6);
			}
		}
	}
}
