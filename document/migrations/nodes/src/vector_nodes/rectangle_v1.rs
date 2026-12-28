use migration_core::{Inputs, migration};

const CLAMPED: u32 = 4;

/// The corner radii are now always clamped, so the Clamped option is gone.
#[migration("vector_nodes::generator_nodes::RectangleNode"@1 => @2)]
pub fn rectangle_v1(inputs: &mut Inputs) {
	inputs.remove(CLAMPED);
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(6, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&RectangleV1, &contract());
		check_undo(&RectangleV1, &contract());
	}

	#[test]
	fn loses_its_clamped_input() {
		let mut fixture = Fixture::new(&RectangleV1);
		let node = fixture.add(decl!("vector_nodes::generator_nodes::RectangleNode"@1), (0..6).map(|slot| literal(slot as f64)).collect());
		let migrated = fixture.migrate(&RectangleV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, node), Some(decl!("vector_nodes::generator_nodes::RectangleNode"@2)));
		assert_eq!(fixture.inputs(&migrated, node), [0., 1., 2., 3., 5.].map(literal));
	}
}
