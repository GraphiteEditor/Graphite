use super::utility_types::edited_input_value;
use crate::messages::portfolio::document::timeline::utility_types::value_at_time;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeNetworkInterface};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::NodeParameter;
use graphene_std::transform::Transform;

/// Update the inputs of the transform node to match a new transform
pub fn update_transform(network_interface: &mut NodeNetworkInterface, node_id: &NodeId, transform: DAffine2) {
	use graphene_std::transform_nodes::transform;

	// The inputs at the playhead, which the new transform's decomposition keeps close to
	let metadata = network_interface.document_metadata();
	let (animation_time, autokey) = (metadata.animation_time, metadata.autokey);
	let current_inputs = network_interface.document_network().nodes.get(node_id).map(|node| node.inputs.as_slice()).unwrap_or_default();
	let current_transform = get_current_transform(current_inputs, animation_time);
	let current_value = |index: usize| current_inputs.get(index).and_then(NodeInput::as_value).map(|value| value_at_time(value, animation_time));
	let current_rotation = match current_value(transform::RotationInput::INDEX) {
		Some(TaggedValue::Number(rotation)) => rotation,
		_ => 0.,
	};
	let current_scale = match current_value(transform::ScaleInput::INDEX) {
		Some(TaggedValue::DVec2(scale)) => scale,
		_ => DVec2::ONE,
	};

	let mut new_values = vec![(InputConnector::node(*node_id, transform::TranslationInput), TaggedValue::DVec2(transform.translation))];

	// Rotation, scale, and skew stay as they are when only the translation changes, rather than taking an equivalent decomposition like 0° for 360°
	if !transform.matrix2.abs_diff_eq(current_transform.matrix2, 1e-9) {
		let (mut rotation, mut scale, skew) = transform.decompose_rotation_scale_skew();

		// A half turn more with both scale signs flipped is the same transform, which keeps a reflected layer's scale signs as they were
		let flips_both_signs = (scale.x < 0.) != (current_scale.x < 0.) && (scale.y < 0.) != (current_scale.y < 0.);
		if flips_both_signs {
			rotation += std::f64::consts::PI;
			scale = -scale;
		}

		// Of the rotations a whole number of turns apart, the one nearest the current rotation
		let rotation = rotation.to_degrees();
		let rotation = rotation + 360. * ((current_rotation - rotation) / 360.).round();
		let skew = DVec2::new(skew.atan().to_degrees(), 0.);

		new_values.extend([
			(InputConnector::node(*node_id, transform::RotationInput), TaggedValue::Number(rotation)),
			(InputConnector::node(*node_id, transform::ScaleInput), TaggedValue::DVec2(scale)),
			(InputConnector::node(*node_id, transform::SkewInput), TaggedValue::DVec2(skew)),
		]);
	}

	for (input_connector, value) in new_values {
		// A parameter animated in the Timeline panel, or one Autokey starts animating, takes the new value as a keyframe at the playhead
		let Some(value) = edited_input_value(network_interface, &input_connector, value, autokey) else {
			continue;
		};
		network_interface.set_input(&input_connector, NodeInput::value(value, false), &[]);
	}
}

// TODO: This should be extracted from the graph at the location of the transform node.
pub struct LayerBounds {
	pub bounds: [DVec2; 2],
	pub bounds_transform: DAffine2,
	pub layer_transform: DAffine2,
}

impl LayerBounds {
	/// Extract the layer bounds and their transform for a layer.
	pub fn new(
		metadata: &crate::messages::portfolio::document::utility_types::document_metadata::DocumentMetadata,
		layer: crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier,
	) -> Self {
		Self {
			bounds: metadata.nonzero_bounding_box(layer),
			bounds_transform: DAffine2::IDENTITY,
			layer_transform: metadata.transform_to_document(layer),
		}
	}

	pub fn layerspace_pivot(&self, normalized_pivot: DVec2) -> DVec2 {
		self.bounds[0] + (self.bounds[1] - self.bounds[0]) * normalized_pivot
	}

