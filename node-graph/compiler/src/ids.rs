use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NetworkId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NetworkLocation {
	Root,
	Definition(NetworkId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocumentId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Link {
	pub document: DocumentId,
	pub network: NetworkLocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HashTarget {
	Node(NetworkLocation, NodeId),
	Network(NetworkLocation),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueCell {
	Input { network: NetworkLocation, node: NodeId, index: u32 },
	Export { network: NetworkLocation, index: u32 },
}

impl ValueCell {
	#[must_use]
	pub fn network(self) -> NetworkLocation {
		match self {
			ValueCell::Input { network, .. } | ValueCell::Export { network, .. } => network,
		}
	}

	#[must_use]
	pub fn node(self) -> Option<NodeId> {
		match self {
			ValueCell::Input { node, .. } => Some(node),
			ValueCell::Export { .. } => None,
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Generation(u64);

impl Generation {
	pub(crate) fn next(self) -> Self {
		Self(self.0 + 1)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueRole {
	Parameter,
	Constant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IdentifierId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TypeId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NameId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StoreId(u64);

impl StoreId {
	pub(crate) fn unique() -> Self {
		static NEXT_STORE_ID: AtomicU64 = AtomicU64::new(0);
		Self(NEXT_STORE_ID.fetch_add(1, Ordering::Relaxed))
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ContextNameId(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ValueSlot(pub(crate) u32);
