use std::collections::HashMap;

use core_types::Context;
use core_types::registry::NODE_METADATA;
use core_types::uuid::{NodeId as RuntimeNodeId, VariableId as RuntimeVariableId};
use graph_craft::concrete;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NetworkId as RuntimeNetworkId, NetworkLocation, NodeInput as GraphCraftNodeInput, NodeNetwork};
use serde::Serialize;
use variable_types::{PaletteEntry as RuntimeVariablePalette, PaletteId as RuntimePaletteId, VariableEntry as RuntimeVariableEntry, VariableValues as RuntimeVariableValues};

use crate::attr::*;
use crate::blob::BlobBytes;
use crate::metadata_source::{NoMetadata, NodeMetadataSource};
use crate::{
	ExportSlot, Implementation, InputSlot, Network, NetworkId, Node, NodeId, NodeInput, PaletteId, PeerId, ProtoNode, ROOT_NETWORK, Registry, ResourceHash, ResourceId, TimeStamp, Value, ValueError,
	VariableEntry, VariableId, VariablePaletteEntry, from_value, to_value,
};

fn map_serialization_error(key: &str) -> impl FnOnce(ValueError) -> ConversionError + '_ {
	move |e| ConversionError::SerializationError(format!("{key}: {e:?}"))
}

fn storage_network_id(id: RuntimeNetworkId) -> NetworkId {
	NetworkId(id.0)
}

/// The storage `NetworkId` of the network at `location` (`ROOT_NETWORK` for the document network).
pub fn storage_location_id(location: NetworkLocation) -> NetworkId {
	location.map_or(ROOT_NETWORK, storage_network_id)
}

/// The storage `NodeId` of a runtime node, which carries the same number since runtime node IDs are unique across the document.
pub fn storage_node_id(id: RuntimeNodeId) -> NodeId {
	NodeId(id.0)
}

pub fn storage_variable_id(id: RuntimeVariableId) -> VariableId {
	VariableId(id.0)
}

pub fn storage_variable_palette_id(id: RuntimePaletteId) -> PaletteId {
	PaletteId(id.0)
}

#[derive(Debug, thiserror::Error)]
pub enum ConversionError {
	#[error("Failed to serialize value: {0}")]
	SerializationError(String),
	#[error("Invalid network structure: {0}")]
	InvalidNetwork(String),
	#[error("Index {0} exceeds the storage format's u32 range")]
	IndexOverflow(usize),
	#[error("Node ID {0} is used by more than one node in the document")]
	DuplicateNodeId(u64),
	#[error("The transient node {0} cannot be saved")]
	TransientNode(String),
}

/// Graph-only conversion (no editor metadata). Use [`Registry::from_runtime_with_metadata`] for
/// editor round-trips.
impl TryFrom<&NodeNetwork> for Registry {
	type Error = ConversionError;

	/// Test/utility entry point: scopes IDs under `PeerId(0)`. Real editor conversions go through
	/// `from_runtime_with_metadata` and pass the document's actual peer.
	fn try_from(node_network: &NodeNetwork) -> Result<Self, Self::Error> {
		let resources = graphene_resource::ResourceRegistry::new();
		let variables = variable_types::VariableValues::default();
		Registry::from_runtime_with_metadata(node_network, &NoMetadata, &resources, &variables, PeerId(0))
	}
}

/// Proto-node declaration bytes extracted during conversion, keyed by content hash, for the caller
/// to persist into its byte store.
pub type DeclarationBytes = HashMap<ResourceHash, Vec<u8>>;

/// A `from_runtime` conversion result: the reference-only [`Registry`] plus the proto-node
/// declarations it extracted, as bytes keyed by content hash (for the caller's byte store) and as
/// decoded [`ProtoNode`]s keyed by id (for the caller's declaration cache).
pub struct RuntimeConversion {
	pub registry: Registry,
	pub declaration_bytes: DeclarationBytes,
	pub declarations: crate::Declarations,
	/// The bytes of the blobs that the registry names. The caller stores them.
	pub blob_bytes: BlobBytes,
	/// The storage `NetworkId` of each runtime network location, to key per-network view state in `session.json`.
	pub network_ids: HashMap<NetworkLocation, NetworkId>,
}

