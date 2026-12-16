use super::fallback_v1::{FallbackTrigger, push_version_2_settings};
use migration_core::{Inputs, migration};

/// 'Catch' became 'Fallback' with its error suppressed, its alternative input now the fallback.
#[migration("graphene_core::poll::CatchNode"@1 => "graphene_core::poll::FallbackNode"@2)]
pub fn fallback_from_catch_node(inputs: &mut Inputs) {
	push_version_2_settings(inputs, FallbackTrigger::OnFailure, true);
}

#[cfg(test)]
mod tests {
	use super::super::fallback_v1::Tagged;
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(2, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&FallbackFromCatchNode, &contract());
		check_undo(&FallbackFromCatchNode, &contract());
	}

	#[test]
	fn stands_in_on_failure_with_the_error_suppressed() {
		let (content, alternative) = (literal(1.), literal(2.));

		let mut fixture = Fixture::new(&FallbackFromCatchNode);
		let node = fixture.add(decl!("graphene_core::poll::CatchNode"@1), vec![content.clone(), alternative.clone()]);
		let migrated = fixture.migrate(&FallbackFromCatchNode).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, node), Some(decl!("graphene_core::poll::FallbackNode"@2)));
		let settings = [literal(Tagged::FallbackTrigger(FallbackTrigger::OnFailure)), literal(Tagged::Bool(true))];
		assert_eq!(fixture.inputs(&migrated, node), [content, alternative, settings[0].clone(), settings[1].clone()]);
	}
}
