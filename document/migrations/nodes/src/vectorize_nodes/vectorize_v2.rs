use migration_core::{Inputs, NodeInput, encode, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	Bool(bool),
	TypeDefault(Type),
}

/// Frozen mirror of the `Type` an empty list stores.
#[derive(Serialize, Deserialize)]
enum Type {
	Concrete(TypeDescriptor),
	List(Box<Type>),
}

#[derive(Serialize, Deserialize)]
struct TypeDescriptor {
	name: String,
}

/// 'Vectorize' gained, after its memory limits, gradients, a palette with its kept colors and vividness, planar cells with their
/// least area and smoothness, and a detail map with its range, each set as the node's definition gives it so a trace stays as it was.
/// They go before its runtime and source inputs, which stay last.
#[migration("vectorize_nodes::VectorizeNode"@2 => @3)]
pub fn vectorize_v2(inputs: &mut Inputs) {
	for (index, input) in (EXCEED_BROWSER_LIMIT + 1..).zip([
		// Gradients
		literal(Tagged::Bool(true)),
		// Colors, none for no palette
		literal(Tagged::Number(0.)),
		// Keep Colors
		empty_list("core_types::color::color_types::Color", false),
		// Vividness
		literal(Tagged::Number(2.)),
		// Planar
		literal(Tagged::Bool(false)),
		// Min Area
		literal(Tagged::Number(0.)),
		// Smoothness
		literal(Tagged::Number(0.)),
		// Detail Map, exposed for wiring
		empty_list("raster_types::raster_types::Image", true),
		// Detail Map Range
		literal(Tagged::Number(4.)),
	]) {
		inputs.insert(index, input);
	}
}

/// The last input of the stored version before its runtime and source.
const EXCEED_BROWSER_LIMIT: u32 = 10;

/// An input holding an empty list of the type named, with nothing connected.
fn empty_list(name: &str, exposed: bool) -> NodeInput {
	let empty = Tagged::TypeDefault(Type::List(Box::new(Type::Concrete(TypeDescriptor { name: name.to_string() }))));
	NodeInput::Value { value: encode(&empty), exposed }
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::decl;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(13, |random, slot| match slot {
			11 => NodeInput::Scope("runtime".into()),
			12 => NodeInput::Reflection,
			_ => literal(random.below(10) as f64),
		})
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&VectorizeV2, &contract());
		check_undo(&VectorizeV2, &contract());
	}

	#[test]
	fn keeps_the_inputs_and_puts_the_new_ones_at_their_defaults_before_the_runtime() {
		let mut inputs: Vec<_> = (0..11).map(|index| literal(index as f64)).collect();
		inputs.extend([NodeInput::Scope("runtime".into()), NodeInput::Reflection]);

		let mut fixture = Fixture::new(&VectorizeV2);
		let vectorize = fixture.add(decl!("vectorize_nodes::VectorizeNode"@2), inputs.clone());
		let migrated = fixture.migrate(&VectorizeV2).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, vectorize), Some(decl!("vectorize_nodes::VectorizeNode"@3)));
		let after = fixture.inputs(&migrated, vectorize);
		assert_eq!(after.len(), 22);
		assert_eq!(after[..11], inputs[..11], "the stored inputs keep their places");
		assert_eq!(after[11], literal(Tagged::Bool(true)), "gradients stay on");
		assert_eq!(after[12], literal(Tagged::Number(0.)), "no palette");
		assert!(matches!(after[18], NodeInput::Value { exposed: true, .. }), "the detail map is exposed");
		assert_eq!(after[20..], inputs[11..], "the runtime and source stay last");
	}
}
