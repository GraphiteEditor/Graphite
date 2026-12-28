mod apply;
mod caches;
mod catalog;
#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
pub(crate) use catalog::shipped_node_id;
#[cfg(test)]
pub(crate) use derived_ids::derived_node_id;
#[cfg(test)]
mod characterization_tests;
mod connectors;
mod derived_ids;
mod deserialization;
pub mod editor_delta;
#[cfg(test)]
mod editor_delta_tests;
mod geometry;
mod hit_tests;
mod invalidation;
mod layout;
mod layout_pass;
mod memo_network;
mod mutations;
mod queries;
mod reconcile;
mod resolved_types;
pub mod storage_metadata;
mod store;
mod structure;
mod template;
mod types;
#[cfg(test)]
mod validation;
mod view;

pub use editor_delta::{EditorDelta, NetworkMetadataChange, NodeMetadataChange};
pub use graph_ui::geometry::{Part, PartTarget};
pub use layout_pass::NetworkLayout;
pub use reconcile::{ReconcileError, Reconciled};
use store::Guarded;
pub use store::NodeLocator;
pub use structure::vector_outline_targets;
pub use template::*;
pub use types::*;
pub use view::{NetworkError, NetworkView};

use super::document_metadata::{DocumentMetadata, LayerNodeIdentifier, NodeRelations};
use super::misc::PTZ;
use super::nodes::SelectedNodes;
use crate::consts::{
	EXPORTS_TO_RIGHT_EDGE_PIXEL_GAP, EXPORTS_TO_TOP_EDGE_PIXEL_GAP, GRID_SIZE, IMPORTS_TO_LEFT_EDGE_PIXEL_GAP, IMPORTS_TO_TOP_EDGE_PIXEL_GAP, LAYER_INDENT_OFFSET, NODE_CHAIN_WIDTH, STACK_VERTICAL_GAP,
};
use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_document_node_type, resolve_proto_node_definition, resolve_proto_node_type};
use crate::messages::portfolio::document::node_graph::utility_types::{InputTooltip, OutputTooltip};
use crate::messages::portfolio::document::utility_types::network_interface::resolved_types::ResolvedDocumentNodeTypes;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::tool_messages::tool_prelude::NumberInputMode;
use deserialization::deserialize_node_persistent_metadata;
use glam::{DAffine2, DVec2, IVec2};
use graph_craft::Type;
use graph_craft::application_io::resource::ResourceId;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, LiftedNetwork, NetworkId, NetworkLocation, NodeId, NodeInput, NodeNetwork, OldDocumentNodeImplementation, OldNodeNetwork};
use graph_ui::geometry::is_thick_wire;
use graph_ui::router::route;
use graphene_std::Appearance;
use graphene_std::math::quad::Quad;
use graphene_std::registry::MULTI_OUTPUT_NODES;
use graphene_std::transform::Footprint;
use graphene_std::vector::click_target::{ClickTarget, ClickTargetType, FreePoint};
use graphene_std::vector::{Vector, VectorGeometry, VectorModificationType};
use kurbo::BezPath;
use memo_network::MemoNetwork;
use serde_json::{Value, json};
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::Hash;
use std::ops::Deref;
use std::sync::Arc;

