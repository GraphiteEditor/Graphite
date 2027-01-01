//! Preparing outlines to be arranged in the plane together.

use crate::quantize_segment;
use smallvec::{SmallVec, smallvec};
use vector_types::kurbo::{Affine, BezPath, CubicBez, Line, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Point, QuadBez, Rect, Shape};

/// A union-find forest over the integers below its size.
pub(crate) struct DisjointSets {
	parent: Vec<usize>,
}

impl DisjointSets {
	pub(crate) fn new(size: usize) -> Self {
		Self { parent: (0..size).collect() }
	}

	pub(crate) fn find(&mut self, mut element: usize) -> usize {
		while self.parent[element] != element {
			self.parent[element] = self.parent[self.parent[element]];
			element = self.parent[element];
		}
		element
	}

	pub(crate) fn union(&mut self, a: usize, b: usize) {
		let (a, b) = (self.find(a), self.find(b));
		if a != b {
			self.parent[a] = b;
		}
	}
}

/// The signed area of a path, measured about its first point so that far from the origin, rounding can't swamp a small one.
fn local_area(path: &BezPath) -> f64 {
	let Some(origin) = path.elements().first().and_then(|element| element.end_point()) else {
		return 0.;
	};
	(Affine::translate(-origin.to_vec2()) * path.clone()).area()
}

/// Whether the loop encloses more than the sweep's tolerance does, rather than being where nearly coincident edges meet.
pub(crate) fn encloses_area(outline: &BezPath, epsilon: f64) -> bool {
	local_area(outline).abs() > epsilon * epsilon
}

/// Makes anchors that are meant to meet do so exactly, so a path ending on another divides what it should.
pub(crate) fn meet_exactly(subpaths: &mut [BezPath], epsilon: f64) {
	weld_anchors(subpaths, epsilon);
	split_at_nearby_anchors(subpaths, epsilon);
}

/// Snaps the anchors of subpaths that lie within `tolerance` of an earlier one onto it, so outlines meant to meet
/// do so exactly instead of leaving slivers or gaps between them. Takes linear time.
fn weld_anchors(subpaths: &mut [BezPath], tolerance: f64) {
	let cell_of = |point: Point| ((point.x / tolerance).floor() as i64, (point.y / tolerance).floor() as i64);
	let mut anchors: std::collections::HashMap<(i64, i64), SmallVec<[Point; 2]>> = Default::default();
	// Points starting out the same end up the same, whichever anchor near them was found first
	let mut welded: std::collections::HashMap<(u64, u64), Point> = Default::default();
	let mut weld = |point: &mut Point| {
		// Positive and negative zero are the same point
		let bits = |coordinate: f64| if coordinate == 0. { 0_u64 } else { coordinate.to_bits() };
		let original = (bits(point.x), bits(point.y));
		if let Some(&anchor) = welded.get(&original) {
			*point = anchor;
			return;
		}

		let (x, y) = cell_of(*point);
		let neighbors = (-1..=1).flat_map(|dx| (-1..=1).map(move |dy| (x + dx, y + dy)));
		let existing = neighbors
			.filter_map(|cell| anchors.get(&cell))
			.flatten()
			.find(|anchor| (**anchor - *point).hypot() <= tolerance)
			.copied();
		match existing {
			Some(anchor) => *point = anchor,
			None => anchors.entry((x, y)).or_default().push(*point),
		}
		welded.insert(original, *point);
	};

	for subpath in subpaths {
		for element in subpath.elements_mut() {
			match element {
				PathEl::MoveTo(point) | PathEl::LineTo(point) | PathEl::QuadTo(_, point) | PathEl::CurveTo(_, _, point) => weld(point),
				PathEl::ClosePath => {}
			}
		}
	}
}

