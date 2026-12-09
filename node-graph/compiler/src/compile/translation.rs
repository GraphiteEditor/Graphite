use crate::ids::IdentifierId;
use crate::interner::InternedId;
use crate::ir::{IrIdentifierId, IrInterner};
use crate::store::Snapshot;

#[derive(Default)]
pub(crate) struct IdTranslation {
	identifiers: Vec<Option<IrIdentifierId>>,
}

impl IdTranslation {
	pub(crate) fn identifier(&mut self, id: IdentifierId, snapshot: Snapshot, interner: &mut IrInterner) -> IrIdentifierId {
		if let Some(&Some(translated)) = self.identifiers.get(id.index()) {
			return translated;
		}

		let translated = interner.intern_identifier(snapshot.identifier(id));
		remember(&mut self.identifiers, id.index(), translated);
		translated
	}
}

fn remember<Id: Copy>(table: &mut Vec<Option<Id>>, index: usize, translated: Id) {
	if table.len() <= index {
		table.resize(index + 1, None);
	}
	table[index] = Some(translated);
}