/// Encode a [`ProtoNode`] declaration to its content-addressed bytes: through the self-describing
/// [`Value`] (so serde aliases keep working and the on-disk shape stays migratable), then postcard.
/// Paired with [`decode_declaration`].
pub fn encode_declaration(proto: &ProtoNode) -> Result<Vec<u8>, String> {
	let value = to_value(proto).map_err(|error| error.to_string())?;
	postcard::to_stdvec(&value).map_err(|error| error.to_string())
}

/// A declaration with no attributes, as runtime conversion stores `identifier@version` and node migrations switch nodes to it.
pub struct EncodedDeclaration {
	pub id: ResourceId,
	pub hash: ResourceHash,
	pub bytes: Vec<u8>,
	pub proto: ProtoNode,
}

impl EncodedDeclaration {
	pub fn new(identifier: String, version: u32) -> Result<Self, String> {
		let proto = ProtoNode {
			identifier,
			version,
			attributes: Default::default(),
		};
		let bytes = encode_declaration(&proto)?;
		let hash = ResourceHash::from(bytes.as_slice());
		Ok(Self {
			id: ResourceId::from_hash(&hash),
			hash,
			bytes,
			proto,
		})
	}
}

/// Decode a [`ProtoNode`] declaration from the bytes [`encode_declaration`] produced.
pub fn decode_declaration(bytes: &[u8]) -> Result<ProtoNode, String> {
	let value: Value = postcard::from_bytes(bytes).map_err(|error| error.to_string())?;
	from_value(&value).map_err(|error| error.to_string())
}

impl Registry {
	/// Convenience wrapper returning only the registry (declaration bytes discarded). For callers
	/// that don't persist a byte store — e.g. the graph-only `TryFrom` and value-comparison tests.
	/// Large values stay inline, so the registry converts back without blob bytes.
	pub fn from_runtime_with_metadata<M: NodeMetadataSource>(
		node_network: &NodeNetwork,
		metadata: &M,
		resources: &graphene_resource::ResourceRegistry,
		variables: &RuntimeVariableValues,
		peer: PeerId,
	) -> Result<Self, ConversionError> {
		Ok(Self::convert_from_runtime_inline(node_network, metadata, resources, variables, peer)?.registry)
	}

	/// Full conversion: returns the registry and the extracted declaration bytes for the caller to
	/// persist. See [`RuntimeConversion`].
	pub fn convert_from_runtime<M: NodeMetadataSource>(
		node_network: &NodeNetwork,
		metadata: &M,
		resources: &graphene_resource::ResourceRegistry,
		variables: &RuntimeVariableValues,
		peer: PeerId,
	) -> Result<RuntimeConversion, ConversionError> {
		let mut conversion = Self::convert_from_runtime_inline(node_network, metadata, resources, variables, peer)?;
		conversion.registry.move_values_into_blobs(&mut conversion.blob_bytes);
		Ok(conversion)
	}

