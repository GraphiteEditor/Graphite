use core_types::list::ATTR_PATHS;
use core_types::list::{Item, List, NodeIdPath};
use core_types::{ATTR_CLIPPING_MASK, ATTR_EDITOR_CLICK_TARGET, ATTR_EDITOR_LAYER_PATH, ATTR_EDITOR_MERGED_LAYERS, ATTR_EDITOR_TEXT_FRAME, ATTR_OPACITY, ATTR_OPACITY_FILL, ATTR_TRANSFORM, Ctx};
use glam::DAffine2;
use graphic_types::graphic::bake_transform_into_attributes;
use graphic_types::vector_types::vector::algorithms::weld::WeldExt;
use graphic_types::vector_types::vector::{Path, SetVectorPaths, no_paths, paths_from_list_row_attributes};
use graphic_types::{Graphic, Vector};
use linesweeper::topology::Topology;
use linesweeper::{BinaryOp, FillRule, binary_op};
use sparse_winding::SparseWinding;
use vector_types::kurbo::{Affine, BezPath, CubicBez, Line, PathEl, PathSeg, Point, QuadBez, Shape};
pub use vector_types::vector::misc::BooleanOperation;

/// Why a boolean operation gives no result.
#[derive(Debug, thiserror::Error)]
pub enum BooleanOperationError {
	#[error("An operand has coordinates that aren't finite")]
	NonFiniteCoordinates,
	#[error(transparent)]
	Text(#[from] text_nodes::TextToVectorError),
	#[error("The operands can't be combined because {0}")]
	Topology(#[from] linesweeper::Error),
}

/// Combines the geometric forms of one or more paths into a new vector path that results from cutting or joining the paths by the chosen method.
#[node_macro::node(
	category("Vector", "Path", 2, 3),
	keywords("Unite", "Subtract", "Exclude", "Difference", "Pathfinder", "Cut Shapes", "Intersect", "Union", "Unify", "Join", "Trim"),
	icon("NodeBooleanOperation"),
	memoize,
	footprint_invariant
)]
fn boolean_operation(
	_: impl Ctx,
	/// The `List` of vector paths to perform the boolean operation on. A nested `List` (a group) counts as one path.
	content: List<Graphic>,
	/// Which boolean operation to perform on the paths.
	///
	/// Union combines all paths into one, leaving no edges where they overlap (even inside a single path).
	/// Subtraction cuts the other paths out of the first (Subtract Front) or last (Subtract Back) path.
	/// Intersection cuts away all but the overlapping areas shared by every path.
	/// Difference cuts away the areas where an even number of paths overlap, keeping those where an odd number do.
	operation: Item<BooleanOperation>,
) -> Result<Item<Vector>, BooleanOperationError> {
	let operation = operation.into_element();

	// The first index is the bottom of the stack
	let flattened = flatten_vector(&content)?;
	let mut result = boolean_operation_on_vector_list(&flattened, operation)?.into_iter().next().unwrap_or_default();

	// Snapshot the input layers as the `editor:merged_layers` attribute so the renderer can recurse into them
	// for editor click-target preservation.
	result.set_attribute(ATTR_EDITOR_MERGED_LAYERS, content);

	// Weld duplicated points within each contour only, since welding contours that touch would make the result fill as a mesh, holes included
	let mut paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
	result.element_mut().weld_within_pieces(&mut paths, DAffine2::IDENTITY, 0.0001);
	result.set_paths(paths);

	Ok(result)
}

mod arrangement;
#[cfg(test)]
mod boolean_tests;
mod intersection_points;
mod planar_cells;
mod sparse_winding;

/// Whether the operation keeps a point inside exactly the `inside` operands, given in order, of `count` from the bottom of the stack up.
/// Takes constant time, so a result's cost doesn't grow with the number of operands.
fn keeps(operation: BooleanOperation, count: usize, inside: impl ExactSizeIterator<Item = u32>) -> bool {
	let inside_count = inside.len();
	let mut inside = inside;
	match operation {
		BooleanOperation::Union => inside_count > 0,
		BooleanOperation::SubtractFront => inside_count == 1 && inside.next() == Some(0),
		BooleanOperation::SubtractBack => inside_count == 1 && count > 0 && inside.next() == Some(count as u32 - 1),
		BooleanOperation::Intersect => count > 0 && inside_count == count,
		BooleanOperation::Difference => inside_count % 2 == 1,
	}
}

