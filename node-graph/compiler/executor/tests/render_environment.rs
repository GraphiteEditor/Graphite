use core_types::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use core_types::{ContextFeatures, Poll, ProtoNodeIdentifier};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::{RenderOutput, RenderOutputType, TaggedValue};
use graph_craft::document::{NodeId as DocumentNodeId, NodeInput, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::proto::{ConstructionArgs, ProtoNetwork};
use graph_craft::util::DEMO_ART;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::{DocumentId, Link, NetworkLocation, NodeId};
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler_adapter::{import_document, value_injection};
use graphene_compiler_executor::{Environment, GraphRuntime, HostValues, RuntimeRegistry, add_render_environment, registry_preprocessor};
use graphene_std::application_io::RenderConfig;
use graphene_std::graphene_core::context_modification::context_modification;
use graphene_std::memo::MemoHash;
use graphene_std::render_node::{create_context, render_intermediate};
use graphene_workspace::{Workspace, WorkspaceSnapshot};
use interpreted_executor::dynamic_executor::{DynamicExecutor, NodeTypes};
use interpreted_executor::util::wrap_network_with_render_node_in_scope;
use preprocessor::Preprocessor;
use rustc_hash::FxHashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use variable_nodes::ResolvedVariables;

const HOST: DocumentId = DocumentId(1);
const ENVIRONMENT: DocumentId = DocumentId(2);
const DOCUMENT: DocumentId = DocumentId(3);

#[derive(Debug, PartialEq, Eq)]
struct CachePoints {
	render_intermediate_data: Option<ContextFeatures>,
	create_context_data: Option<ContextFeatures>,
}

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn open_demo(name: &str) -> NodeNetwork {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}

fn old_wrapped(document: NodeNetwork, runtime: RuntimeHandle, preprocessor: &Preprocessor) -> ProtoNetwork {
	let mut network = wrap_network_with_render_node_in_scope(document, Arc::new(PlatformEditorApi::default()), runtime, ResolvedVariables::default());
	preprocessor.preprocess(&mut network, &|_| None).expect("the wrapped demo preprocesses");
	Compiler {}.compile_single(network).expect("the wrapped demo compiles").network
}

fn old_cache_points(document: NodeNetwork, runtime: RuntimeHandle, preprocessor: &Preprocessor) -> CachePoints {
	let proto_network = old_wrapped(document, runtime, preprocessor);
	let nodes: FxHashMap<DocumentNodeId, _> = proto_network.nodes.iter().map(|(id, node)| (*id, node)).collect();

	let inputs = |id: DocumentNodeId| match &nodes[&id].construction_args {
		ConstructionArgs::Nodes(inputs) => inputs.clone(),
		ConstructionArgs::Value(_) => Vec::new(),
	};
	let kept_features = |id: DocumentNodeId| {
		if nodes[&id].identifier != context_modification::IDENTIFIER {
			return None;
		}
		let ConstructionArgs::Value(value) = &nodes[&inputs(id)[1]].construction_args else { return None };
		let TaggedValue::ContextModification(modification) = &**value else { return None };
		Some(modification.features)
	};
	let data_of = |identifier: ProtoNodeIdentifier| {
		let (id, _) = proto_network.nodes.iter().find(|(_, node)| node.identifier == identifier).expect("the wrapper has the node");
		kept_features(inputs(*id)[0])
	};

	CachePoints {
		render_intermediate_data: data_of(render_intermediate::IDENTIFIER),
		create_context_data: data_of(create_context::IDENTIFIER),
	}
}

fn with_new_environment<Result>(
	document: &NodeNetwork,
	runtime: RuntimeHandle,
	registry: &RuntimeRegistry,
	preprocessor: &graphene_compiler::preprocessor::Preprocessor,
	inspect: impl FnOnce(&CompiledGraph, &WorkspaceSnapshot) -> Result,
) -> Result {
	let host_values = [
		("editor-api", TaggedValue::EditorApi(Arc::new(PlatformEditorApi::default()))),
		("runtime", TaggedValue::Runtime(runtime)),
		("resources", TaggedValue::ResourceTable(ResourceTable::default())),
		("variables", TaggedValue::ResolvedVariables(Default::default())),
	];
	let linked = Link {
		document: DOCUMENT,
		network: NetworkLocation::Root,
	};

	let mut workspace = Workspace::default();
	workspace
		.edit_document(HOST, |sink| {
			host_values
				.into_iter()
				.try_for_each(|(key, value)| sink.set_scope_injection(NetworkLocation::Root, key.to_string(), Some(value_injection(value))))
		})
		.expect("the host values inject");
	workspace.set_host(Some(HOST));
	workspace.edit_document(DOCUMENT, |sink| import_document(sink, preprocessor, document)).expect("the demo imports");
	workspace
		.edit_document(ENVIRONMENT, |sink| add_render_environment(sink, preprocessor, linked))
		.expect("the render environment builds");

	let snapshot = workspace.refresh();
	let mut cache = CompileCache::new(&registry.description);
	let compiled = compile(ENVIRONMENT, &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);
	inspect(&compiled, &snapshot)
}

fn new_cache_points(document: &NodeNetwork, runtime: RuntimeHandle, registry: &RuntimeRegistry, preprocessor: &graphene_compiler::preprocessor::Preprocessor) -> CachePoints {
	with_new_environment(document, runtime, registry, preprocessor, |compiled, _| {
		let data_of = |identifier: ProtoNodeIdentifier| {
			let reader = find_proto(compiled, identifier.as_str()).expect("the environment has the node");
			ir_kept_features(compiled, compiled.inputs(reader)[0])
		};
		CachePoints {
			render_intermediate_data: data_of(render_intermediate::IDENTIFIER),
			create_context_data: data_of(create_context::IDENTIFIER),
		}
	})
}

fn rendered(rendered: Poll<TaggedValue>) -> Option<Rendered> {
	let Poll::Final(TaggedValue::RenderOutput(RenderOutput {
		data: RenderOutputType::Svg { svg, .. },
		metadata,
	})) = rendered
	else {
		return None;
	};
	Some(Rendered {
		svg: with_random_ids_numbered_by_appearance(&svg),
		click_target_layers: metadata.click_targets.into_keys().collect(),
		first_element_sources: metadata.first_element_source_id.into_iter().collect(),
	})
}

#[derive(Debug, PartialEq, Eq)]
struct Rendered {
	svg: String,
	click_target_layers: BTreeSet<DocumentNodeId>,
	first_element_sources: BTreeMap<DocumentNodeId, Option<DocumentNodeId>>,
}

fn with_random_ids_numbered_by_appearance(svg: &str) -> String {
	const RANDOM_ID_MIN_DIGITS: usize = 15;

	let mut numbers: FxHashMap<&str, usize> = FxHashMap::default();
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

fn old_render(document: NodeNetwork, runtime: RuntimeHandle, preprocessor: &Preprocessor) -> Option<Rendered> {
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(old_wrapped(document, runtime, preprocessor)).expect("the wrapped demo builds");
	rendered(executor.execute(&output, RenderConfig::default().into_context()).expect("the wrapped demo executes"))
}

fn new_render(document: &NodeNetwork, runtime: RuntimeHandle) -> Option<Rendered> {
	let host = HostValues {
		editor_api: Arc::default(),
		runtime,
		resources: ResourceTable::default(),
		variables: ResolvedVariables::default(),
	};
	let mut graph = GraphRuntime::new(host, registry_preprocessor()).expect("the host values inject");
	let handle = graph.add_document(Environment::Render).expect("the render environment builds");
	graph.replace_document(&handle, document).expect("the demo imports");
	graph.update();
	rendered(graph.execute(&handle, &RenderConfig::default().into_context()).expect("the render environment executes"))
}

fn proto_identifier<'a>(compiled: &'a CompiledGraph, id: IrNodeId) -> Option<&'a str> {
	match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier)),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => None,
	}
}

