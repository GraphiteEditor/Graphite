use crate::content_hash::ContentHash;
use crate::description::TypeDescription;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, Mutex, PoisonError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TypeKind {
	Generic(&'static str),
	Concrete(&'static str),
	Function { argument: TypeHandle, output: TypeHandle },
	Item(TypeHandle),
	List(TypeHandle),
}

struct InternedType {
	kind: TypeKind,
	content_hash: ContentHash,
}

#[derive(Clone, Copy)]
pub struct TypeHandle(&'static InternedType);

#[derive(Default)]
struct TypeTable {
	names: FxHashSet<&'static str>,
	types: FxHashMap<TypeKind, TypeHandle>,
}

static TYPES: LazyLock<Mutex<TypeTable>> = LazyLock::new(Mutex::default);

impl TypeTable {
	fn name(&mut self, name: &str) -> &'static str {
		if let Some(&interned) = self.names.get(name) {
			return interned;
		}
		let leaked: &'static str = Box::leak(name.into());
		self.names.insert(leaked);
		leaked
	}

	fn intern(&mut self, kind: TypeKind) -> TypeHandle {
		if let Some(&handle) = self.types.get(&kind) {
			return handle;
		}
		let content_hash = content_hash_of(kind);
		let handle = TypeHandle(Box::leak(Box::new(InternedType { kind, content_hash })));
		self.types.insert(kind, handle);
		handle
	}
}

fn content_hash_of(kind: TypeKind) -> ContentHash {
	match kind {
		TypeKind::Generic(name) => ContentHash::of(&("Generic", ContentHash::of(&name))),
		TypeKind::Concrete(name) => ContentHash::of(&("Concrete", ContentHash::of(&name))),
		TypeKind::Function { argument, output } => ContentHash::of(&("Function", argument.content_hash(), output.content_hash())),
		TypeKind::Item(element) => ContentHash::of(&("Item", element.content_hash())),
		TypeKind::List(element) => ContentHash::of(&("List", element.content_hash())),
	}
}

fn with_table<Output>(access: impl FnOnce(&mut TypeTable) -> Output) -> Output {
	access(&mut TYPES.lock().unwrap_or_else(PoisonError::into_inner))
}

impl TypeHandle {
	#[must_use]
	pub fn generic(name: &str) -> Self {
		with_table(|table| {
			let name = table.name(name);
			table.intern(TypeKind::Generic(name))
		})
	}

	#[must_use]
	pub fn concrete(name: &str) -> Self {
		with_table(|table| {
			let name = table.name(name);
			table.intern(TypeKind::Concrete(name))
		})
	}

	#[must_use]
	pub fn function(argument: Self, output: Self) -> Self {
		with_table(|table| table.intern(TypeKind::Function { argument, output }))
	}

	#[must_use]
	pub fn item(element: Self) -> Self {
		with_table(|table| table.intern(TypeKind::Item(element)))
	}

	#[must_use]
	pub fn list(element: Self) -> Self {
		with_table(|table| table.intern(TypeKind::List(element)))
	}

	#[must_use]
	pub fn from_description(description: &TypeDescription) -> Self {
		match description {
			TypeDescription::Generic(name) => Self::generic(name),
			TypeDescription::Concrete(name) => Self::concrete(name),
			TypeDescription::Function { argument, output } => Self::function(Self::from_description(argument), Self::from_description(output)),
			TypeDescription::Item(element) => Self::item(Self::from_description(element)),
			TypeDescription::List(element) => Self::list(Self::from_description(element)),
		}
	}

	#[must_use]
	pub fn kind(self) -> TypeKind {
		self.0.kind
	}

	#[must_use]
	pub fn content_hash(self) -> ContentHash {
		self.0.content_hash
	}
}

impl PartialEq for TypeHandle {
	fn eq(&self, other: &Self) -> bool {
		std::ptr::eq(self.0, other.0)
	}
}

impl Eq for TypeHandle {}

impl Hash for TypeHandle {
	fn hash<H: Hasher>(&self, state: &mut H) {
		std::ptr::hash(self.0, state);
	}
}

impl fmt::Debug for TypeHandle {
	fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self.kind() {
			TypeKind::Generic(name) | TypeKind::Concrete(name) => write!(formatter, "{name}"),
			TypeKind::Function { argument, output } => write!(formatter, "{argument:?} -> {output:?}"),
			TypeKind::Item(element) => write!(formatter, "Item<{element:?}>"),
			TypeKind::List(element) => write!(formatter, "List<{element:?}>"),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn equal_types_intern_to_the_same_handle() {
		let first = TypeHandle::list(TypeHandle::concrete("f64"));
		let second = TypeHandle::list(TypeHandle::concrete(&String::from("f64")));

		assert_eq!(first, second);
		assert!(std::ptr::eq(first.0, second.0));
	}

	#[test]
	fn a_generic_and_a_concrete_type_with_the_same_name_differ() {
		assert_ne!(TypeHandle::generic("T"), TypeHandle::concrete("T"));
		assert_ne!(TypeHandle::generic("T").content_hash(), TypeHandle::concrete("T").content_hash());
	}

	#[test]
	fn content_hashes_follow_the_structure_not_the_interning_order() {
		let function = TypeHandle::function(TypeHandle::concrete("Context"), TypeHandle::concrete("u32"));
		let expected = ContentHash::of(&(
			"Function",
			ContentHash::of(&("Concrete", ContentHash::of(&"Context"))),
			ContentHash::of(&("Concrete", ContentHash::of(&"u32"))),
		));

		assert_eq!(function.content_hash(), expected);
	}

	#[test]
	fn a_handle_resolves_to_its_kind() {
		let element = TypeHandle::concrete("Color");

		assert_eq!(TypeHandle::item(element).kind(), TypeKind::Item(element));
		assert_eq!(format!("{:?}", TypeHandle::list(element)), "List<Color>");
	}
}