	/// [`convert_from_runtime`](Self::convert_from_runtime) without moving large values into blobs.
	pub(crate) fn convert_from_runtime_inline<M: NodeMetadataSource>(
		node_network: &NodeNetwork,
		metadata: &M,
		resources: &graphene_resource::ResourceRegistry,
		variables: &RuntimeVariableValues,
		peer: PeerId,
	) -> Result<RuntimeConversion, ConversionError> {
		let mut registry = Registry::default();
		let mut ctx = ConversionContext {
			declaration_ids: HashMap::new(),
			declaration_bytes: HashMap::new(),
			declarations: HashMap::new(),
			network_ids: HashMap::new(),
			metadata,
			peer,
		};

		convert_network(node_network, None, &mut registry, &mut ctx)?;

		let reachable = node_network.reachable_definitions();
		if let Some(missing) = reachable.iter().find(|id| !node_network.definitions.contains_key(id)) {
			return Err(ConversionError::InvalidNetwork(format!("Definition {missing:?} is referenced but not defined")));
		}
		for (&id, definition) in node_network.definitions.iter().filter(|(id, _)| reachable.contains(id)) {
			if storage_network_id(id) == ROOT_NETWORK {
				return Err(ConversionError::InvalidNetwork(format!("Definition {id:?} collides with the root network ID")));
			}

			convert_network(definition, Some(id), &mut registry, &mut ctx)?;
		}

		// A cycle would be stored but could never be opened again
		crate::to_runtime::reject_network_cycles(&registry, &ctx.declarations).map_err(|error| ConversionError::InvalidNetwork(error.to_string()))?;

		// Only snapshot resources the network actually references. The runtime resource cache also keeps
		// resources alive across undo (so legacy redo can restore them), so it can contain orphans whose
		// node was removed by an undo. Snapshotting those would re-introduce an `AddResource` on the next
		// diff and let an undone resource resurface as a phantom edit. Declaration resources are added
		// separately by `convert_network` and are always referenced, so they're unaffected by this filter.
		let referenced = collect_referenced_resources(node_network, &reachable);
		convert_resources(resources, &referenced, peer, &mut registry)?;

		convert_variables(variables, &mut registry)?;

		Ok(RuntimeConversion {
			registry,
			declaration_bytes: ctx.declaration_bytes,
			declarations: ctx.declarations,
			blob_bytes: BlobBytes::new(),
			network_ids: ctx.network_ids,
		})
	}
}

/// Snapshot the runtime [`ResourceRegistry`](graphene_resource::ResourceRegistry) into the storage
/// [`ResourceStore`](crate::ResourceStore). Each source's chain position becomes a fractional
/// [`Priority`](crate::Priority) (index-as-priority preserves order); the `DataSource` body is
/// stored type-erased as [`Value`] so its on-disk shape can migrate freely. All
/// timestamps are `ORIGIN`, since this is a bootstrap snapshot, not an edit.
fn convert_resources(resources: &graphene_resource::ResourceRegistry, referenced: &std::collections::HashSet<ResourceId>, peer: PeerId, registry: &mut Registry) -> Result<(), ConversionError> {
	for id in resources.ids() {
		if !referenced.contains(&id) {
			continue;
		}
		if let Some(entry) = convert_resource_entry(resources, id, peer)? {
			registry.resources.insert(id, entry);
		}
	}
	Ok(())
}

/// Snapshot one runtime resource into a storage entry, or `None` if the runtime has no such resource.
pub fn convert_resource_entry(resources: &graphene_resource::ResourceRegistry, id: ResourceId, peer: PeerId) -> Result<Option<crate::ResourceEntry>, ConversionError> {
	let Some(info) = resources.info(&id) else { return Ok(None) };

	let mut entry = crate::ResourceEntry {
		hash: info.hash.copied(),
		hash_timestamp: TimeStamp::ORIGIN,
		..Default::default()
	};
	for (position, source) in info.sources.iter().enumerate() {
		let key = crate::SourceKey {
			priority: crate::Priority::new(position as f64).expect("enumerate index is finite"),
			peer,
		};
		let body = to_value(source).map_err(|error| ConversionError::SerializationError(error.to_string()))?;
		// Built rather than written: the chain is put in place as converted, floor and all at the origin.
		entry.force_set_source(
			key,
			crate::SourceValue {
				source: body,
				timestamp: TimeStamp::ORIGIN,
				deleted: false,
			},
		);
	}

	Ok(Some(entry))
}

/// Collect the `ResourceId`s referenced by `TaggedValue::Resource` inputs anywhere in the network
/// (recursively through nested networks). These are the resources the document actually uses; the
/// runtime cache may hold more (history-retained orphans) that shouldn't be snapshotted into storage.
fn collect_referenced_resources(network: &NodeNetwork, reachable: &rustc_hash::FxHashSet<RuntimeNetworkId>) -> std::collections::HashSet<ResourceId> {
	let mut referenced = std::collections::HashSet::new();
	collect_referenced_resources_inner(network, &mut referenced);
	for definition in reachable.iter().filter_map(|id| network.definitions.get(id)) {
		collect_referenced_resources_inner(definition, &mut referenced);
	}
	referenced
}

