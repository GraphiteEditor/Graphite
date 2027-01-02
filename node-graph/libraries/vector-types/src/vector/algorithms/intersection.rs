use super::consts::MIN_SEPARATION_VALUE;
use kurbo::{BezPath, DEFAULT_ACCURACY, PathSeg, Shape};
use lyon_geom::{CubicBezierSegment, Point};

/// Converts a kurbo cubic bezier to a lyon_geom CubicBezierSegment
fn kurbo_cubic_to_lyon(cubic: kurbo::CubicBez) -> CubicBezierSegment<f64> {
	CubicBezierSegment {
		from: Point::new(cubic.p0.x, cubic.p0.y),
		ctrl1: Point::new(cubic.p1.x, cubic.p1.y),
		ctrl2: Point::new(cubic.p2.x, cubic.p2.y),
		to: Point::new(cubic.p3.x, cubic.p3.y),
	}
}

/// Fast cubic-cubic intersection using lyon_geom's analytical approach
fn cubic_cubic_intersections_lyon(cubic1: kurbo::CubicBez, cubic2: kurbo::CubicBez) -> Vec<(f64, f64)> {
	let lyon_cubic1 = kurbo_cubic_to_lyon(cubic1);
	let lyon_cubic2 = kurbo_cubic_to_lyon(cubic2);

	lyon_cubic1.cubic_intersections_t(&lyon_cubic2).to_vec()
}

/// Calculates the intersection points the bezpath has with a given segment and returns a list of `(usize, f64)` tuples,
/// where the `usize` represents the index of the segment in the bezpath, and the `f64` represents the `t`-value local to
/// that segment where the intersection occurred.
///
/// `minimum_separation` is the minimum difference that two adjacent `t`-values must have when comparing adjacent `t`-values in sorted order.
fn bezpath_and_segment_intersections(bezpath: &BezPath, segment: PathSeg, minimum_separation: Option<f64>) -> Vec<(usize, f64)> {
	bezpath
		.segments()
		.enumerate()
		.flat_map(|(index, this_segment)| {
			filtered_segment_intersections(this_segment, segment, minimum_separation)
				.into_iter()
				.map(|t| (index, t))
				.collect::<Vec<(usize, f64)>>()
		})
		.collect()
}

/// Calculates the intersection points the bezpath has with another given bezpath and returns a list of parametric `t`-values.
pub(crate) fn bezpath_intersections(bezpath1: &BezPath, bezpath2: &BezPath, minimum_separation: Option<f64>) -> Vec<(usize, f64)> {
	let mut intersection_t_values: Vec<(usize, f64)> = bezpath2.segments().flat_map(|bezier| bezpath_and_segment_intersections(bezpath1, bezier, minimum_separation)).collect();

	intersection_t_values.sort_by(|a, b| a.partial_cmp(b).unwrap());
	intersection_t_values
}

/// Calculates the intersection points the segment has with another given segment and returns a list of parametric `t`-values.
/// Curves have none where they meet end to end, or where they're the same.
fn segment_intersections(segment1: PathSeg, segment2: PathSeg) -> Vec<(f64, f64)> {
	match (segment1, segment2) {
		(PathSeg::Line(line), segment2) => segment2.intersect_line(line).iter().map(|i| (i.line_t, i.segment_t)).collect(),
		(segment1, PathSeg::Line(line)) => segment1.intersect_line(line).iter().map(|i| (i.segment_t, i.line_t)).collect(),
		// A quadratic raised to a cubic is the same curve, with the same parameters
		(segment1, segment2) => cubic_cubic_intersections_lyon(segment1.to_cubic(), segment2.to_cubic()),
	}
}

/// The box around the segment's control points, which holds all of it.
pub fn control_box(path_seg: PathSeg) -> kurbo::Rect {
	use kurbo::Rect;
	match path_seg {
		PathSeg::Line(line) => kurbo::Rect::from_points(line.p0, line.p1),
		PathSeg::Quad(quad_bez) => {
			let r1 = Rect::from_points(quad_bez.p0, quad_bez.p1);
			let r2 = Rect::from_points(quad_bez.p1, quad_bez.p2);
			r1.union(r2)
		}
		PathSeg::Cubic(cubic_bez) => {
			let r1 = Rect::from_points(cubic_bez.p0, cubic_bez.p1);
			let r2 = Rect::from_points(cubic_bez.p2, cubic_bez.p3);
			r1.union(r2)
		}
	}
}

