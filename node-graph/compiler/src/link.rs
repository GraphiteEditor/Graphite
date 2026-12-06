use crate::Snapshot;
use crate::ids::DocumentId;

pub use graphene_compiler_interface::link::{LinkedTargets, NoLinks};

pub trait DocumentSnapshots {
	fn snapshot(&self, document: DocumentId) -> Option<Snapshot<'_>>;

	fn host(&self) -> Option<DocumentId> {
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
