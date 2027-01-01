use core_types::memo::MemoHash;
use core_types::registry::NODE_METADATA;
use core_types::{ProtoNodeIdentifier, concrete};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NetworkId, NodeInput, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use graphene_compiler::Store;
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::ids::{NetworkLocation, ValueCell};
use graphene_compiler::link::NoLinks;
use graphene_compiler::preprocessor::{Preprocessor, PreprocessorBuilder};
use graphene_compiler_adapter::{ImportedDocument, LayerWriter, Overlay, add_registry_rules, import_document, lifted_network};
use graphene_std::graphic::write_layer_path;
use graphene_std::uuid::NodeId;
use graphene_std::vector::generator_nodes::qr_code;
use interpreted_executor::node_registry::NODE_REGISTRY;

const QR_CODE: NodeId = NodeId(1);
const CONSUMER: NodeId = NodeId(2);
const INLINE: NodeId = NodeId(3);
const DEFINED: NodeId = NodeId(4);
const DEFINITION: NetworkId = NetworkId(10);

const MAX_INPUTS: u32 = 16;

fn preprocessor() -> Preprocessor {
	let signatures: Vec<_> = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)))
		.collect();
	let node_metadata = NODE_METADATA.lock().expect("the node metadata is not poisoned");
	add_registry_rules(PreprocessorBuilder::default(), signatures.iter().copied(), node_metadata.iter()).build()
}

fn proto(identifier: &'static str, inputs: Vec<NodeInput>) -> DocumentNode {
	DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new(identifier)),
		inputs,
		..Default::default()
	}
}

fn holding(network: NodeNetwork, inputs: Vec<NodeInput>) -> DocumentNode {
	DocumentNode {
		implementation: DocumentNodeImplementation::Network(network),
		inputs,
		..Default::default()
	}
}

fn network(nodes: Vec<(NodeId, DocumentNode)>, exports: Vec<NodeInput>) -> NodeNetwork {
	NodeNetwork {
		exports,
		nodes: nodes.into_iter().collect(),
		..Default::default()
	}
}

fn number(value: f64) -> NodeInput {
	NodeInput::value(TaggedValue::Number(value), false)
}

fn qr_code_inputs(count: usize) -> Vec<NodeInput> {
	let mut inputs = vec![
		NodeInput::value(TaggedValue::None, false),
		NodeInput::value(TaggedValue::String("https://graphite.art".to_string()), false),
		NodeInput::value(TaggedValue::Bool(false), false),
		number(10.),
		NodeInput::value(TaggedValue::Bool(false), false),
		NodeInput::value(TaggedValue::Bool(false), false),
		NodeInput::value(TaggedValue::Bool(true), false),
	];
	inputs.truncate(count);
	inputs
}

fn nested_inline(deep_value: f64) -> NodeNetwork {
	let deep = network(
		vec![(NodeId(30), proto("test::Deep", vec![NodeInput::import(concrete!(f64), 0), number(deep_value)]))],
		vec![NodeInput::node(NodeId(30), 0)],
	);
	network(
		vec![
			(NodeId(20), proto("test::Inner", vec![NodeInput::import(concrete!(f64), 0)])),
			(NodeId(21), holding(deep, vec![NodeInput::node(NodeId(20), 0)])),
		],
		vec![NodeInput::node(NodeId(21), 0)],
	)
}

fn document() -> NodeNetwork {
	let mut document = network(
		vec![
			(
				QR_CODE,
				DocumentNode {
					implementation: DocumentNodeImplementation::ProtoNode(qr_code::IDENTIFIER),
					inputs: qr_code_inputs(3),
					..Default::default()
				},
			),
			(CONSUMER, proto("test::Consumer", vec![NodeInput::node(QR_CODE, 0), number(1.)])),
			(INLINE, holding(nested_inline(1.), vec![NodeInput::node(CONSUMER, 0)])),
			(
				DEFINED,
				DocumentNode {
					implementation: DocumentNodeImplementation::Definition(DEFINITION),
					inputs: vec![NodeInput::node(INLINE, 0)],
					..Default::default()
				},
			),
		],
		vec![NodeInput::node(DEFINED, 0)],
	);

	let definition = network(
		vec![(NodeId(40), proto("test::InDefinition", vec![NodeInput::import(concrete!(f64), 0)]))],
		vec![NodeInput::node(NodeId(40), 0)],
	);
	document.definitions.insert(DEFINITION, definition);
	document
}

