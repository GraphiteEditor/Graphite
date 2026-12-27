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
fn arrangements(mut check: impl FnMut(&str, &[ShapeInput])) {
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

	check("two circles", &[bottom(circle(-4., 0., 10.)), top(circle(6., 2., 7.))]);
	check("three circles", &[bottom(circle(-5., 3., 9.)), top(circle(5., 3., 9.)), third(circle(0., -5., 9.))]);
	check("rounded intersection", &[bottom(rectangle(-12., -10., 5., 6.)), top(circle(4., 5., 6.))]);

	let mut ring = circle(0., 0., 11.);
	ring.extend(circle(0., 0., 6.).reverse_subpaths());
	check("bar crossing a ring", &[bottom(ring), top(rectangle(-15., -2., 15., 2.))]);
	check(
		"disconnected square",
		&[bottom(rectangle(-14., -4., -6., 4.)), top(rectangle(-2., -4., 6., 4.)), third(rectangle(2., -8., 10., 0.))],
	);

	let small = rectangle(-3., -3., 3., 3.);
	let large = rectangle(-10., -10., 10., 10.);
	check("inner on top", &[bottom(large.clone()), top(small.clone())]);
	check("outer on top", &[bottom(small), top(large)]);
	check("partly shared edge", &[bottom(rectangle(-10., -5., 0., 5.)), top(rectangle(0., 0., 10., 10.))]);
	check("shared edge", &[bottom(rectangle(-10., -5., 0., 5.)), top(rectangle(0., -5., 10., 5.))]);
	check("collinear overlap", &[bottom(rectangle(-10., -5., 2., 5.)), top(rectangle(-2., -5., 10., 5.))]);

	let mut star = BezPath::new();
	star.move_to((0., -11.));
	for point in [(6., 9.), (-10., -3.), (10., -3.), (-6., 9.)] {
		star.line_to(point);
	}
	star.close_path();
	check("self-intersecting star", &[bottom(star), top(rectangle(1.5, -6.5, 14., 6.))]);
	let bar = rectangle(-15., -3., 15., 3.);
	check("crossed bars", &[bottom(Affine::rotate(0.6) * &bar), top(Affine::rotate(-0.6) * &bar)]);
	check(
		"unfilled top circle",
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
	check("open line", &[base(), unfilled(line)]);
	let mut arc = BezPath::new();
	arc.move_to((-12., -6.));
	arc.curve_to((-12., 10.), (12., 10.), (12., -6.));
	check("open arc", &[base(), unfilled(arc)]);
	let mut vee = BezPath::new();
	vee.move_to((-10., 14.));
	vee.line_to((0., -11.));
	vee.line_to((10., 14.));
	check("open filled V", &[bottom(rectangle(-10., -5., 10., 5.)), top(vee)]);
	let same_fill = ShapeInput {
		fill: Some(Color::RED),
		..top(rectangle(-2., -4., 10., 10.))
	};
	check("same fill with different strokes", &[bottom(rectangle(-12., -7., 2., 7.)), same_fill, third(circle(3., -2., 6.))]);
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

#[test]
fn shape_modes_cover_the_requested_regions_and_inherit_the_source_paint() {
	use BooleanOperation::{Difference, Intersect, SubtractBack, SubtractFront, Union};

	arrangements(|name, inputs| {
		// For the shape modes, even an open arc bounds the region between it and its chord
		let paths: Vec<_> = inputs.iter().map(|input| polygon(&crate::closed(input.path.clone()))).collect();
		for operation in [Union, SubtractFront, Intersect, Difference, SubtractBack] {
			let content = inputs.iter().map(ShapeInput::graphic).collect();
			let result = boolean_operation((), content, Item::new_from_element(operation)).unwrap();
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
					Union => paths.iter().any(inside),
					Intersect => paths.iter().all(inside),
					SubtractFront => inside(&paths[0]) && !paths[1..].iter().any(inside),
					SubtractBack => inside(paths.last().unwrap()) && !paths[..paths.len() - 1].iter().any(inside),
					Difference => paths.iter().fold(false, |covered, path| covered ^ inside(path)),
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
	use BooleanOperation::{Difference, Intersect, SubtractBack, SubtractFront, Union};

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
		(Union, 2. * disk - lens),
		(Intersect, lens),
		(Difference, 2. * (disk - lens)),
		(SubtractFront, disk - lens),
		(SubtractBack, disk - lens),
	] {
		let content = circles.iter().map(ShapeInput::graphic).collect();
		let result = boolean_operation((), content, Item::new_from_element(operation)).unwrap();
		let area = outline(&result).area().abs();
		assert!((area - expected).abs() < 0.01, "{operation:?} covers {area}, expected {expected}");
	}
}
