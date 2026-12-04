use crate::inputs::input_description;
use crate::metadata::compile_metadata_description;
use crate::types::type_description;
use graph_craft::document::DocumentNode;
use graphene_compiler::description::{ImplementationDescription, NodeDescription};
use graphene_compiler::ids::ValueRole;

pub(crate) fn node_description(node: &DocumentNode, implementation: ImplementationDescription) -> NodeDescription {
	let role = |index: usize| match &node.compile_metadata {
		Some(metadata) if metadata.requires_constant_input(index) => ValueRole::Constant,
		_ => ValueRole::Parameter,
	};

	NodeDescription {
		implementation,
		inputs: node.inputs.iter().enumerate().map(|(index, input)| input_description(input, role(index))).collect(),
		call_argument: type_description(&node.call_argument),
		visible: node.visible,
		compile_metadata: compile_metadata_description(node.compile_metadata.as_ref()),
	}
}
