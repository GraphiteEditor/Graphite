use core_types::NodeIOTypes;
use graph_craft::Type;
use graph_craft::TypeDescriptor;
use graph_craft::document::value::TaggedValue;
use graphene_compiler::types::{TypeHandle, TypeKind};
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::mem::Discriminant;
use std::sync::{LazyLock, Mutex, PoisonError};

#[must_use]
pub fn type_handle(ty: &Type) -> TypeHandle {
	match ty {
		Type::Generic(name) => TypeHandle::generic(name),
		Type::Concrete(descriptor) => TypeHandle::concrete(&descriptor.name),
		Type::Fn(argument, output) => TypeHandle::function(type_handle(argument), type_handle(output)),
		Type::Item(element) => TypeHandle::item(type_handle(element)),
		Type::List(element) => TypeHandle::list(type_handle(element)),
	}
}

pub(crate) fn value_type(value: &TaggedValue) -> TypeHandle {
	static TYPES_BY_VARIANT: LazyLock<Mutex<FxHashMap<Discriminant<TaggedValue>, TypeHandle>>> = LazyLock::new(Mutex::default);

	if matches!(value, TaggedValue::TypeDefault(_) | TaggedValue::GraphUi(_)) {
		return type_handle(&value.ty());
	}

	let variant = std::mem::discriminant(value);
	let mut types_by_variant = TYPES_BY_VARIANT.lock().unwrap_or_else(PoisonError::into_inner);
	*types_by_variant.entry(variant).or_insert_with(|| type_handle(&value.ty()))
}

/// Turns compiled types back into runtime types, keeping the type IDs of the concrete types the registry knows.
#[derive(Default)]
pub struct RuntimeTypes {
	concrete: FxHashMap<Cow<'static, str>, TypeDescriptor>,
}

impl RuntimeTypes {
	pub fn new<'a>(signatures: impl IntoIterator<Item = &'a NodeIOTypes>) -> Self {
		let mut types = Self::default();
		for signature in signatures {
			for ty in std::iter::once(&signature.call_argument).chain(&signature.inputs).chain(std::iter::once(&signature.return_value)) {
				types.collect_concrete(ty);
			}
		}
		types
	}

	fn collect_concrete(&mut self, ty: &Type) {
		match ty {
			Type::Generic(_) => {}
			Type::Concrete(descriptor) => {
				self.concrete.entry(descriptor.name.clone()).or_insert_with(|| descriptor.clone());
			}
			Type::Fn(argument, output) => {
				self.collect_concrete(argument);
				self.collect_concrete(output);
			}
			Type::Item(element) | Type::List(element) => self.collect_concrete(element),
		}
	}

	#[must_use]
	pub fn runtime_type(&self, ty: TypeHandle) -> Type {
		match ty.kind() {
			TypeKind::Generic(name) => Type::Generic(Cow::Borrowed(name)),
			TypeKind::Concrete(name) => Type::Concrete(self.descriptor(name)),
			TypeKind::Function { argument, output } => Type::Fn(Box::new(self.runtime_type(argument)), Box::new(self.runtime_type(output))),
			TypeKind::Item(element) => Type::Item(Box::new(self.runtime_type(element))),
			TypeKind::List(element) => Type::List(Box::new(self.runtime_type(element))),
		}
	}

	fn descriptor(&self, name: &'static str) -> TypeDescriptor {
		self.concrete.get(name).cloned().unwrap_or(TypeDescriptor {
			id: None,
			name: Cow::Borrowed(name),
			size: 0,
			align: 0,
		})
	}
}
