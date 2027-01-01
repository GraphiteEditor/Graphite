use crate::sparse_winding::SparseWinding;
use crate::{placed_curves, sweep_epsilon};
use core_types::Ctx;
use core_types::list::{Item, List};
use glam::DVec2;
use graphic_types::{Graphic, IntoGraphicList, Vector};
use linesweeper::topology::Topology;
use smallvec::SmallVec;
use std::collections::HashMap;
use vector_types::kurbo::BezPath;

/// Lists the positions where the paths in the content cross or touch each other or themselves, as placed by their transforms. Where paths run along one another, the two ends of that stretch are listed.
#[node_macro::node(category("Vector", "Point", 1, 3), keywords("Crossings", "Self-Intersections", "Overlaps"), icon("NodeIntersectionPoints"), memoize)]
fn intersection_points(
	_: impl Ctx,
	/// The vector content to find the crossings of. Nested `List`s are flattened, so the crossings between separate shapes are found too.
	content: List<Graphic>,
) -> List<DVec2> {
	let vectors: List<Vector> = content.into_flattened_list();

	let Some(curves) = placed_curves(&vectors) else {
		log::warn!("Intersection Points skipped content with coordinates that aren't finite");
		return List::new();
	};

	crossings(&curves).into_iter().map(Item::new_from_element).collect()
}

