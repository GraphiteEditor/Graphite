use core_types::runtime::{AsyncRuntime, Spawn, Task};
use glam::DAffine2;
use graph_craft::application_io::resource::ResourceTable;
use graph_ui_types::GraphUiConfig;
use graph_ui_types::animation::Glides;
use graph_ui_types::highlights::Highlights;
use graph_ui_types::scene::GraphUiScene;
use graph_ui_types::wire::WireStyle;
use graphene_compiler_executor::{GraphRuntime, HostValues, Wrapping, registry_preprocessor};
use std::sync::Arc;
use variable_nodes::ResolvedVariables;

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

#[test]
fn the_node_graph_ui_compiles() {
	let config = GraphUiConfig {
		view: DAffine2::IDENTITY,
		fade_artwork: 1.,
		wire_in_progress: None,
		reorder_bar: None,
		box_selection: None,
		highlights: Highlights::default(),
		wire_style: WireStyle::default(),
		glides: Glides::default(),
		reveal: None,
	};
	let network = graph_ui::network(&GraphUiScene::default(), &config, &Arc::default());
	let host = HostValues {
		editor_api: Arc::default(),
		runtime: AsyncRuntime::new(Arc::new(NoSpawner)).handle(),
		resources: ResourceTable::default(),
		variables: ResolvedVariables::default(),
	};

	let mut graph = GraphRuntime::new(host, registry_preprocessor()).expect("the host values inject");
	let document = graph.add_document(Wrapping::Raw).expect("the document is added");
	graph.replace_document(&document, &network).expect("the network imports");
	graph.update();

	assert_eq!(graph.status(&document).map(|status| status.map(|_| ())), Some(Ok(())));
}
