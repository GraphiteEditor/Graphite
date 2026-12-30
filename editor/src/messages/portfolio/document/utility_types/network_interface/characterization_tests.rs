use super::{
	ChainInsertionPoint, FlowType, InputConnector, LayerClickTargetTypes, NetworkConnectorKey, NodeLocator, NodeNetworkInterface, NodeNetworkTemplate, NodePersistentMetadata, NodePosition,
	NodeTemplate, NodeTemplateImplementation, NodeTypePersistentMetadata, OutputConnector, Previewing, RootNode, TransactionStatus,
};
use crate::consts::{GRID_SIZE, LAYER_INDENT_OFFSET, NODE_CHAIN_WIDTH, STACK_VERTICAL_GAP, WIRE_DRAG_NODE_EXPAND_DELAY_MILLISECONDS};
use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::node_graph::utility_types::{ContextMenuData, Direction};
use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;
use crate::messages::portfolio::history::utility_types::LineChange;
use crate::test_utils::test_prelude::*;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeImplementation, NodeInput};
use graph_layout::OnContact;
use graph_ui::wire::WireStyle;
use graphene_std::uuid::NodeId;

fn assert_invariants(editor: &EditorTestUtils, context: &str) {
	let violations = editor.active_document().network_interface.validate_invariants();
	assert!(violations.is_empty(), "Invariant violations {context}:\n{}", violations.join("\n"));
}

fn rectangle_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::rectangle::IDENTIFIER)
}

/// The graph the runtime compiles: the document network with its previews applied.
fn evaluated_network(network_interface: &NodeNetworkInterface) -> graph_craft::document::NodeNetwork {
	let mut network = network_interface.document_network().clone();
	crate::node_graph_executor::document_overlay(&network_interface.previewed_nodes(), &[]).prepare(&mut network);
	network
}

fn new_artboard_message(id: NodeId) -> GraphOperationMessage {
	GraphOperationMessage::NewArtboard {
		id,
		location: DVec2::ZERO,
		dimensions: DVec2::new(400., 300.),
		background: Color::WHITE,
		clip: false,
	}
}

#[tokio::test]
async fn invariants_hold_through_basic_editing_flow() {
	let mut editor = EditorTestUtils::create();

	editor.new_document().await;
	assert_invariants(&editor, "after opening a new document");

	editor.handle_message(new_artboard_message(NodeId::new())).await;
	assert_invariants(&editor, "after creating an artboard");

	let rectangle = editor.create_node_by_name(rectangle_definition()).await;
	assert_invariants(&editor, "after creating a node");

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![rectangle] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;
	assert_invariants(&editor, "after deleting the node");

	editor.handle_message(DocumentMessage::Undo).await;
	assert_invariants(&editor, "after undo");

	editor.handle_message(DocumentMessage::Redo).await;
	assert_invariants(&editor, "after redo");
}

#[tokio::test]
async fn deleting_a_node_with_children_prunes_them_from_the_selection() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let parent = editor.create_node_by_name(rectangle_definition()).await;
	let child = editor.create_node_by_name(rectangle_definition()).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	assert!(network_interface.number_of_inputs(&parent, &[]) >= 2, "Test needs a secondary input to wire the child into");

	// Wire the child into the parent's secondary input so it is a sole dependent, then select both and delete only the parent
	network_interface.set_input(&InputConnector::node_at_index(parent, 1), NodeInput::node(child, 0), &[]);
	network_interface.selected_nodes_mut(&[]).unwrap().set_selected_nodes(vec![parent, child]);
	network_interface.delete_nodes(vec![parent], true, &[]);

	assert!(network_interface.document_network().nodes.is_empty(), "Both the parent and its sole-dependent child should be deleted");
	let remaining_selection = network_interface.selected_nodes_mut(&[]).unwrap().selected_nodes().copied().collect::<Vec<_>>();
	assert!(remaining_selection.is_empty(), "Deleted children should be pruned from the selection, found {remaining_selection:?}");

	assert_invariants(&editor, "after deleting a node with children");
}

#[tokio::test]
async fn deleting_a_node_keeps_children_shared_with_other_nodes() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let parent = editor.create_node_by_name(rectangle_definition()).await;
	let sibling = editor.create_node_by_name(rectangle_definition()).await;
	let shared_child = editor.create_node_by_name(rectangle_definition()).await;

	let network_interface = &mut editor.active_document_mut().network_interface;

	// Wire the same child into the secondary inputs of both nodes, then delete only the parent along with its children
	network_interface.set_input(&InputConnector::node_at_index(parent, 1), NodeInput::node(shared_child, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(sibling, 1), NodeInput::node(shared_child, 0), &[]);
	network_interface.delete_nodes(vec![parent], true, &[]);

	let nodes = &network_interface.document_network().nodes;
	assert!(!nodes.contains_key(&parent), "The deleted node itself should be gone");
	assert!(nodes.contains_key(&shared_child), "A child shared with another node is not a sole dependent and should survive");
	assert!(nodes.contains_key(&sibling), "The unrelated sibling should survive");

	assert_invariants(&editor, "after deleting a node with a shared child");
}

#[tokio::test]
async fn cyclic_connection_is_rejected_without_side_effects() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let a = editor.create_node_by_name(rectangle_definition()).await;
	let b = editor.create_node_by_name(rectangle_definition()).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_input(&InputConnector::node_at_index(a, 1), NodeInput::node(b, 0), &[]);

	// Attempt to complete a cycle inside a transaction: the edit must be rejected without marking the transaction as modified
	network_interface.start_transaction();
	let input_before = network_interface.input_from_connector(&InputConnector::node_at_index(b, 1), &[]).cloned();
	network_interface.set_input(&InputConnector::node_at_index(b, 1), NodeInput::node(a, 0), &[]);

	let input_after = network_interface.input_from_connector(&InputConnector::node_at_index(b, 1), &[]).cloned();
	assert_eq!(input_before, input_after, "A rejected cyclic connection should leave the input unchanged");
	assert_eq!(
		network_interface.transaction_status(),
		TransactionStatus::Started,
		"A rejected cyclic connection should not mark the transaction as modified"
	);
	network_interface.finish_transaction();

	assert_invariants(&editor, "after rejecting a cyclic connection");
}

/// The check answers for the network with the proposed input substituted, so it has to see a loop that
/// closes through intermediate nodes rather than only one that connects two neighbors.
#[tokio::test]
async fn a_cycle_closing_through_a_chain_is_rejected() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let a = editor.create_node_by_name(rectangle_definition()).await;
	let b = editor.create_node_by_name(rectangle_definition()).await;
	let c = editor.create_node_by_name(rectangle_definition()).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_input(&InputConnector::node_at_index(a, 1), NodeInput::node(b, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(b, 1), NodeInput::node(c, 0), &[]);

	// `a` already reaches `c` through `b`, so feeding `a` back into `c` closes a three-node loop
	let input_before = network_interface.input_from_connector(&InputConnector::node_at_index(c, 1), &[]).cloned();
	network_interface.set_input(&InputConnector::node_at_index(c, 1), NodeInput::node(a, 0), &[]);

	let input_after = network_interface.input_from_connector(&InputConnector::node_at_index(c, 1), &[]).cloned();
	assert_eq!(input_before, input_after, "A cycle closing through an intermediate node should be rejected");

	assert_invariants(&editor, "after rejecting a chained cyclic connection");
}

/// An export is not something a node takes as input, so connecting one cannot close a loop and must
/// not be refused.
#[tokio::test]
async fn connecting_an_export_is_never_cyclic() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let node = editor.create_node_by_name(rectangle_definition()).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_input(&InputConnector::Export(0), NodeInput::node(node, 0), &[]);

	assert_eq!(
		network_interface.input_from_connector(&InputConnector::Export(0), &[]).cloned(),
		Some(NodeInput::node(node, 0)),
		"Connecting a node to the export should be accepted"
	);

	assert_invariants(&editor, "after connecting the export");
}

#[tokio::test]
async fn artboard_identity_is_independent_of_scene_connectivity() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	assert!(network_interface.is_artboard(&artboard, &[]));
	assert!(!network_interface.all_artboards().is_empty());

	// Disconnecting the artboard from the export keeps its identity but removes it from the scene's artboards
	network_interface.disconnect_input(&InputConnector::Export(0), &[]);
	assert!(network_interface.is_artboard(&artboard, &[]), "Artboard identity should survive disconnection");
	assert!(network_interface.all_artboards().is_empty(), "Disconnected artboards should not count as scene artboards");

	assert_invariants(&editor, "after disconnecting an artboard");
}

#[tokio::test]
async fn selection_history_is_not_serialized() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let node = editor.create_node_by_name(rectangle_definition()).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;

	let serialized = editor.active_document().serialize_document();
	assert!(!serialized.contains("selection_undo_history"), "Selection history should not be persisted into saved documents");
	assert!(!serialized.contains("selection_redo_history"), "Selection history should not be persisted into saved documents");
}

fn merge_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::Network("Merge".to_string())
}

#[tokio::test]
async fn layer_stacking_follows_wiring() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let upper = editor.create_node_by_name_at(merge_definition(), 20, 10).await;
	let lower = editor.create_node_by_name_at(merge_definition(), 20, 16).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&upper, &[], true);
	network_interface.set_to_node_or_layer(&lower, &[], true);
	assert!(network_interface.is_layer(&upper, &[]) && network_interface.is_layer(&lower, &[]));
	assert!(network_interface.is_absolute(&lower, &[]));

	// Wiring a layer into the bottom input of another layer converts it to stack positioning at its current visual spot
	let lower_position_before = network_interface.position(&lower, &[]).expect("Lower layer should have a position");
	network_interface.create_wire(&OutputConnector::primary_output(lower), &InputConnector::primary_input(upper), &[]);
	assert!(network_interface.is_stack(&lower, &[]), "A layer feeding the bottom of a layer should be stack positioned");
	let stacked_position = network_interface.position(&lower, &[]).expect("Stacked layer should have a position");
	assert_eq!(stacked_position.y, lower_position_before.y, "Stacking should preserve the layer's vertical position");

	// Disconnecting converts the layer back to absolute positioning without moving it
	network_interface.disconnect_input(&InputConnector::primary_input(upper), &[]);
	assert!(network_interface.is_absolute(&lower, &[]), "A disconnected stack layer should return to absolute positioning");
	assert_eq!(network_interface.position(&lower, &[]), Some(stacked_position), "Unstacking should not move the layer");

	assert_invariants(&editor, "after stacking and unstacking a layer");
}

#[tokio::test]
async fn a_dot_on_a_stack_wire_leaves_the_layer_beneath_it_where_it_was() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let upper = editor.create_node_by_name_at(merge_definition(), 20, 10).await;
	let lower = editor.create_node_by_name_at(merge_definition(), 20, 16).await;
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&upper, &[], true);
	network_interface.set_to_node_or_layer(&lower, &[], true);
	network_interface.create_wire(&OutputConnector::primary_output(lower), &InputConnector::primary_input(upper), &[]);
	assert!(network_interface.is_stack(&lower, &[]), "the lower layer should be stacked: fixture is wrong");
	assert!(network_interface.can_bend_wire_into(&InputConnector::primary_input(upper), &[]), "a stack wire should take a dot");
	let lower_position = network_interface.position(&lower, &[]);

	let dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: dot,
			input_connector: InputConnector::primary_input(upper),
			x: 22,
			y: 15,
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(feeding(&editor, upper), Some(OutputConnector::node(dot, 0)), "the dot should feed the upper layer");
	assert_eq!(feeding(&editor, dot), Some(OutputConnector::node(lower, 0)), "the lower layer should feed the dot");
	assert!(!network_interface.is_stack(&lower, &[]), "a layer feeding a dot rather than a layer is no longer stacked");
	assert_eq!(network_interface.position(&lower, &[]), lower_position, "the lower layer shouldn't move");
	assert_invariants(&editor, "after putting a dot on a stack wire");
}

#[tokio::test]
async fn chain_membership_follows_wiring() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let layer = editor.create_node_by_name_at(merge_definition(), 20, 10).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 15, 10).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&layer, &[], true);

	// A node wired into a layer's secondary input from the same row, within chain distance, joins the chain
	network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::layer_secondary_input(layer), &[]);
	assert!(
		network_interface.is_chain(&node, &[]),
		"A node feeding a layer's secondary input from chain range should become a chain node"
	);

	// Disconnecting breaks the chain and the node becomes absolute at its chain spot
	let chained_y = network_interface.position(&node, &[]).expect("Chained node should have a position").y;
	network_interface.disconnect_input(&InputConnector::layer_secondary_input(layer), &[]);
	assert!(!network_interface.is_chain(&node, &[]), "Disconnecting should break the chain");
	assert!(network_interface.is_absolute(&node, &[]));
	assert_eq!(network_interface.position(&node, &[]).map(|position| position.y), Some(chained_y));

	assert_invariants(&editor, "after forming and breaking a chain");
}

fn fill_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::fill::IDENTIFIER)
}

#[tokio::test]
async fn a_relative_node_stays_where_it_is_drawn_as_it_loses_its_readers() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let lower_reader = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	let upper_reader = editor.create_node_by_name_at(fill_definition(), 30, 4).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	for reader in [lower_reader, upper_reader] {
		network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::primary_input(reader), &[]);
	}
	let relative = NodeTypePersistentMetadata::Node(NodePersistentMetadata::new(NodePosition::Relative(IVec2::new(-7, 3))));
	network_interface.node_mut(NodeLocator::new(node, &[])).expect("the node exists").set_node_type(relative);

	assert_eq!(network_interface.position(&node, &[]), Some(IVec2::new(13, 7)));

	network_interface.disconnect_input(&InputConnector::primary_input(upper_reader), &[]);
	assert!(network_interface.is_relative(&node, &[]), "A node still read by another node should stay relative");
	assert_eq!(network_interface.position(&node, &[]), Some(IVec2::new(13, 7)));

	network_interface.disconnect_input(&InputConnector::primary_input(lower_reader), &[]);
	assert!(network_interface.is_absolute(&node, &[]), "A node losing its last reader should be pinned where it was drawn");
	assert_eq!(network_interface.position(&node, &[]), Some(IVec2::new(13, 7)));

	assert_invariants(&editor, "after a relative node loses its readers");
}

#[tokio::test]
async fn a_connected_node_stays_where_it_is_drawn_as_it_is_rewired() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let reader = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	let other_reader = editor.create_node_by_name_at(fill_definition(), 40, 30).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::primary_input(reader), &[]);
	assert!(network_interface.is_relative(&node, &[]), "A node gaining its first reader should become relative to it");
	assert_eq!(network_interface.position(&node, &[]), Some(IVec2::new(0, 0)));

	network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::primary_input(other_reader), &[]);
	network_interface.disconnect_input(&InputConnector::primary_input(reader), &[]);
	assert_eq!(network_interface.position(&node, &[]), Some(IVec2::new(0, 0)));

	assert_invariants(&editor, "after connecting and rewiring a relative node");
}

#[tokio::test]
async fn deleting_the_only_reader_of_a_relative_node_pins_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let reader = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 10, 10).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::primary_input(reader), &[]);
	network_interface.delete_nodes(vec![reader], false, &[]);
	assert!(network_interface.is_absolute(&node, &[]), "A node losing its last reader to a delete should be pinned");
	assert_eq!(network_interface.position(&node, &[]), Some(IVec2::new(10, 10)));
}

#[tokio::test]
async fn dragging_a_node_leaves_its_upstream_where_it_is_drawn() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let reader = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	let node = editor.create_node_by_name_at(fill_definition(), 10, 10).await;
	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 10).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::primary_input(reader), &[]);
	network_interface.create_wire(&OutputConnector::primary_output(source), &InputConnector::primary_input(node), &[]);
	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![reader]);

	network_interface.shift_selected_nodes(Direction::Down.offset(), &[]);
	assert_eq!(network_interface.position(&reader, &[]), Some(IVec2::new(20, 11)));
	assert_eq!(
		network_interface.position(&node, &[]),
		Some(IVec2::new(10, 10)),
		"The node read by the dragged one should stay where it was drawn"
	);
	assert_eq!(network_interface.position(&source, &[]), Some(IVec2::new(0, 10)), "Its upstream should stay too");

	assert_invariants(&editor, "after dragging a node");
}

#[tokio::test]
async fn moving_a_chain_node_out_of_its_chain_leaves_its_upstream_where_it_is_drawn() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, near, far, source, outside) = layer_with_chain(&mut editor).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	assert!(network_interface.is_chain(&near, &[]) && network_interface.is_chain(&far, &[]), "fixture is wrong");
	let [far_before, source_before, outside_before] = [far, source, outside].map(|node_id| network_interface.position(&node_id, &[]).expect("every node has a position"));

	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![near]);
	network_interface.shift_selected_nodes(Direction::Down.offset(), &[]);
	network_interface.shift_selected_nodes(Direction::Down.offset(), &[]);

	assert!(!network_interface.is_chain(&near, &[]) && !network_interface.is_chain(&far, &[]));
	for (node_id, before) in [(far, far_before), (source, source_before), (outside, outside_before)] {
		assert_eq!(
			network_interface.position(&node_id, &[]),
			Some(before),
			"Node {node_id} upstream of the moved node should stay where it was drawn"
		);
	}

	network_interface.shift_selected_nodes(Direction::Up.offset(), &[]);
	network_interface.shift_selected_nodes(Direction::Up.offset(), &[]);
	assert!(
		network_interface.is_chain(&near, &[]) && network_interface.is_chain(&far, &[]),
		"Moving the node back should restore the whole chain"
	);

	assert_invariants(&editor, "after moving a chain node out of its chain and back");
}

#[tokio::test]
async fn nudging_the_end_of_a_chain_sideways_snaps_it_back_into_the_chain() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, near, far, source, _) = layer_with_chain(&mut editor).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	assert!(network_interface.is_chain(&source, &[]), "fixture is wrong");
	let source_before = network_interface.position(&source, &[]).expect("every node has a position");

	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![source]);
	for direction in [Direction::Left, Direction::Right] {
		network_interface.shift_selected_nodes(direction.offset(), &[]);

		assert_eq!(
			network_interface.position(&source, &[]),
			Some(source_before),
			"Nudging {direction:?} should snap the node back into the chain"
		);
		assert!(network_interface.is_chain(&source, &[]));
	}
	assert!(
		network_interface.is_chain(&near, &[]) && network_interface.is_chain(&far, &[]),
		"The rest of the chain should stay whole"
	);
}

#[tokio::test]
async fn a_chain_node_dropped_off_its_spot_snaps_back_with_the_chain_behind_it_without_moving_anything_else() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, near, far, source, outside) = layer_with_chain(&mut editor).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let nodes = [near, far, source, outside];
	let before = nodes.map(|node_id| network_interface.position(&node_id, &[]).expect("every node has a position"));

	// Past the two cells of slack the node behind it has, but still where the dragged node snaps back into the chain
	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![near]);
	network_interface.shift_selected_nodes(IVec2::new(4, 0), &[]);

	for (node_id, before) in nodes.into_iter().zip(before) {
		assert_eq!(network_interface.position(&node_id, &[]), Some(before), "Node {node_id} should be where it was before the drag");
	}
	assert!(network_interface.is_chain(&near, &[]) && network_interface.is_chain(&far, &[]) && network_interface.is_chain(&source, &[]));

	assert_invariants(&editor, "after dropping a chain node off its spot");
}

/// Builds a layer fed by the chain `near <- far <- source` (a generator fixed at the upstream end), with an outside node also wired into the near node's second input.
async fn layer_with_chain(editor: &mut EditorTestUtils) -> (NodeId, NodeId, NodeId, NodeId, NodeId) {
	let layer = editor.create_node_by_name_at(merge_definition(), 30, 10).await;
	let near = editor.create_node_by_name_at(fill_definition(), 23, 10).await;
	let far = editor.create_node_by_name_at(fill_definition(), 16, 10).await;
	let source = editor.create_node_by_name_at(rectangle_definition(), 9, 10).await;
	let outside = editor.create_node_by_name_at(rectangle_definition(), 16, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&layer, &[], true);
	network_interface.create_wire(&OutputConnector::primary_output(near), &InputConnector::layer_secondary_input(layer), &[]);
	network_interface.create_wire(&OutputConnector::primary_output(far), &InputConnector::primary_input(near), &[]);
	network_interface.create_wire(&OutputConnector::primary_output(source), &InputConnector::primary_input(far), &[]);
	network_interface.create_wire(&OutputConnector::primary_output(outside), &InputConnector::node_at_index(near, 1), &[]);

	(layer, near, far, source, outside)
}

/// The layer from `layer_with_chain` placed in an artboard, making it part of the layer structure that the Layers panel and clipboard act on.
async fn layer_with_chain_in_artboard(editor: &mut EditorTestUtils) -> (NodeId, NodeId, NodeId, NodeId, NodeId) {
	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let nodes = layer_with_chain(editor).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(nodes.0, network_interface), artboard_layer, 0, &[]);

	nodes
}

fn chain_of(network_interface: &NodeNetworkInterface, layer: NodeId) -> Vec<NodeId> {
	network_interface.upstream_flow_back_from_nodes(vec![layer], &[], FlowType::HorizontalFlow).skip(1).collect()
}

#[tokio::test]
async fn reordering_chain_nodes_keeps_the_source_at_the_upstream_end() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, _) = layer_with_chain(&mut editor).await;

	// Gap 2 is upstream of both reorderable nodes, beside the fixed source
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.reorder_chain_nodes(&[near], 2, &[]);
	assert_eq!(chain_of(network_interface, layer), vec![far, near, source]);

	assert_invariants(&editor, "after reordering a chain node");
}

#[tokio::test]
async fn duplicating_chain_nodes_inserts_copies_that_keep_their_other_wires() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, outside) = layer_with_chain(&mut editor).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.duplicate_chain_nodes(&[near], Some((layer, 2)), &[]);

	let chain = chain_of(network_interface, layer);
	assert_eq!(chain.len(), 4, "The copy should join the chain");
	assert_eq!(
		(chain[0], chain[1], chain[3]),
		(near, far, source),
		"The originals should keep their places, with the source still at the end"
	);

	let copy = chain[2];
	assert!(network_interface.is_chain(&copy, &[]), "The copy should be positioned as a chain node");
	assert_eq!(
		network_interface.input_from_connector(&InputConnector::node_at_index(copy, 1), &[]),
		Some(&NodeInput::node(outside, 0)),
		"The copy should keep its original's other wires"
	);

	assert_invariants(&editor, "after duplicating a chain node");
}