	pub fn local_pivot(&self, normalized_pivot: DVec2) -> DVec2 {
		self.bounds_transform.transform_point2(self.layerspace_pivot(normalized_pivot))
	}
}

/// Get the current affine transform from the transform node's inputs, with any animated ones at the given animation time
pub fn get_current_transform(inputs: &[NodeInput], animation_time: f64) -> DAffine2 {
	let value = |index: usize| inputs.get(index).and_then(|input| input.as_value()).map(|value| value_at_time(value, animation_time));

	let translation = if let Some(TaggedValue::DVec2(translation)) = value(1) { translation } else { DVec2::ZERO };
	let rotation = if let Some(TaggedValue::Number(rotation)) = value(2) { rotation } else { 0. };
	let scale = if let Some(TaggedValue::DVec2(scale)) = value(3) { scale } else { DVec2::ONE };
	let skew = if let Some(TaggedValue::DVec2(skew)) = value(4) { skew } else { DVec2::ZERO };

	let rotation = rotation.to_radians();
	let skew = DVec2::new(skew.x.to_radians().tan(), skew.y.to_radians().tan());

	DAffine2::from_scale_angle_translation(scale, rotation, translation) * DAffine2::from_cols_array(&[1., skew.y, skew.x, 1., 0., 0.])
}

/// Extract the current normalized pivot from the layer
pub fn get_current_normalized_pivot(inputs: &[NodeInput]) -> DVec2 {
	if let Some(&TaggedValue::DVec2(pivot)) = inputs[5].as_value() { pivot } else { DVec2::splat(0.5) }
}

#[cfg(test)]
mod tests {
	use super::*;
	/// ![](https://files.keavon.com/-/OptimisticSpotlessTinamou/capture.png)
	///
	/// Source:
	/// ```tex
	/// \begin{bmatrix}
	/// S_{x}\cos(\theta)-S_{y}\sin(\theta)H_{y} & S_{x}\cos(\theta)H_{x}-S_{y}\sin(\theta) & T_{x}\\
	/// S_{x}\sin(\theta)+S_{y}\cos(\theta)H_{y} & S_{x}\sin(\theta)H_{x}+S_{y}\cos(\theta) & T_{y}\\
	/// 0 & 0 & 1
	/// \end{bmatrix}
	/// ```
	#[test]
	fn derive_transform() {
		for skew_x in -10..=10 {
			let skew_x = (skew_x as f64) / 2.;
			for angle in (0..=360).step_by(15) {
				let angle = (angle as f64).to_radians();
				for scale_x in 1..10 {
					let scale_x = (scale_x as f64) / 5.;
					for scale_y in 1..10 {
						let scale_y = (scale_y as f64) / 5.;

						let skew = DVec2::new(skew_x, 0.);
						let scale = DVec2::new(scale_x, scale_y);
						let translate = DVec2::new(5666., 644.);

						let original_transform = DAffine2::from_cols(
							DVec2::new(scale.x * angle.cos() - scale.y * angle.sin() * skew.y, scale.x * angle.sin() + scale.y * angle.cos() * skew.y),
							DVec2::new(scale.x * angle.cos() * skew.x - scale.y * angle.sin(), scale.x * angle.sin() * skew.x + scale.y * angle.cos()),
							translate,
						);

						let (new_angle, new_scale, new_skew) = original_transform.decompose_rotation_scale_skew();
						let new_translation = original_transform.translation;
						let new_transform = DAffine2::from_scale_angle_translation(new_scale, new_angle, new_translation) * DAffine2::from_cols_array(&[1., 0., new_skew, 1., 0., 0.]);

						assert!(
							new_transform.abs_diff_eq(original_transform, 1e-10),
							"original_transform {original_transform} new_transform {new_transform} / scale {scale} new_scale {new_scale} / angle {angle} new_angle {new_angle} / skew {skew} / new_skew {new_skew}",
						);
					}
				}
			}
		}
	}