#[derive(Debug, PartialEq)]
struct Fingerprint {
	hashes: Vec<Option<ContentHash>>,
	values: Vec<Option<u64>>,
}

fn fingerprint(store: &mut Store, document: &NodeNetwork) -> Fingerprint {
	let snapshot = store.snapshot(&NoLinks);
	let definitions: Vec<_> = document
		.definitions
		.iter()
		.map(|(id, definition)| (NetworkLocation::Definition(graphene_compiler::ids::NetworkId(id.0)), definition))
		.collect();

	let mut cells = Vec::new();
	value_cells(NetworkLocation::Root, document, &mut cells);
	for &(location, definition) in &definitions {
		value_cells(location, definition, &mut cells);
	}

	let value_hash = |cell| snapshot.cell_value(cell).and_then(|payload| payload.downcast_ref::<MemoHash<TaggedValue>>()).map(MemoHash::hash_code);
	Fingerprint {
		hashes: std::iter::once(Some(snapshot.root_hash()))
			.chain(definitions.iter().map(|&(location, _)| snapshot.network_hash(location)))
			.collect(),
		values: cells.into_iter().map(value_hash).collect(),
	}
}

fn value_cells(location: NetworkLocation, network: &NodeNetwork, cells: &mut Vec<ValueCell>) {
	for (&id, node) in &network.nodes {
		let node = (graphene_compiler::ids::NodeId(id.0), node);
		cells.extend((0..MAX_INPUTS).map(|index| ValueCell::Input {
			network: location,
			node: node.0,
			index,
		}));

		if let DocumentNodeImplementation::Network(inline) = &node.1.implementation {
			value_cells(NetworkLocation::Definition(lifted_network(location, node.0)), inline, cells);
		}
	}

	let export_count = u32::try_from(network.exports.len()).expect("a network has fewer than 2^32 exports");
	cells.extend((0..export_count).map(|index| ValueCell::Export { network: location, index }));
}

fn apply(before: NodeNetwork, deltas: &[RuntimeDelta]) -> (NodeNetwork, bool) {
	apply_overlaid(before, Overlay::default(), deltas, Overlay::default())
}

fn apply_overlaid(before: NodeNetwork, overlay: Overlay, deltas: &[RuntimeDelta], then_overlay: Overlay) -> (NodeNetwork, bool) {
	let preprocessor = preprocessor();

	let mut store = Store::default();
	let mut imported = ImportedDocument::import(&mut store, &preprocessor, before, overlay).expect("the document imports");
	for delta in deltas {
		imported.apply(&mut store, &preprocessor, delta).unwrap_or_else(|error| panic!("{delta:?} applies: {error}"));
	}
	imported.set_overlay(&mut store, &preprocessor, then_overlay.clone()).expect("the overlay applies");
	let after = imported.network().clone();

	let mut fresh = Store::default();
	ImportedDocument::import(&mut fresh, &preprocessor, after.clone(), then_overlay).expect("the changed document imports");
	let matches = fingerprint(&mut store, &after) == fingerprint(&mut fresh, &after);
	(after, matches)
}

fn assert_applies_like_an_import(deltas: &[RuntimeDelta]) {
	let (_, matches) = apply(document(), deltas);
	assert!(matches, "applying {deltas:#?} should leave the store as a fresh import of the changed document");
}

#[test]
fn a_changed_value_changes_the_fingerprint() {
	let preprocessor = preprocessor();
	let mut changed = document();
	changed.nodes.get_mut(&CONSUMER).expect("the document has the consumer").inputs[1] = number(2.);

	let (mut original_store, mut changed_store) = (Store::default(), Store::default());
	import_document(&mut original_store, &preprocessor, &document()).expect("the document imports");
	import_document(&mut changed_store, &preprocessor, &changed).expect("the changed document imports");

	assert_ne!(fingerprint(&mut original_store, &document()), fingerprint(&mut changed_store, &changed));
}

