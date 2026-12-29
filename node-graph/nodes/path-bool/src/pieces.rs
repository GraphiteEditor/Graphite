//! Divide, Merge, and Outline, the operations that split shapes along one another's edges into separately painted pieces.

use crate::arrangement::{DisjointSets, encloses_area, meet_exactly, quantized, split_subpaths};
use crate::sparse_winding::SparseWinding;
use crate::{BooleanOperation, BooleanOperationError, closed, filled_area, result_item, self_overlapping, sweep_epsilon};
use core_types::list::{ATTR_APPEARANCE, ATTR_EFFECTS, Item, List};
use core_types::{ATTR_BLEND_MODE, ATTR_OPACITY, ATTR_OPACITY_FILL, ATTR_TRANSFORM, BlendMode, Color};
use glam::DAffine2;
use graphic_types::vector_types::vector::{SetVectorPaths, no_paths, paths_from_list_row_attributes};
use graphic_types::{Appearance, Cover, CoverPlacement, Coverage, Effects, Graphic, Vector};
use linesweeper::topology::{Faces, OutputSegIdx, Topology};
use smallvec::SmallVec;
use std::collections::HashMap;
use vector_types::kurbo::{Affine, BezPath, PathEl};
use vector_types::vector::style::{Stroke, StrokeCap, StrokeJoin};

