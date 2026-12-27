use super::network_interface::NodeNetworkInterface;
use crate::consts::SCALE_INCREMENT;
use crate::messages::portfolio::document::graph_operation::transform_utils;
use crate::messages::portfolio::document::graph_operation::utility_types::{ModifyInputsContext, TransformIn};
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::utility_types::document_metadata::{DocumentMetadata, LayerNodeIdentifier};
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::shape_editor::ShapeState;
use crate::messages::tool::common_functionality::transformation_cage::CageGeometry;
use crate::messages::tool::transform_layer::transform_layer_message_handler::TransformationState;
use crate::messages::tool::utility_types::ToolType;
use glam::{DAffine2, DVec2};
use graphene_std::renderer::Quad;
use graphene_std::vector::misc::{HandleId, ManipulatorPointId};
use graphene_std::vector::{HandleExt, PointId, VectorModificationType};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, PartialEq, Clone, Copy)]
struct AnchorPoint {
	initial: DVec2,
	current: DVec2,
}

#[derive(Debug, PartialEq, Clone, Copy)]
struct HandlePoint {
	initial: DVec2,
	relative: DVec2,
	anchor: PointId,
	/// The other handle of this handle's smooth pair, which turns along with it, and its initial position.
	opposite: Option<(HandleId, DVec2)>,
}

#[derive(Debug, PartialEq, Clone)]
pub struct InitialPoints {
	anchors: HashMap<PointId, AnchorPoint>,
	handles: HashMap<HandleId, HandlePoint>,
}

#[derive(Debug, PartialEq, Clone)]
pub enum OriginalTransforms {
	Layer(HashMap<LayerNodeIdentifier, DAffine2>),
	Path(HashMap<LayerNodeIdentifier, InitialPoints>),
}
impl Default for OriginalTransforms {
	fn default() -> Self {
		OriginalTransforms::Path(HashMap::new())
	}
}
impl OriginalTransforms {
	pub fn clear(&mut self) {
		match self {
			OriginalTransforms::Layer(layer_map) => layer_map.clear(),
			OriginalTransforms::Path(path_map) => path_map.clear(),
		}
	}

	/// Gets the transform from the most downstream transform node
	fn get_layer_transform(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<DAffine2> {
		let transform_node_id = ModifyInputsContext::locate_node_in_layer_chain(&DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER), layer, network_interface)?;

		let document_node = network_interface.document_network().nodes.get(&transform_node_id)?;
		Some(transform_utils::get_current_transform(&document_node.inputs))
	}

	/// Whether the layer, or points in it, is among what's transformed.
	fn holds(&self, layer: LayerNodeIdentifier) -> bool {
		match self {
			OriginalTransforms::Layer(layer_map) => layer_map.contains_key(&layer),
			OriginalTransforms::Path(path_map) => path_map.contains_key(&layer),
		}
	}

	/// Lets go of all layers but these, for those deselected, hidden, or locked partway through a transform.
	fn let_go_of_others(&mut self, layers: &[LayerNodeIdentifier]) {
		let kept: HashSet<_> = layers.iter().collect();
		match self {
			OriginalTransforms::Layer(layer_map) => layer_map.retain(|layer, _| kept.contains(layer)),
			OriginalTransforms::Path(path_map) => path_map.retain(|layer, _| kept.contains(layer)),
		}
	}

