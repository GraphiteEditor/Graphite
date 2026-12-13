use super::InputMetadata;
use super::storage_metadata::{input_metadata_entry_from_runtime, position_from_runtime, versioned_reference};
use super::{DocumentNodePersistentMetadata, LayerPosition, NodePosition, NodeTypePersistentMetadata};
use document_graph_storage::attr::network as network_attr;
use document_graph_storage::attr::node as node_attr;
use document_graph_storage::attr::variable as variable_attr;
use document_graph_storage::attr::variable_palette as variable_palette_attr;
use document_graph_storage::from_runtime::{ConversionError, DeclarationBytes};
use document_graph_storage::{
	AttributeDelta, AttributeValue, Attributes, Implementation, NoMetadata, Position, Registry, RegistryDelta, ScopedConversion, TimeStamp, Value, storage_variable_palette_id,
};
use document_graph_storage::{
	convert_input, convert_input_attributes, convert_resource_entry, convert_variable, convert_variable_palette, encode_node_ui_attributes, node_value_resource_refs, storage_location_id,
	storage_node_id, storage_variable_id, value_resource_ref,
};
use graph_craft::application_io::resource::{ResourceId, ResourceRegistry};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NetworkLocation, NodeId, NodeNetwork};
use graph_craft::runtime_delta::RuntimeDelta;
use std::collections::{HashMap, HashSet};
use variable_types::{PaletteEntry as RuntimePaletteEntry, PaletteId, VariableEntry as RuntimeVariableEntry, VariableId};

/// Why a batch could not be staged from its recorded deltas.
#[derive(Debug, thiserror::Error)]
pub enum StagingError {
	/// The batch made a change its deltas cannot describe yet, so only a whole-document stage can carry it.
	#[error("The batch needs a whole-document stage: {0}")]
	NeedsWholeDocument(String),
	#[error(transparent)]
	Conversion(#[from] ConversionError),
	#[error("{0}")]
	Storage(String),
}

/// A [`RuntimeDelta`] extended with the editor-only change kinds, which carry the `ui::*` metadata
/// the compiler has no use for. The compiler consumes only the `Graph` variant.
#[derive(Debug, Clone, PartialEq)]
pub enum EditorDelta {
	Graph(RuntimeDelta),
	/// Every `ui::*` attribute of a node that has just been added, including everything nested under
	/// it, so one delta covers a group and its contents.
	///
	/// Asserting the whole set is sound here precisely because the node is new: every field was just
	/// written, so there is no concurrent peer holding state for it to clobber. An edit to an existing
	/// node must use [`EditorDelta::NodeMetadata`] instead.
	NodeMetadataSnapshot {
		network: NetworkLocation,
		node_id: NodeId,
		metadata: Box<DocumentNodePersistentMetadata>,
	},
	/// One field of an existing node's metadata.
	NodeMetadata {
		network: NetworkLocation,
		node_id: NodeId,
		change: NodeMetadataChange,
	},
	/// One field of an existing network's metadata.
	NetworkMetadata {
		network: NetworkLocation,
		change: NetworkMetadataChange,
	},
	AddVariable {
		id: VariableId,
		entry: RuntimeVariableEntry,
	},
	Variable {
		id: VariableId,
		change: VariableChange,
	},
	RemoveVariable {
		id: VariableId,
	},
	AddPalette {
		id: PaletteId,
		entry: RuntimePaletteEntry,
	},
	VariablePalette {
		id: PaletteId,
		change: VariablePaletteChange,
	},
	RemovePalette {
		id: PaletteId,
	},
}

/// One field of a node's persistent metadata, named the way the store writes it so each write has
/// exactly one delta. Every variant carries the post-change value, never a difference.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeMetadataChange {
	/// Whether the node is displayed as a layer and where it sits, which are one choice: a layer and a
	/// node do not have the same kinds of position. Encodes to `ui::position` and `ui::is_layer`, which
	/// merge independently, so a concurrent move and a concurrent layer toggle both survive.
	NodeType(NodeTypePersistentMetadata),
	/// Where a node that stays a layer or stays a node sits. Encodes to `ui::position` alone.
	Position(NodeTypePersistentMetadata),
	DisplayName(String),
	Locked(bool),
	Pinned(bool),
}

impl NodeMetadataChange {
	/// The change from `before` to `after`, writing whether the node is a layer only when that changes.
	pub fn placement(before: &NodeTypePersistentMetadata, after: NodeTypePersistentMetadata) -> Self {
		let is_layer = |node_type: &NodeTypePersistentMetadata| matches!(node_type, NodeTypePersistentMetadata::Layer(_));
		if is_layer(before) == is_layer(&after) { Self::Position(after) } else { Self::NodeType(after) }
	}
}

