//! Exercise edits through the public arrangement API, including the geometry a later edit receives.

use path_bool_nodes::arrangement::{Arrangement, CutResult, Gesture};
use std::f64::consts::TAU;
use vector_types::kurbo::{Affine, Arc, BezPath, Circle, Ellipse, Line, ParamCurveArclen, Point, Rect, RoundedRect, Shape};

fn circle(x: f64, y: f64, radius: f64) -> BezPath {
	Circle::new((x, y), radius).to_path(1e-3)
}

fn rectangle(left: f64, top: f64, right: f64, bottom: f64) -> BezPath {
	Rect::new(left, top, right, bottom).to_path(0.)
}

fn ring(x: f64) -> BezPath {
	let mut path = circle(x, 0., 60.);
	path.extend(circle(x, 0., 30.).reverse_subpaths());
	path
}

fn drag(arrangement: &Arrangement, points: &[(f64, f64)]) -> Vec<usize> {
	let mut gesture = Gesture::begin(arrangement, points[0].into());
	for step in points.windows(2) {
		gesture.extend(arrangement, step[0].into(), step[1].into());
	}
	gesture.faces
}

fn area(pieces: &[BezPath]) -> f64 {
	pieces.iter().map(|path| path.area().abs()).sum()
}

fn assert_area(actual: f64, expected: f64) {
	assert!((actual - expected).abs() < 1e-5 * expected.max(1.), "area {actual}, expected {expected}");
}

#[test]
fn crossing_a_face_again_keeps_its_first_place_in_the_gesture() {
	let arrangement = Arrangement::new(&[circle(-30., 0., 50.), circle(30., 0., 50.)]).unwrap();
	let [left, middle, right] = [-50., 0., 50.].map(|x| arrangement.face_at(Point::new(x, 0.)).unwrap());
	assert_eq!(arrangement.donor(left), Some(0));
	assert_eq!(arrangement.donor(middle), Some(1));
	assert_eq!(arrangement.donor(right), Some(1));

	let across = |xs: &[f64]| drag(&arrangement, &xs.iter().map(|&x| (x, 0.)).collect::<Vec<_>>());
	assert_eq!(across(&[-100., -50.]), [left]);
	assert_eq!(across(&[-100., 0., -50.]), [left, middle]);
	assert_eq!(across(&[-50., -100.]), [left]);
	assert_eq!(across(&[100., 0.]), [right, middle]);
	assert_eq!(across(&[-100., 100.]), [left, middle, right]);
	assert_eq!(across(&[100., -50., 100.]), [right, middle, left]);
	assert_eq!(across(&[-50., 0., -50., 50., 0.]), [left, middle, right]);

	// Stopping short of the next face leaves it untouched
	for gap in [0.5, 1., 2., 4.] {
		assert_eq!(across(&[0., -20. + gap]), [middle]);
	}
}

#[test]
fn a_drag_across_a_point_or_gap_keeps_separate_pieces() {
	let square = rectangle(-40., -40., 0., 0.);
	for gap in [0., 10.] {
		let arrangement = Arrangement::new(&[square.clone(), rectangle(gap, gap, gap + 40., gap + 40.)]).unwrap();
		let faces = drag(&arrangement, &[(-20., -20.), (20., 20.)]);
		assert_eq!(faces.len(), 2);
		let pieces = arrangement.union_of(faces);
		assert_eq!(pieces.len(), 2);
		assert_area(area(&pieces), 2. * 40. * 40.);
	}

	let bowtie = BezPath::from_svg("M-40 -20 L40 20 L40 -20 L-40 20 Z").unwrap();
	let arrangement = Arrangement::new(&[bowtie]).unwrap();
	let faces = drag(&arrangement, &[(-20., 0.), (20., 0.)]);
	assert_eq!(faces.len(), 2);
	assert_eq!(arrangement.union_of(faces).len(), 2);
}

#[test]
fn a_cut_across_two_shapes_only_shortens_the_line_beside_the_erased_face() {
	let left = rectangle(0., 0., 40., 40.);
	let right = rectangle(60., 0., 100., 40.);
	for end in [20., 120.] {
		let line = Line::new((-20., 20.), (end, 20.)).to_path(0.);
		let arrangement = Arrangement::with_lines(&[left.clone(), right.clone(), BezPath::new()], &[BezPath::new(), BezPath::new(), line], &BezPath::new()).unwrap();
		let faces = drag(&arrangement, &[(15., 10.)]);
		let CutResult { remainders, cut_lines } = arrangement.erase(&faces, &[], |_, _| false);
		assert_eq!(remainders.len(), 1);
		assert_eq!(remainders[0].0, 0);
		if end < 40. {
			assert!(cut_lines.is_empty(), "a dangling end doesn't split the square");
			assert!(remainders[0].1.is_empty());
		} else {
			assert_area(area(&remainders[0].1), 40. * 20.);
			assert_eq!(cut_lines.len(), 1);
			let (input, parts) = &cut_lines[0];
			assert_eq!(*input, 2);
			assert_eq!(parts.len(), 2);
			let length: f64 = parts.iter().flat_map(BezPath::segments).map(|segment| segment.arclen(1e-6)).sum();
			assert!((length - (end + 20. - 40.)).abs() < 1e-6);
		}
	}
}

