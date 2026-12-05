use crate::content_hash::ContentHash;
use crate::ids::Link;

pub trait LinkedTargets {
	fn network_hash(&self, link: Link) -> Option<ContentHash>;
	fn free_scope_keys(&self, link: Link) -> &[String];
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
