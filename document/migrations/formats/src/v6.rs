//! Format version 6, frozen by `cargo run migration snapshot`. Never edit it: old documents decode through these definitions.

pub use super::v5::{
	AttributeDelta, AttributeValue, Attributes, BlobHash, ExportSlot, HotOpId, HotSequence, Implementation, InputSlot, Network, NetworkField, NetworkId, Node, NodeField, NodeId, NodeInput,
	NonFinitePriority, PeerId, PeerRegistration, Priority, ProtoNode, ResourceEntry, ResourceStore, RetiredMarks, Rev, SessionState, SourceKey, SourceValue, TimeStamp, Tombstone, UserId, Value,
};
use graphene_resource::{ResourceHash, ResourceId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Delta {
	pub id: Rev,
	pub parent: Option<Rev>,
	pub author: PeerId,
	pub timestamp: TimeStamp,
	pub kind: RegistryDelta,
	pub reverse: Vec<Prior>,
	#[serde(default)]
	pub attributes: Attributes,
	#[serde(default)]
	pub retired_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum RegistryDelta {
	AddNode { id: NodeId, node: Node },
	RemoveNode { id: NodeId, snapshot: Node },
	ChangeNodeInput { id: NodeId, index: u32, new_input: NodeInput },
	SetNodeInputs { id: NodeId, inputs: Vec<InputSlot> },
	SetNodeImplementation { id: NodeId, implementation: Implementation },
	ChangeNodeAttribute { id: NodeId, delta: AttributeDelta },
	ChangeNodeInputAttribute { id: NodeId, index: u32, delta: AttributeDelta },
	SetNetworkExport { id: NetworkId, index: u32, export: Option<NodeInput> },
	ChangeNetworkAttribute { id: NetworkId, delta: AttributeDelta },
	AddNetwork { id: NetworkId, network: Network },
	RemoveNetwork { id: NetworkId, snapshot: Network },
	AddResource { id: ResourceId, entry: ResourceEntry },
	SetResourceHash { id: ResourceId, hash: Option<ResourceHash> },
	RemoveResource { id: ResourceId, snapshot: ResourceEntry },
	AddSource { id: ResourceId, key: SourceKey, source: Value },
	RemoveSource { id: ResourceId, key: SourceKey },
	AddVariable { id: VariableId, entry: VariableEntry },
	ChangeVariableAttribute { id: VariableId, delta: AttributeDelta },
	SetVariableValue { id: VariableId, value: Value },
	RemoveVariable { id: VariableId, snapshot: VariableEntry },
	AddVariablePalette { id: PaletteId, entry: VariablePaletteEntry },
	ChangeVariablePaletteAttribute { id: PaletteId, delta: AttributeDelta },
	RemoveVariablePalette { id: PaletteId, snapshot: VariablePaletteEntry },
	RegisterPeer { peer: PeerId, user: UserId },
	ChangeDocumentAttribute { delta: AttributeDelta },
	Merge { extra_parents: Vec<Rev> },
	Meta,
	Other(Value),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VariableId(pub u64);

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PaletteId(pub u64);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Prior {
	Node { id: NodeId, node: Node },
	RemovedNode { id: NodeId, tombstone: Tombstone<Node> },
	AbsentNode { id: NodeId },
	Network { id: NetworkId, network: Network },
	RemovedNetwork { id: NetworkId, tombstone: Tombstone<Network> },
	AbsentNetwork { id: NetworkId },
	Resource { id: ResourceId, resource: ResourceEntry },
	RemovedResource { id: ResourceId, tombstone: Tombstone<ResourceEntry> },
	AbsentResource { id: ResourceId },
	Variable { id: VariableId, variable: VariableEntry },
	RemovedVariable { id: VariableId, tombstone: Tombstone<VariableEntry> },
	AbsentVariable { id: VariableId },
	VariablePalette { id: PaletteId, palette: VariablePaletteEntry },
	RemovedVariablePalette { id: PaletteId, tombstone: Tombstone<VariablePaletteEntry> },
	AbsentVariablePalette { id: PaletteId },
	NodeField { id: NodeId, presence: TimeStamp, field: NodeField },
	NetworkField { id: NetworkId, presence: TimeStamp, field: NetworkField },
	DocumentAttribute { key: String, previous: Option<AttributeValue> },
	PeerUser { peer: PeerId, previous: Option<PeerRegistration> },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Registry {
	pub node_instances: HashMap<NodeId, Node>,
	pub networks: HashMap<NetworkId, Network>,
	pub resources: ResourceStore,
	pub variables: VariableStore,
	pub variable_palettes: VariablePaletteStore,
	pub peer_users: HashMap<PeerId, PeerRegistration>,
	pub attributes: Attributes,
	#[serde(default)]
	pub removed_nodes: HashMap<NodeId, Tombstone<Node>>,
	#[serde(default)]
	pub removed_networks: HashMap<NetworkId, Tombstone<Network>>,
	#[serde(default)]
	pub removed_resources: HashMap<ResourceId, Tombstone<ResourceEntry>>,
	pub removed_variables: HashMap<VariableId, Tombstone<VariableEntry>>,
	pub removed_variable_palettes: HashMap<PaletteId, Tombstone<VariablePaletteEntry>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HotOp {
	pub op: RegistryDelta,
	pub timestamp: TimeStamp,
	pub sequence: HotSequence,
	#[serde(default)]
	pub attributes: Attributes,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VariableEntry {
	pub presence: TimeStamp,
	pub value_timestamp: TimeStamp,
	pub value: Value,
	pub attributes: Attributes,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VariablePaletteEntry {
	pub attributes: Attributes,
}

pub type VariableStore = HashMap<VariableId, VariableEntry>;

pub type VariablePaletteStore = HashMap<PaletteId, VariablePaletteEntry>;
