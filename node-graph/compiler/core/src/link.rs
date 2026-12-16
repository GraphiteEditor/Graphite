use crate::Snapshot;
use crate::content_hash::ContentHash;
use crate::ids::{DocumentId, Generation, Link, StoreId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkedNetwork {
	pub hash: ContentHash,
	pub store: StoreId,
	pub rehashed_at: Generation,
}

pub trait LinkedTargets {
	fn linked_network(&self, link: Link) -> Option<LinkedNetwork>;
}

pub struct NoLinks;

impl LinkedTargets for NoLinks {
	fn linked_network(&self, _link: Link) -> Option<LinkedNetwork> {
		None
	}
}

pub trait DocumentSnapshots {
	fn snapshot(&self, document: DocumentId) -> Option<Snapshot<'_>>;

	fn scope_host(&self) -> Option<DocumentId> {
		None
	}
}

pub struct SingleDocument<'store> {
	pub id: DocumentId,
	pub snapshot: Snapshot<'store>,
}

impl DocumentSnapshots for SingleDocument<'_> {
	fn snapshot(&self, document: DocumentId) -> Option<Snapshot<'_>> {
		(document == self.id).then_some(self.snapshot)
	}
}
