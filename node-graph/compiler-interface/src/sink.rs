use crate::description::{InputDescription, NodeDescription, ScopeInjection, TypeDescription};
use crate::ids::{NetworkId, NetworkLocation, NodeId};

#[derive(Debug, thiserror::Error)]
pub enum SinkError {
	#[error("network {0:?} already exists")]
	NetworkExists(NetworkId),
	#[error("network {0:?} does not exist")]
	NetworkMissing(NetworkLocation),
	#[error("network {0:?} is still implemented by a node")]
	NetworkInUse(NetworkId),
	#[error("network {0:?} implementing a node does not exist")]
	ImplementationMissing(NetworkId),
	#[error("node {node:?} already exists in network {network:?}")]
	NodeExists { network: NetworkLocation, node: NodeId },
	#[error("node {node:?} does not exist in network {network:?}")]
	NodeMissing { network: NetworkLocation, node: NodeId },
	#[error("node {node:?} in network {network:?} has no input {index}")]
	InputMissing { network: NetworkLocation, node: NodeId, index: u32 },
	#[error("network {network:?} has no export {index}")]
	ExportMissing { network: NetworkLocation, index: u32 },
}

pub trait GraphSink {
	fn add_network(&mut self, network: NetworkId) -> Result<(), SinkError>;
	fn remove_network(&mut self, network: NetworkId) -> Result<(), SinkError>;
	fn set_paths_collapsed(&mut self, network: NetworkId, collapsed: bool) -> Result<(), SinkError>;

	fn add_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError>;
	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError>;
	fn remove_node(&mut self, network: NetworkLocation, node: NodeId) -> Result<(), SinkError>;

	fn set_input(&mut self, network: NetworkLocation, node: NodeId, index: u32, input: InputDescription) -> Result<(), SinkError>;
	fn set_inputs(&mut self, network: NetworkLocation, node: NodeId, inputs: Vec<InputDescription>) -> Result<(), SinkError>;
	fn set_export(&mut self, network: NetworkLocation, index: u32, export: Option<InputDescription>) -> Result<(), SinkError>;
	fn set_scope_injection(&mut self, network: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError>;

	fn set_visibility(&mut self, network: NetworkLocation, node: NodeId, visible: bool) -> Result<(), SinkError>;
	fn set_call_argument(&mut self, network: NetworkLocation, node: NodeId, call_argument: TypeDescription) -> Result<(), SinkError>;
}
