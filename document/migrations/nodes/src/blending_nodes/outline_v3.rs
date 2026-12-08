use migration_core::{Inputs, NodeInput, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Bool(bool),
	DAffine2([f64; 6]),
}

/// 'Outline' defaults to fitting gradients without a transform across the content.
#[migration("blending_nodes::effects::OutlineNode"@3 => @4)]
pub fn outline_v3(inputs: &mut Inputs) {
	for input in added_inputs() {
		inputs.push(input);
	}
}

/// Whether an unplaced gradient uses an explicit transform, and the transform itself.
fn added_inputs() -> [NodeInput; 2] {
	[literal(Tagged::Bool(false)), literal(Tagged::DAffine2([1., 0., 0., 1., 0., 0.]))]
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::decl;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(6, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&OutlineV3, &contract());
		check_undo(&OutlineV3, &contract());
	}

	#[test]
	fn keeps_the_inputs_and_adds_an_unset_placement() {
		let inputs: Vec<_> = (0..6).map(|index| literal(index as f64)).collect();

		let mut fixture = Fixture::new(&OutlineV3);
		let outline = fixture.add(decl!("blending_nodes::effects::OutlineNode"@3), inputs.clone());
		let migrated = fixture.migrate(&OutlineV3).unwrap();

		let mut expected = inputs;
		expected.extend(added_inputs());
		assert_eq!(fixture.declaration_of(&migrated, outline), Some(decl!("blending_nodes::effects::OutlineNode"@4)));
		assert_eq!(fixture.inputs(&migrated, outline), expected);
	}
}