	/// Takes the layers as they are now, or the points selected in them, in place of what was held before.
	pub fn take_hold(&mut self, selected: &[LayerNodeIdentifier], network_interface: &NodeNetworkInterface, shape_editor: Option<&ShapeState>) {
		self.clear();
		match self {
			OriginalTransforms::Layer(layer_map) => {
				for &layer in selected {
					if layer == LayerNodeIdentifier::ROOT_PARENT {
						continue;
					}

					layer_map.insert(layer, Self::get_layer_transform(layer, network_interface).unwrap_or_default());
				}
			}
			OriginalTransforms::Path(path_map) => {
				let Some(shape_editor) = shape_editor else {
					warn!("No shape editor structure found, which only happens in select tool, which cannot reach this point as we check for ToolType");
					return;
				};
				for &layer in selected {
					let Some(vector) = network_interface.compute_modified_vector(layer) else {
						continue;
					};
					let Some(selected_points) = shape_editor.selected_points_in_layer(layer) else {
						continue;
					};

					let Some(selected_segments) = shape_editor.selected_segments_in_layer(layer) else {
						continue;
					};

					let mut selected_points = selected_points.clone();

					for (segment_id, _, start, end) in vector.segment_iter() {
						if selected_segments.contains(&segment_id) {
							selected_points.insert(ManipulatorPointId::Anchor(start));
							selected_points.insert(ManipulatorPointId::Anchor(end));
						}
					}

					// Anchors also move their handles
					let anchor_ids = selected_points.iter().filter_map(|point| point.as_anchor());
					let anchors = anchor_ids.filter_map(|id| vector.position_from_id(id).map(|pos| (id, AnchorPoint { initial: pos, current: pos })));
					let anchors = anchors.collect();

					let selected_handles = selected_points.iter().filter_map(|point| point.as_handle());
					let anchor_ids = selected_points.iter().filter_map(|point| point.as_anchor());
					let connected_handles = anchor_ids.flat_map(|point| vector.all_connected(point));
					let all_handles = selected_handles.chain(connected_handles);

					let handles = all_handles
						.filter_map(|id| {
							let anchor = vector.anchor_of(id.to_manipulator_point())?;
							let initial = vector.position_of(id.to_manipulator_point())?;
							let relative = vector.position_from_id(anchor)?;
							let other_handle = vector
								.other_smooth_handle(id)
								.filter(|other| !selected_points.contains(&other.to_manipulator_point()) && !selected_points.contains(&ManipulatorPointId::Anchor(anchor)));
							let opposite = other_handle.and_then(|id| Some((id, vector.position_of(id.to_manipulator_point())?)));

							Some((id, HandlePoint { initial, relative, anchor, opposite }))
						})
						.collect();

					path_map.insert(layer, InitialPoints { anchors, handles });
				}
			}
		}
	}
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Copy)]
pub enum Axis {
	#[default]
	Both,
	X,
	Y,
}

impl Axis {
	pub fn contrainted_to_axis(self, target: Axis, local: bool) -> (Self, bool) {
		if self != target {
			return (target, false);
		}

		if local { (Axis::Both, false) } else { (self, true) }
	}
}

#[derive(Default, Debug, Clone, PartialEq, Copy)]
pub struct Translation {
	pub dragged_distance: DVec2,
	pub typed_distance: Option<f64>,
	/// The distance a snap moved the dragged distance to, in the same terms, which is applied in its place.
	pub snapped: Option<DVec2>,
	pub constraint: Axis,
}

impl Translation {
	pub fn to_dvec(self, state: &TransformationState, document: &DocumentMessageHandler) -> DVec2 {
		let document_to_viewport = document.metadata().document_to_viewport;
		let displacement = if let Some(value) = self.typed_distance {
			match self.constraint {
				Axis::X => DVec2::X * value,
				Axis::Y => DVec2::Y * value,
				Axis::Both => self.dragged_distance,
			}
		} else {
			let distance = self.snapped.unwrap_or(self.dragged_distance);
			match self.constraint {
				Axis::Both => distance,
				Axis::X => DVec2::X * distance.dot(state.constraint_axis(self.constraint).unwrap_or_default()),
				Axis::Y => DVec2::Y * distance.dot(state.constraint_axis(self.constraint).unwrap_or_default()),
			}
		};
		let displacement_viewport = displacement * document_to_viewport.matrix2.y_axis.length(); // Values are local to the viewport but scaled so values are relative to the current scale.
		let displacement_document = document_to_viewport.inverse().transform_vector2(displacement_viewport);
		let displacement_document = if state.is_rounded_to_intervals { displacement_document.round() } else { displacement_document }; // It rounds in document space?
		document_to_viewport.transform_vector2(displacement_document)
	}

	#[must_use]
	pub fn increment_amount(self, delta: DVec2) -> Self {
		Self {
			dragged_distance: self.dragged_distance + delta,
			typed_distance: None,
			snapped: None,
			constraint: self.constraint,
		}
	}
	pub fn set_amount(self, change: DVec2) -> Self {
		Self {
			dragged_distance: change,
			typed_distance: None,
			snapped: None,
			constraint: self.constraint,
		}
	}

	pub fn negate(self) -> Self {
		let dragged_distance = -self.dragged_distance;
		Self {
			dragged_distance,
			snapped: None,
			..self
		}
	}

	pub fn with_constraint(self, target: Axis, local: bool) -> (Self, bool) {
		let (constraint, local) = self.constraint.contrainted_to_axis(target, local);
		(Self { constraint, snapped: None, ..self }, local)
	}
}

