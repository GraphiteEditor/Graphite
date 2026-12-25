//! Tests of placing a new node, which follows the pointer until it's placed or canceled.

use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
use crate::messages::portfolio::document::node_graph::graph_ui::{self, GraphName};
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, OutputConnector, TransactionStatus};
use crate::test_utils::test_prelude::*;
use ::graph_ui::animation::Glided;
use ::graph_ui::wire::WireStyle;
use graphene_std::uuid::NodeId;

fn rectangle() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::rectangle::IDENTIFIER)
}

fn fill() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER)
}

fn nodes(editor: &EditorTestUtils) -> Vec<NodeId> {
	editor.active_document().network_interface.document_network().nodes.keys().copied().collect()
}

fn placing(editor: &EditorTestUtils) -> Option<NodeId> {
	editor.active_document().node_graph_handler.placing_node.as_ref().map(|placing_node| placing_node.node_id)
}

/// Starts placing a node with the pointer over the open graph.
async fn start(editor: &mut EditorTestUtils, node_type: Option<DefinitionIdentifier>) -> NodeId {
	hover(editor, 200., 200.).await;
	editor.handle_message(NodeGraphMessage::StartPlacingNode { node_type }).await;
	placing(editor).expect("a node should be following the pointer")
}

async fn hover(editor: &mut EditorTestUtils, x: f64, y: f64) {
	editor.move_mouse(x, y, ModifierKeys::empty(), MouseKeys::empty()).await;
}

async fn click(editor: &mut EditorTestUtils, x: f64, y: f64, mouse_keys: MouseKeys, modifier_keys: ModifierKeys) {
	let state = |mouse_keys| EditorPointerState {
		editor_position: (x, y).into(),
		mouse_keys,
		..Default::default()
	};
	editor.mousedown(state(mouse_keys), modifier_keys).await;
	editor.mouseup(state(MouseKeys::empty()), modifier_keys).await;
}

async fn editor_with_graph_open() -> EditorTestUtils {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.set_viewport_size(DVec2::ZERO, DVec2::new(1000., 800.)).await;
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;
	editor
}

#[tokio::test]
async fn a_click_places_the_node_where_the_pointer_took_it() {
	let mut editor = editor_with_graph_open().await;
	let node = start(&mut editor, Some(rectangle())).await;
	assert!(!nodes(&editor).contains(&node), "it should stay out of the document until it's placed");

	// The click comes without the pointer moving there first, as a tap does
	click(&mut editor, 440., 248., MouseKeys::LEFT, ModifierKeys::empty()).await;

	assert_eq!(placing(&editor), None);
	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.selected_nodes().0, vec![node]);
	assert_eq!(network_interface.node_from_click(DVec2::new(440., 248.), &[]), Some(node));

	editor.handle_message(DocumentMessage::Undo).await;
	assert!(!nodes(&editor).contains(&node), "adding and placing the node should be one undo step");
}

#[tokio::test]
async fn it_glides_after_the_pointer_like_a_dragged_node() {
	let gliding = |editor: &EditorTestUtils, node| {
		let config = graph_ui::config(editor.active_document(), editor.viewport(), WireStyle::default()).expect("the graph should be open");
		config.glides.rows.contains_key(&Glided::Node(node))
	};

	let mut editor = editor_with_graph_open().await;
	let node = start(&mut editor, Some(rectangle())).await;
	assert!(!gliding(&editor, node), "it should appear at the pointer rather than glide there");

	hover(&mut editor, 440., 248.).await;
	assert!(gliding(&editor, node));

	click(&mut editor, 440., 248., MouseKeys::LEFT, ModifierKeys::empty()).await;
	assert_eq!(placing(&editor), None);
	assert!(gliding(&editor, node), "placing it midway should let it finish gliding");
}