/// All network modifications should be done through this API, so the fields cannot be public. However, all fields within this struct can be public since it it not possible to have a public mutable reference.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct NodeNetworkInterface {
	/// The node graph that generates this document's artwork. It recursively stores its sub-graphs, so this root graph is the whole snapshot of the document content.
	/// A public mutable reference should never be created. It should only be mutated through custom setters which perform the necessary side effects to keep network_metadata in sync
	network: Guarded<MemoNetwork>,
	/// Stores all editor information for a NodeNetwork. Should automatically kept in sync by the setter methods when changes to the document network are made.
	network_metadata: Guarded<NodeNetworkMetadata>,
	// TODO: Wrap in a TransientCache
	/// Stores the document network's structural topology. Should automatically kept in sync by the setter methods when changes to the document network are made.
	#[serde(skip)]
	document_metadata: DocumentMetadata,
	/// The geometry last given by [`Self::compute_modified_vector`].
	#[serde(skip)]
	modified_vectors: RefCell<ModifiedVectors>,
	/// The answers last given by [`Self::is_point_on`] and [`Self::is_point_within`].
	#[serde(skip)]
	point_hits: RefCell<PointHits>,
	/// All input/output types based on the compiled network.
	#[serde(skip)]
	pub resolved_types: ResolvedDocumentNodeTypes,
	#[serde(skip)]
	transaction_status: TransactionStatus,
	/// Whether the transaction last started is of a change made in the interface around the canvas.
	#[serde(skip)]
	transaction_is_of_widget: bool,
	/// What the writes since the last drain changed, in write order except that writing a value again keeps its first place, appended by `store.rs` alone.
	///
	/// Emitting here rather than in the mutators makes it impossible to write without saying what was
	/// written, the same way writing through the store makes it impossible to update one tree without
	/// the other. Transient: a snapshot clone starts empty, since the snapshot is a state rather than
	/// a set of changes.
	#[serde(skip)]
	deltas: store::DeltaLog,
	/// The document network nodes the open transaction has written to, read from `deltas`, for the Layers panel to highlight during an edit like a drag.
	#[serde(skip)]
	transaction_edited_nodes: HashSet<NodeId>,
	/// How far into `deltas` the reading for `transaction_edited_nodes` has reached.
	#[serde(skip)]
	transaction_edited_nodes_scanned: usize,
	/// Whether `transaction_edited_nodes` changed since `update_transaction_edited_nodes` last reported it.
	#[serde(skip)]
	transaction_edited_nodes_changed: bool,
	/// The redirect dots in each network that an edit took a wire from, and on which side, since `remove_orphaned_dots` last judged them there.
	/// Only these are judged, so a Passthrough left without a wire by anything other than an edit (like one a migration made from a removed node) is left in place.
	#[serde(skip)]
	dots_that_lost_a_wire: HashMap<Vec<NodeId>, HashSet<(NodeId, DotSide)>>,
	/// The table entries the last paste carried, under the IDs they take here, added once a node names one.
	#[serde(skip)]
	carried_definitions: HashMap<NetworkId, CopiedDefinition>,
}

/// Each layer's geometry with the changes its Path node makes, for as long as neither the network nor what a render reported changes.
#[derive(Debug, Default)]
struct ModifiedVectors {
	/// The revision of the network and the generation of the metadata they were worked out at.
	made_at: (u64, u64),
	by_layer: HashMap<LayerNodeIdentifier, ModifiedVector>,
}

/// What's known of a layer's geometry, each worked out the first time it's needed.
#[derive(Debug, Default)]
struct ModifiedVector {
	/// The visible Path node in the layer's chain.
	path_node: OnceCell<Option<NodeId>>,
	geometry: OnceCell<Option<Arc<VectorGeometry>>>,
	/// What [`NodeNetworkInterface::local_transform_feeds`] answers.
	local_transform_feeds: OnceCell<bool>,
}

/// Which layers one point is on, whether or not they're shown, for as long as those stay where they are in the same view.
#[derive(Debug, Default)]
struct PointHits {
	/// The point in document space, the generation of the metadata with the click targets and transforms, and the view that places what has yet to render.
	asked_with: (DVec2, u64, DAffine2),
	/// Whether it's on the layer's own click targets, for the layers with bounds that it's within.
	own: HashMap<LayerNodeIdentifier, bool>,
	/// Whether it's on the group, by its own click targets or those of any descendant.
	groups: HashMap<LayerNodeIdentifier, bool>,
	/// Whether it's on the layer with children or on anything inside.
	within: HashMap<LayerNodeIdentifier, bool>,
}

