use crate::inputs::input_description;
use crate::metadata::compile_metadata_description;
use crate::types::type_handle;
use graph_craft::document::{DocumentNode, NodeInput};
use graphene_compiler::description::{ImplementationDescription, NodeDescription};
use graphene_compiler::ids::ValueRole;

pub(crate) fn node_description(node: &DocumentNode, implementation: ImplementationDescription) -> NodeDescription {
	node_description_with_inputs(node, &node.inputs, implementation)
}

/// The description of `node` with `inputs` in place of its own.
pub(crate) fn node_description_with_inputs(node: &DocumentNode, inputs: &[NodeInput], implementation: ImplementationDescription) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs: inputs.iter().enumerate().map(|(index, input)| input_description(input, input_role(node, index))).collect(),
		call_argument: type_handle(&node.call_argument),
		visible: node.visible,
		compile_metadata: compile_metadata_description(node.compile_metadata.as_ref()),
	}
}

pub(crate) fn input_role(node: &DocumentNode, index: usize) -> ValueRole {
	match &node.compile_metadata {
		Some(metadata) if metadata.requires_constant_input(index) => ValueRole::Constant,
		_ => ValueRole::Parameter,
	}
}
