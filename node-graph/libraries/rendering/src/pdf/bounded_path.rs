//! Cuts off paths far from the page, where some PDF viewers clamp coordinates, bending what crosses the page.

use kurbo::{BezPath, PathEl, Point};
use std::borrow::Cow;

/// How far a curve can reach and still be followed by a polyline, past which it becomes a line.
const MAX_CURVE_COORDINATE: f64 = 1e7;
/// How closely the polylines standing in for the curves of clipped subpaths follow them, in points.
const POLYLINE_TOLERANCE: f64 = 0.01;

/// The axes and sides of the half-planes that bound the coordinates written to a PDF, by the axis index and the sign of its bound.
const BOUNDING_HALF_PLANES: [(usize, f64); 4] = [(0, 1.), (0, -1.), (1, 1.), (1, -1.)];

/// The path with each subpath reaching past `limit` along either axis clipped to that bound, keeping the direction of every edge it cuts.
/// The curves of those subpaths become fine polylines.
/// A `closed` path is clipped as the area it fills, and an open one as the lines it strokes.
pub(super) fn clipped_to_bounds(path: &BezPath, limit: f64, closed: bool) -> Cow<'_, BezPath> {
	let within = |limit: f64| move |point: &Point| point.x.abs() <= limit && point.y.abs() <= limit;
	let within_bounds = within(limit);
	let element_points = |element: &PathEl| match *element {
		PathEl::MoveTo(p) | PathEl::LineTo(p) => vec![p],
		PathEl::QuadTo(p1, p2) => vec![p1, p2],
		PathEl::CurveTo(p1, p2, p3) => vec![p1, p2, p3],
		PathEl::ClosePath => Vec::new(),
	};
	if path.elements().iter().all(|element| element_points(element).iter().all(within_bounds)) {
		return Cow::Borrowed(path);
	}

	let mut result = BezPath::new();
	for subpath in path.elements().chunk_by(|_, next| !matches!(next, PathEl::MoveTo(_))) {
		if subpath.iter().all(|element| element_points(element).iter().all(within_bounds)) {
			result.extend(subpath.iter().copied());
			continue;
		}

		// The subpath as a polyline
		let mut vertices = Vec::new();
		let mut current = Point::ORIGIN;
		for element in subpath {
			let segment = match *element {
				PathEl::MoveTo(p) => {
					current = p;
					vertices.push(p);
					continue;
				}
				PathEl::ClosePath => continue,
				PathEl::LineTo(p) => kurbo::PathSeg::Line(kurbo::Line::new(current, p)),
				PathEl::QuadTo(p1, p2) => kurbo::PathSeg::Quad(kurbo::QuadBez::new(current, p1, p2)),
				PathEl::CurveTo(p1, p2, p3) => kurbo::PathSeg::Cubic(kurbo::CubicBez::new(current, p1, p2, p3)),
			};
			let start = current;
			current = element.end_point().unwrap_or(current);

			let within_reach = within(MAX_CURVE_COORDINATE);
			if within_reach(&start) && element_points(element).iter().all(within_reach) {
				kurbo::flatten(BezPath::from_path_segments(std::iter::once(segment)), POLYLINE_TOLERANCE, |element| {
					if let PathEl::LineTo(p) = element {
						vertices.push(p);
					}
				});
			} else {
				vertices.push(current);
			}
		}

		if closed {
			let clipped = clipped_polygon(vertices, limit);
			if let [first, rest @ ..] = clipped.as_slice() {
				result.move_to(*first);
				rest.iter().for_each(|&point| result.line_to(point));
				result.close_path();
			}
		} else {
			if matches!(subpath.last(), Some(PathEl::ClosePath))
				&& let Some(&first) = vertices.first()
			{
				vertices.push(first);
			}
			for pair in vertices.windows(2) {
				let Some((start, end)) = clipped_segment(pair[0], pair[1], limit) else { continue };
				if result.elements().last().and_then(|element| element.end_point()) != Some(start) {
					result.move_to(start);
				}
				result.line_to(end);
			}
		}
	}

	Cow::Owned(result)
}

