use super::ShapeToolData;
use super::line_shape::LineEnd;
use crate::consts::{ARC_SWEEP_GIZMO_RADIUS, ARC_SWEEP_GIZMO_TEXT_HEIGHT, BOUNDS_SELECT_THRESHOLD};
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::message::Message;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::{DocumentMessageHandler, InputPreprocessorMessageHandler};
use crate::messages::tool::common_functionality::graph_modification_utils::NodeGraphLayer;
use crate::messages::tool::common_functionality::shape_editor::ShapeState;
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use crate::messages::tool::common_functionality::transformation_cage::BoundingBoxManager;
use crate::messages::tool::tool_messages::tool_prelude::Key;
use crate::messages::tool::utility_types::*;
use glam::{DAffine2, DMat2, DVec2};
use graph_craft::document::value::TaggedValue;
use graphene_std::core_types::misc::format_f64;
use graphene_std::math::float_noise::round_away_float_noise;
use graphene_std::vector::algorithms::shapes::{HeartProportions, arc_bezpath, heart_bezpath, regular_polygon_bezpath, star_polygon_bezpath};
use graphene_std::vector::click_target::ClickTargetType;
use graphene_std::vector::misc::{ArcType, GridType, SpiralType, dvec2_to_point};
use kurbo::{BezPath, PathEl, Shape};
use std::collections::VecDeque;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// The most points of a shape being drawn that snap, counted from its first.
const MAX_SNAPPING_SHAPE_POINTS: usize = 16;

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash, Default, serde::Serialize, serde::Deserialize)]
pub enum ShapeType {
	#[default]
	Polygon = 0,
	Star,
	Heart,
	Circle,
	Arc,
	Spiral,
	Grid,
	Arrow,
	Line,      // KEEP THIS AT THE END
	Rectangle, // KEEP THIS AT THE END
	Ellipse,   // KEEP THIS AT THE END
}

impl ShapeType {
	/// Every shape mode, in dropdown order. Used to seed per-mode default maps.
	pub const ALL: &[ShapeType] = &[
		ShapeType::Polygon,
		ShapeType::Star,
		ShapeType::Heart,
		ShapeType::Circle,
		ShapeType::Arc,
		ShapeType::Spiral,
		ShapeType::Grid,
		ShapeType::Arrow,
		ShapeType::Line,      // KEEP THIS AT THE END
		ShapeType::Rectangle, // KEEP THIS AT THE END
		ShapeType::Ellipse,   // KEEP THIS AT THE END
	];

	/// True if this shape mode's fill checkbox is ticked by default when nothing is selected.
	/// Spiral/Grid/Line are open paths and default to fill-off, the closed shapes default to fill-on.
	pub fn defaults_to_fill(&self) -> bool {
		matches!(
			self,
			Self::Polygon | Self::Star | Self::Heart | Self::Circle | Self::Arc | Self::Rectangle | Self::Ellipse | Self::Arrow
		)
	}

	pub fn name(&self) -> String {
		(match self {
			Self::Polygon => "Polygon",
			Self::Star => "Star",
			Self::Heart => "Heart",
			Self::Circle => "Circle",
			Self::Arc => "Arc",
			Self::Spiral => "Spiral",
			Self::Grid => "Grid",
			Self::Arrow => "Arrow",
			Self::Line => "Line",           // KEEP THIS AT THE END
			Self::Rectangle => "Rectangle", // KEEP THIS AT THE END
			Self::Ellipse => "Ellipse",     // KEEP THIS AT THE END
		})
		.into()
	}

	pub fn tooltip_label(&self) -> String {
		(match self {
			Self::Line => "Line Tool",
			Self::Rectangle => "Rectangle Tool",
			Self::Ellipse => "Ellipse Tool",
			_ => "",
		})
		.into()
	}

