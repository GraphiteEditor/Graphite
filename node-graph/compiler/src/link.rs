use crate::content_hash::ContentHash;
use crate::ids::Link;

pub trait LinkedHashes {
	fn network_hash(&self, link: Link) -> Option<ContentHash>;
}

pub struct NoLinks;

impl LinkedHashes for NoLinks {
	fn network_hash(&self, _link: Link) -> Option<ContentHash> {
		None
	}
}
