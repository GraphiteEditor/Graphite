//! Geometry of the Gradient tool's gizmos for each end's contour, in gradient space, where the gradient line runs from the start point
//! at the origin to the end point at (1, 0). Each contour passes through its endpoint with its center on the line, set by its curvature
//! curvature, as described in [`graphene_std::vector::gradient_standard`].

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