	pub fn tooltip_description(&self) -> String {
		(match self {
			Self::Polygon => "Draws a regular polygon, with its number of sides set in the control bar.",
			Self::Star => "Draws a star, with its number of points set in the control bar.",
			Self::Heart => "Draws a heart that stretches to fill the dragged area.",
			Self::Circle => "Draws a circle that fits the dragged area, with a radius that stays editable on the canvas and as a node parameter.",
			Self::Arc => "Draws an open arc, a closed chord, or a pie slice of a circle, whose start and sweep angles stay editable.",
			Self::Spiral => "Draws an Archimedean or logarithmic spiral, with its number of turns set in the control bar.",
			Self::Grid => "Draws a grid of lines over the dragged area, rectangular or isometric as chosen in the control bar.",
			Self::Arrow => "Draws an arrow from where the drag starts to where it ends, with the shaft and head sizes set in the control bar.",
			Self::Line => "Draws a straight line between two points, which stays editable as a line with movable endpoints.",
			Self::Rectangle => "Draws a rectangle whose width, height, and corner radius stay editable as node parameters.",
			Self::Ellipse => "Draws an ellipse (oval) whose two radii stay editable as node parameters.",
		})
		.into()
	}

	pub fn icon_name(&self) -> String {
		(match self {
			Self::Line => "VectorLineTool",
			Self::Rectangle => "VectorRectangleTool",
			Self::Ellipse => "VectorEllipseTool",
			_ => "",
		})
		.into()
	}

	pub fn tool_type(&self) -> ToolType {
		match self {
			Self::Line => ToolType::Line,
			Self::Rectangle => ToolType::Rectangle,
			Self::Ellipse => ToolType::Ellipse,
			_ => ToolType::Shape,
		}
	}
}

pub type ShapeToolModifierKey = [Key; 3];

/// The `ShapeGizmoHandler` trait defines the interactive behavior and overlay logic for shape-specific tools in the editor.
/// A gizmo is a visual handle or control point used to manipulate a shape's properties (e.g., number of sides, radius, angle).
pub trait ShapeGizmoHandler {
	/// Called every frame to update the gizmo's interaction state based on the mouse position and selection.
	///
	/// This includes detecting hover states and preparing interaction flags or visual feedback (e.g., highlighting a hovered handle).
	fn handle_state(&mut self, selected_shape_layers: LayerNodeIdentifier, mouse_position: DVec2, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>);

	/// Called when a mouse click occurs over the canvas and a gizmo handle is hovered.
	///
	/// Used to initiate drag interactions or toggle states on the handle, depending on the tool.
	/// For example, a hovered "number of points" handle might enter a "Dragging" state.
	fn handle_click(&mut self);

	/// Called during a drag interaction to update the shape's parameters in real time.
	///
	/// For example, a handle might calculate the distance from the drag start to determine a new radius or update the number of points.
	fn handle_update(&mut self, drag_start: DVec2, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>);

	/// Draws the static or hover-dependent overlays associated with the gizmo.
	///
	/// These overlays include visual indicators like shape outlines, control points, and hover highlights.
	fn overlays(
		&self,
		document: &DocumentMessageHandler,
		selected_shape_layers: Option<LayerNodeIdentifier>,
		input: &InputPreprocessorMessageHandler,
		shape_editor: &mut &mut ShapeState,
		mouse_position: DVec2,
		overlay_context: &mut OverlayContext,
	);

	/// Draws overlays specifically during a drag operation.
	///
	/// Used to give real-time visual feedback based on drag progress, such as showing the updated shape preview or snapping guides.
	fn dragging_overlays(
		&self,
		document: &DocumentMessageHandler,
		input: &InputPreprocessorMessageHandler,
		shape_editor: &mut &mut ShapeState,
		mouse_position: DVec2,
		overlay_context: &mut OverlayContext,
	);

	/// Returns `true` if any handle or control point in the gizmo is currently being hovered.
	fn is_any_gizmo_hovered(&self) -> bool;

