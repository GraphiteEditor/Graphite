//! The chart a paint mapped along a stroke's paths reads its position from: arc length along each contour, and offset across the stroke's width.

use super::misc::{dvec2_to_point, point_to_dvec2};
use super::style::{Stroke, StrokeAlign, StrokeCap, StrokeJoin};
use glam::DVec2;
use kurbo::{BezPath, CubicBez, Line, ParamCurve, ParamCurveArclen, PathEl, PathSeg, QuadBez, Shape};
use std::ops::Range;

/// Accuracy of each path segment's arc length, the same kurbo measures dashes with, so the chart's dashes line up with the drawn ones.
const ARC_LENGTH_ACCURACY: f64 = 1e-6;

/// Maps points around a stroke to `(u, v)` coordinates. `u` runs from 0 to 1 along the arc length of each contour from its start point,
/// extending past open ends through their caps. `v` runs from 0 on the stroke's left edge to 1 on its right edge, relative to the contour's direction.
///
/// The path is flattened into straight pieces, and each piece is charted on its own, as a GPU pass reading the same pieces would chart it.
#[derive(Clone, Debug)]
pub struct PathChart {
	pieces: Vec<ChartPiece>,
	contours: Vec<ChartContour>,
	/// The stroke's weight, across which `v` spans 0 to 1.
	width: f64,
	/// How far a cap reaches along the path past the end of an open contour or a dash.
	cap_reach: f64,
	/// Whether the caps reach `cap_reach` in every direction from where the stroke ends, rather than across a square.
	round_caps: bool,
	/// Half the width the stroke is drawn at, which an aligned stroke doubles, where the outer edges of its joins lie.
	drawn_half_width: f64,
	/// -1 where the stroke space mirrors the path's own space, so the right side stays the path's own right side.
	side_sign: f64,
}

/// One straight piece of a flattened contour.
#[derive(Clone, Copy, Debug)]
pub struct ChartPiece {
	pub start: DVec2,
	pub end: DVec2,
	/// Arc length along the contour where the piece starts.
	pub arc_start: f64,
	/// Arc length the piece spans, scaled so a curve's pieces add up to the curve's exact arc length.
	pub arc_span: f64,
	/// The index of the piece's contour.
	pub contour: usize,
	/// Whether the piece begins an open contour, so the chart extends backward past its start through the cap.
	pub extends_backward: bool,
	/// Whether the piece ends an open contour, so the chart extends forward past its end through the cap.
	pub extends_forward: bool,
	/// The corner where the piece meets the next piece of its contour.
	pub join: Option<ChartJoin>,
}

