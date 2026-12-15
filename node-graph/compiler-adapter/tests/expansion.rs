use core_types::registry::NODE_METADATA;
use core_types::{Context, ProtoNodeIdentifier, concrete};
use glam::DVec2;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput, NodeNetwork};
use graph_craft::{item, list};
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ids::DocumentId;
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::preprocessor::PreprocessorBuilder;
use graphene_compiler_adapter::{add_registry_rules, import_document, registry_description};
use graphene_std::math_nodes::reciprocal;
use graphene_std::memo::memoize;
use graphene_std::raster_nodes::dehaze::dehaze;
use graphene_std::raster_types::{CPU, Raster};
use graphene_std::uuid::NodeId;
use interpreted_executor::node_registry::NODE_REGISTRY;

const DOCUMENT: DocumentId = DocumentId(0);

fn proto_node(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>) -> DocumentNode {
	DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		inputs,
		..Default::default()
	}
}

fn dehazed() -> DocumentNode {
	proto_node(
		dehaze::IDENTIFIER,
		vec![
			NodeInput::value(TaggedValue::TypeDefault(list!(Raster<CPU>)), false),
			NodeInput::value(TaggedValue::TypeDefault(item!(f64)), false),
		],
	)
}

fn network(nodes: Vec<DocumentNode>, exports: Vec<NodeInput>) -> NodeNetwork {
	NodeNetwork {
		exports,
		nodes: (0..).zip(nodes).map(|(id, node)| (NodeId(id), node)).collect(),
		..Default::default()
	}
}

fn compiled_expanded<Result>(document: &NodeNetwork, inspect: impl FnOnce(&CompiledGraph) -> Result) -> Result {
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
	let snapshot = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};
	let mut cache = CompileCache::new(&registry);
	let compiled = compile(DOCUMENT, &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);
	inspect(&compiled)
}

fn proto_identifier(compiled: &CompiledGraph, id: IrNodeId) -> Option<String> {
	match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier).to_string()),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => None,
	}
}

#[test]
fn a_node_flagged_memoize_is_followed_by_a_cache() {
	let document = network(vec![dehazed()], vec![NodeInput::node(NodeId(0), 0)]);

	compiled_expanded(&document, |compiled| {
		let cache = compiled.exports[0].expect("the cache lowers");
		assert_eq!(proto_identifier(compiled, cache).as_deref(), Some(memoize::IDENTIFIER.as_str()));
		assert_eq!(proto_identifier(compiled, compiled.inputs(cache)[0]).as_deref(), Some(dehaze::IDENTIFIER.as_str()));
	});
}

#[test]
fn nodes_of_one_identifier_share_their_expansion() {
	let document = network(vec![dehazed(), dehazed()], vec![NodeInput::node(NodeId(0), 0), NodeInput::node(NodeId(1), 0)]);

	compiled_expanded(&document, |compiled| {
		for export in &compiled.exports {
			assert_eq!(proto_identifier(compiled, export.expect("the cache lowers")).as_deref(), Some(memoize::IDENTIFIER.as_str()));
		}
	});
}

#[test]
fn an_output_of_a_multi_output_node_reads_its_field_from_the_cached_result() {
	let (vec2_to_numbers, x_extractor) = {
		let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
		let (identifier, metadata) = node_metadata
			.iter()
			.find(|(_, metadata)| metadata.display_name == "Vec2 to Numbers")
			.expect("the node splitting a vec2 is registered");
		let output_fields = metadata.output_fields.as_ref().expect("the node has several outputs");
		(identifier.clone(), output_fields.fields[0].extractor.as_str().to_string())
	};
	let split = proto_node(vec2_to_numbers, vec![NodeInput::value(TaggedValue::DVec2(DVec2::new(2., 3.)), false)]);
	let first_field = 1;
	let reader = proto_node(reciprocal::IDENTIFIER, vec![NodeInput::node(NodeId(0), first_field)]);
	let document = network(vec![split, reader], vec![NodeInput::node(NodeId(1), 0)]);

	compiled_expanded(&document, |compiled| {
		let reciprocal = compiled.exports[0].expect("the reader lowers");
		let extracted = compiled.inputs(reciprocal)[0];
		assert_eq!(proto_identifier(compiled, extracted), Some(x_extractor));
		assert_eq!(proto_identifier(compiled, compiled.inputs(extracted)[0]).as_deref(), Some(memoize::IDENTIFIER.as_str()));
	});
}