#[tokio::test]
async fn duplicating_chain_nodes_in_place_one_at_a_time_interleaves_the_copies() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, _) = layer_with_chain(&mut editor).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let near_copy = network_interface.duplicate_chain_nodes(&[near], None, &[]);
	let far_copy = network_interface.duplicate_chain_nodes(&[far], None, &[]);
	assert_eq!((near_copy.len(), far_copy.len()), (1, 1));

	// Each copy lands just downstream of its own original
	assert_eq!(chain_of(network_interface, layer), vec![near_copy[0], near, far_copy[0], far, source]);

	assert_invariants(&editor, "after duplicating chain nodes in place");
}

#[tokio::test]
async fn pasting_a_chain_node_at_another_layers_chain_end_keeps_only_wires_that_exist() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, near, _, _, outside) = layer_with_chain(&mut editor).await;
	let other_layer = editor.create_node_by_name_at(merge_definition(), 30, 30).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&other_layer, &[], true);
	let copy = network_interface.copy_chain_node(&near, &[]).expect("The chain node should be copyable");

	// Pasted while the outside node exists, the copy stays wired to it
	let pasted = network_interface.paste_into_chain(ChainInsertionPoint::BesideLayer(other_layer), vec![copy.clone()], &[]);
	assert_eq!(chain_of(network_interface, other_layer), pasted, "The copy should form the other layer's chain");
	assert_eq!(
		network_interface.input_from_connector(&InputConnector::node_at_index(pasted[0], 1), &[]),
		Some(&NodeInput::node(outside, 0))
	);

	// Pasted where the outside node is missing, the copy takes the value it had
	network_interface.delete_nodes(vec![outside], false, &[]);
	let pasted_again = network_interface.paste_into_chain(ChainInsertionPoint::BesideLayer(other_layer), vec![copy], &[]);
	assert_eq!(
		chain_of(network_interface, other_layer),
		vec![pasted_again[0], pasted[0]],
		"Pasting at the chain's end should go beside the layer"
	);
	assert!(
		matches!(
			network_interface.input_from_connector(&InputConnector::node_at_index(pasted_again[0], 1), &[]),
			Some(NodeInput::Value { .. })
		),
		"A wire to a missing node should become its fallback value"
	);

	assert_invariants(&editor, "after pasting chain nodes");
}

#[tokio::test]
async fn cutting_a_chain_node_and_pasting_it_back_keeps_its_wires() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, outside) = layer_with_chain_in_artboard(&mut editor).await;

	// Cutting removes just the node, keeping the node that fed its second input
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![near] }).await;
	let clipboard = editor
		.copy_to_clipboard(ClipboardMessage::CutLayers)
		.await
		.expect("Cutting a chain node should write it to the clipboard");
	let network_interface = &editor.active_document().network_interface;
	assert_eq!(chain_of(network_interface, layer), vec![far, source], "Cutting should close the chain around the node");
	assert!(network_interface.document_node(&outside, &[]).is_some(), "Cutting should keep what fed the node's other inputs");

	// Pasting with the layer selected puts the node back beside the layer, wired as before
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer] }).await;
	editor.paste_from_clipboard(clipboard).await;
	let network_interface = &editor.active_document().network_interface;
	let chain = chain_of(network_interface, layer);
	assert_eq!(chain.len(), 3, "The pasted node should join the chain");
	assert_eq!(chain[1..], [far, source], "The pasted node should go beside the layer");
	assert_eq!(
		network_interface.input_from_connector(&InputConnector::node_at_index(chain[0], 1), &[]),
		Some(&NodeInput::node(outside, 0)),
		"The pasted node should be wired to what fed it before"
	);
	assert_eq!(
		network_interface.selected_nodes().selected_nodes().copied().collect::<Vec<_>>(),
		vec![chain[0]],
		"The pasted node should be selected"
	);

	assert_invariants(&editor, "after cutting and pasting a chain node");
}

#[tokio::test]
async fn pasted_chain_nodes_go_beside_their_originals_or_pair_with_a_new_selection() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, _) = layer_with_chain_in_artboard(&mut editor).await;
	let copy = editor.active_document().network_interface.copy_chain_node(&near, &[]).expect("The chain node should be copyable");

	// Over the same selection that was copied, the copy goes beside its original
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![near] }).await;
	editor.handle_message(DocumentMessage::PasteChainNodes { copies: vec![copy.clone()] }).await;
	let chain = chain_of(&editor.active_document().network_interface, layer);
	let first_copy = chain[0];
	assert_eq!(chain, vec![first_copy, near, far, source], "The copy should go beside the node it was copied from");

	// Over a different selection of the same size, the copy pairs with that node instead
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![far] }).await;
	editor.handle_message(DocumentMessage::PasteChainNodes { copies: vec![copy] }).await;
	let chain = chain_of(&editor.active_document().network_interface, layer);
	let second_copy = chain[2];
	assert_eq!(chain, vec![first_copy, near, second_copy, far, source], "The copy should go beside the newly selected node");
	assert_eq!(
		editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect::<Vec<_>>(),
		vec![second_copy],
		"The pasted copy should become the selection"
	);

	assert_invariants(&editor, "after pasting chain nodes over a selection");
}

#[tokio::test]
async fn moving_a_chain_node_to_another_layer_closes_the_gap_it_leaves() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, _) = layer_with_chain(&mut editor).await;
	let other_layer = editor.create_node_by_name_at(merge_definition(), 30, 30).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&other_layer, &[], true);
	network_interface.move_chain_nodes(&[near], other_layer, 0, &[]);

	assert_eq!(chain_of(network_interface, layer), vec![far, source], "The source chain should close up around the moved node");
	assert_eq!(chain_of(network_interface, other_layer), vec![near], "The moved node should form the other layer's chain");

	assert_invariants(&editor, "after moving a chain node between layers");
}

#[tokio::test]
async fn a_chain_node_reading_from_a_layer_joins_its_chain_only_as_an_unwired_copy() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, _) = layer_with_chain(&mut editor).await;
	let other_layer = editor.create_node_by_name_at(merge_definition(), 30, 30).await;

	// The other layer feeds the near node's second input, so its chain taking the near node with that wire would close a cycle
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&other_layer, &[], true);
	network_interface.create_wire(&OutputConnector::primary_output(other_layer), &InputConnector::node_at_index(near, 1), &[]);

	network_interface.move_chain_nodes(&[near], other_layer, 0, &[]);
	assert_eq!(chain_of(network_interface, layer), vec![near, far, source], "A refused move should leave the node in its own chain");
	assert!(chain_of(network_interface, other_layer).is_empty(), "A refused move should leave the other chain as it was");

	let copies = network_interface.duplicate_chain_nodes(&[near], Some((other_layer, 0)), &[]);
	assert_eq!(chain_of(network_interface, other_layer), copies, "The copy should join the other chain");
	assert!(
		matches!(network_interface.input_from_connector(&InputConnector::node_at_index(copies[0], 1), &[]), Some(NodeInput::Value { .. })),
		"The copy's wire from the layer it joined should fall back to a value"
	);

	assert_invariants(&editor, "after chain edits that would close a cycle");
}

#[tokio::test]
async fn duplicating_a_mixed_graph_selection_stacks_the_layers_and_offsets_the_other_nodes() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let (layer, near, _, _, _) = layer_with_chain(&mut editor).await;
	let loose = editor.create_node_by_name_at(rectangle_definition(), 40, 40).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(layer, network_interface), artboard_layer, 0, &[]);

	// The selected chain node comes along with its layer's copy, so only the loose node gets an offset copy of its own
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer, near, loose] }).await;
	editor.handle_message(NodeGraphMessage::DuplicateSelectedNodes).await;

	let network_interface = &editor.active_document().network_interface;
	let children = artboard_layer.children(network_interface.document_metadata()).map(|child| child.to_node()).collect::<Vec<_>>();
	assert_eq!(children.len(), 2, "The layer's copy should join the stack beside it");
	let layer_copy = *children.iter().find(|child| **child != layer).unwrap();
	assert_eq!(chain_of(network_interface, layer_copy).len(), 3, "The layer's copy should bring its own chain");

	let selected = network_interface.selected_nodes().selected_nodes().copied().collect::<Vec<_>>();
	assert_eq!(selected.len(), 2, "Only the layer's copy and the loose node's copy should be selected");
	assert!(selected.contains(&layer_copy), "The layer's copy should be selected");
	let loose_copy = *selected.iter().find(|node| **node != layer_copy).unwrap();
	assert_eq!(
		network_interface.position(&loose_copy, &[]),
		network_interface.position(&loose, &[]).map(|position| position + IVec2::new(2, 2))
	);

	assert_invariants(&editor, "after duplicating a mixed selection of layers and nodes");
}

/// A generator feeding three nodes in a row through their primary inputs, outside any layer.
async fn floating_flow(editor: &mut EditorTestUtils) -> (NodeId, NodeId, NodeId, NodeId) {
	let generator = editor.create_node_by_name_at(rectangle_definition(), 0, 40).await;
	let first = editor.create_node_by_name_at(fill_definition(), 7, 40).await;
	let middle = editor.create_node_by_name_at(fill_definition(), 14, 40).await;
	let last = editor.create_node_by_name_at(fill_definition(), 21, 40).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.create_wire(&OutputConnector::primary_output(generator), &InputConnector::primary_input(first), &[]);
	network_interface.create_wire(&OutputConnector::primary_output(first), &InputConnector::primary_input(middle), &[]);
	network_interface.create_wire(&OutputConnector::primary_output(middle), &InputConnector::primary_input(last), &[]);

	(generator, first, middle, last)
}

async fn duplicate_selection(editor: &mut EditorTestUtils, nodes: Vec<NodeId>) -> Vec<NodeId> {
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;
	editor.handle_message(DocumentMessage::DuplicateSelectedLayers).await;
	editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect()
}

fn primary_input_of(network_interface: &NodeNetworkInterface, node_id: NodeId) -> Option<NodeInput> {
	network_interface.input_from_connector(&InputConnector::primary_input(node_id), &[]).cloned()
}

#[tokio::test]
async fn duplicating_a_node_inside_a_flow_puts_its_copy_right_after_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, middle, last) = floating_flow(&mut editor).await;

	let copies = duplicate_selection(&mut editor, vec![middle]).await;
	assert_eq!(copies.len(), 1, "The copy should become the selection");

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		primary_input_of(network_interface, copies[0]),
		Some(NodeInput::node(middle, 0)),
		"The copy should be fed by the original"
	);
	assert_eq!(
		primary_input_of(network_interface, last),
		Some(NodeInput::node(copies[0], 0)),
		"The copy should feed what the original fed"
	);

	assert_invariants(&editor, "after duplicating a node inside a flow");
}

#[tokio::test]
async fn duplicating_the_end_of_a_flow_extends_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, _, last) = floating_flow(&mut editor).await;

	let copies = duplicate_selection(&mut editor, vec![last]).await;
	assert_eq!(copies.len(), 1, "The copy should become the selection");
	assert_eq!(
		primary_input_of(&editor.active_document().network_interface, copies[0]),
		Some(NodeInput::node(last, 0)),
		"The copy should extend the flow from the original"
	);

	assert_invariants(&editor, "after duplicating the end of a flow");
}

#[tokio::test]
async fn duplicating_a_solo_node_or_a_generator_makes_an_offset_copy_outside_the_flow() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (generator, first, _, _) = floating_flow(&mut editor).await;
	let solo = editor.create_node_by_name_at(fill_definition(), 0, 60).await;

	let copies = duplicate_selection(&mut editor, vec![generator, solo]).await;
	assert_eq!(copies.len(), 2, "Both copies should become the selection");

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		primary_input_of(network_interface, first),
		Some(NodeInput::node(generator, 0)),
		"The generator should still feed the flow"
	);
	for copy in copies {
		let original = if network_interface.reference(&copy, &[]) == network_interface.reference(&generator, &[]) {
			generator
		} else {
			solo
		};
		assert_eq!(
			network_interface.position(&copy, &[]),
			network_interface.position(&original, &[]).map(|position| position + IVec2::new(2, 2)),
			"A copy outside the flow should sit offset from its original"
		);
		assert!(
			!matches!(primary_input_of(network_interface, copy), Some(NodeInput::Node { .. })),
			"A copy outside the flow should not be wired into it"
		);
	}

	assert_invariants(&editor, "after duplicating nodes outside any flow");
}

#[tokio::test]
async fn duplicating_a_floating_layer_in_a_stack_puts_its_copy_above_it_with_its_content() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, _, _, _, _) = layer_with_chain(&mut editor).await;
	let layer_above = editor.create_node_by_name_at(merge_definition(), 30, 0).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&layer_above, &[], true);
	network_interface.create_wire(&OutputConnector::primary_output(layer), &InputConnector::primary_input(layer_above), &[]);

	let copies = duplicate_selection(&mut editor, vec![layer]).await;
	assert_eq!(copies.len(), 1, "The copy should become the selection");

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.is_layer(&copies[0], &[]), "The copy should be a layer");
	assert_eq!(
		primary_input_of(network_interface, copies[0]),
		Some(NodeInput::node(layer, 0)),
		"The copy should be stacked on the original"
	);
	assert_eq!(
		primary_input_of(network_interface, layer_above),
		Some(NodeInput::node(copies[0], 0)),
		"The layer above should now be stacked on the copy"
	);
	assert_eq!(chain_of(network_interface, copies[0]).len(), 3, "The copy should bring a copy of the layer's chain");

	assert_invariants(&editor, "after duplicating a floating layer in a stack");
}

#[tokio::test]
async fn duplicating_a_solo_floating_layer_makes_an_offset_copy_with_its_content() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, _, _, _, _) = layer_with_chain(&mut editor).await;

	let copies = duplicate_selection(&mut editor, vec![layer]).await;
	assert_eq!(copies.len(), 1, "The copy should become the selection");

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.is_layer(&copies[0], &[]), "The copy should be a layer");
	assert_eq!(chain_of(network_interface, copies[0]).len(), 3, "The copy should bring a copy of the layer's chain");
	assert_eq!(
		network_interface.position(&copies[0], &[]),
		network_interface.position(&layer, &[]).map(|position| position + IVec2::new(2, 2)),
		"The copy should sit offset from the original"
	);

	assert_invariants(&editor, "after duplicating a solo floating layer");
}

async fn copy_in_graph(editor: &mut EditorTestUtils, nodes: Vec<NodeId>) -> DataTransfer {
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;
	editor.copy_to_clipboard(NodeGraphMessage::Copy).await.expect("Copying nodes should write them to the clipboard")
}

async fn paste(editor: &mut EditorTestUtils, clipboard: DataTransfer) -> Vec<NodeId> {
	editor.paste_from_clipboard(clipboard).await;
	editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect()
}

#[tokio::test]
async fn pasting_graph_nodes_over_their_copied_selection_duplicates_them_into_the_flow() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, middle, last) = floating_flow(&mut editor).await;

	let clipboard = copy_in_graph(&mut editor, vec![middle]).await;
	let pasted = paste(&mut editor, clipboard).await;
	assert_eq!(pasted.len(), 1, "The pasted copy should become the selection");

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		primary_input_of(network_interface, pasted[0]),
		Some(NodeInput::node(middle, 0)),
		"The copy should be fed by the original"
	);
	assert_eq!(
		primary_input_of(network_interface, last),
		Some(NodeInput::node(pasted[0], 0)),
		"The copy should feed what the original fed"
	);

	assert_invariants(&editor, "after pasting graph nodes over their copied selection");
}

#[tokio::test]
async fn pasting_graph_nodes_over_an_empty_selection_puts_loose_copies_in_the_graph() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, middle, last) = floating_flow(&mut editor).await;

	let clipboard = copy_in_graph(&mut editor, vec![middle]).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() }).await;
	let pasted = paste(&mut editor, clipboard).await;
	assert_eq!(pasted.len(), 1, "The pasted copy should become the selection");

	let document = editor.active_document();
	assert!(
		!matches!(primary_input_of(&document.network_interface, pasted[0]), Some(NodeInput::Node { .. })),
		"The pasted copy should be outside any flow"
	);
	assert_eq!(
		primary_input_of(&document.network_interface, last),
		Some(NodeInput::node(middle, 0)),
		"The flow should be left as it was"
	);
	assert!(document.graph_view_overlay_open(), "The graph should open to show the pasted copy");

	assert_invariants(&editor, "after pasting graph nodes over an empty selection");
}

#[tokio::test]
async fn pasting_chain_nodes_over_an_empty_selection_puts_loose_copies_in_the_graph() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, far, source, _) = layer_with_chain_in_artboard(&mut editor).await;
	let copy = editor.active_document().network_interface.copy_chain_node(&near, &[]).expect("The chain node should be copyable");

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() }).await;
	editor.handle_message(DocumentMessage::PasteChainNodes { copies: vec![copy] }).await;

	let document = editor.active_document();
	let pasted = document.network_interface.selected_nodes().selected_nodes().copied().collect::<Vec<_>>();
	assert_eq!(pasted.len(), 1, "The pasted copy should become the selection");
	assert!(
		!matches!(primary_input_of(&document.network_interface, pasted[0]), Some(NodeInput::Node { .. })),
		"The pasted copy should be outside any flow"
	);
	assert_eq!(chain_of(&document.network_interface, layer), vec![near, far, source], "The chain should be left as it was");
	assert!(document.graph_view_overlay_open(), "The graph should open to show the pasted copy");

	assert_invariants(&editor, "after pasting chain nodes over an empty selection");
}

#[tokio::test]
async fn a_copied_layer_pastes_the_same_whether_copied_in_the_graph_or_not() {
	for copied_in_graph in [false, true] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _, _, _, _) = layer_with_chain_in_artboard(&mut editor).await;

		editor.handle_message(DocumentMessage::GraphViewOverlay { open: copied_in_graph }).await;
		let clipboard = copy_in_graph(&mut editor, vec![layer]).await;
		editor.handle_message(DocumentMessage::GraphViewOverlay { open: false }).await;
		let pasted = paste(&mut editor, clipboard).await;
		assert_eq!(pasted.len(), 1, "Only the pasted layer should be selected (copied in the graph: {copied_in_graph})");

		// The copy goes on top of the stack its original is in, bringing its chain along
		let network_interface = &editor.active_document().network_interface;
		let metadata = network_interface.document_metadata();
		let parent = LayerNodeIdentifier::new(layer, network_interface).parent(metadata);
		assert!(parent.is_some(), "The original layer should be in the layer structure");
		assert_eq!(
			parent.and_then(|parent| parent.children(metadata).next()).map(|child| child.to_node()),
			Some(pasted[0]),
			"The pasted layer should go on top of the stack (copied in the graph: {copied_in_graph})"
		);
		assert_eq!(
			chain_of(network_interface, pasted[0]).len(),
			3,
			"The pasted layer should bring its chain (copied in the graph: {copied_in_graph})"
		);

		assert_invariants(&editor, "after pasting a copied layer");
	}
}

#[tokio::test]
async fn move_layer_to_stack_builds_the_layer_stack() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;

	let first = editor.create_node_by_name_at(merge_definition(), 0, 30).await;
	let second = editor.create_node_by_name_at(merge_definition(), 0, 40).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&first, &[], true);
	network_interface.set_to_node_or_layer(&second, &[], true);

	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	let first_layer = LayerNodeIdentifier::new(first, network_interface);
	let second_layer = LayerNodeIdentifier::new(second, network_interface);

	network_interface.move_layer_to_stack(first_layer, artboard_layer, 0, &[]);
	let children = artboard_layer.children(network_interface.document_metadata()).collect::<Vec<_>>();
	assert_eq!(children, vec![first_layer], "The first moved layer should become the artboard's only child");

	network_interface.move_layer_to_stack(second_layer, artboard_layer, 1, &[]);
	let children = artboard_layer.children(network_interface.document_metadata()).collect::<Vec<_>>();
	assert_eq!(children, vec![first_layer, second_layer], "The second layer should be inserted below the first");
	assert!(network_interface.is_stack(&second, &[]), "A layer below a sibling should be stack positioned");

	assert_invariants(&editor, "after moving two layers into an artboard");
}

#[tokio::test]
async fn moving_a_closed_up_layer_up_closes_up_the_stack_above_it_and_then_moves_all_of_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;

	let first = editor.create_node_by_name_at(merge_definition(), 0, 30).await;
	let second = editor.create_node_by_name_at(merge_definition(), 0, 40).await;
	let third = editor.create_node_by_name_at(merge_definition(), 0, 50).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	for (insert_index, layer) in [first, second, third].into_iter().enumerate() {
		network_interface.set_to_node_or_layer(&layer, &[], true);
		network_interface.move_layer_to_stack(LayerNodeIdentifier::new(layer, network_interface), artboard_layer, insert_index, &[]);
	}

	network_interface.shift_node(&first, IVec2::new(0, 2), &[]);
	network_interface.shift_node(&second, IVec2::new(0, 2), &[]);
	let positions = |network_interface: &NodeNetworkInterface| [first, second, third].map(|layer| network_interface.position(&layer, &[]).expect("every layer is drawn"));
	let [first_start, second_start, third_start] = positions(network_interface);
	assert_eq!(third_start.y - second_start.y, STACK_VERTICAL_GAP, "fixture is wrong");
	assert_eq!(second_start.y - first_start.y, STACK_VERTICAL_GAP + 2, "fixture is wrong");

	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![third]);
	let moved_up = |rows: i32, position: IVec2| position - IVec2::new(0, rows);

	for rows in 1..=2 {
		network_interface.shift_selected_nodes(Direction::Up.offset(), &[]);
		assert_eq!(positions(network_interface), [first_start, moved_up(rows, second_start), moved_up(rows, third_start)]);
	}

	network_interface.shift_selected_nodes(Direction::Up.offset(), &[]);
	assert_eq!(positions(network_interface), [moved_up(1, first_start), moved_up(3, second_start), moved_up(3, third_start)]);

	assert_invariants(&editor, "after closing up a stack by moving its bottom layer up");
}

