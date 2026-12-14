use migration_core::{Inputs, MigrationError, Node, NodeInput, encode, literal_of, migration};
use serde::{Deserialize, Serialize};

const GRADIENT_FORM: u32 = 4;

/// Frozen mirror of the `TaggedValue` variants this migration reads and writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	#[serde(alias = "GradientType")]
	GradientForm(GradientForm),
}

#[derive(Serialize, Deserialize)]
enum GradientForm {
	Linear,
	Radial,
}

/// 'Fill' gives the gradient it paints the curvatures of a form, rather than the form: 0 and 0 for linear, and -1 and 0.5 for radial.
/// A wired form becomes linear, and the curvatures stay shown in the graph where the form was.
#[migration("graphene_core::vector::FillNode"@1 => @2)]
pub fn fill_v1(node: &Node, inputs: &mut Inputs) -> Result<(), MigrationError> {
	let Some(form) = node.inputs().get(GRADIENT_FORM as usize) else {
		return Err(MigrationError::invariant("Fill has a gradient form input"));
	};
	let [start, end] = match literal_of::<Tagged>(&form.input) {
		Some(Tagged::GradientForm(GradientForm::Radial)) => [-1., 0.5],
		_ => [0., 0.],
	};

	let exposed = match form.input {
		NodeInput::Value { exposed, .. } => exposed,
		_ => true,
	};
	let curvature = |curvature: f64| NodeInput::Value {
		value: encode(&Tagged::Number(curvature)),
		exposed,
	};

	inputs.set(GRADIENT_FORM, curvature(start));
	inputs.insert(GRADIENT_FORM + 1, curvature(end));
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_core::{decl, literal};
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const FORM_SLOT: usize = GRADIENT_FORM as usize;

	/// A form stored under its name from before 'Gradient Type' became 'Gradient Form'.
	#[derive(Serialize)]
	enum LegacyTagged {
		GradientType(GradientForm),
	}

	fn form(form: GradientForm) -> NodeInput {
		literal(Tagged::GradientForm(form))
	}

	fn contract() -> SourceContract {
		SourceContract::new(7, |random, slot| match slot {
			FORM_SLOT if random.below(2) == 0 => form(GradientForm::Radial),
			FORM_SLOT => form(GradientForm::Linear),
			_ => literal(Tagged::Number(random.below(10) as f64)),
		})
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&FillV1, &contract());
		check_undo(&FillV1, &contract());
	}

	#[test]
	fn forms_become_their_curvature_presets() {
		let other_inputs: Vec<NodeInput> = (0..7).map(|index| literal(Tagged::Number(index as f64))).collect();
		let shown_radial = NodeInput::Value {
			value: encode(&Tagged::GradientForm(GradientForm::Radial)),
			exposed: true,
		};
		let curvature = |curvature: f64, exposed: bool| NodeInput::Value {
			value: encode(&Tagged::Number(curvature)),
			exposed,
		};

		// The curvatures stay shown in the graph where an exposed or wired form was, and the inputs after them keep their values
		for (old_form, [start, end], exposed) in [
			(form(GradientForm::Linear), [0., 0.], false),
			(form(GradientForm::Radial), [-1., 0.5], false),
			(literal(LegacyTagged::GradientType(GradientForm::Radial)), [-1., 0.5], false),
			(shown_radial, [-1., 0.5], true),
			(NodeInput::Import { index: 0 }, [0., 0.], true),
		] {
			let mut old_inputs = other_inputs.clone();
			old_inputs[FORM_SLOT] = old_form;

			let mut fixture = Fixture::new(&FillV1);
			let fill = fixture.add(decl!("graphene_core::vector::FillNode"@1), old_inputs);
			let migrated = fixture.migrate(&FillV1).unwrap();

			let mut expected = other_inputs.clone();
			expected.splice(FORM_SLOT..=FORM_SLOT, [curvature(start, exposed), curvature(end, exposed)]);
			assert_eq!(fixture.declaration_of(&migrated, fill), Some(decl!("graphene_core::vector::FillNode"@2)));
			assert_eq!(fixture.inputs(&migrated, fill), expected);
		}
	}
}
