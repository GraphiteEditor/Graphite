use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	Integer(i64),
}

/// 'Inner Glow' gained Jitter, Noise, and a seed before its contour, set to none to keep the glow smooth.
#[migration("blending_nodes::effects::InnerGlowNode"@2 => @3)]
pub fn inner_glow_v2(inputs: &mut Inputs) {
	inputs.insert(8, literal(Tagged::Number(0.)));
	inputs.insert(9, literal(Tagged::Number(0.)));
	inputs.insert(10, literal(Tagged::Integer(0)));
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::decl;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(9, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&InnerGlowV2, &contract());
		check_undo(&InnerGlowV2, &contract());
	}

	#[test]
	fn keeps_the_inputs_and_adds_no_noise_or_jitter() {
		let inputs: Vec<_> = (0..9).map(|index| literal(index as f64)).collect();

		let mut fixture = Fixture::new(&InnerGlowV2);
		let inner_glow = fixture.add(decl!("blending_nodes::effects::InnerGlowNode"@2), inputs.clone());
		let migrated = fixture.migrate(&InnerGlowV2).unwrap();

		let mut expected = inputs;
		expected.splice(8..8, [literal(Tagged::Number(0.)), literal(Tagged::Number(0.)), literal(Tagged::Integer(0))]);
		assert_eq!(fixture.declaration_of(&migrated, inner_glow), Some(decl!("blending_nodes::effects::InnerGlowNode"@3)));
		assert_eq!(fixture.inputs(&migrated, inner_glow), expected);
	}
}