// TODO: Use an `impl Iterator` return type instead of a `Vec`
/// Returns a list of filtered parametric `t` values that correspond to intersection points between the current bezier segment and the provided one
/// such that the difference between adjacent `t` values in sorted order is greater than some minimum separation value. If the difference
/// between 2 adjacent `t` values is less than the minimum difference, the filtering takes the larger `t` value and discards the smaller `t` value.
/// The returned `t` values are with respect to the current bezier segment, not the provided parameter.
/// If the provided segment is linear, then zero intersection points will be returned along colinear segments.
///
/// `minimum_separation` is the minimum difference between adjacent `t` values in sorted order.
pub fn filtered_segment_intersections(segment1: PathSeg, segment2: PathSeg, minimum_separation: Option<f64>) -> Vec<f64> {
	let mut intersection_t_values = segment_intersections(segment1, segment2);
	intersection_t_values.sort_by(|a, b| a.partial_cmp(b).unwrap());

	intersection_t_values.iter().map(|x| x.0).fold(Vec::new(), |mut accumulator, t| {
		if !accumulator.is_empty() && (accumulator.last().unwrap() - t).abs() < minimum_separation.unwrap_or(MIN_SEPARATION_VALUE) {
			accumulator.pop();
		}
		accumulator.push(t);
		accumulator
	})
}

// TODO: Use an `impl Iterator` return type instead of a `Vec`
/// Returns a list of pairs of filtered parametric `t` values that correspond to intersection points between the current bezier curve and the provided
/// one such that the difference between adjacent `t` values in sorted order is greater than some minimum separation value. If the difference between
/// two adjacent `t` values is less than the minimum difference, the filtering takes the larger `t` value and discards the smaller `t` value.
/// The first value in pair is with respect to the current bezier and the second value in pair is with respect to the provided parameter.
/// If the provided curve is linear, then zero intersection points will be returned along colinear segments.
///
/// `minimum_separation` is the minimum difference between adjacent `t` values in sorted order
pub(crate) fn filtered_all_segment_intersections(segment1: PathSeg, segment2: PathSeg, minimum_separation: Option<f64>) -> Vec<(f64, f64)> {
	let mut intersection_t_values = segment_intersections(segment1, segment2);
	intersection_t_values.sort_by(|a, b| (a.0 + a.1).partial_cmp(&(b.0 + b.1)).unwrap());

	intersection_t_values.iter().fold(Vec::new(), |mut accumulator, t| {
		if !accumulator.is_empty()
			&& (accumulator.last().unwrap().0 - t.0).abs() < minimum_separation.unwrap_or(MIN_SEPARATION_VALUE)
			&& (accumulator.last().unwrap().1 - t.1).abs() < minimum_separation.unwrap_or(MIN_SEPARATION_VALUE)
		{
			accumulator.pop();
		}
		accumulator.push(*t);
		accumulator
	})
}

/// The intersections between the pieces of two lists, each given with the range of parameters it covers, which those returned are of.
fn intersections_between_pieces(pieces1: &[(f64, f64, PathSeg)], pieces2: &[(f64, f64, PathSeg)]) -> Vec<(f64, f64)> {
	let pairs = pieces1.iter().flat_map(|piece1| pieces2.iter().map(move |piece2| (piece1, piece2)));
	let near = pairs.filter(|((.., curve1), (.., curve2))| curve1.bounding_box().overlaps(curve2.bounding_box()));

	let within = |t: f64, start: f64, end: f64| start + t * (end - start);
	near.flat_map(|(&(start1, end1, curve1), &(start2, end2, curve2))| {
		let intersections = segment_intersections(curve1, curve2).into_iter();
		intersections.map(move |(t1, t2)| (within(t1, start1, end1), within(t2, start2, end2)))
	})
	.collect()
}

fn pathseg_self_intersection(segment: PathSeg) -> Vec<(f64, f64)> {
	let cubic_bez = match segment {
		PathSeg::Line(_) | PathSeg::Quad(_) => return vec![],
		PathSeg::Cubic(cubic_bez) => cubic_bez,
	};

	let size = control_box(segment).size();
	let accuracy_for_size = DEFAULT_ACCURACY.max(size.width.max(size.height) * 1e-9);

	// Get 2 copies of the reduced curves
	let quads1 = cubic_bez.to_quads(accuracy_for_size).map(|(t1, t2, quad_bez)| (t1, t2, PathSeg::Quad(quad_bez))).collect::<Vec<_>>();
	let quads2 = quads1.clone();

	let num_curves = quads1.len();

	// Adjacent reduced curves cannot intersect
	if num_curves <= 2 {
		return vec![];
	}

	// For each curve, look for intersections with every curve that is at least 2 indices away
	quads1
		.iter()
		.take(num_curves - 2)
		.enumerate()
		.flat_map(|(index, &subsegment)| intersections_between_pieces(&[subsegment], &quads2[index + 2..]))
		.collect()
}