#[derive(Clone, Copy, Debug)]
pub struct ChartJoin {
	/// Unit direction the stroke arrives at the corner along, which is its segment's tangent where a segment ends.
	pub incoming_direction: DVec2,
	/// Unit direction the stroke leaves the corner along, which is the next segment's tangent where one begins.
	pub next_direction: DVec2,
	/// The shape the renderer draws the corner's outer wedge in.
	pub kind: ChartJoinKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartJoinKind {
	/// Measured by distance from the corner.
	Round,
	/// Measured by the larger distance from the two pieces' lines.
	Miter,
	/// A miter with its tip cut off along the line between the two pieces' outer edges.
	Bevel,
}

#[derive(Clone, Debug)]
pub struct ChartContour {
	pub start: DVec2,
	pub length: f64,
	pub closed: bool,
	/// Offset toward the right side where `v` is 0.
	pub band_start: f64,
	/// The indices of the contour's pieces.
	pub pieces: Range<usize>,
	/// The sorted arc length intervals the stroke draws, or `None` when it draws all of a closed contour.
	pub drawn: Option<Vec<(f64, f64)>>,
}

/// A contour flattened into straight pieces, before the chart's rules are attached to them.
struct FlatContour {
	start: DVec2,
	closed: bool,
	pieces: Vec<FlatPiece>,
}

struct FlatPiece {
	start: DVec2,
	end: DVec2,
	arc_span: f64,
	/// Whether the piece ends one of the path's segments, rather than ending inside a flattened curve.
	ends_segment: bool,
	/// Unit direction at the piece's start: its segment's tangent if it begins one, or else its own direction.
	start_direction: DVec2,
	/// Unit direction at the piece's end: its segment's tangent if it ends one, or else its own direction.
	end_direction: DVec2,
}

impl PathChart {
	/// Charts `path`, which lies in the stroke's space as placed by `stroke.transform`, flattening its curves to within `tolerance`.
	pub fn new(path: &BezPath, stroke: &Stroke, tolerance: f64) -> Self {
		let side_sign = if stroke.transform.matrix2.determinant() < 0. { -1. } else { 1. };
		let flat_contours = flatten_contours(path, tolerance.max(1e-9));

		// Like the renderer, alignment only applies when every contour is closed, and then draws the stroke at twice its weight with one side masked away
		let aligned = stroke.align != StrokeAlign::Center && flat_contours.iter().all(|contour| contour.closed);
		let width = stroke.weight;
		let drawn_half_width = if aligned { width } else { width / 2. };
		let cap_reach = if stroke.cap == StrokeCap::Butt { 0. } else { drawn_half_width };
		let dash_lengths: Vec<f64> = stroke.dash_lengths.iter().map(|length| length.max(0.)).collect();

		let mut chart = Self {
			pieces: Vec::new(),
			contours: Vec::with_capacity(flat_contours.len()),
			width,
			cap_reach,
			round_caps: stroke.cap == StrokeCap::Round,
			drawn_half_width,
			side_sign,
		};

		for (contour_index, flat_contour) in flat_contours.iter().enumerate() {
			let first_piece = chart.pieces.len();
			let piece_count = flat_contour.pieces.len();

			// Lay the pieces end to end along the contour's arc length
			let mut arc_start = 0.;
			for (index, piece) in flat_contour.pieces.iter().enumerate() {
				let is_last = index + 1 == piece_count;
				let next = if is_last && flat_contour.closed {
					flat_contour.pieces.first()
				} else {
					flat_contour.pieces.get(index + 1)
				};
				// Between segments, the corner turns between their tangents as the stroker draws it, since a sharp miter's length is very sensitive to its angle
				let join = next.map(|next| {
					let incoming_direction = piece.end_direction;
					let next_direction = next.start_direction;
					let kind = match stroke.join {
						_ if !piece.ends_segment => ChartJoinKind::Round,
						StrokeJoin::Round => ChartJoinKind::Round,
						StrokeJoin::Bevel => ChartJoinKind::Bevel,
						// As kurbo strokes it, a miter longer than the limit times the stroke's weight falls back to a bevel
						StrokeJoin::Miter => {
							let turn_cosine = incoming_direction.dot(next_direction);
							if 2. < (1. + turn_cosine) * stroke.join_miter_limit.powi(2) {
								ChartJoinKind::Miter
							} else {
								ChartJoinKind::Bevel
							}
						}
					};
					ChartJoin {
						incoming_direction,
						next_direction,
						kind,
					}
				});

				chart.pieces.push(ChartPiece {
					start: piece.start,
					end: piece.end,
					arc_start,
					arc_span: piece.arc_span,
					contour: contour_index,
					extends_backward: index == 0 && !flat_contour.closed,
					extends_forward: is_last && !flat_contour.closed,
					join,
				});
				arc_start += piece.arc_span;
			}
			let length = arc_start;

			// The band covers the stroke's width about the contour, or for an aligned stroke, the side the fill keeps
			let band_start = match stroke.align {
				_ if !aligned => -width / 2.,
				StrokeAlign::Inside if right_side_is_filled(path, flat_contour, side_sign) => 0.,
				StrokeAlign::Outside if !right_side_is_filled(path, flat_contour, side_sign) => 0.,
				_ => -width,
			};

			let drawn = match dash_intervals(&dash_lengths, stroke.dash_offset, length) {
				Some(intervals) => Some(intervals),
				None if flat_contour.closed => None,
				None => Some(vec![(0., length)]),
			};

			chart.contours.push(ChartContour {
				start: flat_contour.start,
				length,
				closed: flat_contour.closed,
				band_start,
				pieces: first_piece..chart.pieces.len(),
				drawn,
			});
		}

		chart
	}

	/// The `(u, v)` coordinates of `point`, given in stroke space, from the latest piece in path order that draws over it, or else from the nearest piece,
	/// for points such as antialiased fringes that no piece draws over. `None` when there is no stroke to chart. O(pieces).
	pub fn chart_at(&self, point: DVec2) -> Option<(f64, f64)> {
		if !self.has_width() {
			return None;
		}

		self.drawn_chart_at(point).or_else(|| self.nearest_coordinates(point))
	}

	/// The `(u, v)` coordinates of `point`, given in stroke space, from the latest piece in path order that draws over it, or `None` where none does. O(pieces).
	pub fn drawn_chart_at(&self, point: DVec2) -> Option<(f64, f64)> {
		if !self.has_width() {
			return None;
		}

		let mut charted = None;
		for piece in &self.pieces {
			let contour = &self.contours[piece.contour];
			if let Some(coordinates) = self.body_coordinates(piece, contour, point) {
				charted = Some(coordinates);
			}
			if let Some(coordinates) = self.join_coordinates(piece, contour, point) {
				charted = Some(coordinates);
			}
		}
		charted
	}

	/// The point in stroke space at `u` (clamped to 0 to 1) along the contour at the given index.
	pub fn point_at(&self, contour: usize, u: f64) -> Option<DVec2> {
		let contour = self.contours.get(contour)?;
		let pieces = &self.pieces[contour.pieces.clone()];
		if pieces.is_empty() {
			return Some(contour.start);
		}

		let arc = u.clamp(0., 1.) * contour.length;
		let index = pieces.partition_point(|piece| piece.arc_start + piece.arc_span < arc).min(pieces.len() - 1);
		let piece = &pieces[index];
		let along = ((arc - piece.arc_start) / piece.arc_span).clamp(0., 1.);
		Some(piece.start.lerp(piece.end, along))
	}

	/// The straight pieces in path order, for a GPU pass charting the same pieces.
	pub fn pieces(&self) -> &[ChartPiece] {
		&self.pieces
	}

	pub fn contours(&self) -> &[ChartContour] {
		&self.contours
	}

	/// The stroke's weight, across which `v` spans 0 to 1.
	pub fn width(&self) -> f64 {
		self.width
	}

	/// How far a cap reaches along the path past the end of an open contour or a dash.
	pub fn cap_reach(&self) -> f64 {
		self.cap_reach
	}