#[derive(Default, Debug, Clone, PartialEq, Copy)]
pub struct Rotation {
	pub dragged_angle: f64,
	pub typed_angle: Option<f64>,
	/// The angle a snap moved the dragged angle to, which is applied in its place.
	pub snapped: Option<f64>,
}

impl Rotation {
	/// The angle to turn by in radians, held to multiples of `increment_resolution` (also in radians) in increment mode.
	pub fn to_f64(self, increment_mode: bool, increment_resolution: f64) -> f64 {
		let angle = self.snapped.unwrap_or(self.dragged_angle);
		if let Some(value) = self.typed_angle {
			value.to_radians()
		} else if increment_mode {
			(angle / increment_resolution).round() * increment_resolution
		} else {
			angle
		}
	}

	#[must_use]
	pub fn increment_amount(self, delta: f64) -> Self {
		Self {
			dragged_angle: self.dragged_angle + delta,
			typed_angle: None,
			snapped: None,
		}
	}
	pub fn set_amount(self, angle: f64) -> Self {
		Self {
			dragged_angle: angle,
			typed_angle: None,
			snapped: None,
		}
	}

	pub fn negate(self) -> Self {
		let dragged_angle = -self.dragged_angle;
		Self { dragged_angle, snapped: None, ..self }
	}
}

#[derive(Debug, Clone, PartialEq, Copy)]
pub struct Scale {
	pub dragged_factor: f64,
	pub typed_factor: Option<f64>,
	/// The factor a snap moved the dragged factor to, which is applied in its place.
	pub snapped: Option<f64>,
	pub constraint: Axis,
}

impl Default for Scale {
	fn default() -> Self {
		Self {
			dragged_factor: 1.,
			typed_factor: None,
			snapped: None,
			constraint: Axis::default(),
		}
	}
}

impl Scale {
	pub fn to_f64(self, increment: bool) -> f64 {
		let factor = self.typed_factor.or(self.snapped).unwrap_or(self.dragged_factor);
		if increment { (factor / SCALE_INCREMENT).round() * SCALE_INCREMENT } else { factor }
	}

	pub fn to_dvec(self, increment_mode: bool) -> DVec2 {
		let factor = self.to_f64(increment_mode);

		match self.constraint {
			Axis::Both => DVec2::splat(factor),
			Axis::X => DVec2::new(factor, 1.),
			Axis::Y => DVec2::new(1., factor),
		}
	}

	pub fn negate(self) -> Self {
		let dragged_factor = -self.dragged_factor;
		Self {
			dragged_factor,
			snapped: None,
			..self
		}
	}

	#[must_use]
	pub fn increment_amount(self, delta: f64) -> Self {
		Self {
			dragged_factor: (self.dragged_factor + delta),
			typed_factor: None,
			snapped: None,
			constraint: self.constraint,
		}
	}

	pub fn set_amount(self, change: f64) -> Self {
		Self {
			dragged_factor: 1. + change,
			typed_factor: None,
			snapped: None,
			constraint: self.constraint,
		}
	}

	pub fn with_constraint(self, target: Axis, local: bool) -> (Self, bool) {
		let (constraint, local) = self.constraint.contrainted_to_axis(target, local);
		(Self { constraint, snapped: None, ..self }, local)
	}
}

#[derive(Default, Debug, Clone, PartialEq, Copy)]
pub enum TransformOperation {
	#[default]
	None,
	Grabbing(Translation),
	Rotating(Rotation),
	Scaling(Scale),
}

#[derive(Debug, Clone, PartialEq, Copy, serde::Serialize, serde::Deserialize)]
pub enum TransformType {
	Grab,
	Rotate,
	Scale,
}

impl TransformType {
	pub fn equivalent_to(&self, operation: TransformOperation) -> bool {
		matches!(
			(operation, self),
			(TransformOperation::Scaling(_), TransformType::Scale) | (TransformOperation::Grabbing(_), TransformType::Grab) | (TransformOperation::Rotating(_), TransformType::Rotate)
		)
	}
}

