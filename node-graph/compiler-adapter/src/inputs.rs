use crate::types::type_description;
use core_types::CacheHash;
use core_types::memo::MemoHash;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeMetadata, NodeInput};
use graphene_compiler::content_hash::ContentHasher;
use graphene_compiler::description::{InputDescription, Reflection, ValueDescription};
use graphene_compiler::ids::NodeId;

pub(crate) fn input_description(input: &NodeInput) -> InputDescription {
	match input {
		NodeInput::Node { node_id, output_index } => InputDescription::Node {
			node: NodeId(node_id.0),
			output: index(*output_index),
		},
		NodeInput::Value { tagged_value, .. } => InputDescription::Value(value_description(tagged_value)),
		NodeInput::Import { import_index, .. } => InputDescription::Import { index: index(*import_index) },
		NodeInput::Scope(key) => InputDescription::Scope(key.to_string()),
		NodeInput::Reflection(metadata) => InputDescription::Reflection(reflection(metadata)),
	}
}

fn value_description(tagged_value: &MemoHash<TaggedValue>) -> ValueDescription {
	let value: &TaggedValue = tagged_value;
	let mut hasher = ContentHasher::default();
	value.cache_hash(&mut hasher);

	ValueDescription {
		ty: type_description(&value.ty()),
		hash: hasher.finish_content(),
		payload: tagged_value.clone().into_inner(),
	}
}

fn reflection(metadata: &DocumentNodeMetadata) -> Reflection {
	match metadata {
		DocumentNodeMetadata::DocumentNodePath => Reflection::NodePath,
		DocumentNodeMetadata::SourceId => Reflection::SourceId,
	}
}

fn index(index: usize) -> u32 {
	u32::try_from(index).expect("input and output indices fit in 32 bits")
}
