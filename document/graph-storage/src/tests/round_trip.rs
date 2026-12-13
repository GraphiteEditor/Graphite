use std::borrow::Cow;
use std::collections::HashMap;

use core_types::uuid::NodeId;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NetworkLocation, NodeInput, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::{ProtoNodeIdentifier, Type, concrete};

use crate::{NetworkId, NodeMetadataSource, PeerId, Position, Registry, from_value};

/// Helper function to verify a NodeNetwork can be compiled successfully.
/// Note: This only works for complete networks with all inputs resolved.
/// Test networks with Import inputs will fail compilation (which is expected).
fn verify_network_compiles(network: &NodeNetwork) -> Result<(), String> {
	let mut network = network.clone();
	network.inline_definitions().map_err(|e| format!("Inlining failed: {e}"))?;

	let compiler = Compiler {};
	compiler.compile_single(network).map_err(|e| format!("Compilation failed: {:?}", e))?;
	Ok(())
}

/// Convert a runtime network to a storage `Registry`, returning the declarations and blobs alongside it.
/// Proto-node declaration content is no longer stored in the registry (it lives in a byte store);
/// these tests have no byte store, so they keep the extracted `Declarations` and blob bytes in hand for the back-conversion.
fn to_registry(network: &NodeNetwork) -> (Registry, crate::Declarations, crate::blob::BlobBytes) {
	let conversion = Registry::convert_from_runtime(network, &crate::NoMetadata, &Default::default(), &Default::default(), PeerId(0)).expect("Failed to convert NodeNetwork to Registry");
	(conversion.registry, conversion.declarations, conversion.blob_bytes)
}

/// A one-node network whose single node references `id` via a `TaggedValue::Resource` input, so
/// `convert_resources` (which only snapshots network-referenced resources) carries the resource.
fn network_referencing_resource(id: graphene_resource::ResourceId) -> NodeNetwork {
	network_referencing_resources(&[id])
}

/// A network with one node per resource, each referencing its resource via a `TaggedValue::Resource`
/// input, so all listed resources are network-referenced and survive conversion.
fn network_referencing_resources(ids: &[graphene_resource::ResourceId]) -> NodeNetwork {
	use graph_craft::document::value::TaggedValue;
	network_identity_nodes_with_inputs(ids.iter().map(|&id| NodeInput::value(TaggedValue::Resource(id), false)))
}

/// A network with one node per variable, each referencing its variable via a `TaggedValue::Variable`
/// input, so all listed variables are network-referenced and survive conversion.
fn network_referencing_variables(ids: &[variable_types::VariableId]) -> NodeNetwork {
	use graph_craft::document::value::TaggedValue;
	network_identity_nodes_with_inputs(ids.iter().map(|&id| NodeInput::value(TaggedValue::Variable(id), false)))
}

/// Construct a new network where for each input passed in, there is an identity node that uses that input.
fn network_identity_nodes_with_inputs(inputs: impl Iterator<Item = NodeInput>) -> NodeNetwork {
	let nodes = inputs
		.enumerate()
		.map(|(i, input)| {
			(
				NodeId(i as u64),
				DocumentNode {
					inputs: vec![input],
					implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::ops::identity::IdentityNode")),
					..Default::default()
				},
			)
		})
		.collect();

	NodeNetwork { nodes, ..Default::default() }
}

fn create_simple_network() -> NodeNetwork {
	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(1), 0)],
		nodes: [
			(
				NodeId(0),
				DocumentNode {
					inputs: vec![NodeInput::import(concrete!(u32), 0), NodeInput::import(concrete!(u32), 1)],
					implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::structural::ConsNode")),
					..Default::default()
				},
			),
			(
				NodeId(1),
				DocumentNode {
					inputs: vec![NodeInput::node(NodeId(0), 0)],
					implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::ops::AddPairNode")),
					..Default::default()
				},
			),
		]
		.into_iter()
		.collect(),
		..Default::default()
	}
}

const NESTED: graph_craft::document::NetworkId = graph_craft::document::NetworkId(5);

/// Creates a network with a nested sub-network
fn create_nested_network() -> NodeNetwork {
	// Create a simple inner network
	let inner_network = NodeNetwork {
		exports: vec![NodeInput::node(NodeId(10), 0)],
		nodes: [(
			NodeId(10),
			DocumentNode {
				inputs: vec![NodeInput::import(concrete!(u32), 0)],
				implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::ops::identity::IdentityNode")),
				..Default::default()
			},
		)]
		.into_iter()
		.collect(),
		..Default::default()
	};

	// Create outer network that uses the inner network
	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(1), 0)],
		definitions: [(NESTED, inner_network)].into_iter().collect(),
		nodes: [
			(
				NodeId(0),
				DocumentNode {
					inputs: vec![NodeInput::import(concrete!(u32), 0)],
					implementation: DocumentNodeImplementation::Definition(NESTED),
					..Default::default()
				},
			),
			(
				NodeId(1),
				DocumentNode {
					inputs: vec![NodeInput::node(NodeId(0), 0)],
					implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::ops::identity::IdentityNode")),
					..Default::default()
				},
			),
		]
		.into_iter()
		.collect(),
		..Default::default()
	}
}

