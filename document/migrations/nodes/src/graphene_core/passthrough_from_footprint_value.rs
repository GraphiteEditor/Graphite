use migration_core::{Inputs, migration};

/// 'Footprint Value' is gone with the footprint input of 'Rasterize', whose migration takes over the inputs of one feeding it. One read
/// elsewhere passes on its empty primary input instead, since nothing else takes a footprint.
#[migration("math_nodes::FootprintValueNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_footprint_value(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(3, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&PassthroughFromFootprintValue, &contract());
		check_undo(&PassthroughFromFootprintValue, &contract());
	}

	#[test]
	fn keeps_the_primary_input_and_drops_the_transform_and_resolution() {
		let (primary, transform, resolution) = (literal(()), literal(1.), literal(2.));

		let mut fixture = Fixture::new(&PassthroughFromFootprintValue);
		let footprint_value = fixture.add(decl!("math_nodes::FootprintValueNode"@1), vec![primary.clone(), transform, resolution]);
		let migrated = fixture.migrate(&PassthroughFromFootprintValue).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, footprint_value), Some(decl!("graphene_core::ops::PassthroughNode"@2)));
		assert_eq!(fixture.inputs(&migrated, footprint_value), [primary]);
	}
}
