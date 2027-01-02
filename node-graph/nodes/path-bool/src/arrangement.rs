//! The planar arrangement of overlapping paths: the faces they divide the plane into, the edges between those,
//! and what merging or erasing some of them leaves of each path.

use crate::bounds_grid::{BoundsGrid, SegmentGrid};
use crate::sparse_winding::SparseWinding;
use crate::winding_rows::WindingRows;
use crate::{closed, quantize_segment, sweep_epsilon};
use linesweeper::topology::{Faces, HalfOutputSegIdx, InputSpan, OutputSegIdx, OutputSegVec, Topology};
use smallvec::{SmallVec, smallvec};
use vector_types::kurbo::{Affine, BezPath, CubicBez, Line, ParamCurve, ParamCurveArclen, ParamCurveDeriv, ParamCurveNearest, PathEl, PathSeg, Point, QuadBez, Rect, Shape, Vec2};

/// Why an arrangement can't be built from the given outlines.
#[derive(Debug, thiserror::Error)]
pub enum ArrangementError {
	#[error("An outline has coordinates that aren't finite")]
	NonFiniteCoordinates,
	#[error("The outlines can't be arranged because {0}")]
	Topology(#[from] linesweeper::Error),
}

/// One region of the plane bounded by the inputs' outlines.
#[derive(Clone, Debug)]
pub struct Face {
	/// The outline and any holes as closed subpaths, which fill exactly the face under the nonzero rule.
	pub path: BezPath,
	/// The path flattened into lines, for hit testing.
	flattened: BezPath,
	/// The segments of a long one of those by height, gathered the first time they're needed.
	rows: std::sync::OnceLock<WindingRows>,
	pub bounding_box: Rect,
	/// The inputs covering the face under the nonzero rule, from bottom to top.
	covering: SmallVec<[usize; 4]>,
	/// The face's number among the topology's faces.
	label: usize,
	/// Whether it's too thin to count as something showing there, found the first time it's needed.
	is_sliver: std::sync::OnceLock<bool>,
	interior_point: std::sync::OnceLock<Point>,
}

impl Face {
	pub fn is_covered_by(&self, input: usize) -> bool {
		self.covering.binary_search(&input).is_ok()
	}

	/// The inputs covering this face, from bottom to top.
	pub fn covering_inputs(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
		self.covering.iter().copied()
	}

	/// Whether no input covers this face, as for an empty region the inputs enclose.
	pub fn is_uncovered(&self) -> bool {
		self.covering.is_empty()
	}

	pub fn contains(&self, point: Point) -> bool {
		self.bounding_box.contains(point) && self.is_wound_around(point)
	}

	/// Whether the outline winds around the point, going by only the segments level with it if there are many.
	fn is_wound_around(&self, point: Point) -> bool {
		// Any shorter, going through them all takes less than gathering them does
		const LONG: usize = 256;
		if self.flattened.elements().len() <= LONG {
			return self.flattened.winding(point) != 0;
		}
		self.rows.get_or_init(|| WindingRows::new(self.flattened.segments())).winding(point) != 0
	}

	/// A point well inside the face, by which to find it again in another arrangement of the same shapes.
	/// It's the middle of the widest stretch inside the face along a few horizontal lines across it.
	pub fn interior_point(&self) -> Point {
		*self.interior_point.get_or_init(|| self.find_interior_point())
	}

	fn find_interior_point(&self) -> Point {
		let mut widest = (0., self.bounding_box.center());

		for fraction in [0.5, 0.25, 0.75, 0.125, 0.875] {
			let y = self.bounding_box.y0 + self.bounding_box.height() * fraction;

			// Where each segment crosses, and which way
			let mut crossings: Vec<(f64, i32)> = self
				.flattened
				.segments()
				.filter_map(|segment| {
					let (start, end) = (segment.start(), segment.end());
					let (low, high, direction) = if start.y <= end.y { (start, end, 1) } else { (end, start, -1) };
					(low.y <= y && y < high.y).then(|| (low.x + (high.x - low.x) * (y - low.y) / (high.y - low.y), direction))
				})
				.collect();
			crossings.sort_by(|(a, _), (b, _)| a.total_cmp(b));

			let mut winding = 0;
			for stretch in crossings.windows(2) {
				let [(from, direction), (to, _)] = [stretch[0], stretch[1]];
				winding += direction;
				if winding != 0 && to - from > widest.0 {
					widest = (to - from, Point::new((from + to) / 2., y));
				}
			}
		}

		widest.1
	}
}

/// The faces a gesture's pointer passes over, gathered one step of the pointer at a time.
#[derive(Clone, Debug, Default)]
pub struct Gesture {
	/// The faces passed over, in the order first reached.
	pub faces: Vec<usize>,
	reached: Vec<bool>,
}

impl Gesture {
	pub fn begin(arrangement: &Arrangement, point: Point) -> Self {
		let mut gesture = Self {
			reached: vec![false; arrangement.faces.len()],
			..Default::default()
		};
		gesture.extend(arrangement, point, point);
		gesture
	}

	/// Adds the faces the pointer passes over in a straight step, by where the step crosses their flattened outlines, so a fast drag can't skip a thin face.
	pub fn extend(&mut self, arrangement: &Arrangement, from: Point, to: Point) {
		for face in arrangement.faces_crossed(from, to) {
			if let Some(reached) = self.reached.get_mut(face)
				&& !*reached
			{
				*reached = true;
				self.faces.push(face);
			}
		}
	}
}

/// What taking faces out of the inputs over them leaves.
#[derive(Clone, Debug, Default)]
pub struct CutResult {
	/// Each input that covered a consumed face, paired with what remains of it as one path per connected piece, which is none when nothing does.
	/// Inputs not listed keep their shape.
	pub remainders: Vec<(usize, Vec<BezPath>)>,
	/// Each input whose cutting lines bordered a consumed face, paired with what remains of those lines as open paths.
	/// The cutting lines of inputs not listed are unchanged.
	pub cut_lines: Vec<(usize, Vec<BezPath>)>,
}

/// The faces that a set of closed outlines divide the plane into, given in a common space from the bottom of the stack to the top.
pub struct Arrangement {
	swept: std::sync::Arc<Swept>,
	/// Whether every anchor of each input's paths ends the smooth edges along them, up to the last input that's so.
	is_divided: Vec<bool>,
	/// The edges that also end at corners, found the first time they're needed.
	smooth_edges: std::sync::OnceLock<Vec<Edge>>,
	/// The smooth edges that each one meets at its ends, found the first time they're needed.
	meeting_edges: std::sync::OnceLock<Vec<Vec<usize>>>,
	/// The bounds of the smooth edges, indexed the first time they're needed.
	edge_bounds: std::sync::OnceLock<BoundsGrid>,
	/// The smooth edges beside each face, found the first time they're needed.
	edges_beside: std::sync::OnceLock<Vec<Vec<usize>>>,
	/// The smooth edges that each input draws, found the first time they're needed.
	edges_along: std::sync::OnceLock<Vec<Vec<usize>>>,
	/// The smooth edges along each segment of the subpaths, by the index of those and that among theirs, found the first time they're needed.
	edges_by_segment: std::sync::OnceLock<std::collections::BTreeMap<(u32, u32), Vec<usize>>>,
}

/// The stretches of the swept segments along each output segment.
type Spans = OutputSegVec<SmallVec<[InputSpan<u32>; 1]>>;

/// What sweeping the outlines found, which is the same wherever the smooth edges are divided.
pub struct Swept {
	input_count: usize,
	/// The subpaths, with each input's next to each other.
	subpaths: Vec<SweptSubpath>,
	/// The sweep's tolerance, below which outlines count as touching.
	epsilon: f64,
	/// The length up to which a piece of an outline is only a remnant between nearby crossings, too small to be an edge.
	speck: f64,
	/// How far along a path the sweep can misplace where another meets it at a slant, as where curves that nearly coincide part.
	slip: f64,
	/// The average width up to which a face between outlines that nearly coincide is folded away.
	sliver_width: f64,
	/// The bounds and average width of each face that was.
	folds: Vec<(Rect, f64)>,
	topology: Topology<SparseWinding>,
	labels: Faces<SparseWinding>,
	/// The stretch of each swept segment along each output segment, as [`exact_spans`] gives them.
	spans: Spans,
	/// Which of the faces each of the topology's is, or is folded into, besides the unbounded one.
	face_of_label: Vec<Option<usize>>,
	/// The face each of the topology's faces counts as: itself, or for a sliver, the face it's folded into.
	canonical: Vec<usize>,
	/// The bounded faces, the ones a gesture can take.
	faces: Vec<Face>,
	/// For each face folded away as a sliver, the outlines and cutting lines bounding it that aren't edges, found the first time they're needed.
	sliver_outlines: std::sync::OnceLock<Vec<Vec<OutputSegIdx>>>,
	/// The output segments along each subpath, in order, found the first time they're needed.
	segments_along: std::sync::OnceLock<Vec<Vec<OutputSegIdx>>>,
	/// The output segments beside each of the topology's faces, with those beside a sliver counted as beside the face it's folded into, found the first time they're needed.
	segments_beside: std::sync::OnceLock<Vec<Vec<OutputSegIdx>>>,
	/// The bounds of the faces, indexed the first time they're needed.
	face_bounds: std::sync::OnceLock<BoundsGrid>,
	/// The points last given to [`Arrangement::face_at`] with the answers, from the least recent.
	known_points: std::sync::Mutex<Vec<(Point, Option<usize>)>>,
	/// The topology's faces that each one stands for: itself and the slivers folded into it, in order, found the first time they're needed.
	folded_into: std::sync::OnceLock<Vec<SmallVec<[usize; 1]>>>,
	/// What [`Arrangement::alongside`] gives.
	alongside: std::sync::OnceLock<std::collections::HashMap<OutputSegIdx, Vec<OutputSegIdx>>>,
	/// The faces that each input covers, found the first time they're needed.
	faces_covered: std::sync::OnceLock<Vec<Vec<usize>>>,
	/// The segments of the paths as given and their bounds, gathered the first time they're needed.
	given_segments: std::sync::OnceLock<GivenSegments>,
	/// Where more than two edges meet, found the first time they're needed.
	junctions: std::sync::OnceLock<std::collections::HashSet<[u64; 2]>>,
	/// Those places in order from left to right, found the first time they're needed.
	sorted_junctions: std::sync::OnceLock<Vec<Point>>,
	/// Where the edges end, not counting corners, found the first time they're needed.
	edge_ends: std::sync::OnceLock<Vec<Point>>,
	/// Whether each of the topology's faces is the whole inside of a shape, found the first time it's needed.
	uncut: std::sync::OnceLock<Vec<bool>>,
}

/// One subpath of what's arranged.
struct SweptSubpath {
	/// The input it belongs to, or for a dividing line, the number past the last input.
	input: usize,
	/// What's drawn of the path as given, quantized, and still open if it was.
	given: BezPath,
	bounds: Rect,
	kind: SubpathKind,
	/// Which of its segments each of the ones swept is part of, those having been split where other paths' anchors lie on them.
	split_from: Vec<u32>,
	/// The smooth run each of the swept segments is in, numbered along it.
	smooth_runs: Vec<u32>,
}

enum SubpathKind {
	/// The outline of a region, with those of its segments, in order, that its stroke doesn't draw, like the last of one given open, which closes it.
	/// The last segment is always one of those if there are any.
	Region { undrawn: Vec<u32> },
	/// An open line, which divides regions without bounding one.
	Line,
}

impl SweptSubpath {
	/// Which of the subpath's segments the swept one is part of.
	fn split_from(&self, swept_segment: usize) -> u32 {
		self.split_from.get(swept_segment).copied().unwrap_or_default()
	}

	/// Whether the swept segment is part of one that only bounds a region, like the line closing one that was given open.
	fn is_undrawn(&self, swept_segment: usize) -> bool {
		matches!(&self.kind, SubpathKind::Region { undrawn } if undrawn.binary_search(&self.split_from(swept_segment)).is_ok())
	}

	/// Whether what's left of it at its two ends joins up, as it does for a closed path.
	fn is_drawn_closed(&self) -> bool {
		matches!(&self.kind, SubpathKind::Region { undrawn } if undrawn.is_empty())
	}
}

/// A run of the arrangement's outlines between junctions, along which the same subpaths run.
#[derive(Clone, Debug)]
pub struct Edge {
	pub path: BezPath,
	pub bounding_box: Rect,
	segments: Vec<OutputSegIdx>,
	/// The faces on either side, where there are any.
	sides: [Option<usize>; 2],
	/// The inputs with paths drawn along it, from bottom to top.
	inputs: SmallVec<[usize; 4]>,
	/// The inputs with regions bounded along it only by what their strokes don't draw, from bottom to top.
	undrawn_inputs: SmallVec<[usize; 4]>,
	/// Whether any path draws it, a dividing line included.
	drawn: bool,
	/// The segments of a long path by their bounds, gathered the first time they're needed.
	indexed_segments: std::sync::OnceLock<SegmentGrid>,
}

impl Edge {
	/// Whether the input has a path along it, drawn or not.
	fn is_of(&self, input: usize) -> bool {
		self.inputs.contains(&input) || self.undrawn_inputs.contains(&input)
	}

	/// The segments of its path within `reach` of the point, and others near it, in order. Takes time that depends on those near the point,
	/// but linear in the length of a long path the first time.
	pub fn segments_near(&self, point: Point, reach: f64) -> SmallVec<[PathSeg; 4]> {
		self.segments_reaching(Rect::from_points(point, point).inflate(reach, reach))
	}

	/// The segments of its path with bounds reaching into the area, and others if it's short, in order. Takes as long as [`Self::segments_near`] does.
	fn segments_reaching(&self, area: Rect) -> SmallVec<[PathSeg; 4]> {
		// Any shorter, it's quicker to go through them all
		const LONG: usize = 16;
		if self.path.elements().len() <= LONG {
			return self.path.segments().collect();
		}
		self.indexed_segments.get_or_init(|| SegmentGrid::new(&self.path)).reached_by(area).collect()
	}

	/// How far its path is from the point, if that's within `reach`.
	fn distance_within(&self, point: Point, reach: f64) -> Option<f64> {
		// Reaching a little further allows for rounding
		let near = self.segments_near(point, 2. * reach).into_iter();
		let distance = near.map(|segment| segment.nearest(point, 1e-9).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
		(distance <= reach).then_some(distance)
	}

	/// The points the edge runs between, unless it loops around with no end.
	pub fn ends(&self) -> Option<[Point; 2]> {
		let looped = self.path.elements().last() == Some(&PathEl::ClosePath);
		let mut segments = self.path.segments();
		let first = segments.next().filter(|_| !looped)?;
		Some([first.start(), segments.last().unwrap_or(first).end()])
	}
}

/// The segments of the paths as they were given.
struct GivenSegments {
	segments: Vec<PathSeg>,
	/// The segment that each stretch of one is of, in order, and the bounds of the stretches. A long curve's own bounds hold much that's nowhere near it.
	stretch_of: Vec<usize>,
	bounds: BoundsGrid,
	/// How many of them are the inputs' own, which come before those of the dividing lines.
	of_inputs: usize,
}

impl Swept {
	/// The input the subpath belongs to, or for a dividing line, the number past the last input.
	fn input_of(&self, subpath: u32) -> usize {
		self.subpaths[subpath as usize].input
	}

	/// The segments of the paths as they were given that pass within `reach` of the point, and others that come near it, with the index of each.
	fn given_segments_around(&self, point: Point, reach: f64) -> impl Iterator<Item = (usize, PathSeg)> + '_ {
		let given = self.given_segments();
		let stretches = given.bounds.reached_by(Rect::from_points(point, point).inflate(reach, reach));
		let mut around: Vec<usize> = stretches.into_iter().map(|stretch| given.stretch_of[stretch]).collect();
		around.dedup();
		around.into_iter().map(|index| (index, given.segments[index]))
	}

	fn given_segments(&self) -> &GivenSegments {
		self.given_segments.get_or_init(|| {
			let segments: Vec<PathSeg> = self.subpaths.iter().flat_map(|subpath| subpath.given.segments()).collect();
			let stretches = segments
				.iter()
				.enumerate()
				.flat_map(|(index, segment)| stretch_bounds(segment).into_iter().map(move |bounds| (index, bounds)));
			let (stretch_of, bounds) = stretches.unzip();
			let bounds = BoundsGrid::new(bounds);
			let of_inputs = self.subpaths.iter().take_while(|subpath| subpath.input < self.input_count);
			let of_inputs = of_inputs.map(|subpath| subpath.given.segments().count()).sum();
			GivenSegments {
				segments,
				stretch_of,
				bounds,
				of_inputs,
			}
		})
	}

	/// The anchors of the paths as they were given within `reach` of the point, with the index of a segment that each is an end of.
	fn given_anchors_near(&self, point: Point, reach: f64) -> impl Iterator<Item = (usize, Point)> + '_ {
		let ends = self
			.given_segments_around(point, reach)
			.flat_map(|(index, segment)| [segment.start(), segment.end()].map(|end| (index, end)));
		ends.filter(move |(_, end)| (*end - point).hypot() <= reach)
	}

	fn face_bounds(&self) -> &BoundsGrid {
		self.face_bounds.get_or_init(|| BoundsGrid::new(self.faces.iter().map(|face| face.bounding_box).collect()))
	}

	/// The output segments along the subpath, in order. Takes time linear in the size of the topology the first time, and none after.
	fn segments_along(&self, subpath: u32) -> &[OutputSegIdx] {
		let segments_along = self.segments_along.get_or_init(|| {
			let mut along = vec![Vec::new(); self.subpaths.len()];
			for segment in self.topology.segment_indices() {
				for span in &self.spans[segment] {
					let along = &mut along[span.tag as usize];
					if along.last() != Some(&segment) {
						along.push(segment);
					}
				}
			}
			along
		});
		&segments_along[subpath as usize]
	}

	/// The output segments with any of the faces beside them, in order. Takes time that depends on how many there are, but linear in the size of the topology the first time.
	fn segments_beside(&self, faces: impl IntoIterator<Item = usize>) -> Vec<OutputSegIdx> {
		let segments_beside = self.segments_beside.get_or_init(|| {
			let mut beside = vec![Vec::new(); self.canonical.len()];
			for segment in self.topology.segment_indices() {
				let [a, b] = self.labels_beside(segment).map(|side| self.canonical[side]);
				beside[a].push(segment);
				if b != a {
					beside[b].push(segment);
				}
			}
			beside
		});

		let mut segments: Vec<OutputSegIdx> = faces.into_iter().flat_map(|face| &segments_beside[self.faces[face].label]).copied().collect();
		segments.sort_unstable();
		segments.dedup();
		segments
	}

	/// The topology's faces on either side of the output segment.
	fn labels_beside(&self, segment: OutputSegIdx) -> [usize; 2] {
		let half = segment.first_half();
		[self.labels.clockwise(half), self.labels.counter_clockwise(half)]
	}

	/// The outlines of regions made of faces, indexed by region, where `region` gives the region each of the topology's faces belongs to, if any,
	/// and `segments` has every output segment beside those. Each is a list of closed loops made of exact parts of the swept segments,
	/// unlike [`Topology::region_outlines`], which bends them where the sweep moved their ends by up to a slip. Takes time linear in the number of segments.
	fn exact_outlines(&self, segments: impl IntoIterator<Item = OutputSegIdx>, region_count: usize, region: impl Fn(usize) -> Option<usize>) -> Vec<Vec<BezPath>> {
		let place = |half: HalfOutputSegIdx| place_of(&self.topology, half);

		// The halves setting out from each place with the region on their right and not on their left, in a fixed order
		let mut leaving: std::collections::HashMap<([u64; 2], usize), SmallVec<[HalfOutputSegIdx; 1]>> = Default::default();
		let mut starts = Vec::new();
		for half in segments.into_iter().flat_map(|segment| [segment.first_half(), segment.second_half()]) {
			let Some(right) = region(self.labels.clockwise(half)).filter(|&right| right < region_count) else {
				continue;
			};
			if region(self.labels.counter_clockwise(half)) != Some(right) {
				leaving.entry((place(half), right)).or_default().push(half);
				starts.push((place(half), right));
			}
		}

		let mut outlines = vec![Vec::new(); region_count];
		let mut passed: std::collections::HashMap<[u64; 2], usize> = Default::default();
		for (start, region) in starts {
			// A walk that comes back to a place it already passed through splits a loop off there
			let mut walk: Vec<HalfOutputSegIdx> = Vec::new();
			passed.clear();
			let mut from = start;
			while let Some(half) = leaving.get_mut(&(from, region)).and_then(SmallVec::pop) {
				passed.insert(from, walk.len());
				walk.push(half);

				from = place(half.other_half());
				if let Some(&beginning) = passed.get(&from) {
					let around = walk.split_off(beginning);
					for &half in &around {
						passed.remove(&place(half));
					}
					outlines[region].extend(self.exact_loop(&around));
					if walk.is_empty() {
						break;
					}
				}
			}
		}
		outlines
	}

	/// The loop of halves as a closed path, going along one swept segment for as long as it can. Where the loop hops to one that nearly coincides and back,
	/// it keeps to the first.
	fn exact_loop(&self, halves: &[HalfOutputSegIdx]) -> Option<BezPath> {
		let length = |course: &Course| control_polygon_length(course.path());

		let mut courses: Vec<Course> = Vec::new();
		for &half in halves {
			let start = self.topology.point(half).to_kurbo();
			let spans = self.spans[half.segment()].iter().map(|span| {
				let (from, to) = if half.is_first_half() { (span.start, span.end) } else { (span.end, span.start) };
				(
					span.curve,
					Course {
						subpath: span.tag,
						segment: span.segment,
						swept: span.swept,
						from,
						to,
						start,
					},
				)
			});
			let mut spans: SmallVec<[(bool, Course); 4]> = spans.collect();
			spans.sort_by_key(|(curve, course)| (*curve, course.subpath, course.segment));

			let previous = courses.last_mut();
			let onward = previous.as_ref().and_then(|previous| spans.iter().find(|(_, course)| course.goes_on_from(previous, self.slip)));
			match (previous, onward) {
				(Some(previous), Some((_, course))) => previous.to = course.to,
				_ => courses.push(spans.first()?.1),
			}
		}

		// Starting between two segments, no part of one wraps around the start
		if courses.len() > 1 && courses[0].goes_on_from(&courses[courses.len() - 1], self.slip) {
			let last = courses.pop()?;
			courses[0] = Course { to: courses[0].to, ..last };
		}

		let mut index = 0;
		while courses.len() > 2 && index < courses.len() {
			let (before, after) = ((index + courses.len() - 1) % courses.len(), (index + 1) % courses.len());
			let skipped = Course {
				from: courses[before].to,
				to: courses[after].from,
				..courses[before]
			};
			let is_near = || (skipped.path().eval(0.5) - courses[index].path().eval(0.5)).hypot() <= self.slip / 4.;
			let hops = courses[before].is_along(&courses[after]) && (length(&skipped) - length(&courses[index])).abs() <= self.slip && is_near();
			if !hops {
				index += 1;
				continue;
			}

			courses[before].to = courses[after].to;
			let mut kept = 0..;
			courses.retain(|_| kept.next().is_none_or(|position| position != index && position != after));
			index = index.saturating_sub(1);
		}

		let mut path = BezPath::new();
		path.move_to(courses.first()?.start);
		for (index, course) in courses.iter().enumerate() {
			let end = courses[(index + 1) % courses.len()].start;
			path.push(with_end(course.path(), end).as_path_el());
		}
		path.close_path();
		Some(path)
	}

	/// The longer side of the box around the inputs, given in order.
	fn extent_of(&self, inputs: &[usize]) -> f64 {
		let of_inputs = self.subpaths.iter().filter(|subpath| inputs.binary_search(&subpath.input).is_ok());
		of_inputs.map(|subpath| subpath.bounds).reduce(|a, b| a.union(b)).map_or(0., |bounds| bounds.size().max_side())
	}

	/// Whether arranging only these inputs, given in order, would fold away the same slivers in the area and count edges just as short as specks.
	pub fn is_as_fine_among(&self, inputs: &[usize], area: Rect) -> bool {
		let extent = self.extent_of(inputs);
		let sliver_width = sliver_width_over(extent, self.epsilon);
		let folded_alike = |&(bounds, width): &(Rect, f64)| width <= sliver_width || !bounds.overlaps(area);
		self.speck == speck_over(extent, self.epsilon) && self.folds.iter().all(folded_alike)
	}

	/// How far the sweep can move an anchor or a point along a curve off where it was.
	fn sweep_reach(&self) -> f64 {
		5. * self.epsilon
	}

	/// The inputs whose subpaths together wind around a region with this winding, by the nonzero rule.
	fn covering_inputs(&self, winding: &SparseWinding) -> SmallVec<[usize; 4]> {
		let input_of = |&(subpath, _): &(u32, i32)| self.input_of(subpath);
		winding
			.0
			.chunk_by(|a, b| input_of(a) == input_of(b))
			.filter(|windings| windings.iter().map(|&(_, winding)| winding).sum::<i32>() != 0)
			.map(|windings| input_of(&windings[0]))
			.collect()
	}
}

impl std::ops::Deref for Arrangement {
	type Target = Swept;

	fn deref(&self) -> &Swept {
		&self.swept
	}
}

impl Arrangement {
	/// Arranges the outlines, closing any open subpath and filling each by the nonzero rule.
	/// Takes time roughly linear in the number of segments and their crossings.
	pub fn new(outlines: &[BezPath]) -> Result<Self, ArrangementError> {
		Self::with_lines(outlines, &[], &BezPath::new())
	}

