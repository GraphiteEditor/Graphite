#![warn(clippy::pedantic)]

#[cfg(test)]
mod tests;

use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::ids::{DocumentId, Link};
use graphene_compiler::link::LinkedHashes;
use graphene_compiler::{Snapshot, Store};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub struct Workspace {
	stores: FxHashMap<DocumentId, Store>,
	observed_target_hashes: FxHashMap<(DocumentId, Link), Option<ContentHash>>,
}

pub struct WorkspaceSnapshot<'workspace> {
	stores: &'workspace FxHashMap<DocumentId, Store>,
}

impl WorkspaceSnapshot<'_> {
	#[must_use]
	pub fn document(&self, id: DocumentId) -> Option<Snapshot<'_>> {
		self.stores.get(&id)?.current_snapshot()
	}
}

struct RefreshedTargets<'a>(&'a FxHashMap<Link, ContentHash>);

impl LinkedHashes for RefreshedTargets<'_> {
	fn network_hash(&self, link: Link) -> Option<ContentHash> {
		self.0.get(&link).copied()
	}
}

impl Workspace {
	pub fn document_mut(&mut self, id: DocumentId) -> &mut Store {
		self.stores.entry(id).or_default()
	}

	pub fn remove_document(&mut self, id: DocumentId) {
		self.stores.remove(&id);
		self.observed_target_hashes.retain(|&(linking, _), _| linking != id);
	}

	pub fn refresh(&mut self) -> WorkspaceSnapshot<'_> {
		let targets: FxHashSet<Link> = self.stores.values().flat_map(Store::links).collect();
		let mut target_hashes = FxHashMap::default();

		for id in self.refresh_order() {
			let Some(mut store) = self.stores.remove(&id) else { continue };
			self.notify_changed_targets(id, &mut store, &target_hashes);

			let snapshot = store.snapshot(&RefreshedTargets(&target_hashes));
			for &link in targets.iter().filter(|link| link.document == id) {
				if let Some(hash) = snapshot.network_hash(link.network) {
					target_hashes.insert(link, hash);
				}
			}
			self.stores.insert(id, store);
		}

		WorkspaceSnapshot { stores: &self.stores }
	}

	fn notify_changed_targets(&mut self, id: DocumentId, store: &mut Store, target_hashes: &FxHashMap<Link, ContentHash>) {
		let links: FxHashSet<Link> = store.links().collect();
		self.observed_target_hashes.retain(|&(linking, link), _| linking != id || links.contains(&link));

		for link in links {
			let current = target_hashes.get(&link).copied();
			let observed = self.observed_target_hashes.insert((id, link), current);
			if observed != Some(current) {
				store.link_target_changed(link);
			}
		}
	}

	fn refresh_order(&self) -> Vec<DocumentId> {
		let mut order = Vec::with_capacity(self.stores.len());
		let mut visited = FxHashSet::default();
		for &id in self.stores.keys() {
			self.visit_links_first(id, &mut visited, &mut order);
		}
		order
	}

	fn visit_links_first(&self, id: DocumentId, visited: &mut FxHashSet<DocumentId>, order: &mut Vec<DocumentId>) {
		if !visited.insert(id) {
			return;
		}
		let Some(store) = self.stores.get(&id) else { return };

		for link in store.links() {
			self.visit_links_first(link.document, visited, order);
		}
		order.push(id);
	}
}
