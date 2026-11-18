use super::fallback_v1::{FallbackTrigger, push_version_2_settings};
use migration_core::{Inputs, migration};

/// 'Placeholder' became 'Fallback' set to stand in while the content loads, its placeholder input now the fallback.
#[migration("graphene_core::poll::PlaceholderNode"@1 => "graphene_core::poll::FallbackNode"@2)]
pub fn fallback_from_placeholder_node(inputs: &mut Inputs) {
	push_version_2_settings(inputs, FallbackTrigger::WhileLoading, false);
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
		check_commutation(&FallbackFromPlaceholderNode, &contract());
		check_undo(&FallbackFromPlaceholderNode, &contract());
	}

	#[test]
	fn stands_in_while_loading() {
		let (content, placeholder) = (literal(1.), literal(2.));

		let mut fixture = Fixture::new(&FallbackFromPlaceholderNode);
		let node = fixture.add(decl!("graphene_core::poll::PlaceholderNode"@1), vec![content.clone(), placeholder.clone()]);
		let migrated = fixture.migrate(&FallbackFromPlaceholderNode).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, node), Some(decl!("graphene_core::poll::FallbackNode"@2)));
		let settings = [literal(Tagged::FallbackTrigger(FallbackTrigger::WhileLoading)), literal(Tagged::Bool(false))];
		assert_eq!(fixture.inputs(&migrated, node), [content, placeholder, settings[0].clone(), settings[1].clone()]);
	}
}
