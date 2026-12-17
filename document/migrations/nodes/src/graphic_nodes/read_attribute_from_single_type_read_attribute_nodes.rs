//! The single-type Read Attribute nodes became 'Read Attribute', whose Output Type is chosen to read the type the old node did.
//! Their content and name inputs keep their places, ahead of the Output Type.

use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants these migrations write.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	Bool(bool),
	String(String),
	DAffine2([f64; 6]),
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

#[migration("graphic_nodes::graphic::ReadAttributeVectorNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_vector_node(inputs: &mut Inputs) {
	inputs.push(literal(item_type_default("vector_types::vector::vector_types::Vector")));
}

#[migration("graphic_nodes::graphic::ReadAttributeNumberNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_number_node(inputs: &mut Inputs) {
	inputs.push(literal(Tagged::Number(0.)));
}

#[migration("graphic_nodes::graphic::ReadAttributeBoolNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_bool_node(inputs: &mut Inputs) {
	inputs.push(literal(Tagged::Bool(false)));
}

#[migration("graphic_nodes::graphic::ReadAttributeStringNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_string_node(inputs: &mut Inputs) {
	inputs.push(literal(Tagged::String(String::new())));
}

#[migration("graphic_nodes::graphic::ReadAttributeTransformNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_transform_node(inputs: &mut Inputs) {
	inputs.push(literal(Tagged::DAffine2([1., 0., 0., 1., 0., 0.])));
}

#[migration("graphic_nodes::graphic::ReadAttributeColorNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_color_node(inputs: &mut Inputs) {
	let transparent = Color {
		red: 0.,
		green: 0.,
		blue: 0.,
		alpha: 0.,
		linear: true,
	};
	inputs.push(literal(Tagged::Color(transparent)));
}

#[migration("graphic_nodes::graphic::ReadAttributeGradientStopsNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_gradient_stops_node(inputs: &mut Inputs) {
	inputs.push(literal(item_type_default("vector_types::gradient::Gradient")));
}

#[migration("graphic_nodes::graphic::ReadAttributeArtboardNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_artboard_node(inputs: &mut Inputs) {
	inputs.push(literal(item_type_default("graphic_types::artboard::Artboard")));
}

#[migration("graphic_nodes::graphic::ReadAttributeRasterNode"@1 => "graphic_nodes::graphic::ReadAttributeNode"@2)]
pub fn read_attribute_from_read_attribute_raster_node(inputs: &mut Inputs) {
	inputs.push(literal(item_type_default("raster_types::raster_types::Raster<raster_types::raster_types::gpu::GPU>")));
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{NodeMigration, decl};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const MIGRATIONS: [&dyn NodeMigration; 9] = [
		&ReadAttributeFromReadAttributeVectorNode,
		&ReadAttributeFromReadAttributeNumberNode,
		&ReadAttributeFromReadAttributeBoolNode,
		&ReadAttributeFromReadAttributeStringNode,
		&ReadAttributeFromReadAttributeTransformNode,
		&ReadAttributeFromReadAttributeColorNode,
		&ReadAttributeFromReadAttributeGradientStopsNode,
		&ReadAttributeFromReadAttributeArtboardNode,
		&ReadAttributeFromReadAttributeRasterNode,
	];

	fn contract() -> SourceContract {
		SourceContract::new(2, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		for migration in MIGRATIONS {
			check_commutation(migration, &contract());
			check_undo(migration, &contract());
		}
	}

	#[test]
	fn keeps_the_content_and_name_and_reads_the_type_the_old_node_did() {
		let (content, name) = (literal(1.), literal("weight".to_string()));

		let mut fixture = Fixture::new(&ReadAttributeFromReadAttributeNumberNode);
		let read_attribute = fixture.add(decl!("graphic_nodes::graphic::ReadAttributeNumberNode"@1), vec![content.clone(), name.clone()]);
		let migrated = fixture.migrate(&ReadAttributeFromReadAttributeNumberNode).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, read_attribute), Some(decl!("graphic_nodes::graphic::ReadAttributeNode"@2)));
		assert_eq!(fixture.inputs(&migrated, read_attribute), [content, name, literal(Tagged::Number(0.))]);
	}
}
