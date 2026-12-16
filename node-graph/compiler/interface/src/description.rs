use crate::content_hash::ContentHash;
use crate::ids::{Link, NetworkId, NodeId};
use crate::types::TypeHandle;
use std::any::Any;
use std::sync::Arc;

#[derive(Clone)]
pub enum ConstantDescription {
	Integer(i64),
	Text(String),
}

#[derive(Clone)]
pub struct ValueDescription {
	pub ty: TypeHandle,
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

#[derive(Clone)]
pub enum InputDescription {
	Node { node: NodeId, output: u32 },
	Value(ValueDescription),
	Import { index: u32 },
	Scope(String),
	Reflection { reflection: Reflection, ty: TypeHandle },
}

#[derive(Clone)]
pub enum ImplementationDescription {
	ProtoNode(String),
	Network(NetworkId),
	Linked { link: Link, transparent: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PathReporting {
	#[default]
	Own,
	Collapsed,
}

pub enum ScopeInjection {
	Node { node: NodeId, ty: TypeHandle },
	Value(ValueDescription),
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct CompileMetadataDescription {
	pub reads: Vec<String>,
	pub binds: Vec<String>,
	pub forbidden_reads: Vec<String>,
	pub forwards_input: bool,
	pub constant_inputs: u64,
}

#[derive(Clone)]
pub struct NodeDescription {
	pub implementation: ImplementationDescription,
	pub inputs: Vec<InputDescription>,
	pub call_argument: TypeHandle,
	pub visible: bool,
	pub compile_metadata: CompileMetadataDescription,
}