impl TransformOperation {
	#[allow(clippy::too_many_arguments)]
	pub fn apply_transform_operation(&self, selected: &mut Selected, state: &TransformationState, document: &DocumentMessageHandler) {
		if self != &TransformOperation::None {
			let transformation = match self {
				TransformOperation::Grabbing(translation) => DAffine2::from_translation(translation.to_dvec(state, document)),
				TransformOperation::Rotating(rotation) => DAffine2::from_angle(rotation.to_f64(state.is_rounded_to_intervals, document.snapping_state.angle_step_radians())),
				TransformOperation::Scaling(scale) => DAffine2::from_scale(scale.to_dvec(state.is_rounded_to_intervals)),
				TransformOperation::None => unreachable!(),
			};

			if let Some(frames) = &state.individual_frames {
				let along_own_axes = state.is_transforming_in_local_space;
				selected.apply_transformations(|layer| frames.transform_about_origin(layer, transformation, along_own_axes, document).unwrap_or(DAffine2::IDENTITY));
			} else {
				let normalized_transform = state.local_to_viewport_transform();
				let transformation = normalized_transform * transformation * normalized_transform.inverse();
				selected.update_transforms(transformation, Some(state.pivot_viewport(document)));
			}

			self.hints(document, selected.responses, state.is_transforming_in_local_space, state.is_snapping(self));
		}
	}

	pub fn axis_constraint(&self) -> Axis {
		match self {
			TransformOperation::Grabbing(grabbing) => grabbing.constraint,
			TransformOperation::Scaling(scaling) => scaling.constraint,
			_ => Axis::Both,
		}
	}

	pub fn can_begin_typing(&self) -> bool {
		self.is_constraint_to_axis() || !matches!(self, TransformOperation::Grabbing(_))
	}

	#[allow(clippy::too_many_arguments)]
	pub fn constrain_axis(&mut self, axis: Axis, selected: &mut Selected, state: &TransformationState, document: &DocumentMessageHandler) -> bool {
		let resulting_local;
		(*self, resulting_local) = match self {
			TransformOperation::Grabbing(translation) => {
				let (translation, resulting_local) = translation.with_constraint(axis, state.is_transforming_in_local_space);
				(TransformOperation::Grabbing(translation), resulting_local)
			}
			TransformOperation::Scaling(scale) => {
				let (scale, resulting_local) = scale.with_constraint(axis, state.is_transforming_in_local_space);
				(TransformOperation::Scaling(scale), resulting_local)
			}
			_ => (*self, false),
		};

		self.apply_transform_operation(selected, state, document);

		resulting_local
	}

	#[allow(clippy::too_many_arguments)]
	pub fn grs_typed(&mut self, typed: Option<f64>, selected: &mut Selected, state: &TransformationState, document: &DocumentMessageHandler) {
		match self {
			TransformOperation::None => (),
			TransformOperation::Grabbing(translation) => translation.typed_distance = typed,
			TransformOperation::Rotating(rotation) => rotation.typed_angle = typed,
			TransformOperation::Scaling(scale) => scale.typed_factor = typed,
		};

		self.apply_transform_operation(selected, state, document);
	}

	/// Goes back to applying the amount the pointer asks for, rather than where a snap moved it.
	pub fn clear_snapped(&mut self) {
		match self {
			TransformOperation::None => (),
			TransformOperation::Grabbing(translation) => translation.snapped = None,
			TransformOperation::Rotating(rotation) => rotation.snapped = None,
			TransformOperation::Scaling(scale) => scale.snapped = None,
		}
	}

