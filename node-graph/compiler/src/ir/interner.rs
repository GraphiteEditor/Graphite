use super::{IrIdentifierId, IrNameId, IrTypeId};
use crate::content_hash::ContentHash;
use crate::description::TypeDescription;
use crate::interner::Interner;
use crate::types::{TypeHandle, TypeKind};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IrType {
	Generic(IrNameId),
	Concrete(IrNameId),
	Function { argument: IrTypeId, output: IrTypeId },
	Item(IrTypeId),
	List(IrTypeId),
}

#[derive(Clone, Default)]
pub(crate) struct IrInterner {
	identifiers: Interner<Box<str>, IrIdentifierId>,
	names: Interner<Box<str>, IrNameId>,
	types: Interner<IrType, IrTypeId>,
	handles: FxHashMap<TypeHandle, IrTypeId>,
}

impl IrInterner {
	pub(crate) fn intern_identifier(&mut self, identifier: &str) -> IrIdentifierId {
		self.identifiers.intern(identifier.into(), ContentHash::of)
	}

	pub(crate) fn intern_name(&mut self, name: &str) -> IrNameId {
		self.names.intern(name.into(), ContentHash::of)
	}

	pub(crate) fn intern_type(&mut self, ty: IrType) -> IrTypeId {
		if let Some(id) = self.types.find(&ty) {
			return id;
		}

		let content_hash = self.content_hash_of(ty);
		self.types.intern(ty, |_| content_hash)
	}

	pub(crate) fn intern_description(&mut self, description: &TypeDescription) -> IrTypeId {
		let ty = match description {
			TypeDescription::Generic(name) => IrType::Generic(self.intern_name(name)),
			TypeDescription::Concrete(name) => IrType::Concrete(self.intern_name(name)),
			TypeDescription::Function { argument, output } => IrType::Function {
				argument: self.intern_description(argument),
				output: self.intern_description(output),
			},
			TypeDescription::Item(element) => IrType::Item(self.intern_description(element)),
			TypeDescription::List(element) => IrType::List(self.intern_description(element)),
		};
		self.intern_type(ty)
	}

	pub(crate) fn intern_handle(&mut self, handle: TypeHandle) -> IrTypeId {
		if let Some(&id) = self.handles.get(&handle) {
			return id;
		}

		let ty = match handle.kind() {
			TypeKind::Generic(name) => IrType::Generic(self.intern_name(name)),
			TypeKind::Concrete(name) => IrType::Concrete(self.intern_name(name)),
			TypeKind::Function { argument, output } => IrType::Function {
				argument: self.intern_handle(argument),
				output: self.intern_handle(output),
			},
			TypeKind::Item(element) => IrType::Item(self.intern_handle(element)),
			TypeKind::List(element) => IrType::List(self.intern_handle(element)),
		};
		let id = self.intern_type(ty);
		self.handles.insert(handle, id);
		id
	}

	pub(crate) fn function(&mut self, argument: IrTypeId, output: IrTypeId) -> IrTypeId {
		self.intern_type(IrType::Function { argument, output })
	}

	pub(crate) fn identifier(&self, id: IrIdentifierId) -> &str {
		self.identifiers.get(id)
	}

	pub(crate) fn identifier_hash(&self, id: IrIdentifierId) -> ContentHash {
		self.identifiers.content_hash(id)
	}

	pub(crate) fn name(&self, id: IrNameId) -> &str {
		self.names.get(id)
	}

	pub(crate) fn ty(&self, id: IrTypeId) -> IrType {
		*self.types.get(id)
	}

	pub(crate) fn type_hash(&self, id: IrTypeId) -> ContentHash {
		self.types.content_hash(id)
	}

	fn content_hash_of(&self, ty: IrType) -> ContentHash {
		match ty {
			IrType::Generic(name) => ContentHash::of(&("Generic", self.names.content_hash(name))),
			IrType::Concrete(name) => ContentHash::of(&("Concrete", self.names.content_hash(name))),
			IrType::Function { argument, output } => ContentHash::of(&("Function", self.type_hash(argument), self.type_hash(output))),
			IrType::Item(element) => ContentHash::of(&("Item", self.type_hash(element))),
			IrType::List(element) => ContentHash::of(&("List", self.type_hash(element))),
		}
	}
}
