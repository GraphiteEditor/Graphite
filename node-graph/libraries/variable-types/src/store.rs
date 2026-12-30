use crate::{PaletteEntry, PaletteId, VariableEntry};
use core_types::CacheHash;
use core_types::uuid::VariableId;
use graph_craft::document::value::TaggedValue;
use std::collections::BTreeMap;
use std::collections::{HashMap, hash_map::Entry};

/// Serializes a hash map in ascending key order, so equal maps write equal bytes whatever their iteration order.
fn serialize_sorted<K: Ord + serde::Serialize, V: serde::Serialize, S: serde::Serializer>(map: &HashMap<K, V>, serializer: S) -> Result<S::Ok, S::Error> {
	let mut entries: Vec<_> = map.iter().collect();
	entries.sort_unstable_by_key(|&(key, _)| key);
	serializer.collect_map(entries)
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct VariableValues {
	#[serde(serialize_with = "serialize_sorted")]
	pub variables: HashMap<VariableId, VariableEntry>,
	#[serde(serialize_with = "serialize_sorted")]
	pub palettes: HashMap<PaletteId, PaletteEntry>,
}

impl VariableValues {
	pub fn get_value(&self, variable_id: VariableId) -> Option<TaggedValue> {
		self.variables.get(&variable_id).map(VariableEntry::value).cloned()
	}

	pub fn set(&mut self, variable_id: VariableId, value: TaggedValue) {
		match self.variables.entry(variable_id) {
			Entry::Occupied(mut entry) => {
				entry.get_mut().set(value);
			}
			Entry::Vacant(entry) => {
				entry.insert(VariableEntry::from_value(value));
			}
		}
	}

	pub fn remove_variable(&mut self, variable_id: VariableId) -> Option<TaggedValue> {
		self.variables.remove(&variable_id).map(VariableEntry::into_value)
	}

	pub fn is_empty(&self) -> bool {
		self.variables.is_empty() && self.palettes.is_empty()
	}

	pub fn is_defined(&self, variable_id: VariableId) -> bool {
		self.variables.contains_key(&variable_id)
	}

	pub fn raw_values(&self) -> variable_nodes::ResolvedVariables {
		let values: BTreeMap<_, _> = self.variables.iter().map(|(&id, value)| (id, value.value().clone().to_any())).collect();
		let names: BTreeMap<_, _> = self.variables.iter().map(|(&id, value)| (id, value.value().ty().to_string())).collect();
		let mut hasher = rustc_hash::FxHasher::default();
		// Hash variables in order (since BTreeMap is sorted).
		for &variable_id in values.keys() {
			self.variables.get(&variable_id).map(|entry| entry.value()).cache_hash(&mut hasher);
		}
		variable_nodes::ResolvedVariables::new(values, names, std::hash::Hasher::finish(&hasher))
	}
}

impl core_types::CacheHash for VariableValues {
	fn cache_hash<H: ::core::hash::Hasher>(&self, state: &mut H) {
		let mut variables: Vec<_> = self.variables.iter().collect();
		variables.sort_by_key(|(id, _)| *id);
		for (id, variable) in variables {
			id.cache_hash(state);
			variable.cache_hash(state);
		}

		let mut palettes: Vec<_> = self.palettes.iter().collect();
		palettes.sort_by_key(|(id, _)| *id);
		for (id, palette) in palettes {
			id.cache_hash(state);
			palette.cache_hash(state);
		}
	}
}