	/// Arranges the outlines like [`Self::new`], with each input's open `cutting_lines` dividing the faces they fully cross,
	/// and `dividing_lines` that divide the faces and edges they cross too but belong to no input.
	pub fn with_lines(outlines: &[BezPath], cutting_lines: &[BezPath], dividing_lines: &BezPath) -> Result<Self, ArrangementError> {
		Self::drawn_where(|_, _| true, outlines, cutting_lines, dividing_lines)
	}

	/// Arranges the outlines like [`Self::with_lines`], with the input's stroke drawn along only those of its outline's segments that `is_drawn` says so of.
	/// The rest bound its regions, as the line closing an open subpath does.
	pub fn drawn_where(is_drawn: impl Fn(usize, PathSeg) -> bool, outlines: &[BezPath], cutting_lines: &[BezPath], dividing_lines: &BezPath) -> Result<Self, ArrangementError> {
		// Each subpath is swept with its own winding number, so the walls between subpaths of one input still divide faces
		let mut paths = Vec::new();
		let mut given_as = Vec::new();
		let mut add = |input: usize, path: BezPath, given: BezPath, kind: SubpathKind| {
			if path.segments().next().is_some() {
				let bounds = path.bounding_box();
				paths.push(path);
				given_as.push((input, bounds, given, kind));
			}
		};

		for (input, outline) in outlines.iter().enumerate() {
			for subpath in split_subpaths(outline) {
				let (path, given, undrawn) = region_outline(subpath, |segment| is_drawn(input, segment));
				add(input, path, given, SubpathKind::Region { undrawn });
			}
			for line in cutting_lines.get(input).into_iter().flat_map(split_subpaths) {
				add(input, quantized(&line), quantized(&line), SubpathKind::Line);
			}
		}
		// The dividing lines are numbered past the inputs
		for line in split_subpaths(dividing_lines) {
			add(outlines.len(), quantized(&line), quantized(&line), SubpathKind::Line);
		}
		if !paths.iter().all(BezPath::is_finite) {
			return Err(ArrangementError::NonFiniteCoordinates);
		}

		let epsilon = sweep_epsilon(&paths);
		let split_from = meet_exactly(&mut paths, epsilon);
		let tagged = || paths.iter().zip(0..).zip(&given_as);
		let is_line = |kind: &SubpathKind| matches!(kind, SubpathKind::Line);
		let regions = tagged().filter(|(_, (.., kind))| !is_line(kind)).map(|(tagged, _)| tagged);
		let single_lines = SingleLines::among(tagged().filter(|(_, (.., kind))| is_line(kind)).map(|(tagged, _)| tagged), epsilon);
		let lines = single_lines.swept.iter().map(|(path, tag)| (path, *tag));
		let topology = Topology::<SparseWinding>::from_paths_and_curves(regions, lines, epsilon).map_err(linesweeper::Error::from)?;
		let labels = topology.faces();
		let unbounded = Faces::<SparseWinding>::UNBOUNDED;

		// Every face but the unbounded one is a region a gesture can take, holes the inputs enclose included
		let face_outlines = topology.region_outlines(&labels, labels.count(), |label| (label != unbounded).then_some(label));

		// Outlines that nearly coincide, like those of shapes an earlier gesture cut apart, leave slivers between them to fold away
		let extent = topology.bounding_box().size().max_side();
		let sliver_width = sliver_width_over(extent, epsilon);

		// Kept well below the size of the shapes, so tiny ones don't lose their edges
		let speck = speck_over(extent, epsilon);
		let slip = slip_over(extent, epsilon);
		let subpaths: Vec<SweptSubpath> = paths
			.iter()
			.zip(given_as)
			.zip(split_from)
			.map(|((path, (input, bounds, given, kind)), split_from)| {
				let mut subpath = SweptSubpath {
					input,
					bounds,
					given,
					kind,
					split_from,
					smooth_runs: Vec::new(),
				};

				// What isn't drawn is in runs of its own, even where it goes on in line with what is
				let segments: Vec<(PathSeg, bool)> = path.segments().enumerate().map(|(index, segment)| (segment, subpath.is_undrawn(index))).collect();
				let mut runs: Vec<u32> = Vec::with_capacity(segments.len());
				for alike in segments.chunk_by(|(_, a), (_, b)| a == b) {
					let first = runs.last().map_or(0, |run| run + 1);
					let alike: Vec<PathSeg> = alike.iter().map(|(segment, _)| *segment).collect();
					runs.extend(smooth_runs(&alike, subpath.is_drawn_closed(), speck).into_iter().map(|run| first + run));
				}
				subpath.smooth_runs = runs;
				subpath
			})
			.collect();

		let mut spans = Spans::with_size(labels.positions().len());
		for segment in topology.segment_indices() {
			spans[segment] = exact_spans(&topology, segment).flat_map(|span| single_lines.spans_of_all(span)).collect();
		}
		let (canonical, folds) = sliver_folds(&topology, &labels, &spans, &face_outlines, subpaths.len(), sliver_width, epsilon);

		let mut swept = Swept {
			input_count: outlines.len(),
			subpaths,
			epsilon,
			speck,
			slip,
			sliver_width,
			folds,
			topology,
			labels,
			spans,
			canonical,
			face_of_label: Vec::new(),
			faces: Vec::new(),
			sliver_outlines: std::sync::OnceLock::new(),
			segments_along: std::sync::OnceLock::new(),
			segments_beside: std::sync::OnceLock::new(),
			face_bounds: std::sync::OnceLock::new(),
			known_points: Default::default(),
			folded_into: std::sync::OnceLock::new(),
			alongside: std::sync::OnceLock::new(),
			faces_covered: std::sync::OnceLock::new(),
			given_segments: std::sync::OnceLock::new(),
			junctions: std::sync::OnceLock::new(),
			sorted_junctions: std::sync::OnceLock::new(),
			edge_ends: std::sync::OnceLock::new(),
			uncut: std::sync::OnceLock::new(),
		};

		let face_of = |label: usize| Some(swept.canonical[label]).filter(|&face| face != unbounded);
		let face_outlines = swept.exact_outlines(swept.topology.segment_indices(), swept.labels.count(), face_of);
		swept.faces = face_outlines
			.into_iter()
			.enumerate()
			.filter(|&(label, _)| swept.canonical[label] == label)
			.filter_map(|(label, loops)| {
				let path: BezPath = loops.into_iter().flat_map(BezPath::into_iter).collect();
				path.segments().next()?;

				// Hit testing goes by the outline flattened into lines, whose winding numbers are exact
				let mut flattened = BezPath::new();
				vector_types::kurbo::flatten(&path, sliver_width / 8., |element| flattened.push(element));

				let bounding_box = path.bounding_box();
				let covering = swept.covering_inputs(swept.labels.winding(label));
				Some(Face {
					path,
					flattened,
					rows: std::sync::OnceLock::new(),
					bounding_box,
					covering,
					label,
					is_sliver: std::sync::OnceLock::new(),
					interior_point: std::sync::OnceLock::new(),
				})
			})
			.collect();

		let mut face_of_label = vec![None; swept.canonical.len()];
		for (index, face) in swept.faces.iter().enumerate() {
			face_of_label[face.label] = Some(index);
		}
		swept.face_of_label = swept.canonical.iter().map(|&label| face_of_label[label]).collect();

		Ok(Self::divided(std::sync::Arc::new(swept), Vec::new()))
	}

	pub fn faces(&self) -> &[Face] {
		&self.faces
	}

	/// About how many bytes it takes up, most of which goes to every stretch of the outlines and to the subpaths that wind around its two sides.
	pub fn memory_size(&self) -> usize {
		// As measured, from grids of lines that nothing winds around to piles of circles
		const PER_STRETCH: usize = 2_000;
		const PER_WINDING: usize = 20;

		let windings = |segment: OutputSegIdx| -> usize { self.labels_beside(segment).map(|label| self.labels.winding(label).0.len()).into_iter().sum() };
		self.topology.segment_indices().map(|segment| PER_STRETCH + PER_WINDING * windings(segment)).sum()
	}

	/// The faces the input covers, in order.
	pub fn faces_covered_by(&self, input: usize) -> &[usize] {
		let faces_covered = self.faces_covered.get_or_init(|| {
			let mut covered = vec![Vec::new(); self.input_count];
			for (index, face) in self.faces.iter().enumerate() {
				face.covering_inputs().for_each(|input| covered[input].push(index));
			}
			covered
		});
		faces_covered.get(input).map(Vec::as_slice).unwrap_or_default()
	}

	/// The face under the point, if any. The last few answers are kept, since the same points are asked about several times for each move of the pointer.
	/// Takes time that depends on the faces with bounds around the point, and on how much of each one's outline is level with it.
	pub fn face_at(&self, point: Point) -> Option<usize> {
		const KNOWN_POINTS: usize = 4;

		let mut known_points = self.known_points.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
		let known = known_points.iter().position(|&(known, _)| known == point).map(|index| known_points.remove(index));
		let (_, face) = known.unwrap_or_else(|| {
			let face = self.faces_holding(point).next();
			(point, face)
		});

		if known_points.len() == KNOWN_POINTS {
			known_points.remove(0);
		}
		known_points.push((point, face));
		face
	}