/// Returns the places where the segment crosses itself, each as the two parametric `t` values that it's at there, the smaller first.
/// If the difference between 2 adjacent `t` values is less than the minimum difference, the filtering takes the larger `t` value and discards the smaller `t` value.
/// - `minimum_separation` - The minimum difference between adjacent `t` values in sorted order
pub(crate) fn pathseg_self_intersections(segment: PathSeg, minimum_separation: Option<f64>) -> Vec<(f64, f64)> {
	let mut intersection_t_values = pathseg_self_intersection(segment);
	intersection_t_values.sort_by(|a, b| (a.0 + a.1).partial_cmp(&(b.0 + b.1)).unwrap());

	intersection_t_values.iter().fold(Vec::new(), |mut accumulator, t| {
		if !accumulator.is_empty()
			&& (accumulator.last().unwrap().0 - t.0).abs() < minimum_separation.unwrap_or(MIN_SEPARATION_VALUE)
			&& (accumulator.last().unwrap().1 - t.1).abs() < minimum_separation.unwrap_or(MIN_SEPARATION_VALUE)
		{
			accumulator.pop();
		}
		accumulator.push(*t);
		accumulator
	})
}

#[cfg(test)]
mod tests {
	use super::{bezpath_and_segment_intersections, filtered_segment_intersections, pathseg_self_intersections};
	use crate::vector::algorithms::{
		consts::MAX_ABSOLUTE_DIFFERENCE,
		util::{compare_points, compare_vec_of_points, dvec2_compare},
	};

	use kurbo::{BezPath, CubicBez, Line, ParamCurve, PathEl, PathSeg, Point, QuadBez};

	#[test]
	fn test_intersect_line_segment_quadratic() {
		let p1 = Point::new(30., 50.);
		let p2 = Point::new(140., 30.);
		let p3 = Point::new(160., 170.);

		// Intersection at edge of curve
		let bezier = PathSeg::Quad(QuadBez::new(p1, p2, p3));
		let line1 = PathSeg::Line(Line::new(Point::new(20., 50.), Point::new(40., 50.)));
		let intersections1 = filtered_segment_intersections(bezier, line1, None);
		assert!(intersections1.len() == 1);
		assert!(compare_points(bezier.eval(intersections1[0]), p1));

		// Intersection in the middle of curve
		let line2 = PathSeg::Line(Line::new(Point::new(150., 150.), Point::new(30., 30.)));
		let intersections2 = filtered_segment_intersections(bezier, line2, None);
		assert!(compare_points(bezier.eval(intersections2[0]), Point::new(47.77355, 47.77354)));
	}

	#[test]
	fn test_intersect_curve_cubic_edge_case() {
		// M34 107 C40 40 120 120 102 29

		let p1 = Point::new(34., 107.);
		let p2 = Point::new(40., 40.);
		let p3 = Point::new(120., 120.);
		let p4 = Point::new(102., 29.);
		let cubic_segment = PathSeg::Cubic(CubicBez::new(p1, p2, p3, p4));

		let linear_segment = PathSeg::Line(Line::new(Point::new(150., 150.), Point::new(20., 20.)));
		let intersections = filtered_segment_intersections(cubic_segment, linear_segment, None);

		assert_eq!(intersections.len(), 1);
	}

	#[test]
	fn test_intersect_curve() {
		let p0 = Point::new(30., 30.);
		let p1 = Point::new(60., 140.);
		let p2 = Point::new(150., 30.);
		let p3 = Point::new(160., 160.);

		let cubic_segment = PathSeg::Cubic(CubicBez::new(p0, p1, p2, p3));

		let p0 = Point::new(175., 140.);
		let p1 = Point::new(20., 20.);
		let p2 = Point::new(120., 20.);

		let quadratic_segment = PathSeg::Quad(QuadBez::new(p0, p1, p2));

		let intersections1 = filtered_segment_intersections(cubic_segment, quadratic_segment, None);
		let intersections2 = filtered_segment_intersections(quadratic_segment, cubic_segment, None);

		let intersections1_points: Vec<Point> = intersections1.iter().map(|&t| cubic_segment.eval(t)).collect();
		let intersections2_points: Vec<Point> = intersections2.iter().map(|&t| quadratic_segment.eval(t)).rev().collect();

		assert!(compare_vec_of_points(intersections1_points, intersections2_points, 2.));
	}