#[tokio::test]
async fn inserting_layers_makes_room_below_a_group_without_moving_a_layer_that_already_has_room() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let group = editor.create_node_by_name_at(merge_definition(), 0, 30).await;
	let child = editor.create_node_by_name_at(merge_definition(), 0, 40).await;
	let below = editor.create_node_by_name_at(merge_definition(), 0, 50).await;
	let inserted = editor.create_node_by_name_at(merge_definition(), 0, 60).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	for layer in [group, child, below, inserted] {
		network_interface.set_to_node_or_layer(&layer, &[], true);
	}
	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	let position = |network_interface: &NodeNetworkInterface, layer: NodeId| network_interface.position(&layer, &[]).expect("every layer is drawn");

	// Filling the group grows its content down over the layer below it, which makes room
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(group, network_interface), artboard_layer, 0, &[]);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(below, network_interface), artboard_layer, 1, &[]);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(child, network_interface), LayerNodeIdentifier::new(group, network_interface), 0, &[]);
	assert!(
		position(network_interface, below).y > position(network_interface, child).y,
		"The layer below the group should clear its content"
	);

	// With more room than it needs, the layer below keeps its place as a layer is inserted above it
	network_interface.shift_node(&below, IVec2::new(0, 20), &[]);
	let below_before = position(network_interface, below);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(inserted, network_interface), artboard_layer, 1, &[]);
	assert!(
		position(network_interface, inserted).y > position(network_interface, child).y,
		"The inserted layer should go below the group's content"
	);
	assert_eq!(position(network_interface, below), below_before, "The layer below should stay where it was");

	assert_invariants(&editor, "after inserting a layer below a group");
}

#[tokio::test]
async fn the_layers_a_drag_carries_up_return_as_it_comes_back_down() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;

	let first = editor.create_node_by_name_at(merge_definition(), 0, 30).await;
	let second = editor.create_node_by_name_at(merge_definition(), 0, 40).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	for (insert_index, layer) in [first, second].into_iter().enumerate() {
		network_interface.set_to_node_or_layer(&layer, &[], true);
		network_interface.move_layer_to_stack(LayerNodeIdentifier::new(layer, network_interface), artboard_layer, insert_index, &[]);
	}
	network_interface.shift_node(&first, IVec2::new(0, 2), &[]);

	let positions = |network_interface: &NodeNetworkInterface| [first, second].map(|layer| network_interface.position(&layer, &[]).expect("every layer is drawn"));
	let [first_start, second_start] = positions(network_interface);
	assert_eq!(second_start.y - first_start.y, STACK_VERTICAL_GAP, "fixture is wrong");

	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![second]);
	let moved = |rows: i32, position: IVec2| position + IVec2::new(0, rows);

	network_interface.drag_selected_nodes(IVec2::new(0, -2), OnContact::Push, &[]);
	assert_eq!(positions(network_interface), [moved(-2, first_start), moved(-2, second_start)], "The layer above should be carried up");

	network_interface.drag_selected_nodes(IVec2::new(0, -1), OnContact::Push, &[]);
	assert_eq!(positions(network_interface), [moved(-1, first_start), moved(-1, second_start)], "The layer above should come back down");

	network_interface.drag_selected_nodes(IVec2::new(0, 1), OnContact::Push, &[]);
	assert_eq!(positions(network_interface), [first_start, moved(1, second_start)], "The layer above should be back where it started");

	network_interface.finish_drag(&[]);
	assert_eq!(
		positions(network_interface),
		[first_start, moved(1, second_start)],
		"Finishing the drag should store where it was drawn"
	);

	assert_invariants(&editor, "after dragging a layer up into the one above and back down");
}

#[tokio::test]
async fn a_stack_closes_up_over_a_deleted_layer_and_a_nudge_moves_the_rest_one_row() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;

	let first = editor.create_node_by_name_at(merge_definition(), 0, 30).await;
	let second = editor.create_node_by_name_at(merge_definition(), 0, 40).await;
	let third = editor.create_node_by_name_at(merge_definition(), 0, 50).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.set_to_node_or_layer(&first, &[], true);
	network_interface.set_to_node_or_layer(&second, &[], true);
	network_interface.set_to_node_or_layer(&third, &[], true);

	let artboard_layer = LayerNodeIdentifier::new(artboard, network_interface);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(first, network_interface), artboard_layer, 0, &[]);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(second, network_interface), artboard_layer, 1, &[]);
	network_interface.move_layer_to_stack(LayerNodeIdentifier::new(third, network_interface), artboard_layer, 2, &[]);

	let second_position = network_interface.position(&second, &[]);

	network_interface.delete_nodes(vec![second], false, &[]);
	assert_eq!(network_interface.position(&third, &[]), second_position, "The layer below a deleted one should take its place");

	// A later nudge must move the survivor by exactly one unit, without replaying any restore toward its pre-collapse position
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![third] }).await;
	let network_interface = &editor.active_document().network_interface;
	let before = network_interface.position(&third, &[]).expect("Surviving layer should have a position");
	editor.handle_message(NodeGraphMessage::ShiftSelectedNodes { direction: Direction::Down }).await;
	let network_interface = &editor.active_document().network_interface;
	let after = network_interface.position(&third, &[]).expect("Surviving layer should have a position");
	assert_eq!(after.y - before.y, 1, "A single nudge should move the layer exactly one unit");

	assert_invariants(&editor, "after a delete collapse and a nudge");
}

#[tokio::test]
async fn each_arrow_key_nudge_is_its_own_undo_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;
	let start = editor.active_document().network_interface.position(&node, &[]).expect("The node should have a position");

	editor.handle_message(NodeGraphMessage::NudgeSelectedNodes { direction: Direction::Right }).await;
	editor.handle_message(NodeGraphMessage::NudgeSelectedNodes { direction: Direction::Right }).await;

	// Undoing takes back only the last nudge, not the node's creation before them
	editor.handle_message(DocumentMessage::Undo).await;
	let network_interface = &editor.active_document().network_interface;
	let position = network_interface.position(&node, &[]).expect("Undo should keep the node created before the nudges");
	assert_eq!(position.x - start.x, 1, "Undo should take back only the last nudge");

	assert_invariants(&editor, "after nudging and undoing");
}

#[tokio::test]
async fn signature_edits_keep_parallel_metadata_in_sync() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.active_document_mut().network_interface.make_editable(&path);

	let network_interface = &mut editor.active_document_mut().network_interface;
	let initial_imports = network_interface.number_of_imports(&path);
	let initial_exports = network_interface.number_of_exports(&path);

	network_interface.add_import(TaggedValue::None, true, -1, "Extra import", "", &path);
	assert_eq!(network_interface.number_of_imports(&path), initial_imports + 1);
	assert_invariants(&editor, "after adding an import");

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.add_export(TaggedValue::None, -1, "Extra export", &path);
	assert_eq!(network_interface.number_of_exports(&path), initial_exports + 1);
	assert_invariants(&editor, "after adding an export");

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.reorder_import(initial_imports, 0, &path);
	assert_invariants(&editor, "after reordering an import to the front");

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.remove_import(0, &path);
	assert_eq!(network_interface.number_of_imports(&path), initial_imports);
	assert_invariants(&editor, "after removing the reordered import");

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.remove_export(initial_exports, &path);
	assert_eq!(network_interface.number_of_exports(&path), initial_exports);
	assert_invariants(&editor, "after removing the added export");
}

#[tokio::test]
async fn reordering_an_import_to_the_front_makes_it_the_exposed_primary() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.active_document_mut().network_interface.make_editable(&path);

	// Dropping an import or export just below itself leaves it where it was
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.reorder_import(1, 2, &path);
	assert!(
		network_interface.reference(&merge, &[]).is_some(),
		"dropping an import back where it was should leave the subgraph matching its definition"
	);
	network_interface.reorder_export(0, 1, &path);
	assert!(
		network_interface.reference(&merge, &[]).is_some(),
		"dropping an export back where it was should leave the subgraph matching its definition"
	);

	network_interface.add_import(TaggedValue::Number(1.), false, -1, "Parameter", "", &path);
	let parameter_index = network_interface.number_of_imports(&path) - 1;
	let previous_primary_name = network_interface.displayed_import_name(0, &path);

	editor.enter_editable_network(merge).await;
	editor
		.handle_message(NodeGraphMessage::ReorderImport {
			start_index: parameter_index,
			end_index: 0,
		})
		.await;
	let network_interface = &editor.active_document().network_interface;
	let new_primary = network_interface
		.document_node(&merge, &[])
		.and_then(|node| node.inputs.first())
		.expect("Merge should have a primary input");
	assert!(new_primary.is_exposed(), "a parameter moved to the front should be exposed as the primary import");
	assert_eq!(network_interface.displayed_import_name(0, &path), "Parameter");
	assert_eq!(
		network_interface.displayed_import_name(1, &path),
		previous_primary_name,
		"the previous primary should become the first secondary import"
	);

	assert_invariants(&editor, "after reordering a parameter to be the primary import");
}

#[tokio::test]
async fn moving_the_primary_import_among_the_secondary_ones_leaves_an_empty_primary() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.active_document_mut().network_interface.make_editable(&path);
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.add_import(TaggedValue::Number(1.), true, -1, "Parameter", "", &path);
	let primary_name = network_interface.displayed_import_name(0, &path);
	let secondary_name = network_interface.displayed_import_name(1, &path);
	let fed_by_primary = fed_inputs(&editor, &OutputConnector::Import(0), &path);

	// Drop the primary between the first and second secondary imports
	editor.enter_editable_network(merge).await;
	editor.handle_message(NodeGraphMessage::ReorderImport { start_index: 0, end_index: 2 }).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.hidden_primary_import(&path), "the primary's place should be left empty");
	assert_eq!(network_interface.displayed_import_name(1, &path), secondary_name, "the first secondary import should stay secondary");
	assert_eq!(network_interface.displayed_import_name(2, &path), primary_name, "the moved import should land where it was dropped");
	assert_eq!(
		fed_inputs(&editor, &OutputConnector::Import(2), &path),
		fed_by_primary,
		"the moved import should keep feeding what it fed"
	);

	assert_invariants(&editor, "after moving the primary import among the secondary ones");
}

#[tokio::test]
async fn the_primary_import_can_become_the_first_secondary_and_an_empty_primary_can_be_filled() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	let network_interface = &editor.active_document().network_interface;
	let primary_name = network_interface.displayed_import_name(0, &path);
	let secondary_name = network_interface.displayed_import_name(1, &path);
	let import_count = network_interface.number_of_imports(&path);

	// Dropped just below the separator, the primary becomes the first secondary import
	editor.enter_editable_network(merge).await;
	editor.handle_message(NodeGraphMessage::ReorderImport { start_index: 0, end_index: 1 }).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.hidden_primary_import(&path), "the primary's place should be left empty");
	assert_eq!(network_interface.displayed_import_name(1, &path), primary_name, "the moved import should be the first secondary one");
	assert_eq!(network_interface.displayed_import_name(2, &path), secondary_name);

	// Dropping a secondary import into the empty primary fills it, rather than keeping the empty one as a secondary import
	editor.handle_message(NodeGraphMessage::ReorderImport { start_index: 2, end_index: 0 }).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(!network_interface.hidden_primary_import(&path), "the primary should be filled");
	assert_eq!(network_interface.displayed_import_name(0, &path), secondary_name);
	assert_eq!(network_interface.displayed_import_name(1, &path), primary_name);
	assert_eq!(network_interface.number_of_imports(&path), import_count, "the empty primary should be gone rather than pushed down");

	assert_invariants(&editor, "after filling an empty primary import");
}

#[tokio::test]
async fn the_primary_export_can_become_the_first_secondary() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];

	editor.enter_editable_network(merge).await;
	editor.handle_message(NodeGraphMessage::AddSecondaryExport).await;
	let network_interface = &editor.active_document().network_interface;
	let primary_source = network_interface.upstream_output_connector(&InputConnector::Export(0), &path);
	assert!(primary_source.is_some(), "Merge's primary export should be wired");

	editor.handle_message(NodeGraphMessage::ReorderExport { start_index: 0, end_index: 1 }).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.hidden_primary_export(&path), "the primary's place should be left empty");
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::Export(1), &path),
		primary_source,
		"the moved export should be the first secondary one"
	);
	assert_eq!(network_interface.number_of_exports(&path), 3, "the empty primary should be added in front of both exports");

	assert_invariants(&editor, "after making the primary export secondary");
}

/// The inputs fed by `output_connector` in the network at `network_path`, in no particular order.
fn fed_inputs(editor: &EditorTestUtils, output_connector: &OutputConnector, network_path: &[NodeId]) -> HashSet<InputConnector> {
	let network_interface = &editor.active_document().network_interface;
	network_interface
		.with_outward_wires(network_path, |outward_wires| outward_wires.get(output_connector).cloned())
		.flatten()
		.unwrap_or_default()
		.into_iter()
		.collect()
}

#[tokio::test]
async fn dragging_a_dot_out_of_an_import_takes_over_the_wires_the_import_fed() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.enter_editable_network(merge).await;
	let content_import = OutputConnector::Import(1);
	let fed_before = fed_inputs(&editor, &content_import, &path);
	assert!(!fed_before.is_empty(), "Merge's content import should feed its subgraph: fixture is wrong");

	let import_position = editor
		.active_document()
		.network_interface
		.output_position(&content_import, &path)
		.expect("the import should have a position");
	double_press_drag_in_graph(&mut editor, &path, import_position, import_position + DVec2::new(72., 0.)).await;

	let fed_after = fed_inputs(&editor, &content_import, &path);
	let [InputConnector::Node { node_id: dot, input_index: 0 }] = fed_after.into_iter().collect::<Vec<_>>()[..] else {
		panic!("the import should feed only the dot's input");
	};
	assert!(editor.active_document().network_interface.is_redirect_dot(&dot, &path));
	assert_eq!(fed_inputs(&editor, &OutputConnector::primary_output(dot), &path), fed_before, "the dot should feed what the import fed");

	assert_invariants(&editor, "after dragging a dot out of an import");
}

#[tokio::test]
async fn editing_import_and_export_descriptions_stores_them_on_the_subgraph_node() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	editor.enter_editable_network(merge).await;
	editor
		.handle_message(NodeGraphMessage::SetImportExportDescription {
			description: "The artwork to add.".to_string(),
			index: NetworkConnectorKey::Import(1),
		})
		.await;
	editor
		.handle_message(NodeGraphMessage::SetImportExportDescription {
			description: "The combined result.".to_string(),
			index: NetworkConnectorKey::Export(0),
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	let import_description = network_interface.persistent_input_metadata(&merge, 1, &[]).map(|metadata| metadata.input_description.as_str());
	assert_eq!(import_description, Some("The artwork to add."));
	assert_eq!(network_interface.output_description(&merge, 0, &[]), "The combined result.");

	assert_invariants(&editor, "after editing import and export descriptions");
}

#[tokio::test]
async fn the_empty_import_connectors_add_the_next_import_or_fill_the_empty_primary() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let subgraph = editor.create_node_by_name_at(DefinitionIdentifier::Network("Origins to Polyline".into()), 0, 0).await;
	let path = vec![subgraph];
	editor.enter_editable_network(subgraph).await;
	let import_count = editor.active_document().network_interface.number_of_imports(&path);

	// With a primary, the only one is past the last import
	let network_interface = &editor.active_document().network_interface;
	let empty_connectors = network_interface.empty_import_export_connectors(true, &path);
	assert_eq!(empty_connectors.iter().map(|(index, _)| *index).collect::<Vec<_>>(), vec![import_count]);

	// The closed setting given to the subgraph's interior Points to Polyline node
	let points_to_polyline = network_interface
		.nested_network(&path)
		.and_then(|network| {
			network
				.nodes
				.iter()
				.find(|(_, node)| node.implementation == DocumentNodeImplementation::ProtoNode(graphene_std::vector::points_to_polyline::IDENTIFIER))
		})
		.map(|(node_id, _)| *node_id)
		.expect("Origins to Polyline should contain a Points to Polyline node");
	let value_input = InputConnector::node_at_index(points_to_polyline, 1);
	let Some(NodeInput::Value { tagged_value, .. }) = network_interface.input_from_connector(&value_input, &path) else {
		panic!("The Points to Polyline node should be given its closed setting as a value");
	};
	let displaced_value = (**tagged_value).clone();

	editor
		.handle_message(NodeGraphMessage::AddImportAndConnect {
			import_index: import_count,
			input_connector: value_input,
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.number_of_imports(&path), import_count + 1, "the next import should be added");
	assert!(
		fed_inputs(&editor, &OutputConnector::Import(import_count), &path).contains(&value_input),
		"the new import should be wired to the input"
	);
	let network_interface = &editor.active_document().network_interface;
	let new_input = network_interface.input_from_connector(&InputConnector::node_at_index(subgraph, import_count), &[]);
	assert!(
		matches!(new_input, Some(NodeInput::Value { tagged_value, exposed: true }) if **tagged_value == displaced_value),
		"the new import should take over the value its wire displaced, found {new_input:?}"
	);
	assert_eq!(
		network_interface.displayed_import_name(import_count, &path),
		displaced_value.ty().nested_type().to_string(),
		"an import without a name should be shown by the type it took over"
	);

	// Emptying the primary adds a connector in its place, which fills it again from an input that's already wired
	editor.handle_message(NodeGraphMessage::ExposeEncapsulatingInput { input_index: 0, exposed: false }).await;
	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.empty_import_export_connectors(true, &path).iter().any(|(index, _)| *index == 0));

	// The points given to the subgraph's interior Points to Polyline node by its Combine Paths node
	let wired_input = InputConnector::node_at_index(points_to_polyline, 0);
	assert!(
		matches!(network_interface.input_from_connector(&wired_input, &path), Some(NodeInput::Node { .. })),
		"The Points to Polyline node should have its points wired from another node"
	);
	editor
		.handle_message(NodeGraphMessage::AddImportAndConnect {
			import_index: 0,
			input_connector: wired_input,
		})
		.await;
	let network_interface = &editor.active_document().network_interface;
	assert!(!network_interface.hidden_primary_import(&path), "the empty primary should be filled");
	assert_eq!(network_interface.number_of_imports(&path), import_count + 1, "filling the empty primary shouldn't add another import");

	assert_invariants(&editor, "after adding imports from the empty connectors");
}

#[tokio::test]
async fn showing_a_secondary_import_in_the_inspector_keeps_its_wires_in_the_subgraph() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.enter_editable_network(merge).await;
	let content_import = OutputConnector::Import(1);
	let fed_before = fed_inputs(&editor, &content_import, &path);

	editor.handle_message(NodeGraphMessage::ExposeEncapsulatingInput { input_index: 1, exposed: false }).await;

	let network_interface = &editor.active_document().network_interface;
	let content_input = network_interface
		.input_from_connector(&InputConnector::node_at_index(merge, 1), &[])
		.expect("Merge should have a content input");
	assert!(!content_input.is_exposed(), "the subgraph node should show the input as a parameter instead of a connector");
	assert_eq!(
		fed_inputs(&editor, &content_import, &path),
		fed_before,
		"the import should still feed the same inputs within the subgraph"
	);

	assert_invariants(&editor, "after showing a secondary import in the Inspector");
}

#[tokio::test]
async fn previewing_leaves_the_export_alone() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let export_node = |network_interface: &super::NodeNetworkInterface| network_interface.input_from_connector(&InputConnector::Export(0), &[]).and_then(|input| input.as_node());
	assert_eq!(export_node(network_interface), Some(artboard));

	// Previewing a node names it without touching the export
	network_interface.toggle_preview(node, &[]);
	assert_eq!(
		network_interface.previewing(&[]),
		Previewing::Yes {
			previewed: RootNode { node_id: node, output_index: 0 }
		}
	);
	assert_eq!(export_node(network_interface), Some(artboard), "Previewing must not rewire the export");

	// Toggling the previewed node again ends the preview, leaving the export as it always was
	network_interface.toggle_preview(node, &[]);
	assert_eq!(network_interface.previewing(&[]), Previewing::No);
	assert_eq!(export_node(network_interface), Some(artboard));

	// Toggling the node feeding the export while previewing ends the preview
	network_interface.toggle_preview(node, &[]);
	network_interface.toggle_preview(artboard, &[]);
	assert_eq!(network_interface.previewing(&[]), Previewing::No);
	assert_eq!(export_node(network_interface), Some(artboard));

	// Toggling the node already feeding the export changes nothing
	network_interface.toggle_preview(artboard, &[]);
	assert_eq!(network_interface.previewing(&[]), Previewing::No);
	assert_eq!(export_node(network_interface), Some(artboard));

	assert_invariants(&editor, "after cycling through the preview states");
}

fn assert_interface_invariants(network_interface: &NodeNetworkInterface, context: &str) {
	let violations = network_interface.validate_invariants();
	assert!(violations.is_empty(), "Invariant violations {context}:\n{}", violations.join("\n"));
}

fn value_input() -> NodeInput {
	NodeInput::value(TaggedValue::None, false)
}

/// A source feeding a node that feeds a consumer, with the outward wire cache loaded so every later mutation has to keep it current.
fn wired_interface() -> (NodeNetworkInterface, NodeId, NodeId, NodeId) {
	let (source, node, consumer) = (NodeId(1), NodeId(2), NodeId(3));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(source, plain_node(1), &[]);
	network_interface.insert_node(node, plain_node(2), &[]);
	network_interface.insert_node(consumer, plain_node(1), &[]);
	network_interface.set_input(&InputConnector::node_at_index(node, 0), NodeInput::node(source, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(consumer, 0), NodeInput::node(node, 0), &[]);

	assert!(network_interface.outward_wires(&[]).is_some());
	assert_interface_invariants(&network_interface, "after wiring the fixture");
	(network_interface, source, node, consumer)
}

#[test]
fn replacing_inputs_keeps_the_loaded_wire_cache_exact() {
	let (mut network_interface, source, node, _) = wired_interface();

	let mut template = NodeTemplate {
		inputs: vec![value_input(); 3],
		..Default::default()
	};
	template.normalize_input_metadata();
	network_interface.replace_inputs(&node, &[], &mut template);
	assert_interface_invariants(&network_interface, "after replacing the inputs of a wired node");

	// The wire returns at a new index, as a migration restores the inputs it keeps
	network_interface.set_input(&InputConnector::node_at_index(node, 2), NodeInput::node(source, 0), &[]);
	assert_interface_invariants(&network_interface, "after rewiring the source into the replaced node");
}

// A chain node is placed only by its link into the next node, so it leaves the chain only when replacing inputs drops that link
#[test]
fn replacing_inputs_breaks_a_chain_only_where_its_link_is_dropped() {
	let (layer, chain_node, side_consumer) = (NodeId(1), NodeId(2), NodeId(3));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(
		layer,
		NodeTemplate {
			node_type_metadata: NodeTypePersistentMetadata::layer(IVec2::ZERO),
			..plain_node(2)
		},
		&[],
	);
	let two_exports = NodeNetworkTemplate {
		exports: vec![NodeInput::value(TaggedValue::None, true), value_input()],
		..Default::default()
	};
	network_interface.insert_node(
		chain_node,
		NodeTemplate {
			inputs: vec![value_input()],
			implementation: NodeTemplateImplementation::Network(two_exports),
			output_names: vec![String::new(); 2],
			node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(-7, 0)),
			..Default::default()
		},
		&[],
	);
	network_interface.insert_node(
		side_consumer,
		NodeTemplate {
			inputs: vec![value_input(); 2],
			..Default::default()
		},
		&[],
	);

	// Only consumers of the primary output keep a node out of a chain, so one feeding a parameter from its second output still joins
	network_interface.set_input(&InputConnector::node_at_index(side_consumer, 1), NodeInput::node(chain_node, 1), &[]);
	network_interface.set_input(&InputConnector::node_at_index(layer, 1), NodeInput::node(chain_node, 0), &[]);
	assert!(network_interface.is_chain(&chain_node, &[]), "the node should join the layer's chain");
	let chain_position = network_interface.position(&chain_node, &[]);

	let replacement = || {
		let mut template = NodeTemplate {
			inputs: vec![value_input(); 2],
			..Default::default()
		};
		template.normalize_input_metadata();
		template
	};

	network_interface.replace_inputs(&side_consumer, &[], &mut replacement());
	assert!(
		network_interface.is_chain(&chain_node, &[]),
		"dropping the wire from its second output should leave the node in the chain"
	);

	network_interface.replace_inputs(&layer, &[], &mut replacement());
	assert!(!network_interface.is_chain(&chain_node, &[]), "dropping its link into the layer should take the node out of the chain");
	assert_eq!(network_interface.position(&chain_node, &[]), chain_position, "the node should stay where the chain placed it");
	assert_interface_invariants(&network_interface, "after replacing the inputs around a chain node");
}