	/// The faces with outlines around the point, in order, which are more than one only where those nearly touch.
	pub fn faces_holding(&self, point: Point) -> impl Iterator<Item = usize> + '_ {
		self.face_bounds().around(point).into_iter().filter(move |&face| self.faces[face].contains(point))
	}

	/// The faces with bounds reaching into the area, in order.
	pub fn faces_reaching(&self, area: Rect) -> Vec<usize> {
		self.face_bounds().reached_by(area)
	}

	/// The faces any part of the polygon lies over, as for a box or lasso dragged out on screen, given in order around its edge.
	pub fn faces_touching(&self, corners: &[Point]) -> Vec<usize> {
		let Some(&first) = corners.first() else { return Vec::new() };
		let edges = polygon_sides(corners);
		let region = WindingRows::new(edges.iter().copied().map(PathSeg::Line));
		let bounds = edges.iter().fold(Rect::from_points(first, first), |bounds, edge| bounds.union(edge.bounding_box()));

		// A face touches the region where their outlines cross, or where either lies wholly inside the other
		let edge_bounds = BoundsGrid::new(edges.iter().map(|edge| edge.bounding_box()).collect());
		let touches = |face: &Face| {
			let crosses_region = |segment: PathSeg| {
				let near = edge_bounds.reached_by(segment.bounding_box().inflate(self.epsilon, self.epsilon));
				near.into_iter().any(|edge| !segment.intersect_line(edges[edge]).is_empty())
			};
			let face_inside = || face.flattened.segments().next().is_some_and(|segment| region.winding(segment.start()) != 0);
			face.contains(first) || face_inside() || face.flattened.segments().any(crosses_region)
		};
		self.face_bounds().reached_by(bounds).into_iter().filter(|&face| touches(&self.faces[face])).collect()
	}

	/// The faces lying within the holes of the given face, at any depth, like an island in a lake and a pond on that island.
	pub fn faces_enclosed_by(&self, face: usize) -> Vec<usize> {
		let Some(enclosing) = self.faces.get(face) else { return Vec::new() };

		// The face's outer boundary is the largest of its loops, and any other face inside that boundary is in one of its holes
		// One with no hole encloses nothing
		let loops = split_subpaths(&enclosing.flattened);
		if loops.len() < 2 {
			return Vec::new();
		}
		let Some(boundary) = loops.iter().max_by(|a, b| a.area().abs().total_cmp(&b.area().abs())) else {
			return Vec::new();
		};

		let boundary = WindingRows::new(boundary.segments());
		let enclosed = |other: &Face| boundary.winding(other.interior_point()) != 0;
		let near = self.face_bounds().reached_by(enclosing.bounding_box).into_iter();
		near.filter(|&other| other != face && enclosed(&self.faces[other])).collect()
	}

	/// The faces a straight step of the pointer passes over, in the order it reaches them.
	fn faces_crossed(&self, start: Point, end: Point) -> Vec<usize> {
		if start == end {
			return self.face_at(start).into_iter().collect();
		}

		let step = Line::new(start, end);
		let step_box = Rect::from_points(start, end);
		let mut reached: Vec<(usize, f64)> = self
			.face_bounds()
			.reached_by(step_box)
			.into_iter()
			.filter_map(|index| {
				// The step is over the face from its start, or else from where it first crosses the outline
				let face = &self.faces[index];
				let first = if face.contains(start) {
					0.
				} else {
					let hits = face.flattened.segments().flat_map(|segment| segment.intersect_line(step));
					hits.map(|hit| hit.line_t).reduce(f64::min)?
				};
				Some((index, first))
			})
			.collect();

		reached.sort_by(|a, b| a.1.total_cmp(&b.1));
		reached.into_iter().map(|(face, _)| face).collect()
	}

	/// The union of the given faces as one closed path (with any holes) per connected piece,
	/// with straight pieces that meet in a line joined back into one.
	pub fn union_of(&self, faces: impl IntoIterator<Item = usize>) -> Vec<BezPath> {
		let pieces = self.swept_union_of(faces).into_iter().map(|piece| self.retraced(&piece, |_| false));
		pieces.filter(|piece| piece.segments().next().is_some()).collect()
	}

	/// The outline around the given faces, all as one path.
	pub fn outline_around(&self, faces: impl IntoIterator<Item = usize>) -> BezPath {
		self.union_of(faces).into_iter().flatten().collect()
	}

	/// The outline around the given faces as the sweep left it, to be drawn rather than kept, which spares finding the curves it follows.
	pub fn preview_outline_around(&self, faces: impl IntoIterator<Item = usize>) -> BezPath {
		self.swept_union_of(faces).into_iter().flatten().collect()
	}

	/// The topology's faces that the face stands for. Takes time linear in how many there are of all the first time, and none after.
	fn labels_of(&self, face: usize) -> &[usize] {
		let folded_into = self.folded_into.get_or_init(|| {
			let mut folded_into = vec![SmallVec::new(); self.canonical.len()];
			self.canonical.iter().enumerate().for_each(|(label, &canonical)| folded_into[canonical].push(label));
			folded_into
		});
		&folded_into[self.faces[face].label]
	}

	/// The union as [`Self::union_of`] gives it, but only as exact as the sweep. Takes time that depends on the faces and the segments beside them, after the first time.
	fn swept_union_of(&self, faces: impl IntoIterator<Item = usize>) -> Vec<BezPath> {
		let faces: Vec<usize> = faces.into_iter().filter(|&face| face < self.faces.len()).collect();
		let mut included: Vec<usize> = faces.iter().flat_map(|&face| self.labels_of(face)).copied().collect();
		included.sort_unstable();
		included.dedup();
		let place_of: std::collections::HashMap<usize, usize> = included.iter().enumerate().map(|(place, &label)| (label, place)).collect();

		// Faces sharing an edge make one piece, while those meeting only at a point stay apart
		let segments = self.segments_beside(faces);
		let mut pieces = DisjointSets::new(included.len());
		for &segment in &segments {
			let [a, b] = self.labels_beside(segment).map(|label| place_of.get(&label));
			if let (Some(&a), Some(&b)) = (a, b) {
				pieces.union(a, b);
			}
		}

		let mut piece_of_root = vec![None; included.len()];
		let mut piece_count = 0;
		let mut piece_at = |place: usize| {
			*piece_of_root[pieces.find(place)].get_or_insert_with(|| {
				piece_count += 1;
				piece_count - 1
			})
		};
		let piece_of: Vec<usize> = (0..included.len()).map(&mut piece_at).collect();

		let outlines = self.exact_outlines(segments, piece_count, |label| place_of.get(&label).map(|&place| piece_of[place]));
		outlines.into_iter().map(|loops| tidy_outline(loops, self.epsilon)).collect()
	}

	/// The path with each curve that follows one of the given ones made exactly part of it, and its ends at given anchors put exactly there, since the sweep
	/// moves both by up to its tolerance, which would build up as the results are cut again. Consecutive parts of one given curve become one, except where
	/// `keeps_anchor` says so. Takes time that depends on the given segments near each of the path's.
	fn retraced(&self, path: &BezPath, keeps_anchor: impl Fn(Point) -> bool) -> BezPath {
		let reach = self.sweep_reach();
		let placed = |point: Point| {
			let near = self.given_anchors_near(point, reach).map(|(_, anchor)| (anchor, (anchor - point).hypot()));
			near.min_by(|(_, a), (_, b)| a.total_cmp(b)).map_or(point, |(anchor, _)| anchor)
		};

		let trace = |segment: PathSeg| -> Option<Traced> {
			if matches!(segment, PathSeg::Line(_)) {
				return None;
			}
			let points = [segment.start(), segment.eval(0.5), segment.end()];
			let curves = self.given_segments_around(points[1], reach).filter(|(_, given)| !matches!(given, PathSeg::Line(_)));
			let matching = curves.filter_map(|(curve, given)| {
				let bounds = given.bounding_box().inflate(reach, reach);
				if !points.iter().all(|&point| bounds.contains(point)) {
					return None;
				}
				let ([from, to], distance) = followed_along(given, segment, reach)?;
				let to_end = |t: f64| match given.eval(t) {
					point if (point - given.start()).hypot() <= reach && t < 0.5 => 0.,
					point if (point - given.end()).hypot() <= reach && t > 0.5 => 1.,
					_ => t,
				};
				let traced = Traced {
					curve,
					given,
					from: to_end(from),
					to: to_end(to),
				};
				Some((traced, distance))
			});
			matching.min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(traced, _)| traced)
		};

		let mut result = BezPath::new();
		for subpath in split_subpaths(path) {
			let is_closed = subpath.elements().last() == Some(&PathEl::ClosePath);

			// Each piece with what it traces, if it does, and where it starts and ends
			let mut pieces: Vec<(PathSeg, Option<Traced>)> = Vec::new();
			let joins = |previous: &(PathSeg, Option<Traced>), next: &(PathSeg, Option<Traced>)| match (&previous.1, &next.1) {
				(Some(a), Some(b)) => {
					let goes_on = || (a.to - a.from) * (b.to - b.from) > 0. && length_between(a.given, a.to, b.from) <= 4. * reach;
					a.curve == b.curve && a.to != 0. && a.to != 1. && goes_on() && !keeps_anchor(next.0.start())
				}
				_ => false,
			};
			let join = |previous: (PathSeg, Option<Traced>), next: (PathSeg, Option<Traced>)| {
				let traced = previous.1.zip(next.1).map(|(a, b)| Traced { to: b.to, ..a });
				(PathSeg::Line(Line::new(previous.0.start(), next.0.end())), traced)
			};
			for segment in subpath.segments() {
				let next = (segment, trace(segment));
				match pieces.pop() {
					Some(previous) if joins(&previous, &next) => pieces.push(join(previous, next)),
					previous => pieces.extend(previous.into_iter().chain([next])),
				}
			}
			if is_closed
				&& pieces.len() > 1
				&& joins(&pieces[pieces.len() - 1], &pieces[0])
				&& let Some(last) = pieces.pop()
			{
				pieces[0] = join(last, pieces[0]);
			}

			for (index, &(segment, traced)) in pieces.iter().enumerate() {
				let (start, end) = (placed(segment.start()), placed(segment.end()));
				if index == 0 {
					result.move_to(start);
				}
				let exact = match traced {
					Some(Traced { given, from, to, .. }) if from <= to => given.subsegment(from..to),
					Some(Traced { given, from, to, .. }) => given.subsegment(to..from).reverse(),
					None => segment,
				};
				result.push(with_end(exact, end).as_path_el());
			}
			if is_closed && !pieces.is_empty() {
				result.close_path();
			}
		}
		result
	}

	/// Whether more than two edges meet there.
	fn is_near_junction(&self, point: Point) -> bool {
		let junctions = self.sorted_junctions.get_or_init(|| {
			let mut junctions: Vec<Point> = self.junctions().iter().map(|&[x, y]| Point::new(f64::from_bits(x), f64::from_bits(y))).collect();
			junctions.sort_by(|a, b| a.x.total_cmp(&b.x));
			junctions
		});
		let reach = self.sweep_reach();
		within_columns(junctions, point.x - reach, point.x + reach).any(|junction| (junction - point).hypot() <= reach)
	}

	/// The inputs whose outlines form part of the face's boundary, from bottom to top.
	pub fn bordering_inputs(&self, face: usize) -> Vec<usize> {
		let borders = self.edges_beside(face).iter().filter(|&&edge| {
			let [first, second] = self.faces_beside(edge);
			first != second
		});
		let mut bordering: Vec<usize> = borders.flat_map(|&edge| self.inputs_bounded_by(edge)).collect();
		bordering.sort_unstable();
		bordering.dedup();
		bordering
	}

	/// The input a merge with this donor face takes its style and stacking from: the topmost covering it,
	/// or for an empty region, the topmost with a subpath around it (like a frame around its hole), else the topmost bordering it.
	pub fn donor(&self, face: usize) -> Option<usize> {
		let face_data = self.faces.get(face)?;
		let covering = face_data.covering_inputs().next_back();
		let around = || {
			let windings = &self.labels.winding(face_data.label).0;
			let regions = windings.iter().filter(|&&(_, winding)| winding != 0);
			regions.map(|&(subpath, _)| self.input_of(subpath)).max()
		};
		covering.or_else(around).or_else(|| self.bordering_inputs(face).last().copied())
	}

	/// What erasing the faces does, along with the stretches of open lines along the smooth edges. Each input `spared` over a face keeps its area there.
	pub fn erase(&self, faces: &[usize], smooth_edges: &[usize], spared: impl Fn(usize, usize) -> bool) -> CutResult {
		let mut consumed: Vec<usize> = faces.iter().copied().filter(|&face| face < self.faces.len()).collect();
		consumed.sort_unstable();
		consumed.dedup();
		if consumed.is_empty() && smooth_edges.is_empty() {
			return CutResult::default();
		}

		// Each input that covered a consumed face is left with the rest of the faces it covers
		let mut loses_any = vec![false; self.input_count];
		for &face in &consumed {
			for input in self.faces[face].covering_inputs() {
				loses_any[input] = loses_any[input] || !spared(input, face);
			}
		}
		let remainders = (0..self.input_count)
			.filter(|&input| loses_any[input])
			.map(|input| {
				let taken = |face: usize| consumed.binary_search(&face).is_ok() && !spared(input, face);
				let kept = self.faces_covered_by(input).iter().copied().filter(|&face| !taken(face));
				(input, self.union_of(kept))
			})
			.collect();

		// Each input's cutting lines lose their stretches along consumed faces, keeping the rest as open paths.
		// A stretch dangling inside a face, with the same face on both sides, doesn't border it.
		let bordering = self.segments_beside(consumed.iter().copied()).into_iter().filter(|&segment| self.divides_faces(segment));
		let taken_along = smooth_edges.iter().filter_map(|&edge| self.smooth_edges().get(edge)).flat_map(|edge| &edge.segments);
		let along_consumed: std::collections::HashSet<OutputSegIdx> = bordering.chain(taken_along.copied()).flat_map(|segment| self.segments_alongside(&[segment])).collect();

		let mut cut = vec![false; self.input_count + 1];
		for &segment in &along_consumed {
			for subpath in self.lines_along(segment) {
				cut[self.input_of(subpath)] = true;
			}
		}

		// What remains of each cut line follows its own course, so lines along each other or crossing themselves stay as they were
		let settles = !consumed.is_empty() || self.any_longer_than_slip(smooth_edges);
		let stretches = self.stretches_of(|subpath, curve| curve && cut[self.input_of(subpath)], |segment| along_consumed.contains(&segment), settles);
		let cut_lines = stretches
			.chunk_by(|(a, _), (b, _)| self.input_of(*a) == self.input_of(*b))
			.map(|of_input| {
				let remains = of_input.iter().flat_map(|(subpath, stretches)| self.remains_of(*subpath, stretches));
				(self.input_of(of_input[0].0), remains.collect())
			})
			.filter(|(input, _)| *input < self.input_count)
			.collect();

		CutResult { remainders, cut_lines }
	}

	/// The drawn smooth edges that any of the steps cross or run along. Takes time that depends on the segments near each step, after the first time.
	pub fn edges_crossed(&self, steps: &[Line]) -> Vec<usize> {
		let mut crossed: Vec<usize> = Vec::new();
		for &step in steps {
			let around = step.bounding_box().inflate(self.epsilon, self.epsilon);
			let meets = |segment: PathSeg| !segment.intersect_line(step).is_empty() || runs_along_line(segment, step, self.epsilon);
			let is_crossed = |&edge: &usize| self.smooth_edges()[edge].drawn && self.smooth_edges()[edge].segments_reaching(around).into_iter().any(meets);
			crossed.extend(self.edge_bounds().reached_by(around).into_iter().filter(is_crossed));
		}
		crossed.sort_unstable();
		crossed.dedup();
		crossed
	}

	/// The drawn smooth edges that any part of the polygon lies over.
	pub fn edges_touching(&self, corners: &[Point]) -> Vec<usize> {
		let sides = polygon_sides(corners);
		let region = WindingRows::new(sides.iter().copied().map(PathSeg::Line));
		let Some(bounds) = sides.iter().map(|side| side.bounding_box()).reduce(|a, b| a.union(b)) else {
			return Vec::new();
		};

		let starts_inside = |edge: &Edge| edge.drawn && edge.path.segments().next().is_some_and(|segment| region.winding(segment.start()) != 0);
		let near = self.edge_bounds().reached_by(bounds).into_iter();
		let mut touching: Vec<usize> = near.filter(|&edge| starts_inside(&self.smooth_edges()[edge])).collect();
		touching.extend(self.edges_crossed(&sides));
		touching.sort_unstable();
		touching.dedup();
		touching
	}

	/// Whether an open line of an input runs along the smooth edge, or alongside it across a sliver.
	pub fn has_open_line(&self, smooth_edge: usize) -> bool {
		let of_input = |subpath: u32| self.input_of(subpath) < self.input_count;
		let segments = self.smooth_edges().get(smooth_edge).map(|edge| edge.segments.as_slice()).unwrap_or_default();
		self.segments_alongside(segments).into_iter().any(|segment| self.lines_along(segment).any(of_input))
	}

	/// The edges divided further at sharp corners and where a line meets a curve, each the stretch of stroke a click takes, without any too small to click.
	/// Takes time linear in the size of the topology the first time, and none after.
	pub fn smooth_edges(&self) -> &[Edge] {
		self.smooth_edges.get_or_init(|| {
			let mut edges = self.chained_edges(true);
			edges.retain(|edge| edge.bounding_box.width().max(edge.bounding_box.height()) > self.speck);
			edges
		})
	}

	/// The same arrangement with its smooth edges also ending at every anchor of these inputs' paths, so none runs along more than one of their segments.
	pub fn divided_at_anchors_of(&self, inputs: Vec<usize>) -> Self {
		Self::divided(self.swept.clone(), inputs)
	}

	/// The smooth edges that the one of an arrangement that [shares its sweep](Self::shares_sweep_with), but divides it less, is divided into here, in order along it,
	/// and whether the last goes on into the first, as around a loop with no junction. The `input` is one that's drawn along it.
	/// Takes time that depends on how many edges that input has here, and on the length of the one given.
	pub fn parts_of(&self, whole: &Edge, input: usize) -> (Vec<usize>, bool) {
		let places: std::collections::HashMap<OutputSegIdx, usize> = whole.segments.iter().enumerate().map(|(place, &segment)| (segment, place)).collect();
		let place_of = |edge: &Edge| places.get(edge.segments.first()?).copied();
		let of_input = self.edges_along(input).iter();
		let mut parts: Vec<(usize, usize)> = of_input.filter_map(|&edge| Some((place_of(&self.smooth_edges()[edge])?, edge))).collect();
		parts.sort_unstable();
		(parts.into_iter().map(|(_, index)| index).collect(), whole.ends().is_none())
	}

	/// Whether the two are the same besides where their smooth edges are divided, and so share what takes up most of their memory.
	pub fn shares_sweep_with(&self, other: &Self) -> bool {
		std::sync::Arc::ptr_eq(&self.swept, &other.swept)
	}

	fn divided(swept: std::sync::Arc<Swept>, divided_inputs: Vec<usize>) -> Self {
		let mut is_divided = vec![false; divided_inputs.iter().max().map_or(0, |last| last + 1)];
		divided_inputs.into_iter().for_each(|input| is_divided[input] = true);

		Self {
			swept,
			is_divided,
			smooth_edges: std::sync::OnceLock::new(),
			meeting_edges: std::sync::OnceLock::new(),
			edge_bounds: std::sync::OnceLock::new(),
			edges_beside: std::sync::OnceLock::new(),
			edges_along: std::sync::OnceLock::new(),
			edges_by_segment: std::sync::OnceLock::new(),
		}
	}

	/// The smooth edges that crossings divide each segment of the input's paths into, drawn or not, for those with the given one along them.
	/// The input has to be one that edges are divided at the anchors of.
	pub fn edges_of_segments_along(&self, smooth_edge: usize, input: usize) -> impl Iterator<Item = &[usize]> {
		let along = self.smooth_edges().get(smooth_edge).map(|edge| self.given_segments_along(edge)).unwrap_or_default();
		let of_input = along.into_iter().filter(move |&(subpath, _)| self.input_of(subpath) == input);
		of_input.filter_map(|segment| self.edges_by_segment().get(&segment)).map(Vec::as_slice)
	}

	fn is_divided(&self, input: usize) -> bool {
		self.is_divided.get(input).copied().unwrap_or(false)
	}

	/// The segments that run along the edge of inputs which edges are divided at the anchors of, by the index of their subpath and that among its own.
	fn given_segments_along(&self, edge: &Edge) -> SmallVec<[(u32, u32); 4]> {
		let mut along = SmallVec::new();
		let is_divided = |tag: u32| self.is_divided(self.input_of(tag));
		for span in self
			.segments_alongside(&edge.segments)
			.into_iter()
			.flat_map(|segment| &self.spans[segment])
			.filter(|span| is_divided(span.tag))
		{
			let segment = (span.tag, self.subpaths[span.tag as usize].split_from(span.segment));
			if !along.contains(&segment) {
				along.push(segment);
			}
		}
		along
	}

	fn edges_by_segment(&self) -> &std::collections::BTreeMap<(u32, u32), Vec<usize>> {
		self.edges_by_segment.get_or_init(|| {
			let mut edges_by_segment = std::collections::BTreeMap::<_, Vec<usize>>::new();
			for (index, edge) in self.smooth_edges().iter().enumerate() {
				self.given_segments_along(edge).into_iter().for_each(|segment| edges_by_segment.entry(segment).or_default().push(index));
			}
			edges_by_segment
		})
	}

	/// The specks of cutting lines among the edges that no other edge meets at one of their ends, as curves that nearly coincide leave between them.
	/// Counted as edges, they would divide those they touch. Takes time linear in the size of the topology.
	fn stubs(&self, is_edge: impl Fn(OutputSegIdx) -> bool) -> std::collections::HashSet<OutputSegIdx> {
		let length_of = |segment: OutputSegIdx| self.swept_curve(segment).map(control_polygon_length);
		let is_speck = |segment: OutputSegIdx| !self.divides_faces(segment) && length_of(segment).is_some_and(|length| length <= self.speck);
		let ends = |segment: OutputSegIdx| [segment.first_half(), segment.second_half()].map(|half| place_of(&self.topology, half));

		let mut stubs = std::collections::HashSet::new();
		let specks: Vec<OutputSegIdx> = self.topology.segment_indices().filter(|&segment| is_speck(segment) && is_edge(segment)).collect();
		if specks.is_empty() {
			return stubs;
		}

		let mut meeting = std::collections::HashMap::new();
		for end in self.topology.segment_indices().filter(|&segment| is_edge(segment)).flat_map(ends) {
			*meeting.entry(end).or_insert(0_usize) += 1;
		}
		let mut specks_at: std::collections::HashMap<[u64; 2], SmallVec<[OutputSegIdx; 2]>> = std::collections::HashMap::new();
		for &speck in &specks {
			ends(speck).into_iter().for_each(|end| specks_at.entry(end).or_default().push(speck));
		}

		// Taking one away can leave the next in a row of them with nothing at its end, until the row is longer than a speck, as a finely divided line is
		let mut length_taken_to = std::collections::HashMap::<[u64; 2], f64>::new();
		let mut loose: Vec<OutputSegIdx> = specks.into_iter().filter(|&speck| ends(speck).iter().any(|end| meeting[end] == 1)).collect();
		while let Some(stub) = loose.pop() {
			let taken: f64 = ends(stub).iter().filter(|end| meeting[*end] == 1).filter_map(|end| length_taken_to.get(end)).sum();
			let length = taken + length_of(stub).unwrap_or_default();
			if length > self.speck || !stubs.insert(stub) {
				continue;
			}

			for end in ends(stub) {
				let longest = length_taken_to.entry(end).or_default();
				*longest = longest.max(length);

				let count = meeting.entry(end).or_default();
				*count -= 1;
				if *count == 1 {
					loose.extend(specks_at[&end].iter().filter(|&speck| !stubs.contains(speck)));
				}
			}
		}
		stubs
	}

	/// The subpaths of the open lines along the output segment, once for each stretch of one.
	fn lines_along(&self, segment: OutputSegIdx) -> impl Iterator<Item = u32> + '_ {
		self.spans[segment].iter().filter(|span| span.curve).map(|span| span.tag)
	}

	/// Which output segments are edges, taking time linear in the size of the topology to begin with.
	/// Paths running along slivers bound nothing a gesture can tell apart, so they're not edges, but count as running along the edge beside them.
	fn edge_test(&self) -> impl Fn(OutputSegIdx) -> bool + '_ {
		let beside_slivers: std::collections::HashSet<OutputSegIdx> = self.sliver_outlines().iter().flatten().copied().collect();
		move |segment| self.divides_faces(segment) || (self.topology.curves_along(segment).next().is_some() && !beside_slivers.contains(&segment))
	}

	/// Where more than two edges meet. Curves that nearly coincide also touch and part along the way, which makes no junction.
	fn junctions(&self) -> &std::collections::HashSet<[u64; 2]> {
		self.junctions.get_or_init(|| {
			let is_edge = self.edge_test();
			let stubs = self.stubs(&is_edge);

			let mut meeting: std::collections::HashMap<[u64; 2], usize> = std::collections::HashMap::new();
			for segment in self.topology.segment_indices().filter(|&segment| is_edge(segment) && !stubs.contains(&segment)) {
				for half in [segment.first_half(), segment.second_half()] {
					*meeting.entry(place_of(&self.topology, half)).or_default() += 1;
				}
			}
			meeting.into_iter().filter(|&(_, count)| count > 2).map(|(place, _)| place).collect()
		})
	}

	/// The first of the curves swept along the output segment.
	fn swept_curve(&self, segment: OutputSegIdx) -> Option<PathSeg> {
		let span = self.topology.input_spans(segment).next()?;
		Some(span.swept.subsegment(span.start.min(span.end)..span.start.max(span.end)))
	}

	/// The runs of output segments along which the same subpaths run, and with `ending_at_corners`, the same smooth runs of them.
	fn chained_edges(&self, ending_at_corners: bool) -> Vec<Edge> {
		let is_edge = self.edge_test();
		let stubs = self.stubs(&is_edge);
		let smooth_run = |subpath: u32, segment: usize| {
			let swept = &self.subpaths[subpath as usize];
			if self.is_divided(swept.input) {
				return swept.split_from(segment);
			}
			swept.smooth_runs.get(segment).copied().unwrap_or_default()
		};
		let key = |segment: OutputSegIdx| {
			if !is_edge(segment) || stubs.contains(&segment) {
				return None;
			}
			let spans = self.segments_alongside(&[segment]).into_iter().flat_map(|segment| &self.spans[segment]);
			let mut along: SmallVec<[(u32, u32); 4]> = spans.map(|span| (span.tag, if ending_at_corners { smooth_run(span.tag, span.segment) } else { 0 })).collect();
			along.sort_unstable();
			along.dedup();
			Some(along)
		};

		self.topology
			.segment_chains_by(self.labels.positions(), key)
			.into_iter()
			.map(|chain| {
				let segments: Vec<OutputSegIdx> = chain.segments.iter().map(|half| half.segment()).collect();
				let sides = segments.first().map_or([None; 2], |&segment| self.labels_beside(segment).map(|label| self.face_of_label[label]));
				let (mut inputs, mut undrawn_inputs) = (SmallVec::new(), SmallVec::new());
				let mut drawn = false;
				for span in self.segments_alongside(&segments).into_iter().flat_map(|segment| &self.spans[segment]) {
					let subpath = &self.subpaths[span.tag as usize];
					let is_drawn = !subpath.is_undrawn(span.segment);
					drawn |= is_drawn;
					if subpath.input < self.input_count {
						if is_drawn { &mut inputs } else { &mut undrawn_inputs }.push(subpath.input);
					}
				}
				for inputs in [&mut inputs, &mut undrawn_inputs] {
					inputs.sort_unstable();
					inputs.dedup();
				}
				undrawn_inputs.retain(|input| !inputs.contains(input));

				Edge {
					bounding_box: chain.path.bounding_box(),
					path: chain.path,
					segments,
					sides,
					inputs,
					undrawn_inputs,
					drawn,
					indexed_segments: std::sync::OnceLock::new(),
				}
			})
			.collect()
	}

	/// The smooth edges some path draws within `reach` of the point, each with its distance from it, nearest first.
	/// Takes time that depends on the edges near it, but linear in the number of all edges the first time.
	pub fn smooth_edges_near(&self, point: Point, reach: f64) -> Vec<(usize, f64)> {
		let edges = self.smooth_edges();
		let around = self.edge_bounds().reached_by(Rect::from_points(point, point).inflate(reach, reach)).into_iter();
		let mut near: Vec<(usize, f64)> = around
			.filter(|&edge| edges[edge].drawn)
			.filter_map(|edge| Some((edge, edges[edge].distance_within(point, reach)?)))
			.collect();
		near.sort_by(|a, b| a.1.total_cmp(&b.1));
		near
	}

	fn edge_bounds(&self) -> &BoundsGrid {
		self.edge_bounds.get_or_init(|| BoundsGrid::new(self.smooth_edges().iter().map(|edge| edge.bounding_box).collect()))
	}

	/// The smooth edges with bounds reaching into the area, in order.
	pub fn smooth_edges_reaching(&self, area: Rect) -> Vec<usize> {
		self.edge_bounds().reached_by(area)
	}

	/// The smooth edges with bounds reaching into any of the areas, in order.
	pub fn smooth_edges_reaching_any(&self, areas: impl IntoIterator<Item = Rect>) -> Vec<usize> {
		self.edge_bounds().reached_by_any(areas)
	}

	/// Whether the output segment has different faces on its two sides, with slivers counted as the faces they're folded into.
	fn divides_faces(&self, segment: OutputSegIdx) -> bool {
		let [a, b] = self.labels_beside(segment);
		self.canonical[a] != self.canonical[b]
	}

	/// For each face folded away as a sliver, the outlines bounding it that aren't edges, since the faces on both sides of them count as one.
	/// That includes each cutting line running along the sliver's edges, but not one crossing it.
	/// Takes time linear in the size of the topology the first time, and none after.
	fn sliver_outlines(&self) -> &[Vec<OutputSegIdx>] {
		self.sliver_outlines.get_or_init(|| {
			let slivers = |segment| self.labels_beside(segment).into_iter().filter(|&side| self.canonical[side] != side);

			let mut edges = vec![Vec::new(); self.canonical.len()];
			for segment in self.topology.segment_indices().filter(|&segment| self.divides_faces(segment)) {
				slivers(segment).for_each(|sliver| edges[sliver].push(segment));
			}

			let mut outlines = vec![Vec::new(); self.canonical.len()];
			for segment in self.topology.segment_indices().filter(|&segment| !self.divides_faces(segment)) {
				let cutting_line = self.topology.curves_along(segment).next().is_some();
				for sliver in slivers(segment).filter(|&sliver| !cutting_line || self.runs_along(segment, &edges[sliver])) {
					outlines[sliver].push(segment);
				}
			}
			outlines
		})
	}

	/// Whether the output segment, longer than a speck, heads the way the nearest of the others does rather than across it.
	fn runs_along(&self, segment: OutputSegIdx, others: &[OutputSegIdx]) -> bool {
		let Some(own) = self.swept_curve(segment).filter(|own| control_polygon_length(*own) > self.speck) else {
			return false;
		};
		let middle = own.eval(0.5);

		let nearest = others
			.iter()
			.filter_map(|&other| self.swept_curve(other))
			.map(|other| (other, other.nearest(middle, self.epsilon)))
			.min_by(|(_, a), (_, b)| a.distance_sq.total_cmp(&b.distance_sq));
		nearest.is_some_and(|(other, nearest)| head_the_same_way(&own, 0.5, &other, nearest.t))
	}

	/// The output segments along an edge, with those running alongside them as the far outlines of slivers folded into the faces beside it.
	/// Near-coincident paths leave such slivers between them, so the paths dropped with a sliver's far outline still run along the edge.
	fn segments_alongside(&self, along_edge: &[OutputSegIdx]) -> Vec<OutputSegIdx> {
		let mut segments = along_edge.to_vec();
		let mut seen: std::collections::HashSet<OutputSegIdx> = along_edge.iter().copied().collect();
		let alongside = along_edge.iter().filter_map(|segment| self.alongside().get(segment)).flatten().copied();
		segments.extend(alongside.filter(|&outline| seen.insert(outline)));
		segments
	}

	/// For each edge beside a sliver, the sliver's outlines that run alongside it, out of those that aren't edges, with each of them going along with at least one.
	/// Takes time that depends on how many are near each other the first time, and none after.
	fn alongside(&self) -> &std::collections::HashMap<OutputSegIdx, Vec<OutputSegIdx>> {
		self.alongside.get_or_init(|| {
			let outlines = self.sliver_outlines();
			let mut beside = std::collections::BTreeMap::<usize, Vec<OutputSegIdx>>::new();
			for segment in self.topology.segment_indices() {
				let slivers = self.labels_beside(segment).into_iter().filter(|&side| !outlines[side].is_empty());
				slivers.for_each(|sliver| beside.entry(sliver).or_default().push(segment));
			}

			// A sliver can be a few times wider in places than it is on average
			let reach = 4. * self.sliver_width;

			let mut alongside = std::collections::HashMap::<OutputSegIdx, Vec<OutputSegIdx>>::new();
			for (sliver, mut edges) in beside {
				let outlines = &outlines[sliver];
				let among_outlines: std::collections::HashSet<OutputSegIdx> = outlines.iter().copied().collect();
				edges.retain(|segment| !among_outlines.contains(segment));

				// A single one goes along with everything beside the sliver
				if let [outline] = outlines.as_slice() {
					edges.into_iter().for_each(|edge| alongside.entry(edge).or_default().push(*outline));
					continue;
				}

				// Those around a ring or a bend each go along with what they're near, looked for from both so that neither leaves out any of the other
				let curves_of = |segments: &[OutputSegIdx]| -> Vec<(OutputSegIdx, PathSeg)> { segments.iter().filter_map(|&segment| Some((segment, self.swept_curve(segment)?))).collect() };
				let (edges, outlines) = (curves_of(&edges), curves_of(outlines));
				let pairs_from = |ones: &[(OutputSegIdx, PathSeg)], others: &[(OutputSegIdx, PathSeg)]| -> Vec<(OutputSegIdx, OutputSegIdx)> {
					let curves: Vec<PathSeg> = others.iter().map(|(_, curve)| *curve).collect();
					let bounds = BoundsGrid::new(curves.iter().map(Shape::bounding_box).collect());
					let found = |&(segment, curve): &(OutputSegIdx, PathSeg)| {
						let beside = those_beside(curve, &curves, &bounds, reach, self.epsilon);
						beside.into_iter().map(move |index| (segment, others[index].0))
					};
					ones.iter().flat_map(found).collect()
				};
				let from_outlines = pairs_from(&outlines, &edges).into_iter().map(|(outline, edge)| (edge, outline));
				let pairs: std::collections::BTreeSet<(OutputSegIdx, OutputSegIdx)> = pairs_from(&edges, &outlines).into_iter().chain(from_outlines).collect();
				pairs.into_iter().for_each(|(edge, outline)| alongside.entry(edge).or_default().push(outline));
			}
			alongside
		})
	}

	/// The inputs with paths along the smooth edge, drawn or not, from bottom to top.
	pub fn inputs_bounded_by(&self, smooth_edge: usize) -> SmallVec<[usize; 4]> {
		let Some(edge) = self.smooth_edges().get(smooth_edge) else { return SmallVec::new() };
		let mut inputs: SmallVec<[usize; 4]> = edge.inputs.iter().chain(&edge.undrawn_inputs).copied().collect();
		inputs.sort_unstable();
		inputs
	}

	/// Whether any input has a path along the smooth edge, drawn or not, rather than it being there for a dividing line alone.
	pub fn is_of_input(&self, smooth_edge: usize) -> bool {
		self.smooth_edges().get(smooth_edge).is_some_and(|edge| !edge.inputs.is_empty() || !edge.undrawn_inputs.is_empty())
	}

	/// The inputs with paths drawn along the smooth edge, from bottom to top, which leaves out any with only what bounds a region there without being drawn.
	pub fn inputs_along(&self, smooth_edge: usize) -> SmallVec<[usize; 4]> {
		self.smooth_edges().get(smooth_edge).map(|edge| edge.inputs.clone()).unwrap_or_default()
	}

	/// The smooth edges that the input's paths draw, in order, as [`Self::inputs_along`] has it.
	pub fn edges_along(&self, input: usize) -> &[usize] {
		let edges_along = self.edges_along.get_or_init(|| {
			let mut along = vec![Vec::new(); self.input_count];
			for (index, edge) in self.smooth_edges().iter().enumerate() {
				edge.inputs.iter().for_each(|&input| along[input].push(index));
			}
			along
		});
		edges_along.get(input).map(Vec::as_slice).unwrap_or_default()
	}

	/// Everything the input's strokes are drawn along, quantized.
	pub fn drawn_paths(&self, input: usize) -> BezPath {
		self.subpaths.iter().filter(|subpath| subpath.input == input).flat_map(|subpath| subpath.given.iter()).collect()
	}

	/// Whether the input's region is bounded along the smooth edge without its stroke being drawn there.
	pub fn is_undrawn_by(&self, smooth_edge: usize, input: usize) -> bool {
		self.smooth_edges().get(smooth_edge).is_some_and(|edge| edge.undrawn_inputs.contains(&input))
	}

	/// Whether the input's stroke is drawn all around its regions, unlike that of one given open.
	pub fn draws_all_around(&self, input: usize) -> bool {
		let of_input = self.subpaths.iter().filter(|subpath| subpath.input == input);
		of_input.into_iter().all(|subpath| matches!(subpath.kind, SubpathKind::Line) || subpath.is_drawn_closed())
	}

	/// The anchors of the inputs' paths, as they were given, within `reach` of the point.
	pub fn anchors_near(&self, point: Point, reach: f64) -> Vec<Point> {
		let of_inputs = self.given_segments().of_inputs;
		self.given_anchors_near(point, reach).filter(|&(segment, _)| segment < of_inputs).map(|(_, anchor)| anchor).collect()
	}

	/// The anchors of the inputs' paths, as they were given, within `reach` of the smooth edge. Takes time that depends on the segments near it.
	pub fn anchors_along(&self, smooth_edge: usize, reach: f64) -> Vec<Point> {
		let Some(edge) = self.smooth_edges().get(smooth_edge) else { return Vec::new() };
		let given = self.given_segments();

		let areas = edge.path.segments().flat_map(|segment| stretch_bounds(&segment));
		let stretches = areas.flat_map(|area| given.bounds.reached_by(area.inflate(2. * reach, 2. * reach)));
		let mut near: Vec<usize> = stretches.map(|stretch| given.stretch_of[stretch]).filter(|&segment| segment < given.of_inputs).collect();
		near.sort_unstable();
		near.dedup();

		let anchors = near.into_iter().flat_map(|index| [given.segments[index].start(), given.segments[index].end()]);
		anchors.filter(|&anchor| edge.distance_within(anchor, reach).is_some()).collect()
	}

	/// Where edges of the map meet along the curve, as its parameters in order: where another path crosses or touches it, or it meets itself,
	/// which it comes to more than once. Its own ends are left out. The `inputs` around it, given in order, are what it's exact by, as if there were no others.
	/// Takes time linear in the number of edges ending near the curve, and in the size of the topology the first time.
	pub fn junctions_along(&self, curve: PathSeg, inputs: &[usize]) -> Vec<f64> {
		// Edges with ends a hair apart lead to the same crossing up to rounding
		const SAME_PARAMETER: f64 = 1e-9;

		// The sweep can misplace a crossing along the curves, but hardly off them
		let slip = slip_over(self.extent_of(inputs), self.epsilon);
		let is_at_end = |t: f64| [0. ..t, t..1.].into_iter().any(|range| control_polygon_length(curve.subsegment(range)) <= slip);

		// A shape split at the parameter has a corner there that must still meet the path crossing it, so it's where the two exactly cross
		let exact = |point: Point, t: f64| {
			let near = self.given_segments_around(point, slip);
			let passes = near.flat_map(|(_, segment)| passes_near(segment, point, slip, self.epsilon).into_iter().map(move |other_t| (segment, other_t)));
			let crossings = passes.filter_map(|(segment, other_t)| crossing_near(curve, segment, t, other_t));
			let moved = |t: f64| (curve.eval(t) - point).hypot();
			crossings.filter(|&t| moved(t) <= slip).min_by(|&a, &b| moved(a).total_cmp(&moved(b))).unwrap_or(t)
		};

		let edge_ends = self.edge_ends.get_or_init(|| {
			let mut ends: Vec<Point> = self.chained_edges(false).iter().filter_map(Edge::ends).flatten().collect();
			ends.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
			ends.dedup();
			ends
		});

		// Few of the ends in the box around the whole curve are in one around a stretch of it
		let reach = self.speck + 2. * self.epsilon;
		let stretches: Vec<Rect> = stretch_bounds(&curve).into_iter().map(|bounds| bounds.inflate(reach, reach)).collect();

		let bounds = curve.bounding_box().inflate(self.speck, self.speck);
		let mut parameters: Vec<f64> = within_columns(edge_ends, bounds.x0, bounds.x1)
			.filter(|&point| bounds.contains(point) && stretches.iter().any(|stretch| stretch.contains(point)))
			.flat_map(|point| passes_near(curve, point, self.speck, self.epsilon).into_iter().map(move |t| (point, t)))
			.filter(|&(_, t)| !is_at_end(t))
			.map(|(point, t)| exact(point, t))
			.collect();

		parameters.sort_by(f64::total_cmp);
		parameters.dedup_by(|a, b| (*a - *b).abs() <= SAME_PARAMETER);
		parameters
	}

	/// The faces on either side of the smooth edge, where there are any.
	pub fn faces_beside(&self, smooth_edge: usize) -> [Option<usize>; 2] {
		self.smooth_edges().get(smooth_edge).map_or([None; 2], |edge| edge.sides)
	}

	/// The smooth edges beside the face, in order, with any that ends inside it listed as well.
	pub fn edges_beside(&self, face: usize) -> &[usize] {
		let edges_beside = self.edges_beside.get_or_init(|| {
			let mut beside = vec![Vec::new(); self.faces.len()];
			for (index, edge) in self.smooth_edges().iter().enumerate() {
				let [first, second] = edge.sides;
				for face in first.into_iter().chain(second.filter(|_| second != first)) {
					beside[face].push(index);
				}
			}
			beside
		});
		edges_beside.get(face).map(Vec::as_slice).unwrap_or_default()
	}

	/// The smooth edges beside any of the faces, in order.
	pub fn edges_beside_any(&self, faces: &[usize]) -> Vec<usize> {
		let mut edges: Vec<usize> = faces.iter().flat_map(|&face| self.edges_beside(face)).copied().collect();
		edges.sort_unstable();
		edges.dedup();
		edges
	}

	/// Whether the face is no wider on average than the sweep can misplace a curve, as where outlines that were meant to coincide part,
	/// so it doesn't count as something showing there. This takes in some wider than what's folded away, which can be too wide to be sure of
	/// but are still nothing anyone would look for. The inside of a thin shape that nothing cuts into was likely drawn to be there,
	/// unless it's as thin as a loop that an earlier sweep can leave beside an outline.
	pub fn is_sliver(&self, face: usize) -> bool {
		let Face { path, label, is_sliver, .. } = &self.faces[face];
		*is_sliver.get_or_init(|| {
			let (area, perimeter) = (local_area(path).abs(), path.perimeter(self.slip.max(self.epsilon)));
			let is_within = |width: f64| 2. * area <= perimeter * width;
			let is_uncut = || self.uncut.get_or_init(|| uncut_insides(&self.topology, &self.labels, &self.spans, self.subpaths.len()))[*label];
			is_within(self.slip) && (is_within(self.sliver_width) || !is_uncut())
		})
	}

	/// How far apart the ends of smooth edges that meet can be, as across an edge between them too small to be one.
	pub fn meeting_distance(&self) -> f64 {
		2. * self.speck + self.epsilon
	}

	/// The smooth edges some path draws that meet the given one at either of its ends.
	pub fn smooth_edges_meeting(&self, smooth_edge: usize) -> &[usize] {
		let meeting = self.meeting_edges.get_or_init(|| self.find_meeting_edges());
		meeting.get(smooth_edge).map(Vec::as_slice).unwrap_or_default()
	}

	/// For each smooth edge, the drawn ones with an end at one of its own. Takes O(n log n) time for n edges, few of which meet at any one place.
	fn find_meeting_edges(&self) -> Vec<Vec<usize>> {
		let edges = self.smooth_edges();
		let distance = self.meeting_distance();

		let mut ends: Vec<(usize, Point)> = edges
			.iter()
			.enumerate()
			.flat_map(|(index, edge)| edge.ends().into_iter().flatten().map(move |end| (index, end)))
			.collect();

		// Ordered along a slanted axis, since a grid of lines has many of them in each column and row
		const SLANT: Vec2 = Vec2::new(1., 0.618_033_988_75);
		let along_slant = |point: Point| SLANT.dot(point.to_vec2());
		ends.sort_by(|(_, a), (_, b)| along_slant(*a).total_cmp(&along_slant(*b)));

		let mut meeting = vec![Vec::new(); edges.len()];
		for (position, &(index, end)) in ends.iter().enumerate() {
			let farthest = along_slant(end) + 2. * distance;
			let beside = ends[position + 1..].iter().take_while(|(_, other)| along_slant(*other) <= farthest);
			for &(other, _) in beside.filter(|&&(other, other_end)| other != index && (end - other_end).hypot() <= distance) {
				for (edge, met) in [(index, other), (other, index)].into_iter().filter(|&(_, met)| edges[met].drawn) {
					meeting[edge].push(met);
				}
			}
		}
		for others in &mut meeting {
			others.sort_unstable();
			others.dedup();
		}
		meeting
	}

	/// All the input's subpaths, if any run along the smooth edges: those along them as open paths without their stretches there
	/// (and without what isn't drawn of them), and what's drawn of the rest as it was.
	pub fn without_smooth_edges(&self, smooth_edges: &[usize], input: usize) -> Option<BezPath> {
		let removed = self.all_alongside(smooth_edges, input);
		let spans = removed.iter().flat_map(|&segment| &self.spans[segment]);
		let along: std::collections::HashSet<u32> = spans.map(|span| span.tag).filter(|&subpath| self.input_of(subpath) == input).collect();
		if along.is_empty() {
			return None;
		}

		let settles = self.any_longer_than_slip(smooth_edges);
		let mut stretches = self
			.stretches_of(|subpath, _| along.contains(&subpath), |segment| removed.contains(&segment), settles)
			.into_iter()
			.peekable();

		let mut path = BezPath::new();
		for (index, subpath) in (0..).zip(&self.subpaths).filter(|(_, subpath)| subpath.input == input) {
			match stretches.next_if(|(along, _)| *along == index) {
				Some((_, stretches)) => path.extend(self.remains_of(index, &stretches).into_iter().flatten()),
				None => path.extend(subpath.given.iter()),
			}
		}
		Some(path)
	}

	/// The smooth edges without any no longer than a slip, unless they're all that short, since those are only left over beside the rest.
	pub fn without_slips(&self, smooth_edges: &[usize]) -> Vec<usize> {
		let long: Vec<usize> = smooth_edges.iter().copied().filter(|&edge| self.any_longer_than_slip(&[edge])).collect();
		if long.is_empty() { smooth_edges.to_vec() } else { long }
	}

	/// Whether the smooth edge is no longer than a slip, unless they all are.
	pub fn is_slip(&self, smooth_edge: usize) -> bool {
		!self.any_longer_than_slip(&[smooth_edge]) && (0..self.smooth_edges().len()).any(|edge| self.any_longer_than_slip(&[edge]))
	}

	fn any_longer_than_slip(&self, smooth_edges: &[usize]) -> bool {
		let mut edges = smooth_edges.iter().filter_map(|&edge| self.smooth_edges().get(edge));
		edges.any(|edge| edge.path.segments().map(control_polygon_length).sum::<f64>() > self.slip)
	}

	/// The output segments along those of the smooth edges that the input's paths run along, with those running alongside them.
	fn all_alongside(&self, smooth_edges: &[usize], input: usize) -> std::collections::HashSet<OutputSegIdx> {
		let edges = smooth_edges.iter().filter_map(|&edge| self.smooth_edges().get(edge)).filter(|edge| edge.is_of(input));
		edges.flat_map(|edge| self.segments_alongside(&edge.segments)).collect()
	}

	/// Has each run of the drawn stretches no longer than a slip go along with what's beside it, removed or not.
	/// So the stretches along edges and what remains without them divide the path at the same places. O(runs × stretches), slips being few.
	fn settle_slips(&self, stretches: &mut [Stretch], is_closed: bool) {
		let count = stretches.len();
		let lengths: Vec<f64> = stretches.iter().map(|stretch| control_polygon_length(stretch.swept.subsegment(stretch.from..stretch.to))).collect();

		loop {
			// The runs, with a closed path's last one going on into its first
			let mut runs: Vec<(Vec<usize>, f64)> = Vec::new();
			for index in 0..count {
				match runs.last_mut().filter(|_| index > 0 && stretches[index].removed == stretches[index - 1].removed) {
					Some((run, length)) => {
						run.push(index);
						*length += lengths[index];
					}
					None => runs.push((vec![index], lengths[index])),
				}
			}
			if is_closed
				&& runs.len() > 1
				&& stretches[0].removed == stretches[count - 1].removed
				&& let Some((run, length)) = runs.pop()
			{
				runs[0].0.extend(run);
				runs[0].1 += length;
			}

			let shortest = runs.iter().min_by(|(_, a), (_, b)| a.total_cmp(b)).filter(|(_, length)| runs.len() > 1 && *length <= self.slip);
			let Some((run, _)) = shortest else { break };
			for &index in run {
				stretches[index].removed = !stretches[index].removed;
			}
		}
	}

	/// The stretches of the input's paths along the smooth edges, joined where they follow one another, with each path that's along them throughout as it was given.
	pub fn stretches_along(&self, smooth_edges: &[usize], input: usize) -> BezPath {
		let chosen = self.all_alongside(smooth_edges, input);
		let settles = self.any_longer_than_slip(smooth_edges);
		let stretches = self.stretches_of(|subpath, _| self.input_of(subpath) == input, |segment| !chosen.contains(&segment), settles);

		let mut path = BezPath::new();
		for (index, stretches) in stretches {
			let subpath = &self.subpaths[index as usize];
			if stretches.iter().all(|stretch| !stretch.removed || subpath.is_undrawn(stretch.segment)) {
				path.extend(subpath.given.iter());
			} else {
				path.extend(self.remains_of(index, &stretches).into_iter().flatten());
			}
		}
		path
	}

	/// What remains of the subpath once its removed stretches are gone, as open paths longer than a speck.
	fn remains_of(&self, subpath: u32, stretches: &[Stretch]) -> Vec<BezPath> {
		let subpath = &self.subpaths[subpath as usize];
		let closed_with_last_segment = subpath.is_drawn_closed().then(|| subpath.split_from.len().saturating_sub(1));
		remaining_pieces(stretches, closed_with_last_segment, self.epsilon)
			.into_iter()
			.filter(|piece| piece.segments().map(control_polygon_length).sum::<f64>() > self.speck)
			.map(|piece| self.retraced(&tidy_line(&piece, self.epsilon), |anchor| self.is_near_junction(anchor)))
			.filter(|piece| piece.segments().next().is_some())
			.collect()
	}

	/// The stretches of each chosen subpath along the output, sorted into the subpath's own order, each marked removed if `removed` says so of its output segment,
	/// with any no longer than a slip going along with what's beside it if this `settles` them. What only bounds a region is removed too, since it isn't drawn.
	/// Takes time linear in how much of the output the chosen subpaths run along, plus sorting each one's stretches, after the first time.
	fn stretches_of(&self, chosen: impl Fn(u32, bool) -> bool, removed: impl Fn(OutputSegIdx) -> bool, settles: bool) -> Vec<(u32, Vec<Stretch>)> {
		let stretch_of = |segment: OutputSegIdx, span: &InputSpan<u32>| {
			// Turned to run the way the subpath does
			let forward = span.start <= span.end;
			let (from, to) = if forward { (span.start, span.end) } else { (span.end, span.start) };
			let start = if forward { segment.first_half() } else { segment.second_half() };

			Stretch {
				segment: span.segment,
				from,
				to,
				swept: span.swept,
				start_meets_others: self.junctions().contains(&place_of(&self.topology, start)),
				removed: removed(segment),
			}
		};

		(0..)
			.zip(&self.subpaths)
			.filter(|(subpath, swept)| chosen(*subpath, matches!(swept.kind, SubpathKind::Line)))
			.filter_map(|(subpath, swept)| {
				let spans_along = |&segment: &OutputSegIdx| self.spans[segment].iter().filter(move |span| span.tag == subpath).map(move |span| (segment, span));
				let spans = self.segments_along(subpath).iter().flat_map(spans_along);
				let mut stretches: Vec<Stretch> = spans.map(|(segment, span)| stretch_of(segment, span)).collect();
				if stretches.is_empty() {
					return None;
				}
				stretches.sort_by(|a, b| a.segment.cmp(&b.segment).then(a.from.total_cmp(&b.from)));

				for alike in stretches.chunk_by_mut(|a, b| swept.is_undrawn(a.segment) == swept.is_undrawn(b.segment)) {
					if swept.is_undrawn(alike[0].segment) {
						alike.iter_mut().for_each(|stretch| stretch.removed = true);
					} else if settles {
						self.settle_slips(alike, swept.is_drawn_closed());
					}
				}
				Some((subpath, stretches))
			})
			.collect()
	}
}