fn find_proto(compiled: &CompiledGraph, identifier: &str) -> Option<IrNodeId> {
	let mut pending: Vec<IrNodeId> = compiled.exports.iter().flatten().copied().collect();
	while let Some(id) = pending.pop() {
		if proto_identifier(compiled, id) == Some(identifier) {
			return Some(id);
		}
		pending.extend_from_slice(compiled.inputs(id));
	}
	None
}

fn ir_kept_features(compiled: &CompiledGraph, id: IrNodeId) -> Option<ContextFeatures> {
	if proto_identifier(compiled, id) != Some(context_modification::IDENTIFIER.as_str()) {
		return None;
	}
	let IrNodeKind::Constant(constant) = compiled.node(compiled.inputs(id)[1]).kind else {
		return None;
	};
	let TaggedValue::ContextModification(modification) = &**compiled.constant(constant).downcast_ref::<MemoHash<TaggedValue>>()? else {
		return None;
	};
	Some(modification.features)
}

#[test]
fn the_render_environment_places_the_same_cache_points_as_the_old_wrapper() {
	let registry = RuntimeRegistry::new();
	let ir_preprocessor = registry_preprocessor();
	let preprocessor = Preprocessor::new();
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();

	let mut mismatches = Vec::new();
	for name in DEMO_ART {
		let document = open_demo(name);
		let old = old_cache_points(document.clone(), runtime.clone(), &preprocessor);
		let new = new_cache_points(&document, runtime.clone(), &registry, &ir_preprocessor);

		println!("{name}:\n  old {old:?}\n  new {new:?}");
		if new != expected_new_cache_points(name, old) {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
}

#[test]
fn the_render_environment_renders_the_same_svg_and_layers_as_the_old_wrapper() {
	let preprocessor = Preprocessor::new();
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();

	let mut mismatches = Vec::new();
	for name in DEMO_ART {
		let document = open_demo(name);
		let old = old_render(document.clone(), runtime.clone(), &preprocessor);
		let new = new_render(&document, runtime.clone());

		let (old_svg, new_svg) = (old.as_ref().map(|old| old.svg.as_str()), new.as_ref().map(|new| new.svg.as_str()));
		let first_difference = old_svg.zip(new_svg).and_then(|(old, new)| old.bytes().zip(new.bytes()).position(|(old, new)| old != new));
		let layers = |rendered: &Option<Rendered>| rendered.as_ref().map(|rendered| (rendered.click_target_layers.len(), rendered.first_element_sources.len()));
		println!(
			"{name}: old {:?} bytes, new {:?} bytes, first difference at {first_difference:?}, layers and sources old {:?} new {:?}",
			old_svg.map(str::len),
			new_svg.map(str::len),
			layers(&old),
			layers(&new)
		);
		if let (Some(old), Some(new), Some(at)) = (old_svg, new_svg, first_difference) {
			println!(
				"  old …{}…\n  new …{}…",
				&old[at.saturating_sub(60)..(at + 60).min(old.len())],
				&new[at.saturating_sub(60)..(at + 60).min(new.len())]
			);
		}
		if old.is_none() || old != new {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
}

#[test]
fn document_paths_inside_the_render_environment_find_the_nodes_of_the_raw_document() {
	let document = open_demo("changing-seasons");
	let host = HostValues {
		editor_api: Arc::default(),
		runtime: AsyncRuntime::new(Arc::new(NoSpawner)).handle(),
		resources: ResourceTable::default(),
		variables: ResolvedVariables::default(),
	};
	let mut graph = GraphRuntime::new(host, registry_preprocessor()).expect("the host values inject");
	let rendered = graph.add_document(Environment::Render).expect("the render environment builds");
	let raw = graph.add_document(Environment::Raw).expect("the document is added");
	graph.replace_document(&rendered, &document).expect("the demo imports");
	graph.replace_document(&raw, &document).expect("the demo imports");
	graph.update();

	let found = |handle| -> BTreeMap<u64, bool> { document.nodes.keys().map(|node| (node.0, graph.output_at(handle, &[NodeId(node.0)], 0).is_some())).collect() };
	let (in_environment, alone) = (found(&rendered), found(&raw));
	let read_nodes = nodes_read_by_the_exports(&document);

	assert_eq!(in_environment, document.nodes.keys().map(|node| (node.0, read_nodes.contains(&node.0))).collect());
	assert_eq!(in_environment, alone);
}

fn nodes_read_by_the_exports(document: &NodeNetwork) -> BTreeSet<u64> {
	let node_inputs = |inputs: &[NodeInput]| -> Vec<u64> {
		inputs
			.iter()
			.filter_map(|input| match input {
				NodeInput::Node { node_id, .. } => Some(node_id.0),
				_ => None,
			})
			.collect()
	};

	let mut pending = node_inputs(&document.exports);
	let mut read_nodes = BTreeSet::new();
	while let Some(node) = pending.pop() {
		if !read_nodes.insert(node) {
			continue;
		}
		let Some(document_node) = document.nodes.get(&DocumentNodeId(node)) else { continue };

		let read_inputs = if document_node.visible {
			&document_node.inputs[..]
		} else {
			document_node.inputs.get(..1).unwrap_or_default()
		};
		pending.extend(node_inputs(read_inputs));
	}
	read_nodes
}

fn old_types(document: NodeNetwork, runtime: RuntimeHandle, preprocessor: &Preprocessor) -> BTreeMap<Vec<u64>, NodeTypes> {
	let mut executor = DynamicExecutor::default();
	executor.insert(old_wrapped(document, runtime, preprocessor)).expect("the wrapped demo builds");
	let delta = executor.take_type_deltas().unwrap_or_default();
	let in_document = |path: &[DocumentNodeId]| path.first().is_some_and(|node| node.0 > u64::from(u32::MAX));
	delta
		.add
		.into_iter()
		.filter(|(path, _)| in_document(path))
		.map(|(path, types)| (path.iter().map(|node| node.0).collect(), types))
		.collect()
}

fn new_types(document: &NodeNetwork, runtime: RuntimeHandle) -> BTreeMap<Vec<u64>, NodeTypes> {
	let host = HostValues {
		editor_api: Arc::default(),
		runtime,
		resources: ResourceTable::default(),
		variables: ResolvedVariables::default(),
	};
	let mut graph = GraphRuntime::new(host, registry_preprocessor()).expect("the host values inject");
	let handle = graph.add_document(Environment::Render).expect("the render environment builds");
	graph.replace_document(&handle, document).expect("the demo imports");
	graph.update();
	let delta = graph.take_type_deltas().unwrap_or_default();
	delta.add.into_iter().map(|(path, types)| (path.iter().map(|node| node.0).collect(), types)).collect()
}

#[test]
fn the_new_compiler_reports_the_types_the_old_one_does() {
	let preprocessor = Preprocessor::new();
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();

	let mut mismatched = Vec::new();
	for name in DEMO_ART {
		let document = open_demo(name);
		let old = old_types(document.clone(), runtime.clone(), &preprocessor);
		let new = new_types(&document, runtime.clone());

		let old_nullification = |path: &Vec<u64>| path.last() == Some(&10);
		let old_memoize_of = |old: &NodeTypes, new: &NodeTypes| old.inputs.len() == 2 && old.inputs[1].nested_type() == old.output.nested_type() && old.output == new.output;

		let only_old: Vec<_> = old.keys().filter(|path| !new.contains_key(*path) && !old_nullification(path)).collect();
		let differing: Vec<_> = old
			.iter()
			.filter(|(path, types)| new.get(*path).is_some_and(|new| new != *types && !old_memoize_of(types, new)))
			.collect();
		println!(
			"{name}: old {}, new {}, unexpectedly only old {}, unexpectedly differing {}",
			old.len(),
			new.len(),
			only_old.len(),
			differing.len()
		);
		for (path, types) in differing.iter().take(3) {
			println!("  {path:?}\n    old {types:?}\n    new {:?}", new[*path]);
		}
		for path in only_old.iter().take(3) {
			println!("  only old {path:?} {:?}", old[*path]);
		}

		if !only_old.is_empty() || !differing.is_empty() {
			mismatched.push(name);
		}
	}

	assert_eq!(mismatched, Vec::<&str>::new());
}

fn expected_new_cache_points(name: &str, old: CachePoints) -> CachePoints {
	match name {
		"changing-seasons" => CachePoints {
			create_context_data: old.create_context_data.map(|features| features | ContextFeatures::INDEX),
			..old
		},
		_ => old,
	}
}