#[test]
fn replacing_an_implementation_keeps_its_outputs_listed_in_the_wire_cache() {
	let (mut network_interface, _, node, _) = wired_interface();
	let second_output = OutputConnector::node(node, 1);

	// An implementation swap leaves the output names to the open path, so restore them as it does before validating
	let swap_implementation = |network_interface: &mut NodeNetworkInterface, template: &mut NodeTemplate, context: &str| {
		network_interface.replace_implementation(&node, &[], template);
		let document_node = network_interface.document_node(&node, &[]).cloned().unwrap();
		network_interface.validate_output_names(&node, &document_node, &[]);
		assert_interface_invariants(network_interface, context);
	};

	let two_exports = NodeNetworkTemplate {
		exports: vec![value_input(), value_input()],
		..Default::default()
	};
	let mut template = NodeTemplate {
		implementation: NodeTemplateImplementation::Network(two_exports),
		..Default::default()
	};
	swap_implementation(&mut network_interface, &mut template, "after giving a node a second output");
	assert!(
		network_interface.outward_wires(&[]).is_some_and(|wires| wires.contains_key(&second_output)),
		"a gained output should be listed"
	);

	swap_implementation(&mut network_interface, &mut NodeTemplate::default(), "after taking the second output away");
	assert!(
		network_interface.outward_wires(&[]).is_some_and(|wires| !wires.contains_key(&second_output)),
		"a lost output should be delisted"
	);
}

// A vanished output keeps its entry while a consumer is still wired to it, so the entry has to go when that consumer leaves
#[test]
fn rewiring_off_a_vanished_output_delists_it_from_the_wire_cache() {
	let (mut network_interface, source, node, consumer) = wired_interface();
	let second_output = OutputConnector::node(node, 1);

	let restore_output_names = |network_interface: &mut NodeNetworkInterface| {
		let document_node = network_interface.document_node(&node, &[]).cloned().unwrap();
		network_interface.validate_output_names(&node, &document_node, &[]);
	};

	// Give the node a second output and move the consumer onto it
	let two_exports = NodeNetworkTemplate {
		exports: vec![value_input(), value_input()],
		..Default::default()
	};
	let mut template = NodeTemplate {
		implementation: NodeTemplateImplementation::Network(two_exports),
		..Default::default()
	};
	network_interface.replace_implementation(&node, &[], &mut template);
	restore_output_names(&mut network_interface);
	network_interface.set_input(&InputConnector::node_at_index(consumer, 0), NodeInput::node(node, 1), &[]);
	assert_interface_invariants(&network_interface, "after wiring a consumer to the second output");

	// Taking that output away leaves the consumer dangling, which a fresh computation still lists
	network_interface.replace_implementation(&node, &[], &mut plain_node(0));
	restore_output_names(&mut network_interface);
	assert!(
		network_interface.outward_wires(&[]).is_some_and(|wires| wires.contains_key(&second_output)),
		"a vanished output should keep its entry while something is still wired to it"
	);

	network_interface.set_input(&InputConnector::node_at_index(consumer, 0), NodeInput::node(source, 0), &[]);
	assert!(
		network_interface.outward_wires(&[]).is_some_and(|wires| !wires.contains_key(&second_output)),
		"the entry should go once the last consumer leaves a vanished output"
	);
	assert_interface_invariants(&network_interface, "after rewiring off a vanished output");
}

#[test]
fn inserting_and_deleting_nodes_keeps_the_loaded_wire_cache_exact() {
	let (mut network_interface, _, node, _) = wired_interface();

	network_interface.insert_node(NodeId(4), NodeTemplate::default(), &[]);
	assert_interface_invariants(&network_interface, "after inserting a node while the cache is loaded");

	network_interface.delete_nodes(vec![node], false, &[]);
	assert_interface_invariants(&network_interface, "after deleting a wired node");
}

#[test]
fn adding_an_import_ahead_of_a_wired_input_keeps_the_loaded_wire_cache_exact() {
	let (source, node) = (NodeId(1), NodeId(2));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(
		source,
		NodeTemplate {
			inputs: vec![value_input()],
			..Default::default()
		},
		&[],
	);
	let network = NodeNetworkTemplate {
		exports: vec![value_input()],
		..Default::default()
	};
	let template = NodeTemplate {
		implementation: NodeTemplateImplementation::Network(network),
		inputs: vec![value_input()],
		output_names: vec![String::new()],
		..Default::default()
	};
	network_interface.insert_node(node, template, &[]);
	network_interface.set_input(&InputConnector::node_at_index(node, 0), NodeInput::node(source, 0), &[]);
	assert!(network_interface.outward_wires(&[]).is_some());

	// Inserting ahead of the wired input moves that wire to index 1
	network_interface.add_import(TaggedValue::None, true, 0, "", "", &[node]);
	assert_interface_invariants(&network_interface, "after adding an import ahead of a wired input");
	let consumers = network_interface.outward_wires(&[]).and_then(|wires| wires.get(&OutputConnector::node(source, 0)).cloned());
	assert_eq!(consumers.as_deref(), Some([InputConnector::node_at_index(node, 1)].as_slice()));
}

#[tokio::test]
async fn a_subgraph_output_fed_by_a_value_can_produce_its_type() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.active_document_mut().network_interface.make_editable(&path);

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.add_export(TaggedValue::Number(1.), -1, "", &path);
	network_interface.add_export(TaggedValue::None, -1, "", &path);
	let number_output = OutputConnector::node(merge, network_interface.number_of_exports(&path) - 2);
	let placeholder_output = OutputConnector::node(merge, network_interface.number_of_exports(&path) - 1);

	let number_type = TaggedValue::Number(1.).ty().nested_type().clone();
	assert_eq!(
		network_interface.possible_output_types(&number_output, &[]),
		vec![number_type],
		"an export given a value can only produce its type"
	);
	assert!(
		network_interface.possible_output_types(&placeholder_output, &[]).is_empty(),
		"a new export's empty placeholder shouldn't be listed as a type it can produce"
	);
}

/// Presses at `from` and releases at `to`, both in the graph space of the network at `path`, as the node graph receives a mouse drag.
async fn drag_in_graph(editor: &mut EditorTestUtils, path: &[NodeId], from: DVec2, to: DVec2) {
	let node_graph_to_viewport = editor
		.active_document()
		.network_interface
		.network_metadata(path)
		.expect("the network should have metadata")
		.persistent_metadata
		.navigation_metadata
		.node_graph_to_viewport;
	let (from, to) = (node_graph_to_viewport.transform_point2(from), node_graph_to_viewport.transform_point2(to));

	editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: false,
			control_click: false,
			alt_click: false,
			right_click: false,
		})
		.await;
	editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.handle_message(NodeGraphMessage::PointerUp).await;
}

#[tokio::test]
async fn a_wire_dragged_backward_from_an_empty_input_connects_to_the_output_it_is_dropped_on() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let rectangle = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let fill = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let fill_content = InputConnector::node_at_index(fill, 0);

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.upstream_output_connector(&fill_content, &[]).is_none(), "Fill's content should start out unwired");
	let input_position = network_interface.input_position(&fill_content, &[]).expect("Fill's content should have a position");
	let output_position = network_interface
		.output_position(&OutputConnector::node(rectangle, 0), &[])
		.expect("Rectangle's output should have a position");

	drag_in_graph(&mut editor, &[], input_position, output_position).await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		network_interface.upstream_output_connector(&fill_content, &[]),
		Some(OutputConnector::node(rectangle, 0)),
		"the wire dragged back from Fill's content should connect it to Rectangle's output"
	);
}

#[tokio::test]
async fn a_wire_dragged_backward_onto_empty_space_wires_the_node_picked_from_the_menu() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let fill = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let fill_content = InputConnector::node_at_index(fill, 0);
	let input_position = editor
		.active_document()
		.network_interface
		.input_position(&fill_content, &[])
		.expect("Fill's content should have a position");

	drag_in_graph(&mut editor, &[], input_position, input_position - DVec2::new(240., 0.)).await;

	let context_menu = editor.active_document().node_graph_handler.context_menu.clone();
	assert!(
		matches!(context_menu.map(|menu| menu.context_menu_data), Some(ContextMenuData::CreateNode { compatible_type: None })),
		"dropping the wire on empty space should open the node menu without filtering it"
	);

	let rectangle = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(rectangle),
			node_type: rectangle_definition(),
			xy: Some((0, 0)),
			add_transaction: true,
		})
		.await;
	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&fill_content, &[]),
		Some(OutputConnector::node(rectangle, 0)),
		"the node picked from the menu should be wired into Fill's content"
	);
}

#[tokio::test]
async fn a_wire_dragged_backward_from_the_dimmed_export_connector_adds_an_export() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.enter_editable_network(merge).await;

	let network_interface = &editor.active_document().network_interface;
	let export_count = network_interface.number_of_exports(&path);
	let (new_export_index, empty_export_position) = *network_interface
		.empty_import_export_connectors(false, &path)
		.last()
		.expect("there should be a dimmed connector for adding an export");
	let result_output = network_interface
		.upstream_output_connector(&InputConnector::Export(0), &path)
		.expect("Merge's export should be fed by a node inside it");
	let result_position = network_interface
		.output_position(&result_output, &path)
		.expect("the node feeding Merge's export should have an output position");

	drag_in_graph(&mut editor, &path, empty_export_position, result_position).await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.number_of_exports(&path), export_count + 1, "the export should be added");
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::Export(new_export_index), &path),
		Some(result_output),
		"the added export should be wired from the output the wire was dropped on"
	);

	assert_invariants(&editor, "after dragging a wire backward from the dimmed export connector");
}

#[tokio::test]
async fn a_wire_dragged_from_the_dimmed_import_connector_onto_empty_space_wires_a_new_import_into_the_node_picked_from_the_menu() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.enter_editable_network(merge).await;

	let network_interface = &editor.active_document().network_interface;
	let import_count = network_interface.number_of_imports(&path);
	let (new_import_index, empty_import_position) = *network_interface
		.empty_import_export_connectors(true, &path)
		.last()
		.expect("there should be a dimmed connector for adding an import");

	drag_in_graph(&mut editor, &path, empty_import_position, empty_import_position + DVec2::new(240., 0.)).await;

	let context_menu = editor.active_document().node_graph_handler.context_menu.clone();
	assert!(
		matches!(context_menu.map(|menu| menu.context_menu_data), Some(ContextMenuData::CreateNode { compatible_type: None })),
		"dropping the wire on empty space should open the node menu without filtering it, as the import has no type yet"
	);

	let fill = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(fill),
			node_type: fill_definition(),
			xy: Some((10, 0)),
			add_transaction: true,
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.number_of_imports(&path), import_count + 1, "the import should be added");
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::node_at_index(fill, 0), &path),
		Some(OutputConnector::Import(new_import_index)),
		"the added import should be wired into the node picked from the menu"
	);

	assert_invariants(&editor, "after dragging a wire from the dimmed import connector onto empty space");
}

#[tokio::test]
async fn clicking_an_empty_input_without_dragging_leaves_it_and_opens_no_menu() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let fill = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let fill_content = InputConnector::node_at_index(fill, 0);
	let input_position = editor
		.active_document()
		.network_interface
		.input_position(&fill_content, &[])
		.expect("Fill's content should have a position");

	drag_in_graph(&mut editor, &[], input_position, input_position).await;

	assert!(editor.active_document().node_graph_handler.context_menu.is_none(), "a click shouldn't open the node menu");
	assert!(
		editor.active_document().network_interface.upstream_output_connector(&fill_content, &[]).is_none(),
		"a click shouldn't wire anything into Fill's content"
	);
}

#[tokio::test]
async fn leaving_a_subgraph_ends_the_wire_and_closes_the_node_menu_left_open_in_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.enter_editable_network(merge).await;

	let (_, empty_export_position) = *editor
		.active_document()
		.network_interface
		.empty_import_export_connectors(false, &path)
		.last()
		.expect("there should be a dimmed connector for adding an export");
	drag_in_graph(&mut editor, &path, empty_export_position, empty_export_position - DVec2::new(240., 0.)).await;
	assert!(
		editor.active_document().node_graph_handler.context_menu.is_some(),
		"dropping the wire on empty space should open the node menu"
	);

	editor.handle_message(DocumentMessage::ExitNestedNetwork { steps_back: 1 }).await;

	let node_graph_handler = &editor.active_document().node_graph_handler;
	assert!(node_graph_handler.context_menu.is_none(), "the node menu should close with the subgraph it was opened in");
	assert!(node_graph_handler.wire_in_progress_from_connector.is_none(), "the wire should end with the subgraph it was dragged in");
}

#[tokio::test]
async fn clicking_a_connected_input_leaves_it_connected_when_a_later_wire_is_dragged_away() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let rectangle = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let other_rectangle = editor.create_node_by_name_at(rectangle_definition(), 0, 10).await;
	let fill = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let fill_content = InputConnector::node_at_index(fill, 0);
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::node(rectangle, 0),
			input_connector: fill_content,
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	let input_position = network_interface.input_position(&fill_content, &[]).expect("Fill's content should have a position");
	let other_output_position = network_interface
		.output_position(&OutputConnector::node(other_rectangle, 0), &[])
		.expect("the other Rectangle's output should have a position");

	// Click Fill's wired content without dragging, then drag a new wire out of the other Rectangle into empty space
	drag_in_graph(&mut editor, &[], input_position, input_position).await;
	drag_in_graph(&mut editor, &[], other_output_position, other_output_position + DVec2::new(240., 240.)).await;

	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&fill_content, &[]),
		Some(OutputConnector::node(rectangle, 0)),
		"Fill's content should still be wired from the first Rectangle"
	);
}

/// Enters a Merge node without making its shared contents editable, returning its path and an input wired from a node inside it.
async fn enter_read_only_merge(editor: &mut EditorTestUtils) -> (Vec<NodeId>, InputConnector, OutputConnector) {
	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.handle_message(DocumentMessage::EnterNestedNetwork { node_id: merge }).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.is_read_only(&path), "Merge's contents should be read-only until made editable");

	let network = network_interface.nested_network(&path).expect("Merge should have contents");
	let wired_input = network
		.nodes
		.iter()
		.flat_map(|(node_id, node)| (0..node.inputs.len()).map(|input_index| InputConnector::node_at_index(*node_id, input_index)))
		.find_map(|input_connector| {
			let upstream = network_interface.upstream_output_connector(&input_connector, &path)?;
			matches!(upstream, OutputConnector::Node { .. }).then_some((input_connector, upstream))
		})
		.expect("Merge's contents should have a wire between two of its nodes");

	(path, wired_input.0, wired_input.1)
}

#[tokio::test]
async fn dragging_a_wire_out_of_an_input_in_a_read_only_network_leaves_it_connected() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (path, wired_input, upstream) = enter_read_only_merge(&mut editor).await;

	let network_interface = &editor.active_document().network_interface;
	let input_position = network_interface.input_position(&wired_input, &path).expect("the wired input should have a position");
	let node_graph_to_viewport = network_interface.network_metadata(&path).unwrap().persistent_metadata.navigation_metadata.node_graph_to_viewport;
	let (from, to) = (
		node_graph_to_viewport.transform_point2(input_position),
		node_graph_to_viewport.transform_point2(input_position + DVec2::new(0., 480.)),
	);

	editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: false,
			control_click: false,
			alt_click: false,
			right_click: false,
		})
		.await;
	editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	assert!(
		editor.active_document().node_graph_handler.wire_in_progress_from_connector.is_none(),
		"no wire should be picked up in a read-only network"
	);
	editor.handle_message(NodeGraphMessage::PointerUp).await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.upstream_output_connector(&wired_input, &path), Some(upstream), "the wire should stay connected");
	assert!(network_interface.is_read_only(&path), "the drag shouldn't make the network editable");
}

#[tokio::test]
async fn alt_dragging_a_node_in_a_read_only_network_keeps_the_node_selected_without_duplicating_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (path, wired_input, _) = enter_read_only_merge(&mut editor).await;
	let node_id = wired_input.node_id().expect("the wired input should belong to a node");

	let network_interface = &editor.active_document().network_interface;
	let node_count = network_interface.nested_network(&path).unwrap().nodes.len();
	let node_position = network_interface.position(&node_id, &path).expect("the node should have a position");
	let node_bounds = network_interface.node_bounding_box(&node_id, &path).expect("the node should have bounds");
	let node_graph_to_viewport = network_interface.network_metadata(&path).unwrap().persistent_metadata.navigation_metadata.node_graph_to_viewport;
	let node_center = (node_bounds[0] + node_bounds[1]) / 2.;
	let (from, to) = (
		node_graph_to_viewport.transform_point2(node_center),
		node_graph_to_viewport.transform_point2(node_center + DVec2::new(240., 240.)),
	);

	editor.move_mouse(from.x, from.y, ModifierKeys::ALT, MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: false,
			control_click: false,
			alt_click: true,
			right_click: false,
		})
		.await;
	editor.move_mouse(to.x, to.y, ModifierKeys::ALT, MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.handle_message(NodeGraphMessage::PointerUp).await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.nested_network(&path).unwrap().nodes.len(), node_count, "nothing should be duplicated");
	assert_eq!(network_interface.position(&node_id, &path), Some(node_position), "the node should stay put");
	let selected_nodes = network_interface.selected_nodes_in_nested_network(&path).expect("the network should have a selection");
	assert_eq!(selected_nodes.selected_nodes().copied().collect::<Vec<_>>(), vec![node_id], "the pressed node should stay selected");
}

/// An ordinary node with the given number of inputs, since a default template is a Passthrough, which draws as a redirect dot.
fn plain_node(inputs: usize) -> NodeTemplate {
	NodeTemplate {
		implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
			exports: vec![NodeInput::value(TaggedValue::None, true)],
			..Default::default()
		}),
		inputs: vec![value_input(); inputs],
		output_names: vec![String::new()],
		..Default::default()
	}
}

/// A redirect dot, which a default template with one input is, being a Passthrough.
fn dot_node() -> NodeTemplate {
	NodeTemplate {
		inputs: vec![value_input()],
		..Default::default()
	}
}

/// A plain source feeding a dot feeding a plain consumer, with the dot as the only thing between them.
fn dotted_wire() -> (NodeNetworkInterface, NodeId, NodeId, NodeId) {
	let (source, dot, consumer) = (NodeId(1), NodeId(2), NodeId(3));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(source, plain_node(1), &[]);
	network_interface.insert_node(dot, dot_node(), &[]);
	network_interface.insert_node(consumer, plain_node(1), &[]);
	network_interface.set_input(&InputConnector::node_at_index(dot, 0), NodeInput::node(source, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(consumer, 0), NodeInput::node(dot, 0), &[]);
	assert!(network_interface.is_redirect_dot(&dot, &[]));
	assert!(!network_interface.is_redirect_dot(&source, &[]));
	(network_interface, source, dot, consumer)
}

#[test]
fn a_dot_on_a_wire_is_kept_and_one_that_lost_its_wire_is_removed() {
	let (mut network_interface, source, dot, consumer) = dotted_wire();
	network_interface.remove_orphaned_dots(&[]);
	assert!(network_interface.document_node(&dot, &[]).is_some(), "a dot with a wire through it stays");

	// Taking the wire away from what the dot fed leaves it redirecting nothing
	network_interface.disconnect_input(&InputConnector::node_at_index(consumer, 0), &[]);
	network_interface.remove_orphaned_dots(&[]);
	assert!(network_interface.document_node(&dot, &[]).is_none(), "a dot that nothing takes is removed");
	assert!(network_interface.document_node(&source, &[]).is_some());
	assert_interface_invariants(&network_interface, "after removing an orphaned dot");
}

#[test]
fn a_dot_that_nothing_feeds_is_removed() {
	let (mut network_interface, _, dot, consumer) = dotted_wire();
	network_interface.disconnect_input(&InputConnector::node_at_index(dot, 0), &[]);
	network_interface.remove_orphaned_dots(&[]);
	assert!(network_interface.document_node(&dot, &[]).is_none(), "a dot with nothing feeding it is removed");
	assert!(
		network_interface.upstream_output_connector(&InputConnector::node_at_index(consumer, 0), &[]).is_none(),
		"what the dot fed is left unwired"
	);
	assert_interface_invariants(&network_interface, "after removing a dot that lost its input");
}

/// A dotted wire with the dot also feeding a second consumer.
fn split_dotted_wire() -> (NodeNetworkInterface, NodeId, NodeId, NodeId) {
	let (mut network_interface, source, dot, consumer) = dotted_wire();
	let split_consumer = NodeId(4);
	network_interface.insert_node(split_consumer, plain_node(1), &[]);
	network_interface.set_input(&InputConnector::node_at_index(split_consumer, 0), NodeInput::node(dot, 0), &[]);
	(network_interface, source, dot, consumer)
}

#[test]
fn a_dot_with_a_remaining_consumer_survives_losing_the_other() {
	let (mut network_interface, source, dot, consumer) = split_dotted_wire();

	network_interface.disconnect_input(&InputConnector::node_at_index(consumer, 0), &[]);
	network_interface.remove_orphaned_dots(&[]);
	assert!(network_interface.document_node(&dot, &[]).is_some(), "a split point still taking a wire stays");
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::node_at_index(dot, 0), &[]),
		Some(OutputConnector::node(source, 0))
	);
}