	/// Whether the caps reach [`Self::cap_reach`] in every direction from where the stroke ends, rather than across a square.
	pub fn round_caps(&self) -> bool {
		self.round_caps
	}

	/// Half the width the stroke is drawn at, which an aligned stroke doubles.
	pub fn drawn_half_width(&self) -> f64 {
		self.drawn_half_width
	}

	/// -1 where the stroke space mirrors the path's own space, which flips the side the right normal points to, or else 1.
	pub fn side_sign(&self) -> f64 {
		self.side_sign
	}

	/// Convex quadrilaterals holding all a piece charts and its fringes: its body reaching its half width past each end, covering caps and corners, and its corner's miter (or the body again).
	/// Unlike a bounding box, these stay tight around a long miter.
	pub fn piece_regions(&self, piece: &ChartPiece) -> [[DVec2; 4]; 2] {
		let half_width = self.drawn_half_width;
		let direction = (piece.end - piece.start).normalize_or_zero();
		let normal = direction.perp() * half_width;

		let back = piece.start - direction * half_width;
		let forward = piece.end + direction * half_width;
		let body = [back - normal, back + normal, forward + normal, forward - normal];
		let Some(join) = piece.join.filter(|join| join.kind == ChartJoinKind::Miter) else {
			return [body, body];
		};

		// A miter reaches out along the bisector of its two outer edges' normals, farther the sharper the corner turns
		let incoming_normal = self.right_normal(join.incoming_direction);
		let outgoing_normal = self.right_normal(join.next_direction);
		let turn = join.next_direction.dot(incoming_normal);
		let half_turn_cosine = ((1. + join.incoming_direction.dot(join.next_direction)) / 2.).max(0.).sqrt();
		let tip_reach = half_width / half_turn_cosine;
		let bisector = (incoming_normal + outgoing_normal).normalize_or_zero();
		if turn == 0. || !tip_reach.is_finite() || bisector == DVec2::ZERO {
			return [body, body];
		}

		let outer_side = -turn.signum();
		let miter = [
			piece.end,
			piece.end + incoming_normal * outer_side * half_width,
			piece.end + bisector * outer_side * tip_reach,
			piece.end + outgoing_normal * outer_side * half_width,
		];
		[body, miter]
	}

	/// The body of the stroke around the piece, extended past an open contour's ends through its caps.
	fn body_coordinates(&self, piece: &ChartPiece, contour: &ChartContour, point: DVec2) -> Option<(f64, f64)> {
		let chord = piece.end - piece.start;
		let offset = point - piece.start;
		let along = offset.dot(chord) / chord.length_squared();
		if (along < 0. && !piece.extends_backward) || (along > 1. && !piece.extends_forward) {
			return None;
		}

		let across = offset.dot(self.right_normal(chord.normalize()));
		let arc = piece.arc_start + along * piece.arc_span;
		if !self.in_band(contour, across) || !self.draws(contour, arc, across) {
			return None;
		}

		Some(self.coordinates(contour, arc, across))
	}

	/// The wedge on the outer side of the corner at the piece's end, between where its body ends and the next piece's body begins.
	/// The whole wedge takes the corner's arc length, so colors fan around it.
	fn join_coordinates(&self, piece: &ChartPiece, contour: &ChartContour, point: DVec2) -> Option<(f64, f64)> {
		let join = piece.join?;
		let incoming = join.incoming_direction;
		let outgoing = join.next_direction;

		let offset = point - piece.end;
		if offset.dot(incoming) <= 0. || offset.dot(outgoing) >= 0. {
			return None;
		}

		// The outer side is opposite the turn, except at a full reversal, where both sides are outer
		let across_incoming = offset.dot(self.right_normal(incoming));
		let across_outgoing = offset.dot(self.right_normal(outgoing));
		let turn = outgoing.dot(self.right_normal(incoming));
		let outer_side = if turn != 0. {
			-turn.signum()
		} else if across_incoming < 0. {
			-1.
		} else {
			1.
		};

		// A miter measures the larger distance from the two pieces' lines, which stays within the band all the way to its tip
		let distance = match join.kind {
			ChartJoinKind::Round => offset.length(),
			ChartJoinKind::Miter | ChartJoinKind::Bevel => (outer_side * across_incoming).max(outer_side * across_outgoing),
		};
		let across = outer_side * distance;

		// The bevel's line passes through both outer edges, so it lies as far along the sum of their normals as each edge does
		if join.kind == ChartJoinKind::Bevel {
			let outer_normals = outer_side * (self.right_normal(incoming) + self.right_normal(outgoing));
			if offset.dot(outer_normals) >= self.drawn_half_width * (1. + incoming.dot(outgoing)) {
				return None;
			}
		}

		let arc = piece.arc_start + piece.arc_span;
		if !self.in_band(contour, across) || !self.draws(contour, arc, across) {
			return None;
		}

		Some(self.coordinates(contour, arc, across))
	}

	/// Whether the stroke has a positive, finite weight for `v` to span.
	fn has_width(&self) -> bool {
		self.width > 0. && self.width.is_finite()
	}