fn collect_referenced_resources_inner(network: &NodeNetwork, referenced: &mut std::collections::HashSet<ResourceId>) {
	for export in &network.exports {
		collect_input_resource(export, referenced);
	}

	for node in network.nodes.values() {
		for input in &node.inputs {
			collect_input_resource(input, referenced);
		}
		if let DocumentNodeImplementation::Network(nested) = &node.implementation {
			collect_referenced_resources_inner(nested, referenced);
		}
	}
}

fn collect_input_resource(input: &GraphCraftNodeInput, referenced: &mut std::collections::HashSet<ResourceId>) {
	if let GraphCraftNodeInput::Value { tagged_value, .. } = input
		&& let TaggedValue::Resource(id) = &**tagged_value
	{
		referenced.insert(*id);
	}
}

/// Register a proto-node declaration as a content-addressed resource: a single `DataSource::Embedded`
/// source resolved to `hash`. The bytes themselves are persisted by the caller's byte store.
fn register_declaration_resource(registry: &mut Registry, id: ResourceId, hash: ResourceHash, peer: PeerId) {
	registry.resources.insert(id, crate::ResourceEntry::embedded(hash, peer, TimeStamp::ORIGIN));
}

struct ConversionContext<'m, M: NodeMetadataSource + ?Sized> {
	/// Cache from proto-node identifier to its derived `ResourceId`, so repeated proto-nodes reuse
	/// one id without re-serializing. (Identical content hashes to the same id anyway; this just
	/// skips the work.)
	declaration_ids: HashMap<String, ResourceId>,
	/// Extracted declaration content keyed by hash, handed back for the caller's byte store.
	declaration_bytes: DeclarationBytes,
	/// The same declarations decoded, keyed by id, handed back for the caller's declaration cache.
	declarations: crate::Declarations,
	/// The storage `NetworkId` of each runtime network location, to key per-network view state in `session.json`.
	network_ids: HashMap<NetworkLocation, NetworkId>,
	metadata: &'m M,
	peer: PeerId,
}

fn convert_network<M: NodeMetadataSource + ?Sized>(node_network: &NodeNetwork, location: NetworkLocation, registry: &mut Registry, ctx: &mut ConversionContext<'_, M>) -> Result<(), ConversionError> {
	for (runtime_node_id, doc_node) in &node_network.nodes {
		let node = convert_node(doc_node, location, *runtime_node_id, registry, ctx)?;
		if registry.node_instances.insert(storage_node_id(*runtime_node_id), node).is_some() {
			return Err(ConversionError::DuplicateNodeId(runtime_node_id.0));
		}
	}

	let network_id = storage_location_id(location);
	let network = convert_network_entry(node_network, location, ctx)?;
	registry.networks.insert(network_id, network);
	ctx.network_ids.insert(location, network_id);

	Ok(())
}

/// A network's export slots and network-level attributes, without its nodes.
fn convert_network_entry<M: NodeMetadataSource + ?Sized>(node_network: &NodeNetwork, location: NetworkLocation, ctx: &ConversionContext<'_, M>) -> Result<Network, ConversionError> {
	let exports = node_network
		.exports
		.iter()
		.map(|export| {
			Ok(ExportSlot {
				target: Some(convert_input(export)?),
				timestamp: TimeStamp::ORIGIN,
			})
		})
		.collect::<Result<Vec<_>, ConversionError>>()?;

	let mut attributes = crate::Attributes::new();
	write_ui_network_attributes(&mut attributes, node_network, ctx.metadata, location, TimeStamp::ORIGIN)?;
	write_scope_injections(&mut attributes, node_network, TimeStamp::ORIGIN)?;

	Ok(Network {
		presence: TimeStamp::ORIGIN,
		exports,
		exports_timestamp: TimeStamp::ORIGIN,
		attributes,
	})
}