	/// Resets or clears any internal state maintained by the gizmo when it is no longer active.
	///
	/// For example, dragging states or hover flags should be cleared to avoid visual glitches when switching tools or shapes.
	fn cleanup(&mut self);

	fn mouse_cursor_icon(&self) -> Option<MouseCursorIcon>;
}

/// Check if the mouse clicked on either endpoint of a line-like shape (Line or Arrow).
pub fn clicked_on_shape_endpoints(layer: LayerNodeIdentifier, document: &DocumentMessageHandler, input: &InputPreprocessorMessageHandler, shape_tool_data: &mut ShapeToolData) -> bool {
	let line_like_shape_nodes = [
		DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::line::IDENTIFIER),
		DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::arrow::IDENTIFIER),
	];

	let node_graph_layer = NodeGraphLayer::new(layer, &document.network_interface);
	let endpoint = line_like_shape_nodes.iter().find_map(|id| {
		let node_inputs = node_graph_layer.find_node_inputs(id)?;
		let &TaggedValue::DVec2(endpoint) = node_inputs[1].as_value()? else { return None };
		Some(endpoint)
	});
	let Some(endpoint) = endpoint else { return false };

	let local_start = DVec2::ZERO;
	let local_end = endpoint;

	let transform = document.metadata().transform_to_viewport(layer);
	let mouse_pos = input.mouse.position;
	let [start, end] = [local_start, local_end].map(|point| transform.transform_point2(point));

	let start_click = (mouse_pos - start).length_squared() < BOUNDS_SELECT_THRESHOLD.powi(2);
	let end_click = (mouse_pos - end).length_squared() < BOUNDS_SELECT_THRESHOLD.powi(2);
	let endpoint_click = start_click || end_click;

	if endpoint_click {
		shape_tool_data.line_data.dragging_endpoint = Some(if end_click { LineEnd::End } else { LineEnd::Start });
		let anchor_local = if end_click { local_start } else { local_end };
		shape_tool_data.data.drag_start = document.metadata().transform_to_document(layer).transform_point2(anchor_local);
		shape_tool_data.line_data.editing_layer = Some(layer);
	}

	endpoint_click
}

/// Whether an odd-sided polygon or star being drawn is flipped to point down, which it is when dragged upward. It's flipped by negating its radius.
pub fn drawn_flipped(sides: u32, viewport_drag_start: DVec2, pointer: DVec2) -> bool {
	sides % 2 == 1 && pointer.y < viewport_drag_start.y
}

pub fn transform_cage_overlays(document: &DocumentMessageHandler, tool_data: &mut ShapeToolData, overlay_context: &mut OverlayContext) {
	let mut transform = document
		.network_interface
		.selected_nodes()
		.selected_visible_and_unlocked_layers(&document.network_interface)
		.find(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[]))
		.map(|layer| document.metadata().transform_to_viewport_with_first_transform_node_if_group(layer, &document.network_interface))
		.unwrap_or_default();

	// Check if the matrix is not invertible
	let mut transform_tampered = false;
	if transform.matrix2.determinant() == 0. {
		transform.matrix2 += DMat2::IDENTITY * 1e-4; // TODO: Is this the cleanest way to handle this?
		transform_tampered = true;
	}
	// Ensure the transform axes have unit scale (preserving rotation/skew) to avoid floating-point imprecision
	let scale = DVec2::new(transform.matrix2.x_axis.length(), transform.matrix2.y_axis.length());
	let inv_scale = DVec2::new(if scale.x > 0. { 1. / scale.x } else { 1. }, if scale.y > 0. { 1. / scale.y } else { 1. });
	transform = transform * DAffine2::from_scale(inv_scale);

	let bounds = document
		.network_interface
		.selected_nodes()
		.selected_visible_and_unlocked_layers(&document.network_interface)
		.filter(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[]))
		.filter_map(|layer| {
			document
				.metadata()
				.bounding_box_with_transform(layer, transform.inverse() * document.metadata().transform_to_viewport(layer))
		})
		.reduce(graphene_std::renderer::Quad::combine_bounds);

	if let Some(bounds) = bounds {
		let bounding_box_manager = tool_data.bounding_box_manager.get_or_insert(BoundingBoxManager::default());

		bounding_box_manager.bounds = bounds;
		bounding_box_manager.transform = transform;
		bounding_box_manager.transform_tampered = transform_tampered;
		bounding_box_manager.render_overlays(overlay_context, true);
	} else {
		tool_data.bounding_box_manager.take();
	}
}

