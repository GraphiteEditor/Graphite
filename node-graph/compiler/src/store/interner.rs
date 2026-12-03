use crate::ids::{IdentifierId, NameId, TypeId};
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
}

impl<Value: Clone + Eq + Hash, Id: InternedId> Interner<Value, Id> {
	pub(crate) fn intern(&mut self, value: Value) -> Id {
		if let Some(&id) = self.ids.get(&value) {
			return id;
		}

		let id = Id::from_index(self.values.len() as u32);
		self.values.push(value.clone());
		self.ids.insert(value, id);
		id
	}

	pub(crate) fn get(&self, id: Id) -> &Value {
		&self.values[id.index()]
	}
}

impl<Value, Id> Default for Interner<Value, Id> {
	fn default() -> Self {
		Self {
			ids: FxHashMap::default(),
			values: Vec::new(),
		}
	}
}
