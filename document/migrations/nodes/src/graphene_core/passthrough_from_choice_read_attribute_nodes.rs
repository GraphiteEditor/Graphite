//! The Read Attribute nodes for choices like blend modes were removed, so each passes its content on and drops the attribute name.

use migration_core::{Inputs, migration};

#[migration("graphic_nodes::graphic::ReadAttributeBlendModeNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_read_attribute_blend_mode_node(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[migration("graphic_nodes::graphic::ReadAttributeGradientSpreadNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_read_attribute_gradient_spread_node(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[migration("graphic_nodes::graphic::ReadAttributeGradientSpaceNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_read_attribute_gradient_space_node(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[migration("graphic_nodes::graphic::ReadAttributeGradientInterpolationNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_read_attribute_gradient_interpolation_node(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[migration("graphic_nodes::graphic::ReadAttributeGradientHueDirectionNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_read_attribute_gradient_hue_direction_node(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{NodeMigration, decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const MIGRATIONS: [&dyn NodeMigration; 5] = [
		&PassthroughFromReadAttributeBlendModeNode,
		&PassthroughFromReadAttributeGradientSpreadNode,
		&PassthroughFromReadAttributeGradientSpaceNode,
		&PassthroughFromReadAttributeGradientInterpolationNode,
		&PassthroughFromReadAttributeGradientHueDirectionNode,
	];

	fn contract() -> SourceContract {
		SourceContract::new(2, |random, _slot| literal(random.below(10) as f64))
	}

	#[test]
	fn rewrites_history() {
		for migration in MIGRATIONS {
			check_commutation(migration, &contract());
			check_undo(migration, &contract());
		}
	}

	#[test]
	fn keeps_the_content_and_drops_the_name() {
		let (content, name) = (literal(1.), literal("blend_mode".to_string()));

		let mut fixture = Fixture::new(&PassthroughFromReadAttributeBlendModeNode);
		let read_attribute = fixture.add(decl!("graphic_nodes::graphic::ReadAttributeBlendModeNode"@1), vec![content.clone(), name]);
		let migrated = fixture.migrate(&PassthroughFromReadAttributeBlendModeNode).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, read_attribute), Some(decl!("graphene_core::ops::PassthroughNode"@2)));
		assert_eq!(fixture.inputs(&migrated, read_attribute), [content]);
	}
}
