#![warn(clippy::pedantic)]

#[cfg(test)]
mod tests;

use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::ids::{DocumentId, Link};
use graphene_compiler::link::{DocumentSnapshots, LinkedTargets};
use graphene_compiler::sink::GraphSink;
use graphene_compiler::{Snapshot, Store};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub struct Workspace {
	stores: FxHashMap<DocumentId, Store>,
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

impl DocumentSnapshots for WorkspaceSnapshot<'_> {
	fn snapshot(&self, document: DocumentId) -> Option<Snapshot<'_>> {
		self.document(document)
	}
}

struct RefreshedTarget {
	hash: ContentHash,
	free_scope_keys: Vec<String>,
}

struct RefreshedTargets<'a>(&'a FxHashMap<Link, RefreshedTarget>);

impl LinkedTargets for RefreshedTargets<'_> {
	fn network_hash(&self, link: Link) -> Option<ContentHash> {
		self.0.get(&link).map(|target| target.hash)
	}

	fn free_scope_keys(&self, link: Link) -> &[String] {
		self.0.get(&link).map_or(&[], |target| target.free_scope_keys.as_slice())
	}
}

impl Workspace {
	pub fn edit_document<Output>(&mut self, id: DocumentId, edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		edit(self.stores.entry(id).or_default())
	}

	pub fn remove_document(&mut self, id: DocumentId) {
		self.stores.remove(&id);
	}

	pub fn refresh(&mut self) -> WorkspaceSnapshot<'_> {
		let targets: FxHashSet<Link> = self.stores.values().flat_map(Store::links).collect();
		let mut refreshed_targets = FxHashMap::default();

		for id in self.refresh_order() {
			let Some(mut store) = self.stores.remove(&id) else { continue };

			let snapshot = store.snapshot(&RefreshedTargets(&refreshed_targets));
			for &link in targets.iter().filter(|link| link.document == id) {
				if let Some(hash) = snapshot.network_hash(link.network) {
					let free_scope_keys = snapshot.free_scope_key_names(link.network);
					refreshed_targets.insert(link, RefreshedTarget { hash, free_scope_keys });
				}
			}
			self.stores.insert(id, store);
		}

		WorkspaceSnapshot { stores: &self.stores }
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
