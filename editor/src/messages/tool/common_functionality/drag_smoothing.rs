//! Turns the pointer samples of a drag into a clean path, evening out hand jitter while keeping the corners meant as such.

use glam::{DMat2, DVec2};
use graphene_std::vector::misc::{dvec2_to_point, point_to_dvec2};
use kurbo::{BezPath, CubicBez, ParamCurve, ParamCurveArclen, ParamCurveDeriv};

// All distances are in viewport pixels, since a hand is as steady at any zoom

/// How far apart the drag is sampled again, evenly, however fast the pointer moved.
const SPACING: f64 = 2.;
/// How far to each side of a sample the drag's heading is measured to find corners, which wobbles shorter than this don't affect.
const CORNER_REACH: f64 = 10.;
/// How sharply the heading turns at a corner, in degrees.
const CORNER_TURN: f64 = 50.;
/// The standard deviation of the Gaussian that evens out the drag for its corners to be looked for, which blurs them the least it can.
const CORNER_JITTER_RADIUS: f64 = 2.;
/// The standard deviation of the Gaussian that evens out each stretch between corners.
const JITTER_RADIUS: f64 = 4.;
/// How far from straight a stretch between corners, once evened out, can stray and still become one line.
const STRAIGHTNESS: f64 = 2.;
/// How far the path's curves can lie from the evened out drag.
const FIT_TOLERANCE: f64 = 0.75;
/// How long a stretch bends to meet the heading given for an end.
const BENT_LENGTH: f64 = 80.;
/// How far off its heading, in degrees, a line can meet the one given for its end.
const LINE_HEADING_TOLERANCE: f64 = 2.;

/// The open path that a drag through the points draws, from its first to its last, or an empty one if it's too short to tell.
/// It passes through each corner, and is a line wherever the drag between two is nearly straight. Takes O(n log n) time in the drag's length.
///
/// An end given a heading, both being the way the drag goes, bends to it unless it turns there like at a corner.
pub fn smoothed_line(points: &[DVec2], headings: [Option<DVec2>; 2]) -> BezPath {
	let mut samples = evenly_spaced(points);
	let mut path = BezPath::new();
	if samples.len() <= 2 {
		return path;
	}

	let [first, last] = headings;
	let last = last.and_then(|heading| bend_end_to(&mut samples, heading));
	samples.reverse();
	let first = first.and_then(|heading| bend_end_to(&mut samples, -heading)).map(|heading| -heading);
	samples.reverse();

	path.move_to(dvec2_to_point(samples[0]));
	let corners = corners(&evened_out(&samples, CORNER_JITTER_RADIUS));
	for (index, ends) in corners.windows(2).enumerate() {
		let run = evened_out(&samples[ends[0]..=ends[1]], JITTER_RADIUS);
		let headings = [first.filter(|_| index == 0), last.filter(|_| index == corners.len() - 2)];
		draw_run(&mut path, &run, headings);
	}

	path
}

/// Bends the stretch leading up to the points' end so that it arrives with the heading, which is given back normalized, or leaves it alone if that's a corner.
fn bend_end_to(points: &mut [DVec2], heading: DVec2) -> Option<DVec2> {
	let heading = heading.try_normalize()?;
	let last = points.len().checked_sub(1)?;
	let arriving = (points[last] - points[last.saturating_sub((CORNER_REACH / SPACING) as usize)]).try_normalize()?;
	if arriving.angle_to(heading).abs() > CORNER_TURN.to_radians() {
		return None;
	}

	let along = eased_along(points, BENT_LENGTH);
	let length: f64 = points.windows(2).map(|ends| ends[0].distance(ends[1])).sum::<f64>();
	let bend = (heading - arriving) * BENT_LENGTH.min(length / 2.);
	for (point, along) in points.iter_mut().zip(along) {
		*point += bend * along * along * (along - 1.);
	}
	Some(heading)
}

/// How far each point is along the last stretch of the length, from 0 at or before its start to 1 at its end. It covers at most half of the points' way.
fn eased_along(points: &[DVec2], length: f64) -> Vec<f64> {
	let mut to_end = vec![0.; points.len()];
	for index in (1..points.len()).rev() {
		to_end[index - 1] = to_end[index] + points[index].distance(points[index - 1]);
	}
	let length = length.min(to_end.first().map_or(0., |whole| whole / 2.)).max(f64::EPSILON);
	to_end.into_iter().map(|to_end| (1. - to_end / length).max(0.)).collect()
}

