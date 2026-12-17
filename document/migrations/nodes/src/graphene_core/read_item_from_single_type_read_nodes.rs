//! The single-type Read nodes became 'Read Item', whose Output Type is chosen to read the type the old node did.

use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants these migrations write.
#[derive(Serialize, Deserialize)]
enum Tagged {
	None,
	Number(f64),
	String(String),
	Color(Color),
	TypeDefault(Type),
}

#[derive(Serialize, Deserialize)]
struct Color {
	red: f32,
	green: f32,
	blue: f32,
	alpha: f32,
	linear: bool,
}

/// Frozen mirror of the `Type` an `Item` of a type with no `TaggedValue` variant of its own stores as its type default.
#[derive(Serialize, Deserialize)]
enum Type {
	Concrete(TypeDescriptor),
	Item(Box<Type>),
}

#[derive(Serialize, Deserialize)]
struct TypeDescriptor {
	name: String,
}

/// The type default of an `Item` of the type with the Rust type name `name`.
fn item_type_default(name: &str) -> Tagged {
	Tagged::TypeDefault(Type::Item(Box::new(Type::Concrete(TypeDescriptor { name: name.to_string() }))))
}

/// Gives the node its unit primary input and the Output Type, replacing the placeholder input some old nodes held.
fn read_item_as(inputs: &mut Inputs, output_type: Tagged) {
	inputs.truncate(0);
	inputs.push(literal(Tagged::None));
	inputs.push(literal(output_type));
}

#[migration("graphene_core::vector::ReadGraphicNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_graphic_node(inputs: &mut Inputs) {
	read_item_as(inputs, item_type_default("graphic_types::graphic::Graphic"));
}

#[migration("graphene_core::vector::ReadVectorNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_vector_node(inputs: &mut Inputs) {
	read_item_as(inputs, item_type_default("vector_types::vector::vector_types::Vector"));
}

#[migration("graphene_core::vector::ReadRasterNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_raster_node(inputs: &mut Inputs) {
	read_item_as(inputs, item_type_default("raster_types::raster_types::Raster<raster_types::raster_types::gpu::GPU>"));
}

#[migration("graphene_core::vector::ReadColorNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_color_node(inputs: &mut Inputs) {
	let transparent = Color {
		red: 0.,
		green: 0.,
		blue: 0.,
		alpha: 0.,
		linear: true,
	};
	read_item_as(inputs, Tagged::Color(transparent));
}

#[migration("graphene_core::vector::ReadGradientNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_gradient_node(inputs: &mut Inputs) {
	read_item_as(inputs, item_type_default("vector_types::gradient::Gradient"));
}

#[migration("graphene_core::context::ReadNumberNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_number_node(inputs: &mut Inputs) {
	read_item_as(inputs, Tagged::Number(0.));
}

#[migration("text_nodes::ReadStringNode"@1 => "graphene_core::context::ReadItemNode"@2)]
pub fn read_item_from_read_string_node(inputs: &mut Inputs) {
	read_item_as(inputs, Tagged::String(String::new()));
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{NodeMigration, decl};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const MIGRATIONS: [&dyn NodeMigration; 7] = [
		&ReadItemFromReadGraphicNode,
		&ReadItemFromReadVectorNode,
		&ReadItemFromReadRasterNode,
		&ReadItemFromReadColorNode,
		&ReadItemFromReadGradientNode,
		&ReadItemFromReadNumberNode,
		&ReadItemFromReadStringNode,
	];

	fn contract() -> SourceContract {
		SourceContract::new(0, |_, _| literal(Tagged::None))
	}

	#[test]
	fn rewrites_history() {
		for migration in MIGRATIONS {
			check_commutation(migration, &contract());
			check_undo(migration, &contract());
		}
	}

	#[test]
	fn reads_the_type_the_old_node_did() {
		let mut fixture = Fixture::new(&ReadItemFromReadNumberNode);
		let read_number = fixture.add(decl!("graphene_core::context::ReadNumberNode"@1), Vec::new());
		let migrated = fixture.migrate(&ReadItemFromReadNumberNode).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, read_number), Some(decl!("graphene_core::context::ReadItemNode"@2)));
		assert_eq!(fixture.inputs(&migrated, read_number), [literal(Tagged::None), literal(Tagged::Number(0.))]);
	}

	#[test]
	fn replaces_a_placeholder_input() {
		let mut fixture = Fixture::new(&ReadItemFromReadVectorNode);
		let read_vector = fixture.add(decl!("graphene_core::vector::ReadVectorNode"@1), vec![literal(Tagged::None)]);
		let migrated = fixture.migrate(&ReadItemFromReadVectorNode).unwrap();

		let vector = item_type_default("vector_types::vector::vector_types::Vector");
		assert_eq!(fixture.inputs(&migrated, read_vector), [literal(Tagged::None), literal(vector)]);
	}
}
