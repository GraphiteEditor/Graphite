use crate::description::TypeDescription;

pub struct SignatureDescription {
	pub identifier: String,
	pub call_argument: TypeDescription,
	pub inputs: Vec<TypeDescription>,
	pub output: TypeDescription,
}

pub struct RegistryDescription {
	pub context: TypeDescription,
	pub signatures: Vec<SignatureDescription>,
}