impl Clone for NodeNetworkInterface {
	fn clone(&self) -> Self {
		Self {
			network: self.network.clone(),
			network_metadata: self.network_metadata.clone(),
			document_metadata: Default::default(),
			modified_vectors: Default::default(),
			point_hits: Default::default(),
			resolved_types: Default::default(),
			transaction_status: TransactionStatus::Finished,
			transaction_is_of_widget: false,
			deltas: store::DeltaLog::default(),
			transaction_edited_nodes: HashSet::new(),
			transaction_edited_nodes_scanned: 0,
			transaction_edited_nodes_changed: false,
			dots_that_lost_a_wire: HashMap::new(),
			carried_definitions: HashMap::new(),
		}
	}
}

impl PartialEq for NodeNetworkInterface {
	fn eq(&self, other: &Self) -> bool {
		self.network == other.network && self.network_metadata == other.network_metadata
	}
}

impl NodeNetworkInterface {
	/// Gives each entry under a catalog ID that differs from the shipped network a fresh ID, rekeying its nodes so they can't collide with the shipped network's.
	pub fn give_diverged_catalog_entries_new_ids(&mut self) {
		loop {
			let metadata_definitions = &self.network_metadata.persistent_metadata.definitions;
			let diverged: HashMap<NetworkId, NetworkId> = self
				.document_network()
				.definitions
				.iter()
				.filter(|(id, network)| {
					let Some(shipped) = catalog::entry(**id) else { return false };
					let metadata = metadata_definitions.get(id).map(|metadata| &metadata.persistent_metadata);
					shipped.network != **network || !metadata.is_some_and(|metadata| same_content_as_shipped(&shipped.metadata.persistent_metadata, metadata))
				})
				.map(|(id, _)| (*id, NetworkId::new()))
				.collect();
			if diverged.is_empty() {
				return;
			}

			self.migrate_graph(|network| {
				for (old, new) in &diverged {
					if let Some(mut definition) = network.definitions.remove(old) {
						definition.map_ids(|node_id| derived_ids::derived_node_id(*new, node_id));
						network.definitions.insert(*new, definition);
					}
				}
				let networks = std::iter::once(&mut network.nodes).chain(network.definitions.values_mut().map(|definition| &mut definition.nodes));
				for node in networks.flat_map(|nodes| nodes.values_mut()) {
					if let DocumentNodeImplementation::Definition(id) = &mut node.implementation
						&& let Some(new) = diverged.get(id)
					{
						*id = *new;
					}
				}
			});
			self.migrate_metadata(|metadata, _| {
				for (old, new) in &diverged {
					if let Some(mut definition) = metadata.persistent_metadata.definitions.remove(old) {
						derived_ids::rekey_node_metadata(*new, &mut definition.persistent_metadata);
						definition.transient_metadata = Default::default();
						metadata.persistent_metadata.definitions.insert(*new, definition);
					}
				}
			});
		}
	}

	/// Gives each catalog entry the shipped interface, which the catalog owns rather than the document.
	pub fn adopt_catalog_interfaces(&mut self) {
		let ids: Vec<NetworkId> = self.document_network().definitions.keys().copied().collect();
		for id in ids {
			self.adopt_catalog_interface(id);
		}
	}

	/// Gives the table entry `id` the shipped interface if it is a catalog entry, which storage keeps none of.
	pub(crate) fn adopt_catalog_interface(&mut self, id: NetworkId) {
		let Some(shipped) = catalog::entry(id) else { return };
		let shipped = shipped.metadata.persistent_metadata;

		self.migrate_metadata(|metadata, _| {
			let Some(definition_metadata) = metadata.persistent_metadata.definitions.get_mut(&id) else {
				return;
			};
			let persistent = &mut definition_metadata.persistent_metadata;
			persistent.import_metadata = shipped.import_metadata;
			persistent.export_names = shipped.export_names;
			persistent.export_descriptions = shipped.export_descriptions;
		});
	}