#[tokio::test]
async fn escape_and_right_click_cancel_it() {
	for right_click in [false, true] {
		let mut editor = editor_with_graph_open().await;
		let selected = editor.create_node_by_name_at(rectangle(), 0, 0).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![selected] }).await;
		let before = nodes(&editor);

		start(&mut editor, Some(fill())).await;
		hover(&mut editor, 500., 400.).await;
		if right_click {
			click(&mut editor, 500., 400., MouseKeys::RIGHT, ModifierKeys::empty()).await;
		} else {
			editor.press(Key::Escape, ModifierKeys::empty()).await;
		}

		assert_eq!(placing(&editor), None);
		assert_eq!(nodes(&editor).len(), before.len());
		assert_eq!(editor.active_document().network_interface.selected_nodes().0, vec![selected], "the selection should stay as it was");
		assert!(editor.active_document().graph_view_overlay_open, "canceling shouldn't also close the graph");
	}
}

#[tokio::test]
async fn a_placed_subgraph_starts_being_renamed() {
	let editing_name = |editor: &EditorTestUtils| editor.active_document().node_graph_handler.graph_ui.editing_name;

	let mut editor = editor_with_graph_open().await;
	let subgraph = start(&mut editor, None).await;
	click(&mut editor, 300., 300., MouseKeys::LEFT, ModifierKeys::empty()).await;
	assert_eq!(editing_name(&editor), Some(GraphName::Node(subgraph)), "a click should start naming it");
	editor.handle_message(NodeGraphMessage::EndEditName { name: Some("My Node".to_string()) }).await;
	assert_eq!(editor.active_document().network_interface.display_name(&subgraph, &[]), "My Node");

	let subgraph = start(&mut editor, None).await;
	editor.press(Key::Enter, ModifierKeys::empty()).await;
	assert_eq!(editing_name(&editor), Some(GraphName::Node(subgraph)), "Enter should start naming it");
	editor.handle_message(NodeGraphMessage::EndEditName { name: None }).await;

	let count = nodes(&editor).len();
	let subgraph = start(&mut editor, None).await;
	click(&mut editor, 300., 300., MouseKeys::LEFT, ModifierKeys::ALT).await;
	assert_eq!(editing_name(&editor), Some(GraphName::Node(subgraph)), "an Alt-click should start naming it too");
	assert!(placing(&editor).is_some_and(|next| next != subgraph), "while the next follows the pointer");
	editor.handle_message(NodeGraphMessage::EndEditName { name: Some("Named".to_string()) }).await;
	assert!(placing(&editor).is_some(), "naming it shouldn't place or cancel the next");
	editor.press(Key::Escape, ModifierKeys::empty()).await;
	assert_eq!(
		editor.active_document().network_interface.display_name(&subgraph, &[]),
		"Named",
		"canceling the next should keep the name"
	);
	assert_eq!(nodes(&editor).len(), count + 1, "canceling the next should leave only the first");

	// The press placing the next one takes the focus from the name field, which saves the name before the release
	let subgraph = start(&mut editor, None).await;
	click(&mut editor, 300., 300., MouseKeys::LEFT, ModifierKeys::ALT).await;
	hover(&mut editor, 600., 500.).await;
	editor.left_mousedown(600., 500., ModifierKeys::empty()).await;
	editor.handle_message(NodeGraphMessage::EndEditName { name: Some("Saved".to_string()) }).await;
	editor.left_mouseup(600., 500., ModifierKeys::empty()).await;
	assert_eq!(placing(&editor), None, "the click should place the next");
	assert_eq!(nodes(&editor).len(), count + 3);
	assert_eq!(editor.active_document().network_interface.display_name(&subgraph, &[]), "Saved");
	editor.handle_message(NodeGraphMessage::EndEditName { name: None }).await;

	start(&mut editor, Some(rectangle())).await;
	click(&mut editor, 300., 300., MouseKeys::LEFT, ModifierKeys::empty()).await;
	assert_eq!(editing_name(&editor), None, "nodes that come with a name shouldn't");
}