	#[tokio::test]
	async fn editing_a_transform_keeps_its_animated_rotation_past_a_whole_turn() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::messages::portfolio::document::timeline::utility_types::{animate, keyframe_static_value};
		use crate::test_utils::test_prelude::EditorTestUtils;
		use graphene_std::transform_nodes::transform;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(transform::IDENTIFIER)).await;

		// A full turn of rotation from 0° at 0 seconds to 360° at 1 second, edited with the playhead on its last keyframe
		let rotation_connector = InputConnector::node(node_id, transform::RotationInput);
		let spin = animate(&TaggedValue::Number(0.), 0.)
			.and_then(|curve| keyframe_static_value(&curve, &TaggedValue::Number(360.), 1.))
			.unwrap();
		let network_interface = &mut editor.active_document_mut().network_interface;
		network_interface.set_input(&rotation_connector, NodeInput::value(spin, false), &[]);
		network_interface.set_animation_state(1., false);

		let rotation_at = |network_interface: &NodeNetworkInterface, time: f64| {
			let value = network_interface
				.input_from_connector(&rotation_connector, &[])
				.and_then(NodeInput::as_value)
				.map(|value| value_at_time(value, time));
			if let Some(TaggedValue::Number(rotation)) = value { rotation } else { f64::NAN }
		};
		let current_transform = |network_interface: &NodeNetworkInterface| get_current_transform(&network_interface.document_network().nodes[&node_id].inputs, 1.);

		// Moving it leaves the rotation's keyframes alone
		let moved = DAffine2::from_translation(DVec2::new(50., 0.)) * current_transform(network_interface);
		update_transform(network_interface, &node_id, moved);
		assert!(rotation_at(network_interface, 0.).abs() < 1e-9);
		assert!((rotation_at(network_interface, 1.) - 360.).abs() < 1e-9);

		// Turning it continues on from 360°
		let turned = current_transform(network_interface) * DAffine2::from_angle(10_f64.to_radians());
		update_transform(network_interface, &node_id, turned);
		assert!((rotation_at(network_interface, 1.) - 370.).abs() < 1e-9);
	}

	#[tokio::test]
	async fn turning_a_reflected_transform_with_animated_rotation_leaves_its_other_frames_alone() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::messages::portfolio::document::timeline::utility_types::{animate, keyframe_static_value};
		use crate::test_utils::test_prelude::EditorTestUtils;
		use graphene_std::transform_nodes::transform;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(transform::IDENTIFIER)).await;

		// Reflected by a static scale of (-1, 1), turning from 0° at 0 seconds to 30° at 1 second, edited with the playhead on its last keyframe
		let turn = animate(&TaggedValue::Number(0.), 0.)
			.and_then(|curve| keyframe_static_value(&curve, &TaggedValue::Number(30.), 1.))
			.unwrap();
		let network_interface = &mut editor.active_document_mut().network_interface;
		network_interface.set_input(&InputConnector::node(node_id, transform::RotationInput), NodeInput::value(turn, false), &[]);
		let reflection = TaggedValue::DVec2(DVec2::new(-1., 1.));
		network_interface.set_input(&InputConnector::node(node_id, transform::ScaleInput), NodeInput::value(reflection, false), &[]);
		network_interface.set_animation_state(1., false);

		let transform_at = |network_interface: &NodeNetworkInterface, time: f64| get_current_transform(&network_interface.document_network().nodes[&node_id].inputs, time);
		let first_frame = transform_at(network_interface, 0.);

		// Turning it 10° further changes it only around the playhead
		let turned = DAffine2::from_angle(10_f64.to_radians()) * transform_at(network_interface, 1.);
		update_transform(network_interface, &node_id, turned);
		assert!(transform_at(network_interface, 1.).abs_diff_eq(turned, 1e-9));
		assert!(transform_at(network_interface, 0.).abs_diff_eq(first_frame, 1e-9));
	}
}