pub fn anchor_overlays(document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	for layer in document.network_interface.selected_nodes().selected_layers(document.metadata()) {
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
		let transform = document.metadata().transform_to_viewport(layer);

		overlay_context.outline_vector(&vector, transform);

		for (_, position) in vector.anchors() {
			overlay_context.manipulator_anchor(transform.transform_point2(position), false, None);
		}
	}
}

/// Extract the node input values of Star.
/// Returns an option of (sides, radius1, radius2).
pub fn extract_star_parameters(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(u32, f64, f64)> {
	let node_inputs = NodeGraphLayer::new(layer?, &document.network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::star::IDENTIFIER))?;

	let (Some(&TaggedValue::Integer(sides)), Some(&TaggedValue::Number(radius_1)), Some(&TaggedValue::Number(radius_2))) =
		(node_inputs.get(1)?.as_value(), node_inputs.get(2)?.as_value(), node_inputs.get(3)?.as_value())
	else {
		return None;
	};

	Some((sides.max(0) as u32, radius_1, radius_2))
}

/// Extract the node input values of Polygon.
/// Returns an option of (sides, radius).
pub fn extract_polygon_parameters(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(u32, f64)> {
	let node_inputs =
		NodeGraphLayer::new(layer?, &document.network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::regular_polygon::IDENTIFIER))?;

	let (Some(&TaggedValue::Integer(n)), Some(&TaggedValue::Number(radius))) = (node_inputs.get(1)?.as_value(), node_inputs.get(2)?.as_value()) else {
		return None;
	};

	Some((n.max(0) as u32, radius))
}

/// Extract the node input values of an arc.
/// Returns an option of (radius, start angle, sweep angle, arc type).
pub fn extract_arc_parameters(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(f64, f64, f64, ArcType)> {
	let node_inputs = NodeGraphLayer::new(layer?, &document.network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::arc::IDENTIFIER))?;

	let (Some(&TaggedValue::Number(radius)), Some(&TaggedValue::Number(start_angle)), Some(&TaggedValue::Number(sweep_angle)), Some(&TaggedValue::ArcType(arc_type))) = (
		node_inputs.get(1)?.as_value(),
		node_inputs.get(2)?.as_value(),
		node_inputs.get(3)?.as_value(),
		node_inputs.get(4)?.as_value(),
	) else {
		return None;
	};

	Some((radius, start_angle, sweep_angle, arc_type))
}

