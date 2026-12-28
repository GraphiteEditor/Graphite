use migration_core::{Target, decl, migration};

/// Every old 'Flatten Graphic' becomes the 'Ungroup' it was renamed to, whose own migration then splits the two by the Fully Flatten option.
/// Version 2 is where that leads the ones with the option on.
#[migration("graphic_nodes::graphic::FlattenGraphicNode"@1 => @2)]
pub fn flatten_graphic_v1(target: &mut Target) {
	target.set(decl!("graphic_nodes::graphic::UngroupNode"@2));
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::literal;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(2, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&FlattenGraphicV1, &contract());
		check_undo(&FlattenGraphicV1, &contract());
	}

	#[test]
	fn becomes_ungroup_with_its_inputs() {
		let inputs = [literal(1.), literal(2.)];

		let mut fixture = Fixture::new(&FlattenGraphicV1);
		let node = fixture.add(decl!("graphic_nodes::graphic::FlattenGraphicNode"@1), inputs.to_vec());
		let migrated = fixture.migrate(&FlattenGraphicV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, node), Some(decl!("graphic_nodes::graphic::UngroupNode"@2)));
		assert_eq!(fixture.inputs(&migrated, node), inputs);
	}
}
