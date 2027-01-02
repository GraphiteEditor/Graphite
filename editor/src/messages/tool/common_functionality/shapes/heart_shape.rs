use super::shape_utility::ShapeToolModifierKey;
use super::*;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::NodeTemplate;
use crate::messages::tool::common_functionality::shapes::shape_utility::extract_heart_parameters;
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use crate::messages::tool::tool_messages::tool_prelude::*;
use graphene_std::vector::algorithms::shapes::{HEART_SIZE, HeartProportions, heart_bezpath};
use graphene_std::vector::misc::point_to_dvec2;
use kurbo::ParamCurve;
use std::collections::VecDeque;

/// The anchors of a heart as offsets from the center of its box in units of half its size: the cleft, the right widest point, the tip, and the left widest point.
pub fn heart_points(proportions: &HeartProportions) -> Vec<DVec2> {
	heart_bezpath(proportions).segments().map(|segment| point_to_dvec2(segment.start()) / (HEART_SIZE / 2.)).collect()
}

#[derive(Default)]
pub struct Heart;

impl Heart {
	pub fn create_node() -> NodeTemplate {
		let node_type = resolve_proto_node_type(graphene_std::vector::generator_nodes::heart::IDENTIFIER).expect("Heart node can't be found");
		node_type.default_node_template()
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
		let [center, lock_ratio, _] = modifier;
		let points = extract_heart_parameters(layer, document).map(|proportions| heart_points(&proportions)).unwrap_or_default();

		if let Some([start, end]) = shape_tool_data.data.calculate_points(snap_session, view, center, lock_ratio, &points) {
			// The node draws the heart at a set size, which the transform scales to fill the box
			let scale = (start - end).abs() / viewport_zoom(document) / HEART_SIZE;
			responses.add(window_aligned_transform_set(document, layer, start.midpoint(end), scale));
		}
	}
}
