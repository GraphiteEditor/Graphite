use super::shape_utility::{ShapeToolModifierKey, drawn_flipped};
use super::*;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_document_node_type};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeTemplate};
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::shapes::shape_utility::{extract_star_parameters, star_points};
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use crate::messages::tool::tool_messages::tool_prelude::*;
use core::f64;
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use std::collections::VecDeque;

/// The inner radius of a star being drawn, as a fraction of its outer radius.
const INNER_RADIUS_WHILE_DRAWING: f64 = 0.5;

#[derive(Default)]
pub struct Star;

impl Star {
	pub fn create_node(vertices: u32) -> NodeTemplate {
		let identifier = DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::star::IDENTIFIER);
		let node_type = resolve_document_node_type(&identifier).expect("Star node can't be found");
		node_type.node_template_input_override([
			None,
			Some(NodeInput::value(TaggedValue::Integer(vertices as i64), false)),
			Some(NodeInput::value(TaggedValue::Number(0.5), false)),
			Some(NodeInput::value(TaggedValue::Number(0.25), false)),
		])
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

		let sides = extract_star_parameters(Some(layer), document).map(|(sides, _, _)| sides);
		let flipped = sides.is_some_and(|sides| drawn_flipped(sides, shape_tool_data.data.viewport_drag_start(document), view.input.mouse.position));
		let points: Vec<DVec2> = sides
			.map(|sides| star_points(sides, INNER_RADIUS_WHILE_DRAWING))
			.unwrap_or_default()
			.into_iter()
			.map(|point| if flipped { -point } else { point })
			.collect();

		if let Some([start, end]) = shape_tool_data.data.calculate_points(snap_session, view, center, lock_ratio, &points) {
			// TODO: We need to determine how to allow the polygon node to make irregular shapes
			let (radius, aspect) = radius_and_aspect((start - end).abs());
			let radius = radius / viewport_zoom(document);
			let radius = if flipped { -radius } else { radius };

			let Some(node_id) = graph_modification_utils::get_star_id(layer, &document.network_interface) else {
				return;
			};

			responses.add(NodeGraphMessage::SetInput {
				input_connector: InputConnector::node(node_id, graphene_std::vector::generator_nodes::star::Radius1Input),
				input: NodeInput::value(TaggedValue::Number(radius), false),
			});

			responses.add(NodeGraphMessage::SetInput {
				input_connector: InputConnector::node(node_id, graphene_std::vector::generator_nodes::star::Radius2Input),
				input: NodeInput::value(TaggedValue::Number(radius * INNER_RADIUS_WHILE_DRAWING), false),
			});

			responses.add(window_aligned_transform_set(document, layer, start.midpoint(end), aspect));
		}
	}
}