#[tokio::test]
async fn panning_the_graph_does_not_place_it() {
	let mut editor = editor_with_graph_open().await;
	let node = start(&mut editor, Some(rectangle())).await;

	let view = |editor: &EditorTestUtils| {
		let network_metadata = editor.active_document().network_interface.network_metadata(&[]).unwrap();
		network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport.translation
	};
	let started_at = view(&editor);

	click(&mut editor, 200., 200., MouseKeys::MIDDLE, ModifierKeys::empty()).await;
	assert_eq!(placing(&editor), Some(node), "a middle click shouldn't place it");

	editor.key_down(Key::Space, ModifierKeys::empty()).await;
	editor.left_mousedown(200., 200., ModifierKeys::empty()).await;
	editor.move_mouse(260., 230., ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.left_mouseup(260., 230., ModifierKeys::empty()).await;
	assert_ne!(view(&editor), started_at, "the graph should have panned");
	editor.key_up(Key::Space, ModifierKeys::empty()).await;
	assert_eq!(placing(&editor), Some(node), "a Space drag shouldn't place it");
}

#[tokio::test]
async fn alt_click_goes_on_to_place_another() {
	let mut editor = editor_with_graph_open().await;
	let first = start(&mut editor, Some(rectangle())).await;

	click(&mut editor, 200., 200., MouseKeys::LEFT, ModifierKeys::ALT).await;
	let second = placing(&editor).expect("another node should be following the pointer");
	assert_ne!(first, second);
	click(&mut editor, 500., 400., MouseKeys::LEFT, ModifierKeys::ALT).await;
	assert_eq!(
		editor.active_document().network_interface.reference(&second, &[]),
		Some(rectangle()),
		"it should be another of the same kind"
	);
	let third = placing(&editor).expect("yet another node should be following the pointer");

	hover(&mut editor, 500., 400.).await;
	editor.press(Key::Escape, ModifierKeys::empty()).await;
	assert!(
		nodes(&editor).contains(&first) && nodes(&editor).contains(&second),
		"canceling the third should leave the others placed"
	);
	assert!(!nodes(&editor).contains(&third));
}

/// Starts placing a node by dragging it out of a button at `from`, and lets go at `to`.
async fn drag_out(editor: &mut EditorTestUtils, from: f64, to: f64) -> NodeId {
	let editor_mouse_state = EditorPointerState {
		editor_position: (from, 200.).into(),
		mouse_keys: MouseKeys::LEFT,
		..Default::default()
	};
	let modifier_keys = ModifierKeys::empty();
	editor.handle_message(InputPreprocessorMessage::PointerHeld { editor_mouse_state, modifier_keys }).await;
	editor.handle_message(NodeGraphMessage::StartPlacingNode { node_type: Some(rectangle()) }).await;
	let node = placing(editor).expect("a node should be following the pointer");

	assert!(editor.active_document().node_graph_handler.box_selection.is_none(), "nothing in the graph was pressed");

	// A quick drag can arrive as a single move
	editor.move_mouse(to, 200., ModifierKeys::empty(), MouseKeys::LEFT).await;
	editor.left_mouseup(to, 200., ModifierKeys::empty()).await;
	node
}

#[tokio::test]
async fn a_node_dragged_from_its_button_is_placed_only_over_the_graph() {
	// The button may be beside the graph or, in a ribbon, over it
	for from in [-20., 250.] {
		for (to, reaches_graph) in [(-60., false), (400., true)] {
			let mut editor = editor_with_graph_open().await;
			let node = drag_out(&mut editor, from, to).await;

			assert_eq!(placing(&editor), None);
			assert_eq!(nodes(&editor).contains(&node), reaches_graph, "dragged from {from} to {to}");
		}

		// Hardly moving is a click with a shaky hand
		let mut editor = editor_with_graph_open().await;
		let node = drag_out(&mut editor, from, from + 6.).await;
		assert_eq!(placing(&editor), Some(node), "a click at {from} should leave it following the pointer");
	}
}

#[tokio::test]
async fn a_new_layer_joins_the_selected_one_unless_dragged_out() {
	for (layer_selected, dragged) in [(false, false), (false, true), (true, false), (true, true)] {
		let mut editor = editor_with_graph_open().await;
		editor.handle_message(DocumentMessage::CreateEmptyFolder).await;
		if !layer_selected {
			editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		}
		let layers_before = editor.active_document().metadata().all_layers().count();

		if dragged {
			let editor_mouse_state = EditorPointerState {
				editor_position: (-20., 200.).into(),
				mouse_keys: MouseKeys::LEFT,
				..Default::default()
			};
			let modifier_keys = ModifierKeys::empty();
			editor.handle_message(InputPreprocessorMessage::PointerHeld { editor_mouse_state, modifier_keys }).await;
		}
		editor.handle_message(NodeGraphMessage::NewLayer).await;

		let joins = layer_selected && !dragged;
		let case = format!("layer selected: {layer_selected}, dragged: {dragged}");
		assert_eq!(placing(&editor).is_none(), joins, "{case}");
		assert_eq!(editor.active_document().metadata().all_layers().count(), layers_before + usize::from(joins), "{case}");
	}
}

#[tokio::test]
async fn commands_on_the_selection_wait_while_placing_and_canceling_keeps_redo() {
	let mut editor = editor_with_graph_open().await;
	let selected = editor.create_node_by_name_at(rectangle(), 0, 0).await;
	let undone = editor.create_node_by_name_at(fill(), 20, 0).await;
	editor.handle_message(DocumentMessage::Undo).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![selected] }).await;
	let position = editor.active_document().network_interface.position(&selected, &[]);

	let node = start(&mut editor, Some(rectangle())).await;
	for key in [Key::ArrowRight, Key::Delete, Key::Backspace] {
		editor.press(key, ModifierKeys::empty()).await;
	}
	editor.handle_message(ClipboardMessage::ReadSelection { content: None, cut: true }).await;
	assert_eq!(nodes(&editor), vec![selected]);
	assert_eq!(placing(&editor), Some(node));
	assert_eq!(editor.active_document().network_interface.position(&selected, &[]), position);

	editor.press(Key::Escape, ModifierKeys::empty()).await;
	assert_eq!(nodes(&editor).len(), 1);
	assert_eq!(editor.active_document().network_interface.transaction_status(), TransactionStatus::Finished);

	editor.handle_message(DocumentMessage::Redo).await;
	assert!(nodes(&editor).contains(&undone), "canceling should leave the undone step to redo");
}