/// The sweep tolerance for operands with these outlines. Far from the origin it grows with the coordinates' magnitude like linesweeper's own `binary_op`, since the sweep can't resolve less.
pub(crate) fn sweep_epsilon<'a>(paths: impl IntoIterator<Item = &'a BezPath>) -> f64 {
	const EPSILON: f64 = 1e-5;

	let bounds = paths.into_iter().map(Shape::bounding_box).reduce(|a, b| a.union(b)).unwrap_or_default();
	let magnitude = bounds.min_x().min(bounds.min_y()).abs().max(bounds.max_x().max(bounds.max_y()).abs());
	EPSILON.max(magnitude * f64::EPSILON * 64.)
}

fn boolean_operation_on_vector_list(vector: &List<Vector>, boolean_operation: BooleanOperation) -> Result<List<Vector>, BooleanOperationError> {
	let mut list = List::new();
	let mut paths = Vec::new();

	let copy_from_index = if matches!(boolean_operation, BooleanOperation::SubtractFront) {
		if !vector.is_empty() { Some(0) } else { None }
	} else {
		if !vector.is_empty() { Some(vector.len() - 1) } else { None }
	};
	let mut row = copy_from_index.map(|index| result_item(vector, index)).unwrap_or_default();

	for index in 0..vector.len() {
		let element = vector.element(index).unwrap();
		let element_paths = paths_from_list_row_attributes(vector, index).unwrap_or_else(|| no_paths());
		paths.push(to_bez_path(element, element_paths, vector.attribute_cloned_or_default(ATTR_TRANSFORM, index))?);
	}

	let epsilon = sweep_epsilon(&paths);
	let mut top = Topology::<SparseWinding>::from_paths(paths.iter().zip(0..), epsilon).map_err(linesweeper::Error::from)?;

	// Each operand fills its own area before they're combined, so edges inside one don't split another's outline
	let overlapping = self_overlapping(&top, paths.len());
	if !overlapping.is_empty() {
		for operand in overlapping {
			let path = &mut paths[operand as usize];
			*path = filled_area(&[path], epsilon)?.into_iter().flatten().collect();
		}
		top = Topology::<SparseWinding>::from_paths(paths.iter().zip(0..), epsilon).map_err(linesweeper::Error::from)?;
	}
	let contours = top.contours(|winding| keeps(boolean_operation, paths.len(), winding.paths()));
	let mut result_paths = List::new();
	let closed_contours = contours.contours().map(|contour| closed(contour.path.clone()));
	row.element_mut().append_bezpaths(&mut result_paths, closed_contours);
	row.set_paths(result_paths);

	list.push(row);
	Ok(list)
}

/// The operands, of `count`, with an edge inside their own filled area, where their subpaths overlap or one crosses itself.
pub(crate) fn self_overlapping(topology: &Topology<SparseWinding>, count: usize) -> Vec<u32> {
	let mut found = vec![false; count];
	let mut overlapping = Vec::new();
	for segment in topology.segment_indices() {
		let half = segment.first_half();
		let (clockwise, counter_clockwise) = (topology.winding_clockwise(half), topology.winding_counter_clockwise(half));
		for operand in clockwise.differing_paths(counter_clockwise) {
			if clockwise.of(operand) != 0 && counter_clockwise.of(operand) != 0 && found.get(operand as usize).is_some_and(|found| !found) {
				found[operand as usize] = true;
				overlapping.push(operand);
			}
		}
	}
	overlapping
}

/// The outline of the area the paths fill together by the nonzero rule, leaving out the edges inside it.
pub(crate) fn filled_area(paths: &[&BezPath], epsilon: f64) -> Result<Vec<BezPath>, BooleanOperationError> {
	let topology = Topology::<SparseWinding>::from_paths(paths.iter().map(|&path| (path, 0)), epsilon).map_err(linesweeper::Error::from)?;
	Ok(topology.contours(|winding| !winding.0.is_empty()).contours().map(|contour| closed(contour.path.clone())).collect())
}

