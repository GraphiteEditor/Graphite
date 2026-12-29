//! Preparing outlines to be arranged in the plane together.

use crate::quantize_segment;
use vector_types::kurbo::{BezPath, Line, ParamCurve, PathEl, PathSeg};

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

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::kurbo::Point;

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
