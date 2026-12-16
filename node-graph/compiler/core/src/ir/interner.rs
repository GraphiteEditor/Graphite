use super::IrIdentifierId;
use crate::content_hash::ContentHash;
use crate::interner::Interner;

#[derive(Clone, Default)]
pub(crate) struct IrInterner {
	identifiers: Interner<Box<str>, IrIdentifierId>,
}

impl IrInterner {
	pub(crate) fn intern_identifier(&mut self, identifier: &str) -> IrIdentifierId {
		self.identifiers.intern(identifier.into(), ContentHash::of)
	}

	pub(crate) fn identifier(&self, id: IrIdentifierId) -> &str {
		self.identifiers.get(id)
	}

	pub(crate) fn identifier_hash(&self, id: IrIdentifierId) -> ContentHash {
		self.identifiers.content_hash(id)
	}
}
