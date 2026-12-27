use super::line_shape::generate_line;
use super::shape_utility::ShapeToolModifierKey;
use super::*;
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_document_node_type};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeTemplate};
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use glam::{DAffine2, DVec2};
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use std::collections::VecDeque;

#[derive(Default)]
pub struct Arrow;

impl Arrow {
	pub fn create_node(shaft_width: f64, head_width: f64, head_length: f64) -> NodeTemplate {
		let identifier = DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::arrow::IDENTIFIER);
		let node_type = resolve_document_node_type(&identifier).expect("Arrow node can't be found");
		node_type.node_template_input_override([
			None,
			Some(NodeInput::value(TaggedValue::DVec2(DVec2::ZERO), false)),  // arrow_to
			Some(NodeInput::value(TaggedValue::Number(shaft_width), false)), // shaft_width
			Some(NodeInput::value(TaggedValue::Number(head_width), false)),  // head_width
			Some(NodeInput::value(TaggedValue::Number(head_length), false)), // head_length
		])
	}

	pub fn update_shape(view: SnapView, snap_session: &mut SnapSession, layer: LayerNodeIdentifier, tool_data: &mut ShapeToolData, modifier: ShapeToolModifierKey, responses: &mut VecDeque<Message>) {
		let SnapView { document, input, .. } = view;
		let [center, snap_angle, lock_angle] = modifier;

		let [lock_angle, snap_angle, center] = [lock_angle, snap_angle, center].map(|key| input.keyboard.key(key));
		let start = tool_data.data.drag_start;
		let ends = generate_line(start, input.mouse.position, &mut tool_data.line_angle, snap_session, view, lock_angle, snap_angle, center);
		Self::set_ends(layer, ends, document, responses);
	}

	/// Moves the ends of the layer's arrow to those in document space, unless they'd meet or it's inside something squashed flat.
	pub fn set_ends(layer: LayerNodeIdentifier, [start, end]: [DVec2; 2], document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let arrow_to = end - start;
		if arrow_to.length() < 1e-6 {
			return;
		}

		let Some(node_id) = graph_modification_utils::get_arrow_id(layer, &document.network_interface) else {
			return;
		};
		let Some(scope) = document.metadata().document_to_parent(layer) else { return };

		responses.add(NodeGraphMessage::SetInput {
			input_connector: InputConnector::node(node_id, graphene_std::vector::generator_nodes::arrow::ArrowToInput),
			input: NodeInput::value(TaggedValue::DVec2(arrow_to), false),
		});
		responses.add(GraphOperationMessage::TransformSet {
			layer,
			transform: DAffine2::from_translation(start),
			transform_in: TransformIn::Scope { scope },
			skip_rerender: false,
		});

		responses.add(NodeGraphMessage::RunDocumentGraph);
	}
}