#[test]
fn input_values_and_wires_change_in_place() {
	assert_applies_like_an_import(&[
		RuntimeDelta::SetInput {
			network: None,
			node_id: CONSUMER,
			input_index: 1,
			input: number(2.),
		},
		RuntimeDelta::SetInput {
			network: None,
			node_id: DEFINED,
			input_index: 0,
			input: NodeInput::node(CONSUMER, 0),
		},
		RuntimeDelta::SetInput {
			network: Some(DEFINITION),
			node_id: NodeId(40),
			input_index: 0,
			input: number(3.),
		},
	]);
}

#[test]
fn added_nodes_and_exports_land_where_an_import_puts_them() {
	assert_applies_like_an_import(&[
		RuntimeDelta::AddNode {
			network: None,
			node_id: NodeId(5),
			node: Box::new(proto("test::Added", vec![NodeInput::node(DEFINED, 0)])),
		},
		RuntimeDelta::SetExport {
			network: None,
			export_index: 0,
			input: Some(NodeInput::node(NodeId(5), 0)),
		},
		RuntimeDelta::SetExport {
			network: None,
			export_index: 1,
			input: Some(NodeInput::node(QR_CODE, 0)),
		},
		RuntimeDelta::SetExport {
			network: None,
			export_index: 0,
			input: None,
		},
	]);
}

#[test]
fn removed_nodes_take_their_inline_networks_with_them() {
	assert_applies_like_an_import(&[
		RuntimeDelta::RemoveNode { network: None, node_id: INLINE },
		RuntimeDelta::RemoveNode { network: None, node_id: CONSUMER },
	]);
}

#[test]
fn a_node_held_network_is_swapped_for_another() {
	assert_applies_like_an_import(&[RuntimeDelta::ReplaceNode {
		network: None,
		node_id: INLINE,
		node: Box::new(holding(nested_inline(2.), vec![NodeInput::node(QR_CODE, 0)])),
	}]);
}

#[test]
fn a_node_changes_between_holding_a_network_and_being_a_proto_node() {
	let as_proto = RuntimeDelta::ReplaceNode {
		network: None,
		node_id: INLINE,
		node: Box::new(proto("test::Flattened", vec![NodeInput::node(CONSUMER, 0)])),
	};
	let as_network = RuntimeDelta::ReplaceNode {
		network: None,
		node_id: INLINE,
		node: Box::new(holding(nested_inline(3.), vec![NodeInput::node(CONSUMER, 0)])),
	};

	assert_applies_like_an_import(std::slice::from_ref(&as_proto));
	assert_applies_like_an_import(&[as_proto, as_network]);
}

#[test]
fn table_entries_come_and_go_with_the_nodes_using_them() {
	let added = NetworkId(11);
	let entry = network(
		vec![(NodeId(50), holding(nested_inline(4.), vec![NodeInput::import(concrete!(f64), 0)]))],
		vec![NodeInput::node(NodeId(50), 0)],
	);
	let user = DocumentNode {
		implementation: DocumentNodeImplementation::Definition(added),
		inputs: vec![NodeInput::node(QR_CODE, 0)],
		..Default::default()
	};

	let adding = [
		RuntimeDelta::AddNetwork { id: added, network: Box::new(entry) },
		RuntimeDelta::AddNode {
			network: None,
			node_id: NodeId(6),
			node: Box::new(user),
		},
	];
	assert_applies_like_an_import(&adding);

	let removing = [RuntimeDelta::RemoveNode { network: None, node_id: NodeId(6) }, RuntimeDelta::RemoveNetwork { id: added }];
	let (after, matches) = apply(document(), &[adding.as_slice(), &removing].concat());
	assert!(matches);
	assert!(!after.definitions.contains_key(&added));
}

#[test]
fn restated_inputs_are_padded_and_truncated_to_those_declared() {
	for count in [2, 7] {
		assert_applies_like_an_import(&[RuntimeDelta::SetInputs {
			network: None,
			node_id: QR_CODE,
			inputs: qr_code_inputs(count),
		}]);
	}
}

