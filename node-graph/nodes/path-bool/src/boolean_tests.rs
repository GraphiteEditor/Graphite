//! Check the region and appearance produced by the Boolean Operation node.

use crate::{BooleanOperation, boolean_operation};
use core_types::Color;
use core_types::list::{ATTR_APPEARANCE, ATTR_PATHS, Item, List};
use graphic_types::vector_types::vector::Path;
use graphic_types::{Appearance, Cover, CoverPlacement, Coverage, Graphic, Vector, stamp_coverage};
use vector_types::kurbo::{Affine, BezPath, Circle, PathEl, Point, Rect, Shape};
use vector_types::vector::style::Stroke;

struct ShapeInput {
	path: BezPath,
	fill: Option<Color>,
	stroke: Color,
}

impl ShapeInput {
	fn graphic(&self) -> Item<Graphic> {
		let mut item = Vector::item_from_bezpath(&self.path);
		let paint = |color| Graphic::ColorList(List::new_from_element(color));
		stamp_coverage(&mut item, Coverage::new_stroke(&Stroke::new(2.)), paint(self.stroke), CoverPlacement::Above);
		if let Some(fill) = self.fill {
			stamp_coverage(&mut item, Coverage::new_fill(), paint(fill), CoverPlacement::Below);
		}
		Item::new_from_element(Graphic::Vector(Box::new(item)))
	}
}

fn paint(item: &Item<Vector>, cover: Cover) -> Option<Color> {
	match item.attribute::<Appearance>(ATTR_APPEARANCE)?.first_paint_of(cover)? {
		Graphic::ColorList(colors) => colors.element(0).copied(),
		_ => None,
	}
}

fn outline(item: &Item<Vector>) -> BezPath {
	let paths = item.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
	item.element().stroke_bezpath_iter(&paths).flatten().collect()
}

/// Operands in stacking order, with a different stroke on each so the source of the style is observable.
/// The counts give the number of faces after Divide, paint regions after Merge, and chains after Outline.
fn arrangements(mut check: impl FnMut(&str, [usize; 3], &[ShapeInput])) {
	let circle = |x, y, radius| Circle::new((x, y), radius).to_path(1e-3);
	let rectangle = |left, top, right, bottom| Rect::new(left, top, right, bottom).to_path(0.);
	let bottom = |path| ShapeInput {
		path,
		fill: Some(Color::RED),
		stroke: Color::BLACK,
	};
	let top = |path| ShapeInput {
		path,
		fill: Some(Color::BLUE),
		stroke: Color::WHITE,
	};
	let third = |path| ShapeInput {
		path,
		fill: Some(Color::GREEN),
		stroke: Color::RED,
	};
	let unfilled = |path| ShapeInput { fill: None, ..top(path) };

	check("two circles", [3, 2, 4], &[bottom(circle(-4., 0., 10.)), top(circle(6., 2., 7.))]);
	check("three circles", [7, 3, 12], &[bottom(circle(-5., 3., 9.)), top(circle(5., 3., 9.)), third(circle(0., -5., 9.))]);
	check("rounded intersection", [3, 2, 4], &[bottom(rectangle(-12., -10., 5., 6.)), top(circle(4., 5., 6.))]);

	let mut ring = circle(0., 0., 11.);
	ring.extend(circle(0., 0., 6.).reverse_subpaths());
	check("bar crossing a ring", [9, 5, 16], &[bottom(ring), top(rectangle(-15., -2., 15., 2.))]);
	check(
		"disconnected square",
		[4, 3, 5],
		&[bottom(rectangle(-14., -4., -6., 4.)), top(rectangle(-2., -4., 6., 4.)), third(rectangle(2., -8., 10., 0.))],
	);

	let small = rectangle(-3., -3., 3., 3.);
	let large = rectangle(-10., -10., 10., 10.);
	check("inner on top", [2, 2, 2], &[bottom(large.clone()), top(small.clone())]);
	check("outer on top", [2, 1, 2], &[bottom(small), top(large)]);
	check("partly shared edge", [2, 2, 3], &[bottom(rectangle(-10., -5., 0., 5.)), top(rectangle(0., 0., 10., 10.))]);
	check("shared edge", [2, 2, 3], &[bottom(rectangle(-10., -5., 0., 5.)), top(rectangle(0., -5., 10., 5.))]);
	check("collinear overlap", [3, 2, 6], &[bottom(rectangle(-10., -5., 2., 5.)), top(rectangle(-2., -5., 10., 5.))]);

	let mut star = BezPath::new();
	star.move_to((0., -11.));
	for point in [(6., 9.), (-10., -3.), (10., -3.), (-6., 9.)] {
		star.line_to(point);
	}
	star.close_path();
	check("self-intersecting star", [12, 3, 22], &[bottom(star), top(rectangle(1.5, -6.5, 14., 6.))]);
	let bar = rectangle(-15., -3., 15., 3.);
	check("crossed bars", [5, 3, 8], &[bottom(Affine::rotate(0.6) * &bar), top(Affine::rotate(-0.6) * &bar)]);
	check(
		"unfilled top circle",
		[7, 2, 12],
		&[
			bottom(circle(-6., 0., 8.)),
			top(rectangle(-4., -6., 8., 6.)),
			ShapeInput {
				fill: None,
				..third(circle(0., -7., 7.))
			},
		],
	);

	let base = || bottom(rectangle(-10., -8., 10., 8.));
	let mut line = BezPath::new();
	line.move_to((-16., -5.));
	line.line_to((16., 3.));
	check("open line", [2, 1, 5], &[base(), unfilled(line)]);
	let mut arc = BezPath::new();
	arc.move_to((-12., -6.));
	arc.curve_to((-12., 10.), (12., 10.), (12., -6.));
	check("open arc", [2, 1, 5], &[base(), unfilled(arc)]);
	let mut vee = BezPath::new();
	vee.move_to((-10., 14.));
	vee.line_to((0., -11.));
	vee.line_to((10., 14.));
	check("open filled V", [5, 3, 8], &[bottom(rectangle(-10., -5., 10., 5.)), top(vee)]);
	let same_fill = ShapeInput {
		fill: Some(Color::RED),
		..top(rectangle(-2., -4., 10., 10.))
	};
	check(
		"same fill with different strokes",
		[7, 2, 12],
		&[bottom(rectangle(-12., -7., 2., 7.)), same_fill, third(circle(3., -2., 6.))],
	);
}