	// TODO: Eventually remove this document upgrade code
	/// Gives the nodes of each definition reusing a node ID from another network IDs derived from the definition, for a document from before node IDs were unique across it.
	/// Catalog entries keep their IDs.
	pub fn give_reused_node_ids_new_ids(&mut self) {
		let document_network = self.document_network();
		let mut used: HashSet<NodeId> = document_network.nodes.keys().copied().collect();
		let mut definition_ids: Vec<NetworkId> = document_network.definitions.keys().copied().collect();
		definition_ids.sort_by_key(|id| (!catalog::is_protected(*id), *id));

		let mut rekeyed = Vec::new();
		for id in definition_ids {
			let node_ids = document_network.definitions[&id].nodes.keys();
			if node_ids.clone().any(|node_id| used.contains(node_id)) {
				used.extend(node_ids.map(|node_id| derived_ids::derived_node_id(id, *node_id)));
				rekeyed.push(id);
			} else {
				used.extend(node_ids.copied());
			}
		}
		if rekeyed.is_empty() {
			return;
		}

		self.migrate_graph(|network| {
			for id in &rekeyed {
				if let Some(definition) = network.definitions.get_mut(id) {
					definition.map_ids(|node_id| derived_ids::derived_node_id(*id, node_id));
				}
			}
		});
		self.migrate_metadata(|metadata, _| {
			for id in &rekeyed {
				if let Some(definition) = metadata.persistent_metadata.definitions.get_mut(id) {
					derived_ids::rekey_node_metadata(*id, &mut definition.persistent_metadata);
					definition.transient_metadata = Default::default();
				}
			}
		});
	}

	// TODO: Eventually remove this document upgrade code
	/// Moves every inline network into the definitions table, for a document that predates the table.
	pub fn lift_nested_networks(&mut self) {
		let mut lifted = Vec::new();
		self.migrate_graph(|network| lifted = network.lift_nested_networks());
		self.migrate_metadata(|metadata, _| metadata.lift_nested_metadata(&lifted));
	}

	// TODO: Eventually remove this document upgrade code
	/// Normalizes the stored types of every node at every nesting level, for an older document whose stored types predate the current form.
	pub fn normalize_stored_types(&mut self) {
		self.migrate_graph(NodeNetwork::normalize_stored_types);
	}

	// TODO: Eventually remove this document upgrade code
	/// Add DocumentNodePath input to the PathModifyNode protonode
	pub fn migrate_path_modify_node(&mut self) {
		self.migrate_graph(fix_network);
		fn fix_network(network: &mut NodeNetwork) {
			for definition in network.definitions.values_mut() {
				fix_network(definition);
			}
			for node in network.nodes.values_mut() {
				if let Some(network) = node.implementation.get_network_mut() {
					fix_network(network);
				}
				if let DocumentNodeImplementation::ProtoNode(protonode) = &node.implementation
					&& protonode.as_str().contains("PathModifyNode")
					&& node.inputs.len() < 3
				{
					node.inputs.push(NodeInput::Reflection(graph_craft::document::DocumentNodeMetadata::DocumentNodePath));
				}
			}
		}
	}
}

