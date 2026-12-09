use core_types::NodeIOTypes;
use graph_craft::Type;
use graph_craft::TypeDescriptor;
use graphene_compiler::description::TypeDescription;
use graphene_compiler::types::{TypeHandle, TypeKind};
use rustc_hash::FxHashMap;
use std::borrow::Cow;

#[must_use]
pub fn type_description(ty: &Type) -> TypeDescription {
	match ty {
		Type::Generic(name) => TypeDescription::Generic(name.to_string()),
		Type::Concrete(descriptor) => TypeDescription::Concrete(descriptor.name.to_string()),
		Type::Fn(argument, output) => TypeDescription::Function {
			argument: Box::new(type_description(argument)),
			output: Box::new(type_description(output)),
		},
		Type::Item(element) => TypeDescription::Item(Box::new(type_description(element))),
		Type::List(element) => TypeDescription::List(Box::new(type_description(element))),
	}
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
