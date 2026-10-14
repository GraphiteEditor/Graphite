use migration_core::{Inputs, migration};

/// 'Read Attribute Gradient Form' is gone since no node writes that attribute anymore, so it passes its content on and drops the attribute name.
#[migration("graphic_nodes::graphic::ReadAttributeGradientFormNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_read_attribute_gradient_form_node(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	fn contract() -> SourceContract {
		SourceContract::new(2, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&PassthroughFromReadAttributeGradientFormNode, &contract());
		check_undo(&PassthroughFromReadAttributeGradientFormNode, &contract());
	}

	#[test]
	fn keeps_the_content_and_drops_the_name() {
		let (content, name) = (literal(1.), literal("gradient_form".to_string()));

		let mut fixture = Fixture::new(&PassthroughFromReadAttributeGradientFormNode);
		let read_attribute = fixture.add(decl!("graphic_nodes::graphic::ReadAttributeGradientFormNode"@1), vec![content.clone(), name]);
		let migrated = fixture.migrate(&PassthroughFromReadAttributeGradientFormNode).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, read_attribute), Some(decl!("graphene_core::ops::PassthroughNode"@2)));
		assert_eq!(fixture.inputs(&migrated, read_attribute), [content]);
	}
}