#[test]
fn a_hole_inherits_from_its_surround_even_with_an_island_and_a_crossing_bar() {
	let frame = ring(0.);
	let island = circle(0., 0., 12.);
	let bar = rectangle(-80., -4., 80., 4.);
	let arrangement = Arrangement::new(&[frame, island, bar]).unwrap();
	let gap = arrangement.face_at(Point::new(0., 20.)).unwrap();
	assert!(arrangement.faces()[gap].is_uncovered());
	assert_eq!(arrangement.donor(gap), Some(0));
	assert!(arrangement.erase(&[gap], &[], |_, _| false).remainders.is_empty());

	let faces = drag(&arrangement, &[(0., 70.), (0., 0.)]);
	assert_eq!(faces.len(), 4);
	assert_eq!(arrangement.donor(*faces.last().unwrap()), Some(2));
	assert_eq!(arrangement.union_of(faces).len(), 1);
}

#[test]
fn reversing_the_inner_loop_makes_a_hole_without_losing_its_boundary() {
	for hole in [true, false] {
		let mut disk = circle(0., 0., 60.);
		let inner = circle(0., 0., 30.);
		disk.extend(if hole { inner.reverse_subpaths() } else { inner });
		let arrangement = Arrangement::new(&[disk, rectangle(-80., -5., 80., 5.)]).unwrap();
		let middle = arrangement.face_at(Point::ORIGIN).unwrap();
		assert_eq!(arrangement.faces()[middle].is_covered_by(0), !hole);
		assert_eq!(arrangement.donor(middle), Some(1));
		let cut = arrangement.erase(&[middle], &[], |_, _| false);
		assert_eq!(cut.remainders.len(), if hole { 1 } else { 2 });
		assert_eq!(cut.remainders.last().unwrap().1.len(), 2);
	}
}

#[test]
fn a_self_crossing_star_exposes_its_center_and_five_tips() {
	let mut star = BezPath::new();
	star.move_to((100., 0.));
	for index in [2, 4, 1, 3] {
		let angle = TAU * index as f64 / 5.;
		star.line_to((100. * angle.cos(), 100. * angle.sin()));
	}
	star.close_path();
	let arrangement = Arrangement::new(&[star]).unwrap();
	assert_eq!(arrangement.faces().len(), 6);
	let center = arrangement.face_at(Point::ORIGIN).unwrap();
	assert_eq!(arrangement.donor(center), Some(0));
	let tips = arrangement.erase(&[center], &[], |_, _| false);
	assert_eq!(tips.remainders[0].1.len(), 5);
	let tip = arrangement.face_at(Point::new(80., 0.)).unwrap();
	let one_tip = arrangement.faces()[tip].path.area().abs();
	assert_area(area(&tips.remainders[0].1), 5. * one_tip);
}

#[test]
fn dragging_around_a_notch_splits_the_bar_crossing_both_arms() {
	let bracket = BezPath::from_svg("M0 0 H100 V20 H20 V80 H100 V100 H0 Z").unwrap();
	let bar = rectangle(60., -10., 80., 110.);
	let arrangement = Arrangement::new(&[bracket, bar]).unwrap();
	let notch = arrangement.face_at(Point::new(40., 50.)).unwrap();
	assert!(arrangement.faces()[notch].is_uncovered());
	assert_eq!(arrangement.donor(notch), Some(1));
	assert_area(arrangement.faces()[notch].path.area().abs(), 40. * 60.);

	// Trace both overlaps through the spine, leaving the enclosed gap and the tips outside the selection
	let around = drag(&arrangement, &[(70., 10.), (10., 10.), (10., 90.), (70., 90.)]);
	assert!(!around.contains(&notch));
	let pieces = arrangement.union_of(around.iter().copied());
	assert_eq!(pieces.len(), 1);
	assert_area(area(&pieces), 2. * 80. * 20. + 20. * 60.);
	let cut = arrangement.erase(&around, &[], |_, _| false);
	assert_eq!(cut.remainders[0].1.len(), 2);
	assert_eq!(cut.remainders[1].1.len(), 3);
}

