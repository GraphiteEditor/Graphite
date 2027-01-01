use super::shape_utility::ShapeToolModifierKey;
use super::*;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeTemplate};
use crate::messages::tool::common_functionality::gizmos::shape_gizmos::grid_rows_columns_gizmo::{RowColumnGizmo, RowColumnGizmoState};
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::shape_editor::ShapeState;
use crate::messages::tool::common_functionality::shapes::shape_utility::ShapeGizmoHandler;
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use crate::messages::tool::tool_messages::tool_prelude::*;
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::misc::GridType;
use std::collections::VecDeque;

#[derive(Clone, Debug, Default)]
pub struct GridGizmoHandler {
	row_column_gizmo: RowColumnGizmo,
}

impl ShapeGizmoHandler for GridGizmoHandler {
	fn is_any_gizmo_hovered(&self) -> bool {
		self.row_column_gizmo.is_hovered()
	}

	fn handle_state(&mut self, selected_grid_layer: LayerNodeIdentifier, mouse_position: DVec2, document: &DocumentMessageHandler, _responses: &mut VecDeque<Message>) {
		self.row_column_gizmo.handle_actions(selected_grid_layer, mouse_position, document);
	}

	fn handle_click(&mut self) {
		if self.row_column_gizmo.is_hovered() {
			self.row_column_gizmo.update_state(RowColumnGizmoState::Dragging);
		}
	}

	fn handle_update(&mut self, drag_start: DVec2, view: SnapView, _snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		if self.row_column_gizmo.is_dragging() {
			self.row_column_gizmo.update(view.document, view.input, responses, drag_start);
		}
	}

	fn overlays(
		&self,
		document: &DocumentMessageHandler,
		selected_grid_layer: Option<LayerNodeIdentifier>,
		_input: &InputPreprocessorMessageHandler,
		shape_editor: &mut &mut ShapeState,
		mouse_position: DVec2,
		overlay_context: &mut OverlayContext,
	) {
		self.row_column_gizmo.overlays(document, selected_grid_layer, shape_editor, mouse_position, overlay_context);
	}

	fn dragging_overlays(
		&self,
		document: &DocumentMessageHandler,
		_input: &InputPreprocessorMessageHandler,
		shape_editor: &mut &mut ShapeState,
		mouse_position: DVec2,
		overlay_context: &mut OverlayContext,
	) {
		if self.row_column_gizmo.is_dragging() {
			self.row_column_gizmo.overlays(document, None, shape_editor, mouse_position, overlay_context);
		}
	}

	fn cleanup(&mut self) {
		self.row_column_gizmo.cleanup();
	}

	fn mouse_cursor_icon(&self) -> Option<MouseCursorIcon> {
		if self.row_column_gizmo.is_hovered() || self.row_column_gizmo.is_dragging() {
			return Some(self.row_column_gizmo.gizmo_type.mouse_icon());
		}

		None
	}
}

#[derive(Default)]
pub struct Grid;

impl Grid {
	pub fn create_node(grid_type: GridType) -> NodeTemplate {
		let node_type = resolve_proto_node_type(graphene_std::vector::generator_nodes::grid::IDENTIFIER).expect("Grid can't be found");
		node_type.node_template_input_override([
			None,
			Some(NodeInput::value(TaggedValue::GridType(grid_type), false)),
			None,
			None,
			None,
			None,
			Some(NodeInput::value(TaggedValue::DVec2(DVec2::ZERO), false)),
		])
	}

	pub fn update_shape(
		view: SnapView,
		snap_session: &mut SnapSession,
		layer: LayerNodeIdentifier,
		grid_type: GridType,
		shape_tool_data: &mut ShapeToolData,
		modifier: ShapeToolModifierKey,
		responses: &mut VecDeque<Message>,
	) {
		use graphene_std::vector::generator_nodes::grid::*;

		let SnapView { document, input: ipp, .. } = view;
		let [center, lock_ratio, _] = modifier;

		let Some(node_id) = graph_modification_utils::get_grid_id(layer, &document.network_interface) else {
			return;
		};

		// Only a rectangular grid fills the dragged box, which is then snapped
		let (translation, dimensions, angle) = if grid_type.is_isometric() {
			snap_session.forget();

			let start = shape_tool_data.data.viewport_drag_start(document);
			let (translation, dimensions, angle) = calculate_isometric_grid(start, ipp.mouse.position, ipp.keyboard.key(center), ipp.keyboard.key(lock_ratio));
			(translation, dimensions, Some(angle))
		} else {
			let Some([start, end]) = shape_tool_data.data.calculate_points(snap_session, view, center, lock_ratio, &[]) else {
				return;
			};
			(start.min(end), (end - start).abs() / 9., None)
		};

		let dimensions = dimensions / viewport_zoom(document);

		// Set dimensions/spacing
		responses.add(NodeGraphMessage::SetInput {
			input_connector: InputConnector::node(node_id, SpacingInput),
			input: NodeInput::value(TaggedValue::DVec2(dimensions), false),
		});

		// Set angle for isometric grids
		if let Some(angle_deg) = angle {
			responses.add(NodeGraphMessage::SetInput {
				input_connector: InputConnector::node(node_id, AnglesInput),
				input: NodeInput::value(TaggedValue::DVec2(DVec2::splat(angle_deg)), false),
			});
		}

		// Set transform
		responses.add(window_aligned_transform_set(document, layer, translation, DVec2::ONE));
	}
}

/// The position, spacing, and angle in degrees of an isometric grid as tall as the drag.
fn calculate_isometric_grid(start: DVec2, end: DVec2, center: bool, lock_ratio: bool) -> (DVec2, DVec2, f64) {
	let delta = end - start;
	let height = delta.y.abs();

	// The angle follows the drag unless it's held to that of a true isometric view
	let angle = if lock_ratio { 30. } else { (height / (delta.x * 2.)).atan().to_degrees() };

	let mut translation = start;
	if center {
		let width = if lock_ratio {
			calculate_isometric_x_position(height / 9., 30_f64.to_radians(), 30_f64.to_radians())
		} else {
			delta.x
		};
		translation -= DVec2::new(width, delta.y) / 2.;
	} else if lock_ratio && delta.x < 0. {
		translation.x -= height;
	}
	if delta.y < 0. {
		translation.y -= height;
	}

	(translation, DVec2::splat(height) / 9., angle)
}

fn calculate_isometric_x_position(y_spacing: f64, rad_a: f64, rad_b: f64) -> f64 {
	let spacing_x = y_spacing / (rad_a.tan() + rad_b.tan());
	spacing_x * 9.
}
