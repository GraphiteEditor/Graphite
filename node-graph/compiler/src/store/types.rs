use super::interner::Interner;
use crate::description::TypeDescription;
use crate::ids::{NameId, TypeId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Type {
	Generic(NameId),
	Concrete(NameId),
	Function { argument: TypeId, output: TypeId },
	Item(TypeId),
	List(TypeId),
}

#[derive(Default)]
pub(crate) struct TypeInterner {
	names: Interner<Box<str>, NameId>,
	types: Interner<Type, TypeId>,
}

impl TypeInterner {
	pub(crate) fn intern(&mut self, description: TypeDescription) -> TypeId {
		let ty = match description {
			TypeDescription::Generic(name) => Type::Generic(self.names.intern(name.into())),
			TypeDescription::Concrete(name) => Type::Concrete(self.names.intern(name.into())),
			TypeDescription::Function { argument, output } => Type::Function {
				argument: self.intern(*argument),
				output: self.intern(*output),
			},
			TypeDescription::Item(element) => Type::Item(self.intern(*element)),
			TypeDescription::List(element) => Type::List(self.intern(*element)),
		};
		self.types.intern(ty)
	}

	pub(crate) fn get(&self, id: TypeId) -> Type {
		*self.types.get(id)
	}

	pub(crate) fn name(&self, id: NameId) -> &str {
		self.names.get(id)
	}
}