#[test]
fn picking_up_the_last_wire_through_a_dot_draws_it_from_the_source() {
	let (network_interface, source, dot, _) = dotted_wire();
	assert_eq!(network_interface.output_past_sole_dots(OutputConnector::node(dot, 0), &[]), OutputConnector::node(source, 0));
}

#[test]
fn picking_up_a_wire_through_a_shared_dot_draws_it_from_the_dot() {
	let (network_interface, _, dot, _) = split_dotted_wire();
	assert_eq!(
		network_interface.output_past_sole_dots(OutputConnector::node(dot, 0), &[]),
		OutputConnector::node(dot, 0),
		"a dot with another use is where a wire picked up from it is drawn from"
	);
}

#[test]
fn copying_keeps_a_dot_only_when_it_bridges_copied_nodes() {
	let (network_interface, source, dot, consumer) = dotted_wire();

	let mut bridged = network_interface.selection_with_bridging_dots(vec![source, consumer], &[]);
	bridged.sort();
	assert_eq!(bridged, vec![source, dot, consumer], "the dot between two copied nodes comes along");

	assert!(network_interface.selection_with_bridging_dots(vec![dot], &[]).is_empty(), "a dot can't be copied on its own");
	assert_eq!(
		network_interface.selection_with_bridging_dots(vec![source, dot], &[]),
		vec![source],
		"a dot reaching no copied node is left out"
	);
	assert_eq!(
		network_interface.selection_with_bridging_dots(vec![consumer, dot], &[]),
		vec![consumer],
		"a dot fed by no copied node is left out"
	);
}

#[tokio::test]
async fn copying_a_layer_and_a_node_it_feeds_through_a_dot_leaves_the_dot_behind() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	// Layer -> dot -> loose node, where the layer is copied apart from the loose node and so can't keep the wire between them
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor
		.active_document()
		.network_interface
		.upstream_output_connector(&InputConnector::Export(0), &[])
		.and_then(|output| output.node_id())
		.expect("the drawn layer should feed the export");
	let loose = editor.create_node_by_name_at(fill_definition(), 20, 20).await;
	editor
		.active_document_mut()
		.network_interface
		.create_wire(&OutputConnector::primary_output(layer), &InputConnector::primary_input(loose), &[]);
	let dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: dot,
			input_connector: InputConnector::primary_input(loose),
			x: 15,
			y: 20,
		})
		.await;
	assert_eq!(feeding(&editor, loose), Some(OutputConnector::node(dot, 0)), "the dot should feed the loose node: fixture is wrong");

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer, dot, loose] }).await;
	assert_eq!(editor.active_document().partition_selection().other_nodes, vec![loose]);
}

#[test]
fn a_dot_is_never_offered_as_a_layer() {
	let (network_interface, _, dot, _) = dotted_wire();
	assert!(!network_interface.is_eligible_to_be_layer(&dot, &[]));
}

#[test]
fn both_wires_of_a_dot_meet_at_its_center() {
	let (network_interface, _, dot, _) = dotted_wire();
	let center = network_interface
		.input_position(&InputConnector::node_at_index(dot, 0), &[])
		.expect("the dot's input should have a position");
	assert_eq!(
		network_interface.output_position(&OutputConnector::node(dot, 0), &[]),
		Some(center),
		"both wires meet at the dot's center"
	);
}

#[test]
fn a_dot_in_a_layers_chain_is_left_out_of_what_is_listed_for_it() {
	let (layer, upper, dot, lower) = (NodeId(1), NodeId(2), NodeId(3), NodeId(4));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(layer, plain_node(2), &[]);
	network_interface.set_to_node_or_layer(&layer, &[], true);
	network_interface.insert_node(upper, plain_node(1), &[]);
	network_interface.insert_node(dot, dot_node(), &[]);
	network_interface.insert_node(lower, plain_node(1), &[]);
	network_interface.set_input(&InputConnector::node_at_index(layer, 1), NodeInput::node(upper, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(upper, 0), NodeInput::node(dot, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(dot, 0), NodeInput::node(lower, 0), &[]);
	assert!(network_interface.is_redirect_dot(&dot, &[]));

	assert_eq!(
		network_interface.layer_chain_nodes(layer, &[]),
		vec![upper, lower],
		"the Layers panel lists the nodes on either side of the dot"
	);
	// The node at the upstream end has no exposed primary input, so it is a pinned source rather than reorderable
	assert_eq!(network_interface.reorderable_chain(layer, &[]), vec![upper]);

	let (inspector_chain, stack_layer) = crate::messages::portfolio::document::node_graph::node_inspector::input_chain(layer, 1, &network_interface, &[]).expect("a node feeds the layer");
	assert_eq!(inspector_chain, vec![upper, lower], "the Inspector shows a section for each node but not for the dot");
	assert_eq!(stack_layer, None);
}

#[test]
fn a_node_dragged_over_exactly_one_wire_previews_being_inserted_onto_it() {
	use crate::messages::portfolio::document::node_graph::NodeGraphMessageHandler;

	let (source, consumer, dragged) = (NodeId(1), NodeId(2), NodeId(3));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(source, plain_node(1), &[]);
	network_interface.insert_node(consumer, plain_node(1), &[]);
	let mut dragged_template = plain_node(1);
	dragged_template.inputs = vec![NodeInput::value(TaggedValue::None, true)];
	network_interface.insert_node(dragged, dragged_template, &[]);
	network_interface.set_absolute_position(&source, IVec2::new(0, 0), &[]);
	network_interface.set_absolute_position(&consumer, IVec2::new(20, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(consumer, 0), NodeInput::node(source, 0), &[]);
	network_interface
		.selected_nodes_mut(&[])
		.expect("the document network has a selection")
		.set_selected_nodes(vec![dragged]);

	// Level with the wire between the other two
	network_interface.set_absolute_position(&dragged, IVec2::new(8, 0), &[]);
	assert_eq!(
		NodeGraphMessageHandler::wire_to_insert_on(&mut network_interface, WireStyle::Direct, &[]),
		Some((dragged, 0, InputConnector::node_at_index(consumer, 0))),
		"the wire it overlaps is the one a drop would insert it onto"
	);

	network_interface.set_absolute_position(&dragged, IVec2::new(8, 10), &[]);
	assert_eq!(
		NodeGraphMessageHandler::wire_to_insert_on(&mut network_interface, WireStyle::Direct, &[]),
		None,
		"clear of every wire it previews nothing"
	);

	// With a node already taking its output, a drop would not insert it
	network_interface.set_absolute_position(&dragged, IVec2::new(8, 0), &[]);
	network_interface.set_input(&InputConnector::node_at_index(source, 0), NodeInput::node(dragged, 0), &[]);
	assert_eq!(NodeGraphMessageHandler::wire_to_insert_on(&mut network_interface, WireStyle::Direct, &[]), None);
}

fn passthrough_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::ops::passthrough::IDENTIFIER)
}

/// Wires each node into the next one's first exposed input, making a run along the flow.
fn wire_run(editor: &mut EditorTestUtils, nodes: &[NodeId]) {
	let network_interface = &mut editor.active_document_mut().network_interface;
	for pair in nodes.windows(2) {
		let input = network_interface.first_exposed_input(&pair[1], &[]).expect("each node after the first should take a wire");
		network_interface.create_wire(&OutputConnector::primary_output(pair[0]), &input, &[]);
	}
}

/// What feeds the node's first exposed input.
fn feeding(editor: &EditorTestUtils, node_id: NodeId) -> Option<OutputConnector> {
	let network_interface = &editor.active_document().network_interface;
	let input = network_interface.first_exposed_input(&node_id, &[])?;
	network_interface.upstream_output_connector(&input, &[])
}

/// Whether the node is in the document network.
fn exists(editor: &EditorTestUtils, node_id: NodeId) -> bool {
	exists_in(editor, node_id, &[])
}

/// Whether the node is in the network at `network_path`, asked without logging an error when it isn't.
fn exists_in(editor: &EditorTestUtils, node_id: NodeId, network_path: &[NodeId]) -> bool {
	editor
		.active_document()
		.network_interface
		.nested_network(network_path)
		.is_some_and(|network| network.nodes.contains_key(&node_id))
}

/// Selects the nodes, then presses on the first to drag them all, shakes them loose, and releases them far below, clear of every wire.
async fn shake_nodes(editor: &mut EditorTestUtils, nodes: Vec<NodeId>) {
	shake_nodes_in(editor, &[], nodes).await;
}

/// Shakes the nodes loose like [`shake_nodes`], in the network at `network_path`.
async fn shake_nodes_in(editor: &mut EditorTestUtils, network_path: &[NodeId], nodes: Vec<NodeId>) {
	let Some(&pressed) = nodes.first() else { return };
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

	let network_interface = &editor.active_document().network_interface;
	let bounds = network_interface.node_bounding_box(&pressed, network_path).expect("the node should have bounds");
	let node_graph_to_viewport = network_interface
		.network_metadata(network_path)
		.expect("the network should have metadata")
		.persistent_metadata
		.navigation_metadata
		.node_graph_to_viewport;
	let center = node_graph_to_viewport.transform_point2((bounds[0] + bounds[1]) / 2.);
	let release = center + node_graph_to_viewport.transform_vector2(DVec2::new(0., 1000.));

	editor.move_mouse(center.x, center.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: false,
			control_click: false,
			alt_click: false,
			right_click: false,
		})
		.await;
	editor.move_mouse(center.x + 30., center.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.handle_message(NodeGraphMessage::ShakeNode).await;
	editor.move_mouse(release.x, release.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.handle_message(NodeGraphMessage::PointerUp).await;
}

#[tokio::test]
async fn shaking_a_node_out_of_a_wire_through_a_dot_keeps_the_dot_and_the_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let rectangle = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let fill = editor.create_node_by_name_at(fill_definition(), 10, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 20, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 30, 0).await;
	wire_run(&mut editor, &[rectangle, fill, dot, consumer]);
	assert!(
		editor.active_document().network_interface.is_redirect_dot(&dot, &[]),
		"the Passthrough should be a redirect dot: fixture is wrong"
	);

	shake_nodes(&mut editor, vec![fill]).await;

	assert!(exists(&editor, dot), "the dot is part of the wire, so shaking a node that fed it leaves it in place");
	assert_eq!(
		feeding(&editor, dot),
		Some(OutputConnector::node(rectangle, 0)),
		"the dot should now be fed by what fed the shaken node"
	);
	assert_eq!(feeding(&editor, consumer), Some(OutputConnector::node(dot, 0)), "the dot should still feed what it fed");
	assert_eq!(feeding(&editor, fill), None, "the shaken node should be left unwired");
}

#[tokio::test]
async fn shaking_the_node_feeding_a_dot_into_a_layer_keeps_the_dot_and_the_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	// Something -> Node 1 -> Node 2 -> dot -> layer, with the dot inserted on the wire as double-clicking it does
	let something = editor.create_node_by_name_at(rectangle_definition(), 2, 10).await;
	let first = editor.create_node_by_name_at(fill_definition(), 12, 10).await;
	let second = editor.create_node_by_name_at(fill_definition(), 22, 10).await;
	let layer = editor.create_node_by_name_at(merge_definition(), 45, 10).await;
	editor.active_document_mut().network_interface.set_to_node_or_layer(&layer, &[], true);
	wire_run(&mut editor, &[something, first, second]);
	editor
		.active_document_mut()
		.network_interface
		.create_wire(&OutputConnector::primary_output(second), &InputConnector::layer_secondary_input(layer), &[]);
	let dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: dot,
			input_connector: InputConnector::layer_secondary_input(layer),
			x: 38,
			y: 11,
		})
		.await;
	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&InputConnector::layer_secondary_input(layer), &[]),
		Some(OutputConnector::node(dot, 0)),
		"the dot should feed the layer: fixture is wrong"
	);

	shake_nodes(&mut editor, vec![second]).await;

	assert!(exists(&editor, dot), "the dot should stay on the wire");
	assert_eq!(feeding(&editor, dot), Some(OutputConnector::node(first, 0)), "Node 1 should now feed the dot");
	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&InputConnector::layer_secondary_input(layer), &[]),
		Some(OutputConnector::node(dot, 0)),
		"the dot should still feed the layer"
	);
	assert_eq!(feeding(&editor, second), None, "Node 2 should be left unwired");
}

#[tokio::test]
async fn shaking_a_node_spliced_in_by_a_secondary_input_keeps_the_dot_on_its_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	// Numbers to Vec2 hides its primary input, so it takes the flow by its first exposed input instead
	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let shaken = editor
		.create_node_by_name_at(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::numbers_to_vec_2::IDENTIFIER), 10, 0)
		.await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 20, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 30, 0).await;
	wire_run(&mut editor, &[source, shaken, dot, consumer]);
	assert_ne!(
		editor.active_document().network_interface.first_exposed_input(&shaken, &[]),
		Some(InputConnector::primary_input(shaken)),
		"the shaken node's primary input should be hidden: fixture is wrong"
	);

	shake_nodes(&mut editor, vec![shaken]).await;

	assert!(exists(&editor, dot));
	assert_eq!(feeding(&editor, dot), Some(OutputConnector::node(source, 0)), "what fed the shaken node should take over its wire");
	assert_eq!(feeding(&editor, consumer), Some(OutputConnector::node(dot, 0)));
}

#[tokio::test]
async fn shaking_a_generator_feeding_a_dot_takes_the_dot_with_its_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let generator = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 10, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	wire_run(&mut editor, &[generator, dot, consumer]);

	shake_nodes(&mut editor, vec![generator]).await;

	assert!(!exists(&editor, dot), "with nothing left to feed it, the dot goes along with its wire");
	assert_eq!(feeding(&editor, consumer), None);
}

#[tokio::test]
async fn shaking_nodes_on_either_side_of_a_dot_keeps_the_wire_between_them() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let upper = editor.create_node_by_name_at(fill_definition(), 10, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 20, 0).await;
	let lower = editor.create_node_by_name_at(fill_definition(), 30, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 40, 0).await;
	wire_run(&mut editor, &[source, upper, dot, lower, consumer]);

	shake_nodes(&mut editor, vec![upper, lower]).await;

	assert_eq!(
		feeding(&editor, consumer),
		Some(OutputConnector::node(source, 0)),
		"the flow should close the gap the shaken nodes leave"
	);
	assert_eq!(
		feeding(&editor, dot),
		Some(OutputConnector::node(upper, 0)),
		"the wire between the shaken nodes should come along whole"
	);
	assert_eq!(feeding(&editor, lower), Some(OutputConnector::node(dot, 0)));
}

#[tokio::test]
async fn shaking_a_node_along_with_its_dot_still_hands_the_dot_its_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let shaken = editor.create_node_by_name_at(fill_definition(), 10, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 20, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 30, 0).await;
	wire_run(&mut editor, &[source, shaken, dot, consumer]);

	shake_nodes(&mut editor, vec![shaken, dot]).await;

	assert_eq!(
		feeding(&editor, dot),
		Some(OutputConnector::node(source, 0)),
		"a dot bends only its own wire, so it stays on it even when selected"
	);
	assert_eq!(feeding(&editor, consumer), Some(OutputConnector::node(dot, 0)));
	assert_eq!(feeding(&editor, shaken), None);
}

#[tokio::test]
async fn hiding_an_input_fed_through_a_dot_takes_the_dot_with_its_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 10, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	wire_run(&mut editor, &[source, dot]);
	let hidden_input = InputConnector::node_at_index(consumer, 1);
	editor.active_document_mut().network_interface.create_wire(&OutputConnector::primary_output(dot), &hidden_input, &[]);

	editor
		.handle_message(NodeGraphMessage::ExposeInput {
			input_connector: hidden_input,
			set_to_exposed: false,
			start_transaction: true,
		})
		.await;

	assert!(!exists(&editor, dot), "the dot should go with the wire the hidden input was fed by");
	assert!(editor.active_document().network_interface.upstream_output_connector(&hidden_input, &[]).is_none());
}

#[tokio::test]
async fn dropping_a_wire_back_on_the_input_it_was_picked_up_from_keeps_its_dot() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 10, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	wire_run(&mut editor, &[source, dot, consumer]);

	let input_position = editor
		.active_document()
		.network_interface
		.input_position(&InputConnector::primary_input(consumer), &[])
		.expect("the input should have a position");
	drag_in_graph(&mut editor, &[], input_position, input_position + DVec2::new(1., 0.)).await;

	assert!(exists(&editor, dot), "a wire put back where it was should keep its dot");
	assert_eq!(feeding(&editor, consumer), Some(OutputConnector::node(dot, 0)));
}

#[test]
fn a_passthrough_holding_a_value_is_removed_only_once_nothing_takes_it() {
	// A Passthrough holding a value rather than a wire, as a migration leaves in place of a removed node
	let (value_holder, consumer, other_consumer, unrelated) = (NodeId(1), NodeId(2), NodeId(3), NodeId(4));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(value_holder, dot_node(), &[]);
	for node_id in [consumer, other_consumer, unrelated] {
		network_interface.insert_node(node_id, plain_node(1), &[]);
	}
	for node_id in [consumer, other_consumer] {
		network_interface.set_input(&InputConnector::node_at_index(node_id, 0), NodeInput::node(value_holder, 0), &[]);
	}
	assert!(network_interface.is_redirect_dot(&value_holder, &[]));

	network_interface.delete_nodes(vec![unrelated], false, &[]);
	assert!(network_interface.document_node(&value_holder, &[]).is_some(), "an edit elsewhere should leave it alone");

	network_interface.disconnect_input(&InputConnector::node_at_index(other_consumer, 0), &[]);
	network_interface.remove_orphaned_dots(&[]);
	assert!(network_interface.document_node(&value_holder, &[]).is_some(), "it should stay while it still feeds a node");
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::node_at_index(consumer, 0), &[]),
		Some(OutputConnector::node(value_holder, 0))
	);

	network_interface.disconnect_input(&InputConnector::node_at_index(consumer, 0), &[]);
	network_interface.remove_orphaned_dots(&[]);
	assert!(network_interface.document_node(&value_holder, &[]).is_none(), "with nothing taking its output, it bends no wire");
	assert_interface_invariants(&network_interface, "after removing a dot holding a value that nothing takes");
}

#[tokio::test]
async fn reordering_a_chain_around_a_dot_takes_the_dot_with_its_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, near, far, _, _) = layer_with_chain(&mut editor).await;
	let dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: dot,
			input_connector: InputConnector::primary_input(near),
			x: 21,
			y: 11,
		})
		.await;
	assert_eq!(feeding(&editor, near), Some(OutputConnector::node(dot, 0)), "the dot should feed the near node: fixture is wrong");

	editor.active_document_mut().network_interface.reorder_chain_nodes(&[far], 0, &[]);

	assert!(!exists(&editor, dot), "the wire the dot bent is gone once its ends trade places");
	assert_eq!(feeding(&editor, far), Some(OutputConnector::node(near, 0)), "the chain should be reordered");
	assert_invariants(&editor, "after reordering a chain around a dot");
}

#[tokio::test]
async fn grouping_nodes_on_either_side_of_a_dot_takes_the_dot_inside() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let upper = editor.create_node_by_name_at(fill_definition(), 10, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 20, 0).await;
	let lower = editor.create_node_by_name_at(fill_definition(), 30, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 40, 0).await;
	wire_run(&mut editor, &[source, upper, dot, lower, consumer]);

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![upper, lower] }).await;
	editor.handle_message(NodeGraphMessage::MergeSelectedNodes).await;

	assert!(
		!exists(&editor, upper) && !exists(&editor, lower),
		"the unselected dot between them shouldn't stop the nodes from being grouped"
	);
	assert!(!exists(&editor, dot), "the dot should go inside with the wire it bends");
	let group = feeding(&editor, consumer).and_then(|output| output.node_id()).expect("the group should feed the consumer");
	assert_eq!(feeding(&editor, group), Some(OutputConnector::node(source, 0)));
}

#[tokio::test]
async fn duplicating_nodes_on_either_side_of_a_dot_in_their_flow_adds_no_dot() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let upper = editor.create_node_by_name_at(fill_definition(), 10, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 20, 0).await;
	let lower = editor.create_node_by_name_at(fill_definition(), 30, 0).await;
	wire_run(&mut editor, &[source, upper, dot, lower]);

	let copies = duplicate_selection(&mut editor, vec![upper, lower]).await;
	assert_eq!(copies.len(), 2, "each node should get a copy in the flow, and the dot none");

	let network_interface = &editor.active_document().network_interface;
	let dot_count = network_interface
		.document_network()
		.nodes
		.keys()
		.filter(|node_id| network_interface.is_redirect_dot(node_id, &[]))
		.count();
	assert_eq!(dot_count, 1, "the copies are spliced into the flow, where the one dot already bends the wire");

	let upper_copy = feeding(&editor, dot).and_then(|output| output.node_id()).expect("the dot should still be fed");
	assert!(copies.contains(&upper_copy), "the upper node's copy should be spliced in right after it, ahead of the dot");
	assert_eq!(feeding(&editor, upper_copy), Some(OutputConnector::node(upper, 0)));
}

/// Clicks at `from` and presses there again, then drags that second press of a double-click to `to`, both in the graph space of the network at `path`.
async fn double_press_drag_in_graph(editor: &mut EditorTestUtils, path: &[NodeId], from: DVec2, to: DVec2) {
	drag_in_graph(editor, path, from, from).await;
	drag_in_graph(editor, path, from, to).await;
}

/// Clicks twice at a point in the graph space of the document network, with the second press dragged by `second_press_drag`,
/// then double-clicks there, as the double-click arrives after the second release.
async fn double_click_in_graph(editor: &mut EditorTestUtils, point: DVec2, second_press_drag: DVec2) {
	double_press_drag_in_graph(editor, &[], point, point + second_press_drag).await;
	editor.handle_message(NodeGraphMessage::EnterNestedNetwork).await;
}

/// The middle of the longest segment of the wire feeding the input, in document network graph space.
fn wire_middle(network_interface: &NodeNetworkInterface, input: InputConnector) -> DVec2 {
	use kurbo::ParamCurveArclen;

	let (wire, _) = network_interface.vector_wire_from_input(&input, WireStyle::Direct, &[]).expect("the wire should have a path");
	let longest_segment = wire
		.segments()
		.max_by(|a, b| a.arclen(kurbo::DEFAULT_ACCURACY).total_cmp(&b.arclen(kurbo::DEFAULT_ACCURACY)))
		.expect("the wire should have a segment");
	let middle = kurbo::ParamCurve::eval(&longest_segment, 0.5);
	DVec2::new(middle.x, middle.y)
}

