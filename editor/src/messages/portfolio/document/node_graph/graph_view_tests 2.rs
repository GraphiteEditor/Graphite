//! Tests of how the open node graph fits in with the rulers, the artwork behind it, and its nodes' context menu.

use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
use crate::messages::portfolio::document::node_graph::context_menus::context_menu_sections;
use crate::messages::portfolio::document::node_graph::graph_ui;
use crate::test_utils::test_prelude::*;
use ::graph_ui::wire::WireStyle;

const RULERS: DVec2 = DVec2::splat(17.);
const WINDOW: DVec2 = DVec2::new(1000., 800.);

async fn right_click(editor: &mut EditorTestUtils, at: DVec2) {
	let state = |mouse_keys| EditorPointerState {
		editor_position: at,
		mouse_keys,
		..Default::default()
	};
	editor.mousedown(state(MouseKeys::RIGHT), ModifierKeys::empty()).await;
	editor.mouseup(state(MouseKeys::empty()), ModifierKeys::empty()).await;
}

async fn editor_with_graph_open() -> EditorTestUtils {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.set_viewport_size(DVec2::ZERO, WINDOW).await;
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;
	editor
}

#[tokio::test]
async fn the_graph_has_no_rulers_but_leaves_them_on_for_the_artwork() {
	let mut editor = editor_with_graph_open().await;

	for (open, expected) in [(true, false), (false, true)] {
		editor.handle_message(DocumentMessage::GraphViewOverlay { open }).await;
		let sent = editor.handle_message(DocumentMessage::RenderRulers).await;
		let visible = sent.into_iter().find_map(|message| match message {
			FrontendMessage::UpdateDocumentRulers { visible, .. } => Some(visible),
			_ => None,
		});
		assert_eq!(visible, Some(expected));

		// The shortcut does nothing while there are no rulers to see
		editor.press(Key::KeyR, ModifierKeys::ALT).await;
		assert_eq!(editor.active_document().rulers_visible, open);
	}
}

#[tokio::test]
async fn the_artwork_stays_in_place_as_the_rulers_come_and_go() {
	// Where the document's origin is in the window
	let origin_in_window = |editor: &EditorTestUtils| {
		let (document, viewport) = (editor.active_document(), editor.viewport());
		let document_to_viewport = document
			.navigation_handler
			.calculate_offset_transform(viewport.center_in_viewport_space().into(), &document.document_ptz);
		document_to_viewport.translation + viewport.offset().into_dvec2()
	};

	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.set_viewport_beside_rulers(RULERS, WINDOW, RULERS).await;
	let started_at = origin_in_window(&editor);
	let pan = editor.active_document().document_ptz.pan;

	editor.set_viewport_size(DVec2::ZERO, WINDOW).await;
	assert_eq!(origin_in_window(&editor), started_at);
	editor.set_viewport_beside_rulers(RULERS, WINDOW, RULERS).await;
	assert_eq!(origin_in_window(&editor), started_at);
	assert_eq!(editor.active_document().document_ptz.pan, pan, "the view itself shouldn't change");

	// Fitting to bounds still centers them in what's visible, and zooming toward the pointer still keeps what's under it there
	let to_viewport = |editor: &EditorTestUtils, point: DVec2| {
		let document = editor.active_document();
		let document_to_viewport = document
			.navigation_handler
			.calculate_offset_transform(editor.viewport().center_in_viewport_space().into(), &document.document_ptz);
		document_to_viewport.transform_point2(point)
	};
	let bounds = [DVec2::new(100., 200.), DVec2::new(400., 300.)];
	editor.active_document_mut().document_ptz.flip = true;
	editor.handle_message(NavigationMessage::FitViewportToBounds { bounds, prevent_zoom_past_100: false }).await;
	assert!(editor.active_document().document_ptz.zoom() > 1., "a flipped view should still be filled");
	let visible_center = (WINDOW - RULERS) / 2.;
	assert!((to_viewport(&editor, DVec2::new(250., 250.)) - visible_center).abs().max_element() <= 1.);

	editor.move_mouse(RULERS.x + 200., RULERS.y + 150., ModifierKeys::empty(), MouseKeys::empty()).await;
	let document = editor.active_document();
	let document_to_viewport = document
		.navigation_handler
		.calculate_offset_transform(editor.viewport().center_in_viewport_space().into(), &document.document_ptz);
	let under_pointer = document_to_viewport.inverse().transform_point2(DVec2::new(200., 150.));
	editor.handle_message(NavigationMessage::CanvasZoomIncrease { center_on_mouse: true }).await;
	assert!((to_viewport(&editor, under_pointer) - DVec2::new(200., 150.)).abs().max_element() <= 1.);
}

#[tokio::test]
async fn a_nodes_context_menu_previews_it_and_ends_its_preview() {
	let preview_label = |editor: &EditorTestUtils| {
		let document = editor.active_document();
		let data = &document.node_graph_handler.context_menu.as_ref().expect("the node's menu should be open").context_menu_data;
		let sections = context_menu_sections(data, (0, 0));
		let entry = sections.iter().flatten().find(|entry| entry.value == "Preview").cloned().expect("the menu should offer a preview");
		(entry.label, entry.disabled)
	};

	let mut editor = editor_with_graph_open().await;
	let rectangle = DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::rectangle::IDENTIFIER);
	let node = editor.create_node_by_name_at(rectangle, 0, 0).await;
	let network_interface = &editor.active_document().network_interface;
	let [min, max] = network_interface.node_bounding_box(&node, &[]).unwrap();
	let node_graph_to_viewport = network_interface.network_metadata(&[]).unwrap().persistent_metadata.navigation_metadata.node_graph_to_viewport;
	let middle = node_graph_to_viewport.transform_point2((min + max) / 2.);

	right_click(&mut editor, middle).await;
	assert_eq!(preview_label(&editor), ("Preview".to_string(), false));

	editor.handle_message(NodeGraphMessage::TogglePreview { node_id: node }).await;
	right_click(&mut editor, middle).await;
	assert_eq!(preview_label(&editor), ("End Preview".to_string(), false));
}

#[tokio::test]
async fn the_graph_fades_out_in_place_as_the_rulers_return() {
	let origin_in_window = |editor: &EditorTestUtils| {
		let config = graph_ui::config(editor.active_document(), editor.viewport(), WireStyle::default()).expect("the graph should still be drawn");
		config.view.transform_point2(DVec2::ZERO) + editor.viewport().offset().into_dvec2()
	};

	let mut editor = editor_with_graph_open().await;
	let started_at = origin_in_window(&editor);

	// It has nothing to fade out until it has faded in
	for timestamp in [1000, 2000] {
		editor.handle_message(InputPreprocessorMessage::CurrentTime { timestamp }).await;
		editor.handle_message(NodeGraphMessage::AnimationTick).await;
	}
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: false }).await;
	assert_eq!(origin_in_window(&editor), started_at);
	editor.set_viewport_beside_rulers(RULERS, WINDOW, RULERS).await;
	assert_eq!(origin_in_window(&editor), started_at);
}
