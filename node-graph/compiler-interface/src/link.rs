use crate::content_hash::ContentHash;
use crate::ids::Link;

pub trait LinkedTargets {
	fn network_hash(&self, link: Link) -> Option<ContentHash>;
}

pub struct NoLinks;

impl LinkedTargets for NoLinks {
	fn network_hash(&self, _link: Link) -> Option<ContentHash> {
		None
	}
}