/// Serialize a network's `scope_injections` onto its attributes as one whole-map LWW blob.
fn write_scope_injections(attributes: &mut crate::Attributes, node_network: &NodeNetwork, timestamp: TimeStamp) -> Result<(), ConversionError> {
	if node_network.scope_injections.is_empty() {
		return Ok(());
	}

	let stored: HashMap<String, (NodeId, core_types::Type)> = node_network
		.scope_injections
		.iter()
		.map(|(key, (runtime_id, ty))| (key.clone(), (storage_node_id(*runtime_id), ty.clone())))
		.collect();

	attributes
		.set_serialized(network::SCOPE_INJECTIONS, &stored, timestamp)
		.map_err(map_serialization_error(network::SCOPE_INJECTIONS))
}

fn convert_node<M: NodeMetadataSource + ?Sized>(
	doc_node: &DocumentNode,
	network: NetworkLocation,
	runtime_node_id: RuntimeNodeId,
	registry: &mut Registry,
	ctx: &mut ConversionContext<'_, M>,
) -> Result<Node, ConversionError> {
	let timestamp = TimeStamp::ORIGIN;

	let mut inputs = Vec::with_capacity(doc_node.inputs.len());
	for input in &doc_node.inputs {
		let mut input_attrs = convert_input_attributes(input)?;
		input_attrs.set_floor(timestamp);

		inputs.push(InputSlot {
			input: convert_input(input)?,
			timestamp,
			attributes: input_attrs,
		});
	}

	let implementation = convert_implementation(&doc_node.implementation, registry, ctx)?;

	// Defaults match `DocumentNode::default()`; `to_runtime` rehydrates absent keys from the same defaults.
	let mut attributes = crate::Attributes::empty_at(timestamp);
	attributes
		.set_if_not_default(node::CALL_ARGUMENT, &doc_node.call_argument, &concrete!(Context), timestamp)
		.map_err(map_serialization_error(node::CALL_ARGUMENT))?;
	attributes
		.set_if_not_default(node::VISIBLE, &doc_node.visible, &true, timestamp)
		.map_err(map_serialization_error(node::VISIBLE))?;

	write_ui_attributes(&mut attributes, ctx.metadata, network, runtime_node_id, timestamp)?;

	Ok(Node {
		presence: timestamp,
		network_timestamp: timestamp,
		inputs_timestamp: timestamp,
		implementation,
		implementation_timestamp: timestamp,
		inputs,
		attributes,
		network: storage_location_id(network),
	})
}

/// The `call_argument` attribute write for a node, cleared when the value is the default that
/// `to_runtime` rehydrates an absent key from. For staging paths that encode this field alone.
pub fn encode_call_argument(call_argument: &core_types::Type) -> Result<crate::AttributeDelta, ConversionError> {
	encode_if_not_default(node::CALL_ARGUMENT, call_argument, &concrete!(Context))
}

fn encode_if_not_default<T: Serialize + PartialEq>(key: &str, value: &T, default: &T) -> Result<crate::AttributeDelta, ConversionError> {
	let value = if value == default { None } else { Some(to_value(value).map_err(map_serialization_error(key))?) };

	Ok(crate::AttributeDelta { key: key.to_string(), value })
}

/// Public form of the node ui-attribute encoding, for staging paths that encode single nodes.
pub fn encode_node_ui_attributes<M: NodeMetadataSource + ?Sized>(
	attributes: &mut crate::Attributes,
	metadata: &M,
	network: NetworkLocation,
	runtime_node_id: RuntimeNodeId,
	timestamp: TimeStamp,
) -> Result<(), ConversionError> {
	write_ui_attributes(attributes, metadata, network, runtime_node_id, timestamp)
}

fn write_ui_attributes<M: NodeMetadataSource + ?Sized>(
	attributes: &mut crate::Attributes,
	metadata: &M,
	network: NetworkLocation,
	runtime_node_id: RuntimeNodeId,
	timestamp: TimeStamp,
) -> Result<(), ConversionError> {
	if let Some(position) = metadata.position(network, runtime_node_id) {
		attributes
			.set_serialized(node::ui::POSITION, &position, timestamp)
			.map_err(map_serialization_error(node::ui::POSITION))?;
	}

	// Bool flags are only emitted when true; absence reads as false.
	for (key, value) in [
		(node::ui::IS_LAYER, metadata.is_layer(network, runtime_node_id)),
		(node::ui::LOCKED, metadata.locked(network, runtime_node_id)),
		(node::ui::PINNED, metadata.pinned(network, runtime_node_id)),
	] {
		if value {
			attributes.set(key, Value::Bool(true), timestamp);
		}
	}

	if let Some(name) = metadata.display_name(network, runtime_node_id)
		&& !name.is_empty()
	{
		attributes.set(node::ui::DISPLAY_NAME, Value::Str(name.to_string()), timestamp);
	}

	Ok(())
}