/// Double-clicks the middle of the wire feeding the input.
async fn double_click_wire(editor: &mut EditorTestUtils, input: InputConnector) {
	let middle = wire_middle(&editor.active_document().network_interface, input);
	double_click_in_graph(editor, middle, DVec2::ZERO).await;
}

/// The grid position of a redirect dot centered on the grid point nearest to the point, as its center sits a grid row below its position.
fn dot_position_centered_near(point: DVec2) -> IVec2 {
	(point / GRID_SIZE as f64).round().as_ivec2() - IVec2::Y
}

#[tokio::test]
async fn double_clicking_a_wire_adds_a_dot_even_after_a_node_was_dragged() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let elsewhere = editor.create_node_by_name_at(fill_definition(), 0, 20).await;
	wire_run(&mut editor, &[source, consumer]);

	// Drag a node unrelated to the wire, which ends the press that moved it
	let bounds = editor.active_document().network_interface.node_bounding_box(&elsewhere, &[]).expect("the node should have bounds");
	let center = (bounds[0] + bounds[1]) / 2.;
	drag_in_graph(&mut editor, &[], center, center + DVec2::new(72., 0.)).await;

	double_click_wire(&mut editor, InputConnector::primary_input(consumer)).await;

	let dot = feeding(&editor, consumer).and_then(|output| output.node_id()).expect("the consumer should be fed");
	assert!(
		editor.active_document().network_interface.is_redirect_dot(&dot, &[]),
		"double-clicking the wire should add a dot to it, however long ago a node was dragged"
	);
	assert_eq!(feeding(&editor, dot), Some(OutputConnector::node(source, 0)));
}

#[tokio::test]
async fn a_dot_over_a_node_is_pressed_rather_than_the_node_beneath() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let beneath = editor.create_node_by_name_at(fill_definition(), 10, 4).await;
	wire_run(&mut editor, &[source, consumer]);

	// Centered over the middle of the node beneath
	let dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: dot,
			input_connector: InputConnector::primary_input(consumer),
			x: 12,
			y: 5,
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	let dot_bounds = network_interface.node_bounding_box(&dot, &[]).expect("the dot should have bounds");
	let dot_center = (dot_bounds[0] + dot_bounds[1]) / 2.;
	let beneath_bounds = network_interface.node_bounding_box(&beneath, &[]).expect("the node should have bounds");
	assert!(
		beneath_bounds[0].cmple(dot_center).all() && dot_center.cmple(beneath_bounds[1]).all(),
		"the dot should sit over the node: fixture is wrong"
	);

	let node_graph_to_viewport = network_interface
		.network_metadata(&[])
		.expect("the network should have metadata")
		.persistent_metadata
		.navigation_metadata
		.node_graph_to_viewport;
	assert_eq!(network_interface.node_from_click(node_graph_to_viewport.transform_point2(dot_center), &[]), Some(dot));
}

#[tokio::test]
async fn double_clicking_a_subgraph_enters_it_unless_that_press_dragged_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	// In its node form, so the double-click lands on the body rather than a layer's name
	let subgraph = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	editor.active_document_mut().network_interface.set_to_node_or_layer(&subgraph, &[], false);

	let double_click_node = async |editor: &mut EditorTestUtils, second_press_drag: DVec2| {
		let bounds = editor.active_document().network_interface.node_bounding_box(&subgraph, &[]).expect("the node should have bounds");
		double_click_in_graph(editor, (bounds[0] + bounds[1]) / 2., second_press_drag).await;
	};

	double_click_node(&mut editor, DVec2::new(72., 0.)).await;
	assert!(
		editor.active_document().selection_network_path().is_empty(),
		"a double-click with a press that moved the node shouldn't enter it"
	);

	double_click_node(&mut editor, DVec2::new(2., 0.)).await;
	assert_eq!(
		editor.active_document().selection_network_path(),
		&[subgraph],
		"a double-click that jitters without moving the node should enter it"
	);
}

#[tokio::test]
async fn double_press_dragging_a_wire_drags_the_dot_it_adds() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	wire_run(&mut editor, &[source, consumer]);

	let middle = wire_middle(&editor.active_document().network_interface, InputConnector::primary_input(consumer));
	double_press_drag_in_graph(&mut editor, &[], middle, middle + DVec2::new(72., 48.)).await;

	let dot = feeding(&editor, consumer).and_then(|output| output.node_id()).expect("the consumer should be fed");
	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.is_redirect_dot(&dot, &[]), "the second press should split the wire with a dot");
	assert_eq!(feeding(&editor, dot), Some(OutputConnector::node(source, 0)));
	assert_eq!(
		network_interface.position(&dot, &[]),
		Some(dot_position_centered_near(middle) + IVec2::new(3, 2)),
		"the press should go on to drag the dot it added"
	);

	assert_invariants(&editor, "after dragging a new dot off a wire");
}

#[tokio::test]
async fn dragging_a_dot_out_of_an_output_fans_its_wires_out_from_the_dot() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let upper = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let lower = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	let source_output = OutputConnector::node(source, 0);
	for consumer in [upper, lower] {
		editor
			.active_document_mut()
			.network_interface
			.create_wire(&source_output, &InputConnector::primary_input(consumer), &[]);
	}

	let output_position = editor
		.active_document()
		.network_interface
		.output_position(&source_output, &[])
		.expect("the output should have a position");
	double_press_drag_in_graph(&mut editor, &[], output_position, output_position + DVec2::new(96., 0.)).await;

	let [InputConnector::Node { node_id: dot, input_index: 0 }] = fed_inputs(&editor, &source_output, &[]).into_iter().collect::<Vec<_>>()[..] else {
		panic!("the output should feed only the dot's input");
	};
	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.is_redirect_dot(&dot, &[]));
	assert_eq!(
		fed_inputs(&editor, &OutputConnector::primary_output(dot), &[]),
		HashSet::from([InputConnector::primary_input(upper), InputConnector::primary_input(lower)]),
		"the wires the output fed should fan out from the dot"
	);
	assert_eq!(network_interface.position(&dot, &[]), Some(dot_position_centered_near(output_position) + IVec2::new(4, 0)));

	assert_invariants(&editor, "after dragging a dot out of an output");
}

#[tokio::test]
async fn dragging_a_dot_out_of_an_export_runs_its_wire_through_the_dot() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 0, 0).await;
	let path = vec![merge];
	editor.enter_editable_network(merge).await;

	let export = InputConnector::Export(0);
	let network_interface = &editor.active_document().network_interface;
	let upstream = network_interface.upstream_output_connector(&export, &path).expect("Merge's export should be fed by a node inside it");
	let export_position = network_interface.input_position(&export, &path).expect("the export should have a position");
	double_press_drag_in_graph(&mut editor, &path, export_position, export_position - DVec2::new(72., 0.)).await;

	let network_interface = &editor.active_document().network_interface;
	let dot = network_interface
		.upstream_output_connector(&export, &path)
		.and_then(|output| output.node_id())
		.expect("the export should be fed by a node");
	assert!(network_interface.is_redirect_dot(&dot, &path), "a dot should be dragged out of the export");
	assert_eq!(network_interface.upstream_output_connector(&InputConnector::primary_input(dot), &path), Some(upstream));

	assert_invariants(&editor, "after dragging a dot out of an export");
}

#[tokio::test]
async fn double_clicking_a_connector_without_dragging_leaves_its_wires_alone() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	wire_run(&mut editor, &[source, consumer]);
	let node_count = editor.active_document().network_interface.document_network().nodes.len();

	let output_position = editor
		.active_document()
		.network_interface
		.output_position(&OutputConnector::node(source, 0), &[])
		.expect("the output should have a position");
	double_click_in_graph(&mut editor, output_position, DVec2::ZERO).await;

	assert_eq!(editor.active_document().network_interface.document_network().nodes.len(), node_count, "no dot should be added");
	assert_eq!(feeding(&editor, consumer), Some(OutputConnector::node(source, 0)));
}

#[tokio::test]
async fn double_clicking_a_dot_dissolves_it_into_the_wires_it_bent() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 12, 0).await;
	let upper = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let lower = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	wire_run(&mut editor, &[source, dot, upper]);
	editor
		.active_document_mut()
		.network_interface
		.create_wire(&OutputConnector::primary_output(dot), &InputConnector::primary_input(lower), &[]);

	let bounds = editor.active_document().network_interface.node_bounding_box(&dot, &[]).expect("the dot should have bounds");
	double_click_in_graph(&mut editor, (bounds[0] + bounds[1]) / 2., DVec2::ZERO).await;

	assert!(!exists(&editor, dot), "double-clicking the dot should remove it");
	assert_eq!(
		fed_inputs(&editor, &OutputConnector::node(source, 0), &[]),
		HashSet::from([InputConnector::primary_input(upper), InputConnector::primary_input(lower)]),
		"the wires the dot bent should run straight from what fed it"
	);

	assert_invariants(&editor, "after double-clicking a dot");
}

#[tokio::test]
async fn imports_and_exports_keep_just_a_grid_cell_from_a_dot() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let subgraph = editor.create_empty_subgraph_at(0, 0).await;
	let path = [subgraph];
	editor.enter_editable_network(subgraph).await;

	// The grid columns of the imports and exports
	let import_export_columns = |editor: &EditorTestUtils| {
		let (import, export) = editor
			.active_document()
			.network_interface
			.import_export_position(&path)
			.expect("the imports and exports should have positions");
		(import.x / GRID_SIZE as i32, export.x / GRID_SIZE as i32)
	};
	let (import_column, export_column) = import_export_columns(&editor);

	let beside_import = editor.create_node_by_name_at(passthrough_definition(), import_column + 1, 0).await;
	let beside_export = editor.create_node_by_name_at(passthrough_definition(), export_column - 1, 0).await;
	assert_eq!(
		import_export_columns(&editor),
		(import_column, export_column),
		"dots a grid cell away shouldn't push the imports or exports"
	);

	editor.active_document_mut().network_interface.delete_nodes(vec![beside_import, beside_export], false, &path);
	editor.create_node_by_name_at(passthrough_definition(), import_column, 0).await;
	editor.create_node_by_name_at(passthrough_definition(), export_column, 0).await;
	assert_eq!(
		import_export_columns(&editor),
		(import_column - 1, export_column + 1),
		"dots right at the imports and exports should push them a grid cell away"
	);
}

#[tokio::test]
async fn previewing_keeps_the_dot_on_the_export_wire_and_outlasts_removing_other_dots() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let root = editor.create_node_by_name_at(fill_definition(), 0, 0).await;
	let previewed = editor.create_node_by_name_at(fill_definition(), 0, 10).await;
	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;
	let other_dot = editor.create_node_by_name_at(passthrough_definition(), 10, 20).await;
	let consumer = editor.create_node_by_name_at(fill_definition(), 20, 20).await;
	wire_run(&mut editor, &[source, other_dot, consumer]);
	editor
		.active_document_mut()
		.network_interface
		.create_wire(&OutputConnector::primary_output(root), &InputConnector::Export(0), &[]);
	let export_dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: export_dot,
			input_connector: InputConnector::Export(0),
			x: 20,
			y: 1,
		})
		.await;

	editor.handle_message(NodeGraphMessage::TogglePreview { node_id: previewed }).await;
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.disconnect_input(&InputConnector::primary_input(consumer), &[]);
	network_interface.remove_orphaned_dots(&[]);

	assert!(!exists(&editor, other_dot), "the dot left with nothing to feed should be removed");
	assert!(exists(&editor, export_dot), "the dot on the export's wire should stay while previewing");
	assert!(
		matches!(editor.active_document().network_interface.previewing(&[]), Previewing::Yes { .. }),
		"removing a dot outside the preview should leave it running"
	);

	editor.handle_message(NodeGraphMessage::TogglePreview { node_id: previewed }).await;
	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&InputConnector::Export(0), &[]),
		Some(OutputConnector::node(export_dot, 0)),
		"ending the preview should leave the export wired through the dot"
	);
	assert_invariants(&editor, "after previewing past a dot on the export's wire");
}

#[tokio::test]
async fn removing_an_import_removes_the_dot_that_fed_its_input_on_the_subgraph_node() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let merge = editor.create_node_by_name_at(merge_definition(), 20, 0).await;
	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let dot = editor.create_node_by_name_at(passthrough_definition(), 10, 0).await;
	wire_run(&mut editor, &[source, dot]);
	editor
		.active_document_mut()
		.network_interface
		.create_wire(&OutputConnector::primary_output(dot), &InputConnector::node_at_index(merge, 1), &[]);

	editor.enter_editable_network(merge).await;
	editor.handle_message(NodeGraphMessage::RemoveImport { import_index: 1 }).await;

	assert!(!exists(&editor, dot), "the dot fed only the removed input, so it should go with it");
	assert_invariants(&editor, "after removing an import fed through a dot");
}

#[tokio::test]
async fn a_new_layer_goes_beneath_a_dot_on_the_wire_into_the_export() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	editor.draw_rect(0., 0., 100., 100.).await;
	let top_layer = editor
		.active_document()
		.network_interface
		.upstream_output_connector(&InputConnector::Export(0), &[])
		.and_then(|output| output.node_id())
		.expect("the drawn layer should feed the export");
	assert!(
		editor.active_document().network_interface.can_bend_wire_into(&InputConnector::Export(0), &[]),
		"the wire from the top layer into the export should take a dot"
	);

	let dot = NodeId::new();
	editor
		.handle_message(NodeGraphMessage::InsertDotOnWire {
			node_id: dot,
			input_connector: InputConnector::Export(0),
			x: 20,
			y: -3,
		})
		.await;
	editor.draw_rect(200., 0., 300., 100.).await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::Export(0), &[]),
		Some(OutputConnector::node(dot, 0)),
		"the dot should stay on the wire into the export"
	);
	let new_layer = feeding(&editor, dot).and_then(|output| output.node_id()).expect("the dot should still be fed");
	assert!(new_layer != top_layer && network_interface.is_layer(&new_layer, &[]), "the new layer should go beneath the dot");
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::primary_input(new_layer), &[]),
		Some(OutputConnector::node(top_layer, 0)),
		"the new layer should stack straight onto the old top layer, with no dot on the stack wire between them"
	);
	assert_eq!(LayerNodeIdentifier::ROOT_PARENT.children(network_interface.document_metadata()).count(), 2);

	assert_invariants(&editor, "after adding a layer beneath a dot on the export's wire");
}

/// A point in node graph space on a root layer's visibility button, which sits at its right end.
fn visibility_button_point(editor: &EditorTestUtils, layer: NodeId) -> DVec2 {
	let network_interface = &editor.active_document().network_interface;
	let node_graph_to_viewport = network_interface.network_metadata(&[]).unwrap().persistent_metadata.navigation_metadata.node_graph_to_viewport;
	let [min, max] = network_interface.node_bounding_box(&layer, &[]).expect("the layer should have bounds");

	(0..=(max.x - min.x + 48.) as i32)
		.flat_map(|x| (0..=(max.y - min.y) as i32).map(move |y| min + DVec2::new(x as f64 - 24., y as f64)))
		.find(|&point| network_interface.layer_click_target_from_click(node_graph_to_viewport.transform_point2(point), LayerClickTargetTypes::Visibility, &[]) == Some(layer))
		.expect("the layer should have a visibility button")
}

/// Moves the pointer to a point in node graph space, as a hover or, with the left button held, a drag.
async fn move_in_graph(editor: &mut EditorTestUtils, point: DVec2, mouse_keys: MouseKeys) {
	let node_graph_to_viewport = editor
		.active_document()
		.network_interface
		.network_metadata(&[])
		.unwrap()
		.persistent_metadata
		.navigation_metadata
		.node_graph_to_viewport;
	let point = node_graph_to_viewport.transform_point2(point);

	editor.move_mouse(point.x, point.y, ModifierKeys::empty(), mouse_keys).await;
	if mouse_keys == MouseKeys::LEFT {
		editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	}
}

async fn press_in_graph(editor: &mut EditorTestUtils, point: DVec2) {
	move_in_graph(editor, point, MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: false,
			control_click: false,
			alt_click: false,
			right_click: false,
		})
		.await;
}

#[tokio::test]
async fn a_layer_visibility_button_toggles_when_released_over_it_or_dragged_off_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor.get_selected_layer().await.expect("the drawn rectangle should be selected").to_node();
	let eye = visibility_button_point(&editor, layer);
	let is_visible = |editor: &EditorTestUtils| editor.active_document().network_interface.is_visible(&layer, &[]);

	press_in_graph(&mut editor, eye).await;
	assert!(is_visible(&editor), "pressing the button shouldn't toggle it yet");
	editor.handle_message(NodeGraphMessage::PointerUp).await;
	assert!(!is_visible(&editor), "releasing over the button should hide the layer");

	press_in_graph(&mut editor, eye).await;
	move_in_graph(&mut editor, eye + DVec2::new(0., 240.), MouseKeys::LEFT).await;
	assert!(is_visible(&editor), "dragging off the button should toggle it without waiting for the release");
	editor.handle_message(NodeGraphMessage::PointerUp).await;
	assert!(is_visible(&editor), "releasing after dragging off the button shouldn't toggle it again");
}

#[tokio::test]
async fn dragging_from_a_layer_visibility_button_paints_the_ones_it_crosses_that_started_the_same() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let mut layers = Vec::new();
	for offset in [0., 200., 400.] {
		editor.draw_rect(offset, 0., offset + 100., 100.).await;
		layers.push(editor.get_selected_layer().await.expect("the drawn rectangle should be selected").to_node());
	}
	let (pressed, crossed, already_hidden) = (layers[0], layers[1], layers[2]);
	editor
		.handle_message(NodeGraphMessage::ToggleVisibility {
			node_id: already_hidden,
			network_path: Vec::new(),
		})
		.await;

	let [pressed_eye, crossed_eye, already_hidden_eye] = [pressed, crossed, already_hidden].map(|layer| visibility_button_point(&editor, layer));
	press_in_graph(&mut editor, pressed_eye).await;
	move_in_graph(&mut editor, crossed_eye, MouseKeys::LEFT).await;
	move_in_graph(&mut editor, already_hidden_eye, MouseKeys::LEFT).await;
	move_in_graph(&mut editor, pressed_eye, MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerUp).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(
		!network_interface.is_visible(&pressed, &[]),
		"the pressed layer should be hidden once, despite the drag returning to it"
	);
	assert!(!network_interface.is_visible(&crossed, &[]), "a visible layer the drag crosses should be hidden to match");
	assert!(!network_interface.is_visible(&already_hidden, &[]), "a hidden layer the drag crosses should stay hidden");

	editor.handle_message(DocumentMessage::Undo).await;
	let network_interface = &editor.active_document().network_interface;
	assert!(
		network_interface.is_visible(&pressed, &[]) && network_interface.is_visible(&crossed, &[]),
		"one undo should show every layer the drag hid"
	);
	assert!(!network_interface.is_visible(&already_hidden, &[]), "the undo shouldn't reach the earlier, separate hiding");
}

#[tokio::test]
async fn visibility_and_lock_toggles_made_in_an_open_transaction_undo_together() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let mut layers = Vec::new();
	for offset in [0., 200.] {
		editor.draw_rect(offset, 0., offset + 100., 100.).await;
		layers.push(editor.get_selected_layer().await.expect("the drawn rectangle should be selected").to_node());
	}

	// As the Layers panel does while dragging across its eye and lock buttons
	editor.handle_message(DocumentMessage::StartTransaction).await;
	for &node_id in &layers {
		editor.handle_message(NodeGraphMessage::ToggleVisibility { node_id, network_path: Vec::new() }).await;
		editor.handle_message(NodeGraphMessage::ToggleLocked { node_id, network_path: Vec::new() }).await;
	}
	editor.handle_message(DocumentMessage::EndTransaction).await;

	let network_interface = &editor.active_document().network_interface;
	assert!(layers.iter().all(|layer| !network_interface.is_visible(layer, &[]) && network_interface.is_locked(layer, &[])));

	editor.handle_message(DocumentMessage::Undo).await;
	let network_interface = &editor.active_document().network_interface;
	assert!(
		layers.iter().all(|layer| network_interface.is_visible(layer, &[]) && !network_interface.is_locked(layer, &[])),
		"one undo should revert every toggle made in the transaction"
	);
}

#[tokio::test]
async fn middle_clicking_a_node_in_the_graph_toggles_its_visibility_but_middle_dragging_only_pans() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor.get_selected_layer().await.expect("the drawn rectangle should be selected").to_node();
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;

	let is_visible = |editor: &EditorTestUtils| editor.active_document().network_interface.is_visible(&layer, &[]);
	let graph_pan = |editor: &EditorTestUtils| {
		editor
			.active_document()
			.network_interface
			.network_metadata(&[])
			.unwrap()
			.persistent_metadata
			.navigation_metadata
			.node_graph_ptz
			.pan
	};
	let layer_in_viewport = |editor: &EditorTestUtils| {
		let network_interface = &editor.active_document().network_interface;
		let [min, max] = network_interface.node_bounding_box(&layer, &[]).expect("the layer should have bounds");
		let node_graph_to_viewport = network_interface.network_metadata(&[]).unwrap().persistent_metadata.navigation_metadata.node_graph_to_viewport;

		(0..=(max.x - min.x) as i32)
			.map(|x| node_graph_to_viewport.transform_point2(DVec2::new(min.x + x as f64, (min.y + max.y) / 2.)))
			.find(|&point| network_interface.node_from_click(point, &[]) == Some(layer))
			.expect("the layer should be pressable")
	};
	let pointer_state = |position: DVec2, mouse_keys: MouseKeys| EditorPointerState {
		editor_position: position,
		mouse_keys,
		..Default::default()
	};

	// Pressed and released with a wobble too small to count as a drag
	let start = layer_in_viewport(&editor);
	editor.mousedown(pointer_state(start, MouseKeys::MIDDLE), ModifierKeys::empty()).await;
	assert!(is_visible(&editor), "pressing the middle button shouldn't toggle the layer yet");
	editor.mouseup(pointer_state(start + DVec2::new(2., 0.), MouseKeys::empty()), ModifierKeys::empty()).await;
	assert!(!is_visible(&editor), "a middle click on the layer should hide it");

	// Dragged away and back before the release
	let start = layer_in_viewport(&editor);
	let pan_before = graph_pan(&editor);
	editor.mousedown(pointer_state(start, MouseKeys::MIDDLE), ModifierKeys::empty()).await;
	editor.move_mouse(start.x + 40., start.y, ModifierKeys::empty(), MouseKeys::MIDDLE).await;
	assert_ne!(graph_pan(&editor), pan_before, "a middle drag should pan the graph");
	editor.move_mouse(start.x, start.y, ModifierKeys::empty(), MouseKeys::MIDDLE).await;
	editor.mouseup(pointer_state(start, MouseKeys::empty()), ModifierKeys::empty()).await;
	assert!(!is_visible(&editor), "a middle drag shouldn't toggle the layer, even if released where it was pressed");

	editor.handle_message(DocumentMessage::Undo).await;
	assert!(is_visible(&editor), "one undo should revert the middle click");
}