#[test]
fn test_simple_round_trip() {
	let original_network = create_simple_network();

	// Convert to Registry
	let (registry, declarations, blobs) = to_registry(&original_network);

	// Convert back to NodeNetwork
	let (converted_network, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("Failed to convert Registry back to NodeNetwork");

	// Verify structure is preserved
	assert_eq!(converted_network.nodes.len(), original_network.nodes.len(), "Node count should be preserved");
	assert_eq!(converted_network.exports.len(), original_network.exports.len(), "Export count should be preserved");

	// Verify exports reference the correct nodes
	match (&original_network.exports[0], &converted_network.exports[0]) {
		(
			NodeInput::Node {
				node_id: orig_id,
				output_index: orig_idx,
			},
			NodeInput::Node {
				node_id: conv_id,
				output_index: conv_idx,
			},
		) => {
			assert_eq!(orig_id, conv_id, "Export should reference the same node");
			assert_eq!(orig_idx, conv_idx, "Export output index should match");
		}
		_ => panic!("Exports should both be Node inputs"),
	}

	// Verify node implementations are preserved
	for (node_id, orig_node) in &original_network.nodes {
		let conv_node = converted_network.nodes.get(node_id).expect("Node should exist after round-trip");

		match (&orig_node.implementation, &conv_node.implementation) {
			(DocumentNodeImplementation::ProtoNode(orig_ident), DocumentNodeImplementation::ProtoNode(conv_ident)) => {
				assert_eq!(orig_ident.as_str(), conv_ident.as_str(), "ProtoNode identifier should be preserved");
			}
			_ => panic!("Implementation type should be preserved"),
		}

		// Verify input count is preserved
		assert_eq!(conv_node.inputs.len(), orig_node.inputs.len(), "Input count should be preserved");
	}
}

#[test]
fn test_nested_network_round_trip() {
	let original_network = create_nested_network();

	// Convert to Registry
	let (registry, declarations, blobs) = to_registry(&original_network);

	// Convert back to NodeNetwork
	let (converted_network, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("Failed to convert Registry back to NodeNetwork");

	// Verify structure is preserved
	assert_eq!(converted_network.nodes.len(), original_network.nodes.len(), "Node count should be preserved");

	// Find the node with nested network
	let orig_nested_node = original_network.nodes.get(&NodeId(0)).expect("Node 0 should exist");
	let conv_nested_node = converted_network.nodes.get(&NodeId(0)).expect("Node 0 should exist after round-trip");

	// The nested network is preserved as an entry of the root's definitions table
	match (&orig_nested_node.implementation, &conv_nested_node.implementation) {
		(DocumentNodeImplementation::Definition(orig_id), DocumentNodeImplementation::Definition(id)) => {
			let orig_inner = &original_network.definitions[orig_id];
			let conv_inner = converted_network.definitions.get(id).expect("the nested network is a table entry");
			assert_eq!(orig_inner.nodes.len(), conv_inner.nodes.len(), "Inner network node count should be preserved");
			assert_eq!(orig_inner.exports.len(), conv_inner.exports.len(), "Inner network export count should be preserved");
		}
		_ => panic!("Nested network should be preserved"),
	}
}

#[test]
fn test_registry_structure() {
	let network = create_simple_network();

	let (registry, _declarations, _blobs) = to_registry(&network);

	assert!(registry.resources.len() >= 2, "Should have proto-node declaration resources");
	assert!(!registry.networks.is_empty(), "Should have at least one network");

	let root_network = registry.networks.get(&crate::ROOT_NETWORK).expect("Root network should exist");
	assert_eq!(root_network.exports.len(), network.exports.len(), "Export count should match");

	// Exports are first-class slots, no synthetic identity nodes in node_instances.
	for slot in &root_network.exports {
		assert!(slot.target.is_some(), "Round-tripped exports should have a target");
	}
}

#[test]
fn test_nested_network_flattening() {
	let network = create_nested_network();

	let registry = Registry::try_from(&network).expect("Failed to convert to Registry");

	// Outer network has 2 nodes, one of which contains a nested network with 1 node.
	// No more identity-node padding, so node_instances has exactly the real nodes.
	let expected_nodes = 3;
	assert_eq!(
		registry.node_instances.len(),
		expected_nodes,
		"Registry should have exactly {} nodes, found {}",
		expected_nodes,
		registry.node_instances.len()
	);

	// Two networks: root (ROOT_NETWORK) and nested (1).
	assert!(registry.networks.len() >= 2, "Should have at least 2 networks (root + nested)");
}

#[test]
fn test_metadata_preservation() {
	// Create a network with nodes that have non-default metadata
	let network = NodeNetwork {
		exports: vec![NodeInput::node(NodeId(1), 0)],
		nodes: [
			(
				NodeId(0),
				DocumentNode {
					inputs: vec![NodeInput::import(concrete!(f64), 0), NodeInput::import(Type::Generic(Cow::Borrowed("T")), 1)],
					implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("test::NodeWithMetadata")),
					call_argument: concrete!(String),
					visible: false, // Non-default value
					..Default::default()
				},
			),
			(
				NodeId(1),
				DocumentNode {
					inputs: vec![NodeInput::node(NodeId(0), 0)],
					implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("test::OutputNode")),
					call_argument: concrete!((u32, u32)),
					..Default::default()
				},
			),
		]
		.into_iter()
		.collect(),
		..Default::default()
	};

	// Convert to Registry and back
	let (registry, declarations, blobs) = to_registry(&network);
	let (converted, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("Failed to convert back to NodeNetwork");

	// Verify call_argument is preserved
	let orig_node_0 = network.nodes.get(&NodeId(0)).unwrap();
	let conv_node_0 = converted.nodes.get(&NodeId(0)).unwrap();
	assert_eq!(orig_node_0.call_argument, conv_node_0.call_argument, "call_argument for node 0 should be preserved");

	let orig_node_1 = network.nodes.get(&NodeId(1)).unwrap();
	let conv_node_1 = converted.nodes.get(&NodeId(1)).unwrap();
	assert_eq!(orig_node_1.call_argument, conv_node_1.call_argument, "call_argument for node 1 should be preserved");

	// Verify visible is preserved
	assert_eq!(orig_node_0.visible, conv_node_0.visible, "visible should be preserved");

	// Verify import_type is preserved for Import inputs
	match (&orig_node_0.inputs[0], &conv_node_0.inputs[0]) {
		(NodeInput::Import { import_type: orig_type, .. }, NodeInput::Import { import_type: conv_type, .. }) => {
			assert_eq!(orig_type, conv_type, "import_type for first import should be preserved (f64)");
		}
		_ => panic!("First input should be Import"),
	}

	match (&orig_node_0.inputs[1], &conv_node_0.inputs[1]) {
		(NodeInput::Import { import_type: orig_type, .. }, NodeInput::Import { import_type: conv_type, .. }) => {
			assert_eq!(orig_type, conv_type, "import_type for second import should be preserved (generic T)");
		}
		_ => panic!("Second input should be Import"),
	}
}

#[test]
fn test_demo_artwork_round_trip() {
	use graph_craft::util::DEMO_ART;

	// Test each demo artwork
	for artwork_name in DEMO_ART {
		println!("Testing artwork: {}", artwork_name);

		let path = format!("../../demo-artwork/{artwork_name}.graphite");
		let mut original_network = futures::executor::block_on(document_loader::open_document(std::path::Path::new(&path))).unwrap().network;
		original_network.lift_nested_networks();

		// Convert to Registry
		let (registry, declarations, blobs) = to_registry(&original_network);

		// Convert back to NodeNetwork
		let (converted_network, _) = registry
			.to_runtime_with_metadata(&declarations, &blobs)
			.unwrap_or_else(|e| panic!("Failed to convert {} back to NodeNetwork: {:?}", artwork_name, e));

		// Basic structural checks
		assert_eq!(original_network.nodes.len(), converted_network.nodes.len(), "{}: Node count should be preserved", artwork_name);

		assert_eq!(original_network.exports.len(), converted_network.exports.len(), "{}: Export count should be preserved", artwork_name);

		// Verify each node's metadata is preserved
		for (node_id, orig_node) in &original_network.nodes {
			let conv_node = converted_network
				.nodes
				.get(node_id)
				.unwrap_or_else(|| panic!("{}: Node {:?} should exist after round-trip", artwork_name, node_id));

			// Check metadata fields
			assert_eq!(
				orig_node.call_argument, conv_node.call_argument,
				"{}: call_argument should be preserved for node {:?}",
				artwork_name, node_id
			);
			assert_eq!(orig_node.visible, conv_node.visible, "{}: visible should be preserved for node {:?}", artwork_name, node_id);

			// Check input count
			assert_eq!(
				orig_node.inputs.len(),
				conv_node.inputs.len(),
				"{}: Input count should be preserved for node {:?}",
				artwork_name,
				node_id
			);
		}

		// Verify the converted demo artwork can be compiled (demo artworks are complete networks)
		verify_network_compiles(&converted_network).unwrap_or_else(|e| panic!("{}: Converted artwork should compile successfully: {}", artwork_name, e));

		println!("✓ {} passed", artwork_name);
	}
}

/// Per-node UI state used by the in-test metadata source. Keyed by `(network, local_id)`.
#[derive(Clone, Debug, Default, PartialEq)]
struct UiState {
	position: Option<Position>,
	is_layer: bool,
	display_name: Option<String>,
	locked: bool,
	pinned: bool,
}

/// In-test `NodeMetadataSource` backed by a `HashMap` keyed on the `(network, local_id)` addressing
/// the editor would use.
struct TestMetadata {
	entries: HashMap<(NetworkLocation, NodeId), UiState>,
}

impl TestMetadata {
	fn new() -> Self {
		Self { entries: HashMap::new() }
	}

	fn insert(&mut self, network: NetworkLocation, local_id: NodeId, state: UiState) {
		self.entries.insert((network, local_id), state);
	}

	fn get(&self, network: NetworkLocation, local_id: NodeId) -> Option<&UiState> {
		self.entries.get(&(network, local_id))
	}
}

impl NodeMetadataSource for TestMetadata {
	fn position(&self, network: NetworkLocation, local_id: NodeId) -> Option<Position> {
		self.get(network, local_id).and_then(|s| s.position)
	}
	fn is_layer(&self, network: NetworkLocation, local_id: NodeId) -> bool {
		self.get(network, local_id).is_some_and(|s| s.is_layer)
	}
	fn display_name(&self, network: NetworkLocation, local_id: NodeId) -> Option<&str> {
		self.get(network, local_id).and_then(|s| s.display_name.as_deref())
	}
	fn locked(&self, network: NetworkLocation, local_id: NodeId) -> bool {
		self.get(network, local_id).is_some_and(|s| s.locked)
	}
	fn pinned(&self, network: NetworkLocation, local_id: NodeId) -> bool {
		self.get(network, local_id).is_some_and(|s| s.pinned)
	}
}

/// Round-trips a nested network with editor metadata: layer + absolute position on one node,
/// node-in-chain on another, layer-in-stack inside a nested network. Asserts every entry comes
/// back unchanged and addressed by the correct `(network_path, local_id)`.
#[test]
fn test_ui_metadata_round_trip() {
	let network = create_nested_network();

	let mut metadata = TestMetadata::new();

	// Root-network node 0 (the one with a nested network): a layer at an absolute position with
	// a display name.
	metadata.insert(
		None,
		NodeId(0),
		UiState {
			position: Some(Position::Absolute([3, 5])),
			is_layer: true,
			display_name: Some("Outer layer".into()),
			locked: true,
			pinned: false,
		},
	);

	// Root-network node 1: a plain node in a chain.
	metadata.insert(
		None,
		NodeId(1),
		UiState {
			position: Some(Position::Relative([-7, 0])),
			..Default::default()
		},
	);

	// Nested-network node 10 (lives under node 0): a layer in a stack.
	metadata.insert(
		Some(NESTED),
		NodeId(10),
		UiState {
			position: Some(Position::Relative([0, 10])),
			is_layer: true,
			..Default::default()
		},
	);

	let conversion = Registry::convert_from_runtime(&network, &metadata, &Default::default(), &Default::default(), PeerId(0)).expect("Failed to convert to Registry with metadata");
	let declarations = conversion.declarations;
	let blobs = conversion.blob_bytes;
	let registry = conversion.registry;

	let (converted, entries) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("Failed to convert Registry back with metadata");

	// Graph structure still round-trips.
	assert_eq!(converted.nodes.len(), network.nodes.len());

	// Three entries — one per node we attached metadata to.
	assert_eq!(entries.len(), 3, "expected 3 metadata entries, got {}: {entries:#?}", entries.len());

	// Look entries back up by their address so we don't rely on emission order.
	let lookup: HashMap<(NetworkLocation, NodeId), &crate::NodeMetadataEntry> = entries.iter().map(|e| ((e.network, e.local_id), e)).collect();

	let root_layer = lookup.get(&(NetworkLocation::default(), NodeId(0))).expect("entry for root-network layer node missing");
	assert_eq!(root_layer.position, Some(Position::Absolute([3, 5])));
	assert!(root_layer.is_layer);
	assert_eq!(root_layer.display_name.as_deref(), Some("Outer layer"));
	assert!(root_layer.locked);
	assert!(!root_layer.pinned);

	let root_node = lookup.get(&(NetworkLocation::default(), NodeId(1))).expect("entry for root-network chain node missing");
	assert_eq!(root_node.position, Some(Position::Relative([-7, 0])));
	assert!(!root_node.is_layer);

	let DocumentNodeImplementation::Definition(nested) = converted.nodes[&NodeId(0)].implementation else {
		panic!("the nested network converts back as a table entry")
	};
	let nested_layer = lookup.get(&(Some(nested), NodeId(10))).expect("entry for nested layer-in-stack missing");
	assert_eq!(nested_layer.position, Some(Position::Relative([0, 10])));
	assert!(nested_layer.is_layer);
}

/// A runtime `ResourceRegistry` (source chain + resolved hash) survives conversion into the storage
/// `Registry`: source bodies are preserved in priority order and the hash carries through.
#[test]
fn resources_round_trip_through_from_runtime() {
	use graphene_resource::{DataSource, ResourceHash, ResourceId, ResourceRegistry};

	let mut resources = ResourceRegistry::new();
	let variables = variable_types::VariableValues::default();
	let id = ResourceId::new();
	// Two sources in chain order: an embedded fallback then a URL.
	resources.push_source_back(&id, DataSource::Embedded);
	resources.push_source_back(&id, DataSource::Url("https://example.com/img.png".parse().unwrap()));
	let hash = ResourceHash::from(&b"image bytes"[..]);
	resources.resolve(&id, hash);

	// The resource must be referenced by a node to be snapshotted: `convert_resources` only carries
	// resources the network uses (orphans in the runtime cache, e.g. retained across undo, are dropped).
	let network = network_referencing_resource(id);

	let registry = Registry::from_runtime_with_metadata(&network, &crate::NoMetadata, &resources, &variables, PeerId(7)).expect("from_runtime failed");

	let entry = registry.resources.get(&id).expect("resource entry present in storage registry");
	assert_eq!(entry.hash, Some(hash), "resolved hash carried through");
	assert_eq!(entry.sources.len(), 2, "both sources carried through");

	// The chain iterates in priority order; decode bodies back to DataSource to compare.
	let decoded: Vec<DataSource> = entry.sources.iter().map(|(_, v)| from_value(&v.source).expect("source body decodes")).collect();
	assert_eq!(decoded, vec![DataSource::Embedded, DataSource::Url("https://example.com/img.png".parse().unwrap())]);

	// All source keys carry the document peer.
	assert!(entry.sources.iter().all(|(key, _)| key.peer == PeerId(7)), "source keys scoped to the document peer");
}

/// Full resource round-trip: a runtime `ResourceRegistry` converted into storage and back is equal
/// to the original (source chains in order, resolved hashes preserved).
#[test]
fn resource_registry_round_trips_runtime_to_storage_to_runtime() {
	use graphene_resource::{DataSource, ResourceHash, ResourceId, ResourceRegistry};

	let mut original = ResourceRegistry::new();

	// A resolved resource with a two-entry fallback chain.
	let image = ResourceId::new();
	original.push_source_back(&image, DataSource::Embedded);
	original.push_source_back(&image, DataSource::Url("https://example.com/img.png".parse().unwrap()));
	original.resolve(&image, ResourceHash::from(&b"image bytes"[..]));

	// An unresolved resource (sources but no hash yet).
	let font = ResourceId::new();
	original.push_source_back(
		&font,
		DataSource::Font {
			family: "Inter".into(),
			style: Some("Bold".into()),
		},
	);

	// Both resources must be referenced by a node to be snapshotted (see `convert_resources`).
	let network = network_referencing_resources(&[image, font]);

	let registry = Registry::from_runtime_with_metadata(&network, &crate::NoMetadata, &original, &Default::default(), PeerId(3)).expect("from_runtime failed");
	let restored = registry.to_resource_registry().expect("to_resource_registry failed");

	// Compare the two document resources specifically; the referencing nodes' proto-node declarations
	// also become resources in the registry, so the restored set is a superset of `original`.
	for id in [image, font] {
		assert_eq!(
			restored.info(&id).map(|info| info.sources),
			original.info(&id).map(|info| info.sources),
			"sources for {id:?} did not survive the round-trip"
		);
		assert_eq!(
			restored.info(&id).and_then(|info| info.hash.copied()),
			original.info(&id).and_then(|info| info.hash.copied()),
			"resolved hash for {id:?} did not survive the round-trip"
		);
	}
}

/// A resource present in the runtime cache but not referenced by any node is *not* snapshotted into the
/// storage registry. This is the orphan case: undoing an image paste removes the node but the runtime
/// keeps the resource alive for redo, so a later diff must not see the orphan as a new `AddResource`
/// (which would resurface the undone paste as a phantom interaction). Regression guard for that divergence.
#[test]
fn unreferenced_runtime_resource_is_not_snapshotted() {
	use graphene_resource::{DataSource, ResourceHash, ResourceId, ResourceRegistry};

	let referenced = ResourceId::new();
	let orphan = ResourceId::new();

	let mut resources = ResourceRegistry::new();
	for id in [referenced, orphan] {
		resources.push_source_back(&id, DataSource::Embedded);
		resources.resolve(&id, ResourceHash::from(&b"bytes"[..]));
	}

	// Only `referenced` is wired to a node; `orphan` lingers in the cache (as it would after an undo).
	let network = network_referencing_resource(referenced);

	let registry = Registry::from_runtime_with_metadata(&network, &crate::NoMetadata, &resources, &Default::default(), PeerId(1)).expect("from_runtime failed");

	assert!(registry.resources.contains_key(&referenced), "the network-referenced resource must be snapshotted");
	assert!(!registry.resources.contains_key(&orphan), "the unreferenced (orphan) resource must not be snapshotted");
}
/// Check conversion from runtime variables to registry for variables and then back to runtime for variables
#[test]
fn variable_registry_round_trips_runtime_to_storage_to_runtime() {
	use graph_craft::document::value::TaggedValue;
	use variable_types::{PaletteEntry, PaletteId, VariableEntry, VariableId, VariableValues};

	let palette_id = PaletteId(9);
	let palette = PaletteEntry {
		name: Some("hitchhiking".to_string()),
		description: None,
		columns: Some(7),
		position: Some(5),
	};
	let variable_id = VariableId(12);
	let variable = VariableEntry {
		value: TaggedValue::Integer(4),
		name: Some("Life, the universe, and everything".to_string()),
		position: Some(5),
		palette: Some(palette_id),
	};

	let mut variables = VariableValues::default();
	variables.variables.insert(variable_id, variable);
	variables.palettes.insert(palette_id, palette);

	let network = network_referencing_variables(&[variable_id]);

	let registry = Registry::from_runtime_with_metadata(&network, &crate::NoMetadata, &Default::default(), &variables, PeerId(7)).expect("from_runtime failed");
	let restored = registry.to_variable_values().expect("to_variable_values failed");

	assert_eq!(restored, variables);
}

/// A node-input `TaggedValue::Number` must survive the storage round-trip bit-exact. Inputs are stored
/// type-erased as a `Value`, so this guards against any precision loss in the f64
/// -> Value -> f64 path for a value with a full 17-significant-digit mantissa.
#[test]
fn node_input_f64_round_trips_bit_exact() {
	use graph_craft::document::value::TaggedValue;

	// A value whose exact f64 bits matter: 1/3-ish with a non-terminating binary expansion.
	let precise = 107.33334350585939_f64;
	let network = NodeNetwork {
		nodes: [(
			NodeId(0),
			DocumentNode {
				inputs: vec![NodeInput::value(TaggedValue::Number(precise), false)],
				implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::ops::identity::IdentityNode")),
				..Default::default()
			},
		)]
		.into_iter()
		.collect(),
		..Default::default()
	};

	let (registry, declarations, blobs) = to_registry(&network);
	let (converted, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("to_runtime");

	let input = &converted.nodes.get(&NodeId(0)).expect("node 0").inputs[0];
	let NodeInput::Value { tagged_value, .. } = input else {
		panic!("expected a value input, got {input:?}")
	};
	let TaggedValue::Number(actual) = &**tagged_value else {
		panic!("expected Number, got {:?}", tagged_value)
	};

	assert_eq!(actual.to_bits(), precise.to_bits(), "f64 node input drifted: {actual} != {precise}");
}

/// Storage keys nodes by their runtime IDs, so a document reusing one in another network is rejected rather than losing a node.
#[test]
fn a_node_id_used_in_two_networks_is_rejected() {
	use graph_craft::document::NetworkId as RuntimeNetworkId;

	let mut network = create_simple_network();
	let nested = RuntimeNetworkId(5);
	network.definitions.insert(nested, create_simple_network());
	let instance = NodeId(100);
	network.nodes.insert(
		instance,
		DocumentNode {
			implementation: DocumentNodeImplementation::Definition(nested),
			..Default::default()
		},
	);

	let result = Registry::convert_from_runtime(&network, &crate::NoMetadata, &Default::default(), &Default::default(), PeerId(0));
	assert!(matches!(result, Err(crate::from_runtime::ConversionError::DuplicateNodeId(_))), "a reused node ID must not be stored");
}

#[test]
fn a_transient_node_is_rejected() {
	use core_types::registry::{NODE_METADATA, NodeFlags, NodeMetadata};

	let identifier = ProtoNodeIdentifier::new("test::TransientNode");
	let metadata = NodeMetadata {
		function_name: "transient",
		display_name: "Transient",
		category: "",
		catalog_position: None,
		icon: None,
		keywords: &[],
		fields: Vec::new(),
		description: "",
		inspector: None,
		context_features: Vec::new(),
		flags: NodeFlags {
			transient: true,
			..Default::default()
		},
		version: 1,
		output_fields: None,
	};
	NODE_METADATA.lock().unwrap().insert(identifier.clone(), metadata);

	let mut network = create_simple_network();
	network.nodes.insert(
		NodeId(100),
		DocumentNode {
			implementation: DocumentNodeImplementation::ProtoNode(identifier),
			..Default::default()
		},
	);

	let result = Registry::convert_from_runtime(&network, &crate::NoMetadata, &Default::default(), &Default::default(), PeerId(0));
	assert!(matches!(result, Err(crate::from_runtime::ConversionError::TransientNode(_))));
}

/// A node input referencing a node in a different network can't be remapped to a valid local runtime
/// ID, so conversion must reject it rather than emit a dangling reference.
#[test]
fn cross_network_reference_is_rejected() {
	use crate::to_runtime::ConversionError;
	use crate::{Network, NodeInput};

	let (mut registry, declarations, blobs) = to_registry(&create_simple_network());

	// `create_simple_network` wires one node's input to another, both in the root network. Find the
	// referenced storage ID, then move that node into a fresh second network so the reference crosses
	// a network boundary.
	let referenced_storage_id = registry
		.node_instances
		.values()
		.flat_map(|node| node.inputs())
		.find_map(|slot| match slot.input {
			NodeInput::Node { id: node_id, .. } => Some(node_id),
			_ => None,
		})
		.expect("simple network has a node-to-node reference");

	let other_network = NetworkId(999);
	registry.networks.insert(other_network, Network::default());
	registry.node_instances.get_mut(&referenced_storage_id).expect("referenced node exists").network = other_network;

	let error = registry.to_runtime_with_metadata(&declarations, &blobs).expect_err("cross-network reference must error");
	assert!(matches!(error, ConversionError::CrossNetworkReference { .. }), "expected CrossNetworkReference, got {error:?}");
}

/// A network's `scope_injections` (key -> (NodeId, Type)) must survive a storage round trip, with the
/// node reference resolved back to the same runtime-local ID it pointed at originally.
#[test]
fn scope_injections_round_trip() {
	let mut network = create_simple_network();
	network.scope_injections.insert("editor-api".to_string(), (NodeId(0), concrete!(u32)));

	let (registry, declarations, blobs) = to_registry(&network);
	let (converted, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("to_runtime");

	let (node_id, ty) = converted.scope_injections.get("editor-api").expect("scope injection must survive the round trip");
	assert_eq!(*node_id, NodeId(0), "the injection's node reference must resolve back to its original runtime ID");
	assert_eq!(*ty, concrete!(u32), "the injection's type must be preserved");
}

/// A stored scope injection whose node reference no longer resolves (node removed, or moved to another
/// network) must error rather than emit an injection pointing at a nonexistent runtime node.
#[test]
fn dangling_scope_injection_is_rejected() {
	use crate::TimeStamp;
	use crate::to_runtime::ConversionError;

	let (mut registry, declarations, blobs) = to_registry(&create_simple_network());

	// Store an injection pointing at a storage ID that no node carries, leaving the reference dangling
	// while the rest of the graph stays valid. The root network is whichever one holds the nodes.
	let root_network_id = registry.node_instances.values().next().expect("simple network has nodes").network();
	let injections: HashMap<String, (crate::NodeId, Type)> = [("editor-api".to_string(), (crate::NodeId(u64::MAX), concrete!(u32)))].into_iter().collect();
	registry
		.networks
		.get_mut(&root_network_id)
		.expect("root network exists")
		.attributes
		.set_serialized(crate::attr::network::SCOPE_INJECTIONS, &injections, TimeStamp::ORIGIN)
		.expect("serialize injections");

	let error = registry.to_runtime_with_metadata(&declarations, &blobs).expect_err("dangling scope injection must error");
	assert!(matches!(error, ConversionError::DanglingScopeInjection { .. }), "expected DanglingScopeInjection, got {error:?}");
}

#[test]
fn cyclic_network_reference_is_rejected() {
	use crate::to_runtime::ConversionError;
	use crate::{Implementation, Network, Node};

	// A runtime `NodeNetwork` embeds children by value and so can't be cyclic; the cycle only exists
	// in the storage form, where networks reference each other by `NetworkId`. Build it directly:
	// the root network holds a node whose implementation is the child network, whose own node points
	// back at the root, closing the loop.
	let child_network_id = NetworkId(1);

	let mut registry = Registry::default();
	registry.networks.insert(crate::ROOT_NETWORK, Network::default());
	registry.networks.insert(child_network_id, Network::default());

	registry.node_instances.insert(
		crate::NodeId(0),
		Node {
			presence: Default::default(),
			network_timestamp: Default::default(),
			inputs_timestamp: Default::default(),
			implementation: Implementation::Network(child_network_id),
			implementation_timestamp: Default::default(),
			inputs: Vec::new(),
			attributes: crate::Attributes::default(),
			network: crate::ROOT_NETWORK,
		},
	);
	registry.node_instances.insert(
		crate::NodeId(1),
		Node {
			presence: Default::default(),
			network_timestamp: Default::default(),
			inputs_timestamp: Default::default(),
			implementation: Implementation::Network(crate::ROOT_NETWORK),
			implementation_timestamp: Default::default(),
			inputs: Vec::new(),
			attributes: crate::Attributes::default(),
			network: child_network_id,
		},
	);

	let error = registry
		.to_runtime_with_metadata(&crate::Declarations::new(), &crate::blob::BlobBytes::new())
		.expect_err("cyclic network reference must error");
	assert!(matches!(error, ConversionError::CyclicNetwork(_)), "expected CyclicNetwork, got {error:?}");
}

#[test]
fn first_version_declarations_keep_their_unversioned_bytes() {
	let first = crate::EncodedDeclaration::new("math_nodes::AddNode".to_string(), 1).unwrap();
	let unversioned = crate::to_value(&serde_json::json!({ "identifier": "math_nodes::AddNode", "attributes": crate::Attributes::default() })).unwrap();
	assert_eq!(first.bytes, postcard::to_stdvec(&unversioned).unwrap());

	let second = crate::EncodedDeclaration::new("math_nodes::AddNode".to_string(), 2).unwrap();
	assert_ne!(second.id, first.id);
	assert_eq!(crate::decode_declaration(&second.bytes).unwrap().version, 2);
	assert_eq!(crate::decode_declaration(&first.bytes).unwrap().version, 1);
}

/// A table entry that several nodes name is stored once under its own ID, and converts back to the same table.
#[test]
fn a_shared_table_entry_round_trips_as_one_network() {
	use graph_craft::document::NetworkId as RuntimeNetworkId;

	let shared = RuntimeNetworkId(77);
	let mut network = create_nested_network();
	let body = network.definitions.remove(&NESTED).expect("the nested network");
	network.definitions.insert(shared, body);
	network.nodes.get_mut(&NodeId(0)).expect("node 0").implementation = DocumentNodeImplementation::Definition(shared);
	network.nodes.get_mut(&NodeId(1)).expect("node 1").implementation = DocumentNodeImplementation::Definition(shared);
	network.nodes.get_mut(&NodeId(1)).expect("node 1").inputs = vec![NodeInput::node(NodeId(0), 0)];

	let (registry, declarations, blobs) = to_registry(&network);

	assert_eq!(registry.networks.len(), 2, "the root and the one shared entry");
	assert!(registry.networks.contains_key(&NetworkId(shared.0)), "the entry is stored under its own ID");
	assert_eq!(
		registry.node_instances.values().filter(|node| node.network == NetworkId(shared.0)).count(),
		1,
		"the shared body is stored once"
	);

	let (converted, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("to_runtime");
	assert_eq!(converted, network);
}

/// Table entries that implement each other in a cycle are rejected, since the stored document could not be opened.
#[test]
fn a_definition_cycle_is_rejected() {
	use graph_craft::document::NetworkId as RuntimeNetworkId;

	let (first, second) = (RuntimeNetworkId(10), RuntimeNetworkId(11));
	let naming = |id, node_id| NodeNetwork {
		exports: vec![NodeInput::node(node_id, 0)],
		nodes: [(
			node_id,
			DocumentNode {
				implementation: DocumentNodeImplementation::Definition(id),
				..Default::default()
			},
		)]
		.into_iter()
		.collect(),
		..Default::default()
	};

	let mut network = naming(first, NodeId(0));
	network.definitions.insert(first, naming(second, NodeId(1)));
	network.definitions.insert(second, naming(first, NodeId(2)));

	let result = Registry::convert_from_runtime(&network, &crate::NoMetadata, &Default::default(), &Default::default(), PeerId(0));
	assert!(matches!(result, Err(crate::from_runtime::ConversionError::InvalidNetwork(_))), "a cycle must not be stored");
}

/// A table entry no node reaches is not part of the document, so it is not stored.
#[test]
fn an_unreached_table_entry_is_not_stored() {
	use graph_craft::document::NetworkId as RuntimeNetworkId;

	let mut network = create_simple_network();
	network.definitions.insert(RuntimeNetworkId(5), create_simple_network());

	let (registry, ..) = to_registry(&network);
	assert_eq!(registry.networks.keys().copied().collect::<Vec<_>>(), vec![crate::ROOT_NETWORK]);
}

/// A large input value is stored as a blob and read back from the blob bytes.
#[test]
fn large_input_value_round_trips_through_a_blob() {
	use graph_craft::document::value::TaggedValue;

	let large = TaggedValue::String("x".repeat(crate::blob::BLOB_THRESHOLD));
	let network = NodeNetwork {
		nodes: [(
			NodeId(0),
			DocumentNode {
				inputs: vec![NodeInput::value(large, false), NodeInput::value(TaggedValue::Number(1.), false)],
				implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("graphene_core::ops::identity::IdentityNode")),
				..Default::default()
			},
		)]
		.into_iter()
		.collect(),
		..Default::default()
	};

	let (registry, declarations, blobs) = to_registry(&network);
	let inputs = registry.node_instances.values().next().expect("the node converts").inputs();
	let blob = inputs[0].input.blob().expect("the large value becomes a blob");
	assert!(inputs[1].input.blob().is_none(), "a small value stays inline");
	assert_eq!(blobs.keys().collect::<Vec<_>>(), [&blob]);

	let (converted, _) = registry.to_runtime_with_metadata(&declarations, &blobs).expect("to_runtime");
	assert_eq!(converted, network);

	let error = registry.to_runtime_with_metadata(&declarations, &crate::blob::BlobBytes::new()).expect_err("a missing blob must error");
	assert!(matches!(error, crate::to_runtime::ConversionError::BlobNotFound(hash) if hash == blob), "{error}");
}

/// Names the nested network a built-in definition at `version`.
struct ReferenceMetadata {
	version: u32,
}

impl NodeMetadataSource for ReferenceMetadata {
	fn reference(&self, network: NetworkLocation) -> Option<crate::NetworkReference> {
		(network == Some(NESTED)).then(|| crate::NetworkReference {
			identifier: "Merge".into(),
			version: self.version,
		})
	}
}

#[test]
fn network_reference_round_trips_with_its_version() {
	for version in [1, 2] {
		let network = create_nested_network();
		let conversion = Registry::convert_from_runtime(&network, &ReferenceMetadata { version }, &Default::default(), &Default::default(), PeerId(0)).expect("the nested network converts");

		let stored: Vec<_> = conversion.registry.networks.values().filter_map(|network| crate::NetworkReference::read(&network.attributes)).collect();
		assert_eq!(stored, vec![crate::NetworkReference { identifier: "Merge".into(), version }]);

		let (_, _, network_entries, _) = conversion
			.registry
			.to_runtime_with_full_metadata(&conversion.declarations, &conversion.blob_bytes)
			.expect("the registry converts back");
		let references: Vec<_> = network_entries.iter().filter_map(|entry| entry.reference.as_deref()).collect();
		assert_eq!(references, vec!["Merge"]);
	}
}
