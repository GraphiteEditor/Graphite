use crate::arrangement::{encloses_area, meet_exactly, quantized};
use crate::sparse_winding::SparseWinding;
use crate::{placed_curves, result_item, sweep_epsilon};
use core_types::list::{Item, List};
use core_types::{ATTR_EDITOR_MERGED_LAYERS, Ctx};
use glam::DAffine2;
use graphic_types::vector_types::vector::SetVectorPaths;
use graphic_types::vector_types::vector::algorithms::weld::WeldExt;
use graphic_types::{Graphic, IntoGraphicList, Vector};
use linesweeper::topology::{Faces, Topology};
use vector_types::kurbo::BezPath;
pub use vector_types::vector::misc::PlanarCellsMode;

/// Divides the plane along every path in the content, giving a closed path around each cell they enclose or one mesh of the edges.
///
/// Open paths cut the cells they fully cross. An edge dangling into a cell bounds nothing, so only the mesh keeps it.
#[node_macro::node(
	category("Vector", "Path", 2, 4),
	keywords("Arrangement", "Fracture", "Faces", "Planar Map", "Planar Graph", "Split into Faces"),
	icon("NodePlanarCells"),
	memoize
)]
fn planar_cells(
	_: impl Ctx,
	/// The vector content whose paths divide the plane, open and closed alike. Nested `List`s are flattened, so separate shapes cut each other.
	content: List<Graphic>,
	/// Whether to make a closed path around each cell, or one mesh of every edge.
	mode: Item<PlanarCellsMode>,
) -> List<Vector> {
	let mode = mode.into_element();
	let vectors: List<Vector> = content.clone().into_flattened_list();

	let Some(curves) = placed_curves(&vectors) else {
		log::warn!("Planar Cells skipped content with coordinates that aren't finite");
		return List::new();
	};
	if curves.is_empty() {
		return List::new();
	}
	let mut edges: Vec<BezPath> = curves.iter().map(quantized).collect();

	// Like the Boolean Operation, the result takes the topmost shape's attributes, with its transform baked into the geometry
	let template = vectors.len().checked_sub(1).map(|top| result_item(&vectors, top)).unwrap_or_default();
	let item_of = |loops: &[BezPath], weld_distance: Option<f64>| {
		let mut item = template.clone();
		let mut paths = List::new();
		item.element_mut().append_bezpaths(&mut paths, loops);
		if let Some(distance) = weld_distance {
			item.element_mut().weld_flow_ends(&mut paths, DAffine2::IDENTITY, distance);
		}
		item.set_paths(paths);
		item
	};

	let epsilon = sweep_epsilon(&edges);
	meet_exactly(&mut edges, epsilon);
	let topology = match Topology::<SparseWinding>::from_paths_and_curves(std::iter::empty(), edges.iter().zip(0..), epsilon) {
		Ok(topology) => topology,
		Err(error) => {
			log::error!("Planar Cells couldn't sweep the paths: {error}");
			return List::new();
		}
	};

	let mut result: List<Vector> = match mode {
		PlanarCellsMode::Cells => {
			let faces = topology.faces();
			let unbounded = Faces::<SparseWinding>::UNBOUNDED;
			let outlines = topology.region_outlines(&faces, faces.count(), |face| (face != unbounded).then_some(face));

			outlines
				.into_iter()
				.map(|loops| loops.into_iter().filter(|outline| encloses_area(outline, epsilon)).collect::<Vec<_>>())
				.filter(|loops| !loops.is_empty())
				.map(|loops| item_of(&loops, None))
				.collect()
		}
		PlanarCellsMode::Mesh => {
			// Each chain runs between junctions or open ends, so joining the chains' ends shares every junction among the edges meeting there
			let chains = topology.segment_chains(&topology.compute_positions(), |_| true).into_iter().map(|chain| chain.path).collect::<Vec<_>>();
			List::new_from_item(item_of(&chains, Some(epsilon)))
		}
	};

	// Snapshot the input layers on the first item, as the Boolean Operation does, so they can still be clicked and edited.
	// The result's items have no transform of their own, so the layers' transforms need no compensation.
	if !result.is_empty() {
		result.set_attribute(ATTR_EDITOR_MERGED_LAYERS, 0, content);
	}

	result
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::list::ATTR_PATHS;
	use graphic_types::vector_types::vector::Path;
	use vector_types::kurbo::{Circle, ParamCurve, Rect, Shape};

	fn content(shapes: impl IntoIterator<Item = BezPath>) -> List<Graphic> {
		shapes
			.into_iter()
			.map(|shape| Item::new_from_element(Graphic::Vector(Box::new(Vector::item_from_bezpath(&shape)))))
			.collect()
	}

	fn polyline(points: &[(f64, f64)]) -> BezPath {
		let mut path = BezPath::new();
		path.move_to(points[0]);
		for &point in &points[1..] {
			path.line_to(point);
		}
		path
	}

	fn run(content: List<Graphic>, mode: PlanarCellsMode) -> Vec<Item<Vector>> {
		planar_cells((), content, Item::new_from_element(mode)).into_iter().collect()
	}

	fn subpaths(item: &Item<Vector>) -> Vec<BezPath> {
		let paths = item.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		item.element().stroke_bezpath_iter(&paths).collect()
	}

	fn area(item: &Item<Vector>) -> f64 {
		subpaths(item).iter().map(Shape::area).sum::<f64>().abs()
	}

	fn venn() -> List<Graphic> {
		content([Circle::new((0., 0.), 50.).to_path(1e-6), Circle::new((60., 0.), 50.).to_path(1e-6)])
	}

	#[test]
	fn two_overlapping_circles_make_three_cells() {
		let cells = run(venn(), PlanarCellsMode::Cells);
		assert_eq!(cells.len(), 3);

		let circle_area = std::f64::consts::PI * 50_f64.powi(2);
		let total: f64 = cells.iter().map(area).sum();
		let union = 2. * circle_area - cells.iter().map(area).fold(f64::INFINITY, f64::min);
		assert!((total - union).abs() < 1e-2, "the cells tile the union without overlapping: {total} against {union}");
	}

	#[test]
	fn a_hole_is_its_own_cell_and_its_frame_keeps_it_as_a_hole() {
		let mut ring = Rect::new(0., 0., 300., 300.).to_path(1e-6);
		ring.extend(Rect::new(100., 100., 200., 200.).to_path(1e-6).reverse_subpaths());
		let cells = run(content([ring]), PlanarCellsMode::Cells);

		let mut areas: Vec<f64> = cells.iter().map(area).collect();
		areas.sort_by(f64::total_cmp);
		assert_eq!(areas.len(), 2);
		assert!((areas[0] - 10_000.).abs() < 1e-6 && (areas[1] - 80_000.).abs() < 1e-6, "{areas:?}");
	}

	#[test]
	fn a_line_across_a_square_splits_it_and_a_dangling_one_does_not() {
		let square = Rect::new(0., 0., 100., 100.).to_path(1e-6);
		let across = run(content([square.clone(), polyline(&[(-50., 50.), (150., 50.)])]), PlanarCellsMode::Cells);
		assert_eq!(across.len(), 2);
		assert!(across.iter().all(|cell| (area(cell) - 5_000.).abs() < 1e-6));

		let dangling = run(content([square, polyline(&[(-50., 50.), (50., 50.)])]), PlanarCellsMode::Cells);
		assert_eq!(dangling.len(), 1);
	}

	#[test]
	fn cells_of_one_shape_do_not_clip_each_other() {
		let mut squares = Rect::new(0., 0., 100., 100.).to_path(1e-6);
		squares.extend(Rect::new(200., 0., 300., 100.).to_path(1e-6));
		let item = Vector::item_from_bezpath(&squares).with_attribute(core_types::list::ATTR_CLIPPING_MASK, true);
		let cells = run(List::new_from_item(Item::new_from_element(Graphic::Vector(Box::new(item)))), PlanarCellsMode::Cells);
		assert_eq!(cells.len(), 2);
		assert!(cells.iter().all(|cell| cell.attribute::<bool>(core_types::list::ATTR_CLIPPING_MASK).is_none()));
	}

	#[test]
	fn the_input_layers_are_carried_by_the_first_item_in_both_modes() {
		for mode in [PlanarCellsMode::Cells, PlanarCellsMode::Mesh] {
			let result = run(venn(), mode);
			let carried: Vec<usize> = result.iter().map(|item| item.attribute::<List<Graphic>>(ATTR_EDITOR_MERGED_LAYERS).map_or(0, List::len)).collect();
			assert_eq!(carried[0], venn().len());
			assert!(carried[1..].iter().all(|&layers| layers == 0));
		}
	}

	#[test]
	fn the_mesh_joins_edges_where_they_meet_and_keeps_dangling_ones() {
		let square = Rect::new(0., 0., 100., 100.).to_path(1e-6);
		let mesh = run(content([square, polyline(&[(-50., 50.), (50., 50.)])]), PlanarCellsMode::Mesh);
		assert_eq!(mesh.len(), 1);

		let item = &mesh[0];
		let paths = item.attribute::<List<Path>>(ATTR_PATHS).cloned().unwrap_or_default();
		assert!(item.element().is_branching(&paths), "edges meet at junctions where the line crosses the square and ends inside it");

		let length: f64 = subpaths(item)
			.iter()
			.flat_map(BezPath::segments)
			.map(|segment| vector_types::kurbo::ParamCurveArclen::arclen(&segment, 1e-9))
			.sum();
		assert!((length - 500.).abs() < 1e-6, "every edge appears once: the square's 400 and the line's 100");
		let points: std::collections::HashSet<(u64, u64)> = subpaths(item)
			.iter()
			.flat_map(BezPath::segments)
			.flat_map(|segment| [segment.start(), segment.end()])
			.map(|point| (point.x.to_bits(), point.y.to_bits()))
			.collect();
		assert_eq!(points.len(), 7, "the square's corners, the crossing, the line's two ends");
	}
}