#[tokio::test]
async fn it_lights_up_and_joins_the_wire_it_is_placed_on() {
	let mut editor = editor_with_graph_open().await;
	let source = editor.create_node_by_name_at(rectangle(), 0, 0).await;
	let target = editor.create_node_by_name_at(fill(), 20, 0).await;
	let target_input = InputConnector::node_at_index(target, 0);
	editor
		.handle_message(NodeGraphMessage::CreateWire {
			output_connector: OutputConnector::node(source, 0),
			input_connector: target_input,
		})
		.await;

	let network_interface = &editor.active_document().network_interface;
	let ends = [
		network_interface.output_position(&OutputConnector::node(source, 0), &[]).unwrap(),
		network_interface.input_position(&target_input, &[]).unwrap(),
	];
	let node_graph_to_viewport = network_interface.network_metadata(&[]).unwrap().persistent_metadata.navigation_metadata.node_graph_to_viewport;
	let middle = node_graph_to_viewport.transform_point2((ends[0] + ends[1]) / 2.);

	let node = start(&mut editor, Some(fill())).await;
	hover(&mut editor, middle.x, middle.y).await;
	assert!(editor.active_document().node_graph_handler.wire_insertion_preview.is_some(), "the wire should light up");

	click(&mut editor, middle.x, middle.y, MouseKeys::LEFT, ModifierKeys::empty()).await;
	let network_interface = &editor.active_document().network_interface;
	assert_eq!(network_interface.upstream_output_connector(&target_input, &[]), Some(OutputConnector::node(node, 0)));
}

#[tokio::test]
async fn enter_places_it() {
	let mut editor = editor_with_graph_open().await;
	let node = start(&mut editor, Some(rectangle())).await;
	editor.press(Key::Enter, ModifierKeys::empty()).await;

	assert_eq!(placing(&editor), None);
	assert!(nodes(&editor).contains(&node));
}