/// An empty item with the operand's attributes, for a result drawn from it. The result's geometry is baked into
/// the same space as every operand's, so the item carries no transform of its own and weaves its own paths.
pub(crate) fn result_item(operands: &List<Vector>, index: usize) -> Item<Vector> {
	let mut attributes = operands.clone_item_attributes(index);
	let transform: DAffine2 = operands.attribute_cloned_or_default(ATTR_TRANSFORM, index);
	attributes.insert(ATTR_TRANSFORM, DAffine2::IDENTITY);
	attributes.remove::<List<Path>>(ATTR_PATHS);
	bake_transform_into_attributes(&mut attributes, transform);

	// What described the operand's own outline, text, or place among its siblings doesn't apply to new geometry
	attributes.remove::<BezPath>(ATTR_EDITOR_CLICK_TARGET);
	attributes.remove::<DAffine2>(ATTR_EDITOR_TEXT_FRAME);
	attributes.remove::<List<Graphic>>(ATTR_EDITOR_MERGED_LAYERS);
	attributes.remove::<bool>(ATTR_CLIPPING_MASK);

	Item::from_parts(Vector::default(), attributes)
}

/// Flattens graphic content into the operands of a boolean operation, matching `flatten_graphic_list`'s attribute composition.
/// Non-path content is dropped, since it contributes no region to operate on.
fn flatten_vector(graphic_list: &List<Graphic>) -> Result<List<Vector>, BooleanOperationError> {
	let operands = (0..graphic_list.len())
		.map(|index| {
			let graphic = graphic_list.element(index).unwrap();

			// Whether the parent carries each attribute is a structural fact, so an absent one never invents a column on the children
			let parent_has_transform = graphic_list.attribute::<DAffine2>(ATTR_TRANSFORM, index).is_some();
			let parent_has_opacity = graphic_list.attribute::<f64>(ATTR_OPACITY, index).is_some();
			let parent_has_fill = graphic_list.attribute::<f64>(ATTR_OPACITY_FILL, index).is_some();
			let parent_has_layer_path = graphic_list.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, index).is_some();

			let parent_transform: DAffine2 = graphic_list.attribute_cloned_or_default(ATTR_TRANSFORM, index);
			let parent_opacity: f64 = graphic_list.attribute_cloned_or(ATTR_OPACITY, index, 1.);
			let parent_fill: f64 = graphic_list.attribute_cloned_or(ATTR_OPACITY_FILL, index, 1.);
			let layer_path: NodeIdPath = graphic_list.attribute_cloned_or_default(ATTR_EDITOR_LAYER_PATH, index);

			let compose_parent = |mut item: Item<Vector>| {
				if parent_has_transform || item.attribute::<DAffine2>(ATTR_TRANSFORM).is_some() {
					let item_transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
					item.set_attribute(ATTR_TRANSFORM, parent_transform * item_transform);
				}
				if parent_has_opacity || item.attribute::<f64>(ATTR_OPACITY).is_some() {
					let item_opacity: f64 = item.attribute_cloned_or(ATTR_OPACITY, 1.);
					item.set_attribute(ATTR_OPACITY, parent_opacity * item_opacity);
				}
				if parent_has_fill || item.attribute::<f64>(ATTR_OPACITY_FILL).is_some() {
					let item_fill: f64 = item.attribute_cloned_or(ATTR_OPACITY_FILL, 1.);
					item.set_attribute(ATTR_OPACITY_FILL, parent_fill * item_fill);
				}
				if parent_has_layer_path {
					item.set_attribute(ATTR_EDITOR_LAYER_PATH, layer_path.clone());
				}

				item
			};

			// Several shapes listed together, like a text's glyphs, enter the operation as one operand, as a group does
			let as_operands = |items: Vec<Item<Vector>>| -> Result<Vec<Item<Vector>>, BooleanOperationError> {
				if items.len() < 2 {
					return Ok(items);
				}
				let list: List<Vector> = items.into_iter().collect();
				Ok(boolean_operation_on_vector_list(&list, BooleanOperation::Union)?.into_iter().collect())
			};

			// A boxed single graphic is the rank-0 version of the same nesting, so it flattens through the group path
			let graphic = match graphic.clone() {
				Graphic::Graphic(item) => Graphic::GraphicList(List::new_from_item(*item)),
				other => other,
			};

			Ok(match graphic {
				Graphic::Vector(item) => vec![compose_parent(*item)],
				Graphic::VectorList(vector) => as_operands(vector.into_iter().map(compose_parent).collect())?,
				Graphic::Text(item) => as_operands(text_nodes::shape_text_list(&List::new_from_item(item), false)?.into_iter().map(compose_parent).collect())?,
				Graphic::TextList(text) => as_operands(text_nodes::shape_text_list(&text, false)?.into_iter().map(compose_parent).collect())?,
				Graphic::GraphicList(mut graphic) => {
					if parent_has_transform {
						for transform in graphic.iter_attribute_values_mut_or_default::<DAffine2>(ATTR_TRANSFORM) {
							*transform = parent_transform * *transform;
						}
					}
					if parent_has_opacity {
						for opacity in graphic.iter_attribute_values_mut_or_default::<f64>(ATTR_OPACITY) {
							*opacity *= parent_opacity;
						}
					}
					if parent_has_fill {
						for fill in graphic.iter_attribute_values_mut_or_default::<f64>(ATTR_OPACITY_FILL) {
							*fill *= parent_fill;
						}
					}

					// Unioning each group lets it enter the outer operation as one region, which is why this cannot defer
					// to `flatten_graphic_list`. Splicing children in as sibling operands makes them subtract from each other.
					let flattened = flatten_vector(&graphic)?;
					if flattened.is_empty() {
						// The union call emits one blank operand even from an empty list
						Vec::new()
					} else {
						boolean_operation_on_vector_list(&flattened, BooleanOperation::Union)?.into_iter().collect::<Vec<_>>()
					}
				}
				// Rasters, colors, gradients, and generators bound no region, so they contribute no operand
				Graphic::None(_) | Graphic::NoneList(_) | Graphic::Image(_) | Graphic::Brushwork(_) | Graphic::Color(_) | Graphic::Gradient(_) | Graphic::Generator(_) => Vec::new(),
				Graphic::ImageList(_) | Graphic::BrushworkList(_) | Graphic::ColorList(_) | Graphic::GradientList(_) | Graphic::GeneratorList(_) => Vec::new(),
				// Strokes have no vector outline representation; a brush node renders them to rasters
				Graphic::StrokeList(_) => Vec::new(),
				// Normalized to GraphicList above
				Graphic::Graphic(_) => Vec::new(),
			})
		})
		.collect::<Result<Vec<_>, BooleanOperationError>>()?;

	Ok(operands.into_iter().flatten().collect())
}

