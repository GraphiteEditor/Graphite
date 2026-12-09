use crate::description::{CompileMetadataDescription, Reflection, ValueDescription};
use crate::ids::NodeId;
use crate::types::TypeHandle;
use std::sync::Arc;

pub struct SignatureDescription {
	pub identifier: String,
	pub call_argument: TypeHandle,
	pub inputs: Vec<TypeHandle>,
	pub output: TypeHandle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdapterKind {
	Conversion,
	Rank,
}

pub enum ImplicitInputDescription {
	Scope(String),
	Value(ValueDescription),
	Reflection { reflection: Reflection, ty: TypeHandle },
}

pub struct AdapterDescription {
	pub kind: AdapterKind,
	pub secondary_inputs: Vec<ImplicitInputDescription>,
}

pub struct NodeMetadataDescription {
	pub identifier: String,
	pub compile_metadata: CompileMetadataDescription,
	pub adapter: Option<AdapterDescription>,
}

pub struct ReflectedSource<'a> {
	pub path: &'a [NodeId],
	pub adapted_input: Option<u32>,
}

pub type ModificationBuilder = Arc<dyn Fn(&[&str], &[ReflectedSource]) -> ValueDescription + Send + Sync>;

pub struct NullificationDescription {
	pub memoize: String,
	pub context_modification: String,
	pub modification: ModificationBuilder,
}

pub struct GlobalInjectionDescription {
	pub key: String,
	pub identifier: String,
	pub call_argument: TypeHandle,
	pub inputs: Vec<ImplicitInputDescription>,
}

pub struct RegistryDescription {
	pub context: TypeHandle,
	pub signatures: Vec<SignatureDescription>,
	pub nodes: Vec<NodeMetadataDescription>,
	pub nullification: Option<NullificationDescription>,
	pub global_injections: Vec<GlobalInjectionDescription>,
}