/// Compare coverage using straight edges. Splitting a curve can otherwise change the numerical
/// conditioning of the cubic equation used to test a point for containment.
fn polygon(path: &BezPath) -> BezPath {
	let mut straight = BezPath::new();
	vector_types::kurbo::flatten(path, 1e-4, |element| straight.push(element));
	straight
}

/// Sample off the integer grid to avoid testing exactly on straight edges.
fn samples() -> impl Iterator<Item = Point> {
	(-17..17).flat_map(|x| (-17..17).map(move |y| Point::new(x as f64 + 0.37, y as f64 + 0.19)))
}

fn shape_mode(operation: BooleanOperation, inputs: &[ShapeInput]) -> Item<Vector> {
	let result = boolean_operation((), inputs.iter().map(ShapeInput::graphic).collect(), Item::new_from_element(operation)).unwrap();
	assert_eq!(result.len(), 1, "{operation:?} should put every contour in one vector");
	result.into_iter().next().unwrap()
}

#[test]
fn shape_modes_cover_the_requested_regions_and_inherit_the_source_paint() {
	use BooleanOperation::{Exclude, Intersect, SubtractBack, SubtractFront, Unite};

	arrangements(|name, _, inputs| {
		// For the shape modes, even an open arc bounds the region between it and its chord
		let paths: Vec<_> = inputs.iter().map(|input| polygon(&crate::closed(input.path.clone()))).collect();
		for operation in [Unite, SubtractFront, Intersect, Exclude, SubtractBack] {
			let result = shape_mode(operation, inputs);
			let path = outline(&result);
			let source = if operation == SubtractFront { &inputs[0] } else { inputs.last().unwrap() };
			assert_eq!(paint(&result, Cover::Fill), source.fill, "{name}, {operation:?}");
			assert_eq!(paint(&result, Cover::Stroke), Some(source.stroke), "{name}, {operation:?}");
			assert_eq!(
				path.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count(),
				path.elements().iter().filter(|el| **el == PathEl::ClosePath).count(),
				"{name}, {operation:?}"
			);

			let path = polygon(&path);
			let mut any = false;
			for point in samples() {
				let inside = |path: &BezPath| path.contains(point);
				let expected = match operation {
					Unite => paths.iter().any(inside),
					Intersect => paths.iter().all(inside),
					SubtractFront => inside(&paths[0]) && !paths[1..].iter().any(inside),
					SubtractBack => inside(paths.last().unwrap()) && !paths[..paths.len() - 1].iter().any(inside),
					Exclude => paths.iter().fold(false, |covered, path| covered ^ inside(path)),
					_ => unreachable!(),
				};
				assert_eq!(path.contains(point), expected, "{name}, {operation:?} at {point:?}");
				any |= expected;
			}
			assert_eq!(path.is_empty(), !any, "{name}, {operation:?}");
		}
	});
}

