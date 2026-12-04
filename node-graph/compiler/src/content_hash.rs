use siphasher::sip128::{Hasher128, SipHasher13};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContentHash(pub [u64; 2]);

impl ContentHash {
	#[must_use]
	pub fn of(content: &impl Hash) -> Self {
		let mut hasher = ContentHasher::default();
		content.hash(&mut hasher);
		hasher.finish_content()
	}
}

#[derive(Default)]
pub struct ContentHasher(SipHasher13);

impl ContentHasher {
	#[must_use]
	pub fn finish_content(&self) -> ContentHash {
		let hash = self.0.finish128();
		ContentHash([hash.h1, hash.h2])
	}
}

impl Hasher for ContentHasher {
	fn write(&mut self, bytes: &[u8]) {
		self.0.write(bytes);
	}

	fn finish(&self) -> u64 {
		self.0.finish()
	}
}
