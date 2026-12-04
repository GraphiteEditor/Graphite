use crate::content_hash::ContentHash;
use crate::ids::{NetworkId, NodeId};
use std::any::Any;
use std::sync::Arc;

pub enum TypeDescription {
	Generic(String),
	Concrete(String),
	Function { argument: Box<TypeDescription>, output: Box<TypeDescription> },
	Item(Box<TypeDescription>),
	List(Box<TypeDescription>),
}

pub struct ValueDescription {
	pub ty: TypeDescription,
	pub hash: ContentHash,
	pub payload: Arc<dyn Any + Send + Sync>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reflection {
	NodePath,
	SourceId,
}

pub enum InputDescription {
	Node { node: NodeId, output: u32 },
	Value(ValueDescription),
	Import { index: u32 },
	Scope(String),
	Reflection(Reflection),
}

pub enum ImplementationDescription {
	ProtoNode(String),
	Network(NetworkId),
}

pub struct ScopeInjection {
	pub node: NodeId,
	pub ty: TypeDescription,
}

pub struct NodeDescription {
	pub implementation: ImplementationDescription,
	pub inputs: Vec<InputDescription>,
	pub call_argument: TypeDescription,
	pub visible: bool,
}