// This quantization should potentially be removed since it's not conceptually necessary,
// but without it, the oak leaf in the Changing Seasons demo artwork is funky because
// quantization is needed for the top and bottom points to line up vertically.
pub(crate) fn quantize_segment(seg: PathSeg) -> PathSeg {
	const QUANTIZE_EPS: f64 = 1e-8;
	fn q(p: Point) -> Point {
		Point::new((p.x / QUANTIZE_EPS).round() * QUANTIZE_EPS, (p.y / QUANTIZE_EPS).round() * QUANTIZE_EPS)
	}

	match seg {
		PathSeg::Line(s) => PathSeg::Line(Line::new(q(s.p0), q(s.p1))),
		PathSeg::Quad(s) => PathSeg::Quad(QuadBez::new(q(s.p0), q(s.p1), q(s.p2))),
		PathSeg::Cubic(s) => PathSeg::Cubic(CubicBez::new(q(s.p0), q(s.p1), q(s.p2), q(s.p3))),
	}
}

/// Every operand and result region is treated as closed, so an open path gets its closing segment here.
pub(crate) fn closed(mut path: BezPath) -> BezPath {
	if !path.elements().is_empty() && path.elements().last() != Some(&PathEl::ClosePath) {
		path.close_path();
	}
	path
}

/// The curves of every item, placed by its transform, or none if any has coordinates that aren't finite.
pub(crate) fn placed_curves(vectors: &List<Vector>) -> Option<Vec<BezPath>> {
	let mut curves: Vec<BezPath> = Vec::new();
	for index in 0..vectors.len() {
		let Some(vector) = vectors.element(index) else { continue };
		let transform: DAffine2 = vectors.attribute_cloned_or_default(ATTR_TRANSFORM, index);
		let transform = Affine::new(transform.to_cols_array());
		let paths = paths_from_list_row_attributes(vectors, index).unwrap_or_else(|| no_paths());
		curves.extend(vector.stroke_bezpath_iter(paths).map(|subpath| transform * subpath));
	}
	curves.iter().all(BezPath::is_finite).then_some(curves)
}