#[tokio::test]
async fn shift_clicking_a_selected_node_in_the_graph_ends_its_press() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let clicked = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let other = editor.create_node_by_name_at(rectangle_definition(), 0, 10).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![clicked, other] }).await;

	let network_interface = &editor.active_document().network_interface;
	let [min, max] = network_interface.node_bounding_box(&clicked, &[]).expect("the node should have bounds");
	let other_position = network_interface.position(&other, &[]);
	let center = (min + max) / 2.;

	move_in_graph(&mut editor, center, MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: true,
			control_click: false,
			alt_click: false,
			right_click: false,
		})
		.await;
	editor.handle_message(NodeGraphMessage::PointerUp).await;
	move_in_graph(&mut editor, center + DVec2::new(240., 240.), MouseKeys::empty()).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;

	let document = editor.active_document();
	let selected_nodes = document.network_interface.selected_nodes_in_nested_network(&[]).expect("the network should have a selection");
	assert_eq!(
		selected_nodes.selected_nodes().copied().collect::<Vec<_>>(),
		vec![other],
		"the Shift-click should deselect the clicked node"
	);
	assert_eq!(
		document.network_interface.transaction_status(),
		TransactionStatus::Finished,
		"the press shouldn't leave a transaction open"
	);
	assert_eq!(
		document.network_interface.position(&other, &[]),
		other_position,
		"hovering after the release shouldn't drag the selection"
	);
}

#[tokio::test]
async fn chain_nodes_pasted_loose_keep_the_wire_and_dot_between_them() {
	for select_the_dot in [false, true] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (_, near, far, _, _) = layer_with_chain(&mut editor).await;
		let dot = NodeId::new();
		editor
			.handle_message(NodeGraphMessage::InsertDotOnWire {
				node_id: dot,
				input_connector: InputConnector::primary_input(near),
				x: 20,
				y: 11,
			})
			.await;

		let selection = if select_the_dot { vec![far, dot, near] } else { vec![far, near] };
		let clipboard = copy_in_graph(&mut editor, selection).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() }).await;
		let pasted = paste(&mut editor, clipboard).await;

		let network_interface = &editor.active_document().network_interface;
		assert_eq!(pasted.len(), 3, "both nodes and the dot between them should be pasted");
		let dot_copy = *pasted.iter().find(|node_id| network_interface.is_redirect_dot(node_id, &[])).expect("the dot should come along");
		let far_copy = feeding(&editor, dot_copy).and_then(|output| output.node_id()).expect("the copied dot should be fed");
		let near_copy = *pasted
			.iter()
			.find(|node_id| feeding(&editor, **node_id) == Some(OutputConnector::node(dot_copy, 0)))
			.expect("the copied dot should feed a copy");
		assert!(pasted.contains(&far_copy) && far_copy != far, "the copied dot should be fed by the far node's copy");
		assert_ne!(near_copy, near);

		assert_invariants(&editor, "after pasting chain nodes loose");
	}
}

#[tokio::test]
async fn a_press_right_after_dragging_a_wire_out_of_an_output_drags_another_wire() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let source = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	let upper = editor.create_node_by_name_at(fill_definition(), 20, 0).await;
	let lower = editor.create_node_by_name_at(fill_definition(), 20, 10).await;
	wire_run(&mut editor, &[source, upper]);

	let network_interface = &editor.active_document().network_interface;
	let output_position = network_interface.output_position(&OutputConnector::node(source, 0), &[]).expect("the output should have a position");
	let lower_input_position = network_interface.input_position(&InputConnector::primary_input(lower), &[]).expect("the input should have a position");

	// The first press drags a wire away to empty space, so it isn't a click that a second press could turn into a double-click
	drag_in_graph(&mut editor, &[], output_position, output_position + DVec2::new(0., 480.)).await;
	drag_in_graph(&mut editor, &[], output_position, lower_input_position).await;

	assert_eq!(feeding(&editor, lower), Some(OutputConnector::node(source, 0)), "the second press should drag a wire, not a dot");
	assert_eq!(feeding(&editor, upper), Some(OutputConnector::node(source, 0)));
}

/// Opens a new subgraph with one node inside, which is all that lies between its import and its export.
async fn subgraph_holding_one_node(editor: &mut EditorTestUtils) -> (NodeId, NodeId) {
	let subgraph = editor.create_empty_subgraph_at(0, 0).await;
	editor.enter_editable_network(subgraph).await;
	editor.handle_message(NodeGraphMessage::AddImport).await;
	editor.handle_message(NodeGraphMessage::AddPrimaryExport).await;

	let node = editor.create_node_by_name_at(fill_definition(), 10, 0).await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::Import(0),
			input_connector: InputConnector::primary_input(node),
		})
		.await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(node),
			input_connector: InputConnector::Export(0),
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::Export(0), &[subgraph]),
		Some(OutputConnector::primary_output(node)),
		"the node should feed the subgraph's export: fixture is wrong"
	);
	assert_eq!(
		network_interface.upstream_output_connector(&InputConnector::primary_input(node), &[subgraph]),
		Some(OutputConnector::Import(0)),
		"the subgraph's import should feed the node: fixture is wrong"
	);

	(subgraph, node)
}

/// The redirect dot carrying the subgraph's import out its export, if that's what joins them.
fn dot_between_import_and_export(editor: &EditorTestUtils, subgraph: NodeId) -> Option<NodeId> {
	let network_interface = &editor.active_document().network_interface;
	let path = [subgraph];
	let dot = network_interface.upstream_output_connector(&InputConnector::Export(0), &path)?.node_id()?;

	let joins_them = network_interface.is_redirect_dot(&dot, &path) && network_interface.upstream_output_connector(&InputConnector::primary_input(dot), &path) == Some(OutputConnector::Import(0));
	joins_them.then_some(dot)
}

#[tokio::test]
async fn deleting_the_only_node_between_an_import_and_export_leaves_a_dot_joining_them() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, node) = subgraph_holding_one_node(&mut editor).await;

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;

	assert!(!exists_in(&editor, node, &[subgraph]), "the node should be deleted");
	assert!(
		dot_between_import_and_export(&editor, subgraph).is_some(),
		"deleting should dissolve the node from the flow as shaking does, keeping the import wired out through a dot"
	);
}

#[tokio::test]
async fn deleting_the_dot_between_an_import_and_export_puts_a_new_one_in_its_place() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, node) = subgraph_holding_one_node(&mut editor).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;
	let dot = dot_between_import_and_export(&editor, subgraph).expect("deleting the node should have left a dot");

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![dot] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;

	assert!(!exists_in(&editor, dot, &[subgraph]), "the dot should be deleted");
	let replacement = dot_between_import_and_export(&editor, subgraph).expect("a network needs a node to carry its import out, so a new dot should take the old one's place");
	assert_ne!(replacement, dot);
}

/// Wires the subgraph's one node into a second export too, so the node carries its import out of both exports.
async fn feed_a_second_export(editor: &mut EditorTestUtils, node: NodeId) {
	editor.handle_message(NodeGraphMessage::AddSecondaryExport).await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(node),
			input_connector: InputConnector::Export(1),
		})
		.await;
}

/// The redirect dot carrying the subgraph's import out of both its exports, if one dot fans out to them and it's the only dot there.
fn one_dot_fanning_out_to_both_exports(editor: &EditorTestUtils, subgraph: NodeId) -> Option<NodeId> {
	let dot = dot_between_import_and_export(editor, subgraph)?;
	let network_interface = &editor.active_document().network_interface;
	let path = [subgraph];

	let feeds_both = network_interface.upstream_output_connector(&InputConnector::Export(1), &path) == Some(OutputConnector::node(dot, 0));
	let dot_count = network_interface
		.nested_network(&path)?
		.nodes
		.keys()
		.filter(|node_id| network_interface.is_redirect_dot(node_id, &path))
		.count();
	(feeds_both && dot_count == 1).then_some(dot)
}

#[tokio::test]
async fn deleting_what_joins_an_import_to_two_exports_leaves_one_dot_fanning_out_to_both() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, node) = subgraph_holding_one_node(&mut editor).await;
	feed_a_second_export(&mut editor, node).await;

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;
	let dot = one_dot_fanning_out_to_both_exports(&editor, subgraph).expect("deleting the node should leave one dot feeding both exports");

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![dot] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;
	let replacement = one_dot_fanning_out_to_both_exports(&editor, subgraph).expect("deleting the dot should put one new dot in its place, still feeding both exports");
	assert_ne!(replacement, dot);
}

#[tokio::test]
async fn shaking_out_what_joins_an_import_to_two_exports_leaves_one_dot_fanning_out_to_both() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, node) = subgraph_holding_one_node(&mut editor).await;
	feed_a_second_export(&mut editor, node).await;

	shake_nodes_in(&mut editor, &[subgraph], vec![node]).await;

	assert!(
		one_dot_fanning_out_to_both_exports(&editor, subgraph).is_some(),
		"shaking the node out should leave one dot feeding both exports"
	);
}

#[test]
fn a_wire_is_found_near_its_path_but_not_away_from_it() {
	let (source, consumer) = (NodeId(1), NodeId(2));
	let mut network_interface = NodeNetworkInterface::default();
	network_interface.insert_node(source, plain_node(1), &[]);
	network_interface.insert_node(consumer, plain_node(1), &[]);
	network_interface.set_absolute_position(&source, IVec2::new(0, 0), &[]);
	network_interface.set_absolute_position(&consumer, IVec2::new(12, 6), &[]);
	network_interface.set_input(&InputConnector::node_at_index(consumer, 0), NodeInput::node(source, 0), &[]);

	let input = InputConnector::node_at_index(consumer, 0);
	let on_wire = wire_middle(&network_interface, input);

	assert_eq!(network_interface.wire_input_from_point(on_wire, 6., WireStyle::Direct, &[]), Some(input));
	assert_eq!(network_interface.wire_input_from_point(on_wire + DVec2::new(0., 200.), 6., WireStyle::Direct, &[]), None);
}

#[tokio::test]
async fn undoing_a_nudge_keeps_the_node_it_moved() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;
	editor.handle_message(NodeGraphMessage::NudgeSelectedNodes { direction: Direction::Right }).await;

	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(editor.active_document().network_interface.position(&node, &[]), Some(IVec2::ZERO));

	editor.handle_message(DocumentMessage::Undo).await;
	assert!(editor.active_document().network_interface.document_network().nodes.is_empty());
}

#[tokio::test]
async fn undoing_right_after_creating_a_node_removes_only_that_node() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let kept = editor.create_node_by_name_at(rectangle_definition(), 0, 0).await;
	editor.create_node_by_name_at(rectangle_definition(), 5, 0).await;

	editor.handle_message(DocumentMessage::Undo).await;

	let nodes = &editor.active_document().network_interface.document_network().nodes;
	assert_eq!(nodes.keys().copied().collect::<Vec<_>>(), vec![kept]);
}

#[tokio::test]
async fn resting_a_wire_on_an_exposed_input_reveals_nothing_that_would_move_it_from_under_the_pointer() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	// A viewport around the graph keeps auto-panning from moving the view while the wire rests
	editor.set_viewport_size(DVec2::ZERO, DVec2::splat(4000.)).await;

	let number = editor
		.create_node_by_name_at(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::number::IDENTIFIER), 0, 10)
		.await;
	let transform = editor
		.create_node_by_name_at(DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER), 20, 0)
		.await;
	let [translation, rotation, scale] = [1, 2, 3].map(|input_index| InputConnector::node_at_index(transform, input_index));
	editor
		.handle_message(NodeGraphMessage::ExposeInput {
			input_connector: rotation,
			set_to_exposed: true,
			start_transaction: true,
		})
		.await;

	let exposed = |editor: &EditorTestUtils, input_connector: InputConnector| {
		matches!(
			editor.active_document().network_interface.input_from_connector(&input_connector, &[]),
			Some(NodeInput::Value { exposed: true, .. })
		)
	};
	let viewport_position = |editor: &EditorTestUtils, position: Option<DVec2>| {
		let network_interface = &editor.active_document().network_interface;
		let node_graph_to_viewport = network_interface
			.network_metadata(&[])
			.expect("the network should have metadata")
			.persistent_metadata
			.navigation_metadata
			.node_graph_to_viewport;
		node_graph_to_viewport.transform_point2(position.expect("the connector should have a position"))
	};

	// Drag a wire from Number's output and rest it on Rotation, which Translation would be revealed above
	let output = viewport_position(&editor, editor.active_document().network_interface.output_position(&OutputConnector::node(number, 0), &[]));
	let on_rotation = viewport_position(&editor, editor.active_document().network_interface.input_position(&rotation, &[]));
	editor.animation_frame(1000).await;
	editor.move_mouse(output.x, output.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	editor
		.handle_message(NodeGraphMessage::PointerDown {
			shift_click: false,
			control_click: false,
			alt_click: false,
			right_click: false,
		})
		.await;
	editor.move_mouse(on_rotation.x, on_rotation.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.animation_frame(1000 + WIRE_DRAG_NODE_EXPAND_DELAY_MILLISECONDS).await;
	assert!(!exposed(&editor, translation), "resting on Rotation shouldn't reveal Translation above it");

	// Resting on the node's title instead reveals the hidden inputs that can take a number
	let on_title = viewport_position(&editor, editor.active_document().network_interface.input_position(&InputConnector::node_at_index(transform, 0), &[])) + DVec2::new(48., 0.);
	editor.move_mouse(on_title.x, on_title.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.animation_frame(1000 + 2 * WIRE_DRAG_NODE_EXPAND_DELAY_MILLISECONDS).await;
	assert!(exposed(&editor, translation) && exposed(&editor, scale), "resting on the title should reveal Translation and Scale");

	// Dropping on Rotation, now a row lower, wires it and hides the revealed inputs again
	let on_rotation = viewport_position(&editor, editor.active_document().network_interface.input_position(&rotation, &[]));
	editor.move_mouse(on_rotation.x, on_rotation.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;
	editor.handle_message(NodeGraphMessage::PointerUp).await;

	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&rotation, &[]),
		Some(OutputConnector::node(number, 0)),
		"the wire should connect Rotation"
	);
	assert!(!exposed(&editor, translation) && !exposed(&editor, scale), "the unused revealed inputs should hide again");
}

#[tokio::test]
async fn the_evaluated_network_renders_the_previewed_node() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.toggle_preview(node, &[]);

	let evaluated = evaluated_network(network_interface);
	assert_eq!(
		evaluated.exports.first().and_then(|export| export.as_node()),
		Some(node),
		"The network being evaluated should export the previewed node"
	);
	assert_eq!(
		network_interface.document_network().exports.first().and_then(|export| export.as_node()),
		Some(artboard),
		"The document itself should be unchanged"
	);
}

#[test]
fn a_preview_written_by_the_rewiring_version_still_deserializes() {
	let stored = r#"{"Yes":{"root_node_to_restore":{"node_id":7,"output_index":1}}}"#;

	let previewing: Previewing = serde_json::from_str(stored).expect("a preview written by the rewiring version should deserialize");

	assert_eq!(
		previewing,
		Previewing::LegacyRewired {
			root_node_to_restore: Some(RootNode { node_id: NodeId(7), output_index: 1 })
		},
		"The stored preview should be read as one needing migration"
	);
}

#[test]
fn the_current_preview_shape_round_trips() {
	let previewing = Previewing::Yes {
		previewed: RootNode { node_id: NodeId(7), output_index: 1 },
	};

	let stored = serde_json::to_string(&previewing).expect("previewing should serialize");

	assert_eq!(serde_json::from_str::<Previewing>(&stored).expect("previewing should deserialize"), previewing);
}

#[tokio::test]
async fn migrating_a_rewired_preview_restores_the_export() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;

	// What the rewiring version saved: the export wired to the previewed node, and the artboard recorded to restore
	network_interface.create_wire(&OutputConnector::primary_output(node), &InputConnector::Export(0), &[]);
	let Some(mut network) = network_interface.network_mut(&[]) else {
		panic!("the document network should resolve")
	};
	network.set_previewing(Previewing::LegacyRewired {
		root_node_to_restore: Some(RootNode { node_id: artboard, output_index: 0 }),
	});

	network_interface.migrate_rewired_previews();

	assert_eq!(
		network_interface.document_network().exports.first().and_then(|export| export.as_node()),
		Some(artboard),
		"The export should be back to what the document recorded to restore"
	);
	assert_eq!(
		network_interface.previewing(&[]),
		Previewing::Yes {
			previewed: RootNode { node_id: node, output_index: 0 }
		},
		"The node the export had been moved to should become the preview"
	);
	assert_eq!(
		evaluated_network(network_interface).exports.first().and_then(|export| export.as_node()),
		Some(node),
		"What is evaluated should still be the previewed node, so the user sees what they saved"
	);
}

#[tokio::test]
async fn toggling_a_preview_changes_the_network_hash() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let before = network_interface.network_hash();

	network_interface.toggle_preview(node, &[]);
	let previewing = network_interface.network_hash();
	assert_ne!(before, previewing, "Starting a preview should change the hash, since it changes what is evaluated");

	network_interface.toggle_preview(node, &[]);
	assert_eq!(before, network_interface.network_hash(), "Ending the preview should return the hash to what it was");
}

#[tokio::test]
async fn toggling_a_node_to_a_layer_changes_the_network_hash() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	let before = network_interface.network_hash();

	network_interface.set_to_node_or_layer(&node, &[], true);
	assert_ne!(
		before,
		network_interface.network_hash(),
		"A new layer should change the hash, since it gives the runtime another thumbnail to render"
	);

	network_interface.set_to_node_or_layer(&node, &[], false);
	assert_eq!(before, network_interface.network_hash(), "Returning to a node should return the hash to what it was");
}

#[tokio::test]
async fn the_network_hash_is_stable_while_previewing() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.toggle_preview(node, &[]);

	let hash = network_interface.network_hash();
	for _ in 0..8 {
		assert_eq!(hash, network_interface.network_hash(), "Re-reading the hash of an unchanged document should give the same value");
	}
}

#[tokio::test]
async fn a_session_preview_of_a_removed_node_is_dropped() {
	use super::storage_metadata::{apply_network_view_settings, collect_network_view_settings};

	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let artboard = NodeId::new();
	editor.handle_message(new_artboard_message(artboard)).await;
	let node = editor.create_node_by_name_at(rectangle_definition(), 0, 20).await;

	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.toggle_preview(node, &[]);

	let network_ids = HashMap::from([(graph_craft::document::NetworkLocation::default(), document_graph_storage::NetworkId(0))]);
	let stored = collect_network_view_settings(network_interface, &network_ids);

	// As if another peer had removed the previewed node
	network_interface.delete_nodes(vec![node], false, &[]);
	apply_network_view_settings(network_interface, &network_ids, &stored);

	assert_eq!(
		network_interface.previewing(&[]),
		Previewing::No,
		"A preview naming a node the document no longer has should be dropped rather than restored"
	);
	assert_eq!(
		evaluated_network(network_interface).exports.first().and_then(|export| export.as_node()),
		Some(artboard),
		"The evaluated network should fall back to the document's own export"
	);
}

#[tokio::test]
async fn a_new_subgraph_is_its_own_definition() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let subgraph = editor.create_empty_subgraph_at(0, 0).await;
	let network_interface = &editor.active_document().network_interface;
	assert!(matches!(network_interface.implementation(&subgraph, &[]), Some(DocumentNodeImplementation::Definition(_))));
	assert_eq!(network_interface.reference(&subgraph, &[]), None, "it shouldn't name a catalog definition");
	assert_eq!(network_interface.display_name(&subgraph, &[]), "Subgraph");
}

#[tokio::test]
async fn cannot_preview_node_without_outputs() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let subgraph = editor.create_empty_subgraph_at(0, 0).await;
	let network_interface = &mut editor.active_document_mut().network_interface;

	assert_eq!(network_interface.number_of_outputs(&subgraph, &[]), 0);

	// Attempting to toggle preview on a node without outputs should not enable previewing
	network_interface.toggle_preview(subgraph, &[]);
	assert_eq!(network_interface.previewing(&[]), Previewing::No);
}

fn map_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::graphic::map::IDENTIFIER)
}

async fn layer_with_chain_and_unwired_map(editor: &mut EditorTestUtils) -> (NodeId, NodeId, NodeId) {
	let (layer, near, ..) = layer_with_chain(editor).await;
	editor
		.active_document_mut()
		.network_interface
		.create_wire(&OutputConnector::primary_output(layer), &InputConnector::Export(0), &[]);
	editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;

	let map = editor.create_node_by_name_at(map_definition(), 0, 30).await;
	(layer, near, map)
}

async fn drop_map_onto_chain(editor: &mut EditorTestUtils, layer: NodeId, map: NodeId) {
	editor
		.handle_message(NodeGraphMessage::InsertNodeBetween {
			node_id: map,
			input_connector: InputConnector::layer_secondary_input(layer),
			insert_node_input_index: 0,
		})
		.await;
}

#[tokio::test]
async fn dropping_a_map_node_onto_a_wire_feeds_it_the_matching_read_node() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, near, map) = layer_with_chain_and_unwired_map(&mut editor).await;

	drop_map_onto_chain(&mut editor, layer, map).await;

	let network_interface = &editor.active_document().network_interface;
	let Some(NodeInput::Node { node_id: read_node, .. }) = network_interface.input_from_connector(&InputConnector::node_at_index(map, 1), &[]).cloned() else {
		panic!("The Map node's mapped input should be fed by a new node");
	};
	assert_eq!(
		network_interface.reference(&read_node, &[]),
		Some(DefinitionIdentifier::ProtoNode(graphene_std::context::read_item::IDENTIFIER))
	);
	let output_type = network_interface.input_from_connector(&InputConnector::node_at_index(read_node, 1), &[]);
	assert_eq!(output_type.and_then(NodeInput::as_value).map(TaggedValue::ty), Some(graph_craft::item!(graphene_std::Vector)));

	let map_position = network_interface.position(&map, &[]).unwrap();
	let near_position = network_interface.position(&near, &[]).unwrap();
	let near_bottom = near_position.y + network_interface.node_height(&near, &[]) as i32;
	let read_node_position = network_interface.position(&read_node, &[]).unwrap();
	assert_eq!(read_node_position.x, map_position.x - crate::consts::NODE_CHAIN_WIDTH);
	assert!(
		read_node_position.y > near_bottom,
		"The Read node should sit below the Map node's content source rather than overlap it"
	);
	assert_invariants(&editor, "after dropping a Map node onto a wire");
}

