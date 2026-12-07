use core_types::registry::NODE_METADATA;
use core_types::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use core_types::{ContextFeatures, ProtoNodeIdentifier};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::ResourceTable;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId as DocumentNodeId, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::proto::ConstructionArgs;
use graph_craft::util::DEMO_ART;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::{DocumentId, Link, NetworkLocation};
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler_adapter::{RegistryAnnotation, RegistryExpansion, import_document, value_injection};
use graphene_compiler_executor::{RuntimeRegistry, add_render_environment};
use graphene_std::graphene_core::context_modification::context_modification;
use graphene_std::memo::MemoHash;
use graphene_std::render_node::{create_context, render_intermediate};
use graphene_workspace::Workspace;
use interpreted_executor::node_registry::NODE_REGISTRY;
use interpreted_executor::util::wrap_network_with_render_node_in_scope;
use preprocessor::Preprocessor;
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;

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
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../demo-artwork").join(format!("{name}.graphite"));
	futures::executor::block_on(document_loader::open_document(&path))
		.unwrap_or_else(|error| panic!("{name}: {error}"))
		.network
}

fn import_rules() -> (RegistryExpansion, RegistryAnnotation) {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	(RegistryExpansion::new(signatures, node_metadata.iter()), RegistryAnnotation::new(node_metadata.iter()))
}

fn old_cache_points(document: NodeNetwork, runtime: RuntimeHandle, preprocessor: &Preprocessor) -> CachePoints {
	let mut network = wrap_network_with_render_node_in_scope(document, Arc::new(PlatformEditorApi::default()), runtime);
	preprocessor.preprocess(&mut network, &|_| None).expect("the wrapped demo preprocesses");
	let proto_network = Compiler {}.compile_single(network).expect("the wrapped demo compiles").network;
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

fn new_cache_points(document: &NodeNetwork, runtime: RuntimeHandle, registry: &RuntimeRegistry, rules: &(RegistryExpansion, RegistryAnnotation)) -> CachePoints {
	let (expansion, annotation) = rules;
	let host_values = [
		("editor-api", TaggedValue::EditorApi(Arc::new(PlatformEditorApi::default()))),
		("runtime", TaggedValue::Runtime(runtime)),
		("resources", TaggedValue::ResourceTable(ResourceTable::default())),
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
	workspace
		.edit_document(DOCUMENT, |sink| import_document(sink, expansion, annotation, document))
		.expect("the demo imports");
	workspace
		.edit_document(ENVIRONMENT, |sink| add_render_environment(sink, expansion, annotation, linked))
		.expect("the render environment builds");

	let snapshot = workspace.refresh();
	let mut cache = CompileCache::new(&registry.description);
	let compiled = compile(ENVIRONMENT, &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);

	let data_of = |identifier: ProtoNodeIdentifier| {
		let reader = find_proto(&compiled, identifier.as_str()).expect("the environment has the node");
		ir_kept_features(&compiled, compiled.inputs(reader)[0])
	};
	CachePoints {
		render_intermediate_data: data_of(render_intermediate::IDENTIFIER),
		create_context_data: data_of(create_context::IDENTIFIER),
	}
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
	let rules = import_rules();
	let preprocessor = Preprocessor::new();
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();

	let mut mismatches = Vec::new();
	for name in DEMO_ART {
		let document = open_demo(name);
		let old = old_cache_points(document.clone(), runtime.clone(), &preprocessor);
		let new = new_cache_points(&document, runtime.clone(), &registry, &rules);

		println!("{name}:\n  old {old:?}\n  new {new:?}");
		if new != expected_new_cache_points(name, old) {
			mismatches.push(name);
		}
	}

	assert_eq!(mismatches, Vec::<&str>::new());
}

fn expected_new_cache_points(name: &str, old: CachePoints) -> CachePoints {
	match name {
		// The old wrapper binds `INDEX` on `render_intermediate`, which stops the document's unbound index read there
		"changing-seasons" => CachePoints {
			create_context_data: old.create_context_data.map(|features| features | ContextFeatures::INDEX),
			..old
		},
		_ => old,
	}
}