/// Open lines with only one of any segments that coincide left to sweep, since the sweep can part them where they turn back up or down
/// and leave edges that divide them there.
struct SingleLines {
	/// What's swept of each line that has any, with its subpath.
	swept: Vec<(BezPath, u32)>,
	/// Which of its line's segments each one swept is.
	places: std::collections::HashMap<u32, Vec<usize>>,
	/// The segments left out, by the line and segment swept in their place.
	left_out: std::collections::HashMap<(u32, usize), Vec<Coinciding>>,
}

struct Coinciding {
	subpath: u32,
	segment: usize,
	path: PathSeg,
	/// Whether it runs the other way.
	reversed: bool,
}

impl SingleLines {
	/// Finds the segments among the lines that lie within `tolerance` of one another all along and end at the same anchors. Takes linear time.
	fn among<'a>(lines: impl Iterator<Item = (&'a BezPath, u32)>, tolerance: f64) -> Self {
		type Ends = [[u64; 2]; 2];

		let mut lines_kept = Self {
			swept: Vec::new(),
			places: Default::default(),
			left_out: Default::default(),
		};
		let mut known: std::collections::HashMap<Ends, Vec<(u32, usize, PathSeg)>> = Default::default();
		let coincide = |a: PathSeg, b: PathSeg| {
			let same_kind = std::mem::discriminant(&a) == std::mem::discriminant(&b);
			same_kind && control_points(&a).into_iter().zip(control_points(&b)).all(|(a, b)| (a - b).hypot() <= tolerance)
		};

		for (line, subpath) in lines {
			let (mut swept, mut places) = (BezPath::new(), Vec::new());
			let mut last = None;
			for (segment, path) in line.segments().enumerate() {
				// Adding zero makes negative zero positive
				let mut ends = [path.start(), path.end()].map(|end| [end.x + 0., end.y + 0.].map(f64::to_bits));
				ends.sort_unstable();
				let there = known.entry(ends).or_default();
				let same = there.iter().find_map(|&(subpath, segment, other)| {
					let reversed = !coincide(path, other);
					(!reversed || coincide(path.reverse(), other)).then_some(((subpath, segment), reversed))
				});

				if let Some((swept_as, reversed)) = same {
					let coinciding = Coinciding { subpath, segment, path, reversed };
					lines_kept.left_out.entry(swept_as).or_default().push(coinciding);
					continue;
				}

				there.push((subpath, segment, path));
				if last != Some(path.start()) {
					swept.move_to(path.start());
				}
				swept.push(path.as_path_el());
				last = Some(path.end());
				places.push(segment);
			}

			if !places.is_empty() {
				lines_kept.swept.push((swept, subpath));
				lines_kept.places.insert(subpath, places);
			}
		}
		lines_kept
	}

	/// The stretch of the segment that was swept, along with those of any left out for it.
	fn spans_of_all(&self, mut span: InputSpan<u32>) -> SmallVec<[InputSpan<u32>; 2]> {
		if !span.curve {
			return smallvec![span];
		}
		span.segment = self.places.get(&span.tag).and_then(|places| places.get(span.segment)).copied().unwrap_or(span.segment);

		let others = self.left_out.get(&(span.tag, span.segment)).into_iter().flatten().map(|other| {
			let along = |t: f64| if other.reversed { 1. - t } else { t };
			// One straight enough to be swept as a line is gone along as one
			let is_as_swept = std::mem::discriminant(&span.swept) == std::mem::discriminant(&other.path);
			let swept = if is_as_swept {
				other.path
			} else if other.reversed {
				span.swept.reverse()
			} else {
				span.swept
			};
			InputSpan {
				tag: other.subpath,
				segment: other.segment,
				swept,
				start: along(span.start),
				end: along(span.end),
				..span
			}
		});
		std::iter::once(span).chain(others).collect()
	}
}

/// The length of the control polygon of the segment's stretch between the parameters, in either order.
fn length_between(segment: PathSeg, a: f64, b: f64) -> f64 {
	control_polygon_length(segment.subsegment(a.min(b)..a.max(b)))
}

/// The stretch of each swept segment along the output segment, as the topology gives them by how far up the curve their ends are,
/// but found again where that puts them further along a nearly level one than they are.
fn exact_spans(topology: &Topology<SparseWinding>, segment: OutputSegIdx) -> impl Iterator<Item = InputSpan<u32>> + '_ {
	let ends = [segment.first_half(), segment.second_half()].map(|half| topology.point(half).to_kurbo());
	topology.input_spans(segment).map(move |span| {
		let exact = |t: f64, end: Point| {
			let nearest = span.swept.nearest(end, 1e-12);
			let off_by = (span.swept.eval(t) - end).hypot();

			// Where a segment crosses itself, the nearest can be on its other pass, a loop away
			let is_same_pass = || length_between(span.swept, t, nearest.t) <= 4. * off_by;
			if nearest.distance_sq.sqrt() < off_by && is_same_pass() { nearest.t } else { t }
		};
		InputSpan {
			start: exact(span.start, ends[0]),
			end: exact(span.end, ends[1]),
			..span
		}
	})
}

/// Those of the points, given in order from left to right, from one x-coordinate to another.
fn within_columns(points: &[Point], from: f64, to: f64) -> impl Iterator<Item = Point> + '_ {
	let first = points.partition_point(|point| point.x < from);
	points[first..].iter().copied().take_while(move |point| point.x <= to)
}

/// The point the half segment starts from, as a key that's the same for all that meet there.
fn place_of(topology: &Topology<SparseWinding>, half: HalfOutputSegIdx) -> [u64; 2] {
	let point = topology.point(half);
	[point.x.to_bits(), point.y.to_bits()]
}

/// A part of a swept segment that an outline follows.
#[derive(Clone, Copy)]
struct Course {
	subpath: u32,
	segment: usize,
	swept: PathSeg,
	from: f64,
	to: f64,
	/// Where it starts among the points of the sweep.
	start: Point,
}

impl Course {
	fn path(&self) -> PathSeg {
		if self.from <= self.to {
			self.swept.subsegment(self.from..self.to)
		} else {
			self.swept.subsegment(self.to..self.from).reverse()
		}
	}

	/// Whether the other is part of the same segment.
	fn is_along(&self, other: &Self) -> bool {
		self.subpath == other.subpath && self.segment == other.segment
	}

	/// Whether it goes on along the segment from about where the other ends, rather than meeting that where the segment crosses itself.
	fn goes_on_from(&self, previous: &Self, tolerance: f64) -> bool {
		self.is_along(previous) && (previous.to == self.from || length_between(self.swept, previous.to, self.from) <= tolerance)
	}
}

/// The subpaths an edge belongs to: those whose winding changes across it, and the cutting lines running along it.
fn subpaths_along(topology: &Topology<SparseWinding>, spans: &Spans, segment: OutputSegIdx) -> SmallVec<[u32; 4]> {
	let half = segment.first_half();
	let (a, b) = (topology.winding_clockwise(half), topology.winding_counter_clockwise(half));
	let is_along = |span: &&InputSpan<u32>| span.curve || a.of(span.tag) != b.of(span.tag);
	spans[segment].iter().filter(is_along).map(|span| span.tag).collect()
}

/// A union-find forest over the integers below its size.
pub struct DisjointSets {
	parent: Vec<usize>,
}

impl DisjointSets {
	pub fn new(size: usize) -> Self {
		Self { parent: (0..size).collect() }
	}

	pub fn find(&mut self, mut element: usize) -> usize {
		while self.parent[element] != element {
			self.parent[element] = self.parent[self.parent[element]];
			element = self.parent[element];
		}
		element
	}

	pub fn union(&mut self, a: usize, b: usize) {
		let (a, b) = (self.find(a), self.find(b));
		if a != b {
			self.parent[a] = b;
		}
	}
}

/// The average width up to which a face is a sliver among outlines with this extent, being a fraction of how far the sweep can misplace a curve near its extremes,
/// sqrt(extent × epsilon), above a floor for small extents.
fn sliver_width_over(extent: f64, epsilon: f64) -> f64 {
	((extent * epsilon).sqrt() / 3.).max(300. * epsilon)
}

/// The length up to which a piece of an outline is a speck among outlines with this extent.
fn speck_over(extent: f64, epsilon: f64) -> f64 {
	(100. * epsilon).min(extent / 1000.)
}

/// How far along a path the sweep can misplace where another among outlines with this extent meets it at a slant.
fn slip_over(extent: f64, epsilon: f64) -> f64 {
	(2. * (extent * epsilon).sqrt()).min(extent / 1000.)
}

/// The face each face counts as once slivers are folded into a neighbor that isn't one, that they share the most boundary with or reach through other slivers.
/// A sliver is a face narrower than `width` (by twice its area over its outline's length), as the sweep leaves where outlines nearly coincide,
/// unless it's the inside of a thin shape no other outline cuts into, however small. Also gives the bounds and average width of each sliver.
fn sliver_folds(
	topology: &Topology<SparseWinding>,
	labels: &Faces<SparseWinding>,
	spans: &Spans,
	outlines: &[Vec<BezPath>],
	subpath_count: usize,
	width: f64,
	epsilon: f64,
) -> (Vec<usize>, Vec<(Rect, f64)>) {
	let count = labels.count();
	let areas: Vec<f64> = outlines.iter().map(|loops| loops.iter().map(local_area).sum::<f64>().abs()).collect();
	let sliver_width = |label: usize| -> Option<f64> {
		let average = |area: f64, length: f64| if area <= 0. { 0. } else { 2. * area / length };
		let within_width = |average: &f64| *average <= width;

		// Measured along the handles, since a sliver can hook out sideways between nearby ends.
		// A corridor of no width attached to a face lengthens its outline without making it thinner, so it's left out.
		let perimeter = outline_length(&outlines[label]);
		let with_corridors = Some(average(areas[label], perimeter)).filter(within_width)?;
		let without_corridors = outline_length_without_corridors(&outlines[label], epsilon);
		let corridor_area = (perimeter - without_corridors) / 2. * epsilon;
		Some(with_corridors.max(average(areas[label] - corridor_area, without_corridors))).filter(within_width)
	};
	let mut widths: Vec<Option<f64>> = (0..count).map(|label| if label == Faces::<SparseWinding>::UNBOUNDED { None } else { sliver_width(label) }).collect();
	if widths.iter().all(Option::is_none) {
		return ((0..count).collect(), Vec::new());
	}
	for (width, uncut) in widths.iter_mut().zip(uncut_insides(topology, labels, spans, subpath_count)) {
		width.take_if(|_| uncut);
	}
	let sliver: Vec<bool> = widths.iter().map(Option::is_some).collect();

	let bounds = |label: usize| {
		let loops = outlines[label].iter().map(BezPath::control_box);
		loops.reduce(|a, b| a.union(b)).unwrap_or_default()
	};
	let slivers = widths.iter().enumerate().filter_map(|(label, width)| Some((bounds(label), (*width)?))).collect();

	// The boundary length each sliver shares with each neighbor
	let mut shared: std::collections::HashMap<(usize, usize), f64> = Default::default();
	for half in topology.segment_indices().map(|segment| segment.first_half()) {
		let (a, b) = (labels.clockwise(half), labels.counter_clockwise(half));
		let (start, end) = (topology.point(half), topology.point(half.other_half()));
		let length = (end.x - start.x).hypot(end.y - start.y);
		for (face, neighbor) in [(a, b), (b, a)].into_iter().filter(|&(face, neighbor)| sliver[face] && face != neighbor) {
			*shared.entry((face, neighbor)).or_default() += length;
		}
	}

	// Each sliver's neighbors in a fixed order, so the folds come out the same every time
	let mut neighbors: Vec<Vec<(usize, f64)>> = vec![Vec::new(); count];
	for (&(face, neighbor), &length) in &shared {
		neighbors[face].push((neighbor, length));
	}
	for list in &mut neighbors {
		list.sort_by_key(|&(neighbor, _)| neighbor);
	}

	// Slivers fold a ring at a time outward from the faces that stay, each into the neighbor already settled that it shares the most boundary with,
	// preferring one that stays, so a cluster of slivers ends up in a face that stays rather than one of its own
	let mut folded: Vec<Option<usize>> = (0..count).map(|face| (!sliver[face]).then_some(face)).collect();
	loop {
		let ring: Vec<(usize, usize)> = (0..count)
			.filter(|&face| folded[face].is_none())
			.filter_map(|face| {
				let settled = neighbors[face].iter().filter_map(|&(neighbor, length)| Some((folded[neighbor]?, !sliver[neighbor], length)));
				let best = settled.reduce(|best, candidate| if (candidate.1, candidate.2) > (best.1, best.2) { candidate } else { best });
				best.map(|(target, ..)| (face, target))
			})
			.collect();
		if ring.is_empty() {
			break;
		}
		for (face, target) in ring {
			folded[face] = Some(target);
		}
	}

	(folded.iter().enumerate().map(|(face, target)| target.unwrap_or(face)).collect(), slivers)
}

/// Whether each face is the whole inside of a shape: bounded by one subpath alone, which bounds nothing else but what's outside of it.
/// Takes time linear in the size of the topology.
fn uncut_insides(topology: &Topology<SparseWinding>, labels: &Faces<SparseWinding>, spans: &Spans, subpath_count: usize) -> Vec<bool> {
	// Up to three of the faces each subpath bounds and two of the subpaths bounding each face, which is as many as it takes to tell
	let mut faces_of_subpath: Vec<SmallVec<[usize; 3]>> = vec![SmallVec::new(); subpath_count];
	let mut subpaths_of_face: Vec<SmallVec<[u32; 2]>> = vec![SmallVec::new(); labels.count()];
	for segment in topology.segment_indices() {
		let half = segment.first_half();
		let (a, b) = (labels.clockwise(half), labels.counter_clockwise(half));
		if a == b {
			continue;
		}

		for subpath in subpaths_along(topology, spans, segment) {
			let faces = &mut faces_of_subpath[subpath as usize];
			for face in [a, b] {
				if faces.len() < 3 && !faces.contains(&face) {
					faces.push(face);
				}
				let subpaths = &mut subpaths_of_face[face];
				if subpaths.len() < 2 && !subpaths.contains(&subpath) {
					subpaths.push(subpath);
				}
			}
		}
	}

	let is_uncut = |subpaths: &SmallVec<[u32; 2]>| matches!(subpaths[..], [subpath] if faces_of_subpath[subpath as usize].len() <= 2);
	subpaths_of_face.iter().map(is_uncut).collect()
}