#[tokio::test]
async fn leaving_the_graph_cancels_it() {
	let active = |editor: &EditorTestUtils| editor.portfolio_message_handler().active_document_id.unwrap();
	let mut editor = editor_with_graph_open().await;
	let first = active(&editor);
	editor.new_document().await;
	let second = active(&editor);

	let ways_to_leave: [Message; 4] = [
		NodeGraphMessage::CancelPlacingNode.into(),
		DocumentMessage::GraphViewOverlay { open: false }.into(),
		PortfolioMessage::SelectDocument { document_id: second }.into(),
		PortfolioMessage::NewDocumentWithName { name: "Another".to_string() }.into(),
	];
	for leave in ways_to_leave {
		editor.handle_message(PortfolioMessage::SelectDocument { document_id: first }).await;
		editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;
		start(&mut editor, Some(rectangle())).await;

		editor.handle_message(leave.clone()).await;
		editor.handle_message(PortfolioMessage::SelectDocument { document_id: first }).await;
		assert_eq!(placing(&editor), None, "{leave:?}");
		assert!(nodes(&editor).is_empty(), "{leave:?}");
	}
}

#[tokio::test]
async fn undoing_its_network_being_editable_cancels_it() {
	let mut editor = editor_with_graph_open().await;
	let blend = editor.create_node_by_name_at(DefinitionIdentifier::Network("Blend".into()), 0, 0).await;
	editor.enter_editable_network(blend).await;
	start(&mut editor, Some(rectangle())).await;

	editor.handle_message(DocumentMessage::Undo).await;
	let document = editor.active_document();
	assert!(
		document.network_interface.is_read_only(document.breadcrumb_network_path()),
		"the graph should still show the network, now read-only"
	);
	assert_eq!(placing(&editor), None);

	editor.handle_message(DocumentMessage::GraphViewOverlay { open: false }).await;
	assert!(!editor.active_document().graph_view_overlay_open);
}

#[tokio::test]
async fn it_stays_under_a_still_pointer_as_the_graph_pans() {
	let mut editor = editor_with_graph_open().await;
	let node = start(&mut editor, Some(rectangle())).await;
	// Without running the graph, which would also bring it back to the pointer
	editor.dispatch(NavigationMessage::CanvasPan { delta: DVec2::new(0., -480.) });
	editor.dispatch(NodeGraphMessage::FinishPlacingNode);

	assert_eq!(editor.active_document().network_interface.node_from_click(DVec2::new(200., 200.), &[]), Some(node));
}

#[tokio::test]
async fn it_auto_pans_only_while_the_button_is_held() {
	let mut editor = editor_with_graph_open().await;
	let view = |editor: &EditorTestUtils| editor.active_document().network_interface.node_graph_ptz(&[]).unwrap().pan;
	start(&mut editor, Some(rectangle())).await;
	hover(&mut editor, 1100., 400.).await;
	assert!(!editor.active_document().node_graph_handler.auto_panning.is_active(), "it shouldn't auto-pan on the way to a panel");

	editor.left_mousedown(500., 400., ModifierKeys::empty()).await;
	editor.move_mouse(1100., 400., ModifierKeys::empty(), MouseKeys::LEFT).await;
	let started_at = view(&editor);
	editor.dispatch_animation_frame(1000);
	editor.dispatch_animation_frame(1100);
	assert_ne!(view(&editor), started_at, "it should auto-pan past the graph's edge");

	editor.press(Key::Escape, ModifierKeys::empty()).await;
	assert!(!editor.active_document().node_graph_handler.auto_panning.is_active());
	let stopped_at = view(&editor);
	editor.dispatch_animation_frame(1200);
	assert_eq!(view(&editor), stopped_at);
}

#[tokio::test]
async fn a_lost_drag_leaves_no_button_held() {
	let mut editor = editor_with_graph_open().await;
	for mouse_keys in [MouseKeys::LEFT, MouseKeys::empty()] {
		let editor_mouse_state = EditorPointerState {
			editor_position: (300., 300.).into(),
			mouse_keys,
			..Default::default()
		};
		let modifier_keys = ModifierKeys::empty();
		editor.handle_message(InputPreprocessorMessage::PointerHeld { editor_mouse_state, modifier_keys }).await;
	}

	editor.left_mousedown(300., 300., ModifierKeys::empty()).await;
	assert!(editor.active_document().node_graph_handler.box_selection.is_some(), "the next press should be heard");
}