/// Splits the operands, from the bottom of the stack up, into the pieces of a Divide, Merge, or Outline.
/// Closed paths and filled open paths bound regions, and an unfilled open path cuts the faces it crosses without enclosing any.
pub(crate) fn split_into_pieces(operands: &List<Vector>, operation: BooleanOperation) -> Result<List<Vector>, BooleanOperationError> {
	let count = operands.len();
	let appearance = |operand: usize| operands.attribute::<Appearance>(ATTR_APPEARANCE, operand);
	let filled: Vec<bool> = (0..count)
		.map(|operand| appearance(operand).is_some_and(|appearance| appearance.has_painted_cover(Cover::Fill)))
		.collect();

	// Every path in the result's space, tagged with whether it's a line and its operand, or for a line a number of its own following the operands',
	// so separate lines stay apart where they meet, with the operand each line belongs to listed in `line_operands`
	let (mut paths, mut tags) = (Vec::new(), Vec::new());
	let mut line_operands: Vec<usize> = Vec::new();
	for (operand, &operand_filled) in filled.iter().enumerate() {
		// Merge leaves out unfilled paths entirely, so they neither show nor cut anything
		if operation == BooleanOperation::Merge && !operand_filled {
			continue;
		}
		let Some(vector) = operands.element(operand) else { continue };
		let transform: DAffine2 = operands.attribute_cloned_or_default(ATTR_TRANSFORM, operand);
		let transform = Affine::new(transform.to_cols_array());
		let vector_paths = paths_from_list_row_attributes(operands, operand).unwrap_or_else(|| no_paths());

		// A filled branching mesh fills the faces of its segment graph, as the renderer draws it, with the walls between them cutting the faces apart
		// for Divide and Outline. Merge joins the faces of one fill anyway.
		let (regions, lines): (Vec<BezPath>, Vec<BezPath>) = if operand_filled && vector.use_face_fill(vector_paths) {
			let faces = vector.construct_faces(vector_paths).iter().flat_map(split_subpaths).collect();
			let walls = if operation == BooleanOperation::Merge {
				Vec::new()
			} else {
				vector.stroke_bezpath_iter(vector_paths).collect()
			};
			(faces, walls)
		} else {
			vector
				.stroke_bezpath_iter(vector_paths)
				.partition(|subpath| operand_filled || subpath.elements().last() == Some(&PathEl::ClosePath))
		};
		for region in regions {
			paths.push(quantized(&(transform * closed(region))));
			tags.push((operand as u32, false));
		}
		for line in lines {
			paths.push(quantized(&(transform * line)));
			tags.push(((count + line_operands.len()) as u32, true));
			line_operands.push(operand);
		}
	}
	if !paths.iter().all(BezPath::is_finite) {
		return Err(BooleanOperationError::NonFiniteCoordinates);
	}

	let epsilon = sweep_epsilon(&paths);
	meet_exactly(&mut paths, epsilon);
	let mut regions: Vec<(BezPath, u32)> = Vec::new();
	let mut lines: Vec<(BezPath, u32)> = Vec::new();
	for (path, (tag, line)) in paths.into_iter().zip(tags) {
		if line { lines.push((path, tag)) } else { regions.push((path, tag)) }
	}

	let sweep = |regions: &[(BezPath, u32)]| {
		let (tagged_regions, tagged_lines) = (regions.iter().map(|(path, operand)| (path, *operand)), lines.iter().map(|(path, operand)| (path, *operand)));
		Topology::<SparseWinding>::from_paths_and_curves(tagged_regions, tagged_lines, epsilon).map_err(linesweeper::Error::from)
	};
	let mut topology = sweep(&regions)?;

	// Merge shows each operand's filled area whole, so one overlapping itself is resolved to that area first, with no edges inside it
	let overlapping = if operation == BooleanOperation::Merge { self_overlapping(&topology, count) } else { Vec::new() };
	if !overlapping.is_empty() {
		let mut resolved = vec![false; count];
		for &operand in &overlapping {
			resolved[operand as usize] = true;
		}

		let (own, kept): (Vec<_>, Vec<_>) = regions.into_iter().partition(|(_, owner)| resolved[*owner as usize]);
		let mut own_by_operand: Vec<Vec<BezPath>> = vec![Vec::new(); count];
		for (path, owner) in own {
			own_by_operand[owner as usize].push(path);
		}

		regions = kept;
		for operand in overlapping {
			let area = filled_area(&own_by_operand[operand as usize].iter().collect::<Vec<_>>(), epsilon)?;
			regions.extend(area.into_iter().map(|path| (path, operand)));
		}
		topology = sweep(&regions)?;
	}
	let faces = topology.faces();
	let unbounded = Faces::<SparseWinding>::UNBOUNDED;

	// The operands covering a face by the nonzero rule are those winding around it, and the topmost of them painting a fill decides how it looks
	let topmost_filled = |face: usize| faces.winding(face).paths().filter(|&operand| filled[operand as usize]).max().map(|operand| operand as usize);
	let topmost = |face: usize| faces.winding(face).paths().max().map(|operand| operand as usize);

	let piece = |source: Option<usize>, loops: Vec<BezPath>| {
		let loops: Vec<BezPath> = loops.into_iter().filter(|outline| encloses_area(outline, epsilon)).collect();
		(!loops.is_empty()).then(|| with_paths(source.map(|operand| result_item(operands, operand)).unwrap_or_default(), &loops))
	};

	Ok(match operation {
		BooleanOperation::Divide => {
			// Every face is a piece, hidden ones and holes included, painted like the topmost filled operand covering it, else the topmost covering it at all
			let outlines = topology.region_outlines(&faces, faces.count(), |face| (face != unbounded).then_some(face));
			outlines
				.into_iter()
				.enumerate()
				.filter_map(|(face, loops)| piece(topmost_filled(face).or_else(|| topmost(face)), loops))
				.collect()
		}
		BooleanOperation::Merge => {
			// Pieces of operands looking exactly alike join wherever they share an edge, comparing their fills as placed in the result
			// (copies of one gradient placed apart differ) and how they're composited. Comparisons are only made across shared edges.
			let mut placed_fills: Vec<Option<Option<PlacedFill>>> = vec![None; count];
			let mut alike: HashMap<(usize, usize), bool> = HashMap::new();
			let mut look_alike = |a: usize, b: usize| {
				if a == b {
					return true;
				}
				*alike.entry((a.min(b), a.max(b))).or_insert_with(|| {
					let mut placed = |operand: usize| placed_fills[operand].get_or_insert_with(|| placed_fill(&result_item(operands, operand))).clone();
					let (a, b) = (placed(a), placed(b));
					a.is_some() && a == b
				})
			};

			// Holes the filled paths enclose are unpainted pieces, as a compound path's holes are kept
			let owner: Vec<Option<Option<usize>>> = (0..faces.count()).map(|face| (face != unbounded).then(|| topmost_filled(face))).collect();
			let mut pieces = DisjointSets::new(faces.count());
			for segment in topology.segment_indices() {
				let (a, b) = (faces.clockwise(segment.first_half()), faces.counter_clockwise(segment.first_half()));
				let joined = match (owner[a], owner[b]) {
					(Some(Some(a)), Some(Some(b))) => look_alike(a, b),
					(Some(None), Some(None)) => true,
					_ => false,
				};
				if joined {
					pieces.union(a, b);
				}
			}

			// Each piece takes the attributes of the topmost operand it shows, without the strokes
			let mut piece_of_root = vec![None; faces.count()];
			let mut sources: Vec<Option<usize>> = Vec::new();
			let mut piece_of_face = vec![None; faces.count()];
			for face in 0..faces.count() {
				let Some(owner) = owner[face] else { continue };
				let piece = *piece_of_root[pieces.find(face)].get_or_insert_with(|| {
					sources.push(None);
					sources.len() - 1
				});
				piece_of_face[face] = Some(piece);
				sources[piece] = sources[piece].max(owner);
			}

			let outlines = topology.region_outlines(&faces, sources.len(), |face| piece_of_face[face]);
			outlines
				.into_iter()
				.zip(sources)
				.filter_map(|(loops, source)| {
					let mut item = piece(source, loops)?;
					if let Some(appearance) = item.attribute_mut::<Appearance>(ATTR_APPEARANCE) {
						appearance.retain_cover(Cover::Fill);
					}
					Some(item)
				})
				.collect()
		}
		BooleanOperation::Outline => {
			// Each edge belongs to the side with the higher operand over it, and that side's topmost filled operand strokes it in its fill.
			// Along a line, only operands above it count, so a line drawn over a shape stays unstroked.
			let source_of = |segment: OutputSegIdx| {
				let lowest_line = topology.curves_along(segment).map(|tag| line_operands[tag as usize - count]).min().unwrap_or_default();
				let (a, b) = (faces.clockwise(segment.first_half()), faces.counter_clockwise(segment.first_half()));
				let sides = match topmost(a).cmp(&topmost(b)) {
					std::cmp::Ordering::Greater => [Some(a), None],
					std::cmp::Ordering::Less => [Some(b), None],
					std::cmp::Ordering::Equal => [Some(a), Some(b)],
				};
				sides.into_iter().flatten().filter_map(topmost_filled).filter(|&operand| operand >= lowest_line).max()
			};

			// A chain of edges ends at each junction, and also where its stroke would change or another line takes over, as where two lines meet end to end
			let key = |segment: OutputSegIdx| {
				let mut lines: SmallVec<[u32; 2]> = topology.curves_along(segment).collect();
				lines.sort_unstable();
				Some((source_of(segment), lines))
			};
			topology
				.segment_chains_by(faces.positions(), key)
				.into_iter()
				.map(|chain| {
					let Some(source) = source_of(chain.segments[0].segment()) else {
						return with_paths(Default::default(), &[chain.path]);
					};

					let mut item = result_item(operands, source);
					let paint = item.attribute::<Appearance>(ATTR_APPEARANCE).and_then(|appearance| appearance.first_paint_of(Cover::Fill)).cloned();
					let paint = paint.unwrap_or_else(|| Graphic::ColorList(List::new_from_element(Color::BLACK)));

					// Each is drawn as a hairline, a stroke one unit wide in the result's space
					let mut stroke = Stroke::new(1.);
					stroke.cap = StrokeCap::Round;
					stroke.join = StrokeJoin::Round;
					let mut appearance = Appearance::default();
					appearance.replace_or_insert(Coverage::new_stroke(&stroke), paint, DAffine2::IDENTITY, CoverPlacement::Above);
					item.set_attribute(ATTR_APPEARANCE, appearance);

					with_paths(item, &[chain.path])
				})
				.collect()
		}
		BooleanOperation::Unite | BooleanOperation::SubtractFront | BooleanOperation::SubtractBack | BooleanOperation::Intersect | BooleanOperation::Exclude => {
			log::error!("{operation:?} isn't Divide, Merge, or Outline");
			List::new()
		}
	})
}

