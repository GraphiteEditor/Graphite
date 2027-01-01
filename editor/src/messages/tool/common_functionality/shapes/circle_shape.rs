use crate::consts::DOUBLE_CLICK_ALLOWED_TRAVEL;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeTemplate};
use crate::messages::tool::common_functionality::gizmos::shape_gizmos::circle_arc_radius_handle::{RadiusHandle, RadiusHandleState};
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::resize::{viewport_zoom, window_aligned_transform_set};
use crate::messages::tool::common_functionality::shape_editor::ShapeState;
use crate::messages::tool::common_functionality::shapes::shape_utility::{ShapeGizmoHandler, ShapeToolModifierKey};
use crate::messages::tool::common_functionality::snap_session::{Kind, PointOptions, SnapSession, SnapView};
use crate::messages::tool::tool_messages::shape_tool::ShapeToolData;
use crate::messages::tool::tool_messages::tool_prelude::*;
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use snapping::{Candidate, CandidateKey};

#[derive(Clone, Debug, Default)]
pub struct CircleGizmoHandler {
	circle_radius_handle: RadiusHandle,
}

impl ShapeGizmoHandler for CircleGizmoHandler {
	fn is_any_gizmo_hovered(&self) -> bool {
		self.circle_radius_handle.hovered()
	}

	fn handle_state(&mut self, selected_circle_layer: LayerNodeIdentifier, mouse_position: DVec2, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		self.circle_radius_handle.handle_actions(selected_circle_layer, document, mouse_position, responses);
	}

	fn handle_click(&mut self) {
		if self.circle_radius_handle.hovered() {
			self.circle_radius_handle.update_state(RadiusHandleState::Dragging);
		}
	}

	fn handle_update(&mut self, drag_start: DVec2, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		if self.circle_radius_handle.is_dragging() {
			self.circle_radius_handle.update_inner_radius(view, snap_session, responses, drag_start);
		}
	}

	fn overlays(
		&self,
		document: &DocumentMessageHandler,
		_selected_circle_layer: Option<LayerNodeIdentifier>,
		_input: &InputPreprocessorMessageHandler,
		_shape_editor: &mut &mut ShapeState,
		_mouse_position: DVec2,
		overlay_context: &mut OverlayContext,
	) {
		self.circle_radius_handle.overlays(document, overlay_context);
	}

	fn dragging_overlays(
		&self,
		document: &DocumentMessageHandler,
		_input: &InputPreprocessorMessageHandler,
		_shape_editor: &mut &mut ShapeState,
		_mouse_position: DVec2,
		overlay_context: &mut OverlayContext,
	) {
		if self.circle_radius_handle.is_dragging() {
			self.circle_radius_handle.overlays(document, overlay_context);
		}
	}

	fn cleanup(&mut self) {
		self.circle_radius_handle.cleanup();
	}

	fn mouse_cursor_icon(&self) -> Option<MouseCursorIcon> {
		if self.circle_radius_handle.hovered() || self.circle_radius_handle.is_dragging() {
			return Some(MouseCursorIcon::EWResize);
		}

		None
	}
}

/// In viewport pixels, past which three points count as being in a line.
const MAX_CIRCUMSCRIBED_RADIUS: f64 = 100_000.;

pub fn clicks_same_point(a: DVec2, b: DVec2) -> bool {
	a.distance(b) <= DOUBLE_CLICK_ALLOWED_TRAVEL
}

/// The center and radius of the circle through three points, unless they are nearly in a line.
fn circumscribed_circle(a: DVec2, b: DVec2, c: DVec2) -> Option<(DVec2, f64)> {
	let (to_b, to_c) = (b - a, c - a);
	let to_center = (to_b.length_squared() * to_c.perp() - to_c.length_squared() * to_b.perp()) / (-2. * to_b.perp_dot(to_c));
	let radius = to_center.length();

	(radius <= MAX_CIRCUMSCRIBED_RADIUS).then_some((a + to_center, radius))
}

#[derive(Default)]
pub struct Circle;

impl Circle {
	pub fn create_node() -> NodeTemplate {
		let node_type = resolve_proto_node_type(graphene_std::vector::generator_nodes::circle::IDENTIFIER).expect("Circle can't be found");
		node_type.node_template_input_override([None, Some(NodeInput::value(TaggedValue::Number(0.), false))])
	}

	pub fn update_shape(
		view: SnapView,
		snap_session: &mut SnapSession,
		layer: LayerNodeIdentifier,
		shape_tool_data: &mut ShapeToolData,
		modifier: ShapeToolModifierKey,
		responses: &mut VecDeque<Message>,
	) {
		let document = view.document;
		let Some(node_id) = graph_modification_utils::get_circle_id(layer, &document.network_interface) else {
			return;
		};

		let to_viewport = document.metadata().document_to_viewport;
		let second = shape_tool_data.circle_second_point;

		let diameter_key = CandidateKey {
			kind: Kind::Diameter,
			feature: 0,
			identity: [0; 3],
		};
		let options = PointOptions {
			offered: second.map(|second| Candidate::spot(diameter_key, second)),
			..Default::default()
		};
		let pointer = snap_session.snap_point(view, to_viewport.inverse().transform_point2(view.input.mouse.position), options);

		let [first, pointer] = [shape_tool_data.data.drag_start, pointer].map(|point| to_viewport.transform_point2(point));
		let second = second.map(|second| to_viewport.transform_point2(second));

		let diameter_circle = |end: DVec2| Some((first.midpoint(end), first.distance(end) / 2.));
		let circle = match second {
			None if view.input.keyboard.key(modifier[0]) => diameter_circle(pointer),
			None => Some((first, first.distance(pointer))),
			Some(second) if clicks_same_point(second, pointer) => diameter_circle(second),
			Some(second) => circumscribed_circle(first, second, pointer),
		};
		let Some((center, radius)) = circle else { return };

		responses.add(NodeGraphMessage::SetInput {
			input_connector: InputConnector::node(node_id, graphene_std::vector::generator_nodes::circle::RadiusInput),
			input: NodeInput::value(TaggedValue::Number(radius / viewport_zoom(document)), false),
		});

		responses.add(window_aligned_transform_set(document, layer, center, DVec2::ONE));
	}
}

#[cfg(test)]
mod test_circle {
	use super::circumscribed_circle;
	use glam::DVec2;

	#[test]
	fn a_circumscribed_circle_passes_through_its_points_unless_they_are_in_a_line() {
		let points = [DVec2::new(3., 1.), DVec2::new(-2., 4.), DVec2::new(5., 7.)];
		let (center, radius) = circumscribed_circle(points[0], points[1], points[2]).expect("the points are not in a line");
		assert!(points.iter().all(|point| (point.distance(center) - radius).abs() < 1e-9));

		assert_eq!(circumscribed_circle(DVec2::ZERO, DVec2::ONE, DVec2::splat(3.)), None);
	}
}
