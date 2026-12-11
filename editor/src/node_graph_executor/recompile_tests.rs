use crate::messages::portfolio::document::utility_types::network_interface::FlowType;
use crate::test_utils::test_prelude::*;
use glam::UVec2;
use graph_craft::document::NodeId;
use graph_executor::NodeKey;
use graphene_std::application_io::TimingInformation;
use std::collections::HashSet;

async fn compile_and_run(editor: &mut EditorTestUtils) {
	let portfolio = editor.portfolio_message_handler_mut();
	let document_id = portfolio.active_document_id.unwrap();
	let (executor, documents) = (&mut portfolio.executor, &mut portfolio.documents);
	let document = documents.get_mut(&document_id).unwrap();
	executor
		.submit_node_graph_evaluation(document, document_id, UVec2::ONE, 1., TimingInformation::default(), Vec::new(), true, DVec2::ZERO, None)
		.unwrap();
	editor.runtime.update();
	editor.runtime.run().await;
	editor.dispatch(Message::Wake);
}

/// The keys of the nodes compiled for the document node paths that pass `keep`. The runtime keeps the output of the network
/// an update replaces for one more update, so a first update clears the nodes of the graph before it.
async fn compiled_keys(editor: &mut EditorTestUtils, keep: impl Fn(&[NodeId]) -> bool) -> HashSet<NodeKey> {
	compile_and_run(editor).await;
	compile_and_run(editor).await;
	let network = editor.active_document().network_interface.document_network().clone();
	let keys = editor.runtime.compiled_keys(&editor.runtime.viewport, &network);
	keys.into_iter().filter(|(path, _)| keep(path)).map(|(_, key)| key).collect()
}

#[tokio::test]
async fn recompiling_keeps_the_keys_of_an_image_chain() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.create_raster_image(Image::new(16, 16, Color::BLUE), Some((0., 0.))).await;
	let layer = editor.get_selected_layer().await.expect("the dropped image should be selected").to_node();

	// The nodes feeding the image layer's content, which the resource node feeds
	let network_interface = &editor.active_document().network_interface;
	let chain: Vec<_> = network_interface
		.upstream_flow_back_from_nodes(vec![layer], &[], FlowType::HorizontalFlow)
		.filter(|&node| node != layer)
		.collect();
	let in_chain = |path: &[NodeId]| path.iter().any(|node| chain.contains(node));

	let all = compiled_keys(&mut editor, |_| true).await;
	assert_eq!(compiled_keys(&mut editor, |_| true).await, all, "compiling the same document again changed its node keys");
	let image_chain = compiled_keys(&mut editor, in_chain).await;
	assert!(!image_chain.is_empty(), "the image layer has no compiled content");

	// The new layer above takes the image layer as its input, a change downstream of the image
	editor.draw_rect(0., 0., 10., 10.).await;
	assert_eq!(
		compiled_keys(&mut editor, in_chain).await,
		image_chain,
		"an edit downstream of the image changed the image chain's node keys"
	);
}

#[tokio::test]
async fn the_runtime_follows_the_document_network_through_deltas() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 10., 10.).await;
	editor.draw_ellipse(20., 20., 40., 30.).await;
	let ellipse = editor.get_selected_layer().await.expect("the drawn ellipse should be selected");

	// Evaluating through the test utilities sends a changed copy of the network, so the runtime takes the whole network once more first
	compile_and_run(&mut editor).await;
	let delta_updates_before = editor.runtime.delta_updates;

	let edits: [(&str, Message); 3] = [
		("fading the ellipse", GraphOperationMessage::OpacitySet { layer: ellipse, opacity: 0.5 }.into()),
		("deleting the ellipse", DocumentMessage::DeleteSelectedLayers.into()),
		("undoing the deletion", DocumentMessage::Undo.into()),
	];
	for (edit, message) in edits {
		editor.dispatch(message);
		compile_and_run(&mut editor).await;

		let runtime_network = editor.runtime.executor.document(&editor.runtime.viewport);
		assert_eq!(runtime_network, Some(editor.active_document().network_interface.document_network()), "{edit}");
	}

	assert_eq!(editor.runtime.delta_updates - delta_updates_before, 3, "each edit reached the runtime as deltas");
}
