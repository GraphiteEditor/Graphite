use core_types::Poll;
use core_types::runtime::{AsyncRuntime, Spawn, Task};
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::{RenderOutput, RenderOutputType, TaggedValue};
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graph_craft::util::DEMO_ART;
use graph_executor::{DocumentOverlay, Environment, GraphExecutor, GraphRuntimeExecutor, HostValues, LegacyGraphExecutor};
use graphene_std::application_io::RenderConfig;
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
	}
}

fn open_demo(name: &str) -> (NodeNetwork, Vec<Vec<NodeId>>) {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	let document = futures::executor::block_on(document_loader::open_document(&path)).unwrap_or_else(|error| panic!("{name}: {error}"));
	(document.network, document.layers)
}

/// What a render shows: its SVG with the randomly generated IDs numbered in the order they appear, and the layers with click targets.
#[derive(Debug, PartialEq, Eq)]
struct Rendered {
	svg: String,
	click_target_layers: BTreeSet<NodeId>,
}

fn rendered(executor: &dyn GraphExecutor, graph: &graph_executor::GraphHandle) -> Option<Rendered> {
	let Ok(Poll::Final(TaggedValue::RenderOutput(RenderOutput {
		data: RenderOutputType::Svg { svg, .. },
		metadata,
	}))) = executor.execute(graph, RenderConfig::default().into_context())
	else {
		return None;
	};

	Some(Rendered {
		svg: with_random_ids_numbered_by_appearance(&svg),
		click_target_layers: metadata.click_targets.into_keys().collect(),
	})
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

fn render_document(executor: &mut dyn GraphExecutor, network: NodeNetwork, overlay: &DocumentOverlay) -> Option<Rendered> {
	let graph = executor.add_graph(Environment::Render);
	executor.compile_document(&graph, network, overlay, &host()).ok()?;
	rendered(executor, &graph)
}

#[test]
fn the_overlay_writes_the_layer_paths_the_legacy_network_changes_write() {
	let mut mismatches = Vec::new();
	let mut demos_with_click_targets = 0;

	for name in DEMO_ART {
		let (network, layers) = open_demo(name);
		let overlay = DocumentOverlay { layers, previews: Vec::new() };

		let legacy = render_document(&mut LegacyGraphExecutor::default(), network.clone(), &overlay);
		let overlaid = render_document(&mut GraphRuntimeExecutor::default(), network, &overlay);

		demos_with_click_targets += usize::from(legacy.as_ref().is_some_and(|legacy| !legacy.click_target_layers.is_empty()));
		if legacy.is_none() || legacy != overlaid {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
	assert!(demos_with_click_targets > 0, "the demos have layers to trace clicks back to");
}

#[test]
fn hiding_a_layer_through_a_delta_renders_as_a_fresh_compile_of_the_hidden_layer() {
	let mut mismatches = Vec::new();

	for name in DEMO_ART {
		let (network, layers) = open_demo(name);
		let Some(&layer) = layers.iter().find(|path| path.len() == 1).and_then(|path| path.first()) else {
			continue;
		};
		let overlay = DocumentOverlay { layers, previews: Vec::new() };
		let hide = RuntimeDelta::SetVisibility {
			network: None,
			node_id: layer,
			visible: false,
		};

		let mut edited = GraphRuntimeExecutor::default();
		let graph = edited.add_graph(Environment::Render);
		edited.compile_document(&graph, network.clone(), &overlay, &host()).expect("the demo compiles");
		edited.apply_deltas(&graph, std::slice::from_ref(&hide), &overlay, &host()).expect("the delta applies");

		let mut hidden = network;
		hide.apply_to(&mut hidden);
		let fresh = render_document(&mut GraphRuntimeExecutor::default(), hidden, &overlay);

		if rendered(&edited, &graph) != fresh {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
}