/// How long the outline is, measured along its handles.
fn outline_length(loops: &[BezPath]) -> f64 {
	loops.iter().flat_map(BezPath::segments).map(control_polygon_length).sum()
}

/// How long the outline is, leaving out straight stretches it runs out and back along within `tolerance`, as a corridor of no width between near-coincident outlines does.
fn outline_length_without_corridors(loops: &[BezPath], tolerance: f64) -> f64 {
	let segments: Vec<PathSeg> = loops.iter().flat_map(BezPath::segments).collect();
	let close = |a: Point, b: Point| (a - b).hypot() <= tolerance;

	let mut retraced = vec![false; segments.len()];
	for index in 0..segments.len() {
		let PathSeg::Line(line) = segments[index] else { continue };
		if retraced[index] {
			continue;
		}

		let back = (index + 1..segments.len()).find(|&other| !retraced[other] && matches!(segments[other], PathSeg::Line(back) if close(back.p0, line.p1) && close(back.p1, line.p0)));
		if let Some(back) = back {
			retraced[index] = true;
			retraced[back] = true;
		}
	}

	segments
		.iter()
		.zip(&retraced)
		.filter(|(_, retraced)| !**retraced)
		.map(|(segment, _)| control_polygon_length(*segment))
		.sum()
}

/// The length of a segment's control polygon, which bounds the curve's length from above.
fn control_polygon_length(segment: PathSeg) -> f64 {
	match segment {
		PathSeg::Line(line) => (line.p1 - line.p0).hypot(),
		PathSeg::Quad(quad) => (quad.p1 - quad.p0).hypot() + (quad.p2 - quad.p1).hypot(),
		PathSeg::Cubic(cubic) => (cubic.p1 - cubic.p0).hypot() + (cubic.p2 - cubic.p1).hypot() + (cubic.p3 - cubic.p2).hypot(),
	}
}

/// Which of the others run side by side with the curve within `reach`, or within about as far as the nearest is if none do, or else just the nearest.
fn those_beside(curve: PathSeg, others: &[PathSeg], bounds: &BoundsGrid, reach: f64, accuracy: f64) -> Vec<usize> {
	let reached_within = |reach: f64| bounds.reached_by(curve.bounding_box().inflate(reach, reach));
	let side_by_side_within = |reach: f64| {
		let mut near = reached_within(reach);
		near.retain(|&index| run_side_by_side(curve, others[index], reach, accuracy));
		near
	};

	let near = side_by_side_within(reach);
	if !near.is_empty() {
		return near;
	}

	let middle = curve.eval(0.5);
	let distance_to = |index: usize| others[index].nearest(middle, accuracy).distance_sq.sqrt();
	let widened = (0..64).map(|doublings| reached_within(reach * 2_f64.powi(doublings))).find(|reached| !reached.is_empty());

	// Any nearer than the first ones come upon are within the nearest of those
	let limit = widened.into_iter().flatten().map(distance_to).min_by(f64::total_cmp).unwrap_or_default();
	let candidates = reached_within(2. * limit).into_iter().map(|index| (distance_to(index), index));
	let Some((distance, nearest)) = candidates.min_by(|(a, _), (b, _)| a.total_cmp(b)) else {
		return Vec::new();
	};
	let near = side_by_side_within(2. * distance);
	if near.is_empty() { vec![nearest] } else { near }
}

/// Whether the curves head the same way beside each other within `reach` for about half of the shorter one or more, rather than only meeting end to end or at a corner.
fn run_side_by_side(a: PathSeg, b: PathSeg, reach: f64, accuracy: f64) -> bool {
	let beside = |curve: PathSeg, point: Point| Some(curve.nearest(point, accuracy)).filter(|nearest| nearest.distance_sq <= reach * reach);

	// Curves side by side are so between the end of one and the end of another
	let ends_of_a = [0., 1.].into_iter().filter(|&end| beside(b, a.eval(end)).is_some());
	let ends_of_b = [b.start(), b.end()].into_iter().filter_map(|end| beside(a, end)).map(|nearest| nearest.t);
	let (from, to) = ends_of_a.chain(ends_of_b).fold((f64::INFINITY, f64::NEG_INFINITY), |(from, to), t| (from.min(t), to.max(t)));
	if from > to {
		return false;
	}

	// One that lies across two others is beside at least one of them for half its length
	let shorter = control_polygon_length(a).min(control_polygon_length(b));
	let middle = from.midpoint(to);
	control_polygon_length(a.subsegment(from..to)) > shorter * 0.49 && head_the_same_way(&a, middle, &b, b.nearest(a.eval(middle), accuracy).t)
}

/// Whether the curves' directions at those places are within 30 degrees, either way along them.
fn head_the_same_way(a: &PathSeg, a_t: f64, b: &PathSeg, b_t: f64) -> bool {
	const SAME_WAY_SINE: f64 = 0.5;

	let (a, b) = (direction_at(a, a_t), direction_at(b, b_t));
	a.cross(b).abs() <= SAME_WAY_SINE * a.hypot() * b.hypot()
}