#[test]
fn map_content_types_resolve_to_the_read_item_output_type_of_their_element() {
	use super::layout::read_item_output_type_for_content;
	use super::resolved_types::TypeSource;
	use graph_craft::{item, list};
	use graphene_std::list::Bundle;
	use graphene_std::{Graphic, Vector};

	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(list!(Vector))), Some(item!(Vector)));
	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(item!(Graphic))), Some(item!(Graphic)));
	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(list!(f64))), Some(item!(f64)));
	assert_eq!(read_item_output_type_for_content(&TypeSource::TaggedValue(list!(String))), Some(item!(String)));
	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(item!(Bundle<Vector>))), Some(item!(Vector)));
	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(list!(i64))), Some(item!(i64)));
	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(list!(bool))), Some(item!(bool)));

	assert_eq!(read_item_output_type_for_content(&TypeSource::Compiled(list!(graphene_std::blending::BlendMode))), None);
	assert_eq!(read_item_output_type_for_content(&TypeSource::Unknown), None);
}

#[tokio::test]
async fn dropping_a_map_node_onto_a_wire_keeps_its_wired_mapped_input() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (layer, _, map) = layer_with_chain_and_unwired_map(&mut editor).await;

	let mapped_source = NodeId::new();
	let mut read_item = resolve_proto_node_type(graphene_std::context::read_item::IDENTIFIER).unwrap().default_node_template();
	read_item.inputs[1] = NodeInput::type_default(graph_craft::item!(graphene_std::Vector), false);
	let network_interface = &mut editor.active_document_mut().network_interface;
	network_interface.insert_node(mapped_source, read_item, &[]);
	network_interface.create_wire(&OutputConnector::primary_output(mapped_source), &InputConnector::node_at_index(map, 1), &[]);
	let node_count = editor.active_document().network_interface.document_network().nodes.len();

	drop_map_onto_chain(&mut editor, layer, map).await;

	let network_interface = &editor.active_document().network_interface;
	assert_eq!(
		network_interface.input_from_connector(&InputConnector::node_at_index(map, 1), &[]),
		Some(&NodeInput::node(mapped_source, 0))
	);
	assert_eq!(network_interface.document_network().nodes.len(), node_count);
}

/// Pairs of layers in the root network whose boxes in the graph, which span their chains, intersect.
fn overlapping_layers(editor: &EditorTestUtils) -> Vec<(LayerNodeIdentifier, LayerNodeIdentifier)> {
	let document = editor.active_document();
	let layers: Vec<_> = document.metadata().all_layers().collect();
	let bounds = |layer: LayerNodeIdentifier| document.network_interface.node_bounding_box(&layer.to_node(), &[]).expect("a layer should have a box in the graph");

	let mut overlapping = Vec::new();
	for (index, &first) in layers.iter().enumerate() {
		for &second in &layers[index + 1..] {
			let ([first_min, first_max], [second_min, second_max]) = (bounds(first), bounds(second));
			if first_min.cmplt(second_max).all() && second_min.cmplt(first_max).all() {
				overlapping.push((first, second));
			}
		}
	}
	overlapping
}

async fn group_selected_layers(editor: &mut EditorTestUtils) {
	editor
		.handle_message(DocumentMessage::GroupSelectedLayers {
			group_folder_type: GroupFolderType::Layer,
		})
		.await;
}

#[tokio::test]
async fn grouping_the_top_layer_leaves_no_layers_overlapping_in_the_graph() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	editor.draw_rect(50., 50., 150., 150.).await;

	group_selected_layers(&mut editor).await;

	assert_eq!(overlapping_layers(&editor), Vec::new());
	assert_invariants(&editor, "after grouping the top layer");
}

#[tokio::test]
async fn grouping_a_group_moves_the_layer_below_it_past_all_of_its_contents() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	editor.draw_rect(50., 50., 150., 150.).await;
	let bottom = editor.active_document().metadata().all_layers().last().expect("the bottom rectangle should be a layer");
	editor.draw_rect(100., 100., 200., 200.).await;
	editor.handle_message(DocumentMessage::SelectAllLayers).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesRemove { nodes: vec![bottom.to_node()] }).await;
	group_selected_layers(&mut editor).await;
	assert_eq!(overlapping_layers(&editor), Vec::new(), "grouping the top two layers should leave none overlapping");

	group_selected_layers(&mut editor).await;

	assert_eq!(overlapping_layers(&editor), Vec::new());
	assert_invariants(&editor, "after grouping a group");
}

fn indent_below_parent(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Option<i32> {
	let interface = &editor.active_document().network_interface;
	let parent = layer.parent(interface.document_metadata())?;
	Some(interface.position(&parent.to_node(), &[])?.x - interface.position(&layer.to_node(), &[])?.x)
}

#[tokio::test]
async fn reordering_the_layers_of_a_group_keeps_them_indented_below_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.handle_message(new_artboard_message(NodeId::new())).await;
	for x in [0., 50., 100.] {
		editor.draw_rect(x, 0., x + 40., 40.).await;
	}

	let artboard = LayerNodeIdentifier::ROOT_PARENT
		.children(editor.active_document().metadata())
		.next()
		.expect("the artboard should be a layer");
	let top_two = artboard.children(editor.active_document().metadata()).take(2).map(LayerNodeIdentifier::to_node).collect();
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: top_two }).await;
	group_selected_layers(&mut editor).await;

	let group = artboard
		.children(editor.active_document().metadata())
		.next()
		.expect("the group should be the top layer of the artboard");
	for insert_index in [0, 2] {
		let moved = group.children(editor.active_document().metadata()).nth(1 - insert_index / 2).expect("the group should hold two layers");
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![moved.to_node()] }).await;
		editor.handle_message(DocumentMessage::MoveSelectedLayersTo { parent: group, insert_index }).await;

		for layer in group.children(editor.active_document().metadata()).chain([group]) {
			assert_eq!(indent_below_parent(&editor, layer), Some(LAYER_INDENT_OFFSET), "moving a layer to index {insert_index} of the group");
		}
	}
	assert_eq!(overlapping_layers(&editor), Vec::new());
}

#[tokio::test]
async fn releasing_a_drag_of_a_layer_in_a_stack_leaves_every_layer_where_the_drag_drew_it() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.handle_message(new_artboard_message(NodeId::new())).await;
	for x in [0., 50., 100., 150.] {
		editor.draw_rect(x, 0., x + 40., 40.).await;
	}
	let artboard = LayerNodeIdentifier::ROOT_PARENT
		.children(editor.active_document().metadata())
		.next()
		.expect("the artboard should be a layer");
	let third = artboard.children(editor.active_document().metadata()).nth(2).expect("the artboard should hold four layers");
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![third.to_node()] }).await;

	let interface = &mut editor.active_document_mut().network_interface;
	let layers: Vec<NodeId> = interface.document_network().nodes.keys().copied().filter(|node_id| interface.is_layer(node_id, &[])).collect();
	// Closed up as they are, the layers only move sideways when dragged without pushing
	let drags = [
		(OnContact::Push, IVec2::new(0, 3)),
		(OnContact::Push, IVec2::new(0, -2)),
		(OnContact::Push, IVec2::new(5, 0)),
		(OnContact::Stop, IVec2::new(5, 0)),
	];
	for (on_contact, offset) in drags {
		let before = interface.positions(layers.iter().copied(), &[]);
		interface.drag_selected_nodes(offset, on_contact, &[]);
		let dragging = interface.positions(layers.iter().copied(), &[]);
		interface.finish_drag(&[]);

		assert_ne!(dragging, before, "dragging by {offset} with {on_contact:?} should move the layers");

		assert_eq!(interface.positions(layers.iter().copied(), &[]), dragging, "dragging by {offset} with {on_contact:?}");
	}
}

#[tokio::test]
async fn adding_nodes_to_a_groups_chain_moves_its_layers_one_chain_width_left_each() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.handle_message(new_artboard_message(NodeId::new())).await;
	for x in [0., 50., 100.] {
		editor.draw_rect(x, 0., x + 40., 40.).await;
	}
	let artboard = LayerNodeIdentifier::ROOT_PARENT
		.children(editor.active_document().metadata())
		.next()
		.expect("the artboard should be a layer");
	let layers = artboard.children(editor.active_document().metadata()).map(LayerNodeIdentifier::to_node).collect();
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: layers }).await;
	group_selected_layers(&mut editor).await;
	let group = artboard
		.children(editor.active_document().metadata())
		.next()
		.expect("the group should be the top layer of the artboard");

	// Where each layer of the group is drawn, from the group
	let offsets = |editor: &EditorTestUtils| {
		let interface = &editor.active_document().network_interface;
		let group_position = interface.position(&group.to_node(), &[]).expect("the group is drawn");
		group
			.children(editor.active_document().metadata())
			.map(|layer| interface.position(&layer.to_node(), &[]).expect("every layer is drawn") - group_position)
			.collect::<Vec<_>>()
	};
	let before = offsets(&editor);
	assert_eq!(before[0], IVec2::new(-LAYER_INDENT_OFFSET, STACK_VERTICAL_GAP), "fixture is wrong");

	for added in 1..=2 {
		let node_type = DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::combine_paths::IDENTIFIER);
		editor.handle_message(NodeGraphMessage::CreateNodeInLayerWithTransaction { node_type, layer: group }).await;

		let shifted: Vec<IVec2> = before.iter().map(|offset| *offset - IVec2::new(NODE_CHAIN_WIDTH * added, 0)).collect();
		assert_eq!(offsets(&editor), shifted, "after adding {added} nodes to the group's chain");
		assert_invariants(&editor, &format!("after adding {added} nodes to the group's chain"));
	}
}

/// Merges a node of the network at `path`, which is open in the graph, into a subgraph and opens it, returning the subgraph and the merged node.
async fn merge_and_open(editor: &mut EditorTestUtils, path: &[NodeId], node: NodeId) -> (NodeId, NodeId) {
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node] }).await;
	editor.handle_message(NodeGraphMessage::MergeSelectedNodes).await;

	let selected = editor.active_document().network_interface.selected_nodes_in_nested_network(path).expect("the network should exist");
	let subgraph = *selected.selected_nodes().next().expect("the subgraph should be selected");
	editor.handle_message(DocumentMessage::EnterNestedNetwork { node_id: subgraph }).await;

	let subgraph_path = [path, &[subgraph]].concat();
	let network = editor.active_document().network_interface.nested_network(&subgraph_path).expect("the subgraph should have a network");
	assert_eq!(network.nodes.len(), 1, "the subgraph should hold only the merged node");
	let merged = *network.nodes.keys().next().expect("the subgraph should hold the merged node");

	(subgraph, merged)
}

/// Merges the middle node of a floating flow into a subgraph and opens it, returning the subgraph and the merged node.
async fn open_merged_subgraph(editor: &mut EditorTestUtils) -> (NodeId, NodeId) {
	let (_, _, middle, _) = floating_flow(editor).await;
	merge_and_open(editor, &[], middle).await
}

/// Asserts the registry staged from the recorded edits equals a conversion of the whole document.
fn assert_storage_matches_document(editor: &EditorTestUtils, context: &str) {
	let document = editor.active_document();
	let storage = document.storage().expect("the document should have storage");
	let network_interface = &document.network_interface;

	let metadata_view = super::storage_metadata::StorageMetadataView::new(network_interface);
	let resources = &document.resources.registry;
	let variables = document.network_interface.variables();
	let converted = document_graph_storage::Registry::convert_from_runtime(network_interface.document_network(), &metadata_view, resources, variables, storage.session().peer())
		.expect("the document should convert")
		.registry;

	assert!(
		storage.registry().value_equal(&converted),
		"the stored registry drifted from the document {context}:\n{}",
		crate::messages::portfolio::document::document_diff::diff_registries(storage.registry(), &converted)
	);
}

#[tokio::test]
async fn editing_inside_a_merged_subgraph_keeps_storage_in_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, middle) = open_merged_subgraph(&mut editor).await;

	// Stage the merge, then commit an edit inside it
	let (_, mut errors) = crate::test_utils::capture_logged_errors(|| editor.editor.handle_message(DocumentMessage::StartTransaction));
	editor
		.handle_message(NodeGraphMessage::DisconnectInput {
			input_connector: InputConnector::primary_input(middle),
		})
		.await;
	let (_, commit_errors) = crate::test_utils::capture_logged_errors(|| editor.editor.handle_message(DocumentMessage::EndTransaction));
	errors.extend(commit_errors);

	assert!(errors.is_empty(), "staging the merge and the edit after it should log nothing, but logged: {errors:#?}");
	let network_interface = &editor.active_document().network_interface;
	assert!(
		network_interface.upstream_output_connector(&InputConnector::primary_input(middle), &[subgraph]).is_none(),
		"the merged node should be disconnected from the import"
	);
}

#[tokio::test]
async fn shaking_a_node_out_inside_a_merged_subgraph_stages_cleanly() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, middle) = open_merged_subgraph(&mut editor).await;
	let path = vec![subgraph];

	// Press the merged node and drag it far below, clear of any wire it would be inserted into
	let network_interface = &editor.active_document().network_interface;
	let body = network_interface
		.input_position(&InputConnector::primary_input(middle), &path)
		.expect("The merged node should have a position")
		+ DVec2::new(48., 0.);
	let node_graph_to_viewport = network_interface
		.network_metadata(&path)
		.expect("The subgraph should have metadata")
		.persistent_metadata
		.navigation_metadata
		.node_graph_to_viewport;
	let (press, release) = (node_graph_to_viewport.transform_point2(body), node_graph_to_viewport.transform_point2(body + DVec2::new(0., 480.)));
	editor.move_mouse(press.x, press.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	let pointer_down = NodeGraphMessage::PointerDown {
		shift_click: false,
		control_click: false,
		alt_click: false,
		right_click: false,
	};
	let (_, mut errors) = crate::test_utils::capture_logged_errors(|| editor.editor.handle_message(pointer_down));
	editor.move_mouse(release.x, release.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.handle_message(NodeGraphMessage::PointerMove { shift: Key::Shift }).await;

	// Shaking aborts the drag back to where it began, which must not drop the merge that came before it
	editor.handle_message(NodeGraphMessage::ShakeNode).await;
	let (_, release_errors) = crate::test_utils::capture_logged_errors(|| editor.editor.handle_message(NodeGraphMessage::PointerUp));
	errors.extend(release_errors);

	assert!(errors.is_empty(), "the shake should stage without errors, but logged: {errors:#?}");
	assert_storage_matches_document(&editor, "after the shake");
	assert!(
		editor
			.active_document()
			.network_interface
			.upstream_output_connector(&InputConnector::primary_input(middle), &path)
			.is_none(),
		"the merged node should be shaken out of its flow"
	);
}

#[tokio::test]
async fn moving_an_import_wire_to_another_node_keeps_storage_in_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, node) = subgraph_holding_one_node(&mut editor).await;
	let other = editor.create_node_by_name_at(fill_definition(), 10, 6).await;

	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::primary_output(other),
			input_connector: InputConnector::primary_input(node),
		})
		.await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::Import(0),
			input_connector: InputConnector::primary_input(other),
		})
		.await;
	editor.handle_message(DocumentMessage::EndTransaction).await;

	// Including which inputs carry an import's type
	assert_storage_matches_document(&editor, "after moving the import's wire");
}

#[tokio::test]
async fn disconnecting_and_reconnecting_an_import_wire_in_one_drag_keeps_storage_in_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (subgraph, node) = subgraph_holding_one_node(&mut editor).await;

	// A wire dragged off its input disconnects it, then dropped back on the same input reconnects it, all in the drag's one commit
	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor
		.handle_message(NodeGraphMessage::DisconnectInput {
			input_connector: InputConnector::primary_input(node),
		})
		.await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::Import(0),
			input_connector: InputConnector::primary_input(node),
		})
		.await;
	editor.handle_message(DocumentMessage::EndTransaction).await;

	assert_storage_matches_document(&editor, "after reconnecting the import's wire");
	assert_eq!(
		editor.active_document().network_interface.upstream_output_connector(&InputConnector::primary_input(node), &[subgraph]),
		Some(OutputConnector::Import(0)),
		"the import should feed the node again"
	);
}

#[tokio::test]
async fn connecting_and_disconnecting_an_import_wire_in_one_drag_keeps_storage_in_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	subgraph_holding_one_node(&mut editor).await;
	let other = editor.create_node_by_name_at(fill_definition(), 10, 6).await;

	// The input starts out unwired, so the import's type is both gained and lost within the drag's one commit
	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::Import(0),
			input_connector: InputConnector::primary_input(other),
		})
		.await;
	editor
		.handle_message(NodeGraphMessage::DisconnectInput {
			input_connector: InputConnector::primary_input(other),
		})
		.await;
	editor.handle_message(DocumentMessage::EndTransaction).await;

	assert_storage_matches_document(&editor, "after disconnecting the import's wire again");
}

#[tokio::test]
async fn merging_a_node_into_a_subgraph_keeps_storage_in_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, middle, _) = floating_flow(&mut editor).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![middle] }).await;
	editor.handle_message(NodeGraphMessage::MergeSelectedNodes).await;

	// The merge is staged as the next undo step begins
	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor.handle_message(DocumentMessage::AbortTransaction).await;

	assert_storage_matches_document(&editor, "after the merge");
}

/// The document's graph and what storage holds of it.
type DocumentState = (graph_craft::document::NodeNetwork, document_graph_storage::Registry);

/// Ends the current undo step, so the next edit begins its own, and returns the state it left.
async fn finish_step(editor: &mut EditorTestUtils) -> DocumentState {
	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor.handle_message(DocumentMessage::AbortTransaction).await;
	assert_storage_matches_document(editor, "once the step is finished");

	let document = editor.active_document();
	let registry = document.storage().expect("the document should have storage").registry().clone();
	(document.network_interface.document_network().clone(), registry)
}

fn assert_state(editor: &EditorTestUtils, (network, registry): &DocumentState, context: &str) {
	let document = editor.active_document();
	assert_eq!(document.network_interface.document_network(), network, "the graph differs {context}");

	let stored = document.storage().expect("the document should have storage").registry();
	assert!(
		stored.value_equal(registry),
		"the stored registry differs {context}:\n{}",
		crate::messages::portfolio::document::document_diff::diff_registries(stored, registry)
	);
	assert_storage_matches_document(editor, context);
}

/// Undoes from the last of the states, each one undo step after the one before it, back to the first, then redoes to the last.
async fn assert_undo_and_redo_pass_through(editor: &mut EditorTestUtils, states: &[DocumentState]) {
	for (step, state) in states.iter().enumerate().rev().skip(1) {
		editor.handle_message(DocumentMessage::Undo).await;
		assert_state(editor, state, &format!("after undoing back to step {step}"));
	}
	for (step, state) in states.iter().enumerate().skip(1) {
		editor.handle_message(DocumentMessage::Redo).await;
		assert_state(editor, state, &format!("after redoing up to step {step}"));
	}
}

#[tokio::test]
async fn undoing_and_redoing_a_merge_and_the_edits_inside_it_restores_each_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, middle, _) = floating_flow(&mut editor).await;
	let mut states = vec![finish_step(&mut editor).await];

	let (_, merged) = merge_and_open(&mut editor, &[], middle).await;
	assert_ne!(merged, middle, "the merged node should get an ID of its own");
	states.push(finish_step(&mut editor).await);

	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor
		.handle_message(NodeGraphMessage::DisconnectInput {
			input_connector: InputConnector::primary_input(merged),
		})
		.await;
	editor.handle_message(DocumentMessage::EndTransaction).await;
	states.push(finish_step(&mut editor).await);

	editor.create_node_by_name_at(fill_definition(), 10, 6).await;
	states.push(finish_step(&mut editor).await);

	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![merged] }).await;
	editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: false }).await;
	states.push(finish_step(&mut editor).await);

	// First the edits inside the subgraph, then the merge along with them
	assert_undo_and_redo_pass_through(&mut editor, &states[1..]).await;
	assert_undo_and_redo_pass_through(&mut editor, &states).await;
}

#[tokio::test]
async fn undoing_and_redoing_a_merge_inside_a_merged_subgraph_restores_each_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	// A drawn shape is evaluated, so a graph left naming a missing node would fail to compile
	editor.draw_rect(0., 0., 100., 100.).await;
	let network_interface = &editor.active_document().network_interface;
	let fill = *network_interface
		.document_network()
		.nodes
		.keys()
		.find(|node_id| network_interface.reference(node_id, &[]) == Some(fill_definition()))
		.expect("the rectangle should have a Fill node");
	let mut states = vec![finish_step(&mut editor).await];

	let (subgraph, merged) = merge_and_open(&mut editor, &[], fill).await;
	states.push(finish_step(&mut editor).await);

	merge_and_open(&mut editor, &[subgraph], merged).await;
	states.push(finish_step(&mut editor).await);

	// First the inner merge, then both
	assert_undo_and_redo_pass_through(&mut editor, &states[1..]).await;
	assert_undo_and_redo_pass_through(&mut editor, &states).await;
}

#[tokio::test]
async fn removing_and_bringing_back_a_merge_in_history_keeps_its_nodes() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let (_, _, middle, _) = floating_flow(&mut editor).await;
	let (network_before, _) = finish_step(&mut editor).await;

	let (_, merged) = merge_and_open(&mut editor, &[], middle).await;
	finish_step(&mut editor).await;
	editor.active_document_mut().retire_storage_interaction();
	let storage = editor.active_document().storage().expect("the document should have storage");
	let merge_step = storage.session().head_rev().expect("the merge should be in history");

	// A later step edits the merged node
	editor.handle_message(DocumentMessage::StartTransaction).await;
	editor
		.handle_message(NodeGraphMessage::DisconnectInput {
			input_connector: InputConnector::primary_input(merged),
		})
		.await;
	editor.handle_message(DocumentMessage::EndTransaction).await;
	let (network_after, _) = finish_step(&mut editor).await;

	let change = LineChange::Remove;
	editor.handle_message(DocumentMessage::ChangeHistoryLine { rev: merge_step, change }).await;
	assert_eq!(
		editor.active_document().network_interface.document_network(),
		&network_before,
		"removing the merge should put the original node back in its flow"
	);

	let change = LineChange::Restore;
	editor.handle_message(DocumentMessage::ChangeHistoryLine { rev: merge_step, change }).await;
	assert_eq!(
		editor.active_document().network_interface.document_network(),
		&network_after,
		"bringing the merge back should bring back the merged node, as later edited"
	);
}
