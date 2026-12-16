use core_types::memo::MemoHash;
use graph_craft::document::value::TaggedValue;
use interpreted_executor::dynamic_executor::{ObservedNode, SharedObservedNode};
use rustc_hash::FxHashMap;
use std::sync::{Arc, RwLock, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BuildKey(pub u64);

pub(crate) type ValueLock = Arc<RwLock<MemoHash<TaggedValue>>>;

pub(crate) struct Built {
	pub(crate) node: SharedObservedNode,
	pub(crate) value: Option<ValueLock>,
}

pub(crate) struct PooledNode {
	node: Weak<ObservedNode>,
	pub(crate) value: Option<ValueLock>,
	users: u32,
}

#[derive(Default)]
pub struct BuiltNodePool {
	nodes: FxHashMap<BuildKey, PooledNode>,
}

impl BuiltNodePool {
	pub(crate) fn acquire(&mut self, key: BuildKey) -> Option<SharedObservedNode> {
		let pooled = self.nodes.get_mut(&key)?;
		let node = pooled.node.upgrade()?;
		pooled.users += 1;
		Some(node)
	}

	pub(crate) fn insert(&mut self, key: BuildKey, built: Built) -> SharedObservedNode {
		let pooled = PooledNode {
			node: Arc::downgrade(&built.node),
			value: built.value,
			users: 1,
		};
		self.nodes.insert(key, pooled);
		built.node
	}

	pub(crate) fn take(&mut self, key: BuildKey) -> Option<PooledNode> {
		self.nodes.remove(&key)
	}

	pub(crate) fn put(&mut self, key: BuildKey, pooled: PooledNode) -> &PooledNode {
		self.nodes.entry(key).insert_entry(pooled).into_mut()
	}

	pub(crate) fn release(&mut self, keys: impl IntoIterator<Item = BuildKey>) {
		for key in keys {
			let Some(pooled) = self.nodes.get_mut(&key) else { continue };
			pooled.users = pooled.users.saturating_sub(1);
			if pooled.users == 0 {
				self.nodes.remove(&key);
			}
		}
	}

	#[must_use]
	pub fn users(&self, key: BuildKey) -> u32 {
		self.nodes.get(&key).map_or(0, |pooled| pooled.users)
	}
}
