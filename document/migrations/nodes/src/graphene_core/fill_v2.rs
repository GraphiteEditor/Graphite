use migration_core::{Inputs, NodeInput, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	GradientModel(GradientModel),
	GradientDirection(GradientDirection),
}

#[derive(Serialize, Deserialize)]
enum GradientModel {
	Standard,
}

#[derive(Serialize, Deserialize)]
enum GradientDirection {
	Along,
}

/// 'Fill' gained the model and direction it gives the gradient it paints, set to the Standard model and the Along direction a gradient without them already has.
#[migration("graphene_core::vector::FillNode"@2 => @3)]
pub fn fill_v2(inputs: &mut Inputs) {
	for input in added_inputs() {
		inputs.push(input);
	}
}

/// The model and the direction.
fn added_inputs() -> [NodeInput; 2] {
	[literal(Tagged::GradientModel(GradientModel::Standard)), literal(Tagged::GradientDirection(GradientDirection::Along))]
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::decl;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(8, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&FillV2, &contract());
		check_undo(&FillV2, &contract());
	}

	#[test]
	fn keeps_the_inputs_and_adds_the_default_model_and_direction() {
		let inputs: Vec<_> = (0..8).map(|index| literal(index as f64)).collect();

		let mut fixture = Fixture::new(&FillV2);
		let fill = fixture.add(decl!("graphene_core::vector::FillNode"@2), inputs.clone());
		let migrated = fixture.migrate(&FillV2).unwrap();

		let mut expected = inputs;
		expected.extend(added_inputs());
		assert_eq!(fixture.declaration_of(&migrated, fill), Some(decl!("graphene_core::vector::FillNode"@3)));
		assert_eq!(fixture.inputs(&migrated, fill), expected);
	}
}