	pub fn hints(&self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>, local: bool, snapping: bool) {
		use crate::messages::input_mapper::utility_types::keyboard::{Key, MouseMotion};
		use crate::messages::tool::common_functionality::snap_session::snapping_hints;
		use crate::messages::tool::utility_types::{HintData, HintGroup, HintInfo};

		let mut input_hints = Vec::new();
		let clear_constraint = "Clear Constraint";
		match self.axis_constraint() {
			Axis::Both => {
				input_hints.push(HintInfo::keys([Key::KeyX], "X-Axis Constraint"));
				input_hints.push(HintInfo::keys([Key::KeyY], "Y-Axis Constraint"));
			}
			Axis::X => {
				let x_label = if local { clear_constraint } else { "Local X-Axis Constraint" };
				input_hints.push(HintInfo::keys([Key::KeyX], x_label));
				input_hints.push(HintInfo::keys([Key::KeyY], "Y-Axis Constraint"));
				if !local {
					input_hints.push(HintInfo::keys([Key::KeyX, Key::KeyX], clear_constraint));
				}
			}
			Axis::Y => {
				let y_label = if local { clear_constraint } else { "Local Y-Axis Constraint" };
				input_hints.push(HintInfo::keys([Key::KeyX], "X-Axis Constraint"));
				input_hints.push(HintInfo::keys([Key::KeyY], y_label));
				if !local {
					input_hints.push(HintInfo::keys([Key::KeyY, Key::KeyY], clear_constraint));
				}
			}
		}

		let grs_hint_group = match self {
			TransformOperation::None => unreachable!(),
			TransformOperation::Scaling(_) => HintGroup(vec![HintInfo::multi_keys([[Key::KeyG], [Key::KeyR]], "Grab/Rotate Selected")]),
			TransformOperation::Grabbing(_) => HintGroup(vec![HintInfo::multi_keys([[Key::KeyR], [Key::KeyS]], "Rotate/Scale Selected")]),
			TransformOperation::Rotating(_) => HintGroup(vec![HintInfo::multi_keys([[Key::KeyG], [Key::KeyS]], "Grab/Scale Selected")]),
		};

		let confirm_and_cancel_group = HintGroup(vec![
			HintInfo::mouse(MouseMotion::Lmb, ""),
			HintInfo::keys([Key::Enter], "Confirm").prepend_slash(),
			HintInfo::mouse(MouseMotion::Rmb, ""),
			HintInfo::keys([Key::Escape], "Cancel").prepend_slash(),
		]);
		let mut hint_groups = vec![confirm_and_cancel_group, grs_hint_group];
		if !self.is_typing() {
			let modifiers = vec![
				HintInfo::keys([Key::Shift], "Slow"),
				HintInfo::keys([Key::Control], if matches!(self, TransformOperation::Rotating(_)) { "15° Increments" } else { "Increments" }),
			];
			hint_groups.push(HintGroup(modifiers));
		}
		if !matches!(self, TransformOperation::Rotating(_)) {
			hint_groups.push(HintGroup(input_hints));
		}
		let mut typing_hints = vec![HintInfo::keys([Key::Minus], "Negate Direction")];
		if self.can_begin_typing() {
			typing_hints.push(HintInfo::keys([Key::FakeKeyNumbers], "Enter Number"));
			if self.is_typing() {
				typing_hints.push(HintInfo::keys([Key::Backspace], "Delete Digit"));
			}
		}
		hint_groups.push(HintGroup(typing_hints));
		if snapping && !self.is_typing() {
			hint_groups.push(snapping_hints(document));
		}

		HintData(hint_groups).send_layout(responses);
	}

	pub fn is_constraint_to_axis(&self) -> bool {
		self.axis_constraint() != Axis::Both
	}

	pub fn is_typing(&self) -> bool {
		match self {
			TransformOperation::None => false,
			TransformOperation::Grabbing(translation) => translation.typed_distance.is_some(),
			TransformOperation::Rotating(rotation) => rotation.typed_angle.is_some(),
			TransformOperation::Scaling(scale) => scale.typed_factor.is_some(),
		}
	}

	#[allow(clippy::too_many_arguments)]
	pub fn negate(&mut self, selected: &mut Selected, state: &TransformationState, document: &DocumentMessageHandler) {
		if *self != TransformOperation::None {
			*self = match self {
				TransformOperation::Scaling(scale) => TransformOperation::Scaling(scale.negate()),
				TransformOperation::Rotating(rotation) => TransformOperation::Rotating(rotation.negate()),
				TransformOperation::Grabbing(translation) => TransformOperation::Grabbing(translation.negate()),
				_ => *self,
			};

			self.apply_transform_operation(selected, state, document);
		}
	}
}

pub struct Selected<'a> {
	pub selected: &'a [LayerNodeIdentifier],
	pub responses: &'a mut VecDeque<Message>,
	pub network_interface: &'a NodeNetworkInterface,
	pub original_transforms: &'a mut OriginalTransforms,
	pub pivot: &'a mut DVec2,
	pub shape_editor: Option<&'a ShapeState>,
	pub tool_type: &'a ToolType,
	// Only for the Pen tool
	pub pen_handle: Option<&'a mut DVec2>,
}