fn write_ui_network_attributes<M: NodeMetadataSource + ?Sized>(
	attributes: &mut crate::Attributes,
	node_network: &NodeNetwork,
	metadata: &M,
	location: NetworkLocation,
	timestamp: TimeStamp,
) -> Result<(), ConversionError> {
	if let Some(reference) = metadata.reference(location) {
		attributes.set(node::ui::REFERENCE, reference.to_value(), timestamp);
	}
	write_network_interface_attributes(attributes, metadata, location, timestamp)?;

	// Only nodes the converted network still holds: the read side drops a stored ID it cannot find, so
	// persisting one for a node deleted or reparented elsewhere would leave stored state disagreeing with
	// what a peer converting the same input produces.
	let pinned_order: Vec<_> = metadata.pinned_order(location).into_iter().filter(|pinned| node_network.nodes.contains_key(pinned)).collect();
	if !pinned_order.is_empty() {
		let stored: Vec<NodeId> = pinned_order.into_iter().map(storage_node_id).collect();
		attributes
			.set_serialized(network::PINNED_ORDER, &stored, timestamp)
			.map_err(map_serialization_error(network::PINNED_ORDER))?;
	}

	Ok(())
}

fn write_network_interface_attributes<M: NodeMetadataSource + ?Sized>(attributes: &mut crate::Attributes, metadata: &M, network: NetworkLocation, timestamp: TimeStamp) -> Result<(), ConversionError> {
	let import_metadata = metadata.import_metadata(network);
	if !import_metadata.is_empty() {
		attributes
			.set_serialized(network::IMPORT_METADATA, &import_metadata, timestamp)
			.map_err(map_serialization_error(network::IMPORT_METADATA))?;
	}

	let export_names = metadata.export_names(network);
	if !export_names.is_empty() {
		attributes
			.set_serialized(network::EXPORT_NAMES, &export_names, timestamp)
			.map_err(map_serialization_error(network::EXPORT_NAMES))?;
	}

	let export_descriptions = metadata.export_descriptions(network);
	if export_descriptions.iter().any(|description| !description.is_empty()) {
		attributes
			.set_serialized(network::EXPORT_DESCRIPTIONS, &export_descriptions, timestamp)
			.map_err(map_serialization_error(network::EXPORT_DESCRIPTIONS))?;
	}

	Ok(())
}

/// Converts one runtime input to storage form.
pub fn convert_input(input: &GraphCraftNodeInput) -> Result<NodeInput, ConversionError> {
	Ok(match input {
		GraphCraftNodeInput::Node { node_id, output_index } => NodeInput::Node {
			id: storage_node_id(*node_id),
			index: (*output_index).try_into().map_err(|_| ConversionError::IndexOverflow(*output_index))?,
		},
		GraphCraftNodeInput::Value { tagged_value, exposed } => {
			let value = to_value(&**tagged_value).map_err(|e| ConversionError::SerializationError(format!("{e:?}")))?;
			NodeInput::Value { value, exposed: *exposed }
		}
		GraphCraftNodeInput::Scope(s) => NodeInput::Scope(s.clone()),
		GraphCraftNodeInput::Import { import_index, .. } => NodeInput::Import {
			index: (*import_index).try_into().map_err(|_| ConversionError::IndexOverflow(*import_index))?,
		},
		GraphCraftNodeInput::Reflection(_) => NodeInput::Reflection,
	})
}

