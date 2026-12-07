use crate::content_hash::ContentHash;
use crate::ids::{Link, NetworkId, NodeId};
use std::any::Any;
use std::sync::Arc;

pub enum TypeDescription {
	Generic(String),
	Concrete(String),
	Function { argument: Box<TypeDescription>, output: Box<TypeDescription> },
	Item(Box<TypeDescription>),
	List(Box<TypeDescription>),
}

pub enum ConstantDescription {
	Integer(i64),
	Text(String),
}

pub struct ValueDescription {
	pub ty: TypeDescription,
	pub hash: ContentHash,
	pub payload: Arc<dyn Any + Send + Sync>,
	pub constant: Option<ConstantDescription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reflection {
	NodePath,
	SourceId,
	ContextDependencies,
}

pub enum InputDescription {
	Node { node: NodeId, output: u32 },
	Value(ValueDescription),
	Import { index: u32 },
	Scope(String),
	Reflection { reflection: Reflection, ty: TypeDescription },
}

pub enum ImplementationDescription {
	ProtoNode(String),
	Network(NetworkId),
	Linked { link: Link, transparent: bool },
}

pub enum ScopeInjection {
	Node { node: NodeId, ty: TypeDescription },
	Value(ValueDescription),
}

#[derive(Default, PartialEq, Eq)]
pub struct CompileMetadataDescription {
	pub reads: Vec<String>,
	pub binds: Vec<String>,
	pub forbidden_reads: Vec<String>,
	pub forwards_input: bool,
	pub constant_inputs: u64,
}

pub struct NodeDescription {
	pub implementation: ImplementationDescription,
	pub inputs: Vec<InputDescription>,
	pub call_argument: TypeDescription,
	pub visible: bool,
	pub compile_metadata: CompileMetadataDescription,
}