/// Goes on with the path along the evened out points, as one line if they're nearly straight or else as curves joined smoothly.
/// Its ends have the headings given, or otherwise those of the points beside them.
fn draw_run(path: &mut BezPath, points: &[DVec2], headings: [Option<DVec2>; 2]) {
	let last = points.len() - 1;
	let (start, end) = (points[0], points[last]);

	let chord = end - start;
	let off_chord = |point: DVec2| {
		let along = ((point - start).dot(chord) / chord.length_squared().max(f64::EPSILON)).clamp(0., 1.);
		point.distance(start + chord * along)
	};
	let keeps_headings = headings.iter().flatten().all(|heading| heading.angle_to(chord).abs() <= LINE_HEADING_TOLERANCE.to_radians());
	if keeps_headings && points.iter().all(|&point| off_chord(point) <= STRAIGHTNESS) {
		path.line_to(dvec2_to_point(end));
		return;
	}

	let heading = |index: usize| {
		let given = [(0, headings[0]), (last, headings[1])].into_iter().find_map(|(at, heading)| heading.filter(|_| at == index));
		given.or_else(|| (points[(index + 1).min(last)] - points[index.saturating_sub(1)]).try_normalize())
	};

	// Each curve reaches as far as one can, found by doubling its reach until it doesn't fit and then halving the difference
	let mut from = 0;
	while from < last {
		let fitted = |to: usize| fitted_curve(&points[from..=to], heading(from)?, -heading(to)?);

		let (mut reached, mut too_far) = (from + 1, last + 1);
		let mut curve = fitted(reached);
		while too_far - reached > 1 {
			let doubled = from + (reached - from) * 2;
			let further = if too_far == last + 1 { doubled.min(last) } else { (reached + too_far) / 2 };
			match fitted(further) {
				Some(fitted) => (reached, curve) = (further, Some(fitted)),
				None => too_far = further,
			}
		}
		match curve {
			Some(curve) => path.curve_to(curve.p1, curve.p2, curve.p3),
			None => path.line_to(dvec2_to_point(points[reached])),
		}
		from = reached;
	}
}

/// A curve along the evenly spaced points, if one fits, with its handles in the directions given from its start and from its end.
/// They're never longer than the stretch it follows, and it's checked between the points too, so it can't stray from them.
fn fitted_curve(stretch: &[DVec2], leaving: DVec2, arriving: DVec2) -> Option<CubicBez> {
	const PASSES: usize = 8;

	let (start, end) = (stretch[0], stretch[stretch.len() - 1]);
	let mut length = 0.;
	let mut parameters = vec![0.];
	for ends in stretch.windows(2) {
		length += ends[0].distance(ends[1]);
		parameters.push(length);
	}
	if length <= 0. {
		return None;
	}
	parameters.iter_mut().for_each(|parameter| *parameter /= length);

	for _ in 0..PASSES {
		// Least squares for the lengths of the two handles, whose directions are fixed
		let (mut system, mut right_side) = (DMat2::ZERO, DVec2::ZERO);
		for (&t, &point) in parameters.iter().zip(stretch) {
			let s = 1. - t;
			let (start_basis, end_basis) = (3. * s * s * t, 3. * s * t * t);
			let fixed = start * (s * s * s + start_basis) + end * (t * t * t + end_basis);
			let jacobian = DMat2::from_cols(leaving * start_basis, arriving * end_basis);
			system += jacobian.transpose() * jacobian;
			right_side += jacobian.transpose() * (point - fixed);
		}
		let solved = (system.determinant() > 1e-9 * system.x_axis.x * system.y_axis.y).then(|| system.inverse() * right_side);
		let reasonable = |handle: f64| handle > length * 1e-3 && handle <= length;
		let handles = solved.filter(|handles| reasonable(handles.x) && reasonable(handles.y)).unwrap_or(DVec2::splat(length / 3.));

		let curve = CubicBez::new(
			dvec2_to_point(start),
			dvec2_to_point(start + leaving * handles.x),
			dvec2_to_point(end + arriving * handles.y),
			dvec2_to_point(end),
		);
		let off = |t: f64, point: DVec2| point_to_dvec2(curve.eval(t)).distance(point);
		let fits = parameters.iter().zip(stretch).all(|(&t, &point)| off(t, point) <= FIT_TOLERANCE);
		let fits_between = || {
			let mut between = parameters.windows(2).zip(stretch.windows(2));
			between.all(|(t, ends)| off((t[0] + t[1]) / 2., (ends[0] + ends[1]) / 2.) <= FIT_TOLERANCE * 2.)
		};
		if stretch.len() == 2 || (fits && fits_between()) {
			return Some(curve);
		}

		// Move each point's parameter toward where the curve is nearest it, as long as they stay in order
		let (velocity, acceleration) = (curve.deriv(), curve.deriv().deriv());
		let nearer = |t: f64, point: DVec2| {
			let offset = point_to_dvec2(curve.eval(t)) - point;
			let (first, second) = (point_to_dvec2(velocity.eval(t)), point_to_dvec2(acceleration.eval(t)));
			let slope = first.length_squared() + offset.dot(second);
			if slope > 0. { (t - offset.dot(first) / slope).clamp(0., 1.) } else { t }
		};
		let last = parameters.len() - 1;
		for index in 1..last {
			parameters[index] = nearer(parameters[index], stretch[index]);
		}
		if parameters.windows(2).any(|pair| pair[0] >= pair[1]) {
			return None;
		}
	}

	None
}

