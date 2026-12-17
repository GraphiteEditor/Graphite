use core_types::registry::NODE_METADATA;
use core_types::runtime::{AsyncRuntime, Spawn, Task};
use core_types::{Context, ProtoNodeIdentifier, concrete};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graph_craft::{item, list};
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::{DocumentId, NetworkLocation};
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::preprocessor::PreprocessorBuilder;
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{add_registry_rules, import_document, registry_description, value_injection};
use graphene_std::graphene_core::context_modification::context_modification;
use graphene_std::memo::memoize;
use graphene_std::platform_application_io::{auto_rasterize, wgpu_executor};
use graphene_std::raster_nodes::dehaze::dehaze;
use graphene_std::uuid::NodeId;
use graphene_std::vector::Vector;
use interpreted_executor::node_registry::NODE_REGISTRY;
use std::sync::Arc;

const DOCUMENT: DocumentId = DocumentId(0);

fn proto_node(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>) -> DocumentNode {
	DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		inputs,
		..Default::default()
	}
}

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn vector_content_feeding_a_raster_input() -> NodeNetwork {
	let consumer = proto_node(
		dehaze::IDENTIFIER,
		vec![
			NodeInput::value(TaggedValue::TypeDefault(list!(Vector)), false),
			NodeInput::value(TaggedValue::TypeDefault(item!(f64)), false),
		],
	);

	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(0), 0)],
		nodes: [(NodeId(0), consumer)].into_iter().collect(),
		..Default::default()
	}
}

fn inject_host_values(store: &mut Store) {
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();
	let host_values = [
		("editor-api", TaggedValue::EditorApi(Arc::new(PlatformEditorApi::default()))),
		("runtime", TaggedValue::Runtime(runtime)),
		("variables", TaggedValue::ResolvedVariables(Default::default())),
	];
	for (key, value) in host_values {
		store
			.set_scope_injection(NetworkLocation::Root, key.to_string(), Some(value_injection(value)))
			.expect("the root network exists");
	}
}

fn compiled_with_real_registry<Result>(document: &NodeNetwork, inspect: impl FnOnce(&CompiledGraph) -> Result) -> Result {
	let signatures: Vec<_> = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)))
		.collect();
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	let registry = registry_description(&concrete!(Context), signatures.iter().copied(), node_metadata.iter());
	let preprocessor = add_registry_rules(PreprocessorBuilder::default(), signatures.iter().copied(), node_metadata.iter()).build();
	drop(node_metadata);

	let mut store = Store::default();
	import_document(&mut store, &preprocessor, document).expect("the document imports");
	inject_host_values(&mut store);
	let snapshot = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};
	inspect(&compile(DOCUMENT, &snapshot, &mut CompileCache::new(&registry)))
}

fn proto_identifier(compiled: &CompiledGraph, id: IrNodeId) -> Option<String> {
	match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier).to_string()),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => None,
	}
}

fn through_nullification(compiled: &CompiledGraph, id: IrNodeId) -> IrNodeId {
	if proto_identifier(compiled, id).as_deref() != Some(context_modification::IDENTIFIER.as_str()) {
		return id;
	}

	let memoized = compiled.inputs(id)[0];
	assert_eq!(proto_identifier(compiled, memoized).as_deref(), Some(memoize::IDENTIFIER.as_str()));
	compiled.inputs(memoized)[0]
}

#[test]
fn vector_content_is_rasterized_with_the_injected_executor_for_a_raster_input() {
	compiled_with_real_registry(&vector_content_feeding_a_raster_input(), |compiled| {
		assert_eq!(compiled.errors, []);

		let cache = compiled.exports[0].expect("the raster consumer's cache lowers");
		assert_eq!(proto_identifier(compiled, cache).as_deref(), Some(memoize::IDENTIFIER.as_str()));
		let consumer = through_nullification(compiled, compiled.inputs(cache)[0]);
		let rasterized = through_nullification(compiled, compiled.inputs(consumer)[0]);
		let executor = through_nullification(compiled, compiled.inputs(rasterized)[1]);

		assert_eq!(proto_identifier(compiled, consumer).as_deref(), Some(dehaze::IDENTIFIER.as_str()));
		assert_eq!(proto_identifier(compiled, rasterized).as_deref(), Some(auto_rasterize::IDENTIFIER.as_str()));
		assert_eq!(proto_identifier(compiled, executor).as_deref(), Some(wgpu_executor::IDENTIFIER.as_str()));
	});
}
