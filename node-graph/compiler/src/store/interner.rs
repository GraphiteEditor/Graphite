use crate::content_hash::ContentHash;
use crate::ids::{ContextNameId, IdentifierId, NameId, TypeId};
use rustc_hash::FxHashMap;
use std::hash::Hash;

pub(crate) trait InternedId: Copy {
	fn from_index(index: u32) -> Self;
	fn index(self) -> usize;
}

impl InternedId for IdentifierId {
	fn from_index(index: u32) -> Self {
		Self(index)
	}

	fn index(self) -> usize {
		self.0 as usize
	}
}

impl InternedId for TypeId {
	fn from_index(index: u32) -> Self {
		Self(index)
	}

	fn index(self) -> usize {
		self.0 as usize
	}
}

impl InternedId for ContextNameId {
	fn from_index(index: u32) -> Self {
		Self(index)
	}

	fn index(self) -> usize {
		self.0 as usize
	}
}

impl InternedId for NameId {
	fn from_index(index: u32) -> Self {
		Self(index)
	}

	fn index(self) -> usize {
		self.0 as usize
	}
}

pub(crate) struct Interner<Value, Id> {
	ids: FxHashMap<Value, Id>,
	values: Vec<Value>,
	content_hashes: Vec<ContentHash>,
}

impl<Value: Clone + Eq + Hash, Id: InternedId> Interner<Value, Id> {
	pub(crate) fn intern(&mut self, value: Value, content_hash: impl FnOnce(&Value) -> ContentHash) -> Id {
		if let Some(&id) = self.ids.get(&value) {
			return id;
		}

		let index = u32::try_from(self.values.len()).expect("fewer than 2^32 distinct interned values");
		let id = Id::from_index(index);
		self.content_hashes.push(content_hash(&value));
		self.values.push(value.clone());
		self.ids.insert(value, id);
		id
	}

	pub(crate) fn find(&self, value: &Value) -> Option<Id> {
		self.ids.get(value).copied()
	}

	pub(crate) fn get(&self, id: Id) -> &Value {
		&self.values[id.index()]
	}

	pub(crate) fn content_hash(&self, id: Id) -> ContentHash {
		self.content_hashes[id.index()]
	}
}

impl<Value, Id> Default for Interner<Value, Id> {
	fn default() -> Self {
		Self {
			ids: FxHashMap::default(),
			values: Vec::new(),
			content_hashes: Vec::new(),
		}
	}
}