/// The non-ui attributes a slot carries, derived from the input itself: the declared type of an
/// import, and a reflection node's metadata.
pub fn convert_input_attributes(input: &GraphCraftNodeInput) -> Result<crate::Attributes, ConversionError> {
	let mut attributes = crate::Attributes::new();
	let timestamp = TimeStamp::ORIGIN;

	match input {
		GraphCraftNodeInput::Import { import_type, .. } => {
			attributes
				.set_serialized(node::input::IMPORT_TYPE, import_type, timestamp)
				.map_err(map_serialization_error(node::input::IMPORT_TYPE))?;
		}
		GraphCraftNodeInput::Reflection(metadata) => {
			attributes
				.set_serialized(node::REFLECTION_METADATA, metadata, timestamp)
				.map_err(map_serialization_error(node::REFLECTION_METADATA))?;
		}
		_ => {}
	}

	Ok(attributes)
}

fn convert_implementation<M: NodeMetadataSource + ?Sized>(
	implementation: &DocumentNodeImplementation,
	registry: &mut Registry,
	ctx: &mut ConversionContext<'_, M>,
) -> Result<Implementation, ConversionError> {
	Ok(match implementation {
		DocumentNodeImplementation::ProtoNode(identifier) => {
			let identifier_str = identifier.as_str().to_string();

			// Reuse a previously-converted proto-node's id; identical content hashes to the same id
			// anyway, so this only skips re-serializing.
			if let Some(id) = ctx.declaration_ids.get(&identifier_str) {
				return Ok(Implementation::ProtoNode(*id));
			}

			// Nodes the binary doesn't register, such as in tests, are at their first version
			let registered = NODE_METADATA.lock().ok().and_then(|metadata| metadata.get(identifier).map(|node| (node.version, node.flags)));
			let (version, flags) = registered.unwrap_or((1, Default::default()));
			if flags.transient {
				return Err(ConversionError::TransientNode(identifier_str));
			}
			let EncodedDeclaration { id, hash, bytes, proto } =
				EncodedDeclaration::new(identifier_str.clone(), version).map_err(|error| ConversionError::SerializationError(format!("proto-node {identifier_str}: {error}")))?;

			register_declaration_resource(registry, id, hash, ctx.peer);
			ctx.declaration_bytes.insert(hash, bytes);
			ctx.declarations.insert(id, proto);
			ctx.declaration_ids.insert(identifier_str, id);

			Implementation::ProtoNode(id)
		}
		DocumentNodeImplementation::Network(_) => return Err(ConversionError::InvalidNetwork("Inline networks must be lifted into the definitions table".into())),
		DocumentNodeImplementation::Definition(id) => Implementation::Network(storage_network_id(*id)),
	})
}

/// Converts a chosen subset of runtime entities into a scratch [`Registry`] through the same
/// encoders as a whole-document conversion, so staging can derive deltas for just those entities.
pub struct ScopedConversion<'m> {
	ctx: ConversionContext<'m, dyn NodeMetadataSource + 'm>,
}

impl<'m> ScopedConversion<'m> {
	pub fn new(metadata: &'m dyn NodeMetadataSource, peer: PeerId) -> Self {
		Self {
			ctx: ConversionContext {
				declaration_ids: HashMap::new(),
				declaration_bytes: HashMap::new(),
				declarations: HashMap::new(),
				network_ids: HashMap::new(),
				metadata,
				peer,
			},
		}
	}

	/// Converts the node `local_id` in the network at `location` into `registry`.
	pub fn convert_node_at(&mut self, registry: &mut Registry, location: NetworkLocation, local_id: RuntimeNodeId, doc_node: &DocumentNode) -> Result<(), ConversionError> {
		let node = convert_node(doc_node, location, local_id, registry, &mut self.ctx)?;
		if registry.node_instances.insert(storage_node_id(local_id), node).is_some() {
			return Err(ConversionError::DuplicateNodeId(local_id.0));
		}
		Ok(())
	}

	/// Converts the export slots and attributes of the network at `location` into `registry`, without its nodes.
	pub fn convert_network_entry_at(&mut self, registry: &mut Registry, location: NetworkLocation, node_network: &NodeNetwork) -> Result<(), ConversionError> {
		let network = convert_network_entry(node_network, location, &self.ctx)?;
		registry.networks.insert(storage_location_id(location), network);
		Ok(())
	}

