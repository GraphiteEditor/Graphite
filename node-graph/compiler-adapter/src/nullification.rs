use crate::inputs::value_description;
use core_types::memo::MemoHash;
use core_types::{ContextFeatures, ContextModification, SourceId};
use graph_craft::document::NodeId as DocumentNodeId;
use graph_craft::document::value::TaggedValue;
use graphene_compiler::description::ValueDescription;
use graphene_compiler::ids::{NodeId, ValueRole};
use graphene_compiler::registry::{NullificationDescription, ReflectedSource};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub(crate) fn nullification_description() -> NullificationDescription {
	NullificationDescription {
		memoize: graphene_core::memo::memoize::IDENTIFIER.as_str().to_string(),
		context_modification: graphene_core::context_modification::context_modification::IDENTIFIER.as_str().to_string(),
		modification: Arc::new(modification_description),
	}
}

fn modification_description(features: &[&str], sources: &[ReflectedSource]) -> ValueDescription {
	let modification = ContextModification {
		features: context_features(features.iter().copied()),
		sources: sources.iter().map(|source| reflected_source_id(source.path, source.adapted_input)).collect(),
	};
	value_description(&MemoHash::new(TaggedValue::ContextModification(modification)), ValueRole::Constant)
}

#[must_use]
pub fn context_features<'a>(names: impl IntoIterator<Item = &'a str>) -> ContextFeatures {
	names.into_iter().filter_map(|name| ContextFeatures::from_name(&name.to_uppercase())).collect()
}

#[must_use]
pub fn reflected_source_id(path: &[NodeId], adapted_input: Option<u32>) -> SourceId {
	let path: Vec<DocumentNodeId> = path.iter().map(|id| DocumentNodeId(id.0)).collect();
	let Some(adapted_input) = adapted_input else { return SourceId::from_path(&path) };

	let mut hasher = FxHasher::default();
	(path, adapted_input).hash(&mut hasher);
	SourceId(hasher.finish())
}