/// The signed area of a path, measured about its first point so that far from the origin, rounding can't swamp a small one.
pub(crate) fn local_area(path: &BezPath) -> f64 {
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
/// Gives which of its subpath's segments each of the resulting ones is part of.
pub(crate) fn meet_exactly(subpaths: &mut [BezPath], epsilon: f64) -> Vec<Vec<u32>> {
	weld_anchors(subpaths, epsilon);
	split_at_nearby_anchors(subpaths, epsilon)
}

/// Snaps the anchors of subpaths that lie within `tolerance` of an earlier one onto it, so outlines meant to meet,
/// like those an earlier gesture cut apart, meet exactly instead of leaving slivers or gaps between them. Takes linear time.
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
/// so an outline running along part of an edge or with a corner on it, as an earlier gesture's cut can have, meets that edge exactly.
/// Gives which of its subpath's segments each of the resulting ones is part of.
/// Takes O(n log n) time for n anchors when few lie in any segment's bounds, but O(n²) when many do, as for long parallel diagonals.
fn split_at_nearby_anchors(subpaths: &mut [BezPath], tolerance: f64) -> Vec<Vec<u32>> {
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
	let mut split_from = Vec::with_capacity(subpaths.len());
	for subpath in subpaths {
		let mut split = BezPath::new();
		let mut changed = false;
		let mut original_segments = Vec::new();

		for (segment, original) in subpath.segments().zip(0..) {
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
			original_segments.extend(std::iter::repeat_n(original, cuts.len() + 1));
			changed |= !cuts.is_empty();
		}

		if changed {
			if subpath.elements().last() == Some(&PathEl::ClosePath) {
				split.close_path();
			}
			*subpath = split;
		}
		split_from.push(original_segments);
	}

	split_from
}

/// The segment as a line if its handles lie within `epsilon` of the line between its ends, as for a curve the sweep cut down to a sliver.
fn straightened(segment: PathSeg, epsilon: f64) -> PathSeg {
	let chord = Line::new(segment.start(), segment.end());
	let handles: SmallVec<[Point; 2]> = match segment {
		PathSeg::Line(_) => return segment,
		PathSeg::Quad(quad) => smallvec![quad.p1],
		PathSeg::Cubic(cubic) => smallvec![cubic.p1, cubic.p2],
	};

	let flat = handles.iter().all(|&handle| chord.nearest(handle, epsilon * 1e-3).distance_sq <= epsilon * epsilon);
	if flat { PathSeg::Line(chord) } else { segment }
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

/// The outline of the region that the subpath bounds, closed, along with what's drawn of it and which of its segments aren't.
/// One with any of those is turned to end with one, so nothing drawn goes on across its start.
fn region_outline(subpath: BezPath, is_drawn: impl Fn(PathSeg) -> bool) -> (BezPath, BezPath, Vec<u32>) {
	let given = quantized(&subpath);
	let path = quantized(&closed(subpath));
	let given_count = given.segments().count();
	let mut segments: Vec<(PathSeg, bool)> = path.segments().enumerate().map(|(index, segment)| (segment, index < given_count && is_drawn(segment))).collect();
	let Some(last_undrawn) = segments.iter().rposition(|(_, is_drawn)| !is_drawn) else {
		return (path, given, Vec::new());
	};

	segments.rotate_left(last_undrawn + 1);
	let path_along = |segments: &[(PathSeg, bool)]| BezPath::from_path_segments(segments.iter().map(|(segment, _)| *segment));
	let drawn = segments.chunk_by(|(_, a), (_, b)| a == b).filter(|alike| alike[0].1).flat_map(path_along).collect();
	let undrawn = (0..).zip(&segments).filter(|(_, (_, is_drawn))| !is_drawn).map(|(index, _)| index).collect();
	let mut path = path_along(&segments);
	path.close_path();
	(path, drawn, undrawn)
}

/// Splits a path into its subpaths, each starting at a move.
pub fn split_subpaths(path: &BezPath) -> Vec<BezPath> {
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

/// Combines a region's loops into one path, dropping loops that enclose nothing and pieces no bigger than `epsilon`, and joining each run of straight pieces
/// that continue in a line (within `epsilon`) into one, where other outlines once crossed. Curved pieces keep the anchors they were split at.
fn tidy_outline(loops: Vec<BezPath>, epsilon: f64) -> BezPath {
	let mut result = BezPath::new();

	for subpath in loops {
		if !encloses_area(&subpath, epsilon) {
			continue;
		}

		let segments = visible_segments(&closed(subpath), epsilon);
		if segments.is_empty() {
			continue;
		}
		let continues = |previous: &PathSeg, next: &PathSeg| continues_in_line(previous, next, epsilon);

		// Start at a corner so no run wraps around the start
		let count = segments.len();
		let start = (0..count).find(|&index| !continues(&segments[(index + count - 1) % count], &segments[index])).unwrap_or(0);

		let mut joined: Vec<PathSeg> = Vec::with_capacity(count);
		for offset in 0..count {
			let segment = segments[(start + offset) % count];
			match joined.last_mut() {
				Some(PathSeg::Line(previous)) if continues(&PathSeg::Line(*previous), &segment) => previous.p1 = segment.end(),
				_ => joined.push(segment),
			}
		}

		result.move_to(joined[0].start());
		for segment in &joined {
			result.push(segment.as_path_el());
		}
		result.close_path();
	}

	result
}

/// An open path without its pieces no bigger than `epsilon`. Unlike [`tidy_outline`], it keeps the anchors where other paths crossed.
fn tidy_line(line: &BezPath, epsilon: f64) -> BezPath {
	let segments = visible_segments(line, epsilon);
	let mut result = BezPath::new();
	if let Some(first) = segments.first() {
		result.move_to(first.start());
		for segment in &segments {
			result.push(segment.as_path_el());
		}
	}
	result
}

/// The sine of the widest angle two segments can meet at and still count as joined smoothly.
pub const SMOOTH_JOIN_SINE: f64 = 0.01;

/// The smooth run each of the subpath's segments is in, numbered along it from zero. A new run begins where segments longer than `speck` meet at an angle
/// or a line meets a curve, and a closed subpath's last run is its first where the two join smoothly across its start.
fn smooth_runs(segments: &[PathSeg], closed: bool, speck: f64) -> Vec<u32> {
	let continues = |previous: &PathSeg, next: &PathSeg| {
		let same_kind = matches!(previous, PathSeg::Line(_)) == matches!(next, PathSeg::Line(_));
		let (arriving, leaving) = (end_tangent(previous), start_tangent(next));
		let lengths = arriving.hypot() * leaving.hypot();
		same_kind && lengths > 0. && arriving.dot(leaving) > 0. && arriving.cross(leaving).abs() <= SMOOTH_JOIN_SINE * lengths
	};

	let mut runs = Vec::with_capacity(segments.len());
	let mut run = 0;
	let (mut first, mut last): (Option<&PathSeg>, Option<&PathSeg>) = (None, None);
	for segment in segments {
		if control_polygon_length(*segment) > speck {
			if last.is_some_and(|last| !continues(last, segment)) {
				run += 1;
			}
			first = first.or(Some(segment));
			last = Some(segment);
		}
		runs.push(run);
	}

	if closed
		&& run > 0
		&& let (Some(first), Some(last)) = (first, last)
		&& continues(last, first)
	{
		runs.iter_mut().filter(|joined| **joined == run).for_each(|joined| *joined = 0);
	}

	runs
}

/// The sides of the polygon with these corners, in order.
fn polygon_sides(corners: &[Point]) -> Vec<Line> {
	(0..corners.len()).map(|index| Line::new(corners[index], corners[(index + 1) % corners.len()])).collect()
}

/// A segment's anchors and handles in order.
fn control_points(segment: &PathSeg) -> SmallVec<[Point; 4]> {
	match *segment {
		PathSeg::Line(line) => smallvec![line.p0, line.p1],
		PathSeg::Quad(quad) => smallvec![quad.p0, quad.p1, quad.p2],
		PathSeg::Cubic(cubic) => smallvec![cubic.p0, cubic.p1, cubic.p2, cubic.p3],
	}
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

/// The direction the segment leaves its start in, toward the first of its points that isn't at its start.
fn start_tangent(segment: &PathSeg) -> Vec2 {
	let points = control_points(segment);
	let mut offsets = points[1..].iter().map(|&point| point - points[0]);
	offsets.find(|offset| offset.hypot2() > 0.).unwrap_or_default()
}

/// The direction the segment reaches its end in, from the last of its points that isn't at its end.
fn end_tangent(segment: &PathSeg) -> Vec2 {
	let points = control_points(segment);
	let end = points[points.len() - 1];
	let mut offsets = points[..points.len() - 1].iter().rev().map(|&point| end - point);
	offsets.find(|offset| offset.hypot2() > 0.).unwrap_or_default()
}

/// The parameter on `curve` where `other` crosses it at an angle, by Newton's method from the parameters on both near the crossing.
fn crossing_near(curve: PathSeg, other: PathSeg, mut t: f64, mut other_t: f64) -> Option<f64> {
	const STEPS: usize = 8;
	const PARALLEL_SINE: f64 = 1e-6;

	let derivative = |segment: PathSeg, t: f64| match segment {
		PathSeg::Line(line) => line.p1 - line.p0,
		PathSeg::Quad(quad) => quad.deriv().eval(t).to_vec2(),
		PathSeg::Cubic(cubic) => cubic.deriv().eval(t).to_vec2(),
	};
	for _ in 0..STEPS {
		let gap = other.eval(other_t) - curve.eval(t);
		let (heading, other_heading) = (derivative(curve, t), derivative(other, other_t));
		let turn = heading.cross(other_heading);
		if turn.abs() <= PARALLEL_SINE * heading.hypot() * other_heading.hypot() {
			return None;
		}

		t += gap.cross(other_heading) / turn;
		other_t += gap.cross(heading) / turn;
	}

	let on_both = (0. ..=1.).contains(&t) && (0. ..=1.).contains(&other_t);
	on_both.then_some(t)
}

/// The parameters at which the curve comes within `reach` of the point, one for each time it passes, which is twice at most.
fn passes_near(curve: PathSeg, point: Point, reach: f64, accuracy: f64) -> SmallVec<[f64; 2]> {
	let nearest = curve.nearest(point, accuracy);
	if nearest.distance_sq > reach * reach {
		return SmallVec::new();
	}

	// It's gone out of reach and come back if it's within reach again past where it would be well out of that
	let speed = curve.to_cubic().deriv().eval(nearest.t).to_vec2().hypot();
	let apart = 4. * reach / speed.max(f64::MIN_POSITIVE);
	let returns_in = |from: f64, to: f64| {
		let again = (from < to).then(|| curve.subsegment(from..to).nearest(point, accuracy))?;
		(again.distance_sq <= reach * reach).then(|| from + again.t * (to - from))
	};
	let again = returns_in(0., nearest.t - apart).or_else(|| returns_in(nearest.t + apart, 1.));
	std::iter::once(nearest.t).chain(again).collect()
}

/// Whether the segment is straight and lies along part of the line, to within `epsilon`.
fn runs_along_line(segment: PathSeg, line: Line, epsilon: f64) -> bool {
	let direction = line.p1 - line.p0;
	let is_on_course = |point: &Point| (*point - line.p0).cross(direction).abs() <= epsilon * direction.hypot();
	let overlaps = || segment.bounding_box().inflate(epsilon, epsilon).overlaps(line.bounding_box());
	direction.hypot2() > 0. && control_points(&segment).iter().all(is_on_course) && overlaps()
}

/// The direction the segment runs in at the parameter.
fn direction_at(segment: &PathSeg, t: f64) -> Vec2 {
	if t < 0.5 {
		start_tangent(&segment.subsegment(t..1.))
	} else {
		end_tangent(&segment.subsegment(0. ..t))
	}
}

/// The part of a given curve that a piece of a result follows, from one of its parameters to another, against its direction if they're descending.
#[derive(Clone, Copy)]
struct Traced {
	/// The curve and its index among the given ones.
	given: PathSeg,
	curve: usize,
	from: f64,
	to: f64,
}

/// The parameters on the given curve that the segment runs from and to, if it follows the curve within `reach`, with how far off its middle is.
fn followed_along(given: PathSeg, segment: PathSeg, reach: f64) -> Option<([f64; 2], f64)> {
	let nearest = [segment.start(), segment.eval(0.5), segment.end()].map(|point| given.nearest(point, 1e-12));
	if nearest.iter().any(|nearest| nearest.distance_sq > reach * reach) {
		return None;
	}
	let middle = nearest[1].t;

	let heading = |curve: PathSeg, t: f64| curve.eval((t + 1e-3).min(1.)) - curve.eval((t - 1e-3).max(0.));
	let runs_along = heading(given, middle).dot(heading(segment, 0.5)) > 0.;
	let halves = [segment.subsegment(0. ..0.5), segment.subsegment(0.5..1.)];

	// Where the curve crosses itself, an end can be as near its other pass, a loop away from where the segment follows it to
	let end = |half: PathSeg, nearest: f64, point: Point, is_later: bool| {
		let length = half.arclen(reach);
		let is_as_long = || (given.subsegment(middle.min(nearest)..middle.max(nearest)).arclen(reach) - length).abs() <= 8. * reach + 0.01 * length;
		if (nearest > middle) == is_later && nearest != middle && is_as_long() {
			return Some(nearest);
		}

		let ahead = if is_later { given.subsegment(middle..1.) } else { given.subsegment(0. ..middle).reverse() };
		let along = ahead.inv_arclen(length.min(ahead.arclen(reach)), reach);
		let expected = if is_later { middle + along * (1. - middle) } else { middle - along * middle };
		let (from, to) = ((expected - 0.02).max(0.), (expected + 0.02).min(1.));
		let found = given.subsegment(from..to).nearest(point, 1e-12);
		(found.distance_sq <= reach * reach).then_some(from + found.t * (to - from))
	};
	let from = end(halves[0], nearest[0].t, segment.start(), !runs_along)?;
	let to = end(halves[1], nearest[2].t, segment.end(), runs_along)?;
	((from - middle) * (middle - to) > 0.).then_some(([from, to], nearest[1].distance_sq.sqrt()))
}

/// A stretch of an input subpath along one output segment, turned to run the way the subpath does.
#[derive(Clone, Debug)]
struct Stretch {
	/// The index of the subpath's segment it lies along.
	segment: usize,
	/// Its parameters on that segment as swept.
	from: f64,
	to: f64,
	swept: PathSeg,
	/// Whether more than two edges meet at its start, as where another path crosses.
	start_meets_others: bool,
	removed: bool,
}

/// What remains of a subpath once its removed stretches are gone, from its stretches in its own order, as open paths running the way it does.
/// Each keeps an anchor wherever another path crosses it. A closed subpath, given with the index of its last segment,
/// has its remains joined up across its start. Points within `epsilon` count as meeting.
fn remaining_pieces(stretches: &[Stretch], closed_with_last_segment: Option<usize>, epsilon: f64) -> Vec<BezPath> {
	let start_point = |stretch: &Stretch| stretch.swept.eval(stretch.from);
	let end_point = |stretch: &Stretch| stretch.swept.eval(stretch.to);
	let meet = |a: Point, b: Point| (a - b).hypot() <= epsilon;

	// One stretch continues another where it begins as the other ends, later along the subpath, even past an input segment of no length between them
	let continues = |previous: &Stretch, next: &Stretch| {
		let later = next.segment > previous.segment || (next.segment == previous.segment && next.from >= previous.to);
		later && meet(end_point(previous), start_point(next))
	};

	// Each piece is a list of stretches of segments, merging those of one segment that meet where nothing else crosses
	let mut pieces: Vec<Vec<Stretch>> = Vec::new();
	let mut previous: Option<&Stretch> = None;
	for stretch in stretches {
		let joins = previous.is_some_and(|previous| !previous.removed && continues(previous, stretch));
		previous = Some(stretch);
		if stretch.removed {
			continue;
		}

		match pieces.last_mut().filter(|_| joins) {
			Some(piece) => match piece.last_mut() {
				Some(last) if last.segment == stretch.segment && !stretch.start_meets_others => last.to = stretch.to,
				_ => piece.push(stretch.clone()),
			},
			None => pieces.push(vec![stretch.clone()]),
		}
	}

	// A closed subpath kept from the end of its last segment around to the start of its first continues across its start
	let (first, last) = (stretches.first(), stretches.last());
	let across_start = closed_with_last_segment.is_some_and(|last_segment| {
		first.zip(last).is_some_and(|(first, last)| {
			let first_from_start = first.segment == 0 && meet(start_point(first), first.swept.start());
			let last_to_end = last.segment == last_segment && meet(end_point(last), last.swept.end());
			!first.removed && !last.removed && first_from_start && last_to_end
		})
	});
	if across_start && pieces.len() > 1 {
		let first_piece = pieces.remove(0);
		if let Some(last_piece) = pieces.last_mut() {
			last_piece.extend(first_piece);
		}
	}

	// Parameters within `epsilon` of a segment's ends are taken as the ends, so pieces meet at its anchors exactly
	let from = |stretch: &Stretch| if meet(start_point(stretch), stretch.swept.start()) { 0. } else { stretch.from };
	let to = |stretch: &Stretch| if meet(end_point(stretch), stretch.swept.end()) { 1. } else { stretch.to };
	pieces
		.into_iter()
		.map(|piece| {
			let mut path = BezPath::new();
			for (index, stretch) in piece.iter().enumerate() {
				let segment = stretch.swept.subsegment(from(stretch)..to(stretch));
				if index == 0 {
					path.move_to(segment.start());
				}
				path.push(segment.as_path_el());
			}
			path
		})
		.collect()
}

/// The path's segments bigger than `epsilon`, with any whose handles lie within `epsilon` of a line straightened into it.
fn visible_segments(path: &BezPath, epsilon: f64) -> Vec<PathSeg> {
	path.segments()
		.map(|segment| straightened(segment, epsilon))
		.filter(|segment| {
			let bounds = segment.bounding_box();
			bounds.width().max(bounds.height()) > epsilon
		})
		.collect()
}

/// Whether two lines continue in a line: they head the same way and their shared point is within `epsilon` of the line between their far ends.
fn continues_in_line(previous: &PathSeg, next: &PathSeg, epsilon: f64) -> bool {
	match (previous, next) {
		(PathSeg::Line(previous), PathSeg::Line(next)) => {
			let (incoming, outgoing, chord) = (previous.p1 - previous.p0, next.p1 - next.p0, next.p1 - previous.p0);
			let chord_length = chord.hypot();
			incoming.dot(outgoing) > 0. && chord_length > 0. && chord.cross(incoming).abs() / chord_length <= epsilon
		}
		_ => false,
	}
}

/// Maps outlines into the space of the arrangement, as for layers at different transforms.
pub fn transformed(path: &BezPath, transform: glam::DAffine2) -> BezPath {
	Affine::new(transform.to_cols_array()) * path.clone()
}

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::kurbo::Circle;

	fn circle(x: f64, y: f64, radius: f64) -> BezPath {
		Circle::new((x, y), radius).to_path(1e-3)
	}

	fn rectangle(left: f64, top: f64, right: f64, bottom: f64) -> BezPath {
		Rect::new(left, top, right, bottom).to_path(0.)
	}

	fn area(path: &BezPath) -> f64 {
		// Subpaths of the same orientation add while holes subtract, so the signed total is the filled area
		path.area().abs()
	}

	fn total_area(pieces: &[BezPath]) -> f64 {
		pieces.iter().map(area).sum()
	}

	fn total_length(pieces: &[BezPath]) -> f64 {
		pieces
			.iter()
			.flat_map(BezPath::segments)
			.map(|segment| vector_types::kurbo::ParamCurveArclen::arclen(&segment, 1e-9))
			.sum()
	}

	fn venn() -> Arrangement {
		Arrangement::new(&[circle(280., 330., 100.), circle(380., 330., 100.), circle(330., 245., 100.)]).unwrap()
	}

	struct Merged {
		remainders: Vec<(usize, Vec<BezPath>)>,
		cut_lines: Vec<(usize, Vec<BezPath>)>,
		pieces: Vec<BezPath>,
		donor: usize,
	}

	/// The faces taken out of the shapes over them, as one styled like the shape in the donor face.
	fn merged(arrangement: &Arrangement, faces: &[usize], donor_face: usize) -> Merged {
		let CutResult { remainders, cut_lines } = arrangement.erase(faces, &[], |_, _| false);
		let pieces = arrangement.union_of(faces.iter().copied());
		let donor = arrangement.donor(donor_face).unwrap();
		Merged { remainders, cut_lines, pieces, donor }
	}

	fn face_at(arrangement: &Arrangement, x: f64, y: f64) -> usize {
		arrangement.face_at(Point::new(x, y)).unwrap_or_else(|| panic!("there should be a face at ({x}, {y})"))
	}

	fn drag(arrangement: &Arrangement, points: &[(f64, f64)]) -> Gesture {
		let points: Vec<Point> = points.iter().map(|&(x, y)| Point::new(x, y)).collect();
		let mut gesture = Gesture::begin(arrangement, points[0]);
		for step in points.windows(2) {
			gesture.extend(arrangement, step[0], step[1]);
		}
		gesture
	}

	fn remainder_of(remainders: &[(usize, Vec<BezPath>)], input: usize) -> Option<&Vec<BezPath>> {
		remainders.iter().find(|(remaining, _)| *remaining == input).map(|(_, pieces)| pieces)
	}

	/// Checks that the faces tile what they cover together, with no overlaps or junk pieces left over.
	fn assert_faces_tile(arrangement: &Arrangement) {
		assert!(!arrangement.faces().is_empty(), "there should be faces");
		let union = arrangement.union_of(0..arrangement.faces().len());
		let total: f64 = arrangement.faces().iter().map(|face| area(&face.path)).sum();
		assert!(
			(total - total_area(&union)).abs() <= 1e-6 * total.max(1.),
			"faces sum to {total} but their union covers {}",
			total_area(&union)
		);
		for (index, face) in arrangement.faces().iter().enumerate() {
			assert!(area(&face.path) > 1e-9, "face {index} has no area");
		}
		for piece in &union {
			for subpath in split_subpaths(piece) {
				assert!(area(&subpath) > 1e-9, "the union has a degenerate subpath");
			}
		}
	}

	#[test]
	fn three_overlapping_circles_make_seven_faces() {
		let arrangement = venn();
		assert_eq!(arrangement.faces().len(), 7);
		assert_faces_tile(&arrangement);

		let center = &arrangement.faces()[face_at(&arrangement, 330., 300.)];
		assert_eq!(center.covering_inputs().collect::<Vec<_>>(), vec![0, 1, 2]);
		let a_only = &arrangement.faces()[face_at(&arrangement, 200., 360.)];
		assert_eq!(a_only.covering_inputs().collect::<Vec<_>>(), vec![0]);
		let a_and_b = &arrangement.faces()[face_at(&arrangement, 330., 400.)];
		assert_eq!(a_and_b.covering_inputs().collect::<Vec<_>>(), vec![0, 1]);

		let union = arrangement.union_of(0..arrangement.faces().len());
		assert_eq!(union.len(), 1, "the circles' union is one piece");
		assert_eq!(split_subpaths(&union[0]).len(), 1, "with no holes or slivers");
	}

	#[test]
	fn clicking_the_center_leaves_each_circle_without_it() {
		let arrangement = venn();
		let center = face_at(&arrangement, 330., 300.);
		let center_area = area(&arrangement.faces()[center].path);
		let circle_area = area(&circle(0., 0., 100.));

		let result = merged(&arrangement, &[center], center);
		assert_eq!(result.remainders.len(), 3, "every circle covers the center");
		for (input, pieces) in &result.remainders {
			assert_eq!(pieces.len(), 1, "circle {input} stays in one piece");
			assert!(
				(total_area(pieces) - (circle_area - center_area)).abs() < 1e-2,
				"circle {input} should keep all but the center, hidden parts included"
			);
		}

		assert_eq!(result.donor, 2, "the topmost covering circle gives the merged shape its style");
		assert!((total_area(&result.pieces) - center_area).abs() < 1e-6);
	}

	#[test]
	fn a_drag_merges_the_faces_it_crosses_with_the_start_face_as_donor() {
		let arrangement = venn();
		let crossed = drag(&arrangement, &[(200., 360.), (330., 400.), (460., 360.)]).faces;
		assert_eq!(crossed.len(), 3, "the drag crosses A only, A and B, then B only");

		let result = merged(&arrangement, &crossed, crossed[0]);
		assert_eq!(result.donor, 0, "the drag starts on A");
		assert_eq!(result.pieces.len(), 1);
		assert!(remainder_of(&result.remainders, 2).is_none(), "C covers none of the crossed faces, so it keeps its shape");

		let result = merged(&arrangement, &crossed, crossed[2]);
		assert_eq!(result.donor, 1, "B is the donor when its face gives it");
	}

	#[test]
	fn erasing_subtracts_the_face_and_makes_nothing() {
		let arrangement = venn();
		let a_and_b = face_at(&arrangement, 330., 400.);
		let face_area = area(&arrangement.faces()[a_and_b].path);

		let result = arrangement.erase(&[a_and_b], &[], |_, _| false);
		assert_eq!(result.remainders.iter().map(|(input, _)| *input).collect::<Vec<_>>(), vec![0, 1]);
		for (_, pieces) in &result.remainders {
			assert!((total_area(pieces) - (area(&circle(0., 0., 100.)) - face_area)).abs() < 1e-2);
		}
	}

	#[test]
	fn an_enclosed_empty_region_is_a_face_taking_the_topmost_input_around_it() {
		let bars = [
			rectangle(200., 380., 600., 420.),
			rectangle(200., 180., 600., 220.),
			rectangle(200., 180., 240., 420.),
			rectangle(560., 180., 600., 420.),
		];
		let arrangement = Arrangement::new(&bars).unwrap();
		assert_faces_tile(&arrangement);

		let hole = face_at(&arrangement, 400., 300.);
		assert!(arrangement.faces()[hole].is_uncovered());
		assert_eq!(arrangement.bordering_inputs(hole), vec![0, 1, 2, 3]);

		let result = merged(&arrangement, &[hole], hole);
		assert!(result.remainders.is_empty(), "no input covers the hole");
		assert_eq!(result.donor, 3);
		assert_eq!(result.pieces.len(), 1);
		assert!((area(&result.pieces[0]) - 320. * 160.).abs() < 1e-6);
		assert_eq!(result.pieces[0].segments().count(), 4, "the hole is a plain rectangle");

		let erased = arrangement.erase(&[hole], &[], |_, _| false);
		assert!(erased.remainders.is_empty() && erased.cut_lines.is_empty(), "erasing a hole no input covers changes nothing");
	}

	#[test]
	fn a_frontmost_shape_not_bordering_the_hole_is_not_its_donor() {
		let bars = [
			rectangle(200., 380., 600., 420.),
			rectangle(200., 180., 600., 220.),
			rectangle(200., 180., 240., 420.),
			rectangle(560., 180., 600., 420.),
			rectangle(700., 100., 750., 150.),
		];
		let arrangement = Arrangement::new(&bars).unwrap();
		let hole = face_at(&arrangement, 400., 300.);
		assert_eq!(arrangement.donor(hole), Some(3));
	}

	#[test]
	fn a_fully_hidden_shape_is_deleted_when_its_only_face_is_taken() {
		let small_below = rectangle(300., 250., 400., 350.);
		let big_above = rectangle(250., 200., 450., 400.);
		let arrangement = Arrangement::new(&[small_below, big_above]).unwrap();

		let inner = face_at(&arrangement, 350., 300.);
		let result = merged(&arrangement, &[inner], inner);
		assert!(remainder_of(&result.remainders, 0).is_some_and(|pieces| pieces.is_empty()), "nothing remains of the hidden square");
		assert!(
			remainder_of(&result.remainders, 1).is_some_and(|pieces| (total_area(pieces) - 30_000.).abs() < 1e-6),
			"the big square becomes a ring"
		);
		assert_eq!(result.donor, 1);

		let ring = face_at(&arrangement, 270., 300.);
		let result = merged(&arrangement, &[ring], ring);
		assert!(remainder_of(&result.remainders, 0).is_none(), "the hidden square doesn't cover the ring");
		let pieces = result.pieces;
		assert_eq!(pieces.len(), 1, "the ring is one piece");
		assert_eq!(split_subpaths(&pieces[0]).len(), 2, "which keeps its hole");
		assert!((area(&pieces[0]) - 30_000.).abs() < 1e-6);
	}

	#[test]
	fn a_remainder_that_falls_apart_becomes_separate_pieces() {
		let bar = rectangle(0., 40., 300., 60.);
		let square = rectangle(100., 0., 200., 100.);
		let arrangement = Arrangement::new(&[bar, square]).unwrap();

		let middle = face_at(&arrangement, 150., 50.);
		let result = arrangement.erase(&[middle], &[], |_, _| false);
		assert_eq!(remainder_of(&result.remainders, 0).map(Vec::len), Some(2), "the bar is cut in two");
		assert_eq!(remainder_of(&result.remainders, 1).map(Vec::len), Some(2), "the square is cut in two");
	}

	#[test]
	fn merging_disjoint_faces_makes_one_piece_each() {
		let arrangement = Arrangement::new(&[circle(0., 0., 50.), circle(200., 0., 50.)]).unwrap();
		let crossed = drag(&arrangement, &[(0., 0.), (200., 0.)]).faces;
		let result = merged(&arrangement, &crossed, crossed[0]);
		assert_eq!(result.pieces.len(), 2);
	}

	#[test]
	fn straight_edges_split_where_outlines_crossed_are_joined_back() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(50., 25., 150., 75.)]).unwrap();
		let first_only = face_at(&arrangement, 10., 10.);

		let result = merged(&arrangement, &[first_only], first_only);
		let remainder = remainder_of(&result.remainders, 0).expect("the first square covers the clicked face");
		assert_eq!(remainder.len(), 1);
		assert_eq!(remainder[0].segments().count(), 4, "the overlap left of the first square is a plain rectangle");
		assert!((area(&remainder[0]) - 50. * 50.).abs() < 1e-6);

		assert_eq!(result.pieces[0].segments().count(), 8, "the C shape has eight corners and no anchors mid-edge");
	}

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

	#[test]
	fn walls_between_subpaths_of_one_shape_divide_faces() {
		let mut two_rooms = rectangle(0., 0., 100., 100.);
		two_rooms.extend(rectangle(100., 0., 200., 100.).iter());
		let arrangement = Arrangement::new(&[two_rooms]).unwrap();
		assert_eq!(arrangement.faces().len(), 2, "the shared wall separates the two rooms");
	}

	#[test]
	fn a_fast_drag_still_catches_a_thin_face() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(49.9, -10., 50.1, 110.)]).unwrap();
		let crossed = drag(&arrangement, &[(10., 50.), (90., 50.)]).faces;
		assert_eq!(crossed.len(), 3, "left part, the thin overlap, then the right part");
		assert_eq!(crossed[1], face_at(&arrangement, 50., 50.), "in the order the drag reaches them");
	}

	#[test]
	fn a_hairline_shape_stays_a_face_while_a_sliver_between_outlines_folds_away() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 0.001)]).unwrap();
		assert_eq!(arrangement.faces().len(), 1, "a shape of its own is a face however thin");

		let arrangement = Arrangement::new(&[rectangle(0., 0., 1000., 1000.), rectangle(999.9, 0., 1999.9, 1000.)]).unwrap();
		assert_eq!(arrangement.faces().len(), 3, "a thin overlap drawn on purpose stays a face");
		let arrangement = Arrangement::new(&[rectangle(0., 0., 2000., 2000.), rectangle(0.1, 0.1, 1999.9, 1999.9)]).unwrap();
		assert_eq!(arrangement.faces().len(), 2, "as does a thin ring");

		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(0.0001, 0., 100.0001, 100.)]).unwrap();
		assert_eq!(arrangement.faces().len(), 1, "the slivers beside nearly identical squares aren't faces of their own");
		let result = arrangement.erase(&[0], &[], |_, _| false);
		assert!(result.remainders.iter().all(|(_, pieces)| pieces.is_empty()), "so erasing the one face leaves nothing of either");
	}

	#[test]
	fn holes_touching_at_a_corner_both_stay_empty() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(20., 20., 40., 40.), rectangle(40., 40., 60., 60.)]).unwrap();
		let surround = face_at(&arrangement, 10., 10.);

		let pieces = arrangement.union_of([surround]);
		assert_eq!(pieces.len(), 1, "the region around both holes is one piece");
		assert!((area(&pieces[0]) - 9200.).abs() < 1e-6);
		assert_eq!(pieces[0].winding(Point::new(30., 30.)), 0, "the first hole stays empty");
		assert_eq!(pieces[0].winding(Point::new(50., 50.)), 0, "the second hole stays empty");
	}

	#[test]
	fn three_identical_shapes_leave_no_sliver_between_them() {
		let square = rectangle(0., 0., 100., 100.);
		let arrangement = Arrangement::new(&[square.clone(), square.clone(), square]).unwrap();
		assert_eq!(arrangement.faces().len(), 1);
		assert_faces_tile(&arrangement);

		let result = arrangement.erase(&[0], &[], |_, _| false);
		assert_eq!(result.remainders.len(), 3);
		assert!(result.remainders.iter().all(|(_, pieces)| pieces.is_empty()), "erasing the only face leaves nothing of any of them");
	}

	#[test]
	fn a_shape_sharing_an_edge_with_two_identical_ones_makes_two_faces() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(100., 0., 200., 100.), rectangle(100., 0., 200., 100.)]).unwrap();
		assert_eq!(arrangement.faces().len(), 2);
		assert_faces_tile(&arrangement);
	}

	#[test]
	fn a_shallow_corner_far_from_the_origin_is_kept() {
		let mut triangle = BezPath::new();
		triangle.move_to((0., 0.));
		triangle.line_to((1e11, 10.));
		triangle.line_to((2e11, 0.));
		triangle.close_path();

		let arrangement = Arrangement::new(&[triangle]).unwrap();
		let pieces = arrangement.union_of([0]);
		assert_eq!(pieces[0].segments().count(), 3, "the apex is a real corner");
	}

	#[test]
	fn a_grid_of_crossing_bars_makes_a_face_per_cell() {
		let count = 40;
		let length = (count - 1) as f64 * 10. + 4.;
		let mut bars: Vec<BezPath> = (0..count).map(|row| rectangle(0., row as f64 * 10., length, row as f64 * 10. + 4.)).collect();
		bars.extend((0..count).map(|column| rectangle(column as f64 * 10., 0., column as f64 * 10. + 4., length)));

		let arrangement = Arrangement::new(&bars).unwrap();
		let crossings = count * count;
		let bar_pieces_between_crossings = 2 * count * (count - 1);
		let enclosed_gaps = (count - 1) * (count - 1);
		assert_eq!(arrangement.faces().len(), crossings + bar_pieces_between_crossings + enclosed_gaps);
		assert_faces_tile(&arrangement);
	}

	#[test]
	fn squares_sharing_an_edge_merge_into_one_rectangle() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(100., 0., 200., 100.)]).unwrap();
		assert_eq!(arrangement.faces().len(), 2);
		assert_faces_tile(&arrangement);

		let crossed = drag(&arrangement, &[(50., 50.), (150., 50.)]).faces;
		let result = merged(&arrangement, &crossed, crossed[0]);
		assert!(result.remainders.iter().all(|(_, pieces)| pieces.is_empty()), "both squares are used up");
		let pieces = result.pieces;
		assert_eq!(pieces.len(), 1);
		assert_eq!(pieces[0].segments().count(), 4, "the shared edge vanishes and its ends rejoin the straight sides");
		assert!((area(&pieces[0]) - 20_000.).abs() < 1e-6);
	}

	#[test]
	fn squares_touching_at_a_corner_stay_separate() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(100., 100., 200., 200.)]).unwrap();
		assert_eq!(arrangement.faces().len(), 2);
		assert_faces_tile(&arrangement);
		assert_eq!(arrangement.union_of([0, 1]).len(), 2, "a merge through the shared corner gives two pieces");
	}

	#[test]
	fn identical_shapes_make_one_face_covered_by_both() {
		let square = rectangle(0., 0., 100., 100.);
		let arrangement = Arrangement::new(&[square.clone(), square]).unwrap();
		assert_eq!(arrangement.faces().len(), 1);
		assert_eq!(arrangement.faces()[0].covering_inputs().collect::<Vec<_>>(), vec![0, 1]);

		let result = merged(&arrangement, &[0], 0);
		assert_eq!(result.donor, 1);
		assert!(result.remainders.iter().all(|(_, pieces)| pieces.is_empty()));
	}

	#[test]
	fn a_bowtie_splits_into_its_two_lobes() {
		let mut bowtie = BezPath::new();
		bowtie.move_to((0., 0.));
		bowtie.line_to((100., 100.));
		bowtie.line_to((100., 0.));
		bowtie.line_to((0., 100.));
		bowtie.close_path();

		let arrangement = Arrangement::new(&[bowtie]).unwrap();
		assert_eq!(arrangement.faces().len(), 2);
		assert_faces_tile(&arrangement);

		let left = face_at(&arrangement, 20., 50.);
		let result = arrangement.erase(&[left], &[], |_, _| false);
		let remainder = remainder_of(&result.remainders, 0).expect("the bowtie covers its lobe");
		assert!((total_area(remainder) - 2500.).abs() < 1e-6, "the other lobe remains");
	}

	#[test]
	fn far_from_the_origin_the_faces_still_tile() {
		let offset = 1e6;
		let arrangement = Arrangement::new(&[
			circle(offset + 280., offset + 330., 100.),
			circle(offset + 380., offset + 330., 100.),
			circle(offset + 330., offset + 245., 100.),
		])
		.unwrap();
		assert_eq!(arrangement.faces().len(), 7);
		assert_faces_tile(&arrangement);
	}

	#[test]
	fn many_overlapping_circles_tile_their_union() {
		// A fixed pseudo-random scatter, so a failure reproduces
		let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
		let mut random = move || {
			seed ^= seed << 13;
			seed ^= seed >> 7;
			seed ^= seed << 17;
			(seed % 10_000) as f64 / 10_000.
		};
		let circles: Vec<BezPath> = (0..30).map(|_| circle(random() * 400., random() * 400., 30. + random() * 70.)).collect();

		let arrangement = Arrangement::new(&circles).unwrap();
		assert!(arrangement.faces().len() > 30);
		assert_faces_tile(&arrangement);

		// Taking any one face leaves each covering input exactly that face's area smaller
		for face in [0, arrangement.faces().len() / 2, arrangement.faces().len() - 1] {
			let face_area = area(&arrangement.faces()[face].path);
			let result = arrangement.erase(&[face], &[], |_, _| false);
			for (input, pieces) in &result.remainders {
				let original = area(&circles[*input]);
				assert!((total_area(pieces) + face_area - original).abs() < 1e-6 * original, "input {input} lost more or less than face {face}");
			}
		}
	}

	/// Merges the face under the point and gives the shapes left after, each input replaced by what remains of it.
	fn click_and_rebuild(shapes: &[BezPath], x: f64, y: f64) -> Vec<BezPath> {
		let arrangement = Arrangement::new(shapes).unwrap();
		let Some(face) = arrangement.face_at(Point::new(x, y)) else { return shapes.to_vec() };
		let result = merged(&arrangement, &[face], face);

		let mut next = Vec::new();
		for (input, shape) in shapes.iter().enumerate() {
			match remainder_of(&result.remainders, input) {
				Some(pieces) => next.extend(pieces.iter().cloned()),
				None => next.push(shape.clone()),
			}
			if result.donor == input {
				next.extend(result.pieces.iter().cloned());
			}
		}
		next
	}

	#[test]
	fn clicking_every_region_in_turn_keeps_the_regions_as_they_were() {
		type Case = (Vec<BezPath>, Vec<(f64, f64)>);
		let cases: [Case; 3] = [
			(
				vec![circle(280., 330., 100.), circle(380., 330., 100.), circle(330., 245., 100.)],
				vec![(330., 300.), (330., 400.), (270., 270.), (390., 270.), (200., 360.), (460., 360.), (330., 170.)],
			),
			(vec![rectangle(0., 0., 200., 100.), circle(100., 100., 60.)], vec![(100., 80.), (20., 20.), (100., 130.)]),
			(
				[(rectangle(20., 70., 180., 130.), 13.), (rectangle(70., 20., 130., 180.), 31.)]
					.map(|(shape, degrees): (BezPath, f64)| Affine::rotate_about(degrees.to_radians(), Point::new(100., 100.)) * shape)
					.to_vec(),
				vec![(100., 100.), (40., 90.), (160., 110.), (120., 40.), (80., 160.)],
			),
		];

		for (case, (mut shapes, clicks)) in cases.into_iter().enumerate() {
			let expected_faces = Arrangement::new(&shapes).unwrap().faces().len();
			for &(x, y) in &clicks {
				shapes = click_and_rebuild(&shapes, x, y);
				let arrangement = Arrangement::new(&shapes).unwrap();
				assert_eq!(
					arrangement.faces().len(),
					expected_faces,
					"case {case}: after clicking ({x}, {y}), the shapes still divide the plane the same way"
				);
			}
			assert_eq!(shapes.len(), expected_faces, "case {case}: each region ends up as one shape");
		}
	}

	#[test]
	fn identical_circles_of_any_size_make_one_face() {
		for radius in [4., 40., 400., 4000.] {
			let arrangement = Arrangement::new(&[circle(radius, radius, radius), circle(radius, radius, radius)]).unwrap();
			assert_eq!(arrangement.faces().len(), 1, "circles of radius {radius}");

			let result = merged(&arrangement, &[0], 0);
			assert!(result.remainders.iter().all(|(_, pieces)| pieces.is_empty()), "nothing remains of circles of radius {radius}");
		}
	}

	#[test]
	fn clicking_every_region_in_turn_works_at_any_scale_and_offset() {
		for (scale, offset) in [(10., 0.), (40., 0.), (1., 100_000.), (1., 12_345.678)] {
			let venn = |x: f64, y: f64| circle(x * scale + offset, y * scale + offset, 100. * scale);
			let mut shapes = vec![venn(280., 330.), venn(380., 330.), venn(330., 245.)];
			for (x, y) in [(330., 300.), (330., 400.), (270., 270.), (390., 270.), (200., 360.), (460., 360.), (330., 170.)] {
				shapes = click_and_rebuild(&shapes, x * scale + offset, y * scale + offset);
				let faces = Arrangement::new(&shapes).unwrap().faces().len();
				assert_eq!(faces, 7, "at scale {scale} and offset {offset}, after clicking ({x}, {y}), the circles still make seven regions");
			}
		}
	}

	#[test]
	fn outlines_that_met_before_a_gesture_still_meet_after_it() {
		let shapes = [
			"M75.24733295257718,39.08115546393557 L157.61377445386387,75.8600363881116 L129.45875432947346,138.9133093472346 L47.09231282818678,102.13442842305858 Z",
			"M44.381221516496396,71.27683675400715 L165.45439273381308,88.6730450079895 L158.25957404511428,138.74714749379802 L37.1864028277976,121.35093923981565 Z",
		]
		.map(|svg| BezPath::from_svg(svg).unwrap());

		let shapes = click_and_rebuild(&shapes, 86.08, 61.60);
		let arrangement = Arrangement::new(&shapes).unwrap();
		let left = face_at(&arrangement, 52.81, 116.25);
		let pieces = arrangement.union_of([left]);
		assert_eq!(pieces.len(), 1);
		assert!(
			(area(&pieces[0]) - 1220.51).abs() < 0.1,
			"only the region clicked, not one on the far side of an edge the earlier gesture left behind"
		);
	}

	#[test]
	fn a_cut_ellipse_beside_its_own_outline_makes_no_faces_but_its_two_parts() {
		for (x_radius, y_radius) in [(100., 70.), (300., 120.), (8., 20.), (900., 900.)] {
			let ellipse = quantized(&(Affine::scale_non_uniform(x_radius, y_radius) * circle(0., 0., 1.)));
			for step in -9..=9 {
				let x = x_radius * step as f64 / 10.;
				let line = BezPath::from_vec(vec![PathEl::MoveTo(Point::new(x, -2. * y_radius)), PathEl::LineTo(Point::new(x, 2. * y_radius))]);
				let cut = Arrangement::with_lines(std::slice::from_ref(&ellipse), &[], &line).unwrap();
				let part = |face: usize| -> BezPath { cut.union_of([face]).into_iter().flatten().collect() };

				let beside = Arrangement::with_lines(&[part(0), part(1), ellipse.clone()], &[], &line).unwrap();
				assert_eq!(beside.faces().len(), 2, "radii {x_radius} and {y_radius} cut at {x}");
			}
		}
	}

	#[test]
	fn joining_the_parts_of_a_cut_circle_gives_back_its_own_curves() {
		let whole = quantized(&circle(0., 0., 100.));
		let line = |x: f64| BezPath::from_vec(vec![PathEl::MoveTo(Point::new(x, -200.)), PathEl::LineTo(Point::new(x, 200.))]);

		for x in [-40., -0.02, 61.] {
			let arrangement = Arrangement::with_lines(std::slice::from_ref(&whole), &[], &line(x)).unwrap();
			assert_eq!(arrangement.faces().len(), 2);
			let joined = arrangement.union_of([0, 1]);
			assert_eq!(joined.len(), 1);
			assert_eq!(joined[0].segments().count(), whole.segments().count(), "cut at {x}: {}", joined[0].to_svg());

			let same = |a: PathSeg, b: PathSeg| control_points(&a).iter().zip(&control_points(&b)).all(|(&a, &b)| (a - b).hypot() <= 1e-9);
			let is_given = |segment: PathSeg| whole.segments().any(|given| same(given, segment) || same(given, segment.reverse()));
			assert!(joined[0].segments().all(is_given), "cut at {x}: {}", joined[0].to_svg());
		}
	}

	#[test]
	fn a_box_takes_the_faces_it_touches() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(50., 50., 150., 150.)]).unwrap();
		let corners = |x0: f64, y0: f64, x1: f64, y1: f64| [Point::new(x0, y0), Point::new(x1, y0), Point::new(x1, y1), Point::new(x0, y1)];

		assert_eq!(
			arrangement.faces_touching(&corners(60., 60., 90., 90.)),
			[face_at(&arrangement, 75., 75.)],
			"a box inside one face takes only it"
		);
		assert_eq!(arrangement.faces_touching(&corners(-10., -10., 160., 160.)).len(), 3, "a box around everything takes it all");
		assert_eq!(arrangement.faces_touching(&corners(20., 20., 70., 30.)).len(), 1, "a box crossing no outline takes the face around it");
		assert_eq!(arrangement.faces_touching(&corners(40., 60., 70., 70.)).len(), 2, "a box across an outline takes both sides");
		assert!(arrangement.faces_touching(&corners(200., 200., 210., 210.)).is_empty());
	}

	fn line(points: &[(f64, f64)]) -> BezPath {
		let mut path = BezPath::new();
		path.move_to(points[0]);
		for &point in &points[1..] {
			path.line_to(point);
		}
		path
	}

	#[test]
	fn a_line_across_a_shape_divides_it_and_loses_the_stretch_along_a_taken_half() {
		let square = rectangle(300., 200., 500., 400.);
		let arrangement = Arrangement::with_lines(&[BezPath::new(), square], &[line(&[(200., 300.), (600., 320.)]), BezPath::new()], &BezPath::new()).unwrap();
		assert_eq!(arrangement.faces().len(), 2, "the line splits the square in two");
		assert!(arrangement.faces().iter().all(|face| face.covering_inputs().eq([1])), "and covers nothing itself");

		let above = face_at(&arrangement, 400., 360.);
		let result = merged(&arrangement, &[above], above);
		assert!(
			(total_area(remainder_of(&result.remainders, 1).unwrap()) - 22_000.).abs() < 1.,
			"the square keeps the part below the line"
		);
		assert!((total_area(&result.pieces) - 18_000.).abs() < 1.);
		let (_, pieces) = result.cut_lines.iter().find(|(input, _)| *input == 0).expect("the line is cut");
		assert_eq!(pieces.len(), 2, "the stretch inside the square goes, leaving the line's two ends");
	}

	#[test]
	fn a_line_dangling_into_a_shape_divides_nothing_and_stays_whole() {
		let square = rectangle(300., 200., 500., 400.);
		let arrangement = Arrangement::with_lines(&[BezPath::new(), square], &[line(&[(200., 300.), (400., 310.)]), BezPath::new()], &BezPath::new()).unwrap();
		assert_eq!(arrangement.faces().len(), 1);

		let result = merged(&arrangement, &[0], 0);
		assert!(result.cut_lines.is_empty(), "the line doesn't border the square's one face");
		assert!((total_area(&result.pieces) - 40_000.).abs() < 1.);
	}

	#[test]
	fn a_drag_across_both_sides_of_a_line_takes_the_line_between_them() {
		let square = rectangle(300., 200., 500., 400.);
		let arrangement = Arrangement::with_lines(&[BezPath::new(), square], &[line(&[(200., 300.), (600., 320.)]), BezPath::new()], &BezPath::new()).unwrap();
		let gesture = drag(&arrangement, &[(400., 360.), (400., 250.)]);

		let result = merged(&arrangement, &gesture.faces, gesture.faces[0]);
		let pieces = result.pieces;
		assert_eq!(pieces.len(), 1);
		assert!((area(&pieces[0]) - 40_000.).abs() < 1., "the merged square is whole again");
		assert_eq!(result.cut_lines.first().map(|(_, pieces)| pieces.len()), Some(2));
	}

	#[test]
	fn a_cut_line_broken_in_two_stays_broken_and_runs_its_own_way() {
		let square = rectangle(0., 0., 100., 100.);
		let mut broken = line(&[(250., 50.), (150., 50.)]);
		broken.extend(line(&[(150., 50.), (-50., 50.)]));
		let arrangement = Arrangement::with_lines(&[square, BezPath::new()], &[BezPath::new(), broken], &BezPath::new()).unwrap();

		let top = face_at(&arrangement, 50., 25.);
		let result = merged(&arrangement, &[top], top);
		let pieces = &result.cut_lines.first().expect("the line is cut").1;
		assert_eq!(pieces.len(), 3, "the untouched first part stays apart from the second where the line was broken");
		assert!(
			pieces.iter().all(|piece| piece.segments().all(|segment| segment.end().x < segment.start().x)),
			"each runs right to left like the line"
		);
	}

	#[test]
	fn a_level_line_across_a_shape_keeps_both_ends() {
		let square = rectangle(0., 0., 100., 100.);
		let arrangement = Arrangement::with_lines(&[square, BezPath::new()], &[BezPath::new(), line(&[(-50., 50.), (150., 50.)])], &BezPath::new()).unwrap();
		assert_eq!(arrangement.faces().len(), 2);

		let top = face_at(&arrangement, 50., 25.);
		let result = merged(&arrangement, &[top], top);
		let pieces = &result.cut_lines.first().expect("the line is cut").1;
		assert_eq!(pieces.len(), 2, "both ends beyond the square remain");
		assert!((total_length(pieces) - 100.).abs() < 1e-6);
	}

	#[test]
	fn coincident_cut_lines_each_keep_their_own_ends() {
		let square = rectangle(0., 0., 100., 100.);
		let rightward = line(&[(-50., 50.), (150., 50.)]);
		let leftward = line(&[(150., 50.), (-50., 50.)]);
		let empty = BezPath::new;
		let arrangement = Arrangement::with_lines(&[square, empty(), empty()], &[empty(), rightward, leftward], &BezPath::new()).unwrap();

		let top = face_at(&arrangement, 50., 25.);
		let result = arrangement.erase(&[top], &[], |_, _| false);
		for (input, rightward) in [(1, true), (2, false)] {
			let (_, pieces) = result.cut_lines.iter().find(|(cut, _)| *cut == input).expect("both lines are cut");
			assert_eq!(pieces.len(), 2, "each line keeps both its ends beyond the square");
			assert!((total_length(pieces) - 100.).abs() < 1e-6);
			assert!(pieces.iter().all(|piece| piece.segments().all(|segment| (segment.end().x > segment.start().x) == rightward)));
		}
	}

	#[test]
	fn a_self_crossing_cut_line_keeps_its_own_course() {
		let rectangle = rectangle(0., -10., 100., 110.);
		let crossing = line(&[(-20., -20.), (120., 120.), (-20., 120.), (120., -20.)]);
		let arrangement = Arrangement::with_lines(&[rectangle, BezPath::new()], &[BezPath::new(), crossing], &BezPath::new()).unwrap();

		let left = face_at(&arrangement, 10., 50.);
		let result = arrangement.erase(&[left], &[], |_, _| false);
		let pieces = &result.cut_lines.first().expect("the line is cut").1;

		// The diagonals' halves bordering the left face go, so each half running out of the crossing on the right stays its own piece
		let start_points: Vec<Point> = pieces.iter().filter_map(|piece| piece.segments().next()).map(|segment| segment.start()).collect();
		assert!(start_points.iter().any(|point| (*point - Point::new(-20., -20.)).hypot() < 1e-6), "the line still starts where it did");
		let crossing = Point::new(50., 50.);
		assert!(
			pieces.iter().flat_map(BezPath::segments).all(|segment| (segment.end() - crossing).hypot() > 1e-6),
			"nothing runs back into the crossing"
		);
	}

	#[test]
	fn a_cut_line_keeps_an_anchor_where_each_shape_crosses_it() {
		let (first, second) = (rectangle(250., 200., 350., 400.), rectangle(450., 200., 550., 400.));
		let line = line(&[(200., 300.), (600., 320.)]);
		let arrangement = Arrangement::with_lines(&[first, second, BezPath::new()], &[BezPath::new(), BezPath::new(), line], &BezPath::new()).unwrap();

		// Clicking the first square above the line leaves the line's far part with anchors where it crosses the second square
		let above = face_at(&arrangement, 300., 250.);
		let result = merged(&arrangement, &[above], above);
		let pieces = &result.cut_lines.iter().find(|(input, _)| *input == 2).expect("the line is cut").1;
		let far = pieces.iter().find(|piece| piece.segments().any(|segment| segment.end().x > 590.)).expect("the far part remains");
		assert_eq!(far.segments().count(), 3, "anchors at 350, 450, 550, and 600");
	}

	#[test]
	fn a_cut_line_along_a_shape_edge_keeps_its_own_direction() {
		let square = rectangle(0., 0., 10., 10.);
		let cutter = line(&[(0., 10.), (10., 0.), (0., 0.)]);
		let arrangement = Arrangement::with_lines(&[square, BezPath::new()], &[BezPath::new(), cutter], &BezPath::new()).unwrap();

		let corner = face_at(&arrangement, 8., 8.);
		let result = arrangement.erase(&[corner], &[], |_, _| false);
		let pieces = &result.cut_lines.first().expect("the line is cut").1;
		let along_edge = pieces
			.iter()
			.flat_map(BezPath::segments)
			.find(|segment| segment.start().y == 0. && segment.end().y == 0.)
			.expect("the edge part remains");
		assert!(along_edge.start().x > along_edge.end().x, "it still runs from (10, 0) to (0, 0)");
	}

	#[test]
	fn interior_points_lie_inside_their_faces() {
		// A frame with an island in its hole gives a face with a hole, a face inside that hole, and the empty ring between them
		let mut frame = rectangle(0., 0., 100., 100.);
		frame.extend(rectangle(20., 20., 80., 80.).reverse_subpaths());
		let framed = Arrangement::new(&[frame, rectangle(40., 40., 60., 60.)]).unwrap();

		for arrangement in [venn(), framed] {
			for (index, face) in arrangement.faces().iter().enumerate() {
				let point = face.interior_point();
				assert_eq!(arrangement.face_at(point), Some(index), "the interior point {point:?} of face {index} should be inside it");
			}
		}
	}

	#[test]
	fn a_face_encloses_what_lies_in_its_holes_at_any_depth() {
		let mut frame = rectangle(0., 0., 100., 100.);
		frame.extend(rectangle(20., 20., 80., 80.).reverse_subpaths());
		let arrangement = Arrangement::new(&[frame, rectangle(40., 40., 60., 60.), rectangle(200., 0., 300., 100.)]).unwrap();

		let frame_face = face_at(&arrangement, 10., 10.);
		let ring = face_at(&arrangement, 30., 30.);
		let island = face_at(&arrangement, 50., 50.);
		let apart = face_at(&arrangement, 250., 50.);

		let mut enclosed = arrangement.faces_enclosed_by(frame_face);
		enclosed.sort_unstable();
		let mut expected = vec![ring, island];
		expected.sort_unstable();
		assert_eq!(enclosed, expected);

		assert_eq!(arrangement.faces_enclosed_by(ring), vec![island]);
		assert!(arrangement.faces_enclosed_by(island).is_empty());
		assert!(arrangement.faces_enclosed_by(apart).is_empty());
	}

	#[test]
	fn smooth_edges_end_at_corners_and_crossings_but_run_on_through_smooth_joins() {
		// Each side of a square is an edge, and a circle is one that loops around
		let square = Arrangement::new(&[rectangle(0., 0., 100., 100.)]).unwrap();
		assert_eq!(square.smooth_edges().len(), 4);
		assert!(square.smooth_edges().iter().all(|edge| edge.ends().is_some()));

		let round = Arrangement::new(&[circle(0., 0., 50.)]).unwrap();
		assert_eq!(round.smooth_edges().len(), 1);
		assert!(round.smooth_edges()[0].ends().is_none());

		// Where two squares cross, the two sides of each that cross are divided there
		let crossing = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(50., 50., 150., 150.)]).unwrap();
		assert_eq!(crossing.smooth_edges().len(), 12);

		// A line running smoothly on into a curve still ends where they join
		let mut line_then_curve = BezPath::new();
		line_then_curve.move_to((0., 0.));
		line_then_curve.line_to((100., 0.));
		line_then_curve.curve_to((150., 0.), (200., 50.), (200., 100.));
		let joined = Arrangement::with_lines(&[BezPath::new()], &[line_then_curve], &BezPath::new()).unwrap();
		assert_eq!(joined.smooth_edges().len(), 2);
	}

	#[test]
	fn a_smooth_edge_runs_on_past_a_stub_between_curves_that_nearly_coincide() {
		// A fill cut along a line, and the stroke cut from the same shape, which share a smooth anchor at the bottom but for rounding
		let fill = "M40.604936109220716,-7.48548910645016C42.291917569594716,-7.148854831933946 44.00249078591287,-6.794825711423286 45.7366524763907,-6.422977821621899\
			C53.839821998454624,-4.685454438406012 62.458019143338674,-2.55887840484975 71.59090909518807,-1.6218990595007199e-9\
			C99.82147193518807,7.909717288378104 39.53856731518806,53.084415578378085 5.188041996007087e-9,53.084415578378085\
			C-0.9072254725838889,53.084415578378085 -1.8105095411495427,53.07190269067327 -2.709555430895932,53.047096968922276\
			C2.0477162138848257,45.75847415755577 8.226570983354009,39.58639887574394 12.914649775188025,32.28801919837811L30.175161045188077,4.3303148983780915Z";
		let stroke = "M40.60493813468855,-7.4854887046430605C42.29191756019503,-7.148854837661759 44.00249078026138,-6.794825712923611 45.736652475188066,-6.422977821621899\
			C53.83982199801261,-4.685454438515066 62.45801914310448,-2.5588784049153617 71.59090909518807,-1.6218990595007199e-9\
			C99.82147193518807,7.909717298378098 39.53856731518806,53.08441558837809 5.188041996007087e-9,53.084415578378085\
			C-0.9071933120993663,53.08441557860753 -1.8104454996060326,53.07190357771002 -2.709459819308165,53.047099607026055L-2.709555454811948,53.047096968378085";
		let cut = "M-2.709555430895932,53.047096968922276C2.0477162138848257,45.75847415755577 8.226570983354009,39.58639887574394 12.914649775188025,32.28801919837811\
			L30.175161045188077,4.3303148983780915L40.604936109220716,-7.48548910645016L60,-30L120,-30L120,80L-20,80Z";
		let [fill, stroke, cut] = [fill, stroke, cut].map(|data| BezPath::from_svg(data).unwrap());

		let arrangement = Arrangement::with_lines(&[fill, BezPath::new()], &[BezPath::new(), stroke], &cut).unwrap();
		let stroked: Vec<f64> = (0..arrangement.smooth_edges().len())
			.filter(|&edge| arrangement.inputs_along(edge).contains(&1))
			.map(|edge| arrangement.smooth_edges()[edge].path.perimeter(1e-3).round())
			.collect();
		assert_eq!(stroked, vec![141.]);
	}

	#[test]
	fn smooth_edges_divided_at_anchors_make_up_each_segment_across_what_crosses_or_touches_it() {
		// A circle's edge all the way around becomes one per segment, and back again
		let round = Arrangement::new(&[circle(0., 0., 50.)]).unwrap().divided_at_anchors_of(vec![0]);
		assert_eq!(round.smooth_edges().len(), circle(0., 0., 50.).segments().count());
		assert!(round.edges_of_segments_along(0, 0).eq([&[0][..]]));
		assert_eq!(round.divided_at_anchors_of(Vec::new()).smooth_edges().len(), 1);

		// The square's top is crossed by a rectangle and touched by the corner of a triangle, neither of which ends the segment
		let mut triangle = line(&[(20., 0.), (10., -30.), (30., -30.)]);
		triangle.close_path();
		let crossed = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(50., -20., 70., 20.), triangle]).unwrap();
		let crossed = crossed.divided_at_anchors_of(vec![0]);
		let (part, _) = crossed.smooth_edges_near(Point::new(90., 0.), 1.)[0];
		let top = crossed.edges_of_segments_along(part, 0).next().unwrap();
		assert_eq!(top.len(), 4);
		let paths: Vec<BezPath> = top.iter().map(|&edge| crossed.smooth_edges()[edge].path.clone()).collect();
		assert!((total_length(&paths) - 100.).abs() < 1e-6);
		assert!(crossed.edges_of_segments_along(part, 1).next().is_none(), "the rectangle doesn't run along the top");

		// Each segment that's drawn has its own edges, though two inputs share a stretch, as does the line that closes an open region
		let mut open = BezPath::new();
		open.move_to((0., 0.));
		open.line_to((100., 0.));
		open.line_to((100., 100.));
		let mut line = BezPath::new();
		line.move_to((40., 0.));
		line.line_to((140., 0.));
		let shared = Arrangement::with_lines(&[open, BezPath::new()], &[BezPath::new(), line], &BezPath::new())
			.unwrap()
			.divided_at_anchors_of(vec![0, 1]);
		let lengths = |input: usize| -> Vec<Vec<f64>> {
			let length = |&edge: &usize| shared.smooth_edges()[edge].path.perimeter(1e-6).round();
			let segments = (0..shared.smooth_edges().len()).flat_map(|edge| shared.edges_of_segments_along(edge, input));
			let segments: std::collections::BTreeSet<&[usize]> = segments.collect();
			let mut lengths: Vec<Vec<f64>> = segments.into_iter().map(|edges| edges.iter().map(length).collect()).collect();
			lengths.iter_mut().for_each(|edges| edges.sort_by(f64::total_cmp));
			lengths.sort_by(|a, b| a.partial_cmp(b).unwrap());
			lengths
		};
		assert_eq!(lengths(0), [vec![40., 60.], vec![100.], vec![141.]]);
		assert_eq!(lengths(1), [vec![40., 60.]]);
	}

	#[test]
	fn a_smooth_edge_is_found_near_a_point_with_what_it_meets_and_lies_between() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(300., 0., 400., 100.)]).unwrap();

		let near = arrangement.smooth_edges_near(Point::new(50., 3.), 5.);
		assert_eq!(near.len(), 1, "only the first square's top side is within reach");
		let (top, distance) = near[0];
		assert!((distance - 3.).abs() < 1e-6);
		assert!(arrangement.smooth_edges_near(Point::new(50., 50.), 5.).is_empty());

		assert_eq!(arrangement.inputs_along(top).as_slice(), [0]);
		assert_eq!(arrangement.smooth_edges_meeting(top).len(), 2, "the sides at either end of the top");

		let inside = face_at(&arrangement, 50., 50.);
		let beside = arrangement.faces_beside(top);
		assert!(beside.contains(&Some(inside)) && beside.contains(&None), "the square is on one side and nothing on the other");
	}

	#[test]
	fn what_is_near_a_long_smooth_edge_is_what_checking_all_of_it_finds() {
		// Two wavy loops of many curves crossing each other, and rings within rings
		let wavy = |center: f64, count: usize| {
			let place = |index: f64| {
				let turn = index / count as f64 * std::f64::consts::TAU;
				Point::new(center, 0.) + Vec2::from_angle(turn) * (100. + 9. * (turn * 7.).sin())
			};
			let handle = |index: usize| (place(index as f64 + 0.01) - place(index as f64 - 0.01)) / 0.06;
			let mut path = BezPath::new();
			path.move_to(place(0.));
			for index in 0..count {
				let next = (index + 1) % count;
				path.curve_to(place(index as f64) + handle(index), place(next as f64) - handle(next), place(next as f64));
			}
			path.close_path();
			path
		};
		let rings = (1..40).map(|ring| Circle::new((0., 0.), ring as f64 * 2.).to_path(1e-3));
		let outlines: Vec<BezPath> = [wavy(0., 240), wavy(70., 300)].into_iter().chain(rings).collect();
		let arrangement = Arrangement::new(&outlines).unwrap();
		let edges = arrangement.smooth_edges();
		assert!(edges.iter().any(|edge| edge.path.elements().len() > 100));

		let distance = |edge: &Edge, point: Point| edge.path.segments().map(|segment| segment.nearest(point, 1e-9).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
		for index in 0..80 {
			let point = Point::new((index * 37 % 101) as f64 * 3. - 110., (index * 53 % 97) as f64 * 2. - 95.);
			let reach = 1. + (index % 4) as f64 * 5.;
			let mut near: Vec<(usize, f64)> = edges.iter().map(|edge| distance(edge, point)).enumerate().filter(|&(_, distance)| distance <= reach).collect();
			near.sort_by(|a, b| a.1.total_cmp(&b.1));
			assert_eq!(arrangement.smooth_edges_near(point, reach), near, "at {point}");
		}

		let anchors: Vec<Point> = outlines
			.iter()
			.flat_map(|outline| quantized(outline).segments().flat_map(|segment| [segment.start(), segment.end()]).collect::<Vec<_>>())
			.collect();
		for (index, edge) in edges.iter().enumerate() {
			let along: Vec<Point> = anchors.iter().copied().filter(|&anchor| distance(edge, anchor) <= 0.01).collect();
			assert_eq!(arrangement.anchors_along(index, 0.01), along, "along edge {index}");
		}

		// Steps of many lengths, some along or ending on the loops
		let is_crossed = |edge: &Edge, step: Line| {
			let meets = |segment: PathSeg| !segment.intersect_line(step).is_empty() || runs_along_line(segment, step, arrangement.epsilon);
			edge.drawn && edge.path.segments().any(meets)
		};
		let mut most_crossed = 0;
		for index in 0..300 {
			let start = if index % 3 == 0 {
				anchors[index * 7 % anchors.len()]
			} else {
				Point::new((index * 37 % 101) as f64 * 3. - 110., (index * 53 % 97) as f64 * 2. - 95.)
			};
			let end = if index % 4 == 0 {
				anchors[(index * 7 + 1) % anchors.len()]
			} else {
				start + Vec2::from_angle(index as f64) * (index % 11) as f64 * 5.
			};
			let step = Line::new(start, end);
			let crossed: Vec<usize> = (0..edges.len()).filter(|&edge| is_crossed(&edges[edge], step)).collect();
			assert_eq!(arrangement.edges_crossed(&[step]), crossed, "{step:?}");
			most_crossed = most_crossed.max(crossed.len());
		}
		assert!(most_crossed > 5);
	}

	#[test]
	fn a_step_or_a_polygon_finds_every_edge_it_crosses_or_holds() {
		let arrangement = venn();
		let edges = arrangement.smooth_edges();
		let crossed_by = |edge: &Edge, step: Line| edge.path.segments().any(|segment| !segment.intersect_line(step).is_empty());

		// Steps and boxes all over the circles, some of them touching none
		for index in 0..80 {
			let corner = Point::new(140. + (index * 37 % 300) as f64, 110. + (index * 53 % 330) as f64);
			let opposite = corner + Vec2::new((index % 9) as f64 * 14. - 50., (index % 7) as f64 * 19. - 40.);
			let step = Line::new(corner, opposite);
			let expected: Vec<usize> = (0..edges.len()).filter(|&edge| crossed_by(&edges[edge], step)).collect();
			assert_eq!(arrangement.edges_crossed(&[step]), expected, "{step:?}");

			let corners = [corner, Point::new(opposite.x, corner.y), opposite, Point::new(corner.x, opposite.y)];
			let area = Rect::from_points(corner, opposite);
			let is_touched = |edge: &Edge| polygon_sides(&corners).into_iter().any(|side| crossed_by(edge, side)) || edge.path.segments().next().is_some_and(|segment| area.contains(segment.start()));
			let expected: Vec<usize> = (0..edges.len()).filter(|&edge| is_touched(&edges[edge])).collect();
			assert_eq!(arrangement.edges_touching(&corners), expected, "{area:?}");
		}

		// Around everything, crossing nothing, either way around
		let mut around = [Point::new(-1000., -1000.), Point::new(1000., -1000.), Point::new(1000., 1000.), Point::new(-1000., 1000.)];
		for _ in 0..2 {
			assert!(arrangement.edges_crossed(&polygon_sides(&around)).is_empty());
			assert_eq!(arrangement.edges_touching(&around), (0..edges.len()).collect::<Vec<_>>());
			around.reverse();
		}
	}

	#[test]
	fn paths_lose_their_stretches_along_smooth_edges() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), circle(300., 50., 50.)]).unwrap();
		let (top, _) = arrangement.smooth_edges_near(Point::new(50., 0.), 1.)[0];
		let (around, _) = arrangement.smooth_edges_near(Point::new(250., 50.), 1.)[0];

		// A square without its top is its other three sides as one open path
		let remaining = arrangement.without_smooth_edges(&[top], 0).unwrap();
		assert_eq!(split_subpaths(&remaining).len(), 1);
		assert_ne!(remaining.elements().last(), Some(&PathEl::ClosePath));
		assert!((total_length(std::slice::from_ref(&remaining)) - 300.).abs() < 1e-6);
		assert!(arrangement.without_smooth_edges(&[top], 1).is_none(), "the circle doesn't run along the top");

		// A circle without the edge all the way around it has nothing left
		let remaining = arrangement.without_smooth_edges(&[top, around], 1).unwrap();
		assert!(remaining.segments().next().is_none());
	}

	#[test]
	fn a_line_a_hair_off_a_side_runs_along_that_side_as_one_edge() {
		// The line comes down to one end of the square's top, follows it four thousandths above at most, and leaves from its other end
		let along_top = line(&[(0., -40.), (0., 0.), (50., -0.004), (50.0001, -0.004), (100., 0.), (100., -40.)]);
		let square = rectangle(0., 0., 100., 100.);
		let arrangement = Arrangement::with_lines(&[square, BezPath::new()], &[BezPath::new(), along_top], &BezPath::new()).unwrap();

		let near = arrangement.smooth_edges_near(Point::new(50., 0.), 1.);
		assert_eq!(near.len(), 1);
		let (top, _) = near[0];
		assert_eq!(arrangement.inputs_along(top).as_slice(), [0, 1]);
		assert!(arrangement.has_open_line(top));
		assert!(arrangement.faces_beside(top).contains(&Some(face_at(&arrangement, 50., 50.))));
		assert!((total_length(&[arrangement.smooth_edges()[top].path.clone()]) - 100.).abs() < 0.01);

		// Taken off, or cut along with the square, the line keeps only its two ends
		let two_ends = |remaining: &[BezPath]| remaining.iter().flat_map(split_subpaths).count() == 2 && (total_length(remaining) - 80.).abs() < 0.01;
		assert!(two_ends(&[arrangement.without_smooth_edges(&[top], 1).unwrap()]));
		let erased = arrangement.erase(&[0], &[], |_, _| false);
		assert!(matches!(erased.cut_lines.as_slice(), [(1, remaining)] if two_ends(remaining)));
	}

	#[test]
	fn taking_a_side_off_squares_a_hair_apart_all_around_leaves_the_other_sides_of_both() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), rectangle(0.005, 0.005, 99.995, 99.995)]).unwrap();
		assert_eq!(arrangement.faces().len(), 1);

		for side in [Point::new(50., 0.), Point::new(100., 50.), Point::new(50., 100.), Point::new(0., 50.)] {
			let near = arrangement.smooth_edges_near(side, 1.);
			assert_eq!(near.len(), 1, "{side:?}");
			let edge = near[0].0;
			assert_eq!(arrangement.inputs_along(edge).as_slice(), [0, 1]);

			for input in 0..2 {
				let remaining = arrangement.without_smooth_edges(&[edge], input).unwrap();
				assert!((total_length(&[remaining]) - 300.).abs() < 0.1);
				assert!((total_length(&[arrangement.stretches_along(&[edge], input)]) - 100.).abs() < 0.1);
			}
		}
	}

	#[test]
	fn a_line_a_hair_off_two_edges_goes_with_them_even_where_its_segments_lie_across_both() {
		// Something ends at the middle of the top, and a short segment of the line above lies over that place
		let along_top = line(&[(0., 0.), (49.94, 0.005), (50.06, 0.005), (100., 0.)]);
		let dividing = line(&[(50., -1.), (50., 0.)]);
		let arrangement = Arrangement::with_lines(&[rectangle(0., 0., 100., 100.), BezPath::new()], &[BezPath::new(), along_top], &dividing).unwrap();

		let erased = arrangement.erase(&[face_at(&arrangement, 50., 50.)], &[], |_, _| false);
		assert!(matches!(erased.cut_lines.as_slice(), [(1, remaining)] if remaining.is_empty()), "{:?}", erased.cut_lines);

		// Nor does it matter if it bulges away for a short way, with an anchor there
		let along_top = line(&[(0., 0.), (48., -0.002), (50., -0.1), (52., -0.002), (100., 0.)]);
		let arrangement = Arrangement::with_lines(&[rectangle(0., 0., 100., 100.), BezPath::new()], &[BezPath::new(), along_top], &BezPath::new()).unwrap();
		let erased = arrangement.erase(&[face_at(&arrangement, 50., 50.)], &[], |_, _| false);
		assert!(matches!(erased.cut_lines.as_slice(), [(1, remaining)] if remaining.is_empty()), "{:?}", erased.cut_lines);

		// One that reaches over the place by little stays with the edge that most of it is beside
		let along_top = line(&[(0., 0.), (49.925, 0.005), (100., 0.)]);
		let arrangement = Arrangement::with_lines(&[rectangle(0., 0., 100., 100.), BezPath::new()], &[BezPath::new(), along_top], &dividing).unwrap();
		let (left, _) = arrangement.smooth_edges_near(Point::new(25., 0.), 1.)[0];
		let erased = arrangement.erase(&[], &[left], |_, _| false);
		let [(1, remaining)] = erased.cut_lines.as_slice() else {
			panic!("only the line should be cut, not {:?}", erased.cut_lines)
		};
		assert!((total_length(remaining) - 50.).abs() < 0.2);
	}

	#[test]
	fn taking_an_end_off_narrow_rectangles_a_hair_apart_leaves_their_sides() {
		// Ones whose ends are shorter than the gap is looked across, and ones farther apart at that end than elsewhere
		let pairs = [
			(rectangle(0., 0., 0.08, 100.), rectangle(0.005, 0.005, 0.075, 99.995)),
			(rectangle(0., 0., 10., 100.), rectangle(0.005, 0.06, 9.995, 99.995)),
			(closed(line(&[(0., 0.), (4., 0.), (10., 0.), (10., 100.), (0., 100.)])), rectangle(0.005, 0.06, 9.995, 99.995)),
		];
		for (outer, inner) in pairs {
			let width = outer.bounding_box().width();
			let arrangement = Arrangement::new(&[outer, inner]).unwrap();
			let near = arrangement.smooth_edges_near(Point::new(width / 2., 0.), 0.1);
			let &(end, _) = near.iter().find(|(edge, _)| arrangement.smooth_edges()[*edge].bounding_box.height() < 1.).unwrap();

			for input in arrangement.inputs_along(end) {
				let taken = total_length(&[arrangement.stretches_along(&[end], input)]);
				assert!((taken - width).abs() < 0.2, "{taken} of a {width} wide end");
			}
		}
	}

	#[test]
	fn separate_specks_of_lines_at_one_place_divide_nothing() {
		let lines: BezPath = [line(&[(-1., 0.), (1., 0.)]), line(&[(0., 0.), (0., 0.0008)]), line(&[(0., 0.), (0.0006, 0.00045)])]
			.into_iter()
			.flatten()
			.collect();
		let arrangement = Arrangement::with_lines(&[BezPath::new()], &[lines], &BezPath::new()).unwrap();
		assert_eq!(arrangement.smooth_edges().len(), 1);
	}

	#[test]
	fn a_line_divided_more_finely_than_a_speck_stays_an_edge() {
		let points: Vec<(f64, f64)> = (0..=2000).map(|step| (step as f64 / 2000., 0.)).collect();
		let arrangement = Arrangement::with_lines(&[BezPath::new()], &[line(&points)], &BezPath::new()).unwrap();

		assert_eq!(arrangement.smooth_edges().len(), 1);
		assert!((total_length(&[arrangement.smooth_edges()[0].path.clone()]) - 1.).abs() < 0.01);
	}

	#[test]
	fn a_shape_far_from_the_origin_is_no_sliver() {
		let far = 100_000_000.;
		let arrangement = Arrangement::new(&[rectangle(far, far, far + 1., far + 1.)]).unwrap();
		assert_eq!(arrangement.faces().len(), 1);
		assert!(!arrangement.is_sliver(0));
	}

	#[test]
	fn a_junction_along_a_curve_lies_exactly_on_the_path_crossing_it() {
		// A wave crossed by lines at many angles, at an ordinary size and at a large one
		let cases = [1., 25.].into_iter().flat_map(|scale| (0..60).map(move |step| (Affine::scale(scale), step)));
		for (scale, step) in cases {
			let mut wave = BezPath::new();
			wave.move_to((0., 50.));
			wave.curve_to((30., -80.), (70., 180.), (100., 50.));
			let wave = scale * wave;

			let direction = Vec2::from_angle(step as f64 * 0.05 + 0.01) * 200.;
			let middle = Point::new(47. + step as f64 * 0.1, 52.);
			let crossing = scale * PathSeg::Line(Line::new(middle - direction, middle + direction));
			let lines = [wave.clone(), crossing.to_path(0.)];
			let arrangement = Arrangement::with_lines(&[BezPath::new(), BezPath::new()], &lines, &BezPath::new()).unwrap();

			for (curve, other) in wave.segments().map(|wave| (wave, crossing)).chain(wave.segments().map(|wave| (crossing, wave))) {
				let junctions = arrangement.junctions_along(curve, &[0, 1]);
				assert!(!junctions.is_empty());
				for t in junctions {
					let distance = other.nearest(curve.eval(t), 1e-12).distance_sq.sqrt();
					assert!(distance < 1e-7, "{distance} off at angle {step}");
				}
			}
		}
	}

	/// The chord closing a region given open, wherever another shape's anchors split it.
	#[test]
	fn the_line_closing_a_region_given_open_is_never_drawn() {
		let mut open = BezPath::new();
		open.move_to((0., 0.));
		open.line_to((0., 100.));
		open.line_to((100., 100.));
		open.line_to((100., 0.));
		let arrangement = Arrangement::new(&[open, rectangle(50., -50., 80., 0.)]).unwrap();

		// Only the rectangle draws along the top
		let drawn_at = |x: f64| arrangement.smooth_edges_near(Point::new(x, 0.), 0.5);
		assert!(drawn_at(25.).is_empty());
		assert!(drawn_at(90.).is_empty());
		let along_rectangle = drawn_at(65.);
		assert_eq!(along_rectangle.len(), 1);
		assert_eq!(arrangement.inputs_along(along_rectangle[0].0).as_slice(), [1]);
		assert_eq!(arrangement.inputs_bounded_by(along_rectangle[0].0).as_slice(), [0, 1]);

		let left = arrangement.smooth_edges_near(Point::new(0., 50.), 1.)[0].0;
		let left_over = arrangement.without_smooth_edges(&[left], 0).unwrap();
		assert_eq!(left_over.segments().count(), 2, "only the bottom and right sides are left");

		// A chord going on in line with the side before it is still apart from that
		let mut in_line = BezPath::new();
		in_line.move_to((0., 0.));
		in_line.line_to((50., 80.));
		in_line.line_to((100., 0.));
		in_line.line_to((60., 0.));
		let arrangement = Arrangement::new(&[in_line]).unwrap();
		assert!(!arrangement.smooth_edges_near(Point::new(80., 0.), 0.5).is_empty());
		assert!(arrangement.smooth_edges_near(Point::new(30., 0.), 0.5).is_empty());
	}

	#[test]
	fn a_thin_shape_nothing_cuts_into_is_no_sliver() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 1000., 1000.), rectangle(1200., 0., 1200.15, 400.)]).unwrap();
		let thin = face_at(&arrangement, 1200.07, 200.);
		assert!(!arrangement.is_sliver(thin));
	}

	#[test]
	fn erasing_between_two_close_crossings_leaves_no_scrap_of_a_line() {
		let line = |from: (f64, f64), to: (f64, f64)| PathSeg::Line(Line::new(from, to)).to_path(0.);
		let lines = [line((0., 500.), (1000., 500.)), line((500., 0.), (500., 1000.)), line((500.1, 0.), (500.1, 1000.))];
		let arrangement = Arrangement::with_lines(&[BezPath::new(), BezPath::new(), BezPath::new()], &lines, &BezPath::new()).unwrap();
		let beside = [250., 750.].map(|x| arrangement.smooth_edges_near(Point::new(x, 500.), 1.)[0].0);

		let cut_lines = arrangement.erase(&[], &beside, |_, _| false).cut_lines;
		let (_, left) = cut_lines.iter().find(|(input, _)| *input == 0).unwrap();
		assert!(left.is_empty(), "{left:?}");
	}

	#[test]
	fn stretches_along_edges_stay_joined_as_their_path_has_them() {
		let arrangement = Arrangement::new(&[rectangle(0., 0., 100., 100.), circle(300., 50., 50.)]).unwrap();
		let side = |x: f64, y: f64| arrangement.smooth_edges_near(Point::new(x, y), 1.)[0].0;
		let (top, right, bottom, left) = (side(50., 0.), side(100., 50.), side(50., 100.), side(0., 50.));

		// Two sides meeting at a corner are one open path around it, and two opposite ones are a path each
		let around_corner = arrangement.stretches_along(&[right, top], 0);
		assert_eq!(split_subpaths(&around_corner).len(), 1);
		assert!((total_length(std::slice::from_ref(&around_corner)) - 200.).abs() < 1e-6);
		assert_eq!(split_subpaths(&arrangement.stretches_along(&[left, right], 0)).len(), 2);

		// All four sides are the square as it was, closed, and none are the circle's
		let all = arrangement.stretches_along(&[top, right, bottom, left], 0);
		assert_eq!(all.elements().last(), Some(&PathEl::ClosePath));
		assert_eq!(all.segments().count(), 4);
		assert!(arrangement.stretches_along(&[top, right], 1).segments().next().is_none());
	}

	#[test]
	fn a_corner_touching_its_own_outline_divides_the_shape_there() {
		// A notch down to the bottom side of a square, short of it by less than the sweep can tell
		let notched = closed(line(&[(0., 0.), (50., 100. - 1e-9), (100., 0.), (100., 100.), (0., 100.)]));
		let arrangement = Arrangement::new(&[notched]).unwrap();
		assert_eq!(arrangement.faces().len(), 2);
		assert_ne!(face_at(&arrangement, 10., 90.), face_at(&arrangement, 90., 90.));

		// Two curved lobes on the same side of the outline, whose corner lies less than a billionth of a unit from the curve below it
		let lobes = "M-44.610389610389575,-29.519480519480567 C-44.610389610389575,-29.519480519480567 -23.18181818181825,67.55844155844147 34.61038961038957,-21.727272727272748 \
			C9.34970509218153,1.9986449521969973 -0.9661325585739107,-2.5504125635400925 7.382870393981996,9.650306494013776 \
			C-6.374143112347149,-0.8956569791511981 -23.764448015851816,-14.66899749923533 -44.610389610389575,-29.519480519480567 Z";
		let arrangement = Arrangement::new(&[BezPath::from_svg(lobes).unwrap()]).unwrap();
		assert_eq!(arrangement.faces().len(), 2);
		assert_ne!(face_at(&arrangement, -20., 0.), face_at(&arrangement, 15., 0.));
	}

	#[test]
	fn a_line_across_the_sliver_between_two_shapes_runs_along_neither() {
		// The second shape's top dips four thousandths away from the first's bottom, with a line from within one to within the other
		let below = closed(line(&[(0., 100.), (50., 100.004), (100., 100.), (100., 200.), (0., 200.)]));
		let across = line(&[(20., 80.), (20., 120.)]);
		let shapes = [rectangle(0., 0., 100., 100.), below, BezPath::new()];
		let arrangement = Arrangement::with_lines(&shapes, &[BezPath::new(), BezPath::new(), across], &BezPath::new()).unwrap();

		for x in [10., 60.] {
			let near = arrangement.smooth_edges_near(Point::new(x, 100.), 1.);
			assert_eq!(near.len(), 1);
			assert_eq!(arrangement.inputs_along(near[0].0).as_slice(), [0, 1]);
		}
		let line = arrangement.smooth_edges_near(Point::new(20., 90.), 1.);
		assert_eq!(arrangement.inputs_along(line[0].0).as_slice(), [2]);
	}

	#[test]
	fn junctions_along_a_side_are_where_another_shape_crosses_it() {
		let square = Rect::new(0., 0., 100., 100.).to_path(0.);
		let crossing = Rect::new(50., -50., 150., 50.).to_path(0.);
		let arrangement = Arrangement::new(&[square, crossing]).unwrap();

		let top = PathSeg::Line(Line::new((0., 0.), (100., 0.)));
		let junctions = arrangement.junctions_along(top, &[0, 1]);
		assert_eq!(junctions.len(), 1);
		assert!((junctions[0] - 0.5).abs() < 1e-6);

		let bottom = PathSeg::Line(Line::new((0., 100.), (100., 100.)));
		assert!(arrangement.junctions_along(bottom, &[0, 1]).is_empty());
	}

	#[test]
	fn a_curve_crossing_itself_has_a_junction_at_both_places_along_it() {
		let loops = ["M0 0C200 200 -100 200 100 0", "M0 0C220 160 -40 160 180 0", "M51 23C250 210 -10 175 190 42"];
		for (looped, step) in loops.into_iter().flat_map(|looped| (0..60).map(move |step| (looped, step))) {
			let looped = Affine::rotate(step as f64 * 0.7) * BezPath::from_svg(looped).unwrap();
			let curve = looped.segments().next().unwrap();
			let arrangement = Arrangement::with_lines(&[BezPath::new()], &[looped], &BezPath::new()).unwrap();
			let junctions = arrangement.junctions_along(curve, &[0]);
			let [first, second] = junctions[..] else { panic!("{junctions:?} at step {step}") };
			assert!(second - first > 0.4 && (curve.eval(first) - curve.eval(second)).hypot() < 1e-6, "{junctions:?} at step {step}");
		}
	}

	/// The union as going through every one of the topology's faces for it gives it.
	fn union_by_every_label(arrangement: &Arrangement, faces: &[usize]) -> Vec<BezPath> {
		let chosen: Vec<usize> = faces.iter().map(|&face| arrangement.faces[face].label).collect();
		let included: Vec<bool> = arrangement.canonical.iter().map(|face| chosen.contains(face)).collect();

		let mut pieces = DisjointSets::new(included.len());
		for segment in arrangement.topology.segment_indices() {
			let [a, b] = arrangement.labels_beside(segment);
			if included[a] && included[b] {
				pieces.union(a, b);
			}
		}
		let mut roots: Vec<usize> = Vec::new();
		let mut piece_of_label = vec![None; included.len()];
		for label in (0..included.len()).filter(|&label| included[label]) {
			let root = pieces.find(label);
			let piece = roots.iter().position(|&known| known == root).unwrap_or_else(|| {
				roots.push(root);
				roots.len() - 1
			});
			piece_of_label[label] = Some(piece);
		}
		let segments = arrangement.segments_beside(faces.iter().copied());
		let outlines = arrangement.exact_outlines(segments, roots.len(), |label| piece_of_label[label]);
		outlines.into_iter().map(|loops| tidy_outline(loops, arrangement.epsilon)).collect()
	}

	#[test]
	fn the_union_of_some_faces_is_what_going_through_every_face_for_it_gives() {
		// Circles all over each other, some of them copies a hair apart, so there are slivers folded into the faces beside them
		let mut circles: Vec<BezPath> = (0..14).map(|index| circle((index * 37 % 101) as f64, (index * 71 % 89) as f64, 25. + index as f64)).collect();
		circles.extend((0..6).map(|index| circle((index * 37 % 101) as f64 + 1e-4, (index * 71 % 89) as f64, 25. + index as f64)));
		let arrangement = Arrangement::new(&circles).unwrap();
		assert!(arrangement.canonical.iter().enumerate().any(|(label, &canonical)| label != canonical), "there should be slivers");

		let count = arrangement.faces().len();
		let mut piece_counts = [0; 2];
		for step in 0..200 {
			let faces: Vec<usize> = if step < count {
				vec![step]
			} else {
				(0..count).filter(|face| (face * 31 + step * 17) % 13 <= step % 13).collect()
			};
			let (union, expected) = (arrangement.swept_union_of(faces.iter().copied()), union_by_every_label(&arrangement, &faces));
			assert_eq!(union, expected, "of {faces:?}");
			piece_counts[usize::from(union.len() > 1)] += 1;
		}
		assert!(piece_counts.iter().all(|&count| count > 20), "{piece_counts:?}");
	}

	#[test]
	fn a_face_beside_a_curve_crossing_itself_leaves_out_its_other_lobe() {
		let loops = ["M0 0C200 200 -100 200 100 0Z", "M0 0C220 160 -40 160 180 0Z", "M51 23C250 210 -10 175 190 42Z"];
		for (looped, step) in loops.into_iter().flat_map(|looped| (0..60).map(move |step| (looped, step))) {
			let looped = Affine::rotate(step as f64 * 0.7) * BezPath::from_svg(looped).unwrap();
			let arrangement = Arrangement::new(std::slice::from_ref(&looped)).unwrap();
			assert_eq!(arrangement.faces().len(), 2, "at step {step}");

			let whole: f64 = arrangement.faces().iter().map(|face| area(&face.path)).sum();
			let taken = [0, 1].map(|face| arrangement.outline_around([face]));
			for (face, outline) in taken.iter().enumerate() {
				let (own, other) = (arrangement.faces()[face].interior_point(), arrangement.faces()[1 - face].interior_point());
				assert!(outline.winding(own) != 0 && outline.winding(other) == 0, "face {face} at step {step}: {}", outline.to_svg());
			}
			let taken: f64 = taken.iter().map(area).sum();
			assert!((taken - whole).abs() < 1e-2, "{taken} of {whole} at step {step}");
		}
	}

	#[test]
	fn a_line_along_any_side_of_a_box_or_along_a_step_is_reached() {
		let corners = [(0., 0.), (100., 0.), (100., 100.), (0., 100.)].map(Point::from);
		let mut missed = Vec::new();
		for (from, to) in [((20., 0.), (80., 0.)), ((100., 20.), (100., 80.)), ((20., 100.), (80., 100.)), ((0., 20.), (0., 80.))] {
			for (from, to) in [(from, to), (to, from)] {
				let arrangement = Arrangement::with_lines(&[BezPath::new()], &[line(&[from, to])], &BezPath::new()).unwrap();
				if arrangement.edges_touching(&corners) != [0] {
					missed.push(format!("box along {from:?} to {to:?}"));
				}

				let (from, to) = (Point::from(from), Point::from(to));
				for step in [Line::new(from - (to - from), to), Line::new(from.lerp(to, 0.4), from.lerp(to, 0.6))] {
					if arrangement.edges_crossed(&[step]) != [0] {
						missed.push(format!("{step:?}"));
					}
				}
				let past = Line::new(to + (to - from), to + (to - from) * 2.);
				assert!(arrangement.edges_crossed(&[past]).is_empty(), "{past:?}");
			}
		}
		assert!(missed.is_empty(), "{missed:#?}");
	}

	#[test]
	fn copies_of_a_line_crossing_itself_are_divided_nowhere_but_there() {
		let loops = ["M0 0C220 160 -40 160 180 0", "M0 0C260 140 -70 190 180 20", "M0 0C200 220 10 130 140 -30"];
		let mut divided = Vec::new();
		for (looped, angle) in loops.into_iter().flat_map(|looped| (0..360).map(move |angle| (looped, angle))) {
			let turned = Affine::translate((400., 400.)) * Affine::rotate(f64::from(angle).to_radians()) * BezPath::from_svg(looped).unwrap();
			let curve = turned.segments().next().unwrap();
			let alone = Arrangement::with_lines(&[BezPath::new()], std::slice::from_ref(&turned), &BezPath::new()).unwrap();
			let crossing = curve.eval(alone.junctions_along(curve, &[0])[0]);
			let known = [curve.start(), curve.end(), crossing];

			// Rounding can leave copies a hair apart, some of which run the other way
			for offsets in [vec![0., 0.], vec![0., 1e-9], vec![0., 2e-8], vec![0., 1e-9, 0.], vec![0., 1e-8, 2e-8]] {
				let copy = |(index, &offset): (usize, &f64)| {
					let copy = if index == 1 { turned.reverse_subpaths() } else { turned.clone() };
					Affine::translate((offset, -offset)) * copy
				};
				let copies: Vec<BezPath> = offsets.iter().enumerate().map(copy).collect();
				let inputs: Vec<usize> = (0..copies.len()).collect();
				let arrangement = Arrangement::with_lines(&vec![BezPath::new(); copies.len()], &copies, &BezPath::new()).unwrap();

				let ends: Vec<Point> = arrangement.smooth_edges().iter().filter_map(Edge::ends).flatten().collect();
				let is_known = |end: &Point| known.iter().any(|known| known.distance(*end) < 0.01);
				let all_along = arrangement.smooth_edges().iter().all(|edge| edge.inputs.as_slice() == inputs);
				let junctions = arrangement.junctions_along(curve, &inputs);
				if !ends.iter().all(is_known) || !all_along || junctions.len() != 2 {
					divided.push(format!("{looped} at {angle}, {offsets:?} apart: {ends:?}, all along: {all_along}, {junctions:?}"));
				}
			}
		}
		assert!(divided.is_empty(), "{} of them, like {:#?}", divided.len(), &divided[..divided.len().min(6)]);
	}

	#[test]
	fn lines_that_run_along_part_of_one_another_keep_what_each_has_past_that() {
		// A curve, the same one the other way with an anchor partway along it and a tail, and a line from that anchor
		let whole = CubicBez::new((0., 0.), (0., 60.), (100., 60.), (100., 0.));
		let [first, second] = [whole.subsegment(0.0..0.5), whole.subsegment(0.5..1.)];
		let middle = first.p3;
		let mut divided = BezPath::new();
		divided.move_to((160., -20.));
		divided.line_to(whole.p3);
		divided.push(PathSeg::Cubic(second).reverse().as_path_el());
		divided.push(PathSeg::Cubic(first).reverse().as_path_el());
		let lines = [PathSeg::Cubic(whole).to_path(0.), divided, line(&[(middle.x, middle.y), (50., 120.)])];
		let arrangement = Arrangement::with_lines(&vec![BezPath::new(); 3], &lines, &BezPath::new()).unwrap();

		let along = |x: f64, y: f64| {
			let near = arrangement.smooth_edges_near(Point::new(x, y), 1.);
			assert_eq!(near.len(), 1, "at ({x}, {y})");
			arrangement.inputs_along(near[0].0).to_vec()
		};
		for t in [0.2, 0.8] {
			let on_both = whole.eval(t);
			assert_eq!(along(on_both.x, on_both.y), [0, 1]);
		}
		assert_eq!((along(130., -10.), along(50., 80.)), (vec![1], vec![2]));

		// Erased where they run together, the second keeps its tail and half of the rest
		let edge = arrangement.smooth_edges_near(whole.eval(0.2), 1.)[0].0;
		let left = arrangement.without_smooth_edges(&[edge], 1).unwrap();
		assert_eq!(left.segments().count(), 2, "{left:?}");
	}
}
