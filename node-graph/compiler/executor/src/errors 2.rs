use graphene_compiler::ir::IrNodeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BuildError {
	#[error("No constructor is registered for IR node {0}")]
	MissingConstructor(IrNodeId),
	#[error("Input IR node {0} is not built")]
	MissingInput(IrNodeId),
	#[error("The value of IR node {0} is missing")]
	MissingValue(IrNodeId),
	#[error("The value of IR node {0} is not supported")]
	UnsupportedValue(IrNodeId),
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExecutionError {
	#[error("The document is not compiled")]
	Uncompiled,
	#[error("IR node {0} is not built")]
	NotBuilt(IrNodeId),
	#[error("The output is not a tagged value: {0}")]
	UntaggedOutput(String),
}