	/// The coordinates from the nearest point on any piece, measured across that piece's line. O(pieces).
	fn nearest_coordinates(&self, point: DVec2) -> Option<(f64, f64)> {
		let mut nearest: Option<(f64, &ChartPiece, f64)> = None;
		for piece in &self.pieces {
			let chord = piece.end - piece.start;
			let along = ((point - piece.start).dot(chord) / chord.length_squared()).clamp(0., 1.);
			let distance_squared = point.distance_squared(piece.start + chord * along);

			// Ties go to the later piece, as overlaps do
			if nearest.is_none_or(|(nearest_distance_squared, ..)| distance_squared <= nearest_distance_squared) {
				nearest = Some((distance_squared, piece, along));
			}
		}

		let (_, piece, along) = nearest?;
		let contour = &self.contours[piece.contour];
		let across = (point - piece.start).dot(self.right_normal((piece.end - piece.start).normalize()));
		Some(self.coordinates(contour, piece.arc_start + along * piece.arc_span, across))
	}

	fn coordinates(&self, contour: &ChartContour, arc: f64, across: f64) -> (f64, f64) {
		(arc / contour.length, (across - contour.band_start) / self.width)
	}

	fn in_band(&self, contour: &ChartContour, across: f64) -> bool {
		(contour.band_start..=contour.band_start + self.width).contains(&across)
	}

	/// Whether the stroke draws at `arc` along the contour and `across` from its path, counting the caps past the ends of what it draws.
	fn draws(&self, contour: &ChartContour, arc: f64, across: f64) -> bool {
		let past = contour.distance_past_drawn(arc);
		match self.round_caps {
			_ if past <= 0. => true,
			true => past * past + across * across <= self.cap_reach * self.cap_reach,
			false => past <= self.cap_reach,
		}
	}