/// Where the curves cross or touch each other or themselves, in sweep order (top to bottom, then left to right).
/// Takes time roughly linear in the number of segments and crossings, rather than comparing every pair of segments.
fn crossings(curves: &[BezPath]) -> Vec<DVec2> {
	let epsilon = sweep_epsilon(curves);
	let tagged = curves.iter().zip(0..);
	let topology = match Topology::<SparseWinding>::from_paths_and_curves(std::iter::empty(), tagged, epsilon) {
		Ok(topology) => topology,
		Err(error) => {
			log::error!("Intersection Points couldn't sweep the curves: {error}");
			return Vec::new();
		}
	};

	/// The pieces of curves meeting at one point: whether they all run along the same curves, and how many meet there.
	struct Meeting {
		position: DVec2,
		curves_of_first: SmallVec<[u32; 2]>,
		all_alike: bool,
		pieces: usize,
	}

	// A point is a crossing where the pieces meeting there don't all belong to the same curves, where more than two meet (as where a curve passes
	// through itself), or where curves running together end at once. Along a stretch where curves run together, or at a curve's own anchor,
	// two pieces of the same curves meet.
	let mut meetings: Vec<Meeting> = Vec::new();
	let mut meeting_at: HashMap<(u64, u64), usize> = HashMap::new();
	for segment in topology.segment_indices() {
		// Kept with repeats, so a path running along itself differs from a stretch where it runs once
		let mut curves_along: SmallVec<[u32; 2]> = topology.curves_along(segment).collect();
		curves_along.sort_unstable();

		for half in [segment.first_half(), segment.second_half()] {
			let point = topology.point(half);
			let index = *meeting_at.entry((point.x.to_bits(), point.y.to_bits())).or_insert_with(|| {
				meetings.push(Meeting {
					position: DVec2::new(point.x, point.y),
					curves_of_first: curves_along.clone(),
					all_alike: true,
					pieces: 0,
				});
				meetings.len() - 1
			});

			let meeting = &mut meetings[index];
			meeting.all_alike &= meeting.curves_of_first == curves_along;
			meeting.pieces += 1;
		}
	}

	let mut crossings: Vec<DVec2> = meetings
		.into_iter()
		.filter(|meeting| !meeting.all_alike || meeting.pieces > 2 || (meeting.pieces == 1 && meeting.curves_of_first.len() > 1))
		.map(|meeting| meeting.position)
		.collect();
	crossings.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
	crossings
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::ATTR_TRANSFORM;
	use glam::DAffine2;
	use vector_types::kurbo::{Circle, Rect, Shape};

	fn polyline(points: &[(f64, f64)]) -> BezPath {
		let mut path = BezPath::new();
		path.move_to(points[0]);
		for &point in &points[1..] {
			path.line_to(point);
		}
		path
	}

	fn sorted(mut points: Vec<DVec2>) -> Vec<DVec2> {
		points.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
		points
	}

	fn close(a: DVec2, b: DVec2) -> bool {
		a.distance(b) < 1e-6
	}

	#[test]
	fn two_lines_cross_once() {
		let points = crossings(&[polyline(&[(0., 0.), (100., 100.)]), polyline(&[(0., 100.), (100., 0.)])]);
		assert_eq!(points.len(), 1);
		assert!(close(points[0], DVec2::new(50., 50.)));
	}

	#[test]
	fn overlapping_circles_cross_twice() {
		let points = sorted(crossings(&[Circle::new((0., 0.), 50.).to_path(1e-6), Circle::new((60., 0.), 50.).to_path(1e-6)]));
		assert_eq!(points.len(), 2);
		let height = (50_f64.powi(2) - 30_f64.powi(2)).sqrt();
		assert!(close(points[0], DVec2::new(30., -height)) && close(points[1], DVec2::new(30., height)), "{points:?}");
	}

	#[test]
	fn a_figure_eight_crosses_itself_once() {
		let figure_eight = polyline(&[(0., 0.), (100., 100.), (100., 0.), (0., 100.), (0., 0.)]);
		let points = crossings(&[figure_eight]);
		assert_eq!(points.len(), 1);
		assert!(close(points[0], DVec2::new(50., 50.)));
	}

	#[test]
	fn a_shape_s_own_anchors_are_not_crossings() {
		assert!(crossings(&[Rect::new(0., 0., 100., 100.).to_path(1e-6)]).is_empty());
		assert!(crossings(&[polyline(&[(0., 0.), (50., 10.), (100., 0.)])]).is_empty());
	}

	#[test]
	fn a_shared_stretch_gives_its_two_ends() {
		let points = sorted(crossings(&[Rect::new(0., 0., 100., 100.).to_path(1e-6), Rect::new(50., 100., 150., 200.).to_path(1e-6)]));
		assert_eq!(points.len(), 2, "{points:?}");
		assert!(close(points[0], DVec2::new(50., 100.)) && close(points[1], DVec2::new(100., 100.)));
	}

	#[test]
	fn coincident_lines_give_the_ends_of_the_stretch_they_share() {
		let same = crossings(&[polyline(&[(0., 0.), (100., 0.)]), polyline(&[(0., 0.), (100., 0.)])]);
		assert_eq!(same, [DVec2::new(0., 0.), DVec2::new(100., 0.)]);

		let partial = crossings(&[polyline(&[(0., 0.), (100., 0.)]), polyline(&[(0., 0.), (50., 0.)])]);
		assert_eq!(partial, [DVec2::new(0., 0.), DVec2::new(50., 0.)]);
	}

	#[test]
	fn crossings_come_top_to_bottom_then_left_to_right() {
		let points = crossings(&[
			polyline(&[(0., 0.), (0., 100.)]),
			polyline(&[(-10., 90.), (10., 90.)]),
			polyline(&[(100., 10.), (100., 100.)]),
			polyline(&[(90., 20.), (110., 20.)]),
		]);
		assert_eq!(points, [DVec2::new(100., 20.), DVec2::new(0., 90.)]);
	}

	#[test]
	fn an_end_touching_another_path_is_listed() {
		let points = crossings(&[polyline(&[(0., 0.), (100., 0.)]), polyline(&[(50., 0.), (50., 50.)])]);
		assert_eq!(points.len(), 1);
		assert!(close(points[0], DVec2::new(50., 0.)));
	}

	#[test]
	fn a_path_running_along_itself_lists_the_ends_of_the_stretch() {
		let points = sorted(crossings(&[polyline(&[(30., 0.), (100., 0.), (100., 50.), (0., 50.), (0., 0.), (70., 0.)])]));
		assert_eq!(points.len(), 2);
		assert!(close(points[0], DVec2::new(30., 0.)) && close(points[1], DVec2::new(70., 0.)));
	}

	#[test]
	fn crossings_are_placed_by_the_content_s_transform() {
		let mut lines: List<Graphic> = List::new();
		for line in [polyline(&[(0., 0.), (10., 10.)]), polyline(&[(0., 10.), (10., 0.)])] {
			let item = Vector::item_from_bezpath(&line).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(100., 0.)));
			lines.push(Item::new_from_element(Graphic::Vector(Box::new(item))));
		}
		let points: Vec<DVec2> = intersection_points((), lines).iter_element_values().copied().collect();
		assert_eq!(points.len(), 1);
		assert!(close(points[0], DVec2::new(105., 5.)));
	}
}
