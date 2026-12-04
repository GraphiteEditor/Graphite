use super::interner::Interner;
use crate::content_hash::ContentHash;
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
			TypeDescription::Generic(name) => Type::Generic(self.intern_name(name)),
			TypeDescription::Concrete(name) => Type::Concrete(self.intern_name(name)),
			TypeDescription::Function { argument, output } => Type::Function {
				argument: self.intern(*argument),
				output: self.intern(*output),
			},
			TypeDescription::Item(element) => Type::Item(self.intern(*element)),
			TypeDescription::List(element) => Type::List(self.intern(*element)),
		};
		if let Some(id) = self.types.find(&ty) {
			return id;
		}

		let content_hash = self.content_hash_of(ty);
		self.types.intern(ty, |_| content_hash)
	}

	fn intern_name(&mut self, name: String) -> NameId {
		self.names.intern(name.into(), ContentHash::of)
	}

	fn content_hash_of(&self, ty: Type) -> ContentHash {
		match ty {
			Type::Generic(name) => ContentHash::of(&("Generic", self.names.content_hash(name))),
			Type::Concrete(name) => ContentHash::of(&("Concrete", self.names.content_hash(name))),
			Type::Function { argument, output } => ContentHash::of(&("Function", self.content_hash(argument), self.content_hash(output))),
			Type::Item(element) => ContentHash::of(&("Item", self.content_hash(element))),
			Type::List(element) => ContentHash::of(&("List", self.content_hash(element))),
		}
	}

	pub(crate) fn get(&self, id: TypeId) -> Type {
		*self.types.get(id)
	}

	pub(crate) fn name(&self, id: NameId) -> &str {
		self.names.get(id)
	}

	pub(crate) fn content_hash(&self, id: TypeId) -> ContentHash {
		self.types.content_hash(id)
	}
}
