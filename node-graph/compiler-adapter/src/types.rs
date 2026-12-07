use graph_craft::Type;
use graphene_compiler::description::TypeDescription;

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