fn polyline(points: &[DVec2]) -> BezPath {
	let mut path = BezPath::new();
	for (index, &point) in points.iter().enumerate() {
		if index == 0 { path.move_to(dvec2_to_point(point)) } else { path.line_to(dvec2_to_point(point)) }
	}
	path
}

/// Points along the polyline at an even spacing, from its first point to its last.
fn evenly_spaced(points: &[DVec2]) -> Vec<DVec2> {
	// Points nearer together than the spacing go back and forth more than they go along
	let mut thinned: Vec<DVec2> = Vec::new();
	for &point in points {
		if thinned.last().is_none_or(|last| last.distance(point) >= SPACING) {
			thinned.push(point);
		}
	}
	thinned.extend(points.last());

	let path = polyline(&thinned);
	let length: f64 = path.segments().map(|segment| segment.arclen(1e-3)).sum();
	let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return Vec::new() };
	let step = length / (length / SPACING).round().max(1.);

	let mut spaced = vec![first];
	let mut travelled = 0.;
	for segment in path.segments() {
		let segment_length = segment.arclen(1e-3);
		while segment_length > 0. && spaced.len() as f64 * step <= travelled + segment_length {
			let along = (spaced.len() as f64 * step - travelled) / segment_length;
			spaced.push(point_to_dvec2(segment.eval(along)));
		}
		travelled += segment_length;
	}

	// Rounding can leave the last point out or put it a hair short
	if spaced.len() > 1 && spaced[spaced.len() - 1].distance(last) < step / 2. {
		spaced.pop();
	}
	spaced.push(last);
	spaced
}

/// The evenly spaced points averaged with their neighbors by a Gaussian with that standard deviation, with the ends held in place.
fn evened_out(points: &[DVec2], radius: f64) -> Vec<DVec2> {
	let deviation = radius / SPACING;
	let reach = (deviation * 3.).ceil() as isize;
	let weight = |offset: isize| (-0.5 * (offset as f64 / deviation).powi(2)).exp();
	let total: f64 = (-reach..=reach).map(weight).sum();

	// Past either end, the points go on turned about it by a half turn, so the average there is the end itself
	let last = points.len() as isize - 1;
	let point = |index: isize| match index {
		_ if index < 0 => 2. * points[0] - points[(-index).min(last) as usize],
		_ if index > last => 2. * points[last as usize] - points[(2 * last - index).max(0) as usize],
		_ => points[index as usize],
	};
	(0..=last)
		.map(|index| (-reach..=reach).map(|offset| point(index + offset) * weight(offset)).sum::<DVec2>() / total)
		.collect()
}

/// The indices of the evenly spaced points at the corners between which a drag through them is smooth, along with the first and last.
fn corners(points: &[DVec2]) -> Vec<usize> {
	std::iter::once(0).chain(sharp_turns(points)).chain([points.len() - 1]).collect()
}

/// The indices of the evenly spaced points where the heading turns the most sharply for some way around.
fn sharp_turns(points: &[DVec2]) -> Vec<usize> {
	let reach = (CORNER_REACH / SPACING) as usize;
	let last = points.len() - 1;

	let turn = |index: usize| {
		if index < reach / 2 || index + reach / 2 > last {
			return 0.;
		}
		let (arriving, leaving) = (points[index] - points[index.saturating_sub(reach)], points[(index + reach).min(last)] - points[index]);
		arriving.angle_to(leaving).abs()
	};
	let turns: Vec<f64> = (0..=last).map(turn).collect();

	let sharpest_around = |index: usize| {
		let around = index.saturating_sub(reach)..=(index + reach).min(last);
		around.into_iter().all(|other| turns[other] < turns[index] || (turns[other] == turns[index] && other >= index))
	};
	(1..last).filter(|&index| turns[index] > CORNER_TURN.to_radians() && sharpest_around(index)).collect()
}