/// The point where the line from `inside` to `outside` crosses one of the bounding half-planes, landing exactly on it.
fn bound_crossing(inside: Point, outside: Point, (axis, sign): (usize, f64), limit: f64) -> Point {
	let coordinate = |point: Point| sign * if axis == 0 { point.x } else { point.y };
	let t = (limit - coordinate(inside)) / (coordinate(outside) - coordinate(inside));

	// Interpolated from the inside point, which stays precise when the outside one is unboundedly far
	let mut crossing = inside + (outside - inside) * t;
	if axis == 0 {
		crossing.x = sign * limit;
	} else {
		crossing.y = sign * limit;
	}
	crossing
}

/// A polygon clipped to the bounding half-planes by Sutherland-Hodgman clipping, in O(vertices).
fn clipped_polygon(mut vertices: Vec<Point>, limit: f64) -> Vec<Point> {
	for half_plane in BOUNDING_HALF_PLANES {
		let (axis, sign) = half_plane;
		let inside = |point: Point| sign * if axis == 0 { point.x } else { point.y } <= limit;

		let mut clipped = Vec::with_capacity(vertices.len() + 4);
		for (index, &current) in vertices.iter().enumerate() {
			let previous = vertices[(index + vertices.len() - 1) % vertices.len()];
			match (inside(previous), inside(current)) {
				(true, true) => clipped.push(current),
				(true, false) => clipped.push(bound_crossing(previous, current, half_plane, limit)),
				(false, true) => {
					clipped.push(bound_crossing(current, previous, half_plane, limit));
					clipped.push(current);
				}
				(false, false) => {}
			}
		}
		vertices = clipped;
	}
	vertices
}

/// A line segment clipped to the bounding half-planes, or `None` if none of it lies within them.
fn clipped_segment(mut start: Point, mut end: Point, limit: f64) -> Option<(Point, Point)> {
	for half_plane in BOUNDING_HALF_PLANES {
		let (axis, sign) = half_plane;
		let inside = |point: Point| sign * if axis == 0 { point.x } else { point.y } <= limit;

		match (inside(start), inside(end)) {
			(true, true) => {}
			(true, false) => end = bound_crossing(start, end, half_plane, limit),
			(false, true) => start = bound_crossing(end, start, half_plane, limit),
			(false, false) => return None,
		}
	}
	Some((start, end))
}

#[cfg(test)]
mod tests {
	use super::*;
	use kurbo::{Affine, Circle, Shape, Vec2};

	#[test]
	fn far_geometry_is_clipped_without_bending_its_edges() {
		let (start, end) = clipped_segment(Point::ORIGIN, Point::new(3e7, 1e7), 1e4).expect("the segment crosses into the bounds");
		assert_eq!(start, Point::ORIGIN);
		assert!((end - Point::new(1e4, 1e4 / 3.)).hypot() < 1e-6, "{end:?}");

		// A strip reaching far past the bounds keeps running through the page along its own turned direction
		let strip = kurbo::Rect::new(-1e9, -10., 1e9, 10.).to_path(0.1);
		let placed = Affine::translate((96., 48.)) * Affine::rotate(0.5) * strip;

		let clipped = clipped_to_bounds(&placed, 1e4, true);
		let along_strip = Vec2::from_angle(0.5) * 1000.;
		for point in [Point::new(96., 48.), Point::new(96., 48.) + along_strip, Point::new(96., 48.) - along_strip] {
			assert!(clipped.contains(point), "{point:?} isn't in {clipped:?}");
		}
		assert!(!clipped.contains(Point::new(96., 48.) + along_strip.turn_90() * 0.1));
		assert!(clipped.bounding_box().max_x() <= 1e4 && clipped.bounding_box().min_y() >= -1e4);
	}

	#[test]
	fn curves_reaching_past_the_bounds_keep_their_shape_near_the_page() {
		// A circle passing through the origin, far larger than the bounds
		let circle = Circle::new((0., 1e5), 1e5).to_path(1e-3);
		let clipped = clipped_to_bounds(&circle, 1e4, true);

		for x in [-500_f64, 0., 500.] {
			let edge = 1e5 - (1e10 - x * x).sqrt();
			assert!(
				clipped.contains(Point::new(x, edge + 0.05)) && !clipped.contains(Point::new(x, edge - 0.05)),
				"the edge at {x} should stay at {edge}"
			);
		}
	}
}