impl<'a> Selected<'a> {
	#[allow(clippy::too_many_arguments)]
	pub fn new(
		original_transforms: &'a mut OriginalTransforms,
		pivot: &'a mut DVec2,
		selected: &'a [LayerNodeIdentifier],
		responses: &'a mut VecDeque<Message>,
		network_interface: &'a NodeNetworkInterface,
		shape_editor: Option<&'a ShapeState>,
		tool_type: &'a ToolType,
		pen_handle: Option<&'a mut DVec2>,
	) -> Self {
		// If user is using the Select tool or Shape tool then use the original layer transforms
		if (*tool_type == ToolType::Select || *tool_type == ToolType::Shape) && (*original_transforms == OriginalTransforms::Path(HashMap::new())) {
			*original_transforms = OriginalTransforms::Layer(HashMap::new());
		}

		original_transforms.let_go_of_others(selected);

		Self {
			selected,
			responses,
			network_interface,
			original_transforms,
			pivot,
			shape_editor,
			tool_type,
			pen_handle,
		}
	}

	/// Takes hold of the selected layers, or of the points selected in them. Nothing selected later on joins those.
	pub fn take_hold(&mut self) {
		self.original_transforms.take_hold(self.selected, self.network_interface, self.shape_editor);
	}

	/// The layers that are transformed, or that have points that are.
	pub fn held(&self) -> Vec<LayerNodeIdentifier> {
		self.selected.iter().copied().filter(|&layer| self.original_transforms.holds(layer)).collect()
	}

	/// The box around the transformed layers in the viewport, as the transform cage has it.
	pub fn bounding_box(&self) -> Quad {
		CageGeometry::around_layers(self.selected, self.network_interface).unwrap_or_default().quad()
	}

	/// Gives the layer a transformation in document space from how it was, unless it's inside something squashed flat.
	fn transform_layer(document_metadata: &DocumentMetadata, layer: LayerNodeIdentifier, original_transform: Option<&DAffine2>, transformation: DAffine2, responses: &mut VecDeque<Message>) {
		let Some(&original_transform) = original_transform else { return };
		let Some(document_to_parent) = document_metadata.document_to_parent(layer) else { return };
		let new = document_to_parent * transformation * document_metadata.parent_to_document(layer) * original_transform;
		responses.add(GraphOperationMessage::TransformSet {
			layer,
			transform: new,
			transform_in: TransformIn::Local,
			skip_rerender: false,
		});
	}

