use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	Integer(i64),
}

/// 'Outer Glow' gained Jitter, Noise, and a seed before its contour, set to none to keep the glow smooth.
#[migration("blending_nodes::effects::OuterGlowNode"@2 => @3)]
pub fn outer_glow_v2(inputs: &mut Inputs) {
	inputs.insert(7, literal(Tagged::Number(0.)));
	inputs.insert(8, literal(Tagged::Number(0.)));
	inputs.insert(9, literal(Tagged::Integer(0)));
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
		check_commutation(&OuterGlowV2, &contract());
		check_undo(&OuterGlowV2, &contract());
	}

	#[test]
	fn keeps_the_inputs_and_adds_no_noise_or_jitter() {
		let inputs: Vec<_> = (0..8).map(|index| literal(index as f64)).collect();

		let mut fixture = Fixture::new(&OuterGlowV2);
		let outer_glow = fixture.add(decl!("blending_nodes::effects::OuterGlowNode"@2), inputs.clone());
		let migrated = fixture.migrate(&OuterGlowV2).unwrap();

		let mut expected = inputs;
		expected.splice(7..7, [literal(Tagged::Number(0.)), literal(Tagged::Number(0.)), literal(Tagged::Integer(0))]);
		assert_eq!(fixture.declaration_of(&migrated, outer_glow), Some(decl!("blending_nodes::effects::OuterGlowNode"@3)));
		assert_eq!(fixture.inputs(&migrated, outer_glow), expected);
	}
}
