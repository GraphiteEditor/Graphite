//! A set of document stores that link to each other, compiled as one.
//!
//! Coordinate changes to this crate with `@TrueDoctor` before opening a PR.
//! The compiler runs on every graph edit, so benchmark changes as described in `node-graph/compiler/README.md`.

#![warn(clippy::pedantic)]

#[cfg(test)]
mod tests;

use graphene_compiler::ids::{DocumentId, Link};
use graphene_compiler::link::{DocumentSnapshots, LinkedNetwork, LinkedTargets};
use graphene_compiler::sink::GraphSink;
use graphene_compiler::{Snapshot, Store};
use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub struct Workspace {
	stores: FxHashMap<DocumentId, Store>,
	host: Option<DocumentId>,
}

pub struct WorkspaceSnapshot<'workspace> {
	stores: &'workspace FxHashMap<DocumentId, Store>,
	host: Option<DocumentId>,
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

	fn scope_host(&self) -> Option<DocumentId> {
		self.host
	}
}

struct RefreshedTargets<'a>(&'a FxHashMap<Link, LinkedNetwork>);

impl LinkedTargets for RefreshedTargets<'_> {
	fn linked_network(&self, link: Link) -> Option<LinkedNetwork> {
		self.0.get(&link).copied()
	}
}

impl Workspace {
	pub fn edit_document<Output>(&mut self, id: DocumentId, edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		edit(self.stores.entry(id).or_default())
	}

	pub fn remove_document(&mut self, id: DocumentId) -> Option<Store> {
		self.stores.remove(&id)
	}

	pub fn set_host(&mut self, host: Option<DocumentId>) {
		self.host = host;
	}

	#[must_use]
	pub fn refreshed(&self) -> WorkspaceSnapshot<'_> {
		WorkspaceSnapshot {
			stores: &self.stores,
			host: self.host,
		}
	}

	pub fn refresh(&mut self) -> WorkspaceSnapshot<'_> {
		let links: FxHashSet<Link> = self.stores.values().flat_map(Store::links).collect();
		let mut targets_by_document: FxHashMap<DocumentId, Vec<Link>> = FxHashMap::default();
		for link in links {
			targets_by_document.entry(link.document).or_default().push(link);
		}
		let mut refreshed_targets = FxHashMap::default();

		for id in self.refresh_order() {
			let Some(mut store) = self.stores.remove(&id) else { continue };

			let snapshot = store.snapshot(&RefreshedTargets(&refreshed_targets));
			for &link in targets_by_document.get(&id).into_iter().flatten() {
				if let Some(target) = snapshot.linked_network(link.network) {
					refreshed_targets.insert(link, target);
				}
			}
			self.stores.insert(id, store);
		}

		self.refreshed()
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
