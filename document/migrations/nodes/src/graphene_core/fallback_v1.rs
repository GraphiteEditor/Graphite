use migration_core::{Inputs, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants held by the inputs 'Fallback' gained in version 2.
#[derive(Serialize, Deserialize)]
pub(super) enum Tagged {
	FallbackTrigger(FallbackTrigger),
	Bool(bool),
}

/// Frozen mirror of the `FallbackTrigger` variants these migrations write.
#[derive(Serialize, Deserialize)]
pub(super) enum FallbackTrigger {
	WhileLoading,
	OnFailure,
}

/// Follows the content and fallback with version 2's When and Suppress Error inputs.
pub(super) fn push_version_2_settings(inputs: &mut Inputs, when: FallbackTrigger, suppress_error: bool) {
	inputs.truncate(2);
	inputs.push(literal(Tagged::FallbackTrigger(when)));
	inputs.push(literal(Tagged::Bool(suppress_error)));
}

/// 'Fallback' took over 'Placeholder' and 'Catch' with a choice of when to stand in and whether to suppress the error. It keeps standing in
/// where the content failed and showing the error, as before.
#[migration("graphene_core::poll::FallbackNode"@1 => @2)]
pub fn fallback_v1(inputs: &mut Inputs) {
	push_version_2_settings(inputs, FallbackTrigger::OnFailure, false);
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::decl;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(2, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&FallbackV1, &contract());
		check_undo(&FallbackV1, &contract());
	}

	#[test]
	fn stands_in_on_failure_and_shows_the_error() {
		let (content, fallback) = (literal(1.), literal(2.));

		let mut fixture = Fixture::new(&FallbackV1);
		let node = fixture.add(decl!("graphene_core::poll::FallbackNode"@1), vec![content.clone(), fallback.clone()]);
		let migrated = fixture.migrate(&FallbackV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, node), Some(decl!("graphene_core::poll::FallbackNode"@2)));
		let settings = [literal(Tagged::FallbackTrigger(FallbackTrigger::OnFailure)), literal(Tagged::Bool(false))];
		assert_eq!(fixture.inputs(&migrated, node), [content, fallback, settings[0].clone(), settings[1].clone()]);
	}
}