#[test]
fn a_write_to_an_input_dropped_on_import_changes_nothing() {
	assert_applies_like_an_import(&[
		RuntimeDelta::SetInputs {
			network: None,
			node_id: QR_CODE,
			inputs: qr_code_inputs(7),
		},
		RuntimeDelta::SetInput {
			network: None,
			node_id: QR_CODE,
			input_index: 6,
			input: NodeInput::value(TaggedValue::Bool(false), false),
		},
	]);
}

#[test]
fn visibility_and_call_arguments_change() {
	assert_applies_like_an_import(&[
		RuntimeDelta::SetVisibility {
			network: None,
			node_id: CONSUMER,
			visible: false,
		},
		RuntimeDelta::SetCallArgument {
			network: Some(DEFINITION),
			node_id: NodeId(40),
			call_argument: concrete!(f64),
		},
		RuntimeDelta::SetCallArgument {
			network: None,
			node_id: INLINE,
			call_argument: concrete!(f64),
		},
	]);
}

fn writing(writers: Vec<((NetworkLocation, NodeId), LayerWriter)>) -> Overlay {
	Overlay {
		writer: write_layer_path::IDENTIFIER.as_str().to_string(),
		writers: writers
			.into_iter()
			.map(|((location, node), writer)| ((location, graphene_compiler::ids::NodeId(node.0)), writer))
			.collect(),
		..Overlay::default()
	}
}

const AFTER_OUTPUT: LayerWriter = LayerWriter {
	input: None,
	levels_up: 0,
	outputs: 1,
};
const BEFORE_FIRST_INPUT: LayerWriter = LayerWriter {
	input: Some(0),
	levels_up: 1,
	outputs: 1,
};

fn inline_location() -> NetworkLocation {
	NetworkLocation::Definition(lifted_network(NetworkLocation::Root, graphene_compiler::ids::NodeId(INLINE.0)))
}

#[test]
fn a_wrapped_node_follows_the_deltas_written_to_it() {
	let overlay = writing(vec![((NetworkLocation::Root, CONSUMER), AFTER_OUTPUT), ((NetworkLocation::Root, INLINE), BEFORE_FIRST_INPUT)]);
	let deltas = [
		RuntimeDelta::SetInput {
			network: None,
			node_id: CONSUMER,
			input_index: 1,
			input: number(5.),
		},
		RuntimeDelta::SetCallArgument {
			network: None,
			node_id: CONSUMER,
			call_argument: concrete!(f64),
		},
		RuntimeDelta::SetCallArgument {
			network: None,
			node_id: INLINE,
			call_argument: concrete!(f64),
		},
		RuntimeDelta::ReplaceNode {
			network: None,
			node_id: INLINE,
			node: Box::new(holding(nested_inline(2.), vec![NodeInput::node(QR_CODE, 0)])),
		},
	];

	let (_, matches) = apply_overlaid(document(), overlay.clone(), &deltas, overlay);
	assert!(matches);
}

#[test]
fn removing_a_wrapped_node_removes_its_wrapper() {
	let overlay = writing(vec![((NetworkLocation::Root, CONSUMER), AFTER_OUTPUT), ((inline_location(), NodeId(20)), AFTER_OUTPUT)]);
	let deltas = [
		RuntimeDelta::RemoveNode { network: None, node_id: CONSUMER },
		RuntimeDelta::RemoveNode { network: None, node_id: INLINE },
	];

	let (_, matches) = apply_overlaid(document(), overlay, &deltas, Overlay::default());
	assert!(matches);
}

#[test]
fn a_wrapped_node_in_a_swapped_inline_network_is_wrapped_again() {
	let overlay = writing(vec![((inline_location(), NodeId(20)), AFTER_OUTPUT)]);
	let swap = RuntimeDelta::ReplaceNode {
		network: None,
		node_id: INLINE,
		node: Box::new(holding(nested_inline(2.), vec![NodeInput::node(QR_CODE, 0)])),
	};

	let (_, matches) = apply_overlaid(document(), overlay.clone(), &[swap], overlay);
	assert!(matches);
}