/// Splits each segment where an anchor lies within `tolerance` of it, away from its ends, placing the new anchor exactly there,
/// so an outline running along part of an edge or with a corner on it meets that edge exactly.
/// Takes O(n log n) time for n anchors when few lie in any segment's bounds, but O(n²) when many do, as for long parallel diagonals.
fn split_at_nearby_anchors(subpaths: &mut [BezPath], tolerance: f64) {
	// Every anchor, ordered by x and by y, so the anchors near a segment are found along whichever axis has fewer in its range.
	// Each segment's end covers every anchor of a closed subpath, while an open one adds its start.
	let mut by_x: Vec<Point> = subpaths
		.iter()
		.flat_map(|subpath| {
			let open_start = (subpath.elements().last() != Some(&PathEl::ClosePath))
				.then(|| subpath.segments().next().map(|segment| segment.start()))
				.flatten();
			open_start.into_iter().chain(subpath.segments().map(|segment| segment.end()))
		})
		.collect();
	let mut by_y = by_x.clone();
	by_x.sort_by(|a, b| a.x.total_cmp(&b.x));
	by_y.sort_by(|a, b| a.y.total_cmp(&b.y));
	fn within(sorted: &[Point], low: f64, high: f64, coordinate: fn(&Point) -> f64) -> &[Point] {
		let start = sorted.partition_point(|point| coordinate(point) < low);
		let end = sorted.partition_point(|point| coordinate(point) <= high);
		&sorted[start..end.max(start)]
	}

	const MANY: usize = 16;
	for subpath in subpaths {
		let mut split = BezPath::new();
		let mut changed = false;

		for segment in subpath.segments() {
			if split.elements().is_empty() {
				split.move_to(segment.start());
			}

			let bounds = segment.bounding_box().inflate(tolerance, tolerance);
			let along_x = within(&by_x, bounds.x0, bounds.x1, |point| point.x);
			let along_y = within(&by_y, bounds.y0, bounds.y1, |point| point.y);
			let nearby = if along_x.len() <= along_y.len() { along_x } else { along_y };
			let mut nearby: Vec<Point> = nearby.iter().copied().filter(|&point| bounds.contains(point)).collect();

			// Few of the anchors in the box around a whole curve are in one around a stretch of it, as with rings inside of each other
			if nearby.len() > MANY {
				let stretches: SmallVec<[Rect; 8]> = stretch_bounds(&segment).into_iter().map(|bounds| bounds.inflate(2. * tolerance, 2. * tolerance)).collect();
				nearby.retain(|&point| stretches.iter().any(|stretch| stretch.contains(point)));
			}

			let mut cuts: Vec<(f64, Point)> = nearby
				.iter()
				.filter(|&&point| (point - segment.start()).hypot() > tolerance && (point - segment.end()).hypot() > tolerance)
				.filter_map(|&point| {
					let nearest = segment.nearest(point, tolerance * 1e-3);
					(nearest.distance_sq <= tolerance * tolerance).then_some((nearest.t, point))
				})
				.collect();
			cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
			cuts.dedup_by(|a, b| (a.1 - b.1).hypot() <= tolerance);

			// Each piece ends exactly on the anchor it was cut at
			let mut start = 0.;
			for &(t, point) in &cuts {
				split.push(with_end(segment.subsegment(start..t), point).as_path_el());
				start = t;
			}
			split.push(segment.subsegment(start..1.).as_path_el());
			changed |= !cuts.is_empty();
		}

		if changed {
			if subpath.elements().last() == Some(&PathEl::ClosePath) {
				split.close_path();
			}
			*subpath = split;
		}
	}
}

/// The segment with its end moved to the point, carrying the last handle along with it.
fn with_end(segment: PathSeg, end: Point) -> PathSeg {
	match segment {
		PathSeg::Line(line) => PathSeg::Line(Line::new(line.p0, end)),
		PathSeg::Quad(quad) => PathSeg::Quad(QuadBez::new(quad.p0, quad.p1, end)),
		PathSeg::Cubic(cubic) => PathSeg::Cubic(CubicBez::new(cubic.p0, cubic.p1, cubic.p2 + (end - cubic.p3), end)),
	}
}

/// The segment as a line if its every handle rests on an anchor, so the pieces cut from it have no handles to bend them.
fn without_retracted_handles(segment: PathSeg) -> PathSeg {
	let (start, end) = (segment.start(), segment.end());
	let retracted = match segment {
		PathSeg::Line(_) => false,
		PathSeg::Quad(quad) => quad.p1 == start || quad.p1 == end,
		PathSeg::Cubic(cubic) => cubic.p1 == start && cubic.p2 == end,
	};
	if retracted { PathSeg::Line(Line::new(start, end)) } else { segment }
}

pub(crate) fn quantized(path: &BezPath) -> BezPath {
	let mut result = BezPath::new();
	for subpath in split_subpaths(path) {
		let closed_subpath = subpath.elements().last() == Some(&PathEl::ClosePath);
		let mut first = true;
		for segment in subpath.segments() {
			let quantized = without_retracted_handles(quantize_segment(segment));
			if first {
				first = false;
				result.move_to(quantized.start());
			}
			result.push(quantized.as_path_el());
		}
		if !first && closed_subpath {
			result.close_path();
		}
	}
	result
}

/// Splits a path into its subpaths, each starting at a move.
pub(crate) fn split_subpaths(path: &BezPath) -> Vec<BezPath> {
	let mut subpaths: Vec<BezPath> = Vec::new();
	for element in path.iter() {
		if matches!(element, PathEl::MoveTo(_)) || subpaths.is_empty() {
			subpaths.push(BezPath::new());
		}
		if let Some(subpath) = subpaths.last_mut() {
			subpath.push(element);
		}
	}
	subpaths
}

/// The bounds of stretches making up the segment, in order, which hold less that's far from it than its own bounds do if it's a curve.
fn stretch_bounds(segment: &PathSeg) -> SmallVec<[Rect; 8]> {
	const STRETCHES: usize = 8;
	if let PathSeg::Line(line) = segment {
		return smallvec![line.bounding_box()];
	}

	let at = |index: usize| index as f64 / STRETCHES as f64;
	(0..STRETCHES).map(|index| segment.subsegment(at(index)..at(index + 1)).bounding_box()).collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn handles_resting_on_their_anchors_are_dropped() {
		let (start, end) = (Point::new(0., 0.), Point::new(30., 40.));
		for handles in [vec![start], vec![end], vec![start, end]] {
			let mut path = BezPath::new();
			path.move_to(start);
			match handles[..] {
				[handle] => path.quad_to(handle, end),
				_ => path.curve_to(handles[0], handles[1], end),
			}
			assert_eq!(quantized(&path).segments().collect::<Vec<_>>(), [PathSeg::Line(Line::new(start, end))]);
		}
	}
}
