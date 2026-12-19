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

#[cfg(test)]
#[test]
fn sizes_hash_the_same_on_every_pointer_width() {
	assert_eq!(ContentHash::of(&7_usize), ContentHash::of(&7_u64));
}

impl Hasher for ContentHasher {
	fn write(&mut self, bytes: &[u8]) {
		self.0.write(bytes);
	}

	fn write_u8(&mut self, integer: u8) {
		self.0.write_u8(integer);
	}

	fn write_u16(&mut self, integer: u16) {
		self.0.write_u16(integer);
	}

	fn write_u32(&mut self, integer: u32) {
		self.0.write_u32(integer);
	}

	fn write_u64(&mut self, integer: u64) {
		self.0.write_u64(integer);
	}

	fn write_usize(&mut self, integer: usize) {
		self.0.write_u64(integer as u64);
	}

	fn write_isize(&mut self, integer: isize) {
		self.0.write_i64(integer as i64);
	}

	fn finish(&self) -> u64 {
		self.0.finish()
	}
}