#[test]
fn an_open_filled_v_divides_a_rectangle_at_both_legs() {
	let vee = BezPath::from_svg("M-60 60 L0 -60 L60 60").unwrap();
	let arrangement = Arrangement::new(&[rectangle(-60., -20., 60., 20.), vee]).unwrap();
	assert_eq!(arrangement.faces().len(), 5);
	let across = drag(&arrangement, &[(-55., 0.), (55., 0.)]);
	assert_eq!(across.len(), 3);
	assert_eq!(arrangement.donor(across[0]), Some(0));
	assert_eq!(arrangement.donor(across[1]), Some(1));
	assert_area(arrangement.faces()[across[1]].path.area().abs(), 40. * (40. + 80.) / 2.);
	let cut = arrangement.erase(&across, &[], |_, _| false);
	assert!(cut.remainders[0].1.is_empty());
	assert_eq!(cut.remainders[1].1.len(), 2);
}

#[test]
fn a_drag_erases_only_the_parts_of_the_circles_it_passes_through() {
	let shapes = [circle(-40., 0., 70.), circle(40., 0., 70.), circle(0., -70., 70.)];
	let arrangement = Arrangement::new(&shapes).unwrap();
	assert_eq!(arrangement.faces().len(), 7);
	let across = drag(&arrangement, &[(-90., 20.), (90., 20.)]);
	assert_eq!(across.len(), 3);
	let cut = arrangement.erase(&across, &[], |_, _| false);
	assert_eq!(cut.remainders.len(), 2);
	for (input, pieces) in cut.remainders {
		assert!(input < 2);
		assert_eq!(pieces.len(), 1);
		assert!(pieces[0].contains(Point::new(0., -20.)));
		assert!(!pieces[0].contains(Point::new(0., 20.)));
	}
}

fn grid() -> Vec<BezPath> {
	(0..9)
		.map(|index| {
			let x = (index % 3) as f64 * 80.;
			let y = (index / 3) as f64 * 80.;
			RoundedRect::new(x, y, x + 100., y + 100., 8.).to_path(1e-3)
		})
		.collect()
}

#[test]
fn dragging_around_a_grid_and_then_cutting_the_middle_keeps_the_hole() {
	let squares = grid();
	let arrangement = Arrangement::new(&squares).unwrap();
	// At each of the four crossings, rounding the corners adds four small regions covered by three squares
	assert_eq!(arrangement.faces().len(), 5 * 5 + 4 * 4);
	assert_eq!(arrangement.faces().iter().filter(|face| face.covering_inputs().count() == 3).count(), 4 * 4);
	let around = drag(&arrangement, &[(90., 90.), (170., 90.), (170., 170.), (90., 170.), (90., 90.)]);
	assert_eq!(around.len(), 8);
	let middle = Point::new(130., 130.);
	let frame = arrangement.union_of(around.iter().copied());
	assert_eq!(frame.len(), 1);
	assert!(!frame[0].contains(middle));

	let cut = arrangement.erase(&around, &[], |_, _| false);
	assert_eq!(cut.remainders.len(), 9);
	let mut next = frame;
	for (_, pieces) in cut.remainders {
		next.extend(pieces);
	}
	let rebuilt = Arrangement::new(&next).unwrap();
	let center = rebuilt.face_at(middle).unwrap();
	assert_area(rebuilt.faces()[center].path.area().abs(), 60. * 60.);
	assert_eq!(rebuilt.faces()[center].covering_inputs().count(), 1);
}

fn ellipses() -> Vec<BezPath> {
	[-0.5, 0.5].into_iter().map(|angle| Ellipse::new((0., 0.), (150., 60.), angle).to_path(1e-3)).collect()
}

fn petals(count: usize, distance: f64, radius: f64) -> Vec<BezPath> {
	(0..count)
		.map(|index| {
			let angle = TAU * index as f64 / count as f64;
			circle(distance * angle.cos(), distance * angle.sin(), radius)
		})
		.collect()
}

fn wedges() -> Vec<BezPath> {
	let angle = TAU / 12.;
	let mut wedge = BezPath::new();
	wedge.move_to(Point::ORIGIN);
	wedge.line_to((100., 0.));
	wedge.extend(Arc::new(Point::ORIGIN, (100., 100.), 0., angle, 0.).append_iter(1e-3));
	wedge.close_path();
	(0..12).map(|i| Affine::rotate(i as f64 * angle) * &wedge).collect()
}