/// One field of a network's persistent metadata. The navigation transform and width are absent
/// deliberately: they are per-peer view state, persisted to `session.json` rather than the registry.
#[derive(Debug, Clone, PartialEq)]
pub enum NetworkMetadataChange {
	/// The definition the network was instantiated from, dropped once it is edited away from it.
	Reference(Option<String>),
	/// The whole order, since the encoding is one array-valued attribute rather than a slot each.
	PinnedOrder(Vec<NodeId>),
	ImportMetadata(Vec<InputMetadata>),
	ExportNames(Vec<String>),
	ExportDescriptions(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariableChange {
	Value(Box<TaggedValue>),
	Name(Option<String>),
	Position(Option<u64>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariablePaletteChange {
	Name(Option<String>),
	Description(Option<String>),
	Columns(Option<u64>),
	Position(Option<u64>),
}

pub struct ConstructedOps {
	pub ops: Vec<RegistryDelta>,
	pub declarations: BatchDeclarations,
}

/// The proto-node declarations a batch extracted: the bytes for the caller's byte store, and the same
/// declarations decoded for its declaration cache, which a cursor rebuild reads instead of the bytes.
#[derive(Default)]
pub struct BatchDeclarations {
	pub bytes: DeclarationBytes,
	pub decoded: document_graph_storage::Declarations,
}

/// Constructs the storage ops for one gesture's deltas, in delta order. Removal closures and
/// resource liveness are computed against the whole batch, since several removals in one gesture
/// can jointly orphan a resource that each alone would not. Op timestamps are placeholders,
/// re-stamped by the staging clock.
pub fn construct_batch(deltas: &[EditorDelta], working: &Registry, resources: &ResourceRegistry, peer: document_graph_storage::PeerId) -> Result<ConstructedOps, StagingError> {
	let context = ConversionContext { resources, peer };
	let mut batch = BatchRegistry::new(working);
	let mut ops = Vec::new();
	let mut declarations = BatchDeclarations::default();
	let mut batch_removed_nodes = Vec::new();

	// In delta order, so each delta reads what the ones before it did
	for delta in deltas {
		delta.construct(&context, &mut batch, &mut batch_removed_nodes, &mut ops, &mut declarations)?;
	}

	batch_removed_nodes.sort_by_key(|(id, _)| *id);
	batch_removed_nodes.dedup_by_key(|(id, _)| *id);
	construct_resource_removals(&batch_removed_nodes, &batch, &mut ops);
	Ok(ConstructedOps { ops, declarations })
}

/// What every delta in a batch converts against, fixed for the whole batch.
struct ConversionContext<'a> {
	resources: &'a ResourceRegistry,
	peer: document_graph_storage::PeerId,
}

impl EditorDelta {
	fn construct(
		&self,
		context: &ConversionContext,
		batch: &mut BatchRegistry,
		batch_removed_nodes: &mut Vec<(document_graph_storage::NodeId, document_graph_storage::Node)>,
		ops: &mut Vec<RegistryDelta>,
		declarations: &mut BatchDeclarations,
	) -> Result<(), StagingError> {
		match self {
			EditorDelta::Graph(RuntimeDelta::AddNode { network, node_id, node }) => {
				construct_structural_additions(*network, *node_id, node, batch, context, ops, declarations)?;
			}

			// The node stays so the addition updates it in place and its `ui::*` attributes survive the swap
			EditorDelta::Graph(RuntimeDelta::ReplaceNode { network, node_id, node }) => {
				construct_structural_additions(*network, *node_id, node, batch, context, ops, declarations)?;
			}

			EditorDelta::Graph(RuntimeDelta::RemoveNode { network: _, node_id }) => {
				construct_node_removal(storage_node_id(*node_id), batch, batch_removed_nodes, ops);
			}

			EditorDelta::Graph(RuntimeDelta::AddNetwork { id, network }) => {
				construct_network_addition(*id, network, batch, context, ops, declarations)?;
			}

			EditorDelta::Graph(RuntimeDelta::RemoveNetwork { id }) => {
				let network_id = storage_location_id(Some(*id));
				construct_network_removal(network_id, batch, batch_removed_nodes, ops);
			}

			EditorDelta::Graph(RuntimeDelta::SetVisibility { network: _, node_id, visible }) => {
				ops.push(RegistryDelta::ChangeNodeAttribute {
					id: storage_node_id(*node_id),
					delta: AttributeDelta {
						key: node_attr::VISIBLE.to_string(),
						value: (!visible).then_some(Value::Bool(false)),
					},
				});
			}

			EditorDelta::Graph(RuntimeDelta::SetInput {
				network: _,
				node_id,
				input_index,
				input,
			}) => {
				let id = storage_node_id(*node_id);
				let index = (*input_index).try_into().map_err(|_| ConversionError::IndexOverflow(*input_index))?;
				let new_input = convert_input(input)?;
				construct_referenced_resource(Some(id), &new_input, context, batch, ops)?;

				ops.push(RegistryDelta::ChangeNodeInput { id, index, new_input });

				// Replacing the input leaves the slot's attributes alone, so the ones describing the input itself follow it here
				let encoded = convert_input_attributes(input)?;
				for delta in input_derived_attribute_writes(&batch.input_attribute_keys(id, *input_index), &encoded) {
					ops.push(RegistryDelta::ChangeNodeInputAttribute { id, index, delta });
				}
				batch.record_input_attributes(id, *input_index, &encoded);
			}

			EditorDelta::Graph(RuntimeDelta::SetExport { network, export_index, input }) => {
				let location = network;
				let export = input.as_ref().map(convert_input).transpose()?;
				let network_id = storage_location_id(*location);
				if let Some(export) = export.as_ref() {
					construct_referenced_resource(None, export, context, batch, ops)?;
					if let Some(resource) = value_resource_ref(export) {
						batch.record_export_resource(network_id, resource);
					}
				}

				ops.push(RegistryDelta::SetNetworkExport {
					id: network_id,
					index: (*export_index).try_into().map_err(|_| ConversionError::IndexOverflow(*export_index))?,
					export,
				});
			}

			EditorDelta::Graph(RuntimeDelta::SetCallArgument { network: _, node_id, call_argument }) => {
				ops.push(RegistryDelta::ChangeNodeAttribute {
					id: storage_node_id(*node_id),
					delta: document_graph_storage::from_runtime::encode_call_argument(call_argument)?,
				});
			}

			EditorDelta::NodeMetadataSnapshot { network, node_id, metadata } => {
				construct_metadata_snapshot(*network, *node_id, metadata, batch, ops)?;
			}

			EditorDelta::Graph(RuntimeDelta::SetInputs { network: _, node_id, inputs }) => {
				let inputs = inputs
					.iter()
					.map(|input| {
						Ok(document_graph_storage::InputSlot {
							input: convert_input(input)?,
							timestamp: TimeStamp::ORIGIN,
							attributes: convert_input_attributes(input)?,
						})
					})
					.collect::<Result<Vec<_>, ConversionError>>()?;

				for (input_index, slot) in inputs.iter().enumerate() {
					construct_referenced_resource(Some(storage_node_id(*node_id)), &slot.input, context, batch, ops)?;
					batch.record_input_attributes(storage_node_id(*node_id), input_index, &slot.attributes);
				}

				ops.push(RegistryDelta::SetNodeInputs {
					id: storage_node_id(*node_id),
					inputs,
				});
			}

			EditorDelta::NodeMetadata { network: _, node_id, change } => {
				ops.extend(node_metadata_ops(storage_node_id(*node_id), change)?);
			}

			EditorDelta::NetworkMetadata { network, change } => {
				// A catalog entry's interface is the catalog's, so storage keeps none of it
				let interface_change = matches!(
					change,
					NetworkMetadataChange::ImportMetadata(_) | NetworkMetadataChange::ExportNames(_) | NetworkMetadataChange::ExportDescriptions(_)
				);
				if interface_change && network.is_some_and(super::catalog::is_protected) {
					return Ok(());
				}

				let delta = match change {
					NetworkMetadataChange::Reference(reference) => AttributeDelta {
						key: node_attr::ui::REFERENCE.to_string(),
						value: reference.clone().map(|identifier| versioned_reference(identifier).to_value()),
					},
					NetworkMetadataChange::PinnedOrder(order) => {
						let stored: Vec<_> = order.iter().map(|node_id| storage_node_id(*node_id)).collect();
						AttributeDelta {
							key: network_attr::PINNED_ORDER.to_string(),
							value: (!stored.is_empty()).then(|| serialize_attribute(network_attr::PINNED_ORDER, &stored)).transpose()?,
						}
					}
					NetworkMetadataChange::ImportMetadata(import_metadata) => import_metadata_delta(import_metadata)?,
					NetworkMetadataChange::ExportNames(export_names) => export_names_delta(export_names)?,
					NetworkMetadataChange::ExportDescriptions(export_descriptions) => export_descriptions_delta(export_descriptions)?,
				};

				ops.push(RegistryDelta::ChangeNetworkAttribute {
					id: storage_location_id(*network),
					delta,
				});
			}

			EditorDelta::AddVariable { id, entry } => {
				let id = storage_variable_id(*id);
				let entry = convert_variable(entry)?;
				batch.record_variable(id, entry.clone());
				ops.push(RegistryDelta::AddVariable { id, entry });
			}
			EditorDelta::Variable { id, change } => {
				let id = storage_variable_id(*id);
				let mut snapshot = batch.variable(id).cloned().ok_or_else(|| StagingError::NeedsWholeDocument("missing variable".to_string()))?;
				let mut push_attribute_delta = |delta: AttributeDelta| {
					if let Some(value) = delta.value.clone() {
						snapshot.attributes.set(&delta.key, value, TimeStamp::ORIGIN);
					} else {
						snapshot.attributes.remove(&delta.key);
					}
					ops.push(RegistryDelta::ChangeVariableAttribute { id, delta });
				};

				match change {
					VariableChange::Value(value) => {
						let value = serialize_attribute("variable value", &*value)?;
						snapshot.value = value.clone();
						ops.push(RegistryDelta::SetVariableValue { id, value });
					}
					VariableChange::Name(value) => push_attribute_delta(attribute_delta(variable_attr::NAME, value)?),
					VariableChange::Position(value) => push_attribute_delta(attribute_delta(variable_attr::POSITION, value)?),
				}
				batch.record_variable(id, snapshot);
			}
			EditorDelta::RemoveVariable { id } => {
				let id = storage_variable_id(*id);
				if let Some(snapshot) = batch.variable(id).cloned() {
					batch.record_variable_removal(id, snapshot.clone());
					ops.push(RegistryDelta::RemoveVariable { id, snapshot });
				}
			}
			EditorDelta::AddPalette { id, entry } => {
				let id = storage_variable_palette_id(*id);
				let entry = convert_variable_palette(entry)?;
				batch.record_variable_palette(id, entry.clone());
				ops.push(RegistryDelta::AddVariablePalette { id, entry });
			}
			EditorDelta::VariablePalette { id, change } => {
				let id = storage_variable_palette_id(*id);
				let mut snapshot = batch.variable_palette(id).cloned().ok_or_else(|| StagingError::NeedsWholeDocument("missing palette".to_string()))?;
				let mut push_attribute_delta = |delta: AttributeDelta| {
					if let Some(value) = delta.value.clone() {
						snapshot.attributes.set(&delta.key, value, TimeStamp::ORIGIN);
					} else {
						snapshot.attributes.remove(&delta.key);
					}
					ops.push(RegistryDelta::ChangeVariablePaletteAttribute { id, delta });
				};

				match change {
					VariablePaletteChange::Name(value) => push_attribute_delta(attribute_delta(variable_palette_attr::NAME, value)?),
					VariablePaletteChange::Description(value) => push_attribute_delta(attribute_delta(variable_palette_attr::DESCRIPTION, value)?),
					VariablePaletteChange::Columns(value) => push_attribute_delta(attribute_delta(variable_palette_attr::COLUMNS, value)?),
					VariablePaletteChange::Position(value) => push_attribute_delta(attribute_delta(variable_palette_attr::POSITION, value)?),
				}
				batch.record_variable_palette(id, snapshot);
			}
			EditorDelta::RemovePalette { id } => {
				let id = storage_variable_palette_id(*id);
				if let Some(snapshot) = batch.variable_palette(id).cloned() {
					batch.record_variable_palette_removal(id, snapshot.clone());
					ops.push(RegistryDelta::RemoveVariablePalette { id, snapshot });
				}
			}
		}

		Ok(())
	}
}

fn serialize_attribute<T: serde::Serialize>(key: &str, value: &T) -> Result<Value, ConversionError> {
	document_graph_storage::to_value(value).map_err(|error| ConversionError::SerializationError(format!("{key}: {error:?}")))
}

fn import_metadata_delta(import_metadata: &[InputMetadata]) -> Result<AttributeDelta, ConversionError> {
	let entries: Vec<_> = import_metadata.iter().map(input_metadata_entry_from_runtime).collect();
	Ok(AttributeDelta {
		key: network_attr::IMPORT_METADATA.to_string(),
		value: (!entries.is_empty()).then(|| serialize_attribute(network_attr::IMPORT_METADATA, &entries)).transpose()?,
	})
}

fn export_names_delta(export_names: &[String]) -> Result<AttributeDelta, ConversionError> {
	Ok(AttributeDelta {
		key: network_attr::EXPORT_NAMES.to_string(),
		value: (!export_names.is_empty()).then(|| serialize_attribute(network_attr::EXPORT_NAMES, &export_names)).transpose()?,
	})
}

fn export_descriptions_delta(export_descriptions: &[String]) -> Result<AttributeDelta, ConversionError> {
	let any_description = export_descriptions.iter().any(|description| !description.is_empty());
	Ok(AttributeDelta {
		key: network_attr::EXPORT_DESCRIPTIONS.to_string(),
		value: any_description.then(|| serialize_attribute(network_attr::EXPORT_DESCRIPTIONS, &export_descriptions)).transpose()?,
	})
}

/// The attribute writes one metadata field makes, as the whole-document encoder would write them.
///
/// A field set back to its unset value clears the attribute, since absence is how that encoder spells
/// unset. Clearing rather than writing a sentinel keeps the two paths producing the same registry.
fn node_metadata_ops(global_id: document_graph_storage::NodeId, change: &NodeMetadataChange) -> Result<Vec<RegistryDelta>, ConversionError> {
	let node_attribute = |key: &str, value: Option<Value>| RegistryDelta::ChangeNodeAttribute {
		id: global_id,
		delta: AttributeDelta { key: key.to_string(), value },
	};
	// The empty string is the runtime's own sentinel for an unset name
	let flag = |value: bool| value.then_some(Value::Bool(true));
	let non_empty = |value: &str| (!value.is_empty()).then(|| Value::Str(value.to_string()));
	Ok(match change {
		NodeMetadataChange::NodeType(node_type) => {
			let position = position_from_runtime(node_type);
			vec![
				node_attribute(node_attr::ui::POSITION, Some(serialize_attribute(node_attr::ui::POSITION, &position)?)),
				node_attribute(node_attr::ui::IS_LAYER, flag(matches!(node_type, NodeTypePersistentMetadata::Layer(_)))),
			]
		}
		NodeMetadataChange::Position(node_type) => vec![node_attribute(
			node_attr::ui::POSITION,
			Some(serialize_attribute(node_attr::ui::POSITION, &position_from_runtime(node_type))?),
		)],
		NodeMetadataChange::DisplayName(display_name) => vec![node_attribute(node_attr::ui::DISPLAY_NAME, non_empty(display_name))],
		NodeMetadataChange::Locked(locked) => vec![node_attribute(node_attr::ui::LOCKED, flag(*locked))],
		NodeMetadataChange::Pinned(pinned) => vec![node_attribute(node_attr::ui::PINNED, flag(*pinned))],
	})
}

/// Converts through the same encoders as a whole-document conversion, without metadata: ui attributes arrive via the gesture's paired `NodeMetadata` delta.
fn construct_structural_additions(
	location: NetworkLocation,
	node_id: NodeId,
	node: &graph_craft::document::DocumentNode,
	batch: &mut BatchRegistry,
	context: &ConversionContext,
	ops: &mut Vec<RegistryDelta>,
	declarations: &mut BatchDeclarations,
) -> Result<(), StagingError> {
	let mut scoped = ScopedConversion::new(&NoMetadata, context.peer);
	let mut scratch = Registry::default();
	scoped.convert_node_at(&mut scratch, location, node_id, node)?;
	stage_conversion(scoped, scratch, batch, context, ops, declarations)
}

/// Emits the addition of the definitions table entry `id` and its nodes.
fn construct_network_addition(
	id: graph_craft::document::NetworkId,
	network: &NodeNetwork,
	batch: &mut BatchRegistry,
	context: &ConversionContext,
	ops: &mut Vec<RegistryDelta>,
	declarations: &mut BatchDeclarations,
) -> Result<(), StagingError> {
	let location = Some(id);
	let mut scoped = ScopedConversion::new(&NoMetadata, context.peer);
	let mut scratch = Registry::default();
	scoped.convert_network_entry_at(&mut scratch, location, network)?;

	let mut node_ids: Vec<NodeId> = network.nodes.keys().copied().collect();
	node_ids.sort();
	for node_id in node_ids {
		scoped.convert_node_at(&mut scratch, location, node_id, &network.nodes[&node_id])?;
	}
	stage_conversion(scoped, scratch, batch, context, ops, declarations)
}

/// Emits what a scoped conversion produced, updating the nodes the batch already holds in place.
fn stage_conversion(
	scoped: ScopedConversion,
	scratch: Registry,
	batch: &mut BatchRegistry,
	context: &ConversionContext,
	ops: &mut Vec<RegistryDelta>,
	declarations: &mut BatchDeclarations,
) -> Result<(), StagingError> {
	let (bytes, decoded) = scoped.finish();

	// A node that implements a network the batch has not staged needs a whole-document stage
	let implemented_networks = scratch.node_instances.values().filter_map(|node| match node.implementation() {
		Implementation::Network(id) => Some(*id),
		Implementation::ProtoNode(_) => None,
	});
	for implemented in implemented_networks {
		if !scratch.networks.contains_key(&implemented) && batch.network(implemented).is_none() {
			return Err(StagingError::NeedsWholeDocument(format!("network {implemented} is not staged")));
		}
	}
	declarations.bytes.extend(bytes);
	declarations.decoded.extend(decoded);

	let mut networks: Vec<_> = scratch.networks.iter().map(|(id, network)| (*id, network.clone())).collect();
	networks.sort_by_key(|(id, _)| *id);
	for (id, network) in networks {
		ops.push(RegistryDelta::AddNetwork { id, network: network.clone() });
		batch.record_network(id, network);
	}

	// Recorded as well as emitted, so a later delta in this batch can read these nodes back
	let mut nodes: Vec<_> = scratch.node_instances.iter().collect();
	nodes.sort_by_key(|(id, _)| **id);
	let added: Vec<_> = nodes.into_iter().map(|(id, node)| (*id, node.clone())).collect();
	for (id, node) in added {
		// A node the registry already holds is updated rather than rebuilt: rebuilding would clear the
		// `ui::*` attributes it carries, and restating those would clobber whatever a concurrent peer
		// wrote to its name, lock or pin.
		match batch.node(id) {
			Some(held) => {
				// The attributes the new implementation's slots lack go by tombstone, and the surviving slots keep the held floor
				let inputs = node
					.inputs()
					.iter()
					.enumerate()
					.map(|(index, slot)| {
						let mut slot = slot.clone();
						if let Some(previous) = held.inputs().get(index) {
							for (key, value) in previous.attributes.iter() {
								if !value.deleted && !slot.attributes.contains_key(key) {
									slot.attributes.insert(key.clone(), AttributeValue::deleted(TimeStamp::ORIGIN));
								}
							}
							slot.attributes.set_floor(previous.attributes.floor());
						}
						slot
					})
					.collect();
				ops.push(RegistryDelta::SetNodeImplementation {
					id,
					implementation: node.implementation().clone(),
				});
				ops.push(RegistryDelta::SetNodeInputs { id, inputs });
			}
			None => ops.push(RegistryDelta::AddNode { id, node: node.clone() }),
		}
		batch.record_addition(id, node);
	}

	let mut new_resources: Vec<_> = scratch
		.resources
		.iter()
		.filter(|(id, _)| !batch.working.resources.contains_key(id))
		.map(|(id, entry)| (*id, entry.clone()))
		.collect();
	new_resources.sort_by_key(|(id, _)| *id);
	for (id, entry) in new_resources {
		if batch.record_resource(id, entry.clone()) {
			ops.push(RegistryDelta::AddResource { id, entry });
		}
	}
	let mut tagged: Vec<ResourceId> = scratch
		.node_instances
		.values()
		.flat_map(node_value_resource_refs)
		.chain(scratch.networks.values().flat_map(network_resource_refs))
		.collect();
	tagged.sort();
	tagged.dedup();
	for id in tagged {
		if batch.resource(id).is_none()
			&& !scratch.resources.contains_key(&id)
			&& let Some(entry) = convert_resource_entry(context.resources, id, context.peer)?
		{
			batch.record_resource(id, entry.clone());
			ops.push(RegistryDelta::AddResource { id, entry });
		}
	}

	Ok(())
}

/// Stages the resource a value input references, so setting an input to an asset persists the entry
/// alongside the reference rather than leaving the registry pointing at something it does not hold.
fn construct_referenced_resource(
	owner: Option<document_graph_storage::NodeId>,
	input: &document_graph_storage::NodeInput,
	context: &ConversionContext,
	batch: &mut BatchRegistry,
	ops: &mut Vec<RegistryDelta>,
) -> Result<(), ConversionError> {
	let Some(id) = value_resource_ref(input) else { return Ok(()) };
	if let Some(owner) = owner {
		batch.record_input_resource(owner, id);
	}
	if batch.resource(id).is_some() {
		return Ok(());
	}
	let Some(entry) = convert_resource_entry(context.resources, id, context.peer)? else {
		return Ok(());
	};

	batch.record_resource(id, entry.clone());
	ops.push(RegistryDelta::AddResource { id, entry });
	Ok(())
}

fn construct_metadata_snapshot(
	location: NetworkLocation,
	node_id: NodeId,
	metadata: &DocumentNodePersistentMetadata,
	batch: &BatchRegistry,
	ops: &mut Vec<RegistryDelta>,
) -> Result<(), ConversionError> {
	let source = MetadataCopySource { location, node_id, metadata };
	let global_id = storage_node_id(node_id);
	let working_node = batch.node(global_id);

	let mut encoded = Attributes::new();
	encode_node_ui_attributes(&mut encoded, &source, location, node_id, TimeStamp::ORIGIN)?;
	for delta in ui_attribute_writes(working_node.map(|node| node.attributes()), &encoded) {
		ops.push(RegistryDelta::ChangeNodeAttribute { id: global_id, delta });
	}

	Ok(())
}

/// Every `ui::` attribute of `encoded`, plus a clear for each live `ui::` key of `current` that `encoded`
/// does not carry. Values are compared only to decide what to clear, never to skip a write.
///
/// Restating a value that already matches looks redundant but is load-bearing: `current` is the
/// registry as it stood before the batch, and these writes follow an op in the same batch that
/// rebuilt what they describe. A value the pre-batch state agrees with may already have been cleared
/// by that op, so skipping it would leave the attribute missing.
pub(super) fn ui_attribute_writes(current: Option<&Attributes>, encoded: &Attributes) -> Vec<AttributeDelta> {
	let owned = |key: &str| key.starts_with("ui::");
	let mut deltas = Vec::new();

	if let Some(current) = current {
		for (key, _) in current.live() {
			if owned(key) && !encoded.contains_key(key) {
				deltas.push(AttributeDelta { key: key.clone(), value: None });
			}
		}
	}
	for (key, value) in encoded {
		deltas.push(AttributeDelta {
			key: key.clone(),
			value: Some(value.value.clone()),
		});
	}

	deltas.sort_by(|a, b| a.key.cmp(&b.key));
	deltas
}

/// The writes that bring a slot's attributes describing its input (an import's declared type, a reflection's
/// metadata) in line with a new input, as the whole-document encoder would write them, leaving `ui::*` alone.
/// Like [`ui_attribute_writes`], it restates even a value the slot already holds, since an earlier write in the batch may have cleared it.
fn input_derived_attribute_writes(held_keys: &HashSet<String>, encoded: &Attributes) -> Vec<AttributeDelta> {
	let derived = |key: &str| key == node_attr::input::IMPORT_TYPE || key == node_attr::REFLECTION_METADATA;

	let clears = held_keys
		.iter()
		.filter(|key| derived(key) && !encoded.contains_key(key.as_str()))
		.map(|key| AttributeDelta { key: key.clone(), value: None });
	let writes = encoded.into_iter().map(|(key, value)| AttributeDelta {
		key: key.clone(),
		value: Some(value.value.clone()),
	});

	let mut deltas: Vec<_> = clears.chain(writes).collect();
	deltas.sort_by(|a, b| a.key.cmp(&b.key));
	deltas
}

/// Emits the removal of a node, recording it so the batch's resource liveness accounts for it at the end.
fn construct_node_removal(
	node_id: document_graph_storage::NodeId,
	batch: &mut BatchRegistry,
	batch_removed_nodes: &mut Vec<(document_graph_storage::NodeId, document_graph_storage::Node)>,
	ops: &mut Vec<RegistryDelta>,
) {
	let Some(snapshot) = batch.node(node_id).cloned() else { return };
	ops.push(RegistryDelta::RemoveNode {
		id: node_id,
		snapshot: snapshot.clone(),
	});
	// Kept by value: a replacement later in this batch re-adds the same ID with different content, so
	// looking the node up again at the end would read what replaced it rather than what was removed.
	batch_removed_nodes.push((node_id, snapshot));
	batch.record_removal(node_id);
}

/// Emits the removal of a definitions table entry and the nodes in it.
fn construct_network_removal(
	network_id: document_graph_storage::NetworkId,
	batch: &mut BatchRegistry,
	batch_removed_nodes: &mut Vec<(document_graph_storage::NodeId, document_graph_storage::Node)>,
	ops: &mut Vec<RegistryDelta>,
) {
	let mut node_ids = batch.children(network_id).to_vec();
	node_ids.sort();
	node_ids.dedup();
	for node_id in node_ids {
		construct_node_removal(node_id, batch, batch_removed_nodes, ops);
	}

	let Some(snapshot) = batch.network(network_id).cloned() else { return };
	ops.push(RegistryDelta::RemoveNetwork {
		id: network_id,
		snapshot: snapshot.clone(),
	});
	batch.record_network_removal(network_id, snapshot);
}

/// Emits removals for resources referenced only by the batch's removed nodes, checked after every
/// removal is known.
fn construct_resource_removals(batch_removed_nodes: &[(document_graph_storage::NodeId, document_graph_storage::Node)], batch: &BatchRegistry, ops: &mut Vec<RegistryDelta>) {
	// A node this batch wrote an input on and then removed orphans whatever that write referenced, which
	// the stored node does not mention.
	let mut candidates: Vec<ResourceId> = batch_removed_nodes
		.iter()
		.flat_map(|(id, _)| batch.input_resources.get(id).into_iter().flatten().copied())
		.chain(batch_removed_nodes.iter().map(|(_, node)| node).flat_map(|node| {
			let declaration = match node.implementation() {
				Implementation::ProtoNode(declaration) => Some(*declaration),
				Implementation::Network(_) => None,
			};
			declaration.into_iter().chain(node_value_resource_refs(node))
		}))
		.chain(batch.removed_networks.values().flat_map(network_resource_refs))
		.chain(batch.removed_networks.keys().flat_map(|id| batch.export_resources.get(id).into_iter().flatten().copied()))
		.collect();
	candidates.sort();
	candidates.dedup();
	if candidates.is_empty() {
		return;
	}

	// Gathered in one pass so each candidate is a lookup rather than another scan of the whole registry
	let mut still_referenced: HashSet<ResourceId> = HashSet::new();
	for (id, node) in batch.live_nodes() {
		if let Implementation::ProtoNode(declaration) = node.implementation() {
			still_referenced.insert(*declaration);
		}
		still_referenced.extend(node_value_resource_refs(node));
		// What this batch wrote onto a node that survives it is a live reference, even though the stored
		// node still carries the input it had before.
		still_referenced.extend(batch.input_resources.get(&id).into_iter().flatten().copied());
	}
	// The batch's own networks count too: one added earlier in it can export a resource the removal would
	// otherwise see as orphaned. One it removed no longer does, and one it re-added counts only as re-added.
	let live_networks = batch
		.working
		.networks
		.iter()
		.filter(|(id, _)| !batch.added_networks.contains_key(id))
		.chain(batch.added_networks.iter())
		.filter(|(id, _)| !batch.removed_networks.contains_key(id));
	for (id, network) in live_networks {
		still_referenced.extend(network_resource_refs(network));
		still_referenced.extend(batch.export_resources.get(id).into_iter().flatten().copied());
	}

	for candidate in candidates {
		if !still_referenced.contains(&candidate)
			&& let Some(entry) = batch.resource(candidate)
		{
			ops.push(RegistryDelta::RemoveResource {
				id: candidate,
				snapshot: entry.clone(),
			});
		}
	}
}

fn attribute_delta(key: &str, value: &Option<impl serde::Serialize>) -> Result<AttributeDelta, ConversionError> {
	Ok(AttributeDelta {
		key: key.to_string(),
		value: value.as_ref().map(|value| serialize_attribute(key, value)).transpose()?,
	})
}

/// The registry a delta is constructed against: what the batch started from, plus the nodes deltas
/// earlier in the same batch have added, since a delta can read back or remove a node an earlier one
/// added.
///
/// Nodes are also indexed by network, so a removal closure walks only the subtree it removes instead
/// of rescanning every node for each nested network it meets.
struct BatchRegistry<'a> {
	working: &'a Registry,
	added: HashMap<document_graph_storage::NodeId, document_graph_storage::Node>,
	added_networks: HashMap<document_graph_storage::NetworkId, document_graph_storage::Network>,
	/// Networks the batch has removed and not since re-added, with what they held when removed.
	removed_networks: HashMap<document_graph_storage::NetworkId, document_graph_storage::Network>,
	added_resources: HashMap<ResourceId, document_graph_storage::ResourceEntry>,
	by_network: HashMap<document_graph_storage::NetworkId, Vec<document_graph_storage::NodeId>>,
	/// Nodes the batch has removed and not since re-added, so a lookup answers with the state the ops so
	/// far have produced rather than the state the batch started from.
	removed: HashSet<document_graph_storage::NodeId>,
	/// Resources the batch's own input writes reference, keyed by the node written to. The stored node
	/// still holds its pre-batch inputs, so liveness would otherwise miss both the reference these writes
	/// create and the orphan they leave when that node is later removed.
	input_resources: HashMap<document_graph_storage::NodeId, HashSet<ResourceId>>,
	/// Resources the batch's own export writes reference, keyed by the network written to, for the same reason as `input_resources`.
	export_resources: HashMap<document_graph_storage::NetworkId, HashSet<ResourceId>>,
	/// Attributes the batch's own input writes gave each slot, for the same reason as `input_resources`.
	input_attributes: HashMap<(document_graph_storage::NodeId, usize), HashSet<String>>,
	added_variables: HashMap<document_graph_storage::VariableId, document_graph_storage::VariableEntry>,
	removed_variables: HashMap<document_graph_storage::VariableId, document_graph_storage::VariableEntry>,
	added_variable_palettes: HashMap<document_graph_storage::PaletteId, document_graph_storage::VariablePaletteEntry>,
	removed_variable_palettes: HashMap<document_graph_storage::PaletteId, document_graph_storage::VariablePaletteEntry>,
}

impl<'a> BatchRegistry<'a> {
	fn new(working: &'a Registry) -> Self {
		let mut by_network: HashMap<_, Vec<_>> = HashMap::new();
		for (id, node) in &working.node_instances {
			by_network.entry(node.network()).or_default().push(*id);
		}
		Self {
			working,
			added: HashMap::new(),
			added_networks: HashMap::new(),
			removed_networks: HashMap::new(),
			added_resources: HashMap::new(),
			by_network,
			removed: HashSet::new(),
			input_resources: HashMap::new(),
			export_resources: HashMap::new(),
			input_attributes: HashMap::new(),
			added_variables: HashMap::new(),
			removed_variables: HashMap::new(),
			added_variable_palettes: HashMap::new(),
			removed_variable_palettes: HashMap::new(),
		}
	}

	/// Records that an input write on `owner` references `resource`.
	fn record_input_resource(&mut self, owner: document_graph_storage::NodeId, resource: ResourceId) {
		self.input_resources.entry(owner).or_default().insert(resource);
	}

	/// Records that an export write on `network` references `resource`.
	fn record_export_resource(&mut self, network: document_graph_storage::NetworkId, resource: ResourceId) {
		self.export_resources.entry(network).or_default().insert(resource);
	}

	/// Records the attributes an input write gave a slot of `owner`.
	fn record_input_attributes(&mut self, owner: document_graph_storage::NodeId, input_index: usize, attributes: &Attributes) {
		if attributes.live().next().is_none() {
			return;
		}
		let keys = attributes.live().map(|(key, _)| key.clone());
		self.input_attributes.entry((owner, input_index)).or_default().extend(keys);
	}

	/// The attributes a slot may hold by now: those from before the batch, and any the batch's own writes gave it.
	fn input_attribute_keys(&self, owner: document_graph_storage::NodeId, input_index: usize) -> HashSet<String> {
		let stored = self.node(owner).and_then(|node| node.inputs().get(input_index)).into_iter().flat_map(|slot| slot.attributes.live());
		let written = self.input_attributes.get(&(owner, input_index)).into_iter().flatten();

		stored.map(|(key, _)| key).chain(written).cloned().collect()
	}

	/// Records a node an earlier delta in this batch added, so a later one can read it back.
	fn record_addition(&mut self, id: document_graph_storage::NodeId, node: document_graph_storage::Node) {
		self.by_network.entry(node.network()).or_default().push(id);
		self.removed.remove(&id);
		self.added.insert(id, node);
	}

	/// Records a node this batch removed, so a later delta reading it back finds it gone.
	fn record_removal(&mut self, id: document_graph_storage::NodeId) {
		self.added.remove(&id);
		self.removed.insert(id);
	}

	/// Records a network an earlier delta in this batch added, so a later one can read it back.
	fn record_network(&mut self, id: document_graph_storage::NetworkId, network: document_graph_storage::Network) {
		self.removed_networks.remove(&id);
		self.added_networks.insert(id, network);
	}

	/// Records a network this batch removed, so a later delta reading it back finds it gone.
	fn record_network_removal(&mut self, id: document_graph_storage::NetworkId, snapshot: document_graph_storage::Network) {
		self.added_networks.remove(&id);
		self.removed_networks.insert(id, snapshot);
	}

	/// Records a resource this batch added. Returns whether it is new to the batch, so the caller emits
	/// one addition for a resource several nodes reference.
	fn record_resource(&mut self, id: ResourceId, entry: document_graph_storage::ResourceEntry) -> bool {
		self.added_resources.insert(id, entry).is_none()
	}

	/// Records a variable an earlier delta in this batch added, so a later one can read it back.
	fn record_variable(&mut self, id: document_graph_storage::VariableId, entry: document_graph_storage::VariableEntry) -> bool {
		self.added_variables.insert(id, entry).is_none()
	}

	/// Records a variable this batch removed, so a later delta reading it back finds it gone.
	fn record_variable_removal(&mut self, id: document_graph_storage::VariableId, snapshot: document_graph_storage::VariableEntry) {
		self.added_variables.remove(&id);
		self.removed_variables.insert(id, snapshot);
	}

	/// Records a variable palette an earlier delta in this batch added, so a later one can read it back.
	fn record_variable_palette(&mut self, id: document_graph_storage::PaletteId, entry: document_graph_storage::VariablePaletteEntry) -> bool {
		self.added_variable_palettes.insert(id, entry).is_none()
	}

	/// Records a variable palette this batch removed, so a later delta reading it back finds it gone.
	fn record_variable_palette_removal(&mut self, id: document_graph_storage::PaletteId, snapshot: document_graph_storage::VariablePaletteEntry) {
		self.added_variable_palettes.remove(&id);
		self.removed_variable_palettes.insert(id, snapshot);
	}

	fn node(&self, id: document_graph_storage::NodeId) -> Option<&document_graph_storage::Node> {
		if self.removed.contains(&id) {
			return None;
		}
		self.added.get(&id).or_else(|| self.working.node_instances.get(&id))
	}

	/// Every node the batch leaves in place, which is what the working registry held plus what the batch
	/// added, less what it removed.
	fn live_nodes(&self) -> impl Iterator<Item = (document_graph_storage::NodeId, &document_graph_storage::Node)> {
		self.working
			.node_instances
			.keys()
			.chain(self.added.keys())
			.copied()
			.collect::<HashSet<_>>()
			.into_iter()
			.filter_map(|id| Some((id, self.node(id)?)))
	}

	fn network(&self, id: document_graph_storage::NetworkId) -> Option<&document_graph_storage::Network> {
		if self.removed_networks.contains_key(&id) {
			return None;
		}
		self.added_networks.get(&id).or_else(|| self.working.networks.get(&id))
	}

	fn resource(&self, id: ResourceId) -> Option<&document_graph_storage::ResourceEntry> {
		self.added_resources.get(&id).or_else(|| self.working.resources.get(&id))
	}

	fn children(&self, network_id: document_graph_storage::NetworkId) -> &[document_graph_storage::NodeId] {
		self.by_network.get(&network_id).map_or(&[], Vec::as_slice)
	}

	fn variable(&self, id: document_graph_storage::VariableId) -> Option<&document_graph_storage::VariableEntry> {
		if self.removed_variables.contains_key(&id) {
			return None;
		}
		self.added_variables.get(&id).or_else(|| self.working.variables.get(&id))
	}

	fn variable_palette(&self, id: document_graph_storage::PaletteId) -> Option<&document_graph_storage::VariablePaletteEntry> {
		if self.removed_variable_palettes.contains_key(&id) {
			return None;
		}
		self.added_variable_palettes.get(&id).or_else(|| self.working.variable_palettes.get(&id))
	}
}

/// The resources a stored network's exports hold as values.
fn network_resource_refs(network: &document_graph_storage::Network) -> impl Iterator<Item = ResourceId> + '_ {
	network.exports.iter().filter_map(|slot| slot.target.as_ref().and_then(value_resource_ref))
}

/// Serves the metadata copy of the node `node_id` at `location` as the [`document_graph_storage::NodeMetadataSource`] for its own encoding.
struct MetadataCopySource<'a> {
	location: NetworkLocation,
	node_id: NodeId,
	metadata: &'a DocumentNodePersistentMetadata,
}

