use crate::content_hash::ContentHash;
use crate::ids::{ContextNameId, IdentifierId, NameId, TypeId};
use crate::ir::{IrIdentifierId, IrNameId, IrTypeId};
use rustc_hash::FxHashMap;
use std::borrow::Borrow;
use std::hash::Hash;

pub(crate) trait InternedId: Copy {
	fn from_index(index: u32) -> Self;
	fn index(self) -> usize;
}

macro_rules! interned_ids {
	($($id:ty),*) => {
		$(
			impl InternedId for $id {
				fn from_index(index: u32) -> Self {
					Self(index)
				}

				fn index(self) -> usize {
					self.0 as usize
				}
			}
		)*
	};
}

interned_ids!(IdentifierId, TypeId, ContextNameId, NameId, IrIdentifierId, IrNameId, IrTypeId);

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

	pub(crate) fn find<Query: ?Sized + Eq + Hash>(&self, value: &Query) -> Option<Id>
	where
		Value: Borrow<Query>,
	{
		self.ids.get(value).copied()
	}

	pub(crate) fn get(&self, id: Id) -> &Value {
		&self.values[id.index()]
	}

	pub(crate) fn content_hash(&self, id: Id) -> ContentHash {
		self.content_hashes[id.index()]
	}
}

impl<Value: Clone, Id: Clone> Clone for Interner<Value, Id> {
	fn clone(&self) -> Self {
		Self {
			ids: self.ids.clone(),
			values: self.values.clone(),
			content_hashes: self.content_hashes.clone(),
		}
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
