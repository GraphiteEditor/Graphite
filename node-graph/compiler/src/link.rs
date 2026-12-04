use crate::Snapshot;
use crate::content_hash::ContentHash;
use crate::ids::{DocumentId, Link};

pub trait LinkedTargets {
	fn network_hash(&self, link: Link) -> Option<ContentHash>;
	fn free_scope_keys(&self, link: Link) -> &[String];
}

pub trait DocumentSnapshots {
	fn snapshot(&self, document: DocumentId) -> Option<Snapshot<'_>>;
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

pub struct NoLinks;

impl LinkedTargets for NoLinks {
	fn network_hash(&self, _link: Link) -> Option<ContentHash> {
		None
	}

	fn free_scope_keys(&self, _link: Link) -> &[String] {
		&[]
	}
}