impl MetadataCopySource<'_> {
	fn metadata_for(&self, network: NetworkLocation, node_id: NodeId) -> Option<&DocumentNodePersistentMetadata> {
		(network == self.location && node_id == self.node_id).then_some(self.metadata)
	}
}

impl document_graph_storage::NodeMetadataSource for MetadataCopySource<'_> {
	fn position(&self, network: NetworkLocation, node_id: NodeId) -> Option<Position> {
		match &self.metadata_for(network, node_id)?.node_type_metadata {
			NodeTypePersistentMetadata::Layer(layer) => Some(match layer.position {
				LayerPosition::Absolute(offset) => Position::Absolute([offset.x, offset.y]),
				LayerPosition::Relative(offset) => Position::Relative([offset.x, offset.y]),
			}),
			NodeTypePersistentMetadata::Node(node) => Some(match *node.position() {
				NodePosition::Absolute(offset) => Position::Absolute([offset.x, offset.y]),
				NodePosition::Relative(offset) => Position::Relative([offset.x, offset.y]),
			}),
		}
	}

	fn is_layer(&self, network: NetworkLocation, node_id: NodeId) -> bool {
		self.metadata_for(network, node_id)
			.is_some_and(|metadata| matches!(metadata.node_type_metadata, NodeTypePersistentMetadata::Layer(_)))
	}

	fn display_name(&self, network: NetworkLocation, node_id: NodeId) -> Option<&str> {
		self.metadata_for(network, node_id).map(|metadata| metadata.display_name.as_str())
	}

	fn locked(&self, network: NetworkLocation, node_id: NodeId) -> bool {
		self.metadata_for(network, node_id).is_some_and(|metadata| metadata.locked)
	}

	fn pinned(&self, network: NetworkLocation, node_id: NodeId) -> bool {
		self.metadata_for(network, node_id).is_some_and(|metadata| metadata.pinned)
	}
}