/// How a piece looks for Merge to tell whether pieces of two operands can join: its fill, its opacities, its blend mode, and its effects.
#[derive(Clone, PartialEq)]
struct PlacedFill {
	paint: FillPaint,
	opacity: f64,
	fill_opacity: f64,
	blend_mode: BlendMode,
	effects: Effects,
}

/// A fill's paint, with where it's placed when that changes how it looks.
#[derive(Clone, PartialEq)]
enum FillPaint {
	Solid(Color),
	Placed(Graphic, DAffine2),
}

fn placed_fill(item: &Item<Vector>) -> Option<PlacedFill> {
	let appearance = item.attribute::<Appearance>(ATTR_APPEARANCE)?;
	let index = appearance.first_index_of(Cover::Fill)?;
	// A solid color looks the same however it's placed, unless it carries attributes of its own like an opacity or effects
	let unadorned = |mut keys: Box<dyn Iterator<Item = &str> + '_>| keys.all(|key| key == ATTR_TRANSFORM);
	let paint = match appearance.paint_at(index)? {
		Graphic::Color(color) if unadorned(Box::new(color.attributes().keys())) => FillPaint::Solid(*color.element()),
		Graphic::ColorList(colors) if colors.len() == 1 && unadorned(Box::new(colors.attribute_keys())) => FillPaint::Solid(*colors.element(0)?),
		paint => FillPaint::Placed(paint.clone(), appearance.transform_at(index)),
	};

	Some(PlacedFill {
		paint,
		opacity: item.attribute_cloned_or(ATTR_OPACITY, 1.),
		fill_opacity: item.attribute_cloned_or(ATTR_OPACITY_FILL, 1.),
		blend_mode: item.attribute_cloned_or_default(ATTR_BLEND_MODE),
		effects: item.attribute_cloned_or_default(ATTR_EFFECTS),
	})
}

