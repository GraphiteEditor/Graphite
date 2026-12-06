use core_types::registry::NODE_METADATA;
use core_types::runtime::{AsyncRuntime, RuntimeHandle, Spawn, Task};
use core_types::{Context, ProtoNodeIdentifier, concrete};
use graph_craft::application_io::{PlatformApplicationIo, PlatformEditorApi};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graph_craft::{item, list};
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::DocumentId;
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler_adapter::{import_document, registry_description};
use graphene_std::graphene_core::context_modification::context_modification;
use graphene_std::memo::memoize;
use graphene_std::platform_application_io::{application_io, auto_rasterize, wgpu_executor};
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

fn exported_value(value: TaggedValue) -> DocumentNode {
	let network = NodeNetwork {
		exports: vec![NodeInput::value(value, false)],
		..Default::default()
	};
	DocumentNode {
		implementation: DocumentNodeImplementation::Network(network),
		..Default::default()
	}
}

fn vector_content_feeding_a_raster_input() -> NodeNetwork {
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();
	let nodes = [
		proto_node(
			dehaze::IDENTIFIER,
			vec![
				NodeInput::value(TaggedValue::TypeDefault(list!(Vector)), false),
				NodeInput::value(TaggedValue::TypeDefault(item!(f64)), false),
			],
		),
		exported_value(TaggedValue::EditorApi(Arc::new(PlatformEditorApi::default()))),
		exported_value(TaggedValue::Runtime(runtime)),
		proto_node(application_io::IDENTIFIER, vec![NodeInput::scope("editor-api")]),
		proto_node(wgpu_executor::IDENTIFIER, vec![NodeInput::scope(application_io::IDENTIFIER)]),
	];
	let scope_injections = [
		("editor-api".to_string(), (NodeId(1), item!(Arc<PlatformEditorApi>))),
		("runtime".to_string(), (NodeId(2), item!(RuntimeHandle))),
		(application_io::IDENTIFIER.as_str().to_string(), (NodeId(3), item!(Arc<PlatformApplicationIo>))),
		(wgpu_executor::IDENTIFIER.as_str().to_string(), (NodeId(4), item!(::wgpu_executor::WgpuExecutor))),
	];

	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(0), 0)],
		nodes: (0..).zip(nodes).map(|(id, node)| (NodeId(id), node)).collect(),
		scope_injections: scope_injections.into_iter().collect(),
		..Default::default()
	}
}

fn compiled_with_real_registry<Result>(document: &NodeNetwork, inspect: impl FnOnce(&CompiledGraph) -> Result) -> Result {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	let registry = registry_description(&concrete!(Context), signatures, node_metadata.iter());
	drop(node_metadata);

	let mut store = Store::default();
	import_document(&mut store, document).expect("the document imports");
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

		let consumer = compiled.exports[0].expect("the raster consumer lowers");
		let rasterized = through_nullification(compiled, compiled.inputs(consumer)[0]);
		let executor = through_nullification(compiled, compiled.inputs(rasterized)[1]);

		assert_eq!(proto_identifier(compiled, consumer).as_deref(), Some(dehaze::IDENTIFIER.as_str()));
		assert_eq!(proto_identifier(compiled, rasterized).as_deref(), Some(auto_rasterize::IDENTIFIER.as_str()));
		assert_eq!(proto_identifier(compiled, executor).as_deref(), Some(wgpu_executor::IDENTIFIER.as_str()));
	});
}