#[test]
fn a_changed_overlay_wraps_and_unwraps_only_the_nodes_it_changes() {
	let before = writing(vec![((NetworkLocation::Root, CONSUMER), AFTER_OUTPUT), ((NetworkLocation::Root, INLINE), AFTER_OUTPUT)]);
	let after = writing(vec![
		((NetworkLocation::Root, INLINE), BEFORE_FIRST_INPUT),
		((NetworkLocation::Definition(graphene_compiler::ids::NetworkId(DEFINITION.0)), NodeId(40)), AFTER_OUTPUT),
		((inline_location(), NodeId(20)), AFTER_OUTPUT),
	]);

	let (_, matches) = apply_overlaid(document(), before, &[], after);
	assert!(matches);
}

#[test]
fn previews_replace_and_restore_the_first_export() {
	let previewing = |node: NodeId| Overlay {
		previews: [(NetworkLocation::Root, NodeInput::node(node, 0))].into_iter().collect(),
		..Overlay::default()
	};
	let add_export = RuntimeDelta::SetExport {
		network: None,
		export_index: 0,
		input: Some(NodeInput::node(INLINE, 0)),
	};

	assert!(apply_overlaid(document(), Overlay::default(), &[], previewing(QR_CODE)).1);
	assert!(apply_overlaid(document(), previewing(QR_CODE), std::slice::from_ref(&add_export), previewing(CONSUMER)).1);
	assert!(apply_overlaid(document(), previewing(CONSUMER), &[add_export], Overlay::default()).1);
}

#[test]
fn a_replaced_input_stays_replaced_until_the_overlay_lets_it_go() {
	let replacing = |value: f64| Overlay {
		replaced_inputs: [((NetworkLocation::Root, graphene_compiler::ids::NodeId(CONSUMER.0), 1), number(value))].into_iter().collect(),
		..writing(vec![((NetworkLocation::Root, CONSUMER), AFTER_OUTPUT)])
	};
	let edit = RuntimeDelta::SetInput {
		network: None,
		node_id: CONSUMER,
		input_index: 1,
		input: number(5.),
	};

	assert!(apply_overlaid(document(), Overlay::default(), &[], replacing(7.)).1);
	assert!(apply_overlaid(document(), replacing(7.), std::slice::from_ref(&edit), replacing(7.)).1, "edited while replaced");
	assert!(apply_overlaid(document(), replacing(7.), &[edit], Overlay::default()).1, "edited and then shown");
}

#[test]
fn removing_a_table_entry_removes_the_wrappers_inside_it() {
	let entry = NetworkId(11);
	let added = [
		RuntimeDelta::AddNetwork {
			id: entry,
			network: Box::new(network(vec![(NodeId(60), proto("test::InEntry", vec![]))], vec![NodeInput::node(NodeId(60), 0)])),
		},
		RuntimeDelta::RemoveNetwork { id: entry },
	];
	let overlay = writing(vec![((NetworkLocation::Definition(graphene_compiler::ids::NetworkId(entry.0)), NodeId(60)), AFTER_OUTPUT)]);

	let (_, matches) = apply_overlaid(document(), overlay.clone(), &added, overlay);
	assert!(matches);
}

#[test]
fn wrapping_and_previews_change_the_fingerprint() {
	let preprocessor = preprocessor();
	let fingerprint_with = |overlay: Overlay| {
		let mut store = Store::default();
		ImportedDocument::import(&mut store, &preprocessor, document(), overlay).expect("the document imports");
		fingerprint(&mut store, &document())
	};
	let previewing = Overlay {
		previews: [(NetworkLocation::Root, NodeInput::node(QR_CODE, 0))].into_iter().collect(),
		..Overlay::default()
	};

	let plain = fingerprint_with(Overlay::default());
	assert_ne!(plain, fingerprint_with(writing(vec![((NetworkLocation::Root, CONSUMER), AFTER_OUTPUT)])));
	assert_ne!(plain, fingerprint_with(writing(vec![((inline_location(), NodeId(20)), AFTER_OUTPUT)])));
	assert_ne!(plain, fingerprint_with(previewing));
}
