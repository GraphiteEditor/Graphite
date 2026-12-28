use migration_core::{Inputs, MigrationError, Node, Target, decl, literal_of, migration};
use serde::{Deserialize, Serialize};

const FULLY_FLATTEN: u32 = 1;

/// Frozen mirror of the `TaggedValue` variant this migration reads.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Bool(bool),
}

/// 'Ungroup' split by its Fully Flatten option: with it on, it becomes 'Flatten Graphic', and otherwise it stays as 'Ungroup'.
/// A wired option can't be read before it runs, so it takes the option's default of off.
#[migration("graphic_nodes::graphic::UngroupNode"@2 => @3)]
pub fn ungroup_v2(node: &Node, inputs: &mut Inputs, target: &mut Target) -> Result<(), MigrationError> {
	let Some(fully_flatten) = node.inputs().get(FULLY_FLATTEN as usize) else {
		return Err(MigrationError::invariant("Ungroup has a Fully Flatten input"));
	};

	if let Some(Tagged::Bool(true)) = literal_of::<Tagged>(&fully_flatten.input) {
		target.set(decl!("graphic_nodes::graphic::FlattenGraphicNode"@2));
	}
	inputs.remove(FULLY_FLATTEN);

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{NodeInput, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		// Only the content can read another 'Ungroup', since the option doesn't take its graphics
		SourceContract {
			reads_own_output: |slot| slot == 0,
			..SourceContract::new(2, |random, slot| match slot as u32 {
				FULLY_FLATTEN => literal(Tagged::Bool(random.below(2) == 0)),
				_ => literal(random.below(10) as f64),
			})
		}
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&UngroupV2, &contract());
		check_undo(&UngroupV2, &contract());
	}

	#[test]
	fn the_option_picks_the_node() {
		let content = literal(1.);
		let (ungroup, flatten_graphic) = (decl!("graphic_nodes::graphic::UngroupNode"@3), decl!("graphic_nodes::graphic::FlattenGraphicNode"@2));

		for (fully_flatten, expected) in [
			(literal(Tagged::Bool(false)), ungroup),
			(literal(Tagged::Bool(true)), flatten_graphic),
			(NodeInput::Import { index: 0 }, ungroup),
		] {
			let mut fixture = Fixture::new(&UngroupV2);
			let node = fixture.add(decl!("graphic_nodes::graphic::UngroupNode"@2), vec![content.clone(), fully_flatten]);
			let migrated = fixture.migrate(&UngroupV2).unwrap();

			assert_eq!(fixture.declaration_of(&migrated, node), Some(expected));
			assert_eq!(fixture.inputs(&migrated, node), [content.clone()]);
		}
	}
}
