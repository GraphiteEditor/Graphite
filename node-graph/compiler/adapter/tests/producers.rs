use core_types::registry::NODE_METADATA;
use core_types::runtime::{AsyncRuntime, Spawn, Task};
use core_types::{Context, ProtoNodeIdentifier, concrete};
use graph_craft::application_io::PlatformEditorApi;
use graph_craft::application_io::resource::{ResourceHash, ResourceId, ResourceTable};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graphene_animation::AnimationCurve;
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::{DocumentId, NetworkLocation};
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::preprocessor::PreprocessorBuilder;
use graphene_compiler::sink::GraphSink;
use graphene_compiler_adapter::{add_registry_rules, import_document, registry_description, value_injection};
use graphene_std::animation::curve_value;
use graphene_std::math_nodes::reciprocal;
use graphene_std::memo::memoize;
use graphene_std::platform_application_io::resolve_resource;
use graphene_std::raster_nodes::std_nodes::image;
use graphene_std::uuid::NodeId;
use interpreted_executor::node_registry::NODE_REGISTRY;
use std::sync::Arc;

const DOCUMENT: DocumentId = DocumentId(0);

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn consumer(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>) -> NodeNetwork {
	let node = DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		inputs,
		..Default::default()
	};
	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(0), 0)],
		nodes: [(NodeId(0), node)].into_iter().collect(),
		..Default::default()
	}
}

fn inject_host_values(store: &mut Store) {
	let resources: ResourceTable = [(ResourceId::from(7), ResourceHash::from([1; 32]))].into_iter().collect();
	let host_values = [
		("editor-api", TaggedValue::EditorApi(Arc::new(PlatformEditorApi::default()))),
		("runtime", TaggedValue::Runtime(AsyncRuntime::new(Arc::new(NoSpawner)).handle())),
		("resources", TaggedValue::ResourceTable(resources)),
		("variables", TaggedValue::ResolvedVariables(Default::default())),
	];
	for (key, value) in host_values {
		store
			.set_scope_injection(NetworkLocation::Root, key.to_string(), Some(value_injection(value)))
			.expect("the root network exists");
	}
}

fn producer_of_last_input(document: &NodeNetwork) -> Option<String> {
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
	let mut cache = CompileCache::new(&registry);
	let compiled = compile(DOCUMENT, &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);

	let export = compiled.exports[0].expect("the consumer lowers");
	let consumer = if proto_identifier(&compiled, export).as_deref() == Some(memoize::IDENTIFIER.as_str()) {
		compiled.inputs(export)[0]
	} else {
		export
	};
	let input = *compiled.inputs(consumer).last().expect("the consumer has inputs");
	proto_identifier(&compiled, input)
}

fn proto_identifier(compiled: &CompiledGraph, id: IrNodeId) -> Option<String> {
	match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier).to_string()),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => None,
	}
}

#[test]
fn an_animation_curve_feeding_a_number_input_is_evaluated() {
	let document = consumer(reciprocal::IDENTIFIER, vec![NodeInput::value(TaggedValue::AnimationCurve(AnimationCurve::default()), false)]);

	assert_eq!(producer_of_last_input(&document).as_deref(), Some(curve_value::IDENTIFIER.as_str()));
}

#[test]
fn a_resource_id_feeding_a_resource_input_is_resolved_through_the_host_table() {
	let document = consumer(
		image::IDENTIFIER,
		vec![NodeInput::value(TaggedValue::None, false), NodeInput::value(TaggedValue::Resource(ResourceId::from(7)), false)],
	);

	assert_eq!(producer_of_last_input(&document).as_deref(), Some(resolve_resource::IDENTIFIER.as_str()));
}