fn scenes() -> Vec<(&'static str, Vec<BezPath>)> {
	let mut plate = rectangle(-80., -80., 80., 80.);
	plate.extend(rectangle(-50., -50., 0., 0.).reverse_subpaths());
	plate.extend(rectangle(0., 0., 50., 50.).reverse_subpaths());
	let mut flower = petals(8, 100., 55.);
	flower.push(circle(0., 0., 60.));

	let bars = [0.1, 0.45, 1.3, 2.].map(|angle| Affine::rotate(angle) * rectangle(-110., -30., 110., 30.));
	let blobs = [
		"M-90 0 C-60 -100 -20 30 0 -40 C60 -120 140 40 70 60 C0 100 -120 100 -90 0 Z",
		"M-60 -60 C-20 -90 -20 0 0 0 C30 0 10 -90 60 -60 C120 70 -120 70 -60 -60 Z",
	]
	.map(|path| BezPath::from_svg(path).unwrap());
	let band = BezPath::from_svg("M-90 -40 C0 -80 -20 80 90 40 L90 60 C-20 100 0 -60 -90 -20 Z").unwrap();
	let square = RoundedRect::new(0., 0., 100., 100., 15.).to_path(1e-3);
	let offset = Affine::translate((1., 0.)) * &square;
	let mut far = petals(3, 50., 80.);
	for path in &mut far {
		path.apply_affine(Affine::translate((100_000., -100_000.)));
	}

	vec![
		("single disk", vec![circle(0., 0., 40.)]),
		("identical squares", vec![square.clone(); 3]),
		("close outlines", vec![square, offset]),
		("external tangency", vec![circle(-60., 0., 60.), circle(60., 0., 60.)]),
		("internal tangency", vec![circle(0., 0., 90.), circle(60., 0., 30.)]),
		("crossing rings", vec![ring(-35.), ring(35.)]),
		("touching holes", vec![plate, circle(0., 0., 40.)]),
		("cubic lobes", blobs.to_vec()),
		("curved band", vec![circle(0., 0., 65.), band]),
		("ellipse crossings", ellipses()),
		("rounded grid", grid()),
		("flower", flower),
		("seven disks", petals(7, 75., 70.)),
		("far from the origin", far),
		("rotated bars", bars.to_vec()),
		("wedges", wedges()),
	]
}

/// Replace just the affected inputs with their remainders and put the clicked region back as a separate shape.
fn extract(shapes: Vec<BezPath>, arrangement: &Arrangement, face: usize) -> Vec<BezPath> {
	let mut pieces = arrangement.union_of([face]);
	assert_eq!(pieces.len(), 1);
	let removed = arrangement.faces()[face].path.area().abs();
	assert_area(area(&pieces), removed);

	let cut = arrangement.erase(&[face], &[], |_, _| false);
	let mut remainders = cut.remainders.into_iter().peekable();
	for (input, shape) in shapes.into_iter().enumerate() {
		if let Some((_, remainder)) = remainders.next_if(|(index, _)| *index == input) {
			assert!(arrangement.faces()[face].is_covered_by(input));
			assert_area(area(&remainder) + removed, shape.area().abs());
			pieces.extend(remainder);
		} else {
			assert!(!arrangement.faces()[face].is_covered_by(input));
			pieces.push(shape);
		}
	}
	assert!(remainders.next().is_none());
	pieces
}

#[test]
fn each_face_can_be_cut_out_and_fed_back_into_the_next_edit() {
	for (name, mut shapes) in scenes() {
		let mut arrangement = Arrangement::new(&shapes).unwrap();
		let clicks: Vec<_> = arrangement.faces().iter().map(|face| (face.interior_point(), face.path.area().abs())).collect();
		assert!(!clicks.is_empty(), "{name}");
		let original = arrangement.union_of(0..clicks.len());

		for &(point, expected_area) in &clicks {
			let gesture = Gesture::begin(&arrangement, point);
			assert_eq!(gesture.faces.len(), 1, "{name} at {point:?}");
			let face = gesture.faces[0];
			assert_area(arrangement.faces()[face].path.area().abs(), expected_area);
			if let Some(input) = shapes.iter().rposition(|path| path.contains(point)) {
				assert_eq!(arrangement.donor(face), Some(input), "{name} at {point:?}");
			}

			shapes = extract(shapes, &arrangement, face);
			arrangement = Arrangement::new(&shapes).unwrap_or_else(|error| panic!("{name} after {point:?}: {error}"));
			assert_eq!(arrangement.faces().len(), clicks.len(), "{name} after {point:?}");
		}

		let rebuilt = arrangement.union_of(0..clicks.len());
		assert_eq!(rebuilt.len(), original.len(), "{name}");
		assert_area(area(&rebuilt), area(&original));
	}
}
