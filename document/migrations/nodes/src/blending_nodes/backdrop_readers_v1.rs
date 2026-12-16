use migration_core::{Inputs, migration};

/// 'Background Blur' and 'Blend If' once read what lies beneath their content as the renderer drew it, from where the content was drawn.
/// They now take what lies beneath as their primary input, as a layer of the stack it extends, so a stored node can't keep its place in the graph.
/// It passes its content on unchanged instead, dropping its other inputs, for its effect to be added again as a layer.
#[migration("blending_nodes::backdrop::BackgroundBlurNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_background_blur(inputs: &mut Inputs) {
	inputs.truncate(1);
}

/// See [`passthrough_from_background_blur`].
#[migration("blending_nodes::blend_if::BlendIfNode"@1 => "graphene_core::ops::PassthroughNode"@2)]
pub fn passthrough_from_blend_if(inputs: &mut Inputs) {
	inputs.truncate(1);
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	#[test]
	fn rewrites_history() {
		let contract = SourceContract::new(4, |random, _slot| literal(random.below(10) as f64));
		check_commutation(&PassthroughFromBackgroundBlur, &contract);
		check_undo(&PassthroughFromBackgroundBlur, &contract);

		let contract = SourceContract::new(34, |random, _slot| literal(random.below(10) as f64));
		check_commutation(&PassthroughFromBlendIf, &contract);
		check_undo(&PassthroughFromBlendIf, &contract);
	}

	#[test]
	fn keep_the_content_and_drop_the_rest() {
		let content = literal(1.);

		let mut fixture = Fixture::new(&PassthroughFromBackgroundBlur);
		let background_blur = fixture.add(
			decl!("blending_nodes::backdrop::BackgroundBlurNode"@1),
			vec![content.clone(), literal(10.), literal(false), literal(false)],
		);
		let migrated = fixture.migrate(&PassthroughFromBackgroundBlur).unwrap();
		assert_eq!(fixture.declaration_of(&migrated, background_blur), Some(decl!("graphene_core::ops::PassthroughNode"@2)));
		assert_eq!(fixture.inputs(&migrated, background_blur), std::slice::from_ref(&content));

		let mut fixture = Fixture::new(&PassthroughFromBlendIf);
		let ranges = (0..33).map(|index| literal(index as f64));
		let blend_if = fixture.add(decl!("blending_nodes::blend_if::BlendIfNode"@1), std::iter::once(content.clone()).chain(ranges).collect());
		let migrated = fixture.migrate(&PassthroughFromBlendIf).unwrap();
		assert_eq!(fixture.declaration_of(&migrated, blend_if), Some(decl!("graphene_core::ops::PassthroughNode"@2)));
		assert_eq!(fixture.inputs(&migrated, blend_if), [content]);
	}
}
