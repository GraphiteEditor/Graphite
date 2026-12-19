use rustc_hash::FxHashMap;
use std::hash::Hash;

#[derive(Debug)]
pub(crate) struct MultiMap<Key, Value> {
	entries: FxHashMap<Key, Vec<Value>>,
}

impl<Key: Eq + Hash, Value: PartialEq> MultiMap<Key, Value> {
	pub(crate) fn insert(&mut self, key: Key, value: Value) {
		self.entries.entry(key).or_default().push(value);
	}

	pub(crate) fn remove(&mut self, key: &Key, value: &Value) {
		let Some(values) = self.entries.get_mut(key) else { return };

		if let Some(position) = values.iter().position(|existing| existing == value) {
			values.swap_remove(position);
		}
		if values.is_empty() {
			self.entries.remove(key);
		}
	}

	pub(crate) fn get(&self, key: &Key) -> &[Value] {
		self.entries.get(key).map_or(&[], Vec::as_slice)
	}

	pub(crate) fn contains_key(&self, key: &Key) -> bool {
		self.entries.contains_key(key)
	}

	pub(crate) fn keys(&self) -> impl Iterator<Item = &Key> {
		self.entries.keys()
	}
}

impl<Key, Value> Default for MultiMap<Key, Value> {
	fn default() -> Self {
		Self { entries: FxHashMap::default() }
	}
}
