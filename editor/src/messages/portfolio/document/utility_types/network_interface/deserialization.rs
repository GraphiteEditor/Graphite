// TODO: Eventually remove this document upgrade code
// This file holds the older serialized shapes of the network metadata, read once when a document is
// opened and converted to the current form.

use super::types::fill_empty_interface;
use crate::messages::portfolio::document::utility_types::network_interface::{DocumentNodePersistentMetadata, InputMetadata, InputPersistentMetadata, NodeNetworkMetadata, NodeTypePersistentMetadata};
use serde_json::Value;
use std::collections::HashMap;

/// Persistent metadata for each node in the network, which must be included when creating, serializing, and deserializing saving a node.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocumentNodePersistentMetadataInputNames {
	pub reference: Option<String>,
	#[serde(default)]
	pub display_name: String,
	pub input_names: Vec<String>,
	pub output_names: Vec<String>,
	pub has_primary_output: bool,
	#[serde(default)]
	pub locked: bool,
	#[serde(default)]
	pub pinned: bool,
	pub node_type_metadata: NodeTypePersistentMetadata,
	pub network_metadata: Option<NodeNetworkMetadata>,
}

impl From<DocumentNodePersistentMetadataInputNames> for DocumentNodePersistentMetadataPropertiesRow {
	fn from(old: DocumentNodePersistentMetadataInputNames) -> Self {
		DocumentNodePersistentMetadataPropertiesRow {
			reference: old.reference,
			input_properties: Vec::new(),
			display_name: old.display_name,
			output_names: old.output_names,
			has_primary_output: old.has_primary_output,
			locked: old.locked,
			pinned: old.pinned,
			node_type_metadata: old.node_type_metadata,
			network_metadata: old.network_metadata,
		}
	}
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocumentNodePersistentMetadataPropertiesRow {
	pub reference: Option<String>,
	#[serde(default)]
	pub display_name: String,
	pub input_properties: Vec<PropertiesRow>,
	pub output_names: Vec<String>,
	pub has_primary_output: bool,
	#[serde(default)]
	pub locked: bool,
	#[serde(default)]
	pub pinned: bool,
	pub node_type_metadata: NodeTypePersistentMetadata,
	pub network_metadata: Option<NodeNetworkMetadata>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PropertiesRow {
	pub input_data: HashMap<String, Value>,
	pub widget_override: Option<String>,
	#[serde(skip)]
	pub input_name: String,
	#[serde(skip)]
	pub input_description: String,
}

impl From<DocumentNodePersistentMetadataPropertiesRow> for DocumentNodePersistentMetadataHasPrimaryOutput {
	fn from(old: DocumentNodePersistentMetadataPropertiesRow) -> Self {
		let mut input_metadata = Vec::new();
		for properties_row in old.input_properties {
			input_metadata.push(InputMetadata {
				persistent_metadata: InputPersistentMetadata {
					input_data: properties_row.input_data,
					widget_override: properties_row.widget_override,
					input_name: properties_row.input_name,
					input_description: properties_row.input_description,
				},
			})
		}
		DocumentNodePersistentMetadataHasPrimaryOutput {
			reference: old.reference,
			display_name: old.display_name,
			input_metadata: Vec::new(),
			output_names: old.output_names,
			has_primary_output: old.has_primary_output,
			locked: old.locked,
			pinned: old.pinned,
			node_type_metadata: old.node_type_metadata,
			network_metadata: old.network_metadata,
		}
	}
}

/// Persistent metadata for each node in the network, which must be included when creating, serializing, and deserializing saving a node.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocumentNodePersistentMetadataHasPrimaryOutput {
	pub reference: Option<String>,
	#[serde(default)]
	pub display_name: String,
	pub input_metadata: Vec<InputMetadata>,
	pub output_names: Vec<String>,
	pub has_primary_output: bool,
	#[serde(default)]
	pub locked: bool,
	#[serde(default)]
	pub pinned: bool,
	pub node_type_metadata: NodeTypePersistentMetadata,
	pub network_metadata: Option<NodeNetworkMetadata>,
}

impl From<DocumentNodePersistentMetadataHasPrimaryOutput> for DocumentNodePersistentMetadataStringReference {
	fn from(old: DocumentNodePersistentMetadataHasPrimaryOutput) -> Self {
		DocumentNodePersistentMetadataStringReference {
			reference: old.reference,
			display_name: old.display_name,
			input_metadata: old.input_metadata,
			output_names: old.output_names,
			locked: old.locked,
			pinned: old.pinned,
			node_type_metadata: old.node_type_metadata,
			network_metadata: old.network_metadata,
		}
	}
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct DocumentNodePersistentMetadataStringReference {
	pub reference: Option<String>,
	#[serde(default)]
	pub display_name: String,
	pub input_metadata: Vec<InputMetadata>,
	pub output_names: Vec<String>,
	#[serde(default)]
	pub locked: bool,
	#[serde(default)]
	pub pinned: bool,
	pub node_type_metadata: NodeTypePersistentMetadata,
	pub network_metadata: Option<NodeNetworkMetadata>,
}

impl From<DocumentNodePersistentMetadataStringReference> for DocumentNodePersistentMetadataInstanceInterface {
	fn from(mut old: DocumentNodePersistentMetadataStringReference) -> Self {
		// A node without a reference leaves the one its network holds
		if let Some(metadata) = old.network_metadata.as_mut()
			&& old.reference.is_some()
		{
			metadata.persistent_metadata.reference = old.reference;
		}
		DocumentNodePersistentMetadataInstanceInterface {
			storage_id: None,
			display_name: old.display_name,
			input_metadata: old.input_metadata,
			output_names: old.output_names,
			output_descriptions: Vec::new(),
			locked: old.locked,
			pinned: old.pinned,
			node_type_metadata: old.node_type_metadata,
			network_metadata: old.network_metadata,
		}
	}
}

/// The shape from when each node stored a copy of its interface, which now belongs to its definition or the network implementing it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentNodePersistentMetadataInstanceInterface {
	/// An ID some of these documents stored for the storage format, which nothing reads.
	#[serde(default, skip_serializing)]
	pub storage_id: Option<Value>,
	#[serde(default)]
	pub display_name: String,
	pub input_metadata: Vec<InputMetadata>,
	pub output_names: Vec<String>,
	#[serde(default)]
	pub output_descriptions: Vec<String>,
	#[serde(default)]
	pub locked: bool,
	#[serde(default)]
	pub pinned: bool,
	pub node_type_metadata: NodeTypePersistentMetadata,
	pub network_metadata: Option<NodeNetworkMetadata>,
}

impl From<DocumentNodePersistentMetadataInstanceInterface> for DocumentNodePersistentMetadata {
	fn from(mut old: DocumentNodePersistentMetadataInstanceInterface) -> Self {
		// An inline network takes the interface its node stored, while any other node's copy is dropped
		if let Some(network_metadata) = old.network_metadata.as_mut() {
			fill_empty_interface(&mut network_metadata.persistent_metadata, (old.input_metadata, old.output_names, old.output_descriptions));
		}
		DocumentNodePersistentMetadata {
			display_name: old.display_name,
			locked: old.locked,
			pinned: old.pinned,
			node_type_metadata: old.node_type_metadata,
			network_metadata: old.network_metadata,
		}
	}
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum DocumentNodePersistentMetadataVersioned {
	// Newest first
	Current(DocumentNodePersistentMetadata),
	InstanceInterface(DocumentNodePersistentMetadataInstanceInterface),
	StringReference(DocumentNodePersistentMetadataStringReference),
	HasPrimaryOutput(DocumentNodePersistentMetadataHasPrimaryOutput),
	PropertiesRow(DocumentNodePersistentMetadataPropertiesRow),
	InputNames(DocumentNodePersistentMetadataInputNames),
}

pub fn deserialize_node_persistent_metadata<'de, D>(deserializer: D) -> Result<DocumentNodePersistentMetadata, D::Error>
where
	D: serde::Deserializer<'de>,
{
	use graph_craft::document::value::deserialize_value_replacing_null_floats_with_zero as replacing_null_floats;
	use serde::Deserialize;

	let value = Value::deserialize(deserializer)?;

	let versioned_document = DocumentNodePersistentMetadataVersioned::deserialize(&value).or_else(|error| {
		replacing_null_floats(&value)
			.map(DocumentNodePersistentMetadataVersioned::Current)
			.or_else(|_| replacing_null_floats(&value).map(DocumentNodePersistentMetadataVersioned::InstanceInterface))
			.or_else(|_| replacing_null_floats(&value).map(DocumentNodePersistentMetadataVersioned::StringReference))
			.or_else(|_| replacing_null_floats(&value).map(DocumentNodePersistentMetadataVersioned::HasPrimaryOutput))
			.or_else(|_| replacing_null_floats(&value).map(DocumentNodePersistentMetadataVersioned::PropertiesRow))
			.or_else(|_| replacing_null_floats(&value).map(DocumentNodePersistentMetadataVersioned::InputNames))
			.map_err(|_| error)
	});

	let instance_interface: DocumentNodePersistentMetadataInstanceInterface = match versioned_document.map_err(serde::de::Error::custom)? {
		DocumentNodePersistentMetadataVersioned::Current(v) => return Ok(v),
		DocumentNodePersistentMetadataVersioned::InstanceInterface(v) => v,
		DocumentNodePersistentMetadataVersioned::StringReference(v) => v.into(),
		DocumentNodePersistentMetadataVersioned::HasPrimaryOutput(v) => {
			let v: DocumentNodePersistentMetadataStringReference = v.into();
			v.into()
		}
		DocumentNodePersistentMetadataVersioned::PropertiesRow(v) => {
			let v: DocumentNodePersistentMetadataHasPrimaryOutput = v.into();
			let v: DocumentNodePersistentMetadataStringReference = v.into();
			v.into()
		}
		DocumentNodePersistentMetadataVersioned::InputNames(v) => {
			let v: DocumentNodePersistentMetadataPropertiesRow = v.into();
			let v: DocumentNodePersistentMetadataHasPrimaryOutput = v.into();
			let v: DocumentNodePersistentMetadataStringReference = v.into();
			v.into()
		}
	};
	let current: DocumentNodePersistentMetadata = instance_interface.into();

	Ok(current)
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A node's metadata as a document saved it while each node stored a copy of its interface.
	fn saved_with_interface(network_metadata: Option<NodeNetworkMetadata>) -> Value {
		serde_json::json!({
			"display_name": "",
			"input_metadata": [{ "persistent_metadata": { "input_data": {}, "widget_override": null, "input_name": "Content", "input_description": "What is drawn." } }],
			"output_names": ["Result"],
			"output_descriptions": [],
			"locked": false,
			"pinned": false,
			"node_type_metadata": NodeTypePersistentMetadata::default(),
			"network_metadata": network_metadata,
		})
	}

	#[test]
	fn an_inline_network_takes_the_interface_its_node_stored() {
		let metadata = deserialize_node_persistent_metadata(saved_with_interface(Some(NodeNetworkMetadata::default()))).unwrap();
		let network = metadata.network_metadata.expect("the network should be kept").persistent_metadata;

		assert_eq!(network.import_metadata[0].persistent_metadata.input_name, "Content");
		assert_eq!(network.import_metadata[0].persistent_metadata.input_description, "What is drawn.");
		assert_eq!(network.export_names, ["Result"]);
	}

	#[test]
	fn a_node_without_a_network_opens_without_the_interface_it_stored() {
		let metadata = deserialize_node_persistent_metadata(saved_with_interface(None)).unwrap();
		assert_eq!(metadata, DocumentNodePersistentMetadata::default());
	}

	#[test]
	fn a_node_saved_with_a_storage_id_keeps_its_network_reference() {
		let mut network_metadata = NodeNetworkMetadata::default();
		network_metadata.persistent_metadata.reference = Some("Merge".into());
		let mut saved = saved_with_interface(Some(network_metadata));
		saved["storage_id"] = 5.into();

		let metadata = deserialize_node_persistent_metadata(saved).unwrap();
		let network = metadata.network_metadata.expect("the network should be kept").persistent_metadata;
		assert_eq!(network.reference.as_deref(), Some("Merge"));
		assert_eq!(network.import_metadata[0].persistent_metadata.input_name, "Content");
	}

	#[test]
	fn a_node_copied_while_nodes_stored_their_interface_still_pastes() {
		use super::super::NodeTemplate;

		let template = NodeTemplate {
			display_name: "Copied".into(),
			..Default::default()
		};
		let mut copied = serde_json::to_value(&template).unwrap();
		copied["persistent_node_metadata"] = saved_with_interface(None);
		copied["persistent_node_metadata"]["display_name"] = "Copied".into();

		let pasted: NodeTemplate = serde_json::from_value(copied).expect("the copied node should parse");
		assert_eq!(pasted.display_name, "Copied");
	}
}
