use crate::description::{CompileMetadataDescription, Reflection, TypeDescription, ValueDescription};
use crate::ids::NodeId;
use std::sync::Arc;

pub struct SignatureDescription {
	pub identifier: String,
	pub call_argument: TypeDescription,
	pub inputs: Vec<TypeDescription>,
	pub output: TypeDescription,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AdapterKind {
	Conversion,
	Rank,
}

pub enum ImplicitInputDescription {
	Scope(String),
	Value(ValueDescription),
	Reflection { reflection: Reflection, ty: TypeDescription },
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
	pub call_argument: TypeDescription,
	pub inputs: Vec<ImplicitInputDescription>,
}

pub struct RegistryDescription {
	pub context: TypeDescription,
	pub signatures: Vec<SignatureDescription>,
	pub nodes: Vec<NodeMetadataDescription>,
	pub nullification: Option<NullificationDescription>,
	pub global_injections: Vec<GlobalInjectionDescription>,
}