	/// The extracted proto-node declarations: the bytes for the caller's byte store, and the same
	/// declarations decoded for its declaration cache.
	pub fn finish(self) -> (DeclarationBytes, crate::Declarations) {
		(self.ctx.declaration_bytes, self.ctx.declarations)
	}
}

/// The `TaggedValue::Resource` IDs referenced by a stored node's value inputs.
///
/// Peeks at the externally-tagged serde shape (`{"Resource": <id>}`) rather than deserializing the
/// whole `TaggedValue`, which can be arbitrarily large. `resource_ref_shape_matches_serde` asserts
/// this stays in lockstep with the real serialization.
pub fn node_value_resource_refs(node: &Node) -> impl Iterator<Item = ResourceId> + '_ {
	node.inputs.iter().filter_map(|slot| value_resource_ref(&slot.input))
}

/// The `TaggedValue::Resource` ID referenced by a stored value input, if any.
pub fn value_resource_ref(input: &NodeInput) -> Option<ResourceId> {
	match input {
		NodeInput::Value { value: Value::Object(fields), .. } => match fields.as_slice() {
			[(key, id)] if key == "Resource" => from_value(id).ok(),
			_ => None,
		},
		_ => None,
	}
}

fn set_optional_attribute(attributes: &mut crate::Attributes, key: &str, value: Option<&impl serde::Serialize>) -> Result<(), ConversionError> {
	let Some(value) = value else { return Ok(()) };
	let timestamp = TimeStamp::ORIGIN;
	attributes.set_serialized(key, value, timestamp).map_err(map_serialization_error(key))
}

fn convert_variables(variables: &RuntimeVariableValues, registry: &mut Registry) -> Result<(), ConversionError> {
	for (&runtime_variable_id, variable) in &variables.variables {
		registry.variables.insert(storage_variable_id(runtime_variable_id), convert_variable(variable)?);
	}

	for (&runtime_variable_id, palette) in &variables.palettes {
		registry.variable_palettes.insert(storage_variable_palette_id(runtime_variable_id), convert_variable_palette(palette)?);
	}

	Ok(())
}

pub fn convert_variable(variable: &RuntimeVariableEntry) -> Result<VariableEntry, ConversionError> {
	let RuntimeVariableEntry { value, name, position, palette } = variable;
	let mut attributes = crate::Attributes::new();
	set_optional_attribute(&mut attributes, variable::NAME, name.as_ref())?;
	set_optional_attribute(&mut attributes, variable::POSITION, position.as_ref())?;
	set_optional_attribute(&mut attributes, variable::PALETTE, palette.as_ref())?;
	Ok(VariableEntry {
		presence: TimeStamp::ORIGIN,
		value_timestamp: TimeStamp::ORIGIN,
		value: to_value(&*value).map_err(|e| ConversionError::SerializationError(format!("{e:?}")))?,
		attributes,
	})
}

pub fn convert_variable_palette(palette: &RuntimeVariablePalette) -> Result<VariablePaletteEntry, ConversionError> {
	let RuntimeVariablePalette { name, description, columns, position } = palette;
	let mut attributes = crate::Attributes::new();
	set_optional_attribute(&mut attributes, variable_palette::NAME, name.as_ref())?;
	set_optional_attribute(&mut attributes, variable_palette::DESCRIPTION, description.as_ref())?;
	set_optional_attribute(&mut attributes, variable_palette::COLUMNS, columns.as_ref())?;
	set_optional_attribute(&mut attributes, variable_palette::POSITION, position.as_ref())?;
	Ok(VariablePaletteEntry { attributes })
}

#[cfg(test)]
mod resource_ref_shape {
	use super::*;

	#[test]
	fn resource_ref_shape_matches_serde() {
		let id = ResourceId::from_hash(&ResourceHash::from(b"shape test".as_slice()));
		let value = to_value(&TaggedValue::Resource(id)).expect("TaggedValue::Resource serializes");
		let parsed = value_resource_ref(&NodeInput::Value { value, exposed: false });
		assert_eq!(parsed, Some(id), "The shape peek in node_value_resource_refs must match TaggedValue's serde form");
	}
}