	/// Gives the points a transformation in document space from how they were, unless the layer is squashed flat.
	fn transform_path(document_metadata: &DocumentMetadata, layer: LayerNodeIdentifier, initial_points: &mut InitialPoints, transformation: DAffine2, responses: &mut VecDeque<Message>) {
		let to_document = document_metadata.transform_to_document_as_rendered(layer);
		if to_document.matrix2.try_inverse().is_none() {
			return;
		}
		let in_layer = to_document.inverse() * transformation * to_document;
		let viewspace = document_metadata.document_to_viewport * to_document;

		for (&point, anchor) in initial_points.anchors.iter_mut() {
			let delta = in_layer.transform_point2(anchor.initial) - anchor.current;
			anchor.current += delta;
			let modification_type = VectorModificationType::ApplyPointDelta { point, delta };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}

		for (&id, handle) in initial_points.handles.iter() {
			let new_position = in_layer.transform_point2(handle.initial);
			let relative = initial_points.anchors.get(&handle.anchor).map_or(handle.relative, |anchor| anchor.current);
			let modification_type = id.set_relative_position(new_position - relative);
			responses.add(GraphOperationMessage::Vector { layer, modification_type });

			if let Some((id, initial)) = handle.opposite {
				// When the handle is scaled to zero, don't update the other smooth handle
				if (new_position - relative).length_squared() > f64::EPSILON {
					let direction = viewspace.transform_vector2(new_position - relative).try_normalize();
					let length = viewspace.transform_vector2(initial - relative).length();
					let new_relative = direction.map_or(initial - relative, |direction| viewspace.inverse().transform_vector2(-direction * length));
					let modification_type = id.set_relative_position(new_relative);
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
			}
		}
	}

	pub fn apply_transform_pen(&mut self, transformation: DAffine2) {
		if let Some(pen_handle) = &self.pen_handle {
			let final_position = transformation.transform_point2(**pen_handle);
			self.responses.add(PenToolMessage::FinalPosition { final_position });
		}
	}

	pub fn apply_transformation(&mut self, transformation: DAffine2) {
		self.apply_transformations(|_| transformation);
	}

	/// Applies the transformation in viewport space that's given for each selected layer.
	pub fn apply_transformations(&mut self, transformation_of: impl Fn(LayerNodeIdentifier) -> DAffine2) {
		let document_to_viewport = self.network_interface.document_metadata().document_to_viewport;
		let viewport_to_document = document_to_viewport.inverse();

		// TODO: Cache the outermost layers to avoid this heavy computation every frame of movement, see https://github.com/GraphiteEditor/Graphite/pull/481
		for layer in self.network_interface.document_metadata().outermost_layers(&self.held()) {
			let transformation = viewport_to_document * transformation_of(layer) * document_to_viewport;
			match &mut self.original_transforms {
				OriginalTransforms::Layer(layer_transforms) => Self::transform_layer(self.network_interface.document_metadata(), layer, layer_transforms.get(&layer), transformation, self.responses),
				OriginalTransforms::Path(path_transforms) => {
					if let Some(initial_points) = path_transforms.get_mut(&layer) {
						Self::transform_path(self.network_interface.document_metadata(), layer, initial_points, transformation, self.responses)
					}
				}
			}
		}
	}

	pub fn update_transforms(&mut self, delta: DAffine2, pivot: Option<DVec2>) {
		let pivot = DAffine2::from_translation(pivot.unwrap_or(*self.pivot));
		let transformation = pivot * delta * pivot.inverse();
		match self.tool_type {
			ToolType::Pen => self.apply_transform_pen(transformation),
			_ => self.apply_transformation(transformation),
		}
	}

	pub fn revert_operation(&mut self) {
		for layer in self.selected.iter().copied() {
			let original_transform = &self.original_transforms;
			match original_transform {
				OriginalTransforms::Layer(hash) => {
					let Some(matrix) = hash.get(&layer) else { continue };
					self.responses.add(GraphOperationMessage::TransformSet {
						layer,
						transform: *matrix,
						transform_in: TransformIn::Local,
						skip_rerender: false,
					});
				}
				OriginalTransforms::Path(path) => {
					for (&layer, points) in path {
						for (&point, &anchor) in &points.anchors {
							let delta = anchor.initial - anchor.current;
							let modification_type = VectorModificationType::ApplyPointDelta { point, delta };
							self.responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}

						for (&point, &handle) in &points.handles {
							let modification_type = point.set_relative_position(handle.initial - handle.relative);
							self.responses.add(GraphOperationMessage::Vector { layer, modification_type });

							if let Some((id, initial)) = handle.opposite {
								let modification_type = id.set_relative_position(initial - handle.relative);
								self.responses.add(GraphOperationMessage::Vector { layer, modification_type });
							}
						}
					}
				}
			}
		}
	}
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Typing {
	pub digits: Vec<u8>,
	pub string: String,
	pub contains_decimal: bool,
	pub negative: bool,
}

const DECIMAL_POINT: u8 = 10;

impl Typing {
	pub fn type_number(&mut self, number: u8) -> Option<f64> {
		self.digits.push(number);
		self.string.push((b'0' + number) as char);

		self.evaluate()
	}

	pub fn type_backspace(&mut self) -> Option<f64> {
		if self.digits.is_empty() {
			return None;
		}

		match self.digits.pop() {
			Some(DECIMAL_POINT) => self.contains_decimal = false,
			Some(_) => (),
			None => self.negative = false,
		}
		self.string.pop();
		self.evaluate()
	}

	pub fn type_decimal_point(&mut self) -> Option<f64> {
		if !self.contains_decimal {
			self.contains_decimal = true;
			self.digits.push(DECIMAL_POINT);
			self.string.push('.');
		}

		self.evaluate()
	}

	pub fn type_negate(&mut self) -> Option<f64> {
		self.negative = !self.negative;
		if self.negative {
			self.string.insert(0, '-');
		} else {
			self.string.remove(0);
		}

		self.evaluate()
	}

	pub fn evaluate(&self) -> Option<f64> {
		if self.digits.is_empty() {
			return None;
		}

		let mut result = 0_f64;
		let mut running_decimal_place = 0_i32;

		for digit in &self.digits {
			if *digit == DECIMAL_POINT {
				if running_decimal_place == 0 {
					running_decimal_place = 1;
				}
			} else if running_decimal_place == 0 {
				result *= 10.;
				result += *digit as f64;
			} else {
				result += *digit as f64 * 0.1_f64.powi(running_decimal_place);
				running_decimal_place += 1;
			}
		}

		if self.negative {
			result = -result;
		}

		Some(result)
	}

	pub fn clear(&mut self) {
		self.digits.clear();
		self.string.clear();
		self.contains_decimal = false;
		self.negative = false;
	}
}
