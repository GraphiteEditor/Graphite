use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variant this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	PaintMapping(PaintMapping),
}

#[derive(Serialize, Deserialize)]
enum PaintMapping {
	Plane,
}

/// 'Stroke' gained Paint Mapping after its dash offset, set to Plane to keep placing the paint in the canvas as it was.
#[migration("graphene_core::vector::StrokeNode"@1 => @2)]
pub fn stroke_v1(inputs: &mut Inputs) {
	inputs.push(literal(Tagged::PaintMapping(PaintMapping::Plane)));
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
		check_commutation(&StrokeV1, &contract());
		check_undo(&StrokeV1, &contract());
	}

	#[test]
	fn keeps_the_inputs_and_appends_the_plane_paint_mapping() {
		let inputs: Vec<_> = (0..9).map(|index| literal(index as f64)).collect();

		let mut fixture = Fixture::new(&StrokeV1);
		let stroke = fixture.add(decl!("graphene_core::vector::StrokeNode"@1), inputs.clone());
		let migrated = fixture.migrate(&StrokeV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, stroke), Some(decl!("graphene_core::vector::StrokeNode"@2)));
		assert_eq!(fixture.inputs(&migrated, stroke), [inputs, vec![literal(Tagged::PaintMapping(PaintMapping::Plane))]].concat());
	}
}