fn to_bez_path(vector: &Vector, element_paths: &List<Path>, transform: DAffine2) -> Result<BezPath, BooleanOperationError> {
	let transform = Affine::new(transform.to_cols_array());
	let mut path = BezPath::new();

	// A branching mesh fills the faces of its segment graph, as the renderer draws it
	let subpaths: Vec<BezPath> = if vector.use_face_fill(element_paths) {
		vector.construct_faces(element_paths).iter().flat_map(arrangement::split_subpaths).collect()
	} else {
		vector.stroke_bezpath_iter(element_paths).collect()
	};
	for subpath in subpaths {
		// Closing a path that runs along one line encloses nothing, so it neither covers nor cuts anything
		let placed = arrangement::quantized(&(transform * closed(subpath)));
		if !lies_along_a_line(&placed) {
			path.extend(placed);
		}
	}

	if !path.is_finite() {
		return Err(BooleanOperationError::NonFiniteCoordinates);
	}
	Ok(path)
}

/// Whether every anchor and handle of the path lies within a millionth of a unit of one line, so it encloses no area.
fn lies_along_a_line(path: &BezPath) -> bool {
	const TOLERANCE: f64 = 1e-6;

	let points: Vec<Point> = path
		.elements()
		.iter()
		.flat_map(|element| match *element {
			PathEl::MoveTo(p) | PathEl::LineTo(p) => vec![p],
			PathEl::QuadTo(p1, p2) => vec![p1, p2],
			PathEl::CurveTo(p1, p2, p3) => vec![p1, p2, p3],
			PathEl::ClosePath => Vec::new(),
		})
		.collect();
	let Some(&first) = points.first() else { return true };
	let Some(&farthest) = points.iter().max_by(|a, b| (**a - first).hypot2().total_cmp(&(**b - first).hypot2())) else {
		return true;
	};

	let direction = farthest - first;
	let length = direction.hypot();
	length == 0. || points.iter().all(|&point| (point - first).cross(direction).abs() / length <= TOLERANCE)
}

