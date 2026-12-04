use crate::inputs::input_description;
use crate::metadata::compile_metadata_description;
use crate::types::type_description;
use graph_craft::document::DocumentNode;
use graphene_compiler::description::{ImplementationDescription, NodeDescription};

pub(crate) fn node_description(node: &DocumentNode, implementation: ImplementationDescription) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs: node.inputs.iter().map(input_description).collect(),
		call_argument: type_description(&node.call_argument),
		visible: node.visible,
		compile_metadata: compile_metadata_description(node.compile_metadata.as_ref()),
	}
}