	#[test]
	fn every_crossing_of_quadratics_is_found() {
		let quadratic = |points: [(f64, f64); 3]| PathSeg::Quad(QuadBez::new(points[0], points[1], points[2]));
		let crossings = |a: PathSeg, b: PathSeg| filtered_segment_intersections(a, b, None);

		let (arch, side) = (quadratic([(100., 100.), (150., 150.), (200., 100.)]), quadratic([(140., 75.), (165., 125.), (130., 175.)]));
		for crossing in [crossings(arch, side), crossings(side, arch)] {
			assert!(matches!(crossing[..], [t] if (t - 0.5).abs() < 1e-6), "{crossing:?}");
		}

		// Two parabolas crossing more than once, each given as both quadratics and cubics
		let (upright, sideways) = (quadratic([(0., 0.), (50., 200.), (100., 0.)]), quadratic([(20., 0.), (180., 50.), (20., 100.)]));
		let expected = crossings(PathSeg::Cubic(upright.to_cubic()), PathSeg::Cubic(sideways.to_cubic()));
		assert!(expected.len() > 1, "{expected:?}");
		assert_eq!(crossings(upright, sideways), expected);
	}

	#[test]
	fn a_curve_crossing_itself_is_found_to_do_so_once() {
		let curve = PathSeg::Cubic(CubicBez::new((0., 0.), (150., 100.), (-50., 100.), (100., 0.)));
		let crossings = pathseg_self_intersections(curve, None);
		let [(first, last)] = crossings[..] else { panic!("{crossings:?}") };
		assert!(last - first > 0.1 && curve.eval(first).distance(curve.eval(last)) < 1e-3, "{crossings:?}");
	}

