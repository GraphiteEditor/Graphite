use crate::types::type_description;
use core_types::CacheHash;
use core_types::memo::MemoHash;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeMetadata, NodeInput};
use graphene_compiler::content_hash::ContentHasher;
use graphene_compiler::description::{ConstantDescription, InputDescription, Reflection, ScopeInjection, ValueDescription};
use graphene_compiler::ids::{NodeId, ValueRole};

pub(crate) fn input_description(input: &NodeInput, role: ValueRole) -> InputDescription {
	match input {
		NodeInput::Node { node_id, output_index } => InputDescription::Node {
			node: NodeId(node_id.0),
			output: index(*output_index),
		},
		NodeInput::Value { tagged_value, .. } => InputDescription::Value(value_description(tagged_value, role)),
		NodeInput::Import { import_index, .. } => InputDescription::Import { index: index(*import_index) },
		NodeInput::Scope(key) => InputDescription::Scope(key.to_string()),
		NodeInput::Reflection(metadata) => InputDescription::Reflection {
			reflection: reflection(metadata),
			ty: type_description(&metadata.ty()),
		},
	}
}

#[must_use]
pub fn value_injection(value: TaggedValue) -> ScopeInjection {
	ScopeInjection::Value(value_description(&MemoHash::new(value), ValueRole::Constant))
}

pub(crate) fn value_description(tagged_value: &MemoHash<TaggedValue>, role: ValueRole) -> ValueDescription {
	let value: &TaggedValue = tagged_value;
	let mut hasher = ContentHasher::default();
	value.cache_hash(&mut hasher);

	ValueDescription {
		ty: type_description(&value.ty()),
		hash: hasher.finish_content(),
		payload: tagged_value.clone().into_inner(),
		constant: match role {
			ValueRole::Constant => constant_description(value),
			ValueRole::Parameter => None,
		},
	}
}

fn constant_description(value: &TaggedValue) -> Option<ConstantDescription> {
	match value {
		TaggedValue::Integer(integer) => Some(ConstantDescription::Integer(*integer)),
		TaggedValue::String(text) => Some(ConstantDescription::Text(text.clone())),
		_ => None,
	}
}

pub(crate) fn reflection(metadata: &DocumentNodeMetadata) -> Reflection {
	match metadata {
		DocumentNodeMetadata::DocumentNodePath => Reflection::NodePath,
		DocumentNodeMetadata::SourceId => Reflection::SourceId,
	}
}

fn index(index: usize) -> u32 {
	u32::try_from(index).expect("input and output indices fit in 32 bits")
}