#[cfg(test)]
mod test_drag_smoothing {
	use super::*;
	use graphene_std::vector::algorithms::util::pathseg_tangent;
	use kurbo::PathSeg;

	/// The points shaken by up to `amount` each way, the same every time.
	fn shaken(points: impl IntoIterator<Item = DVec2>, amount: f64) -> Vec<DVec2> {
		let mut state = 1_u64;
		let mut offset = || {
			state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
			((state >> 33) as f64 / (1_u64 << 31) as f64 * 2. - 1.) * amount
		};
		points.into_iter().map(|point| (point + DVec2::new(offset(), offset())).round()).collect()
	}

	fn along(corners: &[DVec2], spacing: f64) -> Vec<DVec2> {
		let mut points = vec![corners[0]];
		for ends in corners.windows(2) {
			let steps = (ends[0].distance(ends[1]) / spacing).round();
			points.extend((1..=steps as usize).map(|step| ends[0].lerp(ends[1], step as f64 / steps)));
		}
		points
	}

	#[test]
	fn no_curve_strays_from_a_scribble_however_tightly_it_turns() {
		let mut state = 1_u64;
		let mut random = || {
			state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
			(state >> 33) as f64 / (1_u64 << 31) as f64
		};

		for scribble in 0..300 {
			// A pointer wandering at a changing speed, turning anywhere from slightly to nearly in place
			let (mut position, mut heading, mut turning) = (DVec2::ZERO, 0., 0.);
			let sharpness = 0.2 + random() * 1.8;
			let mut drawn = vec![position];
			for _ in 0..250 {
				turning = turning * 0.8 + (random() - 0.5) * sharpness;
				heading += turning;
				position += DVec2::from_angle(heading) * (0.5 + random() * 7.);
				drawn.push(position.round());
			}

			let path = smoothed_line(&drawn, [None; 2]);
			let drawn = polyline(&drawn);
			let near = |point: kurbo::Point| {
				let distances = drawn.segments().map(|segment| kurbo::ParamCurveNearest::nearest(&segment, point, 1e-3).distance_sq);
				distances.fold(f64::INFINITY, f64::min).sqrt()
			};
			for segment in path.segments() {
				let furthest = (0..=20).map(|step| near(segment.eval(f64::from(step) / 20.))).fold(0., f64::max);
				assert!(furthest < 12., "scribble {scribble} is {furthest} away along {segment:?}");

				let length = segment.arclen(0.1);
				let PathSeg::Cubic(curve) = segment else { continue };
				let handles = [curve.p1.distance(curve.p0), curve.p2.distance(curve.p3)];
				assert!(
					handles.iter().all(|&handle| handle <= length * 1.5 + 1.),
					"scribble {scribble} has handles {handles:?} on {length} of curve"
				);
			}
		}
	}

	#[test]
	fn an_end_bends_to_the_heading_it_meets_unless_that_is_a_corner() {
		let line = shaken(along(&[DVec2::ZERO, DVec2::new(200., 0.)], 4.), 1.);
		for degrees in [-35., -10., 15., 35.] {
			let heading = DVec2::from_angle(f64::to_radians(degrees));
			let path = smoothed_line(&line, [Some(DVec2::from_angle(-heading.to_angle())), Some(heading)]);
			let segments: Vec<PathSeg> = path.segments().collect();

			let ends = [pathseg_tangent(segments[0], 0.), pathseg_tangent(segments[segments.len() - 1], 1.)];
			assert!((ends[0].to_angle().to_degrees() + degrees).abs() < 0.01, "{degrees}: {path:?}");
			assert!((ends[1].to_angle().to_degrees() - degrees).abs() < 0.01, "{degrees}: {path:?}");
			let furthest = segments.iter().flat_map(|segment| (0..=20).map(|step| segment.eval(f64::from(step) / 20.).y.abs())).fold(0., f64::max);
			assert!(furthest < 12., "{degrees} bends it by {furthest}: {path:?}");
		}

		let path = smoothed_line(&line, [None, Some(DVec2::Y)]);
		assert_eq!(path.segments().count(), 1, "a corner leaves the line straight: {path:?}");
	}
}