#[test]
fn areas_of_overlapping_disks_follow_inclusion_exclusion() {
	use BooleanOperation::{Exclude, Intersect, SubtractBack, SubtractFront, Unite};

	// Two disks a radius apart. The lens consists of two 120 degree sectors less two equilateral triangles.
	let radius = 10.;
	let disk = std::f64::consts::PI * radius * radius;
	let lens = 2. * disk / 3. - 3_f64.sqrt() * radius * radius / 2.;
	let circles = [0., radius].map(|x| ShapeInput {
		path: Circle::new((x, 0.), radius).to_path(1e-5),
		fill: Some(Color::RED),
		stroke: Color::BLACK,
	});
	for (operation, expected) in [
		(Unite, 2. * disk - lens),
		(Intersect, lens),
		(Exclude, 2. * (disk - lens)),
		(SubtractFront, disk - lens),
		(SubtractBack, disk - lens),
	] {
		let result = shape_mode(operation, &circles);
		let area = outline(&result).area().abs();
		assert!((area - expected).abs() < 0.01, "{operation:?} covers {area}, expected {expected}");
	}
}

#[test]
fn divide_and_merge_partition_the_visible_paint() {
	use BooleanOperation::{Divide, Merge};

	arrangements(|name, [faces, regions, _], inputs| {
		let paths: Vec<_> = inputs.iter().map(|input| polygon(&crate::closed(input.path.clone()))).collect();
		for (operation, count) in [(Divide, faces), (Merge, regions)] {
			let content = inputs.iter().map(ShapeInput::graphic).collect();
			let pieces = boolean_operation((), content, Item::new_from_element(operation)).unwrap();
			assert_eq!(pieces.len(), count, "{name}, {operation:?}");
			let pieces: Vec<_> = pieces
				.into_iter()
				.map(|piece| {
					let path = outline(&piece);
					assert!(path.area().abs() > 0., "{name}, {operation:?} made an empty piece");
					(polygon(&path), paint(&piece, Cover::Fill), paint(&piece, Cover::Stroke))
				})
				.collect();

			for point in samples() {
				let mut covering = pieces.iter().filter(|(path, _, _)| path.contains(point));
				let piece = covering.next();
				assert!(covering.next().is_none(), "{name}, {operation:?} overlaps itself at {point:?}");

				// An open stroke cuts a face without painting either side. A closed, unfilled shape still divides the plane.
				let mut over = inputs
					.iter()
					.zip(&paths)
					.rev()
					.filter(|(input, path)| (input.fill.is_some() || input.path.elements().last() == Some(&PathEl::ClosePath)) && path.contains(point))
					.map(|(input, _)| input);
				let filled = over.clone().find(|input| input.fill.is_some());
				assert_eq!(piece.and_then(|piece| piece.1), filled.and_then(|input| input.fill), "{name}, {operation:?} fill at {point:?}");
				let stroke = if operation == Divide { filled.or_else(|| over.next()).map(|input| input.stroke) } else { None };
				assert_eq!(piece.and_then(|piece| piece.2), stroke, "{name}, {operation:?} stroke at {point:?}");
			}
		}
	});
}

#[test]
fn outline_splits_the_input_edges_into_chains() {
	use vector_types::kurbo::{ParamCurve, ParamCurveNearest};

	arrangements(|name, [_, _, chains], inputs| {
		let content = inputs.iter().map(ShapeInput::graphic).collect();
		let pieces = boolean_operation((), content, Item::new_from_element(BooleanOperation::Outline)).unwrap();
		assert_eq!(pieces.len(), chains, "{name}");

		// Filled paths include their closing chord. An open stroke contributes only its drawn curves.
		let paths: Vec<_> = inputs
			.iter()
			.map(|input| if input.fill.is_some() { crate::closed(input.path.clone()) } else { input.path.clone() })
			.collect();
		let on_edge = |path: &BezPath, point: Point| path.segments().any(|segment| segment.nearest(point, 1e-6).distance_sq < 1e-8);
		let mut edges = BezPath::new();
		for piece in pieces {
			let path = outline(&piece);
			assert_eq!(path.elements().iter().filter(|element| matches!(element, PathEl::MoveTo(_))).count(), 1, "{name}");
			assert_eq!(paint(&piece, Cover::Fill), None, "{name}");

			// Each edge takes the highest fill touching it. A bare line on top stays unpainted.
			for segment in path.segments() {
				let point = segment.eval(0.5);
				let source = inputs.iter().zip(&paths).rev().find(|(input, path)| {
					if input.fill.is_some() {
						on_edge(path, point) || path.contains(point)
					} else {
						path.elements().last() != Some(&PathEl::ClosePath) && on_edge(path, point)
					}
				});
				assert_eq!(paint(&piece, Cover::Stroke), source.and_then(|(input, _)| input.fill), "{name} at {point:?}");
			}
			edges.extend(path);
		}

		let original: BezPath = paths.into_iter().flatten().collect();

		// Check in both directions so missing edges and spurious shortcuts are both caught
		for (from, to) in [(&original, &edges), (&edges, &original)] {
			for segment in from.segments() {
				for step in 0..=8 {
					let point = segment.eval(step as f64 / 8.);
					assert!(on_edge(to, point), "{name}, unmatched edge at {point:?}");
				}
			}
		}
	});
}
