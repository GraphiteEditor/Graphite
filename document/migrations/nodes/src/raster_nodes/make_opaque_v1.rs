use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variant this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
}

/// 'Make Opaque' gained a Strength percentage, set to 100% to keep making the content fully opaque.
#[migration("raster_nodes::adjustments::MakeOpaqueNode"@1 => @2)]
pub fn make_opaque_v1(inputs: &mut Inputs) {
	inputs.push(literal(Tagged::Number(100.)));
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::decl;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(1, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&MakeOpaqueV1, &contract());
		check_undo(&MakeOpaqueV1, &contract());
	}

	#[test]
	fn keeps_the_content_and_adds_full_strength() {
		let content = literal(1.);

		let mut fixture = Fixture::new(&MakeOpaqueV1);
		let make_opaque = fixture.add(decl!("raster_nodes::adjustments::MakeOpaqueNode"@1), vec![content.clone()]);
		let migrated = fixture.migrate(&MakeOpaqueV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, make_opaque), Some(decl!("raster_nodes::adjustments::MakeOpaqueNode"@2)));
		assert_eq!(fixture.inputs(&migrated, make_opaque), [content, literal(Tagged::Number(100.))]);
	}
}