/// Extract the node input values of spiral.
/// Returns an option of (spiral type, start angle, inner radius, outer radius, turns, angle resolution).
pub fn extract_spiral_parameters(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<(SpiralType, f64, f64, f64, f64, f64)> {
	use graphene_std::vector::generator_nodes::spiral::*;

	let parameters = NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(IDENTIFIER)?;

	let (
		Some(&TaggedValue::SpiralType(spiral_type)),
		Some(&TaggedValue::Number(start_angle)),
		Some(&TaggedValue::Number(inner_radius)),
		Some(&TaggedValue::Number(outer_radius)),
		Some(&TaggedValue::Number(turns)),
		Some(&TaggedValue::Number(angle_resolution)),
	) = (
		parameters.value(SpiralTypeInput),
		parameters.value(StartAngleInput),
		parameters.value(InnerRadiusInput),
		parameters.value(OuterRadiusInput),
		parameters.value(TurnsInput),
		parameters.value(AngularResolutionInput),
	)
	else {
		return None;
	};

	Some((spiral_type, start_angle, inner_radius, outer_radius, turns, angle_resolution))
}

/// Extract the node input values of Heart, as the proportions they shape it by.
pub fn extract_heart_parameters(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<HeartProportions> {
	use graphene_std::vector::generator_nodes::heart::*;

	let parameters = NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(IDENTIFIER)?;

	let (
		Some(&TaggedValue::Number(cleft_depth)),
		Some(&TaggedValue::Number(cleft_sharpness)),
		Some(&TaggedValue::Number(lobe_lean)),
		Some(&TaggedValue::Number(widest_point)),
		Some(&TaggedValue::Number(side_fullness)),
		Some(&TaggedValue::Number(tip_angle)),
	) = (
		parameters.value(CleftDepthInput),
		parameters.value(CleftSharpnessInput),
		parameters.value(LobeLeanInput),
		parameters.value(WidestPointInput),
		parameters.value(SideFullnessInput),
		parameters.value(TipAngleInput),
	)
	else {
		return None;
	};

	Some(HeartProportions {
		cleft_depth: cleft_depth / 100.,
		cleft_sharpness: cleft_sharpness / 100.,
		lobe_lean: lobe_lean / 100.,
		widest_point: widest_point / 100.,
		side_fullness: side_fullness / 100.,
		tip_angle: tip_angle.to_radians(),
	})
}

/// Calculate the viewport positions of arc endpoints
pub fn arc_end_points(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) -> Option<(DVec2, DVec2)> {
	let (radius, start_angle, sweep_angle, _) = extract_arc_parameters(Some(layer?), document)?;

	let viewport = document.metadata().transform_to_viewport(layer?);

	arc_end_points_ignore_layer(radius, start_angle, sweep_angle, Some(viewport))
}

pub fn arc_end_points_ignore_layer(radius: f64, start_angle: f64, sweep_angle: f64, viewport: Option<DAffine2>) -> Option<(DVec2, DVec2)> {
	let end_angle = start_angle.to_radians() + sweep_angle.to_radians();

	let start_point = radius * DVec2::from_angle(start_angle.to_radians());
	let end_point = radius * DVec2::from_angle(end_angle);

	if let Some(transform) = viewport {
		return Some((transform.transform_point2(start_point), transform.transform_point2(end_point)));
	}

	Some((start_point, end_point))
}

/// How far the pointer must move on screen to turn its angle about a layer's center, in the layer's own space, by a radian.
/// On a layer scaled evenly, that is its distance from the center.
pub fn pointer_travel_per_radian(layer_to_viewport: DAffine2, pointer: DVec2) -> f64 {
	let from_center = pointer - layer_to_viewport.translation;
	let determinant = layer_to_viewport.matrix2.determinant();
	if determinant == 0. {
		return f64::NAN;
	}

	let in_layer = layer_to_viewport.matrix2.inverse() * from_center;
	in_layer.length_squared() * determinant.abs() / from_center.length()
}

/// Calculate the viewport position of a star vertex given its index
/// Extract the node input values of Circle.
/// Returns an option of (radius).
pub fn extract_circle_radius(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<f64> {
	let node_inputs = NodeGraphLayer::new(layer, &document.network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::circle::IDENTIFIER))?;

	let Some(&TaggedValue::Number(radius)) = node_inputs.get(1)?.as_value() else {
		return None;
	};

	Some(radius)
}

/// Calculate the viewport position of as a star vertex given its index
pub fn star_vertex_position(viewport: DAffine2, vertex_index: i32, n: u32, radius1: f64, radius2: f64) -> DVec2 {
	let angle = ((vertex_index as f64) * PI) / (n as f64);
	let radius = if vertex_index % 2 == 0 { radius1 } else { radius2 };

	viewport.transform_point2(DVec2 {
		x: radius * angle.sin(),
		y: -radius * angle.cos(),
	})
}

/// Calculate the viewport position of a polygon vertex given its index
pub fn polygon_vertex_position(viewport: DAffine2, vertex_index: i32, n: u32, radius: f64) -> DVec2 {
	let angle = ((vertex_index as f64) * TAU) / (n as f64);

	viewport.transform_point2(DVec2 {
		x: radius * angle.sin(),
		y: -radius * angle.cos(),
	})
}

/// The vertices of a regular polygon as offsets from its center in units of its radius, placed as [`regular_polygon_bezpath`] places them, up to the most that snap.
pub fn regular_polygon_points(sides: u32) -> Vec<DVec2> {
	let sides = sides.max(3);
	let angle_increment = TAU / (sides as f64);
	(0..sides)
		.take(MAX_SNAPPING_SHAPE_POINTS)
		.map(|i| DVec2::from_angle((i as f64) * angle_increment - FRAC_PI_2))
		.collect()
}

/// The points of a star as offsets from its center in units of its outer radius, placed as [`star_polygon_bezpath`] places them, up to the most that snap.
pub fn star_points(sides: u32, inner_radius: f64) -> Vec<DVec2> {
	let sides = sides.max(2);
	let angle_increment = 0.5 * TAU / (sides as f64);
	let point = |i: u32| {
		let radius = if i.is_multiple_of(2) { 1. } else { inner_radius };
		radius * DVec2::from_angle((i as f64) * angle_increment - FRAC_PI_2)
	};
	(0..sides * 2).take(MAX_SNAPPING_SHAPE_POINTS).map(point).collect()
}

/// Outlines the geometric shape made by star-node
pub fn star_outline(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	let Some(layer) = layer else { return };
	let Some((sides, radius1, radius2)) = extract_star_parameters(Some(layer), document) else {
		return;
	};

	let viewport = document.metadata().transform_to_viewport(layer);

	let points = sides as u64;
	let Ok(star) = star_polygon_bezpath(DVec2::ZERO, points, radius1, radius2) else { return };
	let targets: Vec<ClickTargetType> = vec![ClickTargetType::Path(star)];

	overlay_context.outline(targets.iter(), viewport, None);
}

/// Outlines the geometric shape made by polygon-node
pub fn polygon_outline(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	let Some(layer) = layer else { return };
	let Some((sides, radius)) = extract_polygon_parameters(Some(layer), document) else {
		return;
	};

	let viewport = document.metadata().transform_to_viewport(layer);

	let points = sides as u64;
	let Ok(polygon) = regular_polygon_bezpath(DVec2::ZERO, points, radius) else { return };
	let targets: Vec<ClickTargetType> = vec![ClickTargetType::Path(polygon)];

	overlay_context.outline(targets.iter(), viewport, None);
}

/// Outlines the geometric shape made by an Arc node
pub fn arc_outline(layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	let Some(layer) = layer else { return };

	let Some((radius, start_angle, sweep_angle, arc_type)) = extract_arc_parameters(Some(layer), document) else {
		return;
	};

	let arc = arc_bezpath(radius, start_angle / 360. * std::f64::consts::TAU, sweep_angle / 360. * std::f64::consts::TAU, arc_type);
	let targets: Vec<ClickTargetType> = vec![ClickTargetType::Path(arc)];
	let viewport = document.metadata().transform_to_viewport(layer);

	overlay_context.outline(targets.iter(), viewport, None);
}

/// Outlines the geometric shape made by a Heart node
pub fn heart_outline(layer: LayerNodeIdentifier, document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	let Some(proportions) = extract_heart_parameters(layer, document) else { return };

	let targets = [ClickTargetType::Path(heart_bezpath(&proportions))];
	let viewport = document.metadata().transform_to_viewport(layer);

	overlay_context.outline(targets.iter(), viewport, None);
}

/// Check if the the cursor is inside the geometric star shape made by the Star node without any upstream node modifications
pub fn inside_star(viewport: DAffine2, n: u32, radius1: f64, radius2: f64, mouse_position: DVec2) -> bool {
	let mut paths = Vec::new();

	for i in 0..2 * n {
		let new_point = dvec2_to_point(star_vertex_position(viewport, i as i32, n, radius1, radius2));

		if i == 0 {
			paths.push(PathEl::MoveTo(new_point));
		} else {
			paths.push(PathEl::LineTo(new_point));
		}
	}

	paths.push(PathEl::ClosePath);

	let bez_path = BezPath::from_vec(paths);
	let (shape, bbox) = (bez_path.clone(), bez_path.bounding_box());

	if bbox.x0 > mouse_position.x || bbox.y0 > mouse_position.y || bbox.x1 < mouse_position.x || bbox.y1 < mouse_position.y {
		return false;
	}

	let winding = shape.winding(dvec2_to_point(mouse_position));

	// Non-zero fill rule
	winding != 0
}

/// Check if the the cursor is inside the geometric polygon shape made by the Polygon node without any upstream node modifications
pub fn inside_polygon(viewport: DAffine2, n: u32, radius: f64, mouse_position: DVec2) -> bool {
	let mut paths = Vec::new();

	for i in 0..n {
		let new_point = dvec2_to_point(polygon_vertex_position(viewport, i as i32, n, radius));

		if i == 0 {
			paths.push(PathEl::MoveTo(new_point));
		} else {
			paths.push(PathEl::LineTo(new_point));
		}
	}

	paths.push(PathEl::ClosePath);

	let bez_path = BezPath::from_vec(paths);
	let (shape, bbox) = (bez_path.clone(), bez_path.bounding_box());

	if bbox.x0 > mouse_position.x || bbox.y0 > mouse_position.y || bbox.x1 < mouse_position.x || bbox.y1 < mouse_position.y {
		return false;
	}

	let winding = shape.winding(dvec2_to_point(mouse_position));

	// Non-zero fill rule
	winding != 0
}

pub fn draw_snapping_ticks(snap_radii: &[f64], direction: DVec2, viewport: DAffine2, angle: f64, overlay_context: &mut OverlayContext) {
	for &snapped_radius in snap_radii {
		let Some(tick_direction) = direction.perp().try_normalize() else {
			return;
		};

		let tick_position = viewport.transform_point2(DVec2 {
			x: snapped_radius * angle.sin(),
			y: -snapped_radius * angle.cos(),
		});

		overlay_context.line(tick_position, tick_position + tick_direction * 5., None, Some(2.));
		overlay_context.line(tick_position, tick_position - tick_direction * 5., None, Some(2.));
	}
}

/// Wraps an angle (in radians) into the range [0, 2π).
pub fn wrap_to_tau(angle: f64) -> f64 {
	(angle % TAU + TAU) % TAU
}

pub fn format_rounded(value: f64, precision: usize) -> String {
	if value.is_infinite() {
		return format_f64(value);
	}

	// Denoised values within floating point noise of zero (including -0) display as unsigned zero, unless the precision is fine enough to display them
	let value = round_away_float_noise(value);
	let value = if value.abs() < f64::min(1e-12, 0.5 * 10_f64.powi(-(precision as i32))) { 0. } else { value };
	let formatted = format!("{value:.precision$}");

	// Trailing zeros are trimmed only when the display is exact, so a truncated value keeps its decimal places (like "0.00" or "3.10") to indicate the truncation
	if formatted.parse::<f64>() == Ok(value) {
		formatted.trim_end_matches('0').trim_end_matches('.').to_string()
	} else {
		formatted
	}
}

/// Gives the approximated angle to display in degrees, given an angle in degrees.
pub fn calculate_display_angle(angle: f64) -> f64 {
	if angle.is_sign_positive() {
		angle - (angle / 360.).floor() * 360.
	} else if angle.is_sign_negative() {
		angle - ((angle / 360.).floor() + 1.) * 360.
	} else {
		angle
	}
}

pub fn calculate_arc_text_transform(angle: f64, offset_angle: f64, center: DVec2, width: f64) -> DAffine2 {
	let text_angle_on_unit_circle = DVec2::from_angle((angle.to_radians() % TAU) / 2. + offset_angle);
	let text_texture_position = DVec2::new(
		(ARC_SWEEP_GIZMO_RADIUS + 4. + width) * text_angle_on_unit_circle.x,
		(ARC_SWEEP_GIZMO_RADIUS + ARC_SWEEP_GIZMO_TEXT_HEIGHT) * text_angle_on_unit_circle.y,
	);
	DAffine2::from_translation(text_texture_position + center)
}

/// Extract the node input values of Grid.
/// Returns an option of (grid_type, spacing, columns, rows, angles).
pub fn extract_grid_parameters(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<(GridType, DVec2, u32, u32, DVec2)> {
	use graphene_std::vector::generator_nodes::grid::*;

	let parameters = NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(IDENTIFIER)?;

	let (Some(&TaggedValue::GridType(grid_type)), Some(&TaggedValue::DVec2(spacing)), Some(&TaggedValue::Integer(columns)), Some(&TaggedValue::Integer(rows)), Some(&TaggedValue::DVec2(angles))) = (
		parameters.value(LatticeInput),
		parameters.value(SpacingInput),
		parameters.value(ColumnsInput),
		parameters.value(RowsInput),
		parameters.value(AnglesInput),
	) else {
		return None;
	};

	Some((grid_type, spacing, columns.max(0) as u32, rows.max(0) as u32, angles))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn format_rounded_trims_trailing_zeros_when_exact() {
		assert_eq!(format_rounded(0.25, 2), "0.25");
		assert_eq!(format_rounded(3.1, 2), "3.1");
		assert_eq!(format_rounded(45., 2), "45");
	}

	#[test]
	fn format_rounded_keeps_decimal_places_when_truncated() {
		assert_eq!(format_rounded(0.0003, 2), "0.00");
		assert_eq!(format_rounded(-0.0003, 2), "-0.00");
		assert_eq!(format_rounded(0.0003, 3), "0.000");
		assert_eq!(format_rounded(3.10001, 2), "3.10");
		assert_eq!(format_rounded(45.001, 2), "45.00");
		assert_eq!(format_rounded(std::f64::consts::PI, 2), "3.14");
	}

	#[test]
	fn format_rounded_denoises_before_judging_exactness() {
		assert_eq!(format_rounded(29.999999999999996, 2), "30");
		assert_eq!(format_rounded(45.00000000000001, 2), "45");
	}

	#[test]
	fn format_rounded_spells_infinity_as_the_symbol() {
		assert_eq!(format_rounded(f64::INFINITY, 2), "∞");
		assert_eq!(format_rounded(f64::NEG_INFINITY, 2), "-∞");
	}

	#[test]
	fn format_rounded_shows_true_and_noise_zeros_plainly() {
		assert_eq!(format_rounded(0., 2), "0");
		assert_eq!(format_rounded(-0., 2), "0");
		assert_eq!(format_rounded(1e-15, 2), "0");
		assert_eq!(format_rounded(-1e-15, 2), "0");
	}

	#[test]
	fn format_rounded_keeps_tiny_values_at_displayable_precision() {
		assert_eq!(format_rounded(5e-13, 20), "0.0000000000005");
		assert_eq!(format_rounded(-5e-13, 20), "-0.0000000000005");
		assert_eq!(format_rounded(0., 20), "0");
		assert_eq!(format_rounded(-0., 20), "0");
	}
}
