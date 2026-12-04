use crate::ids::{IdentifierId, TypeId};
use crate::interner::InternedId;
use crate::ir::{IrIdentifierId, IrInterner, IrType, IrTypeId};
use crate::store::{Snapshot, Type};

#[derive(Default)]
pub(crate) struct IdTranslation {
	types: Vec<Option<IrTypeId>>,
	identifiers: Vec<Option<IrIdentifierId>>,
}

impl IdTranslation {
	pub(crate) fn ty(&mut self, id: TypeId, snapshot: &Snapshot, interner: &mut IrInterner) -> IrTypeId {
		if let Some(&Some(translated)) = self.types.get(id.index()) {
			return translated;
		}

		let ir_type = match snapshot.ty(id) {
			Type::Generic(name) => IrType::Generic(interner.intern_name(snapshot.type_name(name))),
			Type::Concrete(name) => IrType::Concrete(interner.intern_name(snapshot.type_name(name))),
			Type::Function { argument, output } => IrType::Function {
				argument: self.ty(argument, snapshot, interner),
				output: self.ty(output, snapshot, interner),
			},
			Type::Item(element) => IrType::Item(self.ty(element, snapshot, interner)),
			Type::List(element) => IrType::List(self.ty(element, snapshot, interner)),
		};

		let translated = interner.intern_type(ir_type);
		remember(&mut self.types, id.index(), translated);
		translated
	}

	pub(crate) fn identifier(&mut self, id: IdentifierId, snapshot: &Snapshot, interner: &mut IrInterner) -> IrIdentifierId {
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