	#[test]
	fn intersection_linear_multiple_subpath_curves_test_one() {
		// M 35 125 C 40 40 120 120 43 43 Q 175 90 145 150 Q 70 185 35 125 Z

		let cubic_start = Point::new(35., 125.);
		let cubic_handle_1 = Point::new(40., 40.);
		let cubic_handle_2 = Point::new(120., 120.);
		let cubic_end = Point::new(43., 43.);

		let quadratic_1_handle = Point::new(175., 90.);
		let quadratic_end = Point::new(145., 150.);

		let quadratic_2_handle = Point::new(70., 185.);

		let cubic_segment = PathSeg::Cubic(CubicBez::new(cubic_start, cubic_handle_1, cubic_handle_2, cubic_end));
		let quadratic_segment = PathSeg::Quad(QuadBez::new(cubic_end, quadratic_1_handle, quadratic_end));

		let bezpath = BezPath::from_vec(vec![
			PathEl::MoveTo(cubic_start),
			PathEl::CurveTo(cubic_handle_1, cubic_handle_2, cubic_end),
			PathEl::QuadTo(quadratic_1_handle, quadratic_end),
			PathEl::QuadTo(quadratic_2_handle, cubic_start),
			PathEl::ClosePath,
		]);

		let linear_segment = PathSeg::Line(Line::new(Point::new(150., 150.), Point::new(20., 20.)));

		let cubic_intersections = filtered_segment_intersections(cubic_segment, linear_segment, None);
		let quadratic_1_intersections = filtered_segment_intersections(quadratic_segment, linear_segment, None);
		let bezpath_intersections = bezpath_and_segment_intersections(&bezpath, linear_segment, None);

		assert!(
			dvec2_compare(
				cubic_segment.eval(cubic_intersections[0]),
				bezpath.segments().nth(bezpath_intersections[0].0).unwrap().eval(bezpath_intersections[0].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);

		assert!(
			dvec2_compare(
				quadratic_segment.eval(quadratic_1_intersections[0]),
				bezpath.segments().nth(bezpath_intersections[1].0).unwrap().eval(bezpath_intersections[1].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);

		assert!(
			dvec2_compare(
				quadratic_segment.eval(quadratic_1_intersections[1]),
				bezpath.segments().nth(bezpath_intersections[2].0).unwrap().eval(bezpath_intersections[2].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);
	}

	#[test]
	fn intersection_linear_multiple_subpath_curves_test_two() {
		// M34 107 C40 40 120 120 102 29 Q175 90 129 171 Q70 185 34 107 Z
		// M150 150 L 20 20

		let cubic_start = Point::new(34., 107.);
		let cubic_handle_1 = Point::new(40., 40.);
		let cubic_handle_2 = Point::new(120., 120.);
		let cubic_end = Point::new(102., 29.);

		let quadratic_1_handle = Point::new(175., 90.);
		let quadratic_end = Point::new(129., 171.);

		let quadratic_2_handle = Point::new(70., 185.);

		let cubic_segment = PathSeg::Cubic(CubicBez::new(cubic_start, cubic_handle_1, cubic_handle_2, cubic_end));
		let quadratic_segment = PathSeg::Quad(QuadBez::new(cubic_end, quadratic_1_handle, quadratic_end));

		let bezpath = BezPath::from_vec(vec![
			PathEl::MoveTo(cubic_start),
			PathEl::CurveTo(cubic_handle_1, cubic_handle_2, cubic_end),
			PathEl::QuadTo(quadratic_1_handle, quadratic_end),
			PathEl::QuadTo(quadratic_2_handle, cubic_start),
			PathEl::ClosePath,
		]);

		let line = PathSeg::Line(Line::new(Point::new(150., 150.), Point::new(20., 20.)));

		let cubic_intersections = filtered_segment_intersections(cubic_segment, line, None);
		let quadratic_1_intersections = filtered_segment_intersections(quadratic_segment, line, None);
		let bezpath_intersections = bezpath_and_segment_intersections(&bezpath, line, None);

		assert!(
			dvec2_compare(
				cubic_segment.eval(cubic_intersections[0]),
				bezpath.segments().nth(bezpath_intersections[0].0).unwrap().eval(bezpath_intersections[0].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);

		assert!(
			dvec2_compare(
				quadratic_segment.eval(quadratic_1_intersections[0]),
				bezpath.segments().nth(bezpath_intersections[1].0).unwrap().eval(bezpath_intersections[1].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);
	}

	#[test]
	fn intersection_linear_multiple_subpath_curves_test_three() {
		// M35 125 C40 40 120 120 44 44 Q175 90 145 150 Q70 185 35 125 Z

		let cubic_start = Point::new(35., 125.);
		let cubic_handle_1 = Point::new(40., 40.);
		let cubic_handle_2 = Point::new(120., 120.);
		let cubic_end = Point::new(44., 44.);

		let quadratic_1_handle = Point::new(175., 90.);
		let quadratic_end = Point::new(145., 150.);

		let quadratic_2_handle = Point::new(70., 185.);

		let cubic_segment = PathSeg::Cubic(CubicBez::new(cubic_start, cubic_handle_1, cubic_handle_2, cubic_end));
		let quadratic_segment = PathSeg::Quad(QuadBez::new(cubic_end, quadratic_1_handle, quadratic_end));

		let bezpath = BezPath::from_vec(vec![
			PathEl::MoveTo(cubic_start),
			PathEl::CurveTo(cubic_handle_1, cubic_handle_2, cubic_end),
			PathEl::QuadTo(quadratic_1_handle, quadratic_end),
			PathEl::QuadTo(quadratic_2_handle, cubic_start),
			PathEl::ClosePath,
		]);

		let line = PathSeg::Line(Line::new(Point::new(150., 150.), Point::new(20., 20.)));

		let cubic_intersections = filtered_segment_intersections(cubic_segment, line, None);
		let quadratic_1_intersections = filtered_segment_intersections(quadratic_segment, line, None);
		let bezpath_intersections = bezpath_and_segment_intersections(&bezpath, line, None);

		assert!(
			dvec2_compare(
				cubic_segment.eval(cubic_intersections[0]),
				bezpath.segments().nth(bezpath_intersections[0].0).unwrap().eval(bezpath_intersections[0].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);

		assert!(
			dvec2_compare(
				quadratic_segment.eval(quadratic_1_intersections[0]),
				bezpath.segments().nth(bezpath_intersections[1].0).unwrap().eval(bezpath_intersections[1].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);

		assert!(
			dvec2_compare(
				quadratic_segment.eval(quadratic_1_intersections[1]),
				bezpath.segments().nth(bezpath_intersections[2].0).unwrap().eval(bezpath_intersections[2].1),
				MAX_ABSOLUTE_DIFFERENCE
			)
			.all()
		);
	}
}