	/// The unit normal toward the right side of a piece running in `direction`.
	fn right_normal(&self, direction: DVec2) -> DVec2 {
		self.side_sign * direction.perp()
	}
}

impl ChartContour {
	/// How far `arc` lies along the contour past the nearest end of what the stroke draws, or 0 where it draws. O(log intervals).
	fn distance_past_drawn(&self, arc: f64) -> f64 {
		let Some(intervals) = &self.drawn else { return 0. };

		// The intervals are sorted and disjoint, so the nearest is the last one starting at or before `arc`, or the one after it
		let distance_at = |arc: f64| {
			let count = intervals.partition_point(|&(start, _)| start <= arc);
			let before = count.checked_sub(1).map(|index| (arc - intervals[index].1).max(0.));
			let after = intervals.get(count).map(|&(start, _)| start - arc);
			before.into_iter().chain(after).fold(f64::INFINITY, f64::min)
		};

		// A closed contour's dashes continue across its start point
		let distance = distance_at(arc);
		if !self.closed {
			return distance;
		}
		distance.min(distance_at(arc - self.length)).min(distance_at(arc + self.length))
	}
}

/// Splits the path into its contours, each flattened into straight pieces whose arc lengths add up to each segment's exact arc length.
fn flatten_contours(path: &BezPath, tolerance: f64) -> Vec<FlatContour> {
	let mut contours: Vec<FlatContour> = Vec::new();
	let mut last_point = DVec2::ZERO;

	for element in path.elements() {
		let end = match *element {
			PathEl::MoveTo(point) => {
				last_point = point_to_dvec2(point);
				contours.push(FlatContour {
					start: last_point,
					closed: false,
					pieces: Vec::new(),
				});
				continue;
			}
			PathEl::ClosePath => {
				let Some(contour) = contours.last_mut() else { continue };
				if !contour.closed {
					push_segment(contour, PathSeg::Line(Line::new(dvec2_to_point(last_point), dvec2_to_point(contour.start))), tolerance);
					contour.closed = true;
					last_point = contour.start;
				}
				continue;
			}
			PathEl::LineTo(p1) => p1,
			PathEl::QuadTo(_, p2) => p2,
			PathEl::CurveTo(_, _, p3) => p3,
		};

		// Drawing after a contour closes, without moving first, begins another contour where the closed one started
		if contours.last().is_none_or(|contour| contour.closed) {
			contours.push(FlatContour {
				start: last_point,
				closed: false,
				pieces: Vec::new(),
			});
		}
		let Some(contour) = contours.last_mut() else { continue };

		let p0 = dvec2_to_point(last_point);
		let segment = match *element {
			PathEl::QuadTo(p1, p2) => PathSeg::Quad(QuadBez::new(p0, p1, p2)),
			PathEl::CurveTo(p1, p2, p3) => PathSeg::Cubic(CubicBez::new(p0, p1, p2, p3)),
			_ => PathSeg::Line(Line::new(p0, end)),
		};
		push_segment(contour, segment, tolerance);
		last_point = point_to_dvec2(end);
	}

	contours
}

/// Appends a path segment's flattened pieces, scaling their chord lengths to add up to its arc length so `u` reaches exactly 1 at the contour's end.
/// Segments of no length are skipped, as the stroker skips them.
fn push_segment(contour: &mut FlatContour, segment: PathSeg, tolerance: f64) {
	let arc_length = segment.arclen(ARC_LENGTH_ACCURACY);
	if arc_length <= 0. || !arc_length.is_finite() {
		return;
	}

	let mut points = Vec::new();
	kurbo::flatten([PathEl::MoveTo(segment.start()), segment.as_path_el()], tolerance, |element| {
		if let PathEl::MoveTo(point) | PathEl::LineTo(point) = element {
			points.push(point_to_dvec2(point));
		}
	});

	// Points within a thousandth of the tolerance of the one before merge into it, since the piece between would be too short to have a direction in single precision
	points.dedup_by(|point, previous| point.distance(*previous) < tolerance * 1e-3);
	let end = point_to_dvec2(segment.end());
	if points.len() == 1 {
		points.push(end);
	} else if let Some(last) = points.last_mut() {
		*last = end;
	}

	let chord_length: f64 = points.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
	if chord_length <= 0. || !chord_length.is_finite() {
		return;
	}
	let scale = arc_length / chord_length;

	let first_new_piece = contour.pieces.len();
	for pair in points.windows(2) {
		let length = pair[0].distance(pair[1]);
		if length > 0. {
			let direction = (pair[1] - pair[0]) / length;
			contour.pieces.push(FlatPiece {
				start: pair[0],
				end: pair[1],
				arc_span: length * scale,
				ends_segment: false,
				start_direction: direction,
				end_direction: direction,
			});
		}
	}
	if contour.pieces.len() == first_new_piece {
		return;
	}

	// The segment's own pieces take its tangents at its ends, where its corners with its neighbors are drawn
	let (start_tangent, end_tangent) = segment_tangents(segment);
	if let Some(first) = contour.pieces.get_mut(first_new_piece)
		&& start_tangent != DVec2::ZERO
	{
		first.start_direction = start_tangent;
	}
	if let Some(last) = contour.pieces.last_mut() {
		last.ends_segment = true;
		if end_tangent != DVec2::ZERO {
			last.end_direction = end_tangent;
		}
	}
}

/// The unit tangents at a segment's start and end, as kurbo's stroker takes them to draw corners: from the nearest control point not lying on the end's anchor.
fn segment_tangents(segment: PathSeg) -> (DVec2, DVec2) {
	// Kurbo's threshold for a control point to lie on its anchor
	const EPSILON: f64 = 1e-12;

	let first_distinct = |differences: &[kurbo::Vec2]| {
		let difference = differences.iter().find(|difference| difference.hypot2() > EPSILON).or(differences.last()).copied().unwrap_or_default();
		DVec2::new(difference.x, difference.y).normalize_or_zero()
	};
	match segment {
		PathSeg::Line(line) => {
			let direction = first_distinct(&[line.p1 - line.p0]);
			(direction, direction)
		}
		PathSeg::Quad(quad) => (first_distinct(&[quad.p1 - quad.p0, quad.p2 - quad.p0]), first_distinct(&[quad.p2 - quad.p1, quad.p2 - quad.p0])),
		PathSeg::Cubic(cubic) => (
			first_distinct(&[cubic.p1 - cubic.p0, cubic.p2 - cubic.p0, cubic.p3 - cubic.p0]),
			first_distinct(&[cubic.p3 - cubic.p2, cubic.p3 - cubic.p1, cubic.p3 - cubic.p0]),
		),
	}
}

/// Whether the fill (nonzero) lies on the contour's right side, probed just beside the middle of its longest piece.
fn right_side_is_filled(path: &BezPath, contour: &FlatContour, side_sign: f64) -> bool {
	let Some(piece) = contour.pieces.iter().max_by(|a, b| a.start.distance_squared(a.end).total_cmp(&b.start.distance_squared(b.end))) else {
		return false;
	};

	let chord = piece.end - piece.start;
	let right = side_sign * chord.normalize().perp();
	let probe = piece.start.lerp(piece.end, 0.5) + right * chord.length() * 1e-4;
	path.winding(dvec2_to_point(probe)) != 0
}

/// The arc length intervals kurbo draws as dashes along a contour of the given `length`, with the pattern restarting at its start,
/// or `None` when the pattern draws a solid line.
fn dash_intervals(lengths: &[f64], offset: f64, length: f64) -> Option<Vec<(f64, f64)>> {
	// An odd-length pattern repeats with the dash and gap roles swapped, so its phase comes back around after two repetitions
	let pattern_length: f64 = lengths.iter().sum();
	let period = if lengths.len() % 2 == 1 { 2. * pattern_length } else { pattern_length };
	let phase = offset.rem_euclid(period);
	if lengths.is_empty() || period <= 0. || !phase.is_finite() || !length.is_finite() {
		return None;
	}

	// Find where the offset lands in the pattern
	let mut index = 0;
	let mut remaining = lengths[0] - phase;
	let mut drawing = true;
	while remaining < 0. {
		index = (index + 1) % lengths.len();
		remaining += lengths[index];
		drawing = !drawing;
	}

	// Walk the pattern along the contour, alternating between dashes and gaps
	let mut intervals = Vec::new();
	let mut position = 0.;
	loop {
		let end = position + remaining;
		if drawing {
			intervals.push((position, end.min(length)));
		}
		if end >= length {
			break;
		}

		position = end;
		index = (index + 1) % lengths.len();
		remaining = lengths[index];
		drawing = !drawing;
	}

	Some(intervals)
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::DAffine2;

	const TOLERANCE: f64 = 0.01;

	fn polyline(points: &[(f64, f64)], closed: bool) -> BezPath {
		let mut path = BezPath::new();
		for (index, &(x, y)) in points.iter().enumerate() {
			if index == 0 {
				path.move_to((x, y));
			} else {
				path.line_to((x, y));
			}
		}
		if closed {
			path.close_path();
		}
		path
	}

	#[track_caller]
	fn assert_chart(chart: &PathChart, point: (f64, f64), expected: (f64, f64)) {
		let Some((u, v)) = chart.chart_at(DVec2::new(point.0, point.1)) else {
			panic!("{point:?} should be charted");
		};
		assert!(
			(u - expected.0).abs() < 1e-9 && (v - expected.1).abs() < 1e-9,
			"{point:?} charted at {:?}, expected {expected:?}",
			(u, v)
		);
	}

	#[test]
	fn a_stroke_without_weight_charts_nothing() {
		let chart = PathChart::new(&polyline(&[(0., 0.), (100., 0.)], false), &Stroke::new(0.), TOLERANCE);

		assert_eq!(chart.chart_at(DVec2::new(50., 0.)), None);
		assert_eq!(chart.drawn_chart_at(DVec2::new(50., 0.)), None);
	}

	#[test]
	fn a_straight_line_runs_u_along_it_and_v_from_its_left_edge_to_its_right() {
		let chart = PathChart::new(&polyline(&[(0., 0.), (100., 0.)], false), &Stroke::new(10.), TOLERANCE);

		// Heading along +X with +Y down, the right side is +Y
		assert_chart(&chart, (25., -5.), (0.25, 0.));
		assert_chart(&chart, (50., 0.), (0.5, 0.5));
		assert_chart(&chart, (75., 5.), (0.75, 1.));
		assert_chart(&chart, (100., 2.5), (1., 0.75));
	}

	#[test]
	fn closed_contours_each_span_zero_to_one_from_their_start_points() {
		let mut path = polyline(&[(0., 0.), (10., 0.), (10., 10.), (0., 10.)], true);
		path.extend(polyline(&[(120., 0.), (120., 10.), (110., 10.), (110., 0.)], true));
		let chart = PathChart::new(&path, &Stroke::new(2.), TOLERANCE);

		assert_chart(&chart, (5., 0.), (5. / 40., 0.5));
		assert_chart(&chart, (0., 5.), (35. / 40., 0.5));
		assert_chart(&chart, (120., 5.), (5. / 40., 0.5));
		assert_chart(&chart, (115., 0.), (35. / 40., 0.5));

		assert_eq!(chart.point_at(0, 0.5), Some(DVec2::new(10., 10.)));
		assert_eq!(chart.point_at(1, 0.), Some(DVec2::new(120., 0.)));
		assert_eq!(chart.point_at(1, 0.25), Some(DVec2::new(120., 10.)));
	}

	#[test]
	fn a_round_joins_wedge_keeps_the_arc_length_of_its_corner() {
		let stroke = Stroke {
			join: StrokeJoin::Round,
			..Stroke::new(20.)
		};
		let chart = PathChart::new(&polyline(&[(0., 0.), (100., 0.), (100., 100.)], false), &stroke, TOLERANCE);

		// Turning right at the corner, its wedge lies on the left, where `v` falls from 0.5 at the corner to 0 at the round edge
		for (x, y) in [(105., -5.), (107., -2.), (101., -9.), (100.5, -0.5)] {
			let distance = DVec2::new(x - 100., y).length();
			assert_chart(&chart, (x, y), (0.5, 0.5 - distance / 20.));
		}
	}

	#[test]
	fn a_miters_tip_keeps_v_within_zero_to_one() {
		let stroke = Stroke {
			join_miter_limit: 100.,
			..Stroke::new(10.)
		};
		let points = [(0., 0.), (100., 0.), (0., 50.)];
		let chart = PathChart::new(&polyline(&points, false), &stroke, TOLERANCE);

		let corner = DVec2::new(100., 0.);
		let incoming = DVec2::X;
		let outgoing = (DVec2::new(0., 50.) - corner).normalize();
		let corner_u = 100. / (100. + DVec2::new(100., 50.).length());

		// The sharp right turn's miter points along the bisector of the two left normals, reaching the stroke's left edge at its tip
		let left_normals = [-incoming.perp(), -outgoing.perp()];
		let bisector = (left_normals[0] + left_normals[1]).normalize();
		let tip_distance = 5. / bisector.dot(left_normals[0]);
		for fraction in [0.1, 0.5, 0.9, 0.999] {
			let point = corner + bisector * tip_distance * fraction;
			assert_chart(&chart, (point.x, point.y), (corner_u, 0.5 * (1. - fraction)));
		}
	}

	#[test]
	fn a_curves_sharp_corner_miters_out_to_the_strokers_tip() {
		// A curve with its end handle on its anchor doubling back into a line, where its last flattened piece turns less sharply than its tangent
		let corner = DVec2::new(110., 50.);
		let mut path = BezPath::new();
		path.move_to((195., 15.));
		path.curve_to((175., 55.), (110., 50.), (110., 50.));
		path.line_to((195., 70.));
		let stroke = Stroke {
			join_miter_limit: 100.,
			..Stroke::new(10.)
		};
		let chart = PathChart::new(&path, &stroke, 0.5);

		// The corner turns between the curve's tangent toward its anchor from its first handle and the line's direction
		let Some(piece) = chart.pieces().iter().find(|piece| piece.join.is_some_and(|join| join.kind == ChartJoinKind::Miter)) else {
			panic!("The corner should be mitered");
		};
		let Some(join) = piece.join else { return };
		assert!(join.incoming_direction.abs_diff_eq((corner - DVec2::new(175., 55.)).normalize(), 1e-12));
		assert!(join.next_direction.abs_diff_eq((DVec2::new(195., 70.) - corner).normalize(), 1e-12));

		// The miter reaches the tip of kurbo's outline, its farthest point left, and charts all the way out to it
		let outline = kurbo::stroke(
			&path,
			&kurbo::Stroke::new(10.).with_join(kurbo::Join::Miter).with_miter_limit(100.),
			&kurbo::StrokeOpts::default(),
			0.01,
		);
		let tip = outline
			.elements()
			.iter()
			.filter_map(|element| element.end_point())
			.map(point_to_dvec2)
			.min_by(|a, b| a.x.total_cmp(&b.x))
			.unwrap_or_default();
		assert!(corner.distance(tip) > 50., "The tip at {tip} should lie far from the corner");
		assert!(chart.piece_regions(piece)[1][2].abs_diff_eq(tip, 1e-6), "The miter's region should reach the tip at {tip}");

		let corner_u = chart.drawn_chart_at(corner.lerp(tip, 0.5)).map(|(u, _)| u);
		for fraction in [0.5, 0.9, 0.99] {
			let charted = chart.drawn_chart_at(corner.lerp(tip, fraction));
			assert!(
				charted.is_some_and(|(u, v)| Some(u) == corner_u && (0.0..=1.).contains(&v)),
				"{fraction} of the way to the tip charted at {charted:?}"
			);
		}
	}

	#[test]
	fn caps_extend_u_below_zero_and_above_one_linearly() {
		let path = polyline(&[(0., 0.), (100., 0.)], false);
		for cap in [StrokeCap::Square, StrokeCap::Round] {
			let chart = PathChart::new(&path, &Stroke { cap, ..Stroke::new(10.) }, TOLERANCE);
			assert_chart(&chart, (-3., 1.), (-0.03, 0.6));
			assert_chart(&chart, (104., -2.), (1.04, 0.3));
		}

		// Past a butt cap, nothing draws, so the fringe takes the nearest point on the path
		let chart = PathChart::new(
			&path,
			&Stroke {
				cap: StrokeCap::Butt,
				..Stroke::new(10.)
			},
			TOLERANCE,
		);
		assert_chart(&chart, (-3., 1.), (0., 0.6));
	}

	#[test]
	fn a_round_caps_corners_leave_an_earlier_contour_showing() {
		// A vertical line, then a horizontal one starting 4 to its right, whose cap reaches back over it
		let mut path = polyline(&[(-4., -50.), (-4., 50.)], false);
		path.extend(polyline(&[(0., 0.), (100., 0.)], false));
		let chart = |cap| PathChart::new(&path, &Stroke { cap, ..Stroke::new(10.) }, TOLERANCE);

		// Within the square cap but outside the round one, the vertical line shows
		assert_chart(&chart(StrokeCap::Round), (-4., 4.5), (0.545, 0.5));
		assert_chart(&chart(StrokeCap::Square), (-4., 4.5), (-0.04, 0.95));
	}

	#[test]
	fn a_bevel_cuts_its_corners_tip_off_as_does_a_miter_past_its_limit() {
		// A horizontal line, then a right turn whose corner's outer wedge reaches over it
		let mut path = polyline(&[(60., -8.), (140., -8.)], false);
		path.extend(polyline(&[(0., 0.), (100., 0.), (100., 100.)], false));
		let chart = |join, join_miter_limit| {
			PathChart::new(
				&path,
				&Stroke {
					join,
					join_miter_limit,
					..Stroke::new(20.)
				},
				TOLERANCE,
			)
		};

		// Within the miter's tip but past the bevel's cut from (100, -10) to (110, 0), and a right angle's miter is √2 times the weight
		assert_chart(&chart(StrokeJoin::Miter, 4.), (108., -8.), (0.5, 0.1));
		assert_chart(&chart(StrokeJoin::Bevel, 4.), (108., -8.), (0.6, 0.5));
		assert_chart(&chart(StrokeJoin::Miter, 1.2), (108., -8.), (0.6, 0.5));
	}

	#[test]
	fn dashes_chart_like_the_solid_stroke_and_a_gap_never_wins_over_a_dash() {
		let line = polyline(&[(0., 0.), (100., 0.)], false);
		let dashed = Stroke {
			dash_lengths: vec![10., 10.],
			..Stroke::new(4.)
		};
		let solid_chart = PathChart::new(&line, &Stroke::new(4.), TOLERANCE);
		let dashed_chart = PathChart::new(&line, &dashed, TOLERANCE);
		for x in [5., 15., 25., 92.] {
			let point = DVec2::new(x, 1.);
			assert_eq!(dashed_chart.chart_at(point), solid_chart.chart_at(point), "the dashed stroke should chart like the solid one at {x}");
		}

		// Each vertical line crosses the horizontal one 45 or 55 units along itself, where its own dash pattern draws or skips
		let crossing_u = |crossing_x: f64, vertical_start_y: f64| {
			let mut path = line.clone();
			path.extend(polyline(&[(crossing_x, vertical_start_y), (crossing_x, vertical_start_y + 100.)], false));
			let chart = PathChart::new(&path, &dashed, TOLERANCE);
			chart.chart_at(DVec2::new(crossing_x, 0.)).map(|(u, _)| u)
		};

		// The later line's gap leaves the earlier line's dash showing
		assert_eq!(crossing_u(5., -55.), Some(0.05));
		// The later line's dash covers the earlier line's gap
		assert_eq!(crossing_u(15., -45.), Some(0.45));
		// Where both draw, the later line is on top
		assert_eq!(crossing_u(25., -45.), Some(0.45));
	}

	#[test]
	fn a_figure_eights_later_pass_wins_with_the_fold_on_its_bands_edge() {
		let chart = PathChart::new(&polyline(&[(0., 0.), (100., 100.), (100., 0.), (0., 100.)], true), &Stroke::new(10.), TOLERANCE);
		let diagonal = 100. * 2_f64.sqrt();
		let length = 2. * diagonal + 200.;

		// The crossing belongs to the second diagonal, which comes later
		let Some((u, _)) = chart.chart_at(DVec2::new(50., 50.)) else {
			panic!("the crossing should be charted")
		};
		assert!((u - (diagonal + 100. + diagonal / 2.) / length).abs() < 1e-9);

		// Along the first diagonal, the fold lies at the edge of the second one's band, where x and y pass 50 + 5 / √2 ≈ 53.54
		let Some((inside_u, _)) = chart.chart_at(DVec2::splat(53.4)) else {
			panic!("the fold should be charted")
		};
		let Some((outside_u, _)) = chart.chart_at(DVec2::splat(53.7)) else {
			panic!("past the fold should be charted")
		};
		assert!(inside_u > 0.5, "within the later band, the later pass should win");
		assert!((outside_u - 53.7 * 2_f64.sqrt() / length).abs() < 1e-9, "past the later band, the earlier pass should show");
	}

	#[test]
	fn a_curves_end_reaches_u_of_one() {
		let mut path = BezPath::new();
		path.move_to((0., 0.));
		path.curve_to((30., 80.), (70., -80.), (100., 0.));
		let chart = PathChart::new(&path, &Stroke::new(2.), TOLERANCE);

		let Some((u, v)) = chart.chart_at(DVec2::new(100., 0.)) else {
			panic!("the end should be charted")
		};
		assert!((u - 1.).abs() < 1e-9, "the end should chart at u = 1, not {u}");
		assert!((v - 0.5).abs() < 1e-9);

		let Some(end) = chart.point_at(0, 1.) else { panic!("the contour should exist") };
		assert!(end.abs_diff_eq(DVec2::new(100., 0.), 1e-9));
	}

	#[test]
	fn inside_and_outside_bands_lie_on_their_side_of_the_fill() {
		let clockwise = polyline(&[(0., 0.), (100., 0.), (100., 100.), (0., 100.)], true);
		let counterclockwise = polyline(&[(0., 0.), (0., 100.), (100., 100.), (100., 0.)], true);
		let aligned = |align| Stroke { align, ..Stroke::new(10.) };

		// Clockwise on screen, the right side is inside, so the inside band runs from the path (left edge) inward
		let chart = PathChart::new(&clockwise, &aligned(StrokeAlign::Inside), TOLERANCE);
		assert_chart(&chart, (50., 2.), (0.125, 0.2));
		let chart = PathChart::new(&clockwise, &aligned(StrokeAlign::Outside), TOLERANCE);
		assert_chart(&chart, (50., -2.), (0.125, 0.8));

		// Counterclockwise, the right side is outside, so the inside band runs inward to the path (right edge)
		let chart = PathChart::new(&counterclockwise, &aligned(StrokeAlign::Inside), TOLERANCE);
		assert_chart(&chart, (2., 50.), (0.125, 0.8));
		let chart = PathChart::new(&counterclockwise, &aligned(StrokeAlign::Outside), TOLERANCE);
		assert_chart(&chart, (-2., 50.), (0.125, 0.2));

		// An open path isn't aligned, so its band stays centered
		let chart = PathChart::new(&polyline(&[(0., 0.), (100., 0.)], false), &aligned(StrokeAlign::Inside), TOLERANCE);
		assert_chart(&chart, (50., 0.), (0.5, 0.5));
	}

	#[test]
	fn a_mirrored_stroke_transform_flips_v() {
		let mirrored = Stroke {
			transform: DAffine2::from_scale(DVec2::new(1., -1.)),
			..Stroke::new(10.)
		};
		let chart = PathChart::new(&polyline(&[(0., 0.), (100., 0.)], false), &mirrored, TOLERANCE);

		assert_chart(&chart, (25., -5.), (0.25, 1.));
		assert_chart(&chart, (75., 5.), (0.75, 0.));
	}

	#[test]
	fn flattening_leaves_no_piece_too_short_to_have_a_direction() {
		// Flattened at this tolerance, the curve's last point lands about 1e-13 short of its end
		let mut path = BezPath::new();
		path.move_to((0., 0.));
		path.curve_to((-53.5, 89.5), (-185.28684920995738, 138.882617430471), (0., 129.5));
		let chart = PathChart::new(&path, &Stroke::new(10.), 0.125);

		assert!(chart.pieces().iter().all(|piece| piece.start.distance(piece.end) >= 0.125e-3), "{:?}", chart.pieces());
		assert_eq!(chart.pieces().last().map(|piece| piece.end), Some(DVec2::new(0., 129.5)));
	}
}
