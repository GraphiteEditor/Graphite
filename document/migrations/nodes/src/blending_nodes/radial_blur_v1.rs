use migration_core::{Inputs, MigrationError, Node, NodeInput, encode, literal_of, migration};
use serde::{Deserialize, Serialize};

const CENTER: u32 = 3;

/// Frozen mirror of the `TaggedValue` variants this migration reads and writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	DVec2([f64; 2]),
	DAffine2([f64; 6]),
}

/// 'Radial Blur' takes a transform placing a circle in place of its center, which the transform's translation keeps.
/// A wired center can't be read before it runs, so it becomes the identity, the circle at the content's origin.
#[migration("blending_nodes::distortions::RadialBlurNode"@1 => @2)]
pub fn radial_blur_v1(node: &Node, inputs: &mut Inputs) -> Result<(), MigrationError> {
	let Some(center) = node.inputs().get(CENTER as usize) else {
		return Err(MigrationError::invariant("Radial Blur has a Center input"));
	};

	inputs.set(CENTER, transform_input(&center.input));
	Ok(())
}

/// The transform input placing the circle at the old `center`, shown in the graph if it was exposed or wired.
fn transform_input(center: &NodeInput) -> NodeInput {
	let ([x, y], exposed) = match center {
		NodeInput::Value { exposed, .. } => match literal_of::<Tagged>(center) {
			Some(Tagged::DVec2(center)) => (center, *exposed),
			_ => ([0., 0.], *exposed),
		},
		_ => ([0., 0.], true),
	};

	NodeInput::Value {
		value: encode(&Tagged::DAffine2([1., 0., 0., 1., x, y])),
		exposed,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const CENTER_SLOT: usize = CENTER as usize;

	fn contract() -> SourceContract {
		SourceContract::new(5, |random, slot| match slot {
			CENTER_SLOT => literal(Tagged::DVec2([random.below(10) as f64, random.below(10) as f64])),
			_ => literal(random.below(10) as f64),
		})
	}

	fn radial_blur_inputs(center: NodeInput) -> Vec<NodeInput> {
		let mut inputs: Vec<_> = (0..5).map(|index| literal(index as f64)).collect();
		inputs[CENTER_SLOT] = center;
		inputs
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&RadialBlurV1, &contract());
		check_undo(&RadialBlurV1, &contract());
	}

	#[test]
	fn the_center_becomes_the_translation_of_the_transform_in_its_place() {
		let mut fixture = Fixture::new(&RadialBlurV1);
		let radial_blur = fixture.add(decl!("blending_nodes::distortions::RadialBlurNode"@1), radial_blur_inputs(literal(Tagged::DVec2([12.5, -4.]))));
		let migrated = fixture.migrate(&RadialBlurV1).unwrap();

		let expected = radial_blur_inputs(literal(Tagged::DAffine2([1., 0., 0., 1., 12.5, -4.])));
		assert_eq!(fixture.declaration_of(&migrated, radial_blur), Some(decl!("blending_nodes::distortions::RadialBlurNode"@2)));
		assert_eq!(fixture.inputs(&migrated, radial_blur), expected);
	}

	#[test]
	fn a_wired_center_becomes_the_identity_shown_in_the_graph() {
		let mut fixture = Fixture::new(&RadialBlurV1);
		let source = fixture.add(decl!("migration_testing::consumer"@1), Vec::new());
		let radial_blur = fixture.add(decl!("blending_nodes::distortions::RadialBlurNode"@1), radial_blur_inputs(NodeInput::Node { id: source, index: 0 }));
		let migrated = fixture.migrate(&RadialBlurV1).unwrap();

		let identity = NodeInput::Value {
			value: encode(&Tagged::DAffine2([1., 0., 0., 1., 0., 0.])),
			exposed: true,
		};
		assert_eq!(fixture.inputs(&migrated, radial_blur), radial_blur_inputs(identity));
	}
}
