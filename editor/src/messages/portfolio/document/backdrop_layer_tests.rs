//! Background Blur and Blend If as layers of a stack, which take the stack below them as what lies beneath their content.

use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::test_utils::test_prelude::*;
use graph_craft::document::NodeInput;
use graphene_std::ProtoNodeIdentifier;
use graphene_std::blend_if::blend_if;
use graphene_std::blending_nodes::backdrop::background_blur;
use graphene_std::vector::generator_nodes::rectangle;

/// A document with a blue rectangle filling (50, 50) to (130, 130), and above it a layer of the `node` holding a rectangle of its own as its content.
/// Returns the rectangle's layer and the node's.
async fn layer_over_a_rectangle(editor: &mut EditorTestUtils, node: ProtoNodeIdentifier) -> (LayerNodeIdentifier, LayerNodeIdentifier) {
	editor.new_document().await;

	let blue = Color::from_rgbaf32_unchecked(0., 0., 1., 1.);
	editor.select_primary_color(blue).await;
	editor.select_secondary_color(blue).await;
	editor.draw_rect(50., 50., 130., 130.).await;
	let rectangle_layer = editor.get_selected_layer().await.expect("the rectangle is selected");

	// The node is made as a layer, which goes on top of the stack
	let node_id = editor.create_node_by_name_at(DefinitionIdentifier::ProtoNode(node), 0, -20).await;
	let network_interface = &mut editor.active_document_mut().network_interface;
	assert!(network_interface.is_layer(&node_id, &[]), "the node is made as a layer");
	let layer = LayerNodeIdentifier::new(node_id, network_interface);
	network_interface.move_layer_to_stack(layer, LayerNodeIdentifier::ROOT_PARENT, 0, &[]);

	// Its content is a rectangle made inside it, as for any layer
	let node_type = DefinitionIdentifier::ProtoNode(rectangle::IDENTIFIER);
	editor.handle_message(NodeGraphMessage::CreateNodeInLayerWithTransaction { node_type, layer }).await;

	(rectangle_layer, layer)
}

#[tokio::test]
async fn background_blur_and_blend_if_layers_take_the_stack_below_them_and_keep_its_layers() {
	for node in [background_blur::IDENTIFIER, blend_if::IDENTIFIER] {
		let mut editor = EditorTestUtils::create();
		let (rectangle_layer, layer) = layer_over_a_rectangle(&mut editor, node.clone()).await;

		// The Layers panel shows the node's layer above the rectangle's, as siblings in the stack
		let document = editor.active_document();
		let metadata = document.network_interface.document_metadata();
		let children: Vec<LayerNodeIdentifier> = LayerNodeIdentifier::ROOT_PARENT.children(metadata).collect();
		assert_eq!(children, [layer, rectangle_layer], "{node}: the layer lies above the rectangle in the Layers panel");

		// The stack below is the node's primary input, and its content is beside it
		let node_id = layer.to_node();
		let below = document.network_interface.input_from_connector(&InputConnector::node_at_index(node_id, 0), &[]);
		assert_eq!(below, Some(&NodeInput::node(rectangle_layer.to_node(), 0)), "{node}: the layer takes the rectangle below it");

		// What it renders keeps the rectangle's layer apart from its own, each with its own click targets
		editor.eval_graph_until_finished().await.expect("the graph evaluates");
		let metadata = editor.active_document().network_interface.document_metadata();
		let targets = |layer: LayerNodeIdentifier| metadata.click_targets(layer).map_or(0, |targets| targets.len());
		assert!(targets(rectangle_layer) > 0, "{node}: the rectangle below keeps its click targets");
		assert!(targets(layer) > 0, "{node}: the layer's content has click targets of its own");
	}
}