pub fn boolean_intersect(a: &BezPath, b: &BezPath) -> Vec<BezPath> {
	if !a.is_finite() || !b.is_finite() {
		log::error!("Boolean Operation failed: {}", BooleanOperationError::NonFiniteCoordinates);
		return Vec::new();
	}

	match binary_op(a, b, FillRule::NonZero, BinaryOp::Intersection) {
		Ok(contours) => contours.contours().map(|c| c.path.clone()).collect(),
		Err(e) => {
			log::error!("Boolean Operation failed (a: {} segments, b: {} segments): {e}", a.segments().count(), b.segments().count());
			Vec::new()
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use vector_types::kurbo::{Circle, Rect, Shape};

	fn operand(shape: &impl Shape) -> Item<Graphic> {
		Item::new_from_element(Graphic::Vector(Box::new(Vector::item_from_bezpath(&shape.to_path(0.01)))))
	}

	#[test]
	fn a_list_of_shapes_enters_as_one_like_a_group() {
		let vectors: List<Vector> = [(0., 0., 100., 100.), (200., 0., 300., 100.)]
			.into_iter()
			.map(|(x0, y0, x1, y1)| Vector::item_from_bezpath(&Rect::new(x0, y0, x1, y1).to_path(1e-6)))
			.collect();
		let content: List<Graphic> = [Item::new_from_element(Graphic::VectorList(vectors)), operand(&Rect::new(-50., -50., 350., 150.))]
			.into_iter()
			.collect();
		let result = boolean_operation((), content, Item::new_from_element(BooleanOperation::Intersect)).unwrap();

		let paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		let area: f64 = result.element().stroke_bezpath_iter(&paths).map(|path| path.area()).sum::<f64>().abs();
		assert!((area - 20_000.).abs() < 1e-6, "both squares stay inside the rectangle, rather than needing to overlap each other");
	}

	#[test]
	fn difference_leaves_the_overlap_of_two_shapes_empty() {
		let content: List<Graphic> = [operand(&Circle::new((0., 0.), 100.)), operand(&Rect::new(50., 50., 200., 200.))].into_iter().collect();
		let result = boolean_operation((), content, Item::new_from_element(BooleanOperation::Difference)).unwrap();

		let paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		let vector = result.element();
		assert!(!vector.is_branching(&paths), "the two contours meeting where the outlines cross shouldn't be welded into a mesh");

		let outline: BezPath = vector.stroke_bezpath_iter(&paths).flat_map(|subpath| subpath.into_iter()).collect();
		assert_eq!(outline.winding(Point::new(60., 60.)), 0, "the overlap should be empty");
		assert_ne!(outline.winding(Point::new(-50., 0.)), 0, "the circle's own area should be filled");
		assert_ne!(outline.winding(Point::new(150., 150.)), 0, "the square's own area should be filled");
	}

	#[test]
	fn a_straight_line_adds_nothing_and_leaves_no_anchors_where_it_crosses() {
		let mut line = BezPath::new();
		line.move_to((-50., 50.));
		line.line_to((150., 50.));
		let content: List<Graphic> = [operand(&Rect::new(0., 0., 100., 100.)), operand(&line)].into_iter().collect();
		let result = boolean_operation((), content, Item::new_from_element(BooleanOperation::Union)).unwrap();

		let paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		let outlines: Vec<BezPath> = result.element().stroke_bezpath_iter(&paths).collect();
		assert_eq!(outlines.len(), 1);
		assert_eq!(outlines[0].segments().count(), 4, "the square as it was: {}", outlines[0].to_svg());
	}

	#[test]
	fn a_loop_of_one_curve_survives() {
		let looped = BezPath::from_svg("M0 0 C100 100 -100 100 0 0 Z").unwrap();
		let result = boolean_operation((), [operand(&looped)].into_iter().collect(), Item::new_from_element(BooleanOperation::Union)).unwrap();
		let paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		let area: f64 = result.element().stroke_bezpath_iter(&paths).map(|path| path.area()).sum::<f64>().abs();
		assert!((area - looped.area().abs()).abs() < 1., "{area}");
	}

	#[test]
	fn a_branching_mesh_counts_as_the_faces_it_fills() {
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
		let mesh = Item::new_from_element(vector).with_attribute(ATTR_PATHS, paths);

		let content = List::new_from_item(Item::new_from_element(Graphic::Vector(Box::new(mesh))));
		let result = boolean_operation((), content, Item::new_from_element(BooleanOperation::Union)).unwrap();
		let paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		let area: f64 = result.element().stroke_bezpath_iter(&paths).map(|path| path.area()).sum::<f64>().abs();
		assert!((area - 10_000.).abs() < 1e-6, "{area}");
	}

	#[test]
	fn difference_keeps_areas_covered_by_an_odd_number_of_shapes() {
		let circles = [(0., 0.), (60., 0.), (30., 52.)].map(|center| operand(&Circle::new(center, 50.)));
		let result = boolean_operation((), circles.into_iter().collect(), Item::new_from_element(BooleanOperation::Difference)).unwrap();

		let paths = result.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		let vector = result.element();
		assert!(!vector.is_branching(&paths), "the regions meeting where the outlines cross shouldn't be welded into a mesh");

		let outline: BezPath = vector.stroke_bezpath_iter(&paths).flat_map(|subpath| subpath.into_iter()).collect();
		assert_ne!(outline.winding(Point::new(-30., 0.)), 0, "the area inside one circle should be filled");
		assert_eq!(outline.winding(Point::new(30., -20.)), 0, "the area inside two circles should be empty");
		assert_ne!(outline.winding(Point::new(30., 17.)), 0, "the area inside all three circles should be filled");
	}
}
