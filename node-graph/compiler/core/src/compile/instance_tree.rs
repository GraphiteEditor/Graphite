use crate::Snapshot;
use crate::content_hash::ContentHash;
use crate::description::PathReporting;
use crate::ids::{DocumentId, NetworkLocation, NodeId};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstancePathId(u32);

impl InstancePathId {
	fn index(self) -> usize {
		self.0 as usize
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SegmentReporting {
	Shown,
	HiddenByCollapsedParent,
	HiddenByTransparentLink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceSegment {
	pub document: DocumentId,
	pub node: NodeId,
	pub reporting: SegmentReporting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProtoInstance {
	pub instance: InstancePathId,
	pub node: NodeId,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LinkTransparency {
	Opaque,
	Transparent,
}

impl LinkTransparency {
	pub(crate) fn of_link(transparent: bool) -> Self {
		if transparent { Self::Transparent } else { Self::Opaque }
	}
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct InstanceTarget {
	document: DocumentId,
	location: NetworkLocation,
	reporting: PathReporting,
}

impl InstanceTarget {
	pub(crate) fn of(document: DocumentId, snapshot: Snapshot, location: NetworkLocation) -> Self {
		Self {
			document,
			location,
			reporting: snapshot.path_reporting(location),
		}
	}

	pub(crate) fn reporting_own_paths(document: DocumentId, location: NetworkLocation) -> Self {
		Self {
			document,
			location,
			reporting: PathReporting::Own,
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Entrance {
	parent: InstancePathId,
	node: NodeId,
	reporting: SegmentReporting,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct EntryKey {
	entrance: Option<Entrance>,
	target: InstanceTarget,
}

struct Entry {
	key: EntryKey,
	visible_path_hash: ContentHash,
}

#[derive(Default)]
pub(crate) struct InstanceTree {
	entries: Vec<Entry>,
	ids: FxHashMap<EntryKey, InstancePathId>,
}

impl InstanceTree {
	pub(crate) fn clear(&mut self) {
		self.entries.clear();
		self.ids.clear();
	}

	pub(crate) fn root(&mut self, target: InstanceTarget) -> InstancePathId {
		self.intern(EntryKey { entrance: None, target })
	}

	pub(crate) fn find_root(&self, target: InstanceTarget) -> Option<InstancePathId> {
		self.ids.get(&EntryKey { entrance: None, target }).copied()
	}

	pub(crate) fn child(&mut self, parent: InstancePathId, node: NodeId, target: InstanceTarget, transparency: LinkTransparency) -> InstancePathId {
		let key = self.child_key(parent, node, target, transparency);
		self.intern(key)
	}

	pub(crate) fn find_child(&self, parent: InstancePathId, node: NodeId, target: InstanceTarget, transparency: LinkTransparency) -> Option<InstancePathId> {
		self.ids.get(&self.child_key(parent, node, target, transparency)).copied()
	}

	pub(crate) fn visible_path_hash(&self, instance: InstancePathId, node: Option<NodeId>) -> ContentHash {
		let Some(entry) = self.entries.get(instance.index()) else { return empty_path_hash() };

		match node {
			Some(node) if entry.key.target.reporting == PathReporting::Own => extended_path_hash(entry.visible_path_hash, node),
			_ => entry.visible_path_hash,
		}
	}

	pub(crate) fn ancestors(&self, instance: InstancePathId) -> impl Iterator<Item = InstanceSegment> + '_ {
		let mut current = self.entries.get(instance.index());
		std::iter::from_fn(move || {
			let entrance = current?.key.entrance?;
			let parent = self.entries.get(entrance.parent.index())?;
			current = Some(parent);

			Some(InstanceSegment {
				document: parent.key.target.document,
				node: entrance.node,
				reporting: entrance.reporting,
			})
		})
	}

	pub(crate) fn visible_path(&self, instance: InstancePathId, node: Option<NodeId>) -> Option<Vec<NodeId>> {
		let entry = self.entries.get(instance.index())?;

		let mut path: Vec<NodeId> = self
			.ancestors(instance)
			.filter(|segment| segment.reporting == SegmentReporting::Shown)
			.map(|segment| segment.node)
			.collect();
		path.reverse();

		if entry.key.target.reporting == PathReporting::Own {
			path.extend(node);
		}
		Some(path)
	}

	fn child_key(&self, parent: InstancePathId, node: NodeId, target: InstanceTarget, transparency: LinkTransparency) -> EntryKey {
		let parent_reporting = self.entries.get(parent.index()).map_or(PathReporting::Own, |entry| entry.key.target.reporting);
		let reporting = match (transparency, parent_reporting) {
			(LinkTransparency::Transparent, _) => SegmentReporting::HiddenByTransparentLink,
			(LinkTransparency::Opaque, PathReporting::Collapsed) => SegmentReporting::HiddenByCollapsedParent,
			(LinkTransparency::Opaque, PathReporting::Own) => SegmentReporting::Shown,
		};

		EntryKey {
			entrance: Some(Entrance { parent, node, reporting }),
			target,
		}
	}

	fn intern(&mut self, key: EntryKey) -> InstancePathId {
		if let Some(&id) = self.ids.get(&key) {
			return id;
		}

		let visible_path_hash = match key.entrance {
			None => empty_path_hash(),
			Some(entrance) => {
				let parent_hash = self.entries.get(entrance.parent.index()).map_or_else(empty_path_hash, |parent| parent.visible_path_hash);
				match entrance.reporting {
					SegmentReporting::Shown => extended_path_hash(parent_hash, entrance.node),
					SegmentReporting::HiddenByCollapsedParent | SegmentReporting::HiddenByTransparentLink => parent_hash,
				}
			}
		};

		let id = InstancePathId(u32::try_from(self.entries.len()).expect("fewer than 2^32 instance paths"));
		self.entries.push(Entry { key, visible_path_hash });
		self.ids.insert(key, id);
		id
	}
}

fn empty_path_hash() -> ContentHash {
	ContentHash::of(&"VisiblePath")
}

fn extended_path_hash(path_hash: ContentHash, node: NodeId) -> ContentHash {
	ContentHash::of(&(path_hash, node))
}