/// The item with the paths woven into its vector.
fn with_paths(mut item: Item<Vector>, paths: &[BezPath]) -> Item<Vector> {
	let mut result_paths = List::new();
	item.element_mut().append_bezpaths(&mut result_paths, paths);
	item.set_paths(result_paths);
	item
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::boolean_operation;
	use core_types::list::{ATTR_PATHS, Item};
	use graphic_types::stamp_coverage;
	use vector_types::kurbo::{Rect, Shape};

	/// A shape painted with a fill of the color, if any, and a stroke.
	fn shape(path: BezPath, fill: Option<Color>) -> Item<Graphic> {
		let mut item = Vector::item_from_bezpath(&path);
		let paint = |color: Color| Graphic::ColorList(List::new_from_element(color));
		stamp_coverage(&mut item, Coverage::new_stroke(&Stroke::new(2.)), paint(Color::BLACK), CoverPlacement::Above);
		if let Some(color) = fill {
			stamp_coverage(&mut item, Coverage::new_fill(), paint(color), CoverPlacement::Below);
		}
		Item::new_from_element(Graphic::Vector(Box::new(item)))
	}

	fn square(x0: f64, y0: f64, x1: f64, y1: f64, fill: Option<Color>) -> Item<Graphic> {
		shape(Rect::new(x0, y0, x1, y1).to_path(1e-6), fill)
	}

	fn apply(operation: BooleanOperation, shapes: impl IntoIterator<Item = Item<Graphic>>) -> Vec<Item<Vector>> {
		boolean_operation((), shapes.into_iter().collect(), Item::new_from_element(operation)).unwrap().into_iter().collect()
	}

	fn area(piece: &Item<Vector>) -> f64 {
		let paths = piece.attribute::<List<vector_types::vector::Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		piece.element().stroke_bezpath_iter(&paths).map(|path| path.area()).sum::<f64>().abs()
	}

	fn paint(piece: &Item<Vector>, cover: Cover) -> Option<Color> {
		let appearance = piece.attribute::<Appearance>(ATTR_APPEARANCE)?;
		match appearance.first_paint_of(cover)? {
			Graphic::ColorList(colors) => colors.element(0).copied(),
			_ => None,
		}
	}

	#[test]
	fn divide_paints_each_face_like_the_topmost_filled_shape_over_it() {
		let pieces = apply(
			BooleanOperation::Divide,
			[square(0., 0., 100., 100., Some(Color::RED)), square(50., 50., 150., 150., Some(Color::BLUE))],
		);
		assert_eq!(pieces.len(), 3);

		let overlap = pieces.iter().find(|piece| (area(piece) - 2_500.).abs() < 1e-6).expect("the overlap is its own piece");
		assert_eq!(paint(overlap, Cover::Fill), Some(Color::BLUE));
		assert_eq!(paint(overlap, Cover::Stroke), Some(Color::BLACK), "each piece keeps the stroke of the shape painting it");
		let red_area: f64 = pieces.iter().filter(|piece| paint(piece, Cover::Fill) == Some(Color::RED)).map(area).sum();
		assert!((red_area - 7_500.).abs() < 1e-6);
	}

	#[test]
	fn divide_keeps_a_hole_as_an_unpainted_piece() {
		let mut ring = Rect::new(0., 0., 300., 300.).to_path(1e-6);
		ring.extend(Rect::new(100., 100., 200., 200.).to_path(1e-6).reverse_subpaths());
		let pieces = apply(BooleanOperation::Divide, [shape(ring, Some(Color::RED))]);
		assert_eq!(pieces.len(), 2);
		let hole = pieces.iter().find(|piece| (area(piece) - 10_000.).abs() < 1e-6).expect("the hole is a piece");
		assert!(paint(hole, Cover::Fill).is_none() && paint(hole, Cover::Stroke).is_none());
	}

	#[test]
	fn divide_cuts_along_an_unfilled_line_and_drops_its_ends() {
		let mut line = BezPath::new();
		line.move_to((-50., 50.));
		line.line_to((150., 50.));
		let pieces = apply(BooleanOperation::Divide, [square(0., 0., 100., 100., Some(Color::RED)), shape(line, None)]);
		assert_eq!(pieces.len(), 2);
		assert!(pieces.iter().all(|piece| (area(piece) - 5_000.).abs() < 1e-6 && paint(piece, Cover::Fill) == Some(Color::RED)));
	}

	#[test]
	fn divide_splits_the_shapes_inside_a_group() {
		let group: List<Graphic> = [square(0., 0., 100., 100., Some(Color::RED)), square(50., 50., 150., 150., Some(Color::BLUE))].into_iter().collect();
		let pieces = apply(BooleanOperation::Divide, [Item::new_from_element(Graphic::GraphicList(group))]);
		assert_eq!(pieces.len(), 3, "the group's members cut each other rather than entering as one shape");
	}

	#[test]
	fn merge_keeps_alike_fills_apart_when_they_composite_differently() {
		let mut faded = square(50., 50., 150., 150., Some(Color::RED));
		faded.set_attribute(core_types::ATTR_OPACITY, 0.5);
		let pieces = apply(BooleanOperation::Merge, [square(0., 0., 100., 100., Some(Color::RED)), faded]);
		assert_eq!(pieces.len(), 2);
	}

	#[test]
	fn merge_joins_touching_parts_of_the_same_fill_and_drops_strokes() {
		let shapes = [
			square(0., 0., 100., 100., Some(Color::RED)),
			square(50., 50., 150., 150., Some(Color::RED)),
			square(120., 0., 200., 60., Some(Color::BLUE)),
		];
		let pieces = apply(BooleanOperation::Merge, shapes);
		assert_eq!(pieces.len(), 2, "the two red squares become one piece beside the blue one");

		let red = pieces.iter().find(|piece| paint(piece, Cover::Fill) == Some(Color::RED)).unwrap();
		let blue_overlap = 30. * 10.;
		assert!((area(red) - (17_500. - blue_overlap)).abs() < 1e-6, "{}", area(red));
		assert!(pieces.iter().all(|piece| paint(piece, Cover::Stroke).is_none()));
	}

	#[test]
	fn outline_strokes_each_edge_in_the_fill_of_the_higher_side() {
		let pieces = apply(
			BooleanOperation::Outline,
			[square(0., 0., 100., 100., Some(Color::RED)), square(50., 50., 150., 150., Some(Color::BLUE))],
		);
		assert_eq!(pieces.len(), 4, "each square's outline is split where the other crosses it");
		assert!(pieces.iter().all(|piece| paint(piece, Cover::Fill).is_none()));

		let red_edges = pieces.iter().filter(|piece| paint(piece, Cover::Stroke) == Some(Color::RED)).count();
		assert_eq!(red_edges, 1, "only the red square's edge outside the blue one borders nothing higher than red");
	}

	#[test]
	fn outline_strokes_each_of_two_lines_meeting_end_to_end_by_its_own_place_in_the_stack() {
		let line = |from: (f64, f64), to: (f64, f64)| {
			let mut path = BezPath::new();
			path.move_to(from);
			path.line_to(to);
			shape(path, None)
		};
		let shapes = [line((-50., 50.), (50., 50.)), square(0., 0., 100., 100., Some(Color::RED)), line((50., 50.), (150., 50.))];
		let pieces = apply(BooleanOperation::Outline, shapes);

		// Inside the square, the line beneath it takes its red, while the one above it isn't stroked by anything
		let stroke_at = |x: f64| {
			let along = |piece: &&Item<Vector>| {
				let paths = piece.attribute::<List<vector_types::vector::Path>>(ATTR_PATHS).cloned().unwrap_or_default();
				let bounds = piece.element().stroke_bezpath_iter(&paths).map(|path| path.bounding_box()).reduce(|a, b| a.union(b));
				bounds.is_some_and(|bounds| bounds.height() < 1e-6 && bounds.min_x() < x && x < bounds.max_x())
			};
			pieces.iter().find(along).map(|piece| paint(piece, Cover::Stroke))
		};
		assert_eq!(stroke_at(25.), Some(Some(Color::RED)));
		assert_eq!(stroke_at(75.), Some(None));
	}

	#[test]
	fn merge_joins_solid_fills_that_differ_only_in_where_they_were_placed() {
		// The second square's fill was stamped at half size and then scaled up, which moves no solid color
		let mut scaled = square(50., 0., 75., 50., Some(Color::RED));
		let rescale = DAffine2::from_translation(glam::DVec2::new(100., 0.)) * DAffine2::from_scale(glam::DVec2::new(2., 1.)) * DAffine2::from_translation(glam::DVec2::new(-50., 0.));
		scaled.set_attribute(ATTR_TRANSFORM, rescale);
		let pieces = apply(BooleanOperation::Merge, [square(0., 0., 100., 50., Some(Color::RED)), scaled]);
		assert_eq!(pieces.len(), 1);
	}

	/// A filled mesh of the anchors, with a line between each pair of them listed.
	fn mesh(anchors: &[(f64, f64)], lines: &[[u32; 2]], fill: Option<Color>) -> Item<Graphic> {
		let mut vector = Vector::default();
		let mut point_id = vector_types::vector::PointId::ZERO;
		for &(x, y) in anchors {
			vector
				.0
				.push(Item::new_from_element(glam::DVec2::new(x, y)).with_attribute(core_types::list::ATTR_ID, point_id.next_id()));
		}
		let mut paths = List::new();
		for &references in lines {
			vector_types::vector::push_path(&mut paths, vector_types::vector::CurveType::Linear, references, []);
		}
		let mut mesh = Item::new_from_element(vector).with_attribute(ATTR_PATHS, paths);
		if let Some(color) = fill {
			stamp_coverage(&mut mesh, Coverage::new_fill(), Graphic::ColorList(List::new_from_element(color)), CoverPlacement::Below);
		}
		Item::new_from_element(Graphic::Vector(Box::new(mesh)))
	}

	#[test]
	fn divide_splits_a_filled_mesh_along_its_inner_walls() {
		let anchors = [(0., 0.), (100., 0.), (100., 100.), (0., 100.), (0., 50.), (100., 50.)];
		let walls = [[0, 1], [1, 5], [5, 2], [2, 3], [3, 4], [4, 0], [4, 5]];
		let pieces = apply(BooleanOperation::Divide, [mesh(&anchors, &walls, Some(Color::RED))]);
		assert_eq!(pieces.len(), 2, "the wall across the middle divides the square");
		assert!(pieces.iter().all(|piece| (area(piece) - 5_000.).abs() < 1e-6));
	}

	#[test]
	fn outline_keeps_two_lines_of_one_shape_apart_where_they_meet() {
		let mut lines = BezPath::new();
		lines.move_to((0., 0.));
		lines.line_to((50., 0.));
		lines.move_to((50., 0.));
		lines.line_to((100., 0.));
		let pieces = apply(BooleanOperation::Outline, [shape(lines, None)]);
		assert_eq!(pieces.len(), 2);
	}

	#[test]
	fn a_filled_branching_mesh_counts_as_the_faces_it_fills() {
		// A square drawn as four separate sides, with a spur off one corner, fills only its square as a branching mesh
		let mut vector = Vector::default();
		let mut point_id = vector_types::vector::PointId::ZERO;
		for (x, y) in [(0., 0.), (100., 0.), (100., 100.), (0., 100.), (-50., -50.)] {
			vector
				.0
				.push(Item::new_from_element(glam::DVec2::new(x, y)).with_attribute(core_types::list::ATTR_ID, point_id.next_id()));
		}
		let mut paths = List::new();
		for references in [[0, 1], [2, 1], [2, 3], [0, 3], [0, 4]] {
			vector_types::vector::push_path(&mut paths, vector_types::vector::CurveType::Linear, references, []);
		}
		let mut mesh = Item::new_from_element(vector).with_attribute(ATTR_PATHS, paths);
		stamp_coverage(&mut mesh, Coverage::new_fill(), Graphic::ColorList(List::new_from_element(Color::RED)), CoverPlacement::Below);
		let mesh = Item::new_from_element(Graphic::Vector(Box::new(mesh)));

		let union = apply(BooleanOperation::Unite, [mesh.clone()]);
		assert!((area(&union[0]) - 10_000.).abs() < 1e-6, "{}", area(&union[0]));
		let divided = apply(BooleanOperation::Divide, [mesh]);
		assert_eq!(divided.len(), 1);
		assert!((area(&divided[0]) - 10_000.).abs() < 1e-6);
	}

	#[test]
	fn a_list_of_shapes_enters_the_shape_modes_as_one_like_a_group() {
		let vectors: List<Vector> = [(0., 0., 100., 100.), (200., 0., 300., 100.)]
			.into_iter()
			.map(|(x0, y0, x1, y1)| Vector::item_from_bezpath(&Rect::new(x0, y0, x1, y1).to_path(1e-6)))
			.collect();
		let shapes = [Item::new_from_element(Graphic::VectorList(vectors)), square(-50., -50., 350., 150., Some(Color::RED))];
		let pieces = apply(BooleanOperation::Intersect, shapes);
		assert!(
			(area(&pieces[0]) - 20_000.).abs() < 1e-6,
			"both squares stay inside the rectangle, rather than needing to overlap each other"
		);
	}

	#[test]
	fn merge_keeps_shapes_with_different_effects_apart() {
		let mut inverted = square(100., 0., 200., 100., Some(Color::RED));
		let effect = graphic_types::EffectOperation::Adjustment(graphic_types::Adjustment::Invert);
		if let Graphic::Vector(vector) = inverted.element_mut() {
			vector.set_attribute(ATTR_EFFECTS, Effects::from_operations([effect]));
		}
		let pieces = apply(BooleanOperation::Merge, [square(0., 0., 100., 100., Some(Color::RED)), inverted]);
		assert_eq!(pieces.len(), 2);
	}
}
