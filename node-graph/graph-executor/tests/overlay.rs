use core_types::Poll;
use core_types::runtime::{AsyncRuntime, Spawn, Task};
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::{RenderOutput, RenderOutputType, TaggedValue};
use graph_craft::document::{DocumentNodeImplementation, NodeId, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graph_craft::util::DEMO_ART;
use graph_executor::{DocumentOverlay, GraphExecutor, GraphRuntimeExecutor, HostValues, LegacyGraphExecutor, Wrapping};
use graphene_std::application_io::RenderConfig;
use graphene_std::variable_types::ResolvedVariables;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn host() -> HostValues {
	HostValues {
		editor_api: Arc::default(),
		runtime: AsyncRuntime::new(Arc::new(NoSpawner)).handle(),
		resources: ResourceTable::default(),
		variables: ResolvedVariables::default(),
	}
}

fn open_demo(name: &str) -> (NodeNetwork, Vec<Vec<NodeId>>) {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	let document = futures::executor::block_on(document_loader::open_document(&path)).unwrap_or_else(|error| panic!("{name}: {error}"));
	(document.network, document.layers)
}

#[derive(Debug, PartialEq, Eq)]
struct Rendered {
	svg: String,
	click_target_layers: BTreeSet<NodeId>,
}

fn rendered(executor: &dyn GraphExecutor, graph: &graph_executor::GraphHandle) -> Rendered {
	let Ok(Poll::Final(TaggedValue::RenderOutput(RenderOutput {
		data: RenderOutputType::Svg { svg, .. },
		metadata,
		..
	}))) = executor.execute(graph, RenderConfig::default().into_context())
	else {
		panic!("the graph should render an SVG in one evaluation");
	};

	Rendered {
		svg: with_random_ids_numbered_by_appearance(&svg),
		click_target_layers: metadata.click_targets.into_keys().collect(),
	}
}

fn with_random_ids_numbered_by_appearance(svg: &str) -> String {
	const RANDOM_ID_MIN_DIGITS: usize = 15;

	let mut numbers: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
	let mut normalized = String::with_capacity(svg.len());
	let mut rest = svg;
	while let Some(start) = rest.find(|character: char| character.is_ascii_digit()) {
		let digits = rest[start..].find(|character: char| !character.is_ascii_digit()).unwrap_or(rest.len() - start);
		let (before, run, after) = (&rest[..start], &rest[start..start + digits], &rest[start + digits..]);

		normalized.push_str(before);
		if digits >= RANDOM_ID_MIN_DIGITS {
			let next = numbers.len();
			normalized.push('#');
			normalized.push_str(&numbers.entry(run).or_insert(next).to_string());
		} else {
			normalized.push_str(run);
		}
		rest = after;
	}
	normalized.push_str(rest);
	normalized
}

fn render_document(executor: &mut dyn GraphExecutor, network: NodeNetwork, overlay: &DocumentOverlay) -> Rendered {
	let graph = executor.register_graph(Wrapping::Render);
	executor.compile_document(&graph, network, overlay, &host()).expect("the edited demo compiles");
	rendered(executor, &graph)
}

type NewExecutor = fn() -> Box<dyn GraphExecutor>;

fn backends() -> [(&'static str, NewExecutor); 2] {
	[("legacy", || Box::new(LegacyGraphExecutor::default())), ("graph runtime", || Box::new(GraphRuntimeExecutor::default()))]
}

#[test]
fn the_overlay_writes_the_layer_paths_the_legacy_network_changes_write() {
	let mut mismatches = Vec::new();
	let mut demos_with_click_targets = 0;

	for name in DEMO_ART {
		let (network, layers) = open_demo(name);
		let overlay = DocumentOverlay { layers, ..Default::default() };

		let legacy = render_document(&mut LegacyGraphExecutor::default(), network.clone(), &overlay);
		let overlaid = render_document(&mut GraphRuntimeExecutor::default(), network, &overlay);

		demos_with_click_targets += usize::from(!legacy.click_target_layers.is_empty());
		if legacy != overlaid {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
	assert!(demos_with_click_targets > 0, "the demos have layers to trace clicks back to");
}

#[test]
fn hiding_a_layer_through_a_delta_renders_as_a_fresh_compile_of_the_hidden_layer() {
	let mut mismatches = Vec::new();

	for (backend, new_executor) in backends() {
		for name in DEMO_ART {
			let (network, layers) = open_demo(name);
			let Some(&layer) = layers.iter().find(|path| path.len() == 1).and_then(|path| path.first()) else {
				continue;
			};
			let overlay = DocumentOverlay { layers, ..Default::default() };
			let hide = RuntimeDelta::SetVisibility {
				network: None,
				node_id: layer,
				visible: false,
			};

			let mut edited = new_executor();
			let graph = edited.register_graph(Wrapping::Render);
			edited.compile_document(&graph, network.clone(), &overlay, &host()).expect("the demo compiles");
			edited.apply_deltas(&graph, std::slice::from_ref(&hide), &overlay, &host()).expect("the delta applies");

			let mut hidden = network;
			hide.apply_to(&mut hidden);
			let fresh = render_document(new_executor().as_mut(), hidden, &overlay);

			if rendered(edited.as_ref(), &graph) != fresh {
				mismatches.push((backend, name));
			}
		}
	}

	assert_eq!(mismatches, Vec::<(&str, &str)>::new());
}

#[test]
fn a_wire_to_a_missing_node_fails_to_compile_until_the_node_arrives() {
	let (network, layers) = open_demo(DEMO_ART[0]);
	let overlay = DocumentOverlay { layers, ..Default::default() };

	// The nodes that the document and the definition of its last layer are exported from
	let exported = |network: &NodeNetwork| network.exports[0].as_node().expect("the network exports a node");
	let layer = exported(&network);
	let DocumentNodeImplementation::Definition(definition) = network.nodes[&layer].implementation else {
		panic!("the demo should end in a layer");
	};
	let within_layer = exported(&network.definitions[&definition]);
	let missing_nodes = [
		(None, layer, network.nodes[&layer].clone()),
		(Some(definition), within_layer, network.definitions[&definition].nodes[&within_layer].clone()),
	];

	for (backend, new_executor) in backends() {
		for (location, node_id, node) in missing_nodes.clone() {
			let remove = RuntimeDelta::RemoveNode { network: location, node_id };
			let add = RuntimeDelta::AddNode {
				network: location,
				node_id,
				node: Box::new(node),
			};
			let mut incomplete = network.clone();
			remove.apply_to(&mut incomplete);

			let mut opened = new_executor();
			let graph = opened.register_graph(Wrapping::Render);
			let result = opened.compile_document(&graph, incomplete, &overlay, &host());
			assert!(result.is_err(), "{backend}: opening a document without {node_id} should fail to compile");
			opened.apply_deltas(&graph, std::slice::from_ref(&add), &overlay, &host()).expect("the node arrives");

			let mut edited = new_executor();
			let graph_edited = edited.register_graph(Wrapping::Render);
			edited.compile_document(&graph_edited, network.clone(), &overlay, &host()).expect("the demo compiles");
			let original = rendered(edited.as_ref(), &graph_edited);
			let result = edited.apply_deltas(&graph_edited, &[remove], &overlay, &host());
			assert!(result.is_err(), "{backend}: losing {node_id} should fail to compile");
			edited.apply_deltas(&graph_edited, &[add], &overlay, &host()).expect("the node arrives");

			assert_eq!(rendered(opened.as_ref(), &graph), original, "{backend}: opened without {node_id}");
			assert_eq!(rendered(edited.as_ref(), &graph_edited), original, "{backend}: edited to be without {node_id}");
		}
	}
}
