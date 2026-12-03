use dyn_any::StaticType;
use graphene_hash::CacheHash;
use std::fmt::Debug;
use std::hash::{DefaultHasher, Hasher};
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

pub trait Keyed: Clone {
	type Key: Ord + Clone + Debug;

	fn key(&self) -> Self::Key;
}

#[derive(Clone, Debug)]
pub struct ReplicatedMap<T: Keyed> {
	items: Arc<Vec<T>>,
	hash: Arc<OnceLock<u64>>,
}

impl<T: Keyed> Default for ReplicatedMap<T> {
	fn default() -> Self {
		Self {
			items: Arc::default(),
			hash: Arc::default(),
		}
	}
}

impl<T: Keyed + PartialEq> PartialEq for ReplicatedMap<T> {
	fn eq(&self, other: &Self) -> bool {
		self.items == other.items
	}
}

unsafe impl<T: Keyed + 'static> StaticType for ReplicatedMap<T> {
	type Static = Self;
}

impl<T: Keyed + CacheHash> CacheHash for ReplicatedMap<T> {
	fn cache_hash<H: Hasher>(&self, state: &mut H) {
		let hash = self.hash.get_or_init(|| {
			let mut hasher = DefaultHasher::new();
			self.items.cache_hash(&mut hasher);
			hasher.finish()
		});
		state.write_u64(*hash);
	}
}

impl<T: Keyed> ReplicatedMap<T> {
	pub fn get(&self, key: &T::Key) -> Option<&T> {
		self.position(key).ok().map(|index| &self.items[index])
	}

	pub fn iter(&self) -> std::slice::Iter<'_, T> {
		self.items.iter()
	}

	pub fn len(&self) -> usize {
		self.items.len()
	}

	pub fn is_empty(&self) -> bool {
		self.items.is_empty()
	}

	pub fn edit(self) -> ReplicatedMapEdit<T> {
		ReplicatedMapEdit { map: self, deltas: Vec::new() }
	}

	pub fn apply(&mut self, deltas: impl IntoIterator<Item = ReplicatedMapDelta<T>>) {
		for delta in deltas {
			match delta {
				ReplicatedMapDelta::Put(item) => self.put(item),
				ReplicatedMapDelta::Remove(key) => {
					let removed = self.remove(&key);
					debug_assert!(removed, "a delta removes an item that its map never held");
				}
			}
		}
	}

	fn position(&self, key: &T::Key) -> Result<usize, usize> {
		self.items.binary_search_by(|item| item.key().cmp(key))
	}

	fn items_mut(&mut self) -> &mut Vec<T> {
		self.hash = Arc::default();
		Arc::make_mut(&mut self.items)
	}

	fn put(&mut self, item: T) {
		match self.position(&item.key()) {
			Ok(index) => self.items_mut()[index] = item,
			Err(index) => self.items_mut().insert(index, item),
		}
	}

	fn remove(&mut self, key: &T::Key) -> bool {
		let position = self.position(key);
		if let Ok(index) = position {
			self.items_mut().remove(index);
		}
		position.is_ok()
	}
}

impl<'a, T: Keyed> IntoIterator for &'a ReplicatedMap<T> {
	type Item = &'a T;
	type IntoIter = std::slice::Iter<'a, T>;

	fn into_iter(self) -> Self::IntoIter {
		self.iter()
	}
}

#[derive(Clone, Debug)]
pub enum ReplicatedMapDelta<T: Keyed> {
	Put(T),
	Remove(T::Key),
}

#[derive(Debug)]
pub struct ReplicatedMapEdit<T: Keyed> {
	map: ReplicatedMap<T>,
	deltas: Vec<ReplicatedMapDelta<T>>,
}

impl<T: Keyed> Deref for ReplicatedMapEdit<T> {
	type Target = ReplicatedMap<T>;

	fn deref(&self) -> &Self::Target {
		&self.map
	}
}

impl<T: Keyed> ReplicatedMapEdit<T> {
	pub fn put(&mut self, item: T)
	where
		T: PartialEq,
	{
		if self.map.get(&item.key()) == Some(&item) {
			return;
		}
		self.map.put(item.clone());
		self.deltas.push(ReplicatedMapDelta::Put(item));
	}

	pub fn update(&mut self, key: &T::Key, change: impl FnOnce(&mut T)) -> bool {
		let Ok(index) = self.map.position(key) else { return false };
		let item = &mut self.map.items_mut()[index];
		change(item);
		debug_assert!(item.key() == *key, "an update must not change the key of its item");
		self.deltas.push(ReplicatedMapDelta::Put(item.clone()));
		true
	}

	pub fn remove(&mut self, key: &T::Key) -> bool {
		let removed = self.map.remove(key);
		if removed {
			self.deltas.push(ReplicatedMapDelta::Remove(key.clone()));
		}
		removed
	}

	pub fn replace_all(&mut self, items: impl IntoIterator<Item = T>)
	where
		T: PartialEq,
	{
		let mut items: Vec<T> = items.into_iter().collect();
		items.sort_by_key(T::key);
		debug_assert!(items.windows(2).all(|pair| pair[0].key() != pair[1].key()), "two items of a map share a key");

		let removed = self.map.iter().rev().map(T::key).filter(|key| items.binary_search_by(|item| item.key().cmp(key)).is_err());
		self.deltas.extend(removed.map(ReplicatedMapDelta::Remove));
		let put = items.iter().filter(|item| self.map.get(&item.key()) != Some(item));
		self.deltas.extend(put.cloned().map(ReplicatedMapDelta::Put));

		*self.map.items_mut() = items;
	}

	pub fn finish(self) -> (ReplicatedMap<T>, Vec<ReplicatedMapDelta<T>>) {
		(self.map, self.deltas)
	}
}