#[cfg(test)]
mod network_interface_tests {
	use crate::test_utils::test_prelude::*;
	#[tokio::test]
	async fn copy_isolated_node() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let rectangle = editor
			.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::rectangle::IDENTIFIER))
			.await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![rectangle] }).await;
		let clipboard = editor.copy_to_clipboard(NodeGraphMessage::Copy).await.expect("copy message should be dispatched");
		println!("Clipboard: {clipboard:?}");
		editor.paste_from_clipboard(clipboard).await;
		let nodes = &editor.active_document().network_interface.document_network().nodes;
		let original = nodes.get(&rectangle).expect("original node should exist");
		assert!(
			nodes.iter().any(|(node_id, other)| *node_id != rectangle && other == original),
			"duplicated node should exist\nother nodes: {nodes:#?}\noriginal {original:#?}"
		);
	}

	#[test]
	fn instance_paths_resolve_through_the_definitions_table() {
		use super::*;

		let definition = NetworkId(1);
		let instance = |implementation| DocumentNode { implementation, ..Default::default() };
		let instances = [NodeId(10), NodeId(11)];

		let network = NodeNetwork {
			nodes: instances.iter().map(|&id| (id, instance(DocumentNodeImplementation::Definition(definition)))).collect(),
			definitions: [(definition, NodeNetwork::value_network(instance(DocumentNodeImplementation::default())))].into_iter().collect(),
			..Default::default()
		};

		let mut definition_metadata = NodeNetworkMetadata::default();
		definition_metadata.persistent_metadata.reference = Some("Artboard".into());
		definition_metadata.persistent_metadata.node_metadata.insert(NodeId(0), DocumentNodeMetadata::default());
		definition_metadata.persistent_metadata.export_names = vec![String::new()];

		let mut network_metadata = NodeNetworkMetadata::default();
		for id in instances {
			network_metadata.persistent_metadata.node_metadata.insert(id, DocumentNodeMetadata::default());
		}
		network_metadata.persistent_metadata.definitions.insert(definition, definition_metadata);

		let interface = NodeNetworkInterface::from_trees(network.clone(), network_metadata.clone());

		let paths = instances.map(|id| [id]);
		let views = paths.each_ref().map(|path| interface.view(path).unwrap());
		assert!(std::ptr::eq(views[0].network, views[1].network));
		assert!(std::ptr::eq(views[0].metadata, views[1].metadata));
		assert!(views[0].node_metadata(&NodeId(0)).is_ok());

		let document_view = interface.view(&[]).unwrap();
		assert_eq!(document_view.reference(&NodeId(10)), Ok(Some(DefinitionIdentifier::Network("Artboard".into()))));
		assert_eq!(document_view.number_of_outputs(&NodeId(10)), Ok(1));
		assert_eq!(interface.validate_invariants(), Vec::<String>::new());

		let unused = NetworkId(2);
		let mut network_with_unused = network.clone();
		let mut unused_network = NodeNetwork::value_network(instance(DocumentNodeImplementation::default()));
		unused_network.map_ids(|_| NodeId(1));
		network_with_unused.definitions.insert(unused, unused_network);
		let mut metadata_with_unused = network_metadata.clone();
		metadata_with_unused.persistent_metadata.definitions.insert(unused, NodeNetworkMetadata::default());
		let with_unused = NodeNetworkInterface::from_trees(network_with_unused, metadata_with_unused);
		assert_eq!(with_unused.validate_invariants(), vec!["Node 1 in network [] has no metadata entry".to_string()]);

		let mut mismatched_network = network;
		mismatched_network.nodes.get_mut(&NodeId(11)).unwrap().inputs.push(NodeInput::value(TaggedValue::None, false));
		let mismatched = NodeNetworkInterface::from_trees(mismatched_network, network_metadata);
		assert!(mismatched.validate_invariants().iter().any(|violation| violation.contains("another instance of definition")));
	}

	#[test]
	fn reused_node_ids_get_new_ones_derived_from_their_definition() {
		use super::*;

		let instance = |implementation| DocumentNode { implementation, ..Default::default() };
		let (first, second) = (NetworkId(1), NetworkId(2));
		let network = NodeNetwork {
			nodes: [
				(NodeId(10), instance(DocumentNodeImplementation::Definition(first))),
				(NodeId(11), instance(DocumentNodeImplementation::Definition(second))),
			]
			.into_iter()
			.collect(),
			definitions: [first, second]
				.into_iter()
				.map(|id| (id, NodeNetwork::value_network(instance(DocumentNodeImplementation::default()))))
				.collect(),
			..Default::default()
		};
		let mut network_metadata = NodeNetworkMetadata::default();
		for id in [NodeId(10), NodeId(11)] {
			network_metadata.persistent_metadata.node_metadata.insert(id, DocumentNodeMetadata::default());
		}
		for id in [first, second] {
			let mut definition_metadata = NodeNetworkMetadata::default();
			definition_metadata.persistent_metadata.node_metadata.insert(NodeId(0), DocumentNodeMetadata::default());
			definition_metadata.persistent_metadata.export_names = vec![String::new()];
			network_metadata.persistent_metadata.definitions.insert(id, definition_metadata);
		}

		let mut interface = NodeNetworkInterface::from_trees(network, network_metadata);
		assert!(interface.validate_invariants().iter().any(|violation| violation.contains("Node ID 0 is used in both")));

		interface.give_reused_node_ids_new_ids();
		let definitions = &interface.document_network().definitions;
		assert!(definitions[&first].nodes.contains_key(&NodeId(0)), "the first network keeps its IDs");
		assert!(definitions[&second].nodes.contains_key(&derived_ids::derived_node_id(second, NodeId(0))));
		assert_eq!(interface.validate_invariants(), Vec::<String>::new());
	}

	#[test]
	fn metadata_walks_reach_every_instance_of_a_definition() {
		use super::*;

		let definition = NetworkId(1);
		let instance = |implementation| DocumentNode { implementation, ..Default::default() };
		let instances = [NodeId(10), NodeId(11)];

		let network = NodeNetwork {
			nodes: instances.iter().map(|&id| (id, instance(DocumentNodeImplementation::Definition(definition)))).collect(),
			definitions: [(definition, NodeNetwork::value_network(instance(DocumentNodeImplementation::default())))].into_iter().collect(),
			..Default::default()
		};

		let mut layer_metadata = DocumentNodeMetadata::default();
		layer_metadata.persistent_metadata.node_type_metadata = NodeTypePersistentMetadata::layer(IVec2::ZERO);
		let mut definition_metadata = NodeNetworkMetadata::default();
		definition_metadata.persistent_metadata.node_metadata.insert(NodeId(0), layer_metadata);

		let mut network_metadata = NodeNetworkMetadata::default();
		for id in instances {
			network_metadata.persistent_metadata.node_metadata.insert(id, DocumentNodeMetadata::default());
		}
		network_metadata.persistent_metadata.definitions.insert(definition, definition_metadata);

		let mut interface = NodeNetworkInterface::from_trees(network, network_metadata);

		let mut layer_paths = interface.layer_paths();
		layer_paths.sort();
		assert_eq!(layer_paths, vec![vec![NodeId(10), NodeId(0)], vec![NodeId(11), NodeId(0)]]);

		interface.set_reference(&NodeId(10), &[], Some("Artboard".into()));
		assert!(interface.is_artboard(&NodeId(11), &[]));
	}

	#[test]
	fn interface_names_live_on_the_implementing_network() {
		use super::*;

		let definition = NetworkId(1);
		let instance = |implementation| DocumentNode {
			implementation,
			inputs: vec![NodeInput::value(TaggedValue::None, false)],
			..Default::default()
		};
		let instances = [NodeId(10), NodeId(11)];

		let network = NodeNetwork {
			nodes: instances.iter().map(|&id| (id, instance(DocumentNodeImplementation::Definition(definition)))).collect(),
			definitions: [(definition, NodeNetwork::value_network(DocumentNode::default()))].into_iter().collect(),
			..Default::default()
		};

		let mut definition_metadata = NodeNetworkMetadata::default();
		definition_metadata.persistent_metadata.node_metadata.insert(NodeId(0), DocumentNodeMetadata::default());

		definition_metadata.persistent_metadata.import_metadata = vec![InputMetadata::default()];
		definition_metadata.persistent_metadata.export_names = vec![String::new()];
		let mut network_metadata = NodeNetworkMetadata::default();
		for id in instances {
			network_metadata.persistent_metadata.node_metadata.insert(id, DocumentNodeMetadata::default());
		}
		network_metadata.persistent_metadata.definitions.insert(definition, definition_metadata);

		let mut interface = NodeNetworkInterface::from_trees(network, network_metadata);
		assert_eq!(interface.validate_invariants(), Vec::<String>::new());

		interface.set_import_export_name("Shared".into(), NetworkConnectorKey::Import(0), &[NodeId(10)]);
		interface.set_import_export_name("Result".into(), NetworkConnectorKey::Export(0), &[NodeId(10)]);

		let view = interface.view(&[]).unwrap();
		assert_eq!(view.persistent_input_metadata(&NodeId(11), 0).unwrap().input_name, "Shared");
		assert_eq!(view.output_names(&NodeId(11)).unwrap(), ["Result".to_string()]);
	}

	#[test]
	fn a_proto_node_shows_its_definition_signature_over_a_stored_copy() {
		use super::*;

		let definition = resolve_proto_node_type(graphene_std::vector_nodes::fill::IDENTIFIER).expect("Fill should have a definition");
		let mut template = definition.default_node_template();
		for input_metadata in &mut template.input_metadata {
			input_metadata.persistent_metadata.input_name = "Stale name".into();
			input_metadata.persistent_metadata.input_description = "Stale description".into();
		}

		let mut interface = NodeNetworkInterface::default();
		interface.insert_node(NodeId(1), template, &[]);

		for (index, expected) in definition.node_template.input_metadata.iter().enumerate() {
			let expected = &expected.persistent_metadata;
			let (name, description) = interface.displayed_input_name_and_description(&NodeId(1), index, &[]);

			assert_eq!(description, expected.input_description, "input {index}");
			if !expected.input_name.is_empty() {
				assert_eq!(name, expected.input_name, "input {index}");
			}
		}
	}

	#[test]
	fn interface_edits_through_one_instance_reach_every_instance() {
		use super::*;

		let definition = NetworkId(1);
		let instances = [NodeId(10), NodeId(11)];
		let network = NodeNetwork {
			nodes: instances
				.iter()
				.map(|&id| {
					let node = DocumentNode {
						implementation: DocumentNodeImplementation::Definition(definition),
						..Default::default()
					};
					(id, node)
				})
				.collect(),
			definitions: [(definition, NodeNetwork::value_network(DocumentNode::default()))].into_iter().collect(),
			..Default::default()
		};

		let mut definition_metadata = NodeNetworkMetadata::default();
		definition_metadata.persistent_metadata.node_metadata.insert(NodeId(0), DocumentNodeMetadata::default());
		definition_metadata.persistent_metadata.export_names = vec![String::new()];
		let mut network_metadata = NodeNetworkMetadata::default();
		for id in instances {
			network_metadata.persistent_metadata.node_metadata.insert(id, DocumentNodeMetadata::default());
		}
		network_metadata.persistent_metadata.definitions.insert(definition, definition_metadata);

		let mut interface = NodeNetworkInterface::from_trees(network, network_metadata);
		let through_first = [NodeId(10)];

		interface.add_import(TaggedValue::Integer(1), true, -1, "Amount", "", &through_first);
		interface.add_import(TaggedValue::Integer(2), true, -1, "Scale", "", &through_first);
		assert_eq!(instances.map(|id| interface.number_of_inputs(&id, &[])), [2, 2]);
		assert_eq!(interface.validate_invariants(), Vec::<String>::new());

		interface.reorder_import(1, 0, &through_first);
		let view = interface.view(&[]).unwrap();
		assert_eq!(view.persistent_input_metadata(&NodeId(11), 0).unwrap().input_name, "Scale");
		assert_eq!(view.input(&InputConnector::node_at_index(NodeId(11), 0)).unwrap().as_value(), Some(&TaggedValue::Integer(2)));

		interface.remove_import(0, &through_first);
		interface.add_export(TaggedValue::None, -1, "Extra", &through_first);
		assert_eq!(instances.map(|id| interface.number_of_inputs(&id, &[])), [1, 1]);
		assert_eq!(instances.map(|id| interface.number_of_outputs(&id, &[])), [2, 2]);
		assert_eq!(interface.validate_invariants(), Vec::<String>::new());
	}
}
