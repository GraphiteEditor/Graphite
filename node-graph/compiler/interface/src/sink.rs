use crate::description::{InputDescription, NodeDescription, PathReporting, ScopeInjection};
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

/// Receives graph edits. The compiler's store applies them, while wrappers like the preprocessor rewrite them before passing them on.
pub trait GraphSink {
	/// Adds an empty network definition.
	///
	/// # Errors
	/// [`SinkError::NetworkExists`] if `network` is already defined.
	fn add_network(&mut self, network: NetworkId, path_reporting: PathReporting) -> Result<(), SinkError>;
	/// Removes a network definition.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`] if `network` isn't defined, or [`SinkError::NetworkInUse`] if a node still implements it.
	fn remove_network(&mut self, network: NetworkId) -> Result<(), SinkError>;

	/// Adds a node to a network.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`], [`SinkError::NodeExists`], or [`SinkError::ImplementationMissing`] if the node is implemented by an undefined network.
	fn add_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError>;
	/// Replaces an existing node.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`], [`SinkError::NodeMissing`], or [`SinkError::ImplementationMissing`] if the node is implemented by an undefined network.
	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError>;
	/// Removes a node.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`] or [`SinkError::NodeMissing`].
	fn remove_node(&mut self, network: NetworkLocation, node: NodeId) -> Result<(), SinkError>;

	/// Sets one input of a node.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`], [`SinkError::NodeMissing`], or [`SinkError::InputMissing`] if `index` is past the node's inputs.
	fn set_input(&mut self, network: NetworkLocation, node: NodeId, index: u32, input: InputDescription) -> Result<(), SinkError>;
	/// Sets, appends (at the index past the last export) or removes (with `None`) an export of a network.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`], or [`SinkError::ExportMissing`] if `index` is past the exports.
	fn set_export(&mut self, network: NetworkLocation, index: u32, export: Option<InputDescription>) -> Result<(), SinkError>;
	/// Sets or removes (with `None`) a value or node that a network provides to the nodes nested inside it under `key`.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`].
	fn set_scope_injection(&mut self, network: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError>;

	/// Shows or hides a node. A hidden node passes its primary input through.
	///
	/// # Errors
	/// [`SinkError::NetworkMissing`] or [`SinkError::NodeMissing`].
	fn set_visibility(&mut self, network: NetworkLocation, node: NodeId, visible: bool) -> Result<(), SinkError>;
}
