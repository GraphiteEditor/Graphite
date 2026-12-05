use super::tool_prelude::*;
use crate::consts::{
	COLOR_OVERLAY_BLUE, COLOR_OVERLAY_MAGENTA, COLOR_OVERLAY_WHITE, DOUBLE_CLICK_ALLOWED_TRAVEL, DOUBLE_CLICK_MILLISECONDS, DRAG_THRESHOLD, GRADIENT_CONTOUR_RIM_GRAB_DISTANCE,
	GRADIENT_CONTOUR_SNAP_DISTANCE, GRADIENT_MIDPOINT_DIAMOND_HALF_HEIGHT, GRADIENT_MIDPOINT_DIAMOND_HALF_WIDTH, GRADIENT_MIDPOINT_DIAMOND_RADIUS, GRADIENT_MIDPOINT_MAX, GRADIENT_MIDPOINT_MIN,
	GRADIENT_SEMI_MINOR_AXIS_MIN_LENGTH, GRADIENT_STOP_MIN_VIEWPORT_GAP, GRADIENT_STOP_RADIUS, MANIPULATOR_GROUP_MARKER_SIZE, SEGMENT_INSERTION_DISTANCE, SEGMENT_OVERLAY_SIZE, SELECTION_THRESHOLD,
};
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::utility_types::{GizmoEmphasis, OverlayContext};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{FlowType, NodeNetworkInterface};
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::gradient_gizmos::{
	GradientEnd, LineSide, aspect_axis, center_curvature, contour_center, contour_polyline, distance_to_polyline, has_focus, refocused_line, rim_curvature, rim_resized_toward, stretched_transform,
	transform_along,
};
use crate::messages::tool::common_functionality::graph_modification_utils::{
	self, NodeGraphLayer, get_chain_source_gradient_settings, get_fill_node_id_with_direct_fill_input, get_gradient_stops, get_upstream_gradient_value_node_id, gradient_chain_target_input,
	paint_target_layer, replaceable_paint_chain, reverse_direction_tooltip_description,
};
use crate::messages::tool::common_functionality::snap_session::{Locus, Moving, PointOptions, SnapSession, SnapView, snapping_hints};
use glam::DMat2;
use graph_craft::document::value::TaggedValue;
use graphene_std::color::SRGBA8;
use graphene_std::raster::color::Color;
use graphene_std::vector::gradient_standard::{curvature_radius, radius_curvature};
use graphene_std::vector::style::{
	FillChoice, Gradient, GradientDirection, GradientForm, GradientInterpolation, GradientModel, GradientRamp, GradientSettings, GradientStop, build_transform_with_y_preservation, wrapped_curvature,
};

#[derive(Default, ExtractField)]
pub struct GradientTool {
	fsm_state: GradientToolFsmState,
	data: GradientToolData,
	options: GradientOptions,
}

#[derive(Default)]
pub struct GradientOptions {
	gradient_form: GradientForm,
	/// Where the selected gradient's curvatures come from. Unless they make its form, neither form is shown as chosen.
	curvature_source: CurvatureSource,
	settings: GradientSettings,
	/// The selected gradient's model and direction, or with none selected, those a new gradient gets.
	model: GradientModel,
	direction: GradientDirection,
	/// Whether the graph feeds the selected gradient's model or direction, so only the graph can change it.
	model_from_graph: bool,
	direction_from_graph: bool,
}

#[impl_message(Message, ToolMessage, Gradient)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum GradientToolMessage {
	// Standard messages
	Abort,
	Overlays { context: OverlayContext },
	SelectionChanged,
	SwitchedToAnotherTool,
	WorkingColorChanged,

	// Tool-specific messages
	DeleteStop,
	DoubleClick,
	InsertStop,
	PointerDown,
	PointerMove { constrain_axis: Key, lock_angle: Key },
	PointerOutsideViewport { constrain_axis: Key, lock_angle: Key },
	PointerUp,
	StartTransactionForColorStop,
	CommitTransactionForColorStop,
	CloseStopColorPicker,
	UpdateStopColor { color: Color },
	UpdateRamp { ramp: GradientRamp<SRGBA8> },
	UpdateOptions { options: GradientOptionsUpdate },
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Eq, Clone, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum GradientOptionsUpdate {
	Form(GradientForm),
	Model(GradientModel),
	Direction(GradientDirection),
	ReverseStops,
	ReverseDirection,
}

impl ToolMetadata for GradientTool {
	fn icon_name(&self) -> String {
		"GeneralGradientTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Gradient Tool".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Gradient
	}
}

impl ToolEditTarget for GradientTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::FirstApplicable(vec![EditTarget::proto_node(graphene_std::math_nodes::gradient_value::IDENTIFIER, Insertion::Never), EditTarget::fill()])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for GradientTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		match message {
			ToolMessage::Gradient(GradientToolMessage::UpdateOptions { options }) => match options {
				GradientOptionsUpdate::Form(gradient_form) => {
					self.options.gradient_form = gradient_form;
					self.options.curvature_source = CurvatureSource::Form;
					apply_gradient_update(
						&mut self.data,
						context,
						responses,
						|(_gradient, appearance)| appearance.gradient_form != gradient_form || appearance.curvature_source != CurvatureSource::Form,
						|(_gradient, appearance)| {
							appearance.gradient_form = gradient_form;
							appearance.curvature_source = CurvatureSource::Form;
							appearance.curvatures = gradient_form.curvatures();
						},
					);
					responses.add(ToolMessage::UpdateHints);
					responses.add(ToolMessage::UpdateCursor);
				}
				GradientOptionsUpdate::Model(model) => {
					self.options.model = model;
					apply_gradient_choice(
						&mut self.data,
						context,
						responses,
						|appearance| appearance.model.is_some_and(|current| current != model),
						|appearance| appearance.model = appearance.model.map(|_| model),
						|layer| GraphOperationMessage::GradientModelSet { layer, model }.into(),
					);
				}
				GradientOptionsUpdate::Direction(direction) => {
					self.options.direction = direction;
					apply_gradient_choice(
						&mut self.data,
						context,
						responses,
						|appearance| appearance.direction.is_some_and(|current| current != direction),
						|appearance| appearance.direction = appearance.direction.map(|_| direction),
						|layer| GraphOperationMessage::GradientDirectionSet { layer, direction }.into(),
					);
				}
				GradientOptionsUpdate::ReverseStops => {
					apply_gradient_update(
						&mut self.data,
						context,
						responses,
						|_| true,
						|(gradient, appearance)| *gradient = gradient.reversed(appearance.settings.cyclic),
					);
				}
				GradientOptionsUpdate::ReverseDirection => apply_gradient_update(
					&mut self.data,
					context,
					responses,
					|_| true,
					|(_gradient, appearance)| {
						let reverse = DAffine2 {
							matrix2: -DMat2::IDENTITY,
							translation: DVec2::X,
						};
						appearance.transform *= reverse;
					},
				),
			},
			ToolMessage::Gradient(GradientToolMessage::StartTransactionForColorStop) => {
				if self.data.color_picker_transaction_open {
					responses.add(DocumentMessage::EndTransaction);
				}
				responses.add(DocumentMessage::StartTransaction);
				self.data.color_picker_transaction_open = true;
			}
			ToolMessage::Gradient(GradientToolMessage::CommitTransactionForColorStop) => {
				if self.data.color_picker_transaction_open {
					responses.add(DocumentMessage::EndTransaction);
					self.data.color_picker_transaction_open = false;
				}
			}
			ToolMessage::Gradient(GradientToolMessage::UpdateStopColor { color }) => {
				if let Some(stop_index) = self.data.color_picker_editing_color_stop
					&& let Some(selected_gradient) = &mut self.data.selected_gradient
					&& stop_index < selected_gradient.gradient.len()
				{
					selected_gradient.gradient.set_color(stop_index, color);
					selected_gradient.render_gradient(responses);
					responses.add(InspectorMessage::Refresh);
				}
			}
			ToolMessage::Gradient(GradientToolMessage::UpdateRamp { ramp }) => {
				let ramp = GradientRamp::from(&ramp);
				self.options.settings = GradientSettings::from(&ramp);
				apply_stops_update(&mut self.data, context, responses, Gradient::from(&ramp), self.options.settings);
			}
			ToolMessage::Gradient(GradientToolMessage::CloseStopColorPicker) => {
				if self.data.color_picker_transaction_open {
					responses.add(DocumentMessage::EndTransaction);
					self.data.color_picker_transaction_open = false;
				}
				self.data.color_picker_editing_color_stop = None;
			}
			ToolMessage::Gradient(GradientToolMessage::SwitchedToAnotherTool) => {
				// Returning to the tool starts fresh from the working colors
				self.data.default_gradient_stops = None;
			}
			ToolMessage::Gradient(GradientToolMessage::WorkingColorChanged) => {
				let primary = context.global_tool_data.primary_color;
				let secondary = context.global_tool_data.secondary_color;

				if self.data.primary_color != primary || self.data.secondary_color != secondary {
					self.data.primary_color = primary;
					self.data.secondary_color = secondary;

					if !self.data.has_selected_gradient {
						responses.add(ToolMessage::RefreshToolOptions);
					}
				}
			}
			_ => {
				let was_drawing = matches!(self.fsm_state, GradientToolFsmState::Drawing { .. });
				self.fsm_state.process_event(message, &mut self.data, context, &self.options, responses, false);

				// However a drag ends, its snapping gesture ends with it
				if was_drawing && !matches!(self.fsm_state, GradientToolFsmState::Drawing { .. }) {
					context.snap_session.end_gesture();
					responses.add(OverlaysMessage::Draw);
				}

				// Reading from the layer (not from the in-progress drag state) keeps the control bar widgets current across selection changes, not just drags
				let (current_layer, current_gradient) = current_layer_and_gradient(context.document);

				let mut needs_refresh = false;
				if let Some((_gradient, appearance)) = &current_gradient {
					if self.options.gradient_form != appearance.gradient_form || self.options.curvature_source != appearance.curvature_source {
						self.options.gradient_form = appearance.gradient_form;
						self.options.curvature_source = appearance.curvature_source;
						needs_refresh = true;
					}
					if self.options.settings != appearance.settings {
						self.options.settings = appearance.settings;
						needs_refresh = true;
					}

					let (model, direction) = (appearance.model.unwrap_or(self.options.model), appearance.direction.unwrap_or(self.options.direction));
					let (model_from_graph, direction_from_graph) = (appearance.model.is_none(), appearance.direction.is_none());
					if (self.options.model, self.options.direction, self.options.model_from_graph, self.options.direction_from_graph) != (model, direction, model_from_graph, direction_from_graph) {
						(self.options.model, self.options.direction) = (model, direction);
						(self.options.model_from_graph, self.options.direction_from_graph) = (model_from_graph, direction_from_graph);
						needs_refresh = true;
					}
				} else if self.options.curvature_source != CurvatureSource::Form || self.options.model_from_graph || self.options.direction_from_graph {
					// With no gradient selected, the radios show what a new one gets
					self.options.curvature_source = CurvatureSource::Form;
					(self.options.model_from_graph, self.options.direction_from_graph) = (false, false);
					needs_refresh = true;
				}

				let has_gradient = current_gradient.is_some();
				if has_gradient != self.data.has_selected_gradient {
					self.data.has_selected_gradient = has_gradient;
					needs_refresh = true;
				}

				let new_stops = current_gradient.as_ref().map(|(gradient, _appearance)| gradient.clone());
				if self.data.current_gradient_stops != new_stops {
					self.data.current_gradient_stops = new_stops;
					needs_refresh = true;
				}

				let new_orientation = match (current_layer, &current_gradient) {
					(Some(layer), Some((_gradient, appearance))) => {
						let transform = gradient_to_viewport_transform(layer, context.document) * appearance.transform;
						graph_modification_utils::gradient_orientation_rightward(transform)
					}
					_ => true,
				};
				if new_orientation != self.data.gradient_orientation_rightward {
					self.data.gradient_orientation_rightward = new_orientation;
					needs_refresh = true;
				}

				if needs_refresh {
					responses.add(ToolMessage::RefreshToolOptions);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		let mut common = actions!(GradientToolMessageDiscriminant;
			PointerDown,
			PointerUp,
			PointerMove,
			DoubleClick,
			Abort,
		);

		// Only intercept Delete/Backspace (`DeleteStop`) while a deletable stop or midpoint is selected
		if self.data.selected_gradient.as_ref().is_some_and(|selected| !matches!(selected.dragging, GradientDragTarget::New)) {
			common.extend(actions!(GradientToolMessageDiscriminant; DeleteStop));
		}

		common
	}
}

impl LayoutHolder for GradientTool {
	fn layout(&self) -> Layout {
		let mut widgets: Vec<WidgetInstance> = Vec::new();

		let gradient_form_entries = RadioEntryData::list_from_choice_type(|gradient_form| {
			GradientToolMessage::UpdateOptions {
				options: GradientOptionsUpdate::Form(gradient_form),
			}
			.into()
		});
		let selected_form = (self.options.curvature_source == CurvatureSource::Form).then_some(self.options.gradient_form as u32);
		let gradient_form = RadioInput::new(gradient_form_entries)
			.selected_index(selected_form)
			.disabled(self.options.curvature_source == CurvatureSource::Graph)
			.widget_instance();

		// Display priority: the selected layer's stops, then any user-customized tool default, then the working colors
		let stops_value = self
			.data
			.current_gradient_stops
			.clone()
			.or_else(|| self.data.default_gradient_stops.clone())
			.unwrap_or_else(|| working_color_gradient(self.data.primary_color, self.data.secondary_color));
		let stops_widget = ColorInput::new(FillChoice::Gradient(GradientRamp::from(&stops_value).with_settings(self.options.settings)))
			.allow_none(false)
			.narrow(true)
			.tooltip_label("Gradient Stops")
			.tooltip_description("Edit the gradient's color stops.")
			.on_update(|input: &ColorInput| {
				let ramp = input.value.as_gradient().cloned().unwrap_or_default();
				GradientToolMessage::UpdateRamp { ramp }.into()
			})
			.on_commit(|_| DocumentMessage::AddTransaction.into())
			.widget_instance();

		let reverse_stops = IconButton::new("Reverse", 24)
			.tooltip_label("Reverse Stops")
			.tooltip_description("Reverse the gradient color stops.")
			.disabled(!self.data.has_selected_gradient)
			.on_update(|_| {
				GradientToolMessage::UpdateOptions {
					options: GradientOptionsUpdate::ReverseStops,
				}
				.into()
			})
			.widget_instance();

		let reverse_direction_icon = if self.data.gradient_orientation_rightward {
			"ReverseRadialGradientToRight"
		} else {
			"ReverseRadialGradientToLeft"
		};
		let reverse_direction = IconButton::new(reverse_direction_icon, 24)
			.tooltip_label("Reverse Direction")
			.tooltip_description(reverse_direction_tooltip_description(self.options.gradient_form))
			.disabled(!self.data.has_selected_gradient)
			.on_update(|_| {
				GradientToolMessage::UpdateOptions {
					options: GradientOptionsUpdate::ReverseDirection,
				}
				.into()
			})
			.widget_instance();

		let direction_entries = RadioEntryData::list_from_choice_type(|direction| {
			GradientToolMessage::UpdateOptions {
				options: GradientOptionsUpdate::Direction(direction),
			}
			.into()
		});
		let direction = RadioInput::new(direction_entries)
			.selected_index((!self.options.direction_from_graph).then_some(self.options.direction as u32))
			.disabled(self.options.direction_from_graph)
			.widget_instance();

		// Each model draws the forms and end circles sharing a center alike, which its tooltip says since it stays enabled for them
		let model_entries = RadioEntryData::list_from_choice_type(|model| {
			GradientToolMessage::UpdateOptions {
				options: GradientOptionsUpdate::Model(model),
			}
			.into()
		})
		.into_iter()
		.map(|entry| {
			let description = format!(
				"{}\n\nThe linear and radial forms, and end circles sharing a center, look the same in either model.",
				entry.tooltip_description
			);
			entry.tooltip_description(description)
		})
		.collect();
		let model = RadioInput::new(model_entries)
			.selected_index((!self.options.model_from_graph).then_some(self.options.model as u32))
			.disabled(self.options.model_from_graph)
			.widget_instance();

		widgets.extend([
			stops_widget,
			Separator::new(SeparatorStyle::Related).widget_instance(),
			reverse_stops,
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			gradient_form,
			Separator::new(SeparatorStyle::Related).widget_instance(),
			reverse_direction,
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			direction,
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			model,
		]);

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GradientToolFsmState {
	Ready { hovering: GradientHoverTarget, selected: GradientSelectedTarget },
	Drawing { drag_hint: GradientDragHintState },
}

impl Default for GradientToolFsmState {
	fn default() -> Self {
		Self::Ready {
			hovering: GradientHoverTarget::None,
			selected: GradientSelectedTarget::None,
		}
	}
}

/// The gradient a new one starts as unless its stops were customized, running primary → secondary so the default
/// working colors (primary = black, secondary = white) produce the expected black-to-white gradient.
fn working_color_gradient(primary: Color, secondary: Color) -> Gradient {
	Gradient::new([
		GradientStop {
			position: 0.,
			midpoint: 0.5,
			color: primary,
		},
		GradientStop {
			position: 1.,
			midpoint: 0.5,
			color: secondary,
		},
	])
}

/// Computes the transform from gradient space to viewport space.
fn gradient_to_viewport_transform(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> DAffine2 {
	graph_modification_utils::gradient_to_viewport_transform(layer, &document.network_interface)
}

/// Viewport positions of the gradient's start (unit param 0) and end (unit param 1) handles.
fn gradient_handle_positions(unit_to_viewport: DAffine2) -> (DVec2, DVec2) {
	(unit_to_viewport.transform_point2(DVec2::ZERO), unit_to_viewport.transform_point2(DVec2::X))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum GradientSource {
	Direct,
	Chain,
}

/// Get the gradient with appearance information from Fill node values, or the chain connected to Fill node / layer.
fn resolve_gradient(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<(Gradient, GradientAppearance, GradientSource)> {
	if let Some(stops) = get_gradient_stops(layer, network_interface) {
		// A Fill node holding a direct gradient value decodes through the shared reader
		if let Some(fill_id) = get_fill_node_id_with_direct_fill_input(layer, network_interface) {
			let fill_node = network_interface.document_network().nodes.get(&fill_id)?;
			let gradient = graph_modification_utils::read_fill_node_gradient(fill_node, || network_interface.document_metadata().nonzero_bounding_box(layer))?;

			let (gradient_form, curvature_source) = CurvatureSource::of(gradient.curvatures);
			return Some((
				gradient.stops,
				GradientAppearance {
					gradient_form,
					curvature_source,
					curvatures: drawn_curvatures(gradient.curvatures, gradient_form),
					model: gradient.model,
					direction: gradient.direction,
					settings: gradient.settings,
					transform: gradient.transform,
					transform_is_wired: !gradient.transform_is_value,
				},
				GradientSource::Direct,
			));
		}

		// Then, try to construct a gradient out of a chain, which is directly connected to a Fill node or a layer
		let appearance = read_gradient_chain_state(layer, network_interface);
		Some((stops, appearance, GradientSource::Chain))
	} else {
		None
	}
}

#[derive(Clone, Copy, Debug, Default)]
struct GradientAppearance {
	transform: DAffine2,
	/// Whether a wire feeds the transform of the Fill node holding it, which leaves the tool unable to write it.
	transform_is_wired: bool,
	gradient_form: GradientForm,
	/// Where its curvatures come from. Unless they make `gradient_form`, the tool draws the linear form's controls.
	// TODO: Draw the stops and midpoints of custom curvatures where their contours cross the line, since the ramp can then span just part of it
	curvature_source: CurvatureSource,
	/// The start and end curvatures it's drawn with, each wrapped into the range starting at -1. Those of its form when fed from the graph.
	curvatures: [f64; 2],
	/// Its model and direction, each unless the graph feeds it.
	model: Option<GradientModel>,
	direction: Option<GradientDirection>,
	settings: GradientSettings,
}

impl GradientAppearance {
	/// Whether the tool may move the focus of these curvatures, which takes writing both the end curvature and the transform.
	fn can_move_focus(&self, curvatures: [f64; 2]) -> bool {
		self.has_editable_curvatures() && !self.transform_is_wired && has_focus(curvatures)
	}

	/// Whether the tool may adjust its curvatures, which takes ones not fed from the graph.
	fn has_editable_curvatures(&self) -> bool {
		self.curvature_source != CurvatureSource::Graph
	}
}

/// Where a gradient's curvatures come from, as told by its 'Gradient Curvature' node or the Fill node holding it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum CurvatureSource {
	/// They make the form, or there's no node and the form's are implied.
	#[default]
	Form,
	/// They're values that make neither form.
	Custom,
	/// They're fed from the graph or exposed, so only the graph can change them.
	Graph,
}

impl CurvatureSource {
	/// The form some curvatures make (linear if neither) and where they come from, given them unless the graph feeds them.
	fn of(curvatures: Option<[f64; 2]>) -> (GradientForm, Self) {
		let form = curvatures.and_then(GradientForm::from_curvatures);
		let source = match (curvatures, form) {
			(None, _) => Self::Graph,
			(Some(_), None) => Self::Custom,
			(Some(_), Some(_)) => Self::Form,
		};
		(form.unwrap_or_default(), source)
	}
}

/// The curvatures a gradient is drawn with: its `curvatures` each wrapped into the range starting at -1, or its form's where the graph feeds them.
fn drawn_curvatures(curvatures: Option<[f64; 2]>, gradient_form: GradientForm) -> [f64; 2] {
	curvatures.map_or(gradient_form.curvatures(), |curvatures| curvatures.map(|curvature| wrapped_curvature(curvature, 0.)))
}

/// Resolve the gradient transform, form, and spread by walking the chain feeding the layer.
fn read_gradient_chain_state(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> GradientAppearance {
	let target_input = gradient_chain_target_input(layer, network_interface);
	let walk_from = network_interface.upstream_output_connector(&target_input, &[]).and_then(|out| out.node_id()).unwrap_or(layer.to_node());

	let transform_reference = DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER);
	let gradient_curvature_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_curvature::IDENTIFIER);
	let gradient_model_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_model::IDENTIFIER);
	let gradient_direction_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_direction::IDENTIFIER);

	let mut transforms_downstream_to_upstream: Vec<DAffine2> = Vec::new();
	let mut gradient_form: Option<GradientForm> = None;
	let mut curvature_source = CurvatureSource::Form;
	let mut curvatures: Option<[f64; 2]> = None;
	// The most downstream enabled node of each sets the model and direction, each `None` where the graph feeds its value
	let mut model: Option<Option<GradientModel>> = None;
	let mut direction: Option<Option<GradientDirection>> = None;

	for node_id in network_interface
		.upstream_flow_back_from_nodes(vec![walk_from], &[], FlowType::HorizontalFlow)
		.skip_while(|node_id| network_interface.is_layer(node_id, &[]))
		.take_while(|node_id| !network_interface.is_layer(node_id, &[]))
	{
		let Some(reference) = network_interface.reference(&node_id, &[]) else { continue };
		let Some(document_node) = network_interface.document_network().nodes.get(&node_id) else {
			continue;
		};

		if reference == transform_reference {
			transforms_downstream_to_upstream.push(read_transform_node_value(&document_node.inputs));
		} else if reference == gradient_curvature_reference && gradient_form.is_none() {
			curvatures = graph_modification_utils::gradient_curvature_values(document_node);
			let (form, source) = CurvatureSource::of(curvatures);
			(gradient_form, curvature_source) = (Some(form), source);
		} else if reference == gradient_model_reference && model.is_none() && network_interface.is_visible(&node_id, &[]) {
			model = Some(
				match document_node.input(graphene_std::math_nodes::gradient_model::ModelInput).and_then(|input| input.as_non_exposed_value()) {
					Some(&TaggedValue::GradientModel(value)) => Some(value),
					_ => None,
				},
			);
		} else if reference == gradient_direction_reference && direction.is_none() && network_interface.is_visible(&node_id, &[]) {
			direction = Some(
				match document_node
					.input(graphene_std::math_nodes::gradient_direction::DirectionInput)
					.and_then(|input| input.as_non_exposed_value())
				{
					Some(&TaggedValue::GradientDirection(value)) => Some(value),
					_ => None,
				},
			);
		}
	}

	// Iteration order [T_n, ..., T_1] is the matrix-product order, so the fold yields T_n * ... * T_1
	let composed_transform = transforms_downstream_to_upstream.into_iter().fold(DAffine2::IDENTITY, |acc, matrix| acc * matrix);

	let gradient_form = gradient_form.unwrap_or_default();
	GradientAppearance {
		transform: composed_transform,
		transform_is_wired: false,
		gradient_form,
		curvature_source,
		curvatures: drawn_curvatures(curvatures, gradient_form),
		model: model.unwrap_or(Some(GradientModel::default())),
		direction: direction.unwrap_or(Some(GradientDirection::default())),
		settings: get_chain_source_gradient_settings(layer, network_interface).unwrap_or_default(),
	}
}

/// Reconstruct the `DAffine2` produced by a 'Transform' node from its translation, rotation, scale, and skew inputs.
fn read_transform_node_value(inputs: &[graph_craft::document::NodeInput]) -> DAffine2 {
	let translation = inputs
		.get(1)
		.and_then(|input| input.as_value())
		.and_then(|value| if let TaggedValue::DVec2(v) = value { Some(*v) } else { None })
		.unwrap_or(DVec2::ZERO);
	let rotation_degrees = inputs
		.get(2)
		.and_then(|input| input.as_value())
		.and_then(|value| if let TaggedValue::Number(v) = value { Some(*v) } else { None })
		.unwrap_or(0.);
	let scale = inputs
		.get(3)
		.and_then(|input| input.as_value())
		.and_then(|value| if let TaggedValue::DVec2(v) = value { Some(*v) } else { None })
		.unwrap_or(DVec2::ONE);
	let skew = inputs
		.get(4)
		.and_then(|input| input.as_value())
		.and_then(|value| if let TaggedValue::DVec2(v) = value { Some(*v) } else { None })
		.unwrap_or(DVec2::ZERO);

	let trs = DAffine2::from_scale_angle_translation(scale, rotation_degrees.to_radians(), translation);
	let skew_matrix = DAffine2::from_cols_array(&[1., skew.y.to_radians().tan(), skew.x.to_radians().tan(), 1., 0., 0.]);
	trs * skew_matrix
}

/// A cyclic gradient's wrapped interval as `(start, end)` along the gradient line, where `end` runs past 1 by however far
/// the interval continues beyond the boundary to reach the first stop.
fn wrapped_interval_span(gradient: &Gradient) -> (f64, f64) {
	(gradient.position(gradient.len() - 1, true), gradient.position(0, true) + 1.)
}

/// The gradient's visible midpoint diamonds as `(owning stop index, position along the gradient line)`, omitting those the dots of its stops and endpoints
/// would mostly cover at this viewport length of its line. A cyclic gradient's wrapped interval adds a final diamond owned by the last stop.
fn midpoint_diamonds(gradient: &Gradient, settings: GradientSettings, viewport_line_length: f64) -> Vec<(usize, f64)> {
	// A stepped ramp jumps at its stops, so no midpoint has anything to bias
	if settings.interpolation == GradientInterpolation::Stepped {
		return Vec::new();
	}

	let gradient_cyclic = settings.cyclic;
	let mut diamonds = Vec::with_capacity(gradient.len());
	for index in 0..gradient.len().saturating_sub(1) {
		let left = gradient.position(index, gradient_cyclic);
		let right = gradient.position(index + 1, gradient_cyclic);
		diamonds.push((index, left + gradient.midpoint(index) * (right - left)));
	}
	if gradient_cyclic && gradient.len() >= 2 {
		let last = gradient.len() - 1;
		let (left, right) = wrapped_interval_span(gradient);
		diamonds.push((last, (left + gradient.midpoint(last) * (right - left)).rem_euclid(1.)));
	}

	// Each dot, drawn above the diamonds, mostly covers one whose center its edge comes within half the diamond's half-width of
	let stops = (0..gradient.len()).map(|index| (gradient.position(index, gradient_cyclic), GRADIENT_STOP_RADIUS));
	let dots = stops.chain([(0., GRADIENT_STOP_RADIUS / 2.), (1., GRADIENT_STOP_RADIUS / 2.)]).collect::<Vec<_>>();
	let covered = |position: f64| {
		dots.iter()
			.any(|&(dot, radius)| (position - dot).abs() * viewport_line_length - radius < GRADIENT_MIDPOINT_DIAMOND_HALF_WIDTH / 2.)
	};
	diamonds.retain(|&(_, position)| !covered(position));

	diamonds
}

/// A stop, endpoint, or midpoint diamond on a gradient line, which a press can take hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineHandle {
	Stop(usize),
	Endpoint(GradientEnd),
	Midpoint(usize),
}

/// What a press at `mouse` takes hold of among a gradient line's stops, endpoints, and visible midpoint diamonds, each measured against its nominal outline:
/// the one the pointer is inside (the nearest center where inside several), or else the one with the nearest outline among those within reach.
fn line_handle_at(start: DVec2, end: DVec2, gradient: &Gradient, settings: GradientSettings, mouse: DVec2) -> Option<LineHandle> {
	let (stop_reach, diamond_reach) = (MANIPULATOR_GROUP_MARKER_SIZE * 2., GRADIENT_MIDPOINT_DIAMOND_HALF_HEIGHT + 1.);

	// Each candidate with its center, nominal radius, and reach, where an endpoint without a stop of its own is drawn as a smaller dot
	let at_end = |position: f64| (0..gradient.len()).any(|index| (gradient.position(index, settings.cyclic) - position).abs() < f64::EPSILON * 1000.);
	let endpoint_radius = |position: f64| if at_end(position) { GRADIENT_STOP_RADIUS } else { GRADIENT_STOP_RADIUS / 2. };
	let stops = (0..gradient.len()).map(|index| (LineHandle::Stop(index), start.lerp(end, gradient.position(index, settings.cyclic)), GRADIENT_STOP_RADIUS, stop_reach));
	let endpoints = [
		(LineHandle::Endpoint(GradientEnd::Start), start, endpoint_radius(0.), stop_reach),
		(LineHandle::Endpoint(GradientEnd::End), end, endpoint_radius(1.), stop_reach),
	];
	let diamonds = midpoint_diamonds(gradient, settings, start.distance(end))
		.into_iter()
		.map(|(index, position)| (LineHandle::Midpoint(index), start.lerp(end, position), GRADIENT_MIDPOINT_DIAMOND_RADIUS, diamond_reach));
	let candidates = stops
		.chain(endpoints)
		.chain(diamonds)
		.map(|(handle, center, radius, reach)| (handle, center.distance(mouse), radius, reach))
		.filter(|&(_, distance, _, reach)| distance < reach)
		.collect::<Vec<_>>();

	let inside = candidates.iter().filter(|&&(_, distance, radius, _)| distance <= radius).min_by(|a, b| a.1.total_cmp(&b.1));
	let nearest_outline = || candidates.iter().min_by(|a, b| (a.1 - a.2).total_cmp(&(b.1 - b.2)));
	inside.or_else(nearest_outline).map(|&(handle, ..)| handle)
}

/// Maps a pointer's unclamped position along the gradient line to a midpoint ratio within the interval owned by the
/// stop at `index`, or `None` when that interval has no width. The wrapped interval continues past the line's end,
/// so overdragging keeps tracking with the line's length as an offset.
fn midpoint_ratio_at(gradient: &Gradient, index: usize, gradient_cyclic: bool, position_along_line: f64) -> Option<f64> {
	let is_wrapped_interval = gradient_cyclic && index + 1 == gradient.len();
	let (left, right) = if is_wrapped_interval {
		wrapped_interval_span(gradient)
	} else {
		(gradient.position(index, gradient_cyclic), gradient.position(index + 1, gradient_cyclic))
	};

	let span = right - left;
	if span <= 0. {
		return None;
	}

	let first = gradient.position(0, gradient_cyclic);
	let dead_zone_split = match (is_wrapped_interval, left >= 1., first > 0.) {
		(true, true, _) => f64::INFINITY,
		(true, false, true) => (first + left) / 2.,
		_ => f64::NEG_INFINITY,
	};

	let local = if position_along_line < dead_zone_split {
		position_along_line + 1. - left
	} else {
		position_along_line - left
	};

	Some((local / span).clamp(GRADIENT_MIDPOINT_MIN, GRADIENT_MIDPOINT_MAX))
}

/// The color each end's contour gizmos are drawn in.
fn contour_color(end: GradientEnd) -> &'static str {
	match end {
		GradientEnd::Start => COLOR_OVERLAY_BLUE,
		GradientEnd::End => COLOR_OVERLAY_MAGENTA,
	}
}

/// How far from its endpoint a contour is drawn along its length, which reaches past the farthest corner of the viewport.
fn contour_reach(viewport: &ViewportMessageHandler, endpoint: DVec2) -> f64 {
	let size = viewport.size().into_dvec2();
	endpoint.distance(size / 2.) + size.length()
}

/// The center dot of this end's contour in the viewport, if it's a circle rather than a line or a point (whose center is its endpoint).
fn contour_center_dot(end: GradientEnd, curvature: f64, unit_to_viewport: DAffine2) -> Option<DVec2> {
	let center = contour_center(end, curvature).filter(|&center| center != end.endpoint())?;
	Some(unit_to_viewport.transform_point2(center))
}

/// Whether a press at `mouse` takes hold of something on the gradient line: a stop, an endpoint, a midpoint diamond, or the point a stop would be inserted.
fn line_takes_press(start: DVec2, end: DVec2, gradient: &Gradient, settings: GradientSettings, mouse: DVec2) -> bool {
	line_handle_at(start, end, gradient, settings, mouse).is_some() || calculate_insertion(start, end, gradient, settings, mouse).is_some()
}

/// The gizmo handle a press at `mouse` takes hold of on a gradient with these curvatures: the nearest of the aspect handles and (if the curvatures
/// are `editable`) the center dots within reach, or else the nearest semi-minor axis line, or else rim. None where the press `yields_to_line`.
fn gizmo_handle_at(mouse: DVec2, unit_to_viewport: DAffine2, curvatures: [f64; 2], editable: bool, yields_to_line: bool, viewport: &ViewportMessageHandler) -> Option<GradientDragTarget> {
	if yields_to_line {
		return None;
	}
	let ends = [GradientEnd::Start, GradientEnd::End];
	let axes = drawn_aspect_axes(curvatures, unit_to_viewport).collect::<Vec<_>>();

	let aspects = axes.iter().filter(|axis| axis.has_handle).map(|axis| (GradientDragTarget::Aspect(axis.end, axis.side), axis.tip));
	let centers = ends
		.into_iter()
		.filter(|_| editable)
		.filter_map(|end| Some((GradientDragTarget::ContourCenter(end), contour_center_dot(end, curvatures[end.index()], unit_to_viewport)?)));
	let nearest_dot = centers
		.chain(aspects)
		.map(|(target, position)| (target, position.distance(mouse)))
		.filter(|&(_, distance)| distance < MANIPULATOR_GROUP_MARKER_SIZE * 2.)
		.min_by(|(_, a), (_, b)| a.total_cmp(b));
	if let Some((target, _)) = nearest_dot {
		return Some(target);
	}
	if !editable {
		return None;
	}

	// The semi-minor axis lines, which slide their circle's center as its dot does, come before the rims
	let nearest_axis = axes
		.iter()
		.filter_map(|axis| Some((axis.end, distance_to_polyline(&[axis.center, axis.tip], mouse)?)))
		.filter(|&(_, distance)| distance < GRADIENT_CONTOUR_RIM_GRAB_DISTANCE)
		.min_by(|(_, a), (_, b)| a.total_cmp(b));
	if let Some((end, _)) = nearest_axis {
		return Some(GradientDragTarget::ContourAxis(end));
	}

	ends.into_iter()
		.filter_map(|end| {
			let endpoint = unit_to_viewport.transform_point2(end.endpoint());
			let reach = contour_reach(viewport, endpoint).max(2. * endpoint.distance(mouse));
			let rim = contour_polyline(end, curvatures[end.index()], unit_to_viewport, reach);
			Some((end, distance_to_polyline(&rim, mouse)?))
		})
		.filter(|&(_, distance)| distance < GRADIENT_CONTOUR_RIM_GRAB_DISTANCE)
		.min_by(|(_, a), (_, b)| a.total_cmp(b))
		.map(|(end, _)| GradientDragTarget::ContourRim(end))
}

/// The curvature a drag of a contour's center dot, semi-minor axis line, or rim to `mouse`, pressed at `press` while its end had `initial_curvature`, gives
/// its end, snapped onto a line or a point within a few pixels of making one. A point keeps the sign of the curvatures it shrank from.
fn dragged_contour_curvature(target: GradientDragTarget, mouse: DVec2, press: DVec2, initial_curvature: f64, unit_to_viewport: DAffine2) -> Option<f64> {
	let endpoint = |end: GradientEnd| unit_to_viewport.transform_point2(end.endpoint());
	let point_curvature = |curvature: f64| if curvature < 0. { -1. } else { 1. };

	// The curvature centering the contour at this position along the gradient line, shrinking it to a point within a few pixels of its endpoint
	let slid_center_curvature = |end: GradientEnd, axis_position: f64| {
		let curvature = center_curvature(end, axis_position);
		let snapped = unit_to_viewport.transform_point2(DVec2::new(axis_position, 0.)).distance(endpoint(end)) < GRADIENT_CONTOUR_SNAP_DISTANCE;
		if snapped { point_curvature(curvature) } else { curvature }
	};

	match target {
		// The center slides to where the pointer projects onto the gradient line
		GradientDragTarget::ContourCenter(end) => {
			let (start_point, end_point) = gradient_handle_positions(unit_to_viewport);
			let axis_position = (mouse - start_point).dot(end_point - start_point) / start_point.distance_squared(end_point);
			axis_position.is_finite().then(|| slid_center_curvature(end, axis_position))
		}
		// A semi-minor axis line slides the center along with the pointer, moving parallel to that axis from wherever along it the press began
		GradientDragTarget::ContourAxis(end) => {
			let to_unit = unit_to_viewport.inverse();
			let axis_position = contour_center(end, initial_curvature)?.x + to_unit.transform_point2(mouse).x - to_unit.transform_point2(press).x;
			axis_position.is_finite().then(|| slid_center_curvature(end, axis_position))
		}
		// The rim resizes about its endpoint to keep the place on it the press took hold of nearest the pointer, or passes through the pointer if it was flat
		GradientDragTarget::ContourRim(end) => {
			let (radius, place) = match rim_resized_toward(end, initial_curvature, press, mouse, unit_to_viewport) {
				Some(resized) => resized,
				None => (curvature_radius(rim_curvature(end, unit_to_viewport.inverse().transform_point2(mouse))?), mouse),
			};

			// That place reaching the endpoint makes a point there, and the pointer reaching the line across the gradient line through the endpoint,
			// clear of the endpoint, flattens the contour into it
			let offset = mouse - endpoint(end);
			let across = unit_to_viewport.transform_vector2(DVec2::Y).try_normalize()?;
			if place.distance(endpoint(end)) < GRADIENT_CONTOUR_SNAP_DISTANCE {
				return Some(point_curvature(radius));
			}
			if offset.perp_dot(across).abs() < GRADIENT_CONTOUR_SNAP_DISTANCE && offset.length() >= MANIPULATOR_GROUP_MARKER_SIZE * 2. {
				return Some(0.);
			}

			Some(radius_curvature(radius))
		}
		_ => None,
	}
}

/// Zeroes the curvature of this end of the layer's gradient, making its contour a line, as one step in the history.
fn straighten_contour(layer: LayerNodeIdentifier, end: GradientEnd, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	let Some((_, appearance, _)) = resolve_gradient(layer, &document.network_interface) else {
		return;
	};
	if !appearance.has_editable_curvatures() || appearance.curvatures[end.index()] == 0. {
		return;
	}

	let mut curvatures = appearance.curvatures;
	curvatures[end.index()] = 0.;

	responses.add(DocumentMessage::StartTransaction);
	responses.add(GraphOperationMessage::GradientCurvatureSet { layer, curvatures });
	responses.add(DocumentMessage::EndTransaction);
	responses.add(InspectorMessage::Refresh);
}

/// Draws the dashed contour through each end of a gradient with these curvatures, and the center dot of each that's a circle,
/// emphasizing the hovered or dragged handle.
fn draw_contour_gizmos(overlay_context: &mut OverlayContext, unit_to_viewport: DAffine2, curvatures: [f64; 2], emphasized: Option<(GradientDragTarget, GizmoEmphasis)>) {
	for end in [GradientEnd::Start, GradientEnd::End] {
		let curvature = curvatures[end.index()];
		let color = contour_color(end);
		let emphasis = |target: GradientDragTarget| match emphasized {
			Some((emphasized_target, emphasis)) if emphasized_target == target => emphasis,
			_ => GizmoEmphasis::Regular,
		};

		let endpoint = unit_to_viewport.transform_point2(end.endpoint());
		let rim = contour_polyline(end, curvature, unit_to_viewport, contour_reach(&overlay_context.viewport, endpoint));
		match emphasis(GradientDragTarget::ContourRim(end)) {
			GizmoEmphasis::Regular => overlay_context.dashed_polyline(&rim, Some(color), Some(8.), Some(6.), None),
			GizmoEmphasis::Hovered | GizmoEmphasis::Active => overlay_context.dashed_polyline(&rim, Some(color), None, None, None),
		}

		if let Some(center) = contour_center_dot(end, curvature, unit_to_viewport) {
			let (radius, stroke) = match emphasis(GradientDragTarget::ContourCenter(end)) {
				GizmoEmphasis::Regular => (3., color),
				GizmoEmphasis::Hovered => (4., color),
				GizmoEmphasis::Active => (4., COLOR_OVERLAY_WHITE),
			};
			overlay_context.circle(center, radius, Some(color), Some(stroke));
		}
	}
}

/// One side of an end circle's semi-minor axis as drawn in the viewport, from the circle's center a radius across the gradient line to the aspect handle
/// at its tip, or lengthened to the minimum where that's shorter, which leaves no handle since so short a lever would stretch too sharply.
struct DrawnAxis {
	end: GradientEnd,
	side: LineSide,
	center: DVec2,
	tip: DVec2,
	has_handle: bool,
}

/// The semi-minor axes drawn to each side of each end of a gradient with these curvatures that's a circle or a point.
fn drawn_aspect_axes(curvatures: [f64; 2], unit_to_viewport: DAffine2) -> impl Iterator<Item = DrawnAxis> {
	[GradientEnd::Start, GradientEnd::End].into_iter().flat_map(move |end| {
		let curvature = curvatures[end.index()];
		[LineSide::Positive, LineSide::Negative].into_iter().filter_map(move |side| {
			let center = unit_to_viewport.transform_point2(contour_center(end, curvature)?);
			let handle = aspect_axis(end, curvature, side).map(|[_, handle]| unit_to_viewport.transform_point2(handle));

			let (tip, has_handle) = match handle.filter(|handle| handle.distance(center) >= GRADIENT_SEMI_MINOR_AXIS_MIN_LENGTH) {
				Some(handle) => (handle, true),
				None => {
					let across = unit_to_viewport.transform_vector2(DVec2::new(0., side.sign())).try_normalize()?;
					(center + across * GRADIENT_SEMI_MINOR_AXIS_MIN_LENGTH, false)
				}
			};
			Some(DrawnAxis { end, side, center, tip, has_handle })
		})
	})
}

/// Draws the semi-minor axes of a gradient with these curvatures, each a line dashed like its contour from the center outward in its contour's color.
/// Only those with aspect handles are drawn where the curvatures aren't `editable`, since the rest are only for sliding the center.
fn draw_aspect_axes(overlay_context: &mut OverlayContext, unit_to_viewport: DAffine2, curvatures: [f64; 2], editable: bool, emphasized: Option<(GradientDragTarget, GizmoEmphasis)>) {
	for axis in drawn_aspect_axes(curvatures, unit_to_viewport).filter(|axis| editable || axis.has_handle) {
		let color = Some(contour_color(axis.end));
		match emphasized {
			Some((target, _)) if target == GradientDragTarget::ContourAxis(axis.end) => overlay_context.line(axis.center, axis.tip, color, None),
			_ => overlay_context.dashed_line(axis.center, axis.tip, color, None, Some(8.), Some(6.), None),
		}
	}
}

/// Draws the handles stretching a gradient with these curvatures across its line, emphasizing the hovered or dragged one.
fn draw_aspect_handles(overlay_context: &mut OverlayContext, unit_to_viewport: DAffine2, curvatures: [f64; 2], emphasized: Option<(GradientDragTarget, GizmoEmphasis)>) {
	for axis in drawn_aspect_axes(curvatures, unit_to_viewport).filter(|axis| axis.has_handle) {
		let color = contour_color(axis.end);
		let emphasis = match emphasized {
			Some((target, emphasis)) if target == GradientDragTarget::Aspect(axis.end, axis.side) => emphasis,
			_ => GizmoEmphasis::Regular,
		};

		match emphasis {
			GizmoEmphasis::Regular => overlay_context.colored_manipulator_handle(axis.tip, false, color),
			GizmoEmphasis::Hovered => overlay_context.hover_manipulator_handle(axis.tip, false),
			GizmoEmphasis::Active => overlay_context.colored_manipulator_handle(axis.tip, true, color),
		}
	}
}

#[derive(PartialEq, Eq, Clone, Copy, Debug, Default)]
pub enum GradientDragTarget {
	Start,
	#[default]
	End,
	Stop(usize),
	Midpoint(usize),
	New,
	/// The center dot of an end's contour, sliding along the gradient line.
	ContourCenter(GradientEnd),
	/// The dashed rim of an end's contour, or its dashed line where it's flat.
	ContourRim(GradientEnd),
	/// A semi-minor axis line of an end's contour, sliding its center along the gradient line.
	ContourAxis(GradientEnd),
	/// The start point of a gradient whose start is a point and end is a circle, moving within the circle while it stays put.
	Focus,
	/// The handle at the end of an end circle's semi-minor axis to one side of the line, stretching the gradient across its line by scaling its perpendicular axis.
	Aspect(GradientEnd, LineSide),
}

impl GradientDragTarget {
	/// The end whose contour this curves, if it's a contour handle.
	fn contour_end(self) -> Option<GradientEnd> {
		match self {
			Self::ContourCenter(end) | Self::ContourAxis(end) | Self::ContourRim(end) => Some(end),
			_ => None,
		}
	}

	/// Whether dragging this changes the curvatures.
	fn changes_curvatures(self) -> bool {
		self.contour_end().is_some() || self == Self::Focus
	}
}

/// Contains information about the selected gradient handle
#[derive(Clone, Debug, Default)]
struct SelectedGradient {
	layer: Option<LayerNodeIdentifier>,
	dragging: GradientDragTarget,
	/// Transform from the geometry's local gradient space to viewport space.
	gradient_to_viewport_transform: DAffine2,
	gradient: Gradient,
	appearance: GradientAppearance,
	initial_gradient: Gradient,
	/// Transform from unit [0, 1] line to the geometry's local gradient space, the snapshot from `GradientAppearance.transform`.
	initial_gradient_transform: DAffine2,
	/// The snapshot of `GradientAppearance.curvatures`.
	initial_curvatures: [f64; 2],
	is_gradient_chain: bool,
}

fn calculate_insertion(start: DVec2, end: DVec2, stops: &Gradient, settings: GradientSettings, mouse: DVec2) -> Option<f64> {
	let gradient_direction = (end - start).try_normalize()?;
	let distance = (mouse - start).project_onto_normalized(gradient_direction).distance(mouse - start);
	let projection = gradient_direction.dot(mouse - start) / start.distance(end);

	// Not where a press would take hold of a stop, an endpoint, or a midpoint diamond
	let on_line = distance.abs() < SEGMENT_INSERTION_DISTANCE && (0. ..=1.).contains(&projection);
	(on_line && line_handle_at(start, end, stops, settings, mouse).is_none()).then_some(projection)
}

impl SelectedGradient {
	pub fn new(gradient: Gradient, appearance: GradientAppearance, source: GradientSource, layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Self {
		let gradient_to_viewport_transform = gradient_to_viewport_transform(layer, document);
		Self {
			layer: Some(layer),
			gradient_to_viewport_transform,
			gradient: gradient.clone(),
			appearance,
			dragging: GradientDragTarget::End,
			initial_gradient: gradient,
			initial_gradient_transform: appearance.transform,
			initial_curvatures: appearance.curvatures,
			is_gradient_chain: source == GradientSource::Chain,
		}
	}

	#[allow(clippy::too_many_arguments)]
	pub fn update_gradient(
		&mut self,
		mut mouse: DVec2,
		responses: &mut VecDeque<Message>,
		snap_rotate: bool,
		lock_angle: bool,
		gradient_form: GradientForm,
		drag_start: DVec2,
		press_unsnapped: DVec2,
		snap_session: &mut SnapSession,
		view: SnapView,
		gradient_angle: &mut f64,
	) {
		if mouse.distance(press_unsnapped) <= DRAG_THRESHOLD {
			// A new gradient's initial line is only a placeholder, so nothing is written until the drag passes the threshold
			if self.dragging != GradientDragTarget::New {
				self.gradient = self.initial_gradient.clone();
				self.appearance.transform = self.initial_gradient_transform;
				if self.dragging.changes_curvatures() {
					self.set_curvatures(self.initial_curvatures);
				}
				self.render_gradient(responses);
			}
			return;
		}

		self.appearance.gradient_form = gradient_form;

		let anchor_point = || {
			let (start, end) = self.viewport_handle_positions();
			if self.dragging == GradientDragTarget::Start {
				end
			} else if self.dragging == GradientDragTarget::New {
				drag_start
			} else {
				start
			}
		};

		if matches!(self.dragging, GradientDragTarget::End | GradientDragTarget::Start | GradientDragTarget::New | GradientDragTarget::Focus) {
			let document_to_viewport = view.document.metadata().document_to_viewport;
			let point = anchor_point();
			let delta = point - mouse;

			// Locking keeps the angle and Shift steps it, either way holding the end on that line through the other end
			let required = if self.dragging == GradientDragTarget::Focus {
				None
			} else if lock_angle || snap_rotate {
				let mut angle = DVec2::X.try_angle_to(delta).unwrap_or(*gradient_angle);

				if lock_angle {
					angle = *gradient_angle;
				} else if snap_rotate {
					let snap_resolution = view.document.snapping_state.angle_step_radians();
					angle = (angle / snap_resolution).round() * snap_resolution;
				}

				*gradient_angle = angle;

				let direction = document_to_viewport.inverse().transform_vector2(DVec2::from_angle(angle));
				Locus::line(document_to_viewport.inverse().transform_point2(point), direction)
			} else {
				if let Some(angle) = DVec2::X.try_angle_to(delta) {
					*gradient_angle = angle;
				}
				None
			};

			let pointer = document_to_viewport.inverse().transform_point2(mouse);
			let snapped = snap_session.snap_point(view, pointer, PointOptions { required, ..Default::default() });
			mouse = document_to_viewport.transform_point2(snapped);
		}

		let local_mouse = self.gradient_to_viewport_transform.inverse().transform_point2(mouse);
		let local_start = self.appearance.transform.transform_point2(DVec2::ZERO);
		let local_end = self.appearance.transform.transform_point2(DVec2::X);

		let old_transform = self.appearance.transform;
		let create_new_gradient_transform = |new_start: DVec2, new_end: DVec2| build_transform_with_y_preservation(old_transform, new_start, new_end);

		match self.dragging {
			GradientDragTarget::Start => {
				self.appearance.transform = create_new_gradient_transform(local_mouse, local_end);
			}
			GradientDragTarget::End => {
				self.appearance.transform = create_new_gradient_transform(local_start, local_mouse);
			}
			GradientDragTarget::New => {
				self.appearance.transform = create_new_gradient_transform(self.gradient_to_viewport_transform.inverse().transform_point2(drag_start), local_mouse);
			}
			GradientDragTarget::Focus => {
				let [start_curvature, end_curvature] = self.initial_curvatures;
				let initial_unit_to_viewport = self.gradient_to_viewport_transform * self.initial_gradient_transform;

				// The focus snaps onto the end circle's center, making the radial form
				let center = contour_center(GradientEnd::End, end_curvature).unwrap_or_default();
				let snapped = initial_unit_to_viewport.transform_point2(center).distance(mouse) < GRADIENT_CONTOUR_SNAP_DISTANCE;
				let focus = if snapped { center } else { initial_unit_to_viewport.inverse().transform_point2(mouse) };

				// Onto the center, the line keeps the direction it last had
				let direction = (self.initial_gradient_transform.inverse() * self.appearance.transform).transform_vector2(DVec2::X);
				if let Some(line) = refocused_line(focus, end_curvature, direction) {
					self.appearance.transform = transform_along(self.initial_gradient_transform, line);
					self.set_curvatures([start_curvature, line.end_curvature]);
				}
			}
			GradientDragTarget::Stop(stop) => {
				let (viewport_start, viewport_end) = self.viewport_handle_positions();

				let line_length = viewport_start.distance(viewport_end);
				if line_length < f64::EPSILON {
					self.render_gradient(responses);
					return;
				}

				let on_line = snap_onto_line(snap_session, view, mouse, viewport_start, viewport_end);
				let projected_mouse = view.document.metadata().document_to_viewport.transform_point2(on_line);

				let Some(gradient_direction) = (viewport_end - viewport_start).try_normalize() else {
					self.render_gradient(responses);
					return;
				};
				// Calculate the new position by finding the closest point on the line
				let new_pos = gradient_direction.dot(projected_mouse - viewport_start) / line_length;

				if !new_pos.is_finite() {
					self.render_gradient(responses);
					return;
				}

				// Allow dragging through other stops (they'll reorder via sort), but clamp near
				// the endpoints at 0 and 1 if a different color stop already occupies that position
				let min_gap = GRADIENT_STOP_MIN_VIEWPORT_GAP / line_length;
				let last_index = self.gradient.len() - 1;

				let gradient_cyclic = self.appearance.settings.cyclic;
				let has_other_stop_at_zero = stop != 0 && !self.gradient.is_empty() && self.gradient.position(0, gradient_cyclic).abs() < f64::EPSILON * 1000.;
				let has_other_stop_at_one = stop != last_index && !self.gradient.is_empty() && (1. - self.gradient.position(last_index, gradient_cyclic)).abs() < f64::EPSILON * 1000.;

				let left_bound = if has_other_stop_at_zero { min_gap } else { 0. };
				let right_bound = if has_other_stop_at_one { 1. - min_gap } else { 1. };

				let clamped = new_pos.clamp(left_bound, right_bound);
				self.gradient.set_position(stop, clamped, gradient_cyclic);
				let new_position = clamped;
				let new_color = self.gradient.color(stop).unwrap_or(Color::BLACK);

				self.gradient.sort(gradient_cyclic);
				if let Some(new_index) = (0..self.gradient.len()).position(|index| self.gradient.position(index, gradient_cyclic) == new_position && self.gradient.color(index) == Some(new_color)) {
					self.dragging = GradientDragTarget::Stop(new_index);
				}
			}
			GradientDragTarget::Midpoint(midpoint_index) => {
				let (viewport_start, viewport_end) = self.viewport_handle_positions();

				let line_length = viewport_start.distance(viewport_end);
				if line_length < f64::EPSILON {
					self.render_gradient(responses);
					return;
				}

				let on_line = snap_onto_line(snap_session, view, mouse, viewport_start, viewport_end);
				let projected_mouse = view.document.metadata().document_to_viewport.transform_point2(on_line);

				let Some(gradient_direction) = (viewport_end - viewport_start).try_normalize() else {
					self.render_gradient(responses);
					return;
				};
				// Calculate the position along the full gradient (0-1)
				let full_pos = gradient_direction.dot(projected_mouse - viewport_start) / line_length;

				if !full_pos.is_finite() {
					self.render_gradient(responses);
					return;
				}

				// Convert to a midpoint ratio within the interval owned by the dragged diamond's stop
				if let Some(midpoint_ratio) = midpoint_ratio_at(&self.gradient, midpoint_index, self.appearance.settings.cyclic, full_pos) {
					self.gradient.set_midpoint(midpoint_index, midpoint_ratio);
				}
			}
			GradientDragTarget::ContourCenter(end) | GradientDragTarget::ContourAxis(end) | GradientDragTarget::ContourRim(end) => {
				if let Some(curvature) = dragged_contour_curvature(self.dragging, mouse, press_unsnapped, self.initial_curvatures[end.index()], self.unit_to_viewport_transform()) {
					let mut curvatures = self.appearance.curvatures;
					curvatures[end.index()] = curvature;
					self.set_curvatures(curvatures);
				}
			}
			GradientDragTarget::Aspect(end, side) => {
				let pointer = self.gradient_to_viewport_transform.inverse().transform_point2(mouse);
				if let Some([_, handle]) = aspect_axis(end, self.appearance.curvatures[end.index()], side)
					&& let Some(transform) = stretched_transform(self.initial_gradient_transform, handle, pointer)
				{
					self.appearance.transform = transform;
				}
			}
		}
		self.render_gradient(responses);
	}

	/// Whether it can move its focus (a start point inside or beside an end circle) as the press found it.
	fn can_move_focus(&self) -> bool {
		self.appearance.can_move_focus(self.initial_curvatures)
	}

	/// The index of the color stop sitting at the end of the line being dragged, if any.
	fn end_stop_index(&self) -> Option<usize> {
		let end_position = match self.dragging {
			GradientDragTarget::Start => 0.,
			GradientDragTarget::End => 1.,
			_ => return None,
		};
		let cyclic = self.appearance.settings.cyclic;
		(0..self.gradient.len()).find(|&index| (self.gradient.position(index, cyclic) - end_position).abs() < f64::EPSILON * 1000.)
	}

	/// Leaves a copy of the stop being dragged at `origin` along the ramp where its drag began, or takes that copy back out, to match `wanted`.
	fn reconcile_duplicate(&mut self, origin: f64, duplicated: &mut bool, wanted: bool) {
		let GradientDragTarget::Stop(dragged) = self.dragging else { return };
		let cyclic = self.appearance.settings.cyclic;

		if wanted && !*duplicated {
			let Some(copy) = self.gradient.duplicate_stop(dragged, origin, cyclic) else { return };
			if copy <= dragged {
				self.dragging = GradientDragTarget::Stop(dragged + 1);
			}
			*duplicated = true;
		} else if !wanted && *duplicated {
			// The copy is the other stop of the dragged one's color still sitting where the drag began
			let color = self.gradient.color(dragged);
			let at_origin = |index: usize| (self.gradient.position(index, cyclic) - origin).abs() < f64::EPSILON * 1000.;
			if let Some(copy) = (0..self.gradient.len()).find(|&index| index != dragged && at_origin(index) && self.gradient.color(index) == color) {
				self.gradient.remove(copy);
				if copy < dragged {
					self.dragging = GradientDragTarget::Stop(dragged - 1);
				}
			}
			*duplicated = false;
		}
	}

	/// Set the curvatures, along with the form they make, if either.
	fn set_curvatures(&mut self, curvatures: [f64; 2]) {
		let form = GradientForm::from_curvatures(curvatures);

		self.appearance.curvatures = curvatures;
		self.appearance.gradient_form = form.unwrap_or_default();
		self.appearance.curvature_source = if form.is_some() { CurvatureSource::Form } else { CurvatureSource::Custom };
	}

	/// Update the layer fill to the current gradient
	pub fn render_gradient(&mut self, responses: &mut VecDeque<Message>) {
		if let Some(layer) = self.layer {
			// Curving a contour changes nothing else
			if self.dragging.contour_end().is_some() {
				responses.add(GraphOperationMessage::GradientCurvatureSet {
					layer,
					curvatures: self.appearance.curvatures,
				});
			} else if self.is_gradient_chain {
				// Only a new gradient takes its form from the tool, as the Properties panel may have adjusted an existing one after it was selected
				let write_form = self.dragging == GradientDragTarget::New;
				dispatch_gradient_chain_writes(layer, &self.gradient, self.appearance, write_form, responses);
			} else {
				// Only a new gradient takes its form from the tool, as with a chain
				responses.add(GraphOperationMessage::FillGradientSet {
					layer,
					gradient: self.gradient.clone(),
					gradient_form: (self.dragging == GradientDragTarget::New).then_some(self.appearance.gradient_form),
					gradient_settings: self.appearance.settings,
					transform: Some(self.appearance.transform),
				});
			}

			// Moving the focus re-aims the line and readjusts its end's curvature to keep the end circle
			if self.dragging == GradientDragTarget::Focus {
				responses.add(GraphOperationMessage::GradientCurvatureSet {
					layer,
					curvatures: self.appearance.curvatures,
				});
			}

			// Likewise, only a new gradient takes its model and direction from the tool
			if self.dragging == GradientDragTarget::New {
				dispatch_model_and_direction_writes(layer, self.appearance, responses);
			}
		}
	}

	fn unit_to_viewport_transform(&self) -> DAffine2 {
		self.gradient_to_viewport_transform * self.appearance.transform
	}

	fn viewport_handle_positions(&self) -> (DVec2, DVec2) {
		gradient_handle_positions(self.unit_to_viewport_transform())
	}

	/// What dragging this moves that could be snapped to. A layer drawing only its gradient has the gradient's line or circle as its geometry, which moves with either end.
	fn moving(&self, document: &DocumentMessageHandler) -> Moving {
		let gradient_value = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_value::IDENTIFIER);
		let moves_an_end = matches!(self.dragging, GradientDragTarget::Start | GradientDragTarget::End | GradientDragTarget::New | GradientDragTarget::Focus);
		let layer = self
			.layer
			.filter(|&layer| moves_an_end && graph_modification_utils::is_layer_fed_by_node_of_name(layer, &document.network_interface, &gradient_value));

		Moving {
			layers: layer.into_iter().collect(),
			..Default::default()
		}
	}
}

/// Write a gradient's model and direction, each unless the graph feeds it, to the Fill node holding it or the chain feeding the layer.
fn dispatch_model_and_direction_writes(layer: LayerNodeIdentifier, appearance: GradientAppearance, responses: &mut VecDeque<Message>) {
	if let Some(model) = appearance.model {
		responses.add(GraphOperationMessage::GradientModelSet { layer, model });
	}
	if let Some(direction) = appearance.direction {
		responses.add(GraphOperationMessage::GradientDirectionSet { layer, direction });
	}
}

/// Send the per-attribute graph operations that mirror the in-memory `Gradient` onto the chain feeding the layer, including its form's curvatures if `write_form` is set.
fn dispatch_gradient_chain_writes(layer: LayerNodeIdentifier, gradient: &Gradient, appearance: GradientAppearance, write_form: bool, responses: &mut VecDeque<Message>) {
	responses.add(GraphOperationMessage::GradientCyclicSet {
		layer,
		gradient_cyclic: appearance.settings.cyclic,
	});
	responses.add(GraphOperationMessage::GradientStopsSet { layer, stops: gradient.clone() });
	responses.add(GraphOperationMessage::GradientPositionsSet {
		layer,
		positions: gradient.nondefault_positions(appearance.settings.cyclic).unwrap_or_default(),
	});
	responses.add(GraphOperationMessage::GradientMidpointsSet {
		layer,
		midpoints: gradient.nondefault_midpoints().unwrap_or_default(),
	});
	responses.add(GraphOperationMessage::GradientTransformSet {
		layer,
		transform: appearance.transform,
	});
	if write_form && appearance.curvature_source == CurvatureSource::Form {
		responses.add(GraphOperationMessage::GradientFormSet {
			layer,
			gradient_form: appearance.gradient_form,
		});
	}
	responses.add(GraphOperationMessage::GradientSpreadSet {
		layer,
		gradient_spread: appearance.settings.spread,
	});
	responses.add(GraphOperationMessage::GradientSpaceSet {
		layer,
		gradient_space: appearance.settings.space,
	});
	responses.add(GraphOperationMessage::GradientHueDirectionSet {
		layer,
		gradient_hue_direction: appearance.settings.hue_direction,
	});
	responses.add(GraphOperationMessage::GradientInterpolationSet {
		layer,
		gradient_interpolation: appearance.settings.interpolation,
	});
}

impl GradientTool {
	/// Get the Gradient Form of the selected gradient (if it exists)
	pub fn selected_gradient(&self) -> Option<GradientForm> {
		self.data.selected_gradient.as_ref().map(|selected| selected.appearance.gradient_form)
	}
}

impl ToolTransition for GradientTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(GradientToolMessage::Abort.into()),
			switched_to_another_tool: Some(GradientToolMessage::SwitchedToAnotherTool.into()),
			selection_changed: Some(GradientToolMessage::SelectionChanged.into()),
			working_color_changed: Some(GradientToolMessage::WorkingColorChanged.into()),
			overlay_provider: Some(|context| GradientToolMessage::Overlays { context }.into()),
			..Default::default()
		}
	}
}

#[derive(Clone, Debug, Default)]
struct GradientToolData {
	selected_gradient: Option<SelectedGradient>,
	/// Where a press would insert a stop on a selected gradient's line, as snapped while the pointer moved: the layer and the position along its line.
	insertion_marker: Option<(LayerNodeIdentifier, f64)>,
	drag_start: DVec2,
	/// The pointer-down position before snapping (document space), used to detect whether the mouse moved between the press and a double-click.
	drag_start_unsnapped: DVec2,
	auto_panning: AutoPanning,
	auto_pan_shift: DVec2,
	gradient_angle: f64,
	has_selected_gradient: bool,
	/// Cached stops of the currently selected layer's gradient, mirrored into the control-bar widget.
	/// Independent of any in-progress drag (which uses `selected_gradient`) so it stays current after selection changes too.
	current_gradient_stops: Option<Gradient>,
	/// User-customized default gradient stop colors: used when nothing that has a gradient is selected.
	/// `None` means to follow the working colors.
	/// Cleared on switching to another tool so each fresh activation starts from the working colors again.
	default_gradient_stops: Option<Gradient>,
	/// Cached viewport-space orientation (true = predominantly rightward) of the selected gradient line.
	/// Used to refresh the control bar's "Reverse Direction" icon only when the line's apparent direction flips.
	gradient_orientation_rightward: bool,
	/// Cached working colors, mirrored from `DocumentToolData` via the `WorkingColorChanged` event, used as the default gradient colors.
	primary_color: Color,
	secondary_color: Color,
	color_picker_editing_color_stop: Option<usize>,
	color_picker_transaction_open: bool,
	/// The layer and end of the contour handle the last press took hold of, which a double-click straightens.
	contour_press: Option<(LayerNodeIdentifier, GradientEnd)>,
	/// When and where (in the viewport) the last press was released without dragging, which a press soon after there makes the second of a double-click.
	last_click: Option<(u64, DVec2)>,
	/// Where along the ramp the stop being dragged began, if Alt may leave a copy of it there, which a stop the drag inserted can't.
	duplicable_from: Option<f64>,
	/// Whether the copy Alt leaves of the stop being dragged is in the gradient.
	duplicated: bool,
}

impl Fsm for GradientToolFsmState {
	type ToolData = GradientToolData;
	type ToolOptions = GradientOptions;

	fn transition(
		self,
		event: ToolMessage,
		tool_data: &mut Self::ToolData,
		tool_action_data: &mut ToolActionMessageContext,
		tool_options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let ToolActionMessageContext {
			document,
			document_id,
			global_tool_data,
			input,
			viewport,
			snap_session,
			..
		} = tool_action_data;

		let ToolMessage::Gradient(event) = event else { return self };
		match (self, event) {
			(_, GradientToolMessage::Overlays { context: mut overlay_context }) => {
				let selected = tool_data.selected_gradient.as_ref();
				let mouse = input.mouse.position;

				for layer in document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface) {
					let Some((gradient, appearance, _source)) = resolve_gradient(layer, &document.network_interface) else {
						continue;
					};
					let unit_to_viewport = gradient_to_viewport_transform(layer, document) * appearance.transform;
					let dragging = selected
						.filter(|selected| selected.layer.is_some_and(|selected_layer| selected_layer == layer))
						.map(|selected| selected.dragging);
					let drawing = matches!(self, GradientToolFsmState::Drawing { .. });

					let gradient = if matches!(self, GradientToolFsmState::Drawing { .. })
						&& dragging.is_some()
						&& let Some(selected_gradient) = selected.filter(|s| s.layer == Some(layer))
					{
						&selected_gradient.gradient
					} else {
						&gradient
					};

					let (start, end) = (unit_to_viewport.transform_point2(DVec2::ZERO), unit_to_viewport.transform_point2(DVec2::X));

					fn color_to_opaque_hex(color: graphene_std::Color) -> String {
						format!("#{}", SRGBA8::from(color).to_rgb_hex())
					}

					let start_hex = gradient.color(0).map(color_to_opaque_hex).unwrap_or(String::from(COLOR_OVERLAY_BLUE));
					let end_hex = gradient.color(gradient.len().saturating_sub(1)).map(color_to_opaque_hex).unwrap_or(String::from(COLOR_OVERLAY_BLUE));

					// Check if the first/last stops are at position ~0/~1 (rendered as the endpoint dots rather than as separate stops)
					let settings = appearance.settings;
					let gradient_cyclic = settings.cyclic;
					let first_at_start = !gradient.is_empty() && gradient.position(0, gradient_cyclic).abs() < f64::EPSILON * 1000.;
					let last_at_end = !gradient.is_empty() && (1. - gradient.position(gradient.len() - 1, gradient_cyclic)).abs() < f64::EPSILON * 1000.;

					// The gizmo handles beneath everything else, emphasizing the one being dragged or else hovered
					let editable_curvatures = appearance.has_editable_curvatures();
					let mut hovered_gizmo = None;
					let emphasized = match dragging.filter(|&target| target.contour_end().is_some() || matches!(target, GradientDragTarget::Aspect(..))) {
						Some(target) => Some((target, GizmoEmphasis::Active)),
						None if !drawing => {
							let yields_to_line = line_takes_press(start, end, gradient, settings, mouse);
							hovered_gizmo = gizmo_handle_at(mouse, unit_to_viewport, appearance.curvatures, editable_curvatures, yields_to_line, &overlay_context.viewport);
							hovered_gizmo.map(|target| (target, GizmoEmphasis::Hovered))
						}
						None => None,
					};
					draw_aspect_axes(&mut overlay_context, unit_to_viewport, appearance.curvatures, editable_curvatures, emphasized);

					// The line painted with the gradient's ramp from start to end, as the color picker's gradient track draws it, which no spread affects
					let track_settings = GradientSettings {
						spread: Default::default(),
						..settings
					};
					let track = gradient
						.interpolated_samples_or_black(track_settings)
						.into_iter()
						.map(|(position, color, _)| (position, color))
						.collect();
					overlay_context.gradient_line(start, end, track);

					if editable_curvatures {
						draw_contour_gizmos(&mut overlay_context, unit_to_viewport, appearance.curvatures, emphasized);
					}
					draw_aspect_handles(&mut overlay_context, unit_to_viewport, appearance.curvatures, emphasized);

					// Determine which stop is selected (being dragged) and hovered (closest to mouse)
					// so they can be drawn last to appear on top of other overlapping stops
					let selected_stop_id: Option<StopId> = match dragging {
						Some(GradientDragTarget::Start | GradientDragTarget::Focus) => Some(StopId::Start),
						Some(GradientDragTarget::End) => Some(StopId::End),
						Some(GradientDragTarget::Stop(0)) if first_at_start => Some(StopId::Start),
						Some(GradientDragTarget::Stop(i)) if last_at_end && i == gradient.len() - 1 => Some(StopId::End),
						Some(GradientDragTarget::Stop(i)) => Some(StopId::Middle(i)),
						_ => None,
					};
					// The stop, endpoint, or midpoint diamond a press would take hold of, as the click detection finds it
					let hovered_line_handle = (!drawing && hovered_gizmo.is_none()).then(|| line_handle_at(start, end, gradient, settings, mouse)).flatten();
					let hovered_stop_id: Option<StopId> = match hovered_line_handle {
						Some(LineHandle::Endpoint(GradientEnd::Start)) => Some(StopId::Start),
						Some(LineHandle::Endpoint(GradientEnd::End)) => Some(StopId::End),
						Some(LineHandle::Stop(0)) if first_at_start => Some(StopId::Start),
						Some(LineHandle::Stop(index)) if last_at_end && index == gradient.len() - 1 => Some(StopId::End),
						Some(LineHandle::Stop(index)) => Some(StopId::Middle(index)),
						_ => None,
					};

					// Draw midpoint diamonds beneath the stops, hidden once the stops' dots would mostly cover them
					let line_angle = (end - start).to_angle();
					let line_length = start.distance(end);
					let evaluator = gradient.evaluator(settings);
					for (index, midpoint_position) in midpoint_diamonds(gradient, settings, line_length) {
						let midpoint_viewport = start.lerp(end, midpoint_position);

						let emphasis = if dragging == Some(GradientDragTarget::Midpoint(index)) {
							GizmoEmphasis::Active
						} else if hovered_line_handle == Some(LineHandle::Midpoint(index)) {
							GizmoEmphasis::Hovered
						} else {
							GizmoEmphasis::Regular
						};
						let color = color_to_opaque_hex(evaluator.evaluate(midpoint_position));
						overlay_context.gradient_midpoint(midpoint_viewport, emphasis, &color, line_angle);
					}

					// Draw order: regular stops first, then selected, then hovered (so hovered appears on top)
					let is_deferred = |id: StopId| -> bool { Some(id) == selected_stop_id || Some(id) == hovered_stop_id };
					let emphasis_for = |id: StopId| -> GizmoEmphasis {
						if Some(id) == selected_stop_id {
							GizmoEmphasis::Active
						} else if Some(id) == hovered_stop_id {
							GizmoEmphasis::Hovered
						} else {
							GizmoEmphasis::Regular
						}
					};
					let mut draw_stop = |id: StopId, emphasis: GizmoEmphasis| match id {
						StopId::Start => overlay_context.gradient_color_stop(start, emphasis, &start_hex, !first_at_start),
						StopId::End => overlay_context.gradient_color_stop(end, emphasis, &end_hex, !last_at_end),
						StopId::Middle(i) => {
							if let Some(color) = gradient.color(i) {
								overlay_context.gradient_color_stop(start.lerp(end, gradient.position(i, gradient_cyclic)), emphasis, &color_to_opaque_hex(color), false);
							}
						}
					};

					// Draw regular (non-deferred) stops
					if !is_deferred(StopId::Start) {
						draw_stop(StopId::Start, emphasis_for(StopId::Start));
					}
					if !is_deferred(StopId::End) {
						draw_stop(StopId::End, emphasis_for(StopId::End));
					}
					for index in 0..gradient.len() {
						let position = gradient.position(index, gradient_cyclic);
						if position.abs() < f64::EPSILON * 1000. || (1. - position).abs() < f64::EPSILON * 1000. {
							continue;
						}
						let id = StopId::Middle(index);
						if !is_deferred(id) {
							draw_stop(id, emphasis_for(id));
						}
					}

					// Draw selected stop (if not also hovered)
					if let Some(selected_id) = selected_stop_id
						&& Some(selected_id) != hovered_stop_id
					{
						draw_stop(selected_id, GizmoEmphasis::Active);
					}

					// Draw hovered stop last (on top of everything)
					if let Some(hov_id) = hovered_stop_id {
						let emphasis = if Some(hov_id) == selected_stop_id { GizmoEmphasis::Active } else { GizmoEmphasis::Hovered };
						draw_stop(hov_id, emphasis);
					}

					if !matches!(self, GradientToolFsmState::Drawing { .. })
						&& calculate_insertion(start, end, gradient, settings, mouse).is_some()
						&& let Some(direction) = (end - start).try_normalize()
					{
						let perpendicular = direction.perp();

						// Where the pointer was snapped along this line, or else the closest spot on it
						let marker = match tool_data.insertion_marker {
							Some((marker_layer, position)) if marker_layer == layer => start.lerp(end, position),
							_ => start + direction * direction.dot(mouse - start),
						};

						overlay_context.line(
							marker - perpendicular * SEGMENT_OVERLAY_SIZE,
							marker + perpendicular * SEGMENT_OVERLAY_SIZE,
							Some(COLOR_OVERLAY_BLUE),
							Some(1.),
						);
					}
				}

				// Update color picker position if active (keeps it anchored to the stop during pan/zoom)
				if let Some(stop_index) = tool_data.color_picker_editing_color_stop
					&& let Some(selected_gradient) = tool_data.selected_gradient.as_ref()
					&& let Some(layer) = selected_gradient.layer
				{
					// The gradient-to-viewport transform has to be recalculated as the saved transform in SelectedGradient may become stale by panning/zooming during the rendering of the overlay.
					let transform = gradient_to_viewport_transform(layer, document) * selected_gradient.appearance.transform;
					let gradient = &selected_gradient.gradient;
					if stop_index < gradient.len() {
						let color = gradient.color(stop_index).unwrap_or(Color::BLACK);
						let position = gradient.position(stop_index, selected_gradient.appearance.settings.cyclic);
						let start = transform.transform_point2(DVec2::ZERO);
						let end = transform.transform_point2(DVec2::X);
						let position = start.lerp(end, position).into();
						responses.add(FrontendMessage::UpdateGradientStopColorPickerPosition { color: color.into(), position });
					}
				}

				self
			}
			(GradientToolFsmState::Ready { .. }, GradientToolMessage::SelectionChanged) => {
				if tool_data.color_picker_editing_color_stop.is_some() {
					if tool_data.color_picker_transaction_open {
						responses.add(DocumentMessage::EndTransaction);
						tool_data.color_picker_transaction_open = false;
					}
					tool_data.color_picker_editing_color_stop = None;
				}
				tool_data.selected_gradient = None;
				GradientToolFsmState::Ready {
					hovering: GradientHoverTarget::None,
					selected: GradientSelectedTarget::None,
				}
			}
			(_, GradientToolMessage::DoubleClick) => {
				// Only reset if the mouse hasn't moved so we don't trigger from a click-then-click-and-drag being reported as a double-click.
				// Compared against the unsnapped press position so a snap point near the stop doesn't make a stationary mouse look moved.
				let drag_start_viewport = document.metadata().document_to_viewport.transform_point2(tool_data.drag_start_unsnapped);
				let unmoved = input.mouse.position.distance(drag_start_viewport) <= DRAG_THRESHOLD;

				// A contour handle straightens its contour, as double-clicking its curvature's slider resets it
				if unmoved && let Some((layer, end)) = tool_data.contour_press {
					straighten_contour(layer, end, document, responses);
				}

				if unmoved && let Some(selected_gradient) = &mut tool_data.selected_gradient {
					match selected_gradient.dragging {
						GradientDragTarget::Midpoint(index) => {
							selected_gradient.gradient.reset_midpoint(index);
							selected_gradient.render_gradient(responses);
							responses.add(InspectorMessage::Refresh);
						}
						GradientDragTarget::Start | GradientDragTarget::End | GradientDragTarget::Stop(_) => {
							// Find the stop index from the drag target
							let gradient = &selected_gradient.gradient;
							let gradient_cyclic = selected_gradient.appearance.settings.cyclic;
							let stop_index = match selected_gradient.dragging {
								GradientDragTarget::Stop(i) => Some(i),
								GradientDragTarget::Start => (0..gradient.len()).position(|i| gradient.position(i, gradient_cyclic).abs() < f64::EPSILON * 1000.),
								GradientDragTarget::End => (0..gradient.len()).position(|i| (1. - gradient.position(i, gradient_cyclic)).abs() < f64::EPSILON * 1000.),
								_ => None,
							};
							if let Some(stop_index) = stop_index
								&& stop_index < selected_gradient.gradient.len()
							{
								// Dismiss any existing color picker first
								if tool_data.color_picker_editing_color_stop.is_some() && tool_data.color_picker_transaction_open {
									responses.add(DocumentMessage::EndTransaction);
									tool_data.color_picker_transaction_open = false;
								}

								let stop_pos = selected_gradient.gradient.position(stop_index, selected_gradient.appearance.settings.cyclic);
								let (start, end) = selected_gradient.viewport_handle_positions();
								let viewport_pos = start.lerp(end, stop_pos);
								let position = viewport_pos.into();
								let color = selected_gradient.gradient.color(stop_index).unwrap_or(Color::BLACK);
								tool_data.color_picker_editing_color_stop = Some(stop_index);
								responses.add(FrontendMessage::UpdateGradientStopColorPickerPosition { color: color.into(), position });
							}
						}
						_ => {}
					}
				}
				self
			}
			(state, GradientToolMessage::DeleteStop) => {
				let ready_default = GradientToolFsmState::Ready {
					hovering: GradientHoverTarget::None,
					selected: GradientSelectedTarget::None,
				};

				let Some(selected_gradient) = &mut tool_data.selected_gradient else {
					return ready_default;
				};

				// Skip if invalid gradient
				if selected_gradient.gradient.len() < 2 {
					return ready_default;
				}

				// If we're in the middle of a drag, abort it first and revert to the gradient as it began
				if matches!(state, GradientToolFsmState::Drawing { .. }) {
					selected_gradient.gradient = selected_gradient.initial_gradient.clone();
					selected_gradient.appearance.transform = selected_gradient.initial_gradient_transform;
					selected_gradient.render_gradient(responses);
					responses.add(DocumentMessage::AbortTransaction);
				}

				responses.add(DocumentMessage::StartTransaction);

				// Remove the selected point
				match selected_gradient.dragging {
					GradientDragTarget::Start => {
						// Only delete if there's a real color stop at position ~0 (not the endpoint of the line which isn't itself a color stop)
						if !selected_gradient.gradient.is_empty() && selected_gradient.gradient.position(0, selected_gradient.appearance.settings.cyclic).abs() < f64::EPSILON * 1000. {
							selected_gradient.gradient.remove(0);
						} else {
							responses.add(DocumentMessage::AbortTransaction);
							return ready_default;
						}
					}
					GradientDragTarget::End => {
						// Only delete if there's a real color stop at position ~1 (not the endpoint of the line which isn't itself a color stop)
						if !selected_gradient.gradient.is_empty()
							&& (1. - selected_gradient.gradient.position(selected_gradient.gradient.len() - 1, selected_gradient.appearance.settings.cyclic)).abs() < f64::EPSILON * 1000.
						{
							let _ = selected_gradient.gradient.pop();
						} else {
							responses.add(DocumentMessage::AbortTransaction);
							return ready_default;
						}
					}
					GradientDragTarget::New
					| GradientDragTarget::ContourCenter(_)
					| GradientDragTarget::ContourAxis(_)
					| GradientDragTarget::ContourRim(_)
					| GradientDragTarget::Focus
					| GradientDragTarget::Aspect(..) => {
						responses.add(DocumentMessage::AbortTransaction);
						return ready_default;
					}
					GradientDragTarget::Stop(index) => {
						selected_gradient.gradient.remove(index);
					}
					GradientDragTarget::Midpoint(index) => {
						selected_gradient.gradient.reset_midpoint(index);
						selected_gradient.render_gradient(responses);

						responses.add(DocumentMessage::CommitTransaction);
						responses.add(InspectorMessage::Refresh);

						return ready_default;
					}
				};

				// The gradient has only one point and so should become a fill
				if selected_gradient.gradient.len() == 1 {
					if selected_gradient.is_gradient_chain {
						selected_gradient.render_gradient(responses);
					} else if let Some(layer) = selected_gradient.layer {
						responses.add(GraphOperationMessage::FillColorSet {
							layer,
							color: Some(selected_gradient.gradient.color(0).unwrap_or(Color::BLACK)),
						});
					}
					responses.add(DocumentMessage::CommitTransaction);
					responses.add(InspectorMessage::Refresh);
					return ready_default;
				}

				// Deleting an end's stop removes that end's segment, moving the end onto the next stop, while the other end keeps any stretch past its outermost stop
				let positions = selected_gradient.gradient.positions(selected_gradient.appearance.settings.cyclic);
				let (span_start, span_end) = match selected_gradient.dragging {
					GradientDragTarget::Start => (positions.iter().copied().reduce(f64::min).unwrap_or(0.), 1.),
					GradientDragTarget::End => (0., positions.iter().copied().reduce(f64::max).unwrap_or(1.)),
					_ => (0., 1.),
				};
				if (span_start, span_end) != (0., 1.) && span_end - span_start > f64::EPSILON {
					let gradient_transform = selected_gradient.appearance.transform;
					let (local_start, local_end) = (gradient_transform.transform_point2(DVec2::ZERO), gradient_transform.transform_point2(DVec2::X));
					selected_gradient.appearance.transform = build_transform_with_y_preservation(gradient_transform, local_start.lerp(local_end, span_start), local_start.lerp(local_end, span_end));

					let remapped: Vec<f64> = positions.into_iter().map(|position| (position - span_start) / (span_end - span_start)).collect();
					selected_gradient.gradient.set_positions(&remapped);
				}

				selected_gradient.render_gradient(responses);
				responses.add(DocumentMessage::CommitTransaction);
				responses.add(InspectorMessage::Refresh);
				tool_data.selected_gradient = None;

				ready_default
			}
			(_, GradientToolMessage::InsertStop) => {
				for layer in document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface) {
					let Some((mut gradient, appearance, source)) = resolve_gradient(layer, &document.network_interface) else {
						continue;
					};
					// TODO: This transform is incorrect. I think this is since it is based on the Footprint which has not been updated yet
					let unit_to_viewport = gradient_to_viewport_transform(layer, document) * appearance.transform;
					let mouse = input.mouse.position;
					let (start, end) = gradient_handle_positions(unit_to_viewport);

					let Some(gradient_direction) = (end - start).try_normalize() else { continue };
					// Compute the distance from the mouse to the gradient line in viewport space
					let distance = (mouse - start).project_onto_normalized(gradient_direction).distance(mouse - start);

					// If click is on the line then insert point
					if distance < (SELECTION_THRESHOLD * 2.) {
						// Try and insert the new stop
						if let Some(index) = insert_stop_at_point(&mut gradient, mouse, unit_to_viewport, appearance.settings) {
							responses.add(DocumentMessage::StartTransaction);

							let mut selected_gradient = SelectedGradient::new(gradient, appearance, source, layer, document);

							// Select the new point
							selected_gradient.dragging = GradientDragTarget::Stop(index);

							// Update the layer fill
							selected_gradient.render_gradient(responses);

							tool_data.selected_gradient = Some(selected_gradient);
							responses.add(DocumentMessage::CommitTransaction);
							break;
						}
					}
				}

				self
			}
			(GradientToolFsmState::Ready { .. }, GradientToolMessage::PointerDown) => {
				let document_to_viewport = document.metadata().document_to_viewport;

				// The press lands on whatever the pointer was shown snapping to, or takes hold of a handle right where it is
				let unsnapped = document_to_viewport.inverse().transform_point2(input.mouse.position);
				let drag_start = match detect_hover_target(input.mouse.position, document, viewport) {
					GradientHoverTarget::None | GradientHoverTarget::InsertionPoint => snap_session
						.shown_position()
						.unwrap_or_else(|| snap_press(snap_session, SnapView::new(document, *document_id, input)).0),
					_ => unsnapped,
				};
				let mouse = document_to_viewport.transform_point2(drag_start);

				tool_data.drag_start = drag_start;
				tool_data.drag_start_unsnapped = unsnapped;
				tool_data.insertion_marker = None;
				tool_data.auto_pan_shift = DVec2::ZERO;

				// The press selects whatever it lands on, so one landing on nothing leaves no stop selected
				tool_data.selected_gradient = None;
				tool_data.contour_press = None;

				let mut drag_hint: Option<GradientDragHintState> = None;
				let mut transaction_started = false;
				for layer in document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface) {
					let Some((gradient, appearance, source)) = resolve_gradient(layer, &document.network_interface) else {
						continue;
					};
					let gradient_to_viewport_transform = gradient_to_viewport_transform(layer, document);
					let unit_to_viewport = gradient_to_viewport_transform * appearance.transform;
					let is_gradient_chain = source == GradientSource::Chain;
					let (start, end) = gradient_handle_positions(unit_to_viewport);

					// Check for dragging a midpoint diamond
					let line_handle = line_handle_at(start, end, &gradient, appearance.settings, mouse);
					if drag_hint.is_none()
						&& let Some(LineHandle::Midpoint(index)) = line_handle
					{
						let resettable = midpoint_is_resettable(gradient.midpoint(index));
						drag_hint = Some(GradientDragHintState::Midpoint { resettable });

						tool_data.selected_gradient = Some(SelectedGradient {
							layer: Some(layer),
							gradient_to_viewport_transform,
							gradient: gradient.clone(),
							appearance,
							initial_gradient_transform: appearance.transform,
							initial_curvatures: appearance.curvatures,
							dragging: GradientDragTarget::Midpoint(index),
							initial_gradient: gradient.clone(),
							is_gradient_chain,
						});
					}

					// Check for dragging a gizmo handle (a contour's center dot or rim, or an aspect handle), unless something on the gradient line takes the press
					if drag_hint.is_none() {
						let yields_to_line = line_takes_press(start, end, &gradient, appearance.settings, mouse);
						let editable_curvatures = appearance.has_editable_curvatures();
						if let Some(target) = gizmo_handle_at(mouse, unit_to_viewport, appearance.curvatures, editable_curvatures, yields_to_line, viewport) {
							drag_hint = Some(if matches!(target, GradientDragTarget::Aspect(..)) {
								GradientDragHintState::Aspect
							} else {
								GradientDragHintState::Contour
							});
							tool_data.contour_press = target.contour_end().map(|end| (layer, end));
							tool_data.selected_gradient = Some(SelectedGradient {
								dragging: target,
								..SelectedGradient::new(gradient.clone(), appearance, source, layer, document)
							});
						}
					}

					// Check for dragging a stop
					if drag_hint.is_none()
						&& let Some(LineHandle::Stop(index)) = line_handle
					{
						let stop_position = gradient.position(index, appearance.settings.cyclic);
						// Stops at position 0 or 1 are locked endpoints: dragging moves the
						// gradient line endpoint geometry (start/end) instead of stop position
						let drag_target = if stop_position.abs() < f64::EPSILON * 1000. {
							GradientDragTarget::Start
						} else if (1. - stop_position).abs() < f64::EPSILON * 1000. {
							GradientDragTarget::End
						} else {
							GradientDragTarget::Stop(index)
						};

						drag_hint = Some(match drag_target {
							GradientDragTarget::Start | GradientDragTarget::End => GradientDragHintState::EndStop,
							_ => GradientDragHintState::Stop,
						});

						tool_data.selected_gradient = Some(SelectedGradient {
							layer: Some(layer),
							dragging: drag_target,
							gradient_to_viewport_transform,
							gradient: gradient.clone(),
							appearance,
							initial_gradient: gradient.clone(),
							initial_gradient_transform: appearance.transform,
							initial_curvatures: appearance.curvatures,
							is_gradient_chain,
						});
					}

					// Check dragging start or end handle
					if drag_hint.is_none()
						&& let Some(LineHandle::Endpoint(which)) = line_handle
					{
						drag_hint = Some(GradientDragHintState::Endpoint);
						tool_data.selected_gradient = Some(SelectedGradient {
							layer: Some(layer),
							dragging: if which == GradientEnd::Start { GradientDragTarget::Start } else { GradientDragTarget::End },
							gradient_to_viewport_transform,
							gradient: gradient.clone(),
							appearance,
							initial_gradient: gradient.clone(),
							initial_gradient_transform: appearance.transform,
							initial_curvatures: appearance.curvatures,
							is_gradient_chain,
						})
					}

					// Insert stop if clicking on line
					if drag_hint.is_none() {
						let Some(gradient_direction) = (end - start).try_normalize() else { continue };
						let distance = (mouse - start).project_onto_normalized(gradient_direction).distance(mouse - start);
						let projection = gradient_direction.dot(mouse - start) / start.distance(end);

						if distance.abs() < SEGMENT_INSERTION_DISTANCE && (0. ..=1.).contains(&projection) {
							let mut new_gradient = gradient.clone();
							if let Some(index) = insert_stop_at_point(&mut new_gradient, mouse, unit_to_viewport, appearance.settings) {
								responses.add(DocumentMessage::StartTransaction);
								transaction_started = true;

								let mut selected_gradient = SelectedGradient::new(new_gradient, appearance, source, layer, document);
								selected_gradient.dragging = GradientDragTarget::Stop(index);
								// No offset when inserting a new stop, it should be exactly under the mouse
								selected_gradient.render_gradient(responses);
								tool_data.selected_gradient = Some(selected_gradient);
								drag_hint = Some(GradientDragHintState::InsertedStop);
							}
						}
					}
				}

				// Alt takes hold of a start point inside an end circle as its focus, rather than as the line's end
				let alt = input.keyboard.get(Key::Alt as usize);
				if alt
					&& let Some(selected_gradient) = &mut tool_data.selected_gradient
					&& selected_gradient.dragging == GradientDragTarget::Start
					&& selected_gradient.can_move_focus()
				{
					selected_gradient.dragging = GradientDragTarget::Focus;
					drag_hint = Some(GradientDragHintState::Focus);
				}

				// Alt or the second press of a double-click takes the color stop sitting at an end off it, rather than moving that end
				let second_press = tool_data
					.last_click
					.take()
					.is_some_and(|(time, position)| input.time.saturating_sub(time) <= DOUBLE_CLICK_MILLISECONDS && position.distance(input.mouse.position) <= DOUBLE_CLICK_ALLOWED_TRAVEL);
				let mut taken_off_end = false;
				if (alt || second_press)
					&& let Some(selected_gradient) = &mut tool_data.selected_gradient
					&& let Some(index) = selected_gradient.end_stop_index()
				{
					selected_gradient.dragging = GradientDragTarget::Stop(index);
					drag_hint = Some(GradientDragHintState::Stop);
					taken_off_end = true;
				}

				// A stop taken hold of along the line (not inserted or off an end) can have Alt leave a copy where its drag began, like the color picker's gradient strip
				tool_data.duplicated = false;
				tool_data.duplicable_from = match (&tool_data.selected_gradient, drag_hint) {
					(Some(selected_gradient), Some(GradientDragHintState::Stop)) if !taken_off_end => match selected_gradient.dragging {
						GradientDragTarget::Stop(index) => Some(selected_gradient.gradient.position(index, selected_gradient.appearance.settings.cyclic)),
						_ => None,
					},
					_ => None,
				};

				// Initialize `gradient_angle` from the existing gradient so Ctrl (lock angle) works from the first mouse move
				if let Some(selected_gradient) = &tool_data.selected_gradient {
					let (vp_start, vp_end) = selected_gradient.viewport_handle_positions();
					let delta = match selected_gradient.dragging {
						// When dragging End, the fixed point is start and the mouse begins at end
						GradientDragTarget::End => vp_start - vp_end,
						// When dragging Start, the fixed point is end and the mouse begins at start
						GradientDragTarget::Start => vp_end - vp_start,
						_ => vp_start - vp_end,
					};
					if let Some(angle) = DVec2::X.try_angle_to(delta) {
						tool_data.gradient_angle = angle;
					}
				}

				let gradient_state = if let Some(hint) = drag_hint {
					GradientToolFsmState::Drawing { drag_hint: hint }
				} else {
					let document_mouse = document.metadata().document_to_viewport.inverse().transform_point2(mouse);
					// A press on empty canvas falls back to a selected layer with a gradient, letting its line start or end outside the shape,
					// or to one blank enough for a whole-expanse gradient, since blank layers and list gradients have nothing to press
					let clicked_layer = document.click_based_on_position(document_mouse).map(|layer| paint_target_layer(layer, &document.network_interface));
					let selected_layer = clicked_layer.or_else(|| {
						document
							.network_interface
							.selected_nodes()
							.selected_visible_and_unlocked_layers(&document.network_interface)
							.find(|&layer| get_gradient_stops(layer, &document.network_interface).is_some() || replaceable_paint_chain(layer, &document.network_interface).is_some())
					});

					// Apply the gradient to the selected layer
					if let Some(layer) = selected_layer {
						// Add check for raster layer
						if NodeGraphLayer::is_raster_layer(layer, &mut document.network_interface) {
							return GradientToolFsmState::Ready {
								hovering: GradientHoverTarget::None,
								selected: GradientSelectedTarget::None,
							};
						}
						if !document.network_interface.selected_nodes().selected_layers_contains(layer, document.metadata()) {
							let nodes = vec![layer.to_node()];

							responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
						}

						let (gradient, appearance, source) = match resolve_gradient(layer, &document.network_interface) {
							// Use the already existing gradient if it exists
							Some(gradient) => gradient,
							// Generate a new gradient from the stops shown in the control bar
							None => (
								tool_data
									.default_gradient_stops
									.clone()
									.unwrap_or_else(|| working_color_gradient(global_tool_data.primary_color, global_tool_data.secondary_color)),
								GradientAppearance {
									transform: DAffine2::IDENTITY,
									transform_is_wired: false,
									gradient_form: tool_options.gradient_form,
									curvature_source: CurvatureSource::Form,
									curvatures: tool_options.gradient_form.curvatures(),
									model: Some(tool_options.model),
									direction: Some(tool_options.direction),
									settings: tool_options.settings,
								},
								// A blank layer, or one holding only the other tool's paint, starts a whole-expanse gradient chain; a layer with content gets its Fill painted
								if replaceable_paint_chain(layer, &document.network_interface).is_some() {
									GradientSource::Chain
								} else {
									GradientSource::Direct
								},
							),
						};
						let mut selected_gradient = SelectedGradient::new(gradient, appearance, source, layer, document);
						selected_gradient.dragging = GradientDragTarget::New;

						tool_data.selected_gradient = Some(selected_gradient);

						GradientToolFsmState::Drawing {
							drag_hint: GradientDragHintState::NewGradient,
						}
					} else {
						GradientToolFsmState::Ready {
							hovering: GradientHoverTarget::None,
							selected: GradientSelectedTarget::None,
						}
					}
				};

				if matches!(gradient_state, GradientToolFsmState::Drawing { .. }) {
					if !transaction_started {
						responses.add(DocumentMessage::StartTransaction);
					}

					let moving = tool_data.selected_gradient.as_ref().map_or_else(Moving::default, |selected| selected.moving(document));
					snap_session.begin_gesture(SnapView::new(document, *document_id, input), moving);
				}

				responses.add(OverlaysMessage::Draw);

				gradient_state
			}
			(GradientToolFsmState::Drawing { drag_hint }, GradientToolMessage::PointerMove { constrain_axis, lock_angle }) => {
				if let Some(selected_gradient) = &mut tool_data.selected_gradient {
					let mouse = input.mouse.position;

					// Recompute the gradient-to-viewport transform fresh each frame so zoom/pan mid-drag works correctly
					if let Some(layer) = selected_gradient.layer {
						selected_gradient.gradient_to_viewport_transform = gradient_to_viewport_transform(layer, document);
						selected_gradient.gradient_to_viewport_transform.translation += tool_data.auto_pan_shift;
					}

					// Convert drag_start from document space to effective viewport space
					let document_to_viewport = document.metadata().document_to_viewport;
					let drag_start_viewport = document_to_viewport.transform_point2(tool_data.drag_start) + tool_data.auto_pan_shift;
					let press_unsnapped_viewport = document_to_viewport.transform_point2(tool_data.drag_start_unsnapped) + tool_data.auto_pan_shift;
					tool_data.auto_pan_shift = DVec2::ZERO;

					// Alt held past the drag threshold leaves a copy of the stop where its drag began, which letting go of Alt takes back
					if let Some(origin) = tool_data.duplicable_from {
						let wanted = input.keyboard.get(Key::Alt as usize) && mouse.distance(press_unsnapped_viewport) > DRAG_THRESHOLD;
						selected_gradient.reconcile_duplicate(origin, &mut tool_data.duplicated, wanted);
					}

					selected_gradient.update_gradient(
						mouse,
						responses,
						input.keyboard.get(constrain_axis as usize),
						input.keyboard.get(lock_angle as usize),
						selected_gradient.appearance.gradient_form,
						drag_start_viewport,
						press_unsnapped_viewport,
						snap_session,
						SnapView::new(document, *document_id, input),
						&mut tool_data.gradient_angle,
					);
				}

				// Auto-panning
				let messages = [
					GradientToolMessage::PointerOutsideViewport { constrain_axis, lock_angle }.into(),
					GradientToolMessage::PointerMove { constrain_axis, lock_angle }.into(),
				];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				responses.add(OverlaysMessage::Draw);

				GradientToolFsmState::Drawing { drag_hint }
			}
			(GradientToolFsmState::Drawing { drag_hint }, GradientToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				if let Some(shift) = tool_data.auto_panning.shift_viewport(input, viewport, responses) {
					tool_data.auto_pan_shift += shift;
				}

				GradientToolFsmState::Drawing { drag_hint }
			}
			(state, GradientToolMessage::PointerOutsideViewport { constrain_axis, lock_angle }) => {
				// Auto-panning
				let messages = [
					GradientToolMessage::PointerOutsideViewport { constrain_axis, lock_angle }.into(),
					GradientToolMessage::PointerMove { constrain_axis, lock_angle }.into(),
				];
				tool_data.auto_panning.stop(&messages, responses);

				state
			}
			(GradientToolFsmState::Drawing { .. }, GradientToolMessage::PointerUp) => {
				// A release where the press began is a click, which a press there soon after makes a double-click
				let press = document.metadata().document_to_viewport.transform_point2(tool_data.drag_start_unsnapped);
				let clicked = input.mouse.position.distance(press) <= DRAG_THRESHOLD;
				tool_data.last_click = clicked.then_some((input.time, input.mouse.position));
				tool_data.duplicable_from = None;

				// A new gradient released where it was pressed is a click, so anything its drag wrote along the way is taken back
				if tool_data.selected_gradient.as_ref().is_some_and(|selected| selected.dragging == GradientDragTarget::New) {
					let press = document.metadata().document_to_viewport.transform_point2(tool_data.drag_start_unsnapped);
					input.mouse.finish_transaction(press, responses);
				} else {
					responses.add(DocumentMessage::EndTransaction);
				}

				// Clear the selection if we were dragging an endpoint of the gradient which isn't a stop, or a contour handle
				if tool_data.selected_gradient.as_ref().is_some_and(|selected| match selected.dragging {
					GradientDragTarget::Start => selected.gradient.is_empty() || selected.gradient.position(0, selected.appearance.settings.cyclic).abs() >= f64::EPSILON * 1000.,
					GradientDragTarget::End => {
						selected.gradient.is_empty() || (1. - selected.gradient.position(selected.gradient.len() - 1, selected.appearance.settings.cyclic)).abs() >= f64::EPSILON * 1000.
					}
					GradientDragTarget::ContourCenter(_) | GradientDragTarget::ContourAxis(_) | GradientDragTarget::ContourRim(_) | GradientDragTarget::Focus | GradientDragTarget::Aspect(..) => true,
					_ => false,
				}) {
					tool_data.selected_gradient = None;
				}

				let selected = compute_selected_target(tool_data);
				GradientToolFsmState::Ready {
					hovering: GradientHoverTarget::None,
					selected,
				}
			}
			(GradientToolFsmState::Ready { .. }, GradientToolMessage::PointerMove { .. }) => {
				let mouse = input.mouse.position;
				let hovering = detect_hover_target(mouse, document, viewport);
				let selected = compute_selected_target(tool_data);

				// Show where a press would land or insert a stop, unless it would take hold of a handle
				if matches!(hovering, GradientHoverTarget::None | GradientHoverTarget::InsertionPoint) {
					let (_, insertion_marker) = snap_press(snap_session, SnapView::new(document, *document_id, input));
					tool_data.insertion_marker = insertion_marker;
				} else {
					snap_session.forget();
					tool_data.insertion_marker = None;
				}

				responses.add(OverlaysMessage::Draw);
				GradientToolFsmState::Ready { hovering, selected }
			}

			(GradientToolFsmState::Drawing { .. }, GradientToolMessage::Abort) => {
				responses.add(DocumentMessage::AbortTransaction);
				tool_data.selected_gradient = None;
				responses.add(OverlaysMessage::Draw);

				dismiss_color_stop_color_picker(tool_data, responses);

				GradientToolFsmState::Ready {
					hovering: GradientHoverTarget::None,
					selected: GradientSelectedTarget::None,
				}
			}
			(_, GradientToolMessage::Abort) => {
				dismiss_color_stop_color_picker(tool_data, responses);

				// Escape with nothing under way puts back to sleep whatever resting the pointer had woken
				snap_session.sleep_all();
				responses.add(OverlaysMessage::Draw);

				// It also deselects the stop, so Delete goes back to deleting the selected layers
				tool_data.selected_gradient = None;

				GradientToolFsmState::Ready {
					hovering: GradientHoverTarget::None,
					selected: GradientSelectedTarget::None,
				}
			}
			_ => self,
		}
	}

	fn update_hints(&self, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			GradientToolFsmState::Ready { hovering, selected } => {
				let mut groups = Vec::new();

				// Primary hints based on hover target
				match hovering {
					GradientHoverTarget::None => {
						groups.push(HintGroup(vec![
							HintInfo::mouse(MouseMotion::LmbDrag, "Draw Gradient"),
							HintInfo::keys([Key::Shift], "15° Increments").prepend_plus(),
							HintInfo::keys([Key::Control], "Lock Angle").prepend_plus(),
						]));
					}
					GradientHoverTarget::InsertionPoint => {
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Insert Color Stop")]));
					}
					GradientHoverTarget::Stop => {
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Move Color Stop")]));
						groups.push(HintGroup(vec![HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Duplicate Color Stop")]));
					}
					GradientHoverTarget::Endpoint { moves_focus, has_stop } => {
						groups.push(HintGroup(vec![
							HintInfo::mouse(MouseMotion::LmbDrag, "Move Gradient End"),
							HintInfo::keys([Key::Shift], "15° Increments").prepend_plus(),
							HintInfo::keys([Key::Control], "Lock Angle").prepend_plus(),
						]));
						if *moves_focus {
							groups.push(HintGroup(vec![HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Move Focus")]));
						} else if *has_stop {
							groups.push(HintGroup(vec![HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Separate Color Stop")]));
						}
					}
					GradientHoverTarget::Midpoint { resettable } => {
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Move Midpoint")]));
						if *resettable {
							groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDouble, "Reset Midpoint")]));
						}
					}
					GradientHoverTarget::ContourCenter => {
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Slide Contour Center")]));
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDouble, "Straighten Contour")]));
					}
					GradientHoverTarget::ContourRim => {
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Bend Contour")]));
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDouble, "Straighten Contour")]));
					}
					GradientHoverTarget::Aspect => {
						groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Change Aspect Ratio")]));
					}
				}

				// Delete/reset hint based on selection
				match selected {
					GradientSelectedTarget::Stop => {
						groups.push(HintGroup(vec![HintInfo::keys([Key::Backspace], "Delete Color Stop")]));
					}
					GradientSelectedTarget::Midpoint { resettable: true } => {
						groups.push(HintGroup(vec![HintInfo::keys([Key::Backspace], "Reset Midpoint")]));
					}
					_ => {}
				}

				// The approach snap is shown only where a press would not take hold of a handle
				if matches!(hovering, GradientHoverTarget::None | GradientHoverTarget::InsertionPoint) {
					groups.push(snapping_hints());
				}

				HintData(groups)
			}
			GradientToolFsmState::Drawing { drag_hint } => {
				let mut groups = Vec::new();

				// Abort hints
				groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]));

				// Angle constraint hint (only for endpoint/end color stop/new gradient dragging)
				if matches!(drag_hint, GradientDragHintState::NewGradient | GradientDragHintState::Endpoint | GradientDragHintState::EndStop) {
					groups.push(HintGroup(vec![HintInfo::keys([Key::Shift], "15° Increments"), HintInfo::keys([Key::Control], "Lock Angle")]));
				}

				// An existing stop being dragged can leave a copy where it began
				if matches!(drag_hint, GradientDragHintState::Stop) {
					groups.push(HintGroup(vec![HintInfo::keys([Key::Alt], "Duplicate Color Stop")]));
				}

				// Delete/reset hint while dragging
				match drag_hint {
					GradientDragHintState::EndStop | GradientDragHintState::Stop | GradientDragHintState::InsertedStop => {
						groups.push(HintGroup(vec![HintInfo::keys([Key::Backspace], "Delete Color Stop")]));
					}
					GradientDragHintState::Midpoint { resettable: true } => {
						groups.push(HintGroup(vec![HintInfo::keys([Key::Backspace], "Reset Midpoint")]));
					}
					_ => {}
				}

				// Contour and aspect handles don't snap to the document
				if !matches!(drag_hint, GradientDragHintState::Contour | GradientDragHintState::Aspect) {
					groups.push(snapping_hints());
				}

				HintData(groups)
			}
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Default });
	}
}

fn insert_stop_at_point(gradient: &mut Gradient, point: DVec2, unit_to_viewport: DAffine2, settings: GradientSettings) -> Option<usize> {
	let (start, end) = gradient_handle_positions(unit_to_viewport);
	let gradient_direction = (end - start).try_normalize()?;
	let t = gradient_direction.dot(point - start) / start.distance(end);
	(0. ..=1.).contains(&t).then(|| gradient.insert_stop(t, settings))
}

/// Snaps the pointer to somewhere on the line through two viewport positions, and returns where it lands in document space.
fn snap_onto_line(snap_session: &mut SnapSession, view: SnapView, mouse: DVec2, viewport_start: DVec2, viewport_end: DVec2) -> DVec2 {
	let viewport_to_document = view.document.metadata().document_to_viewport.inverse();
	let [start, end, pointer] = [viewport_start, viewport_end, mouse].map(|position| viewport_to_document.transform_point2(position));

	match Locus::line(start, end - start) {
		Some(line) => snap_session.snap_point(
			view,
			pointer,
			PointOptions {
				required: Some(line),
				// The insertion guide, or the stop being dragged, marks where it lands
				marked_by_tool: true,
				..Default::default()
			},
		),
		None => pointer,
	}
}

/// Snaps the pointer to where a press would land, and returns that in document space.
/// Where the press would insert a stop on a selected gradient's line, it lands on that line, and the layer and position along the line come with it.
fn snap_press(snap_session: &mut SnapSession, view: SnapView) -> (DVec2, Option<(LayerNodeIdentifier, f64)>) {
	let SnapView { document, input, .. } = view;
	let document_to_viewport = document.metadata().document_to_viewport;
	let mouse = input.mouse.position;

	for layer in document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface) {
		let Some((gradient, appearance, _source)) = resolve_gradient(layer, &document.network_interface) else {
			continue;
		};
		let (start, end) = gradient_handle_positions(gradient_to_viewport_transform(layer, document) * appearance.transform);

		if calculate_insertion(start, end, &gradient, appearance.settings, mouse).is_some() {
			let on_line = snap_onto_line(snap_session, view, mouse, start, end);
			let position = (document_to_viewport.transform_point2(on_line) - start).dot(end - start) / start.distance_squared(end);
			return (on_line, Some((layer, position)));
		}
	}

	let pointer = document_to_viewport.inverse().transform_point2(mouse);
	(snap_session.snap_point(view, pointer, PointOptions::default()), None)
}

fn dismiss_color_stop_color_picker(tool_data: &mut GradientToolData, responses: &mut VecDeque<Message>) {
	if tool_data.color_picker_editing_color_stop.is_some() {
		if tool_data.color_picker_transaction_open {
			responses.add(DocumentMessage::EndTransaction);
			tool_data.color_picker_transaction_open = false;
		}
		tool_data.color_picker_editing_color_stop = None;
	}
}

fn detect_hover_target(mouse: DVec2, document: &DocumentMessageHandler, viewport: &ViewportMessageHandler) -> GradientHoverTarget {
	for layer in document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface) {
		let Some((gradient, appearance, _source)) = resolve_gradient(layer, &document.network_interface) else {
			continue;
		};
		let gradient_to_viewport_transform = gradient_to_viewport_transform(layer, document);
		let unit_to_viewport = gradient_to_viewport_transform * appearance.transform;
		let (start, end) = gradient_handle_positions(unit_to_viewport);

		// Check the stops, endpoints, and midpoint diamonds, where the start of a gradient with a focus to move can take hold of it instead
		let start_moves_focus = appearance.can_move_focus(appearance.curvatures);
		let at_end = |position: f64| position.abs() < f64::EPSILON * 1000. || (1. - position).abs() < f64::EPSILON * 1000.;
		match line_handle_at(start, end, &gradient, appearance.settings, mouse) {
			Some(LineHandle::Midpoint(index)) => {
				let resettable = midpoint_is_resettable(gradient.midpoint(index));
				return GradientHoverTarget::Midpoint { resettable };
			}
			Some(LineHandle::Stop(index)) if !at_end(gradient.position(index, appearance.settings.cyclic)) => return GradientHoverTarget::Stop,
			Some(LineHandle::Stop(index)) => {
				let moves_focus = start_moves_focus && gradient.position(index, appearance.settings.cyclic).abs() < f64::EPSILON * 1000.;
				return GradientHoverTarget::Endpoint { moves_focus, has_stop: true };
			}
			Some(LineHandle::Endpoint(which)) => {
				let moves_focus = start_moves_focus && which == GradientEnd::Start;
				return GradientHoverTarget::Endpoint { moves_focus, has_stop: false };
			}
			None => {}
		}

		// Check gizmo handles, unless something on the gradient line takes the press
		let yields_to_line = line_takes_press(start, end, &gradient, appearance.settings, mouse);
		match gizmo_handle_at(mouse, unit_to_viewport, appearance.curvatures, appearance.has_editable_curvatures(), yields_to_line, viewport) {
			Some(GradientDragTarget::ContourCenter(_) | GradientDragTarget::ContourAxis(_)) => return GradientHoverTarget::ContourCenter,
			Some(GradientDragTarget::ContourRim(_)) => return GradientHoverTarget::ContourRim,
			Some(GradientDragTarget::Aspect(..)) => return GradientHoverTarget::Aspect,
			_ => {}
		}

		// Check insertion point on line
		if calculate_insertion(start, end, &gradient, appearance.settings, mouse).is_some() {
			return GradientHoverTarget::InsertionPoint;
		}
	}

	GradientHoverTarget::None
}

fn compute_selected_target(tool_data: &GradientToolData) -> GradientSelectedTarget {
	let Some(selected_gradient) = &tool_data.selected_gradient else {
		return GradientSelectedTarget::None;
	};

	match selected_gradient.dragging {
		GradientDragTarget::Stop(_) | GradientDragTarget::Start | GradientDragTarget::End => GradientSelectedTarget::Stop,
		GradientDragTarget::Midpoint(i) => {
			let resettable = i < selected_gradient.gradient.len() && midpoint_is_resettable(selected_gradient.gradient.midpoint(i));
			GradientSelectedTarget::Midpoint { resettable }
		}
		GradientDragTarget::New
		| GradientDragTarget::ContourCenter(_)
		| GradientDragTarget::ContourAxis(_)
		| GradientDragTarget::ContourRim(_)
		| GradientDragTarget::Focus
		| GradientDragTarget::Aspect(..) => GradientSelectedTarget::None,
	}
}

fn apply_gradient_update(
	data: &mut GradientToolData,
	context: &mut ToolActionMessageContext,
	responses: &mut VecDeque<Message>,
	condition: impl Fn((&Gradient, &GradientAppearance)) -> bool,
	update: impl Fn((&mut Gradient, &mut GradientAppearance)),
) {
	let selected_layers: Vec<_> = context
		.document
		.network_interface
		.selected_nodes()
		.selected_visible_layers(&context.document.network_interface)
		.collect();

	let mut transaction_started = false;
	for layer in selected_layers {
		if NodeGraphLayer::is_raster_layer(layer, &mut context.document.network_interface) {
			continue;
		}

		if let Some((mut gradient, mut appearance, _)) = resolve_gradient(layer, &context.document.network_interface)
			&& condition((&gradient, &appearance))
		{
			if !transaction_started {
				responses.add(DocumentMessage::StartTransaction);
				transaction_started = true;
			}
			update((&mut gradient, &mut appearance));

			// Only check for the gradient list once we know we'll write back, since this is a graph traversal per layer
			if get_upstream_gradient_value_node_id(layer, &context.document.network_interface).is_some() {
				// Read fresh from the layer, so its form's curvatures change only if the update chose another form
				dispatch_gradient_chain_writes(layer, &gradient, appearance, true, responses);
			} else {
				responses.add(GraphOperationMessage::FillGradientSet {
					layer,
					gradient,
					gradient_form: (appearance.curvature_source == CurvatureSource::Form).then_some(appearance.gradient_form),
					gradient_settings: appearance.settings,
					transform: Some(appearance.transform),
				});
			}
			dispatch_model_and_direction_writes(layer, appearance, responses);
		}
	}

	if transaction_started {
		responses.add(DocumentMessage::EndTransaction);
	}
	if let Some(selected_gradient) = &mut data.selected_gradient
		&& let Some(layer) = selected_gradient.layer
		&& !NodeGraphLayer::is_raster_layer(layer, &mut context.document.network_interface)
	{
		update((&mut selected_gradient.gradient, &mut selected_gradient.appearance));
	}
	responses.add(InspectorMessage::Refresh);
	data.has_selected_gradient = has_gradient_on_selected_layers(context.document);
	responses.add(ToolMessage::RefreshToolOptions);
}

/// Set a choice of how each selected layer's gradient is drawn in one history step, sending `message` for each gradient whose choice `differs` while leaving its other
/// attributes as they are, and making the same choice with `update` for the gradient being edited.
fn apply_gradient_choice(
	data: &mut GradientToolData,
	context: &mut ToolActionMessageContext,
	responses: &mut VecDeque<Message>,
	differs: impl Fn(&GradientAppearance) -> bool,
	update: impl Fn(&mut GradientAppearance),
	message: impl Fn(LayerNodeIdentifier) -> Message,
) {
	let selected_layers: Vec<_> = context
		.document
		.network_interface
		.selected_nodes()
		.selected_visible_layers(&context.document.network_interface)
		.collect();

	let mut transaction_started = false;
	for layer in selected_layers {
		if NodeGraphLayer::is_raster_layer(layer, &mut context.document.network_interface) {
			continue;
		}

		if let Some((_, appearance, _)) = resolve_gradient(layer, &context.document.network_interface)
			&& differs(&appearance)
		{
			if !transaction_started {
				responses.add(DocumentMessage::StartTransaction);
				transaction_started = true;
			}
			responses.add(message(layer));
		}
	}

	if transaction_started {
		responses.add(DocumentMessage::EndTransaction);
	}
	if let Some(selected_gradient) = &mut data.selected_gradient {
		update(&mut selected_gradient.appearance);
	}
	responses.add(InspectorMessage::Refresh);
	responses.add(ToolMessage::RefreshToolOptions);
}

/// Set new gradient stops on every selected layer's gradient. Unlike `apply_gradient_update`, this doesn't open its own
/// transaction so it can be called repeatedly during a color picker drag and have all the changes coalesced into a
/// single undo entry by the surrounding 'on_commit' callback.
fn apply_stops_update(data: &mut GradientToolData, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>, new_gradient: Gradient, settings: GradientSettings) {
	let selected_layers: Vec<_> = context
		.document
		.network_interface
		.selected_nodes()
		.selected_visible_layers(&context.document.network_interface)
		.collect();

	let mut updated_any_layer = false;
	for layer in selected_layers {
		if NodeGraphLayer::is_raster_layer(layer, &mut context.document.network_interface) {
			continue;
		}

		if get_upstream_gradient_value_node_id(layer, &context.document.network_interface).is_some() {
			responses.add(GraphOperationMessage::GradientCyclicSet {
				layer,
				gradient_cyclic: settings.cyclic,
			});
			responses.add(GraphOperationMessage::GradientStopsSet { layer, stops: new_gradient.clone() });
			responses.add(GraphOperationMessage::GradientSpreadSet {
				layer,
				gradient_spread: settings.spread,
			});
			responses.add(GraphOperationMessage::GradientSpaceSet {
				layer,
				gradient_space: settings.space,
			});
			responses.add(GraphOperationMessage::GradientHueDirectionSet {
				layer,
				gradient_hue_direction: settings.hue_direction,
			});
			responses.add(GraphOperationMessage::GradientInterpolationSet {
				layer,
				gradient_interpolation: settings.interpolation,
			});
			updated_any_layer = true;
		} else if let Some((_gradient, appearance, _source)) = resolve_gradient(layer, &context.document.network_interface) {
			responses.add(GraphOperationMessage::FillGradientSet {
				layer,
				gradient: new_gradient.clone(),
				gradient_form: None,
				gradient_settings: settings,
				transform: Some(appearance.transform),
			});
			updated_any_layer = true;
		}
	}

	if let Some(selected_gradient) = &mut data.selected_gradient {
		selected_gradient.gradient = new_gradient.clone();
		selected_gradient.appearance.settings = settings;
	}

	// When no selected layer had a gradient to update, the user is editing the tool's default gradient instead.
	// Save those stops so the widget keeps showing them until switching to another tool.
	if !updated_any_layer {
		data.default_gradient_stops = Some(new_gradient);
	}

	responses.add(InspectorMessage::Refresh);
	// Refresh the tool options so the swatch's `swatch_samples` update live as the user edits stops in the picker.
	responses.add(ToolMessage::RefreshToolOptions);
}

/// Find the first selected visible layer that has a gradient and return both the layer ID and its resolved gradient.
fn current_layer_and_gradient(document: &DocumentMessageHandler) -> (Option<LayerNodeIdentifier>, Option<(Gradient, GradientAppearance)>) {
	for layer in document.network_interface.selected_nodes().selected_visible_layers(&document.network_interface) {
		if let Some((gradient, appearance, _source)) = resolve_gradient(layer, &document.network_interface) {
			return (Some(layer), Some((gradient, appearance)));
		}
	}
	(None, None)
}

fn get_gradient_on_selected_layer(document: &DocumentMessageHandler) -> Option<(Gradient, GradientAppearance, GradientSource)> {
	document
		.network_interface
		.selected_nodes()
		.selected_visible_layers(&document.network_interface)
		.find_map(|layer| resolve_gradient(layer, &document.network_interface))
}

fn has_gradient_on_selected_layers(document: &DocumentMessageHandler) -> bool {
	get_gradient_on_selected_layer(document).is_some()
}

#[inline(always)]
fn midpoint_is_resettable(value: f64) -> bool {
	(value - 0.5).abs() >= f64::EPSILON * 1000.
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopId {
	Start,
	End,
	Middle(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum GradientHoverTarget {
	#[default]
	None,
	InsertionPoint,
	Stop,
	Endpoint {
		/// Whether it's the start of a gradient with a focus that Alt takes hold of instead.
		moves_focus: bool,
		/// Whether a color stop sits at it, which Alt takes off it.
		has_stop: bool,
	},
	Midpoint {
		resettable: bool,
	},
	ContourCenter,
	ContourRim,
	Aspect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum GradientSelectedTarget {
	#[default]
	None,
	Stop,
	Midpoint {
		resettable: bool,
	},
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum GradientDragHintState {
	#[default]
	NewGradient,
	Endpoint,
	EndStop,
	Stop,
	/// A stop the drag itself inserted, which Alt can't duplicate.
	InsertedStop,
	Midpoint {
		resettable: bool,
	},
	Contour,
	Focus,
	Aspect,
}

#[cfg(test)]
mod test_gradient {
	use super::{GradientHoverTarget, detect_hover_target, gradient_to_viewport_transform, midpoint_diamonds, midpoint_ratio_at};
	use crate::consts::{GRADIENT_MIDPOINT_MAX, GRADIENT_MIDPOINT_MIN};
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	use crate::messages::layout::utility_types::layout_widget::{DiffUpdate, Layout, LayoutTarget, Widget, WidgetInstance};
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;
	use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, OutputConnector};
	use crate::messages::tool::common_functionality::graph_modification_utils::get_fill_node_id_with_direct_fill_input;
	use crate::messages::tool::common_functionality::graph_modification_utils::get_upstream_gradient_value_node_id;
	pub use crate::test_utils::test_prelude::*;
	use glam::DAffine2;
	use graph_craft::document::value::TaggedValue;
	use graph_craft::document::{NodeId, NodeInput};
	use graphene_std::NodeParameter;
	use graphene_std::color::SRGBA8;
	use graphene_std::vector::style::{GradientDirection, GradientForm, GradientModel, GradientSpread, build_transform_with_y_preservation};
	use graphene_std::vector::style::{GradientHueDirection, GradientInterpolation, GradientSettings, GradientSpace};
	use graphene_std::vector::{Gradient, GradientRamp, GradientStop, fill};

	/// A line long enough that no interval in these tests trips the closely-packed-stops hiding rule.
	const UNCROWDED_LINE_LENGTH: f64 = 10_000.;

	const CYCLIC_SETTINGS: GradientSettings = GradientSettings {
		spread: GradientSpread::Pad,
		cyclic: true,
		space: GradientSpace::OkLab,
		hue_direction: GradientHueDirection::Shorter,
		interpolation: GradientInterpolation::Linear,
	};

	#[test]
	fn cyclic_adds_a_wrap_diamond_owned_by_the_last_stop() {
		let gradient = Gradient::from(vec![Color::BLACK, Color::WHITE]);

		// The elided cyclic stops sit at 0 and 0.5, so the wrapped interval spans the other half and centers its diamond at 0.75
		assert_eq!(midpoint_diamonds(&gradient, GradientSettings::default(), UNCROWDED_LINE_LENGTH), vec![(0, 0.5)]);
		assert_eq!(midpoint_diamonds(&gradient, CYCLIC_SETTINGS, UNCROWDED_LINE_LENGTH), vec![(0, 0.25), (1, 0.75)]);

		// A wrapped interval crossing the boundary places its diamond on whichever side the midpoint lands
		let mut offset = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		offset.set_positions(&[0.25, 0.5]);
		offset.set_midpoints(&[0.5, 0.9]);
		let diamonds = midpoint_diamonds(&offset, CYCLIC_SETTINGS, UNCROWDED_LINE_LENGTH);
		assert_eq!(diamonds[1].0, 1);
		assert!((diamonds[1].1 - 0.175).abs() < 1e-9, "the late wrap midpoint should land past the boundary, got {}", diamonds[1].1);

		// Stops pinned to both ends leave the wrapped interval no width, so it contributes no diamond
		let mut spanning = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		spanning.set_positions(&[0., 1.]);
		assert_eq!(midpoint_diamonds(&spanning, CYCLIC_SETTINGS, UNCROWDED_LINE_LENGTH), vec![(0, 0.5)]);
	}

	#[test]
	fn midpoint_diamonds_are_hidden_once_the_dots_beside_them_would_mostly_cover_them() {
		let mut crowded = Gradient::from(vec![Color::BLACK, Color::WHITE, Color::BLACK]);
		crowded.set_positions(&[0., 0.06, 1.]);

		// Between stops 12 pixels apart, the dots reach within a pixel of the diamond's center, which 24 pixels apart they clear
		assert!(midpoint_diamonds(&crowded, GradientSettings::default(), 200.).iter().all(|&(index, _)| index != 0));
		assert!(midpoint_diamonds(&crowded, GradientSettings::default(), 400.).iter().any(|&(index, _)| index == 0));

		// A cyclic gradient's wrapped interval centered on the line's ends is covered by their dots, unless its midpoint draws it clear of them
		let mut wrapped = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		wrapped.set_positions(&[0.1, 0.9]);
		assert!(midpoint_diamonds(&wrapped, CYCLIC_SETTINGS, 200.).iter().all(|&(index, _)| index != 1));
		wrapped.set_midpoints(&[0.5, 0.25]);
		assert!(midpoint_diamonds(&wrapped, CYCLIC_SETTINGS, 200.).iter().any(|&(index, _)| index == 1));
	}

	#[test]
	fn a_press_takes_the_line_handle_it_is_inside_or_else_the_one_with_the_nearest_outline() {
		use super::{LineHandle, line_handle_at};

		// Stops at 0 and 20 pixels along a 200 pixel line, with the diamond between them 7 pixels along
		let mut gradient = Gradient::from(vec![Color::BLACK, Color::WHITE, Color::BLACK]);
		gradient.set_positions(&[0., 0.1, 1.]);
		gradient.set_midpoints(&[0.35, 0.5, 0.5]);
		let at = |x: f64, y: f64| line_handle_at(DVec2::ZERO, DVec2::new(200., 0.), &gradient, GradientSettings::default(), DVec2::new(x, y));

		// Inside the diamond, it wins over the start's dot even where that dot's outline is nearer
		assert_eq!(at(7., 0.), Some(LineHandle::Midpoint(0)));

		// Inside both, the nearer center wins
		assert_eq!(at(3.4, 0.), Some(LineHandle::Stop(0)));
		assert_eq!(at(3.6, 0.), Some(LineHandle::Midpoint(0)));

		// Inside neither, the nearer outline wins among those within reach
		assert_eq!(at(7., 4.6), Some(LineHandle::Midpoint(0)));
		assert_eq!(at(-1., 7.), Some(LineHandle::Stop(0)));
		assert_eq!(at(60., 20.), None);
	}

	#[test]
	fn wrap_midpoint_drag_tracks_past_the_ends_and_saturates_across_the_dead_zone() {
		let mut gradient = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		gradient.set_positions(&[0.25, 0.5]);

		// Within the interval the ratio maps linearly, and overdragging past the line's end keeps tracking
		assert_eq!(midpoint_ratio_at(&gradient, 1, true, 0.875), Some(0.5));
		assert_eq!(midpoint_ratio_at(&gradient, 1, true, 1.0625), Some(0.75));

		// The dead zone between the outermost stops splits at its midpoint (0.375), each half saturating against the nearer end
		assert_eq!(midpoint_ratio_at(&gradient, 1, true, 0.45), Some(GRADIENT_MIDPOINT_MIN));
		assert_eq!(midpoint_ratio_at(&gradient, 1, true, 0.3), Some(GRADIENT_MIDPOINT_MAX));

		// A first stop at 0 leaves no room before the boundary, so the one-sided interval saturates like any other
		let mut one_sided = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		one_sided.set_positions(&[0., 0.5]);
		assert_eq!(midpoint_ratio_at(&one_sided, 1, true, 0.4), Some(GRADIENT_MIDPOINT_MIN));
		assert_eq!(midpoint_ratio_at(&one_sided, 1, true, 0.75), Some(0.5));

		// Ordinary intervals never wrap, and a zero-width interval has no ratio to give
		assert_eq!(midpoint_ratio_at(&gradient, 0, true, 0.375), Some(0.5));
		let mut degenerate = Gradient::from(vec![Color::BLACK, Color::WHITE]);
		degenerate.set_positions(&[0.5, 0.5]);
		assert_eq!(midpoint_ratio_at(&degenerate, 0, false, 0.5), None);
	}

	struct ResolvedGradient {
		stops: Gradient,
		gradient_spread: GradientSpread,
		transform: DAffine2,
	}

	impl ResolvedGradient {
		fn new(stops: Gradient, appearance: super::GradientAppearance) -> Self {
			Self {
				stops,
				gradient_spread: appearance.settings.spread,
				transform: appearance.transform,
			}
		}

		fn start(&self) -> DVec2 {
			self.transform.transform_point2(DVec2::ZERO)
		}

		fn end(&self) -> DVec2 {
			self.transform.transform_point2(DVec2::X)
		}
	}

	fn transform_from_line(start: DVec2, end: DVec2) -> DAffine2 {
		build_transform_with_y_preservation(DAffine2::IDENTITY, start, end)
	}

	async fn get_gradients_from_fill(editor: &mut EditorTestUtils) -> Vec<(ResolvedGradient, DAffine2)> {
		let document = editor.active_document();
		document
			.metadata()
			.all_layers()
			.filter_map(|layer| {
				// Only read Fill-owned gradient values, not chains
				let fill_node_id = get_fill_node_id_with_direct_fill_input(layer, &document.network_interface)?;
				let fill_node = document.network_interface.document_network().nodes.get(&fill_node_id)?;

				let (stops, gradient_spread) = match fill_node.input(fill::PaintInput)?.as_value()? {
					TaggedValue::GradientRamp(ramp) => (Gradient::from(ramp), ramp.gradient_spread),
					_ => return None,
				};

				let has_transform = matches!(fill_node.input(fill::HasTransformInput).and_then(|input| input.as_value()), Some(&TaggedValue::Bool(true)));
				let local_transform = match fill_node.input(fill::TransformInput).and_then(|input| input.as_value()) {
					Some(&TaggedValue::DAffine2(value)) if has_transform => value,
					_ => DAffine2::IDENTITY,
				};

				let gradient = ResolvedGradient {
					stops,
					gradient_spread,
					transform: local_transform,
				};

				let transform = gradient_to_viewport_transform(layer, document);
				Some((gradient, transform))
			})
			.collect()
	}

	async fn get_gradients_from_chain(editor: &mut EditorTestUtils) -> Vec<(ResolvedGradient, DAffine2)> {
		let document = editor.active_document();
		document
			.metadata()
			.all_layers()
			.filter_map(|layer| {
				// Only read actual gradient chains, not Fill-owned gradient values
				get_upstream_gradient_value_node_id(layer, &document.network_interface)?;

				let (gradient, appearance, _) = super::resolve_gradient(layer, &document.network_interface)?;
				let gradient = ResolvedGradient::new(gradient, appearance);
				let transform = gradient_to_viewport_transform(layer, document);
				Some((gradient, transform))
			})
			.collect()
	}

	async fn get_gradient_from_fill(editor: &mut EditorTestUtils) -> (ResolvedGradient, DAffine2) {
		let gradients = get_gradients_from_fill(editor).await;
		assert_eq!(gradients.len(), 1, "Expected 1 gradient fill, found {}", gradients.len());

		gradients.into_iter().next().unwrap()
	}

	async fn get_gradient_from_chain(editor: &mut EditorTestUtils) -> (ResolvedGradient, DAffine2) {
		let gradients = get_gradients_from_chain(editor).await;
		assert_eq!(gradients.len(), 1, "Expected 1 gradient chain, found {}", gradients.len());
		gradients.into_iter().next().unwrap()
	}

	fn assert_stops_at_positions(actual_positions: &[f64], expected_positions: &[f64], tolerance: f64) {
		assert_eq!(
			actual_positions.len(),
			expected_positions.len(),
			"Expected {} stops, found {}",
			expected_positions.len(),
			actual_positions.len()
		);

		for (i, (actual, expected)) in actual_positions.iter().zip(expected_positions.iter()).enumerate() {
			assert!((actual - expected).abs() < tolerance, "Stop {i}: Expected position near {expected}, got {actual}");
		}
	}

	async fn create_gradient_list_layer(editor: &mut EditorTestUtils) -> LayerNodeIdentifier {
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let document = editor.active_document();
		let layer = document.metadata().all_layers().next().unwrap();

		let gradient_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_value::IDENTIFIER)).await;

		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(gradient_node_id),
				input_connector: InputConnector::layer_secondary_input(layer.to_node()),
			})
			.await;

		editor
			.handle_message(NodeGraphMessage::SetInputValue {
				node_id: gradient_node_id,
				input_index: 1,
				value: TaggedValue::GradientRamp(GradientRamp::from(Gradient::new([
					GradientStop {
						position: 0.,
						midpoint: 0.5,
						color: Color::RED,
					},
					GradientStop {
						position: 1.,
						midpoint: 0.5,
						color: Color::BLUE,
					},
				])))
				.into(),
			})
			.await;

		layer
	}

	// Locks the parameter-level `#[default(Color::BLACK, Color::WHITE)]` machinery, since `Gradient::default()` is the empty list
	#[tokio::test]
	async fn gradient_value_node_defaults_to_black_to_white() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_value::IDENTIFIER)).await;

		let document = editor.active_document();
		let stops = document
			.network_interface
			.document_network()
			.nodes
			.get(&node_id)
			.and_then(|node| node.input(graphene_std::math_nodes::gradient_value::GradientInput))
			.and_then(|input| input.as_value())
			.cloned();
		let Some(TaggedValue::GradientRamp(ramp)) = stops else {
			panic!("expected a gradient default, got {stops:?}")
		};
		assert_eq!(
			Gradient::from(ramp).positions(false),
			vec![0., 1.],
			"the parameter default should be the black-to-white starting gradient"
		);
	}

	async fn create_fill_gradient_chain_layer(editor: &mut EditorTestUtils) -> LayerNodeIdentifier {
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let document = editor.active_document();
		let layer = document.metadata().all_layers().next().unwrap();
		let fill_node_id = get_fill_node_id_with_direct_fill_input(layer, &document.network_interface).expect("Fill node should exist");

		let gradient_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_value::IDENTIFIER)).await;

		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(gradient_node_id),
				input_connector: InputConnector::node(fill_node_id, fill::PaintInput),
			})
			.await;

		editor
			.handle_message(NodeGraphMessage::SetInputValue {
				node_id: gradient_node_id,
				input_index: 1,
				value: TaggedValue::GradientRamp(GradientRamp::from(Gradient::new([
					GradientStop {
						position: 0.,
						midpoint: 0.5,
						color: Color::RED,
					},
					GradientStop {
						position: 1.,
						midpoint: 0.5,
						color: Color::BLUE,
					},
				])))
				.into(),
			})
			.await;

		layer
	}

	#[tokio::test]
	async fn ignore_artboard() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Artboard, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 2., 2., 4., 4., ModifierKeys::empty()).await;
		assert!(get_gradients_from_fill(&mut editor).await.is_empty());
		assert!(get_gradients_from_chain(&mut editor).await.is_empty());
	}

	#[tokio::test]
	async fn ignore_raster() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.create_raster_image(Image::new(100, 100, Color::WHITE), Some((0., 0.))).await;
		editor.drag_tool(ToolType::Gradient, 2., 2., 4., 4., ModifierKeys::empty()).await;
		assert!(get_gradients_from_fill(&mut editor).await.is_empty());
		assert!(get_gradients_from_chain(&mut editor).await.is_empty());
	}

	#[tokio::test]
	async fn simple_draw() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.select_primary_color(Color::GREEN).await;
		editor.select_secondary_color(Color::BLUE).await;
		editor.drag_tool(ToolType::Gradient, 2., 3., 24., 4., ModifierKeys::empty()).await;

		let (gradient, transform) = get_gradient_from_fill(&mut editor).await;

		// Gradient goes from primary color to secondary color
		let stops = gradient.stops.iter().map(|stop| (stop.position, SRGBA8::from(stop.color))).collect::<Vec<_>>();
		assert_eq!(stops, vec![(0., SRGBA8::from(Color::GREEN)), (1., SRGBA8::from(Color::BLUE))]);
		assert!(transform.transform_point2(gradient.start()).abs_diff_eq(DVec2::new(2., 3.), 1e-10));
		assert!(transform.transform_point2(gradient.end()).abs_diff_eq(DVec2::new(24., 4.), 1e-10));
	}

	#[tokio::test]
	async fn draw_updates_fill_gradient_chain_line() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		let layer = create_fill_gradient_chain_layer(&mut editor).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.drag_tool(ToolType::Gradient, 2., 3., 24., 4., ModifierKeys::empty()).await;

		let (gradient, transform) = get_gradient_from_chain(&mut editor).await;

		// Gradient line is updated while existing stops are preserved
		assert!(transform.transform_point2(gradient.start()).abs_diff_eq(DVec2::new(2., 3.), 1e-10));
		assert!(transform.transform_point2(gradient.end()).abs_diff_eq(DVec2::new(24., 4.), 1e-10));
	}

	#[tokio::test]
	async fn snap_simple_draw() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor
			.handle_message(NavigationMessage::CanvasTiltSet {
				angle_radians: f64::consts::FRAC_PI_8,
			})
			.await;
		let start = DVec2::new(0., 0.);
		let end = DVec2::new(24., 4.);
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, start.x, start.y, end.x, end.y, ModifierKeys::SHIFT).await;

		let (gradient, transform) = get_gradient_from_fill(&mut editor).await;

		assert!(transform.transform_point2(gradient.start()).abs_diff_eq(start, 1e-10));

		// 15 degrees from horizontal
		let angle = f64::to_radians(15.);
		let direction = DVec2::new(angle.cos(), angle.sin());
		let expected = start + direction * (end - start).dot(direction);
		assert!(transform.transform_point2(gradient.end()).abs_diff_eq(expected, 1e-10));
	}

	#[tokio::test]
	async fn transformed_draw() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(NavigationMessage::CanvasTiltSet {
				angle_radians: f64::consts::FRAC_PI_8,
			})
			.await;
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;

		// Group rectangle
		let group_folder_type = GroupFolderType::Layer;
		editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;
		let metadata = editor.active_document().metadata();
		let mut layers = metadata.all_layers();
		let folder = layers.next().unwrap();
		let rectangle = layers.next().unwrap();
		assert_eq!(rectangle.parent(metadata), Some(folder));

		// Transform the group
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: folder,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(1., 2.), 0., -DVec2::X * 10.),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		editor.drag_tool(ToolType::Gradient, 2., 3., 24., 4., ModifierKeys::empty()).await;

		let (gradient, transform) = get_gradient_from_fill(&mut editor).await;

		assert!(transform.transform_point2(gradient.start()).abs_diff_eq(DVec2::new(2., 3.), 1e-10));
		assert!(transform.transform_point2(gradient.end()).abs_diff_eq(DVec2::new(24., 4.), 1e-10));
	}

	#[tokio::test]
	async fn click_to_insert_stop() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.select_primary_color(Color::GREEN).await;
		editor.select_secondary_color(Color::BLUE).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		// Get initial gradient state (should have 2 stops)
		let (initial_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(initial_gradient.stops.len(), 2, "Expected 2 stops, found {}", initial_gradient.stops.len());

		editor.select_tool(ToolType::Gradient).await;
		editor.move_mouse(25., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(25., 0., ModifierKeys::empty()).await;
		editor.left_mouseup(25., 0., ModifierKeys::empty()).await;

		// Check that a new stop has been added
		let (updated_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(updated_gradient.stops.len(), 3, "Expected 3 stops, found {}", updated_gradient.stops.len());

		let positions: Vec<f64> = updated_gradient.stops.iter().map(|stop| stop.position).collect();
		assert!(
			positions.iter().any(|pos| (pos - 0.25).abs() < 0.1),
			"Expected to find a stop near position 0.25, but found: {positions:?}"
		);
	}

	#[tokio::test]
	async fn dragging_endpoint_sets_correct_point() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;

		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 2. }).await;

		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;

		let document = editor.active_document();
		let selected_layer = document.network_interface.selected_nodes().selected_layers(document.metadata()).next().unwrap();
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: selected_layer,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(1.5, 0.8), 0.3, DVec2::new(10., -5.)),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		editor.select_primary_color(Color::GREEN).await;
		editor.select_secondary_color(Color::BLUE).await;

		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		// Get the initial gradient state
		let (initial_gradient, transform) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(initial_gradient.stops.len(), 2, "Expected 2 stops, found {}", initial_gradient.stops.len());

		// Verify initial gradient endpoints in viewport space
		let initial_start = transform.transform_point2(initial_gradient.start());
		let initial_end = transform.transform_point2(initial_gradient.end());
		assert!(initial_start.abs_diff_eq(DVec2::new(0., 0.), 1e-10));
		assert!(initial_end.abs_diff_eq(DVec2::new(100., 0.), 1e-10));

		editor.select_tool(ToolType::Gradient).await;

		// Simulate dragging the end point to a new position (100, 50)
		let start_pos = DVec2::new(100., 0.);
		let end_pos = DVec2::new(100., 50.);

		editor.move_mouse(start_pos.x, start_pos.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(start_pos.x, start_pos.y, ModifierKeys::empty()).await;
		editor.move_mouse(end_pos.x, end_pos.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor
			.mouseup(
				EditorPointerState {
					editor_position: end_pos,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		// Check the updated gradient
		let (updated_gradient, transform) = get_gradient_from_fill(&mut editor).await;

		// Verify the start point hasn't changed
		let updated_start = transform.transform_point2(updated_gradient.start());
		assert!(updated_start.abs_diff_eq(DVec2::new(0., 0.), 1e-10));

		// Verify the end point has been updated to the new position
		let updated_end = transform.transform_point2(updated_gradient.end());
		assert!(updated_end.abs_diff_eq(DVec2::new(100., 50.), 1e-10), "Expected end point at (100, 50), got {updated_end:?}");
	}

	#[tokio::test]
	async fn a_locked_layers_gradient_handles_cannot_be_dragged() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;

		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 10., 50., 90., 50., ModifierKeys::empty()).await;
		let (initial_gradient, initial_transform) = get_gradient_from_fill(&mut editor).await;

		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor
			.handle_message(NodeGraphMessage::SetLocked {
				node_id: layer.to_node(),
				network_path: Vec::new(),
				locked: true,
			})
			.await;

		// Dragging where the end handle is shown on an unlocked layer
		editor.drag_tool(ToolType::Gradient, 90., 50., 50., 90., ModifierKeys::empty()).await;

		let (gradient, transform) = get_gradient_from_fill(&mut editor).await;
		assert!(
			transform
				.transform_point2(gradient.end())
				.abs_diff_eq(initial_transform.transform_point2(initial_gradient.end()), 1e-10),
			"the locked layer's gradient end should stay put"
		);
	}

	#[tokio::test]
	async fn dragging_stop_reorders_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.select_primary_color(Color::GREEN).await;
		editor.select_secondary_color(Color::BLUE).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		editor.select_tool(ToolType::Gradient).await;

		// Add a middle stop at 25%
		editor.move_mouse(25., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(25., 0., ModifierKeys::empty()).await;
		editor.left_mouseup(25., 0., ModifierKeys::empty()).await;

		let (initial_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(initial_gradient.stops.len(), 3, "Expected 3 stops, found {}", initial_gradient.stops.len());

		// Verify initial stop positions and colors
		let mut stops = initial_gradient.stops.clone();
		stops.sort(false);

		let positions: Vec<f64> = stops.iter().map(|stop| stop.position).collect();
		assert_stops_at_positions(&positions, &[0., 0.25, 1.], 0.1);

		let middle_color = SRGBA8::from(stops.color(1).unwrap());

		// Simulate dragging the middle stop to position 0.8
		let click_position = DVec2::new(25., 0.);
		editor
			.mousedown(
				EditorPointerState {
					editor_position: click_position,
					mouse_keys: MouseKeys::LEFT,
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		let drag_position = DVec2::new(80., 0.);
		editor.move_mouse(drag_position.x, drag_position.y, ModifierKeys::empty(), MouseKeys::LEFT).await;

		editor
			.mouseup(
				EditorPointerState {
					editor_position: drag_position,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		let (updated_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(updated_gradient.stops.len(), 3, "Expected 3 stops after dragging, found {}", updated_gradient.stops.len());

		// Verify updated stop positions and colors
		let mut updated_stops = updated_gradient.stops.clone();
		updated_stops.sort(false);

		// Check positions are now correctly ordered
		let updated_positions: Vec<f64> = updated_stops.iter().map(|stop| stop.position).collect();
		assert_stops_at_positions(&updated_positions, &[0., 0.8, 1.], 0.1);

		// Colors should maintain their associations with the stop points
		assert_eq!(SRGBA8::from(updated_stops.color(0).unwrap()), SRGBA8::from(Color::GREEN));
		assert_eq!(SRGBA8::from(updated_stops.color(1).unwrap()), middle_color);
		assert_eq!(SRGBA8::from(updated_stops.color(2).unwrap()), SRGBA8::from(Color::BLUE));
	}

	#[tokio::test]
	async fn select_and_delete_removes_stop() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.select_primary_color(Color::GREEN).await;
		editor.select_secondary_color(Color::BLUE).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		// Get initial gradient state (should have 2 stops)
		let (initial_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(initial_gradient.stops.len(), 2, "Expected 2 stops, found {}", initial_gradient.stops.len());

		editor.select_tool(ToolType::Gradient).await;

		// Add two middle stops
		editor.move_mouse(25., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(25., 0., ModifierKeys::empty()).await;
		editor.left_mouseup(25., 0., ModifierKeys::empty()).await;

		editor.move_mouse(75., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(75., 0., ModifierKeys::empty()).await;
		editor.left_mouseup(75., 0., ModifierKeys::empty()).await;

		let (updated_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(updated_gradient.stops.len(), 4, "Expected 4 stops, found {}", updated_gradient.stops.len());

		let positions: Vec<f64> = updated_gradient.stops.iter().map(|stop| stop.position).collect();

		// Use helper function to verify positions
		assert_stops_at_positions(&positions, &[0., 0.25, 0.75, 1.], 0.05);

		// Select the stop at position 0.75 and delete it
		let position2 = DVec2::new(75., 0.);
		editor.move_mouse(position2.x, position2.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(position2.x, position2.y, ModifierKeys::empty()).await;
		editor
			.mouseup(
				EditorPointerState {
					editor_position: position2,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		editor.press(Key::Delete, ModifierKeys::empty()).await;

		// Verify we now have 3 stops
		let (final_gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(final_gradient.stops.len(), 3, "Expected 3 stops after deletion, found {}", final_gradient.stops.len());

		let final_positions: Vec<f64> = final_gradient.stops.iter().map(|stop| stop.position).collect();

		// Verify final positions with helper function
		assert_stops_at_positions(&final_positions, &[0., 0.25, 1.], 0.05);

		// Additional verification that 0.75 stop is gone
		assert!(!final_positions.iter().any(|pos| (pos - 0.75).abs() < 0.05), "Stop at position 0.75 should have been deleted");
	}

	#[tokio::test]
	async fn a_click_slipping_under_the_drag_threshold_draws_no_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		editor.drag_tool(ToolType::Gradient, 30., 40., 30.5, 40., ModifierKeys::empty()).await;

		assert!(
			get_gradients_from_fill(&mut editor).await.is_empty(),
			"a click that barely moves shouldn't replace the fill with a gradient"
		);
	}

	#[tokio::test]
	async fn a_new_gradient_drag_released_back_where_it_was_pressed_draws_no_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		editor.select_tool(ToolType::Gradient).await;
		editor.move_mouse(30., 40., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(30., 40., ModifierKeys::empty()).await;
		editor.move_mouse(60., 40., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.move_mouse(30.5, 40., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(30.5, 40., ModifierKeys::empty()).await;

		assert!(
			get_gradients_from_fill(&mut editor).await.is_empty(),
			"a drag that comes back to where it was pressed shouldn't replace the fill with a gradient"
		);
	}

	#[tokio::test]
	async fn a_click_beside_a_snap_target_slipping_under_the_drag_threshold_draws_no_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		// The press lands a few pixels inside the left edge, which it snaps onto
		editor.drag_tool(ToolType::Gradient, 3., 50., 3.5, 50., ModifierKeys::empty()).await;

		assert!(
			get_gradients_from_fill(&mut editor).await.is_empty(),
			"a click that snaps and barely moves shouldn't replace the fill with a gradient"
		);
	}

	#[tokio::test]
	async fn delete_mid_drag_of_an_end_restores_its_line() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;

		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		// A middle stop, so deleting an end leaves a gradient
		editor.move_mouse(60., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(60., 0., ModifierKeys::empty()).await;
		editor.left_mouseup(60., 0., ModifierKeys::empty()).await;

		// Drag the end down, then press Delete before releasing
		editor.move_mouse(100., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(100., 0., ModifierKeys::empty()).await;
		editor.move_mouse(100., 50., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		editor.left_mouseup(100., 50., ModifierKeys::empty()).await;

		let (gradient, transform) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(gradient.stops.len(), 2, "the end stop should be deleted");
		let (start, end) = (transform.transform_point2(gradient.start()), transform.transform_point2(gradient.end()));
		assert!(start.abs_diff_eq(DVec2::new(0., 0.), 1e-6), "the start should stay put, got {start:?}");
		assert!(end.abs_diff_eq(DVec2::new(60., 0.), 1e-6), "the line should end at the middle stop on the undragged line, got {end:?}");
	}

	#[tokio::test]
	async fn esc_deselects_the_stop_so_delete_removes_the_layer() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		// Clicking the line adds a stop and selects it
		editor.move_mouse(60., 0., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(60., 0., ModifierKeys::empty()).await;
		editor.left_mouseup(60., 0., ModifierKeys::empty()).await;
		assert_eq!(get_gradient_from_fill(&mut editor).await.0.stops.len(), 3);

		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.press(Key::Delete, ModifierKeys::empty()).await;

		assert_eq!(editor.active_document().metadata().all_layers().count(), 0, "with the stop deselected, Delete should remove the layer");
	}

	#[tokio::test]
	async fn delete_removes_layer_when_no_stop_selected() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Create a layer and switch to the Gradient tool without engaging any gradient handle
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.select_tool(ToolType::Gradient).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 1, "Expected the rectangle layer to exist");

		// With no color stop selected, Delete should fall through to deleting the selected layer
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 0, "Expected the layer to be deleted");
	}

	#[tokio::test]
	async fn delete_removes_layer_after_drawing_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Draw a fresh gradient, which leaves `selected_gradient` set to the `New` drag target rather than a selected stop
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 1, "Expected the rectangle layer to exist");

		// Since no stop is selected (`New` isn't a deletable handle), Delete should still delete the layer
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 0, "Expected the layer to be deleted after drawing a gradient");
	}

	/// Build the JS-boundary ramp the stops swatch's picker would send when choosing a new gradient spread.
	fn ramp_with_spread(stops: &Gradient, gradient_spread: GradientSpread) -> GradientRamp<SRGBA8> {
		GradientRamp::<SRGBA8>::from(&GradientRamp {
			gradient_spread,
			..GradientRamp::from(stops)
		})
	}

	#[tokio::test]
	async fn customized_stops_start_the_next_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		// With nothing selected, editing the control bar's stops sets up the next gradient
		let custom = Gradient::new([
			GradientStop {
				position: 0.,
				midpoint: 0.5,
				color: Color::RED,
			},
			GradientStop {
				position: 1.,
				midpoint: 0.5,
				color: Color::BLUE,
			},
		]);
		editor.select_tool(ToolType::Gradient).await;
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&custom, GradientSpread::Pad),
			})
			.await;
		editor.drag_tool(ToolType::Gradient, 10., 50., 90., 50., ModifierKeys::empty()).await;

		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		let colors: Vec<_> = gradient.stops.iter().map(|stop| SRGBA8::from(stop.color)).collect();
		assert_eq!(colors, vec![SRGBA8::from(Color::RED), SRGBA8::from(Color::BLUE)], "the new gradient should use the customized stops");
	}

	#[tokio::test]
	async fn customized_stops_survive_esc_until_switching_tools() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		let custom = Gradient::new([
			GradientStop {
				position: 0.,
				midpoint: 0.5,
				color: Color::RED,
			},
			GradientStop {
				position: 1.,
				midpoint: 0.5,
				color: Color::BLUE,
			},
		]);
		editor.select_tool(ToolType::Gradient).await;
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&custom, GradientSpread::Pad),
			})
			.await;

		// Esc while idle keeps the customized stops
		editor.handle_message(GradientToolMessage::Abort).await;
		editor.drag_tool(ToolType::Gradient, 10., 50., 90., 50., ModifierKeys::empty()).await;
		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		let colors: Vec<_> = gradient.stops.iter().map(|stop| SRGBA8::from(stop.color)).collect();
		assert_eq!(colors, vec![SRGBA8::from(Color::RED), SRGBA8::from(Color::BLUE)], "Esc should keep the customized stops");

		// Switching to another tool and back returns to the working colors
		editor.handle_message(DocumentMessage::Undo).await;
		editor.select_tool(ToolType::Select).await;
		editor.drag_tool(ToolType::Gradient, 10., 50., 90., 50., ModifierKeys::empty()).await;
		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		let colors: Vec<_> = gradient.stops.iter().map(|stop| SRGBA8::from(stop.color)).collect();
		assert_eq!(
			colors,
			vec![SRGBA8::from(Color::BLACK), SRGBA8::from(Color::WHITE)],
			"switching tools should discard the customized stops"
		);
	}

	#[tokio::test]
	async fn change_gradient_spread() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 10., 10., 90., 90., ModifierKeys::empty()).await;

		// Verify default gradient spread is Pad
		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Pad);

		// Update the gradient spread to Repeat
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&gradient.stops, GradientSpread::Repeat),
			})
			.await;

		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Repeat);

		// Update the gradient spread to Reflect
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&gradient.stops, GradientSpread::Reflect),
			})
			.await;

		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Reflect);
	}

	#[tokio::test]
	async fn hover_finds_evenly_spaced_stops_on_a_cyclic_gradient() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 10., 50., 90., 50., ModifierKeys::empty()).await;

		// Two stops spaced evenly around a cycle sit at 0 and 0.5, positions the picker leaves implicit
		let stops = Gradient::new([
			GradientStop {
				position: 0.,
				midpoint: 0.5,
				color: Color::BLACK,
			},
			GradientStop {
				position: 0.5,
				midpoint: 0.5,
				color: Color::WHITE,
			},
		]);
		let ramp = GradientRamp::<SRGBA8>::from(&GradientRamp {
			gradient_cyclic: true,
			..GradientRamp::from(&stops)
		});
		editor.handle_message(GradientToolMessage::UpdateRamp { ramp }).await;

		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert!(!gradient.stops.has_position_attribute(), "the evenly spaced positions should be implicit");
		assert_eq!(
			detect_hover_target(DVec2::new(50., 50.), editor.active_document(), &ViewportMessageHandler::default()),
			GradientHoverTarget::Stop
		);
	}

	#[tokio::test]
	async fn change_gradient_spread_chain() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_fill_gradient_chain_layer(&mut editor).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;

		// Verify default gradient spread is Pad
		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Pad);

		// Update the gradient spread to Repeat
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&gradient.stops, GradientSpread::Repeat),
			})
			.await;

		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Repeat);

		// Update the gradient spread to Reflect
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&gradient.stops, GradientSpread::Reflect),
			})
			.await;

		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Reflect);
	}

	#[tokio::test]
	async fn spread_set_on_the_gradient_value_node_reaches_the_tool() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_fill_gradient_chain_layer(&mut editor).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;

		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Pad);

		// Stamp the spread into the value node's ramp, the way the Inspector's color picker writes it
		let gradient_value_id = {
			let network_interface = &editor.active_document().network_interface;
			get_upstream_gradient_value_node_id(layer, network_interface).expect("the chain should have a gradient value node")
		};
		editor
			.handle_message(NodeGraphMessage::SetInputValue {
				node_id: gradient_value_id,
				input_index: graphene_std::math_nodes::gradient_value::GradientInput::INDEX,
				value: TaggedValue::GradientRamp(GradientRamp {
					gradient_spread: GradientSpread::Repeat,
					..GradientRamp::from(&gradient.stops)
				})
				.into(),
			})
			.await;

		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Repeat, "the tool should read the spread baked into the value node");

		// Editing the stops must carry that spread through rather than stamping the default back over it
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&gradient.stops, GradientSpread::Repeat),
			})
			.await;

		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		assert_eq!(gradient.gradient_spread, GradientSpread::Repeat, "editing the stops should preserve the spread");
	}

	#[tokio::test]
	async fn spread_set_from_the_tool_lands_on_the_gradient_value_node() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_chain_source_gradient_settings;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_fill_gradient_chain_layer(&mut editor).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;

		let (gradient, _) = get_gradient_from_chain(&mut editor).await;
		editor
			.handle_message(GradientToolMessage::UpdateRamp {
				ramp: ramp_with_spread(&gradient.stops, GradientSpread::Reflect),
			})
			.await;

		// The Inspector reads the value node's own ramp, so the spread has to be stored there
		let network_interface = &editor.active_document().network_interface;
		assert_eq!(
			get_chain_source_gradient_settings(layer, network_interface).map(|settings| settings.spread),
			Some(GradientSpread::Reflect),
			"the spread should be written into the gradient value's ramp"
		);

		let spread_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_spread::IDENTIFIER);
		let inserted_spread_node = network_interface
			.document_network()
			.nodes
			.keys()
			.any(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&spread_reference));
		assert!(!inserted_spread_node, "the tool should leave graph topology alone rather than authoring a 'Gradient Spread' node");
	}

	#[tokio::test]
	async fn gradient_list_layer_drag_endpoint() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_gradient_list_layer(&mut editor).await;

		// Create original transform for the control geometry and apply it
		let initial_start = DVec2::new(10., 50.);
		let initial_end = DVec2::new(200., 50.);
		let stops = Gradient::new([
			GradientStop {
				position: 0.,
				midpoint: 0.5,
				color: Color::RED,
			},
			GradientStop {
				position: 1.,
				midpoint: 0.5,
				color: Color::BLUE,
			},
		]);
		editor.handle_message(GraphOperationMessage::GradientStopsSet { layer, stops }).await;
		editor
			.handle_message(GraphOperationMessage::GradientTransformSet {
				layer,
				transform: transform_from_line(initial_start, initial_end),
			})
			.await;

		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		let document = editor.active_document();
		let to_viewport_transform = gradient_to_viewport_transform(layer, document);
		let (gradient, appearance, _) = super::resolve_gradient(layer, &document.network_interface).unwrap();
		let gradient = ResolvedGradient::new(gradient, appearance);
		let viewport_start = to_viewport_transform.transform_point2(gradient.start());
		let viewport_end = to_viewport_transform.transform_point2(gradient.end());

		// Drag target of the end point, move 80px down
		let new_viewport_end = viewport_end + DVec2::new(0., 80.);
		editor.select_tool(ToolType::Gradient).await;
		editor.move_mouse(viewport_end.x, viewport_end.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(viewport_end.x, viewport_end.y, ModifierKeys::empty()).await;
		editor.move_mouse(new_viewport_end.x, new_viewport_end.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor
			.mouseup(
				EditorPointerState {
					editor_position: new_viewport_end,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		// Verify if the gradient position is updated correctly
		let document = editor.active_document();
		let (updated, appearance, _) = super::resolve_gradient(layer, &document.network_interface).expect("Gradient should exist after drag");
		let updated = ResolvedGradient::new(updated, appearance);
		let updated_to_viewport_transform = gradient_to_viewport_transform(layer, document);
		let updated_viewport_start = updated_to_viewport_transform.transform_point2(updated.start());
		let updated_viewport_end = updated_to_viewport_transform.transform_point2(updated.end());

		assert!(
			updated_viewport_start.abs_diff_eq(viewport_start, 1.),
			"Start should not move. Expected {viewport_start:?}, got {updated_viewport_start:?}"
		);
		assert!(
			updated_viewport_end.abs_diff_eq(new_viewport_end, 1.),
			"End should move to new position. Expected {new_viewport_end:?}, got {updated_viewport_end:?}"
		);
	}

	#[tokio::test]
	async fn gradient_list_layer_preserves_stops() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_gradient_list_layer(&mut editor).await;

		// Set up a 3-stop gradient with distinct colors
		let original_stops = Gradient::new([
			GradientStop {
				position: 0.,
				midpoint: 0.5,
				color: Color::RED,
			},
			GradientStop {
				position: 0.5,
				midpoint: 0.5,
				color: Color::GREEN,
			},
			GradientStop {
				position: 1.,
				midpoint: 0.5,
				color: Color::BLUE,
			},
		]);
		let initial_start = DVec2::new(10., 50.);
		let initial_end = DVec2::new(200., 50.);
		editor.handle_message(GraphOperationMessage::GradientStopsSet { layer, stops: original_stops.clone() }).await;
		editor
			.handle_message(GraphOperationMessage::GradientTransformSet {
				layer,
				transform: transform_from_line(initial_start, initial_end),
			})
			.await;

		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		let document = editor.active_document();
		let to_viewport_transform = gradient_to_viewport_transform(layer, document);
		let (gradient, appearance, _) = super::resolve_gradient(layer, &document.network_interface).unwrap();
		let gradient = ResolvedGradient::new(gradient, appearance);
		let viewport_end = to_viewport_transform.transform_point2(gradient.end());

		// Drag the end point 80px down
		let new_viewport_end = viewport_end + DVec2::new(0., 80.);
		editor.select_tool(ToolType::Gradient).await;
		editor.move_mouse(viewport_end.x, viewport_end.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(viewport_end.x, viewport_end.y, ModifierKeys::empty()).await;
		editor.move_mouse(new_viewport_end.x, new_viewport_end.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor
			.mouseup(
				EditorPointerState {
					editor_position: new_viewport_end,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		// Verify stops are preserved after dragging
		let document = editor.active_document();
		let (updated, appearance, _) = super::resolve_gradient(layer, &document.network_interface).expect("Gradient should exist after drag");
		let updated = ResolvedGradient::new(updated, appearance);

		assert_eq!(updated.stops.len(), 3, "Stop count should be preserved");
		assert_stops_at_positions(&updated.stops.positions(false), &[0., 0.5, 1.], 1e-10);
		assert_eq!(SRGBA8::from(updated.stops.color(0).unwrap()), SRGBA8::from(Color::RED), "First stop color should be preserved");
		assert_eq!(SRGBA8::from(updated.stops.color(1).unwrap()), SRGBA8::from(Color::GREEN), "Middle stop color should be preserved");
		assert_eq!(SRGBA8::from(updated.stops.color(2).unwrap()), SRGBA8::from(Color::BLUE), "Last stop color should be preserved");
	}

	// When the gradient chain feeds a 'Fill' node's secondary input it's an unencapsulated side-branch (no layer
	// background to lay it out), so a node inserted there must be placed onto the displaced feeder's spot in absolute
	// graph space rather than stranded at the origin.
	#[tokio::test]
	async fn gradient_chain_node_on_fill_secondary_input_takes_feeder_slot() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Ellipse, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();

		// Find the 'Fill' node in the layer's primary chain.
		let fill_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER);
		let fill_node_id = {
			let network_interface = &editor.active_document().network_interface;
			network_interface
				.document_network()
				.nodes
				.keys()
				.copied()
				.find(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&fill_reference))
				.expect("Fill node should exist")
		};

		// Feed a 'Gradient Value' node into the Fill node's secondary (fill) input.
		let gradient_value_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_value::IDENTIFIER)).await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(gradient_value_id),
				input_connector: InputConnector::node(fill_node_id, graphene_std::vector::fill::PaintInput),
			})
			.await;
		editor
			.handle_message(NodeGraphMessage::SetInputValue {
				node_id: gradient_value_id,
				input_index: 1,
				value: TaggedValue::GradientRamp(GradientRamp::from(Gradient::new([
					GradientStop {
						position: 0.,
						midpoint: 0.5,
						color: Color::RED,
					},
					GradientStop {
						position: 1.,
						midpoint: 0.5,
						color: Color::BLUE,
					},
				])))
				.into(),
			})
			.await;

		// Move the feeder off the origin so its slot is unambiguous, then record where it sits.
		editor
			.handle_message(NodeGraphMessage::ShiftNodePosition {
				node_id: gradient_value_id,
				x: 4,
				y: 6,
			})
			.await;
		let feeder_position = editor.active_document_mut().network_interface.position(&gradient_value_id, &[]).expect("Gradient Value position");

		// Set the gradient form through the tool, which splices a 'Gradient Curvature' node onto the Fill's fill input wire.
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;
		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Radial),
			})
			.await;

		let form_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_curvature::IDENTIFIER);
		let form_node_id = {
			let network_interface = &editor.active_document().network_interface;
			network_interface
				.document_network()
				.nodes
				.keys()
				.copied()
				.find(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&form_reference))
				.expect("Gradient Curvature node should have been inserted")
		};

		let form_position = editor.active_document_mut().network_interface.position(&form_node_id, &[]).expect("Gradient Curvature position");
		let feeder_position_after = editor.active_document_mut().network_interface.position(&gradient_value_id, &[]).expect("Gradient Value position after");

		assert_eq!(form_position, feeder_position, "the inserted node should occupy the feeder's former slot, not the graph origin");
		assert_eq!(
			feeder_position_after,
			feeder_position - glam::IVec2::new(crate::consts::NODE_CHAIN_WIDTH, 0),
			"the feeder's branch should shift one chain-width left to make room"
		);
	}

	#[tokio::test]
	async fn whole_expanse_gradient_reports_control_geometry_outline_bounds() {
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: NodeId::new(),
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		// A gradient dragged across a blank layer paints its whole expanse via a 'Gradient Value' chain
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;
		assert!(get_upstream_gradient_value_node_id(layer, &editor.active_document().network_interface).is_some());

		let bounds = editor.active_document().metadata().bounding_box_with_transform(layer, DAffine2::IDENTITY);
		assert_eq!(bounds, Some([DVec2::ZERO, DVec2::X]), "a linear expanse's local bounds should be its canonical gradient line");

		// A linear's control line has no interior, so it registers as outline only
		let click_targets = editor.active_document().metadata().click_targets(layer);
		assert!(click_targets.is_none_or(|targets| targets.is_empty()), "a linear expanse should gain no click targets");

		// Switching the form swaps the control geometry to the radial unit circle
		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Radial),
			})
			.await;
		let bounds = editor.active_document().metadata().bounding_box_with_transform(layer, DAffine2::IDENTITY);
		assert_eq!(bounds, Some([DVec2::splat(-1.), DVec2::splat(1.)]), "a radial expanse's local bounds should be its unit circle");

		// A radial's main ellipse doubles as the layer's draggable handle regardless of spread
		let click_targets = editor.active_document().metadata().click_targets(layer).expect("a radial expanse should be clickable");
		assert!(
			click_targets.iter().any(|target| target.intersect_point_no_stroke(DVec2::ZERO)),
			"the ellipse interior should register a hit"
		);
	}

	#[tokio::test]
	async fn chain_stop_placement_composes_through_setter_nodes() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_gradient_stops;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_gradient_list_layer(&mut editor).await;

		let count_nodes = |editor: &mut EditorTestUtils, reference: &DefinitionIdentifier| {
			let document = editor.active_document();
			let network_interface = &document.network_interface;
			network_interface
				.document_network()
				.nodes
				.keys()
				.filter(|&node_id| network_interface.reference(node_id, &[]).as_ref() == Some(reference))
				.count()
		};
		let positions_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_positions::IDENTIFIER);

		// Setter ops are update-only: without a user-authored setter node they are no-ops, since the stops value carries placement
		editor.handle_message(GraphOperationMessage::GradientPositionsSet { layer, positions: vec![0., 0.25] }).await;
		assert_eq!(count_nodes(&mut editor, &positions_reference), 0, "the op must not insert a Gradient Positions node");

		// Wire Gradient Positions and Gradient Midpoints nodes into the chain like a user would
		let gradient_value_id = {
			let document = editor.active_document();
			get_upstream_gradient_value_node_id(layer, &document.network_interface).expect("Gradient Value node should exist")
		};
		let positions_node_id = editor
			.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_positions::IDENTIFIER))
			.await;
		let midpoints_node_id = editor
			.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_midpoints::IDENTIFIER))
			.await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(gradient_value_id),
				input_connector: InputConnector::node_at_index(positions_node_id, 0),
			})
			.await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(positions_node_id),
				input_connector: InputConnector::node_at_index(midpoints_node_id, 0),
			})
			.await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(midpoints_node_id),
				input_connector: InputConnector::layer_secondary_input(layer.to_node()),
			})
			.await;

		// Now the ops update the existing nodes, and the chain read composes their attributes over the stops value
		editor.handle_message(GraphOperationMessage::GradientPositionsSet { layer, positions: vec![0., 0.25] }).await;
		editor.handle_message(GraphOperationMessage::GradientMidpointsSet { layer, midpoints: vec![0.7, 0.5] }).await;
		let document = editor.active_document();
		let stops = get_gradient_stops(layer, &document.network_interface).expect("the chain should resolve stops");
		assert_stops_at_positions(&stops.positions(false), &[0., 0.25], 1e-10);
		assert_eq!(stops.midpoints(), vec![0.7, 0.5]);

		// An empty update restores the default placement, overriding the value's own explicit placement at runtime
		editor.handle_message(GraphOperationMessage::GradientPositionsSet { layer, positions: vec![] }).await;
		let document = editor.active_document();
		let stops = get_gradient_stops(layer, &document.network_interface).expect("the chain should resolve stops");
		assert_stops_at_positions(&stops.positions(false), &[0., 1.], 1e-10);
		assert!(!stops.has_position_attribute(), "the empty setter value should clear the attribute");

		// A wired setter input is procedural authorship, which the update must leave untouched rather than bake over
		let number_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::number_value::IDENTIFIER)).await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(number_node_id),
				input_connector: InputConnector::node(positions_node_id, graphene_std::math_nodes::gradient_positions::PositionsInput),
			})
			.await;
		editor.handle_message(GraphOperationMessage::GradientPositionsSet { layer, positions: vec![0., 0.5] }).await;
		let document = editor.active_document();
		let positions_input = document
			.network_interface
			.document_network()
			.nodes
			.get(&positions_node_id)
			.and_then(|node| node.input(graphene_std::math_nodes::gradient_positions::PositionsInput))
			.expect("the positions input should exist");
		assert!(matches!(positions_input, NodeInput::Node { .. }), "the wired positions input must survive the baked write");
	}

	/// Drags the end of a layer's gradient by `offset` in the viewport with the Gradient tool, returning where the end was dragged to.
	async fn drag_gradient_end(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier, offset: DVec2) -> DVec2 {
		let document = editor.active_document();
		let (_, appearance, _) = super::resolve_gradient(layer, &document.network_interface).expect("the layer should have a gradient");
		let end = (gradient_to_viewport_transform(layer, document) * appearance.transform).transform_point2(DVec2::X);
		let dragged_end = end + offset;

		editor.move_mouse(end.x, end.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(end.x, end.y, ModifierKeys::empty()).await;
		editor.move_mouse(dragged_end.x, dragged_end.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor
			.mouseup(
				EditorPointerState {
					editor_position: dragged_end,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		dragged_end
	}

	/// Makes a layer drawing a gradient list along the line from (10, 50) to (200, 50) and selects it with the Gradient tool, then chooses
	/// the radial form, which inserts a 'Gradient Curvature' node. Returns the layer and that node.
	async fn radial_gradient_list_layer(editor: &mut EditorTestUtils) -> (LayerNodeIdentifier, NodeId) {
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		let layer = create_gradient_list_layer(editor).await;
		editor
			.handle_message(GraphOperationMessage::GradientTransformSet {
				layer,
				transform: transform_from_line(DVec2::new(10., 50.), DVec2::new(200., 50.)),
			})
			.await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;

		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Radial),
			})
			.await;
		let curvature_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_curvature::IDENTIFIER);
		let network_interface = &editor.active_document().network_interface;
		let curvature_node_id = network_interface
			.document_network()
			.nodes
			.keys()
			.copied()
			.find(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&curvature_reference))
			.expect("Gradient Curvature node should have been inserted");
		assert_eq!(
			curvature_inputs(editor, curvature_node_id),
			inputs_holding(GradientForm::Radial.curvatures()),
			"the inserted node should hold the radial form's curvatures"
		);

		(layer, curvature_node_id)
	}

	/// Sets both curvatures of a 'Gradient Curvature' node, as its sliders in the Properties panel do.
	async fn set_curvatures(editor: &mut EditorTestUtils, curvature_node_id: NodeId, curvatures: [f64; 2]) {
		use graphene_std::math_nodes::gradient_curvature::{EndCurvatureInput, StartCurvatureInput};

		for (input_index, curvature) in [StartCurvatureInput::INDEX, EndCurvatureInput::INDEX].into_iter().zip(curvatures) {
			editor
				.handle_message(NodeGraphMessage::SetInputValue {
					node_id: curvature_node_id,
					input_index,
					value: TaggedValue::Number(curvature).into(),
				})
				.await;
		}
	}

	/// The start and end curvature inputs of a 'Gradient Curvature' node.
	fn curvature_inputs(editor: &EditorTestUtils, curvature_node_id: NodeId) -> [Option<NodeInput>; 2] {
		use graphene_std::math_nodes::gradient_curvature::{EndCurvatureInput, StartCurvatureInput};

		let node = &editor.active_document().network_interface.document_network().nodes[&curvature_node_id];
		[node.input(StartCurvatureInput).cloned(), node.input(EndCurvatureInput).cloned()]
	}

	/// The curvature inputs holding these values.
	fn inputs_holding(curvatures: [f64; 2]) -> [Option<NodeInput>; 2] {
		curvatures.map(|curvature| Some(NodeInput::value(TaggedValue::Number(curvature), false)))
	}

	/// The Form radio's chosen entry and whether it's disabled, as last sent to the control bar among these frontend messages.
	fn latest_form_radio(frontend_messages: &[FrontendMessage]) -> Option<(Option<u32>, bool)> {
		latest_radio(frontend_messages, "Linear")
	}

	/// The chosen entry and whether it's disabled of the radio whose first entry is `first_entry`, as last sent to the control bar among these frontend messages.
	fn latest_radio(frontend_messages: &[FrontendMessage], first_entry: &str) -> Option<(Option<u32>, bool)> {
		let radio = |widget: &WidgetInstance| match &*widget.widget {
			Widget::RadioInput(radio_input) if radio_input.entries.first().is_some_and(|entry| entry.value == first_entry) => Some((radio_input.selected_index, radio_input.disabled)),
			_ => None,
		};

		frontend_messages
			.iter()
			.rev()
			.filter_map(|message| match message {
				FrontendMessage::UpdateLayout {
					layout_target: LayoutTarget::ToolOptions,
					diff,
				} => Some(diff),
				_ => None,
			})
			.flat_map(|diff| diff.iter().rev())
			.find_map(|widget_diff| match &widget_diff.new_value {
				DiffUpdate::Widget(widget) => radio(widget),
				DiffUpdate::Layout(layout) => layout.iter().find_map(radio),
				DiffUpdate::LayoutGroup(group) => Layout(vec![group.clone()]).iter().find_map(radio),
			})
	}

	#[tokio::test]
	async fn tool_edits_keep_custom_curvatures_until_a_form_is_chosen() {
		use graphene_std::math_nodes::gradient_curvature::StartCurvatureInput;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		set_curvatures(&mut editor, curvature_node_id, [0.5, 0.25]).await;

		// Dragging the end writes every attribute the tool manages, but leaves the curvatures as they are
		let dragged_end = drag_gradient_end(&mut editor, layer, DVec2::new(0., 40.)).await;
		let document = editor.active_document();
		let (_, appearance, _) = super::resolve_gradient(layer, &document.network_interface).expect("the gradient should survive the drag");
		let end = (gradient_to_viewport_transform(layer, document) * appearance.transform).transform_point2(DVec2::X);
		assert!(end.abs_diff_eq(dragged_end, 1.), "the drag should move the end to {dragged_end:?}, not {end:?}");
		assert_eq!(curvature_inputs(&editor, curvature_node_id), inputs_holding([0.5, 0.25]), "a drag shouldn't reset custom curvatures");

		// Choosing a form in the control bar is what sets them
		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Linear),
			})
			.await;
		assert_eq!(
			curvature_inputs(&editor, curvature_node_id),
			inputs_holding(GradientForm::Linear.curvatures()),
			"choosing the linear form should set its curvatures"
		);

		// A curvature fed by a wire is procedural authorship, which neither a drag nor a form's write may replace with a value
		let number_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::number_value::IDENTIFIER)).await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(number_node_id),
				input_connector: InputConnector::node(curvature_node_id, StartCurvatureInput),
			})
			.await;
		drag_gradient_end(&mut editor, layer, DVec2::new(0., -20.)).await;
		editor
			.handle_message(GraphOperationMessage::GradientFormSet {
				layer,
				gradient_form: GradientForm::Radial,
			})
			.await;
		let [start_input, end_input] = curvature_inputs(&editor, curvature_node_id);
		assert!(matches!(start_input, Some(NodeInput::Node { .. })), "the wired start curvature should stay wired, not {start_input:?}");
		assert_eq!(
			end_input,
			inputs_holding(GradientForm::Linear.curvatures())[1],
			"the end curvature beside a wired one should stay as it was"
		);
	}

	#[tokio::test]
	async fn edits_of_a_fill_gradient_keep_its_curvatures_until_a_form_is_chosen() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_fill_node_id_with_direct_fill_input;
		use graphene_std::vector::fill::{EndCurvatureInput, StartCurvatureInput};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		let document = editor.active_document();
		let layer = document
			.network_interface
			.selected_nodes()
			.selected_layers(document.metadata())
			.next()
			.expect("the rectangle is selected");
		let fill_id = get_fill_node_id_with_direct_fill_input(layer, &document.network_interface).expect("the gradient is held by the Fill");
		let curvatures = |editor: &EditorTestUtils| {
			let node = &editor.active_document().network_interface.document_network().nodes[&fill_id];
			[node.input(StartCurvatureInput).cloned(), node.input(EndCurvatureInput).cloned()]
		};

		// Curvatures making neither form survive a drag of the gradient's end
		for (input_index, curvature) in [(StartCurvatureInput::INDEX, 0.3), (EndCurvatureInput::INDEX, 0.2)] {
			let value = TaggedValue::Number(curvature).into();
			editor.handle_message(NodeGraphMessage::SetInputValue { node_id: fill_id, input_index, value }).await;
		}
		drag_gradient_end(&mut editor, layer, DVec2::new(0., 20.)).await;
		assert_eq!(curvatures(&editor), inputs_holding([0.3, 0.2]), "a drag shouldn't reset custom curvatures");

		// Choosing a form in the control bar is what sets them
		let choose_form = |form| GradientToolMessage::UpdateOptions {
			options: super::GradientOptionsUpdate::Form(form),
		};
		editor.handle_message(choose_form(GradientForm::Radial)).await;
		assert_eq!(
			curvatures(&editor),
			inputs_holding(GradientForm::Radial.curvatures()),
			"choosing the radial form should set its curvatures"
		);

		// A curvature fed by a wire is procedural authorship, which neither a drag nor a form's write may replace with a value
		let number_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::number_value::IDENTIFIER)).await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(number_node_id),
				input_connector: InputConnector::node(fill_id, StartCurvatureInput),
			})
			.await;
		drag_gradient_end(&mut editor, layer, DVec2::new(0., -20.)).await;
		editor.handle_message(choose_form(GradientForm::Linear)).await;
		let [start_input, end_input] = curvatures(&editor);
		assert!(matches!(start_input, Some(NodeInput::Node { .. })), "the wired start curvature should stay wired, not {start_input:?}");
		assert_eq!(
			end_input,
			inputs_holding(GradientForm::Radial.curvatures())[1],
			"the end curvature beside a wired one should stay as it was"
		);
	}

	#[tokio::test]
	async fn stop_edits_keep_curvatures_set_while_the_stop_was_selected() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_gradient_stops;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		let stop_count = |editor: &EditorTestUtils| get_gradient_stops(layer, &editor.active_document().network_interface).map(|stops| stops.len());

		// Clicking the line inserts a stop and selects it, and a double-click opens its color picker
		let document = editor.active_document();
		let (_, appearance, _) = super::resolve_gradient(layer, &document.network_interface).expect("the layer should have a gradient");
		let stop = (gradient_to_viewport_transform(layer, document) * appearance.transform).transform_point2(DVec2::new(0.3, 0.));
		editor.move_mouse(stop.x, stop.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(stop.x, stop.y, ModifierKeys::empty()).await;
		editor.left_mouseup(stop.x, stop.y, ModifierKeys::empty()).await;
		editor.handle_message(GradientToolMessage::DoubleClick).await;
		assert_eq!(stop_count(&editor), Some(3), "the click should insert a stop");

		// The Properties panel then adjusts curvatures of neither form while the stop stays selected
		set_curvatures(&mut editor, curvature_node_id, [0.5, 0.5]).await;

		editor.handle_message(GradientToolMessage::UpdateStopColor { color: Color::GREEN }).await;
		assert_eq!(
			curvature_inputs(&editor, curvature_node_id),
			inputs_holding([0.5, 0.5]),
			"recoloring the stop shouldn't reset the curvatures"
		);

		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert_eq!(stop_count(&editor), Some(2), "Delete should remove the selected stop");
		assert_eq!(
			curvature_inputs(&editor, curvature_node_id),
			inputs_holding([0.5, 0.5]),
			"deleting the stop shouldn't reset the curvatures"
		);
	}

	#[tokio::test]
	async fn curvatures_already_making_a_form_are_kept_by_writes_of_that_form() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;

		// The start curvature's slider maximum is the same point as -1, so the tool draws these curvatures as the radial form
		set_curvatures(&mut editor, curvature_node_id, [1., 0.5]).await;
		let (_, appearance, _) = super::resolve_gradient(layer, &editor.active_document().network_interface).expect("the layer should have a gradient");
		assert_eq!((appearance.gradient_form, appearance.curvature_source), (GradientForm::Radial, super::CurvatureSource::Form));

		drag_gradient_end(&mut editor, layer, DVec2::new(0., 40.)).await;
		assert_eq!(
			curvature_inputs(&editor, curvature_node_id),
			inputs_holding([1., 0.5]),
			"a drag shouldn't rewrite curvatures making the form"
		);

		editor
			.handle_message(GraphOperationMessage::GradientFormSet {
				layer,
				gradient_form: GradientForm::Radial,
			})
			.await;
		assert_eq!(
			curvature_inputs(&editor, curvature_node_id),
			inputs_holding([1., 0.5]),
			"setting the form they make shouldn't rewrite them"
		);
	}

	#[tokio::test]
	async fn the_form_radio_shows_what_a_new_gradient_gets_once_a_custom_one_is_deselected() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		set_curvatures(&mut editor, curvature_node_id, [0.5, 0.25]).await;

		// Reselecting the layer has the tool read its curvatures, which make neither form
		let mut frontend_messages = editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		assert_eq!(latest_form_radio(&frontend_messages), Some((None, false)), "custom curvatures should show neither form as chosen");

		frontend_messages.extend(editor.handle_message(DocumentMessage::DeselectAllLayers).await);
		assert_eq!(
			latest_form_radio(&frontend_messages),
			Some((Some(GradientForm::Linear as u32), false)),
			"with nothing selected, the radio should show the linear form a new gradient gets"
		);
	}

	#[tokio::test]
	async fn the_form_radio_is_disabled_for_curvatures_fed_from_the_graph() {
		use graphene_std::math_nodes::gradient_curvature::StartCurvatureInput;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;

		let number_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::number_value::IDENTIFIER)).await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(number_node_id),
				input_connector: InputConnector::node(curvature_node_id, StartCurvatureInput),
			})
			.await;

		let frontend_messages = editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		assert_eq!(
			latest_form_radio(&frontend_messages),
			Some((None, true)),
			"a wired curvature should leave no form chosen and the radio disabled"
		);
	}

	/// The viewport position of a point in the gradient space of a layer's gradient, where its line runs from the origin to (1, 0).
	fn gradient_point(editor: &EditorTestUtils, layer: LayerNodeIdentifier, point: DVec2) -> DVec2 {
		let document = editor.active_document();
		let (_, appearance, _) = super::resolve_gradient(layer, &document.network_interface).expect("the layer should have a gradient");
		(gradient_to_viewport_transform(layer, document) * appearance.transform).transform_point2(point)
	}

	/// Presses at `from`, drags to `to`, and releases there, holding `modifier_keys` throughout.
	async fn drag_between(editor: &mut EditorTestUtils, from: DVec2, to: DVec2, modifier_keys: ModifierKeys) {
		editor.move_mouse(from.x, from.y, modifier_keys, MouseKeys::empty()).await;
		editor.left_mousedown(from.x, from.y, modifier_keys).await;
		editor.move_mouse(to.x, to.y, modifier_keys, MouseKeys::LEFT).await;
		editor.left_mouseup(to.x, to.y, modifier_keys).await;
	}

	/// The start and end curvatures a 'Gradient Curvature' node holds as values.
	fn curvature_values(editor: &EditorTestUtils, curvature_node_id: NodeId) -> [f64; 2] {
		let node = &editor.active_document().network_interface.document_network().nodes[&curvature_node_id];
		crate::messages::tool::common_functionality::graph_modification_utils::gradient_curvature_values(node).expect("the curvatures should be values")
	}

	fn assert_curvatures(actual: [f64; 2], expected: [f64; 2], what: &str) {
		let near = actual.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 1e-9);
		assert!(near, "{what}: {actual:?} rather than {expected:?}");
	}

	#[tokio::test]
	async fn dragging_a_flat_contour_bends_it_through_the_pointer_as_one_undoable_step() {
		use graphene_std::vector::gradient_standard::radius_curvature;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		set_curvatures(&mut editor, curvature_node_id, GradientForm::Linear.curvatures()).await;

		// Pulling the end's line toward the start bends it into the circle through the pointer, centered a quarter of the line before the end
		let rim = gradient_point(&editor, layer, DVec2::new(1., 0.25));
		let pointer = gradient_point(&editor, layer, DVec2::new(0.75, 0.25));
		drag_between(&mut editor, rim, pointer, ModifierKeys::empty()).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [0., radius_curvature(0.25)], "the bent end");

		editor.handle_message(DocumentMessage::Undo).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [0., 0.], "undoing the drag");

		// Escape mid-drag puts it back too
		editor.move_mouse(rim.x, rim.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(rim.x, rim.y, ModifierKeys::empty()).await;
		editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [0., 0.], "aborting the drag");
	}

	#[tokio::test]
	async fn dragging_a_contour_center_slides_it_along_the_line_and_a_double_click_straightens_a_contour() {
		use graphene_std::vector::gradient_standard::{curvature_radius, radius_curvature};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		set_curvatures(&mut editor, curvature_node_id, [-0.6, 0.6]).await;

		// The start circle's center behind the start point, dragged off the line, lands where the pointer projects onto it, halfway along
		let center = gradient_point(&editor, layer, DVec2::new(-curvature_radius(0.6), 0.));
		let pointer = gradient_point(&editor, layer, DVec2::new(0.5, 0.1));
		drag_between(&mut editor, center, pointer, ModifierKeys::empty()).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [radius_curvature(0.5), 0.6], "the slid start");

		editor.handle_message(DocumentMessage::Undo).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [-0.6, 0.6], "undoing the slide");

		// Double-clicking the end circle's rim flattens it to a line in one step
		let end_radius = curvature_radius(0.6);
		let rim = gradient_point(&editor, layer, DVec2::new(1. - end_radius, 0.) + DVec2::from_angle(std::f64::consts::TAU / 3.) * end_radius);
		editor.move_mouse(rim.x, rim.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(rim.x, rim.y, ModifierKeys::empty()).await;
		editor.left_mouseup(rim.x, rim.y, ModifierKeys::empty()).await;
		editor.double_click(rim).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [-0.6, 0.], "the straightened end");

		editor.handle_message(DocumentMessage::Undo).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [-0.6, 0.6], "undoing the straightening");
	}

	#[test]
	fn a_dragged_rim_keeps_the_place_it_was_pressed_at_nearest_the_pointer() {
		use crate::messages::tool::common_functionality::gradient_gizmos::GradientEnd;
		use graphene_std::vector::gradient_standard::radius_curvature;

		// The radial form's end circle along a line from (10, 50) to (200, 50), pressed at its top
		let unit_to_viewport = DAffine2::from_scale_angle_translation(DVec2::splat(190.), 0., DVec2::new(10., 50.));
		let drag = |target, pointer: DVec2| super::dragged_contour_curvature(target, pointer, unit_to_viewport.transform_point2(DVec2::Y), 0.5, unit_to_viewport);
		let rim = super::GradientDragTarget::ContourRim(GradientEnd::End);
		let end_point = unit_to_viewport.transform_point2(DVec2::X);

		// That place moves along the line from the end point through it as the circle resizes, so a pointer off that line projects onto it
		let curvature = drag(rim, unit_to_viewport.transform_point2(DVec2::new(0., 0.5))).unwrap();
		assert!((curvature - radius_curvature(0.75)).abs() < 1e-9, "the radius should become 0.75, not that of curvature {curvature}");

		// Brought onto the end point, it shrinks to a point on the side it came from
		assert_eq!(drag(rim, end_point + DVec2::new(-1., 1.)), Some(1.));
		assert_eq!(drag(rim, end_point + DVec2::new(1., -1.)), Some(-1.));

		// The line across the gradient line through the end point flattens it, but not near the end point itself
		assert_eq!(drag(rim, end_point + DVec2::new(1., 40.)), Some(0.));
		assert!(
			drag(rim, end_point + DVec2::new(0., 10.)).is_some_and(|curvature| curvature > 0.9),
			"near the end point, it should nearly be a point"
		);
	}

	#[test]
	fn a_center_dragged_onto_its_endpoint_makes_a_point_on_the_side_it_came_from() {
		use crate::messages::tool::common_functionality::gradient_gizmos::GradientEnd;

		let unit_to_viewport = DAffine2::from_scale_angle_translation(DVec2::splat(190.), 0., DVec2::new(10., 50.));
		let center = super::GradientDragTarget::ContourCenter(GradientEnd::End);
		let end_point = unit_to_viewport.transform_point2(DVec2::X);
		let drag = |pointer: DVec2| super::dragged_contour_curvature(center, pointer, unit_to_viewport.transform_point2(DVec2::ZERO), 0.5, unit_to_viewport);

		assert_eq!(drag(end_point - DVec2::new(2., 0.)), Some(1.));
		assert_eq!(drag(end_point + DVec2::new(2., 0.)), Some(-1.));
	}

	#[tokio::test]
	async fn contour_handles_yield_to_everything_on_the_gradient_line() {
		use graphene_std::vector::gradient_standard::{curvature_radius, radius_curvature};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		let hovered = |editor: &EditorTestUtils, point: DVec2| detect_hover_target(gradient_point(editor, layer, point), editor.active_document(), &ViewportMessageHandler::default());

		// The start circle's center dot, a few pixels from the start point, yields to it
		set_curvatures(&mut editor, curvature_node_id, [radius_curvature(0.03), 0.]).await;
		let hovered_center = hovered(&editor, DVec2::new(0.03, 0.));
		assert!(
			matches!(hovered_center, GradientHoverTarget::Endpoint { .. }),
			"the start point should be hovered, not {hovered_center:?}"
		);

		// The end circle's center dot between the stops yields to inserting a stop there, while its rim off the line can still be taken
		set_curvatures(&mut editor, curvature_node_id, [0., 0.6]).await;
		let (center, radius) = (1. - curvature_radius(0.6), curvature_radius(0.6));
		assert_eq!(hovered(&editor, DVec2::new(center, 0.)), GradientHoverTarget::InsertionPoint);
		let rim = DVec2::new(center, 0.) + DVec2::from_angle(std::f64::consts::FRAC_PI_3) * radius;
		assert_eq!(hovered(&editor, rim), GradientHoverTarget::ContourRim);
	}

	/// A rectangle with a linear gradient held by its Fill node, drawn by the Gradient tool, along with that Fill node.
	async fn fill_gradient_layer(editor: &mut EditorTestUtils) -> (LayerNodeIdentifier, NodeId) {
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 300., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 10., 50., 200., 50., ModifierKeys::empty()).await;

		let layer = editor.active_document().metadata().all_layers().next().expect("the rectangle should be a layer");
		let fill_node_id = get_fill_node_id_with_direct_fill_input(layer, &editor.active_document().network_interface).expect("a Fill node should hold the gradient");
		(layer, fill_node_id)
	}

	/// The start and end curvatures a Fill node holds in its hidden curvature inputs.
	fn fill_curvatures(editor: &EditorTestUtils, fill_node_id: NodeId) -> [f64; 2] {
		let node = &editor.active_document().network_interface.document_network().nodes[&fill_node_id];
		let curvature = |value: Option<&TaggedValue>| match value {
			Some(&TaggedValue::Number(curvature)) => curvature,
			_ => panic!("the Fill node's curvatures should be numbers, not {value:?}"),
		};
		[
			curvature(node.input(fill::StartCurvatureInput).and_then(|input| input.as_value())),
			curvature(node.input(fill::EndCurvatureInput).and_then(|input| input.as_value())),
		]
	}

	#[tokio::test]
	async fn curving_a_fill_gradients_contour_writes_its_fill_nodes_curvatures_which_moving_its_line_keeps() {
		use graphene_std::vector::gradient_standard::radius_curvature;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, fill_node_id) = fill_gradient_layer(&mut editor).await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), GradientForm::Linear.curvatures(), "the new gradient");

		// Pulling the end's line toward the start bends it, as on a gradient chain
		let rim = gradient_point(&editor, layer, DVec2::new(1., 0.25));
		let pointer = gradient_point(&editor, layer, DVec2::new(0.75, 0.25));
		drag_between(&mut editor, rim, pointer, ModifierKeys::empty()).await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), [0., radius_curvature(0.25)], "the bent end");

		// Moving the start point rewrites the Fill node's gradient, keeping its curvatures
		let start = gradient_point(&editor, layer, DVec2::ZERO);
		drag_between(&mut editor, start, start + DVec2::new(0., 20.), ModifierKeys::empty()).await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), [0., radius_curvature(0.25)], "moving the start");

		editor.handle_message(DocumentMessage::Undo).await;
		editor.handle_message(DocumentMessage::Undo).await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), GradientForm::Linear.curvatures(), "undoing both");
	}

	/// Draws a rectangle and a gradient across it with the Gradient tool, returning the rectangle's layer and the Fill node holding the gradient.
	async fn fill_gradient_rectangle(editor: &mut EditorTestUtils) -> (LayerNodeIdentifier, NodeId) {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_fill_node_id_with_direct_fill_input;

		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.drag_tool(ToolType::Rectangle, -5., -3., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		let document = editor.active_document();
		let layer = document
			.network_interface
			.selected_nodes()
			.selected_layers(document.metadata())
			.next()
			.expect("the rectangle is selected");
		let fill_id = get_fill_node_id_with_direct_fill_input(layer, &document.network_interface).expect("the gradient is held by the Fill");
		(layer, fill_id)
	}

	/// A Fill node's model and direction inputs.
	fn fill_model_and_direction(editor: &EditorTestUtils, fill_id: NodeId) -> [Option<NodeInput>; 2] {
		use graphene_std::vector::fill::{DirectionInput, ModelInput};

		let node = &editor.active_document().network_interface.document_network().nodes[&fill_id];
		[node.input(ModelInput).cloned(), node.input(DirectionInput).cloned()]
	}

	/// The model and direction inputs holding these values.
	fn model_and_direction_holding(model: GradientModel, direction: GradientDirection) -> [Option<NodeInput>; 2] {
		[TaggedValue::GradientModel(model), TaggedValue::GradientDirection(direction)].map(|value| Some(NodeInput::value(value, false)))
	}

	fn choose_model(model: GradientModel) -> GradientToolMessage {
		GradientToolMessage::UpdateOptions {
			options: super::GradientOptionsUpdate::Model(model),
		}
	}

	fn choose_direction(direction: GradientDirection) -> GradientToolMessage {
		GradientToolMessage::UpdateOptions {
			options: super::GradientOptionsUpdate::Direction(direction),
		}
	}

	#[tokio::test]
	async fn the_model_and_direction_set_a_fill_gradients_own_inputs_in_a_history_step_each() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (_, fill_id) = fill_gradient_rectangle(&mut editor).await;
		assert_eq!(
			fill_model_and_direction(&editor, fill_id),
			model_and_direction_holding(GradientModel::Standard, GradientDirection::Along)
		);

		editor.handle_message(choose_direction(GradientDirection::Across)).await;
		editor.handle_message(choose_model(GradientModel::Apollonian)).await;
		assert_eq!(
			fill_model_and_direction(&editor, fill_id),
			model_and_direction_holding(GradientModel::Apollonian, GradientDirection::Across)
		);

		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(
			fill_model_and_direction(&editor, fill_id),
			model_and_direction_holding(GradientModel::Standard, GradientDirection::Across),
			"undoing should take back only the model"
		);
		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(
			fill_model_and_direction(&editor, fill_id),
			model_and_direction_holding(GradientModel::Standard, GradientDirection::Along)
		);
	}

	#[tokio::test]
	async fn the_model_and_direction_insert_chain_nodes_only_for_other_values_than_the_defaults() {
		use graphene_std::math_nodes::{gradient_direction, gradient_model};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_gradient_list_layer(&mut editor).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;

		// The value held by the input of the one node of this kind, if the graph has one
		let held = |editor: &EditorTestUtils, identifier, input_index: usize| {
			let network_interface = &editor.active_document().network_interface;
			let reference = DefinitionIdentifier::ProtoNode(identifier);
			let mut nodes = network_interface
				.document_network()
				.nodes
				.iter()
				.filter(|(node_id, _)| network_interface.reference(node_id, &[]).as_ref() == Some(&reference));
			nodes.next().and_then(|(_, node)| node.inputs[input_index].as_value().cloned())
		};
		let direction_held = |editor: &EditorTestUtils| held(editor, gradient_direction::IDENTIFIER, 1);
		let model_held = |editor: &EditorTestUtils| held(editor, gradient_model::IDENTIFIER, 1);

		editor.handle_message(choose_direction(GradientDirection::Along)).await;
		editor.handle_message(choose_model(GradientModel::Standard)).await;
		assert_eq!((direction_held(&editor), model_held(&editor)), (None, None), "the defaults need no nodes");

		editor.handle_message(choose_direction(GradientDirection::Across)).await;
		editor.handle_message(choose_model(GradientModel::Apollonian)).await;
		assert_eq!(direction_held(&editor), Some(TaggedValue::GradientDirection(GradientDirection::Across)));
		assert_eq!(model_held(&editor), Some(TaggedValue::GradientModel(GradientModel::Apollonian)));

		// Back at the default, the node stays and holds it
		editor.handle_message(choose_direction(GradientDirection::Along)).await;
		assert_eq!(direction_held(&editor), Some(TaggedValue::GradientDirection(GradientDirection::Along)));
	}

	#[tokio::test]
	async fn choosing_a_model_or_direction_leaves_the_gradients_wired_placement_alone() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_gradient_list_layer(&mut editor).await;
		editor
			.handle_message(GraphOperationMessage::GradientTransformSet {
				layer,
				transform: transform_from_line(DVec2::new(10., 50.), DVec2::new(200., 50.)),
			})
			.await;

		// The placement's translation fed by a wire, which only the graph may change
		let transform_reference = DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER);
		let network_interface = &editor.active_document().network_interface;
		let transform_node_id = network_interface
			.document_network()
			.nodes
			.keys()
			.copied()
			.find(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&transform_reference))
			.expect("a 'Transform' node should place the gradient");
		let vec2_node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::vec_2_value::IDENTIFIER)).await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(vec2_node_id),
				input_connector: InputConnector::node_at_index(transform_node_id, 1),
			})
			.await;

		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;
		editor.handle_message(choose_direction(GradientDirection::Across)).await;
		editor.handle_message(choose_model(GradientModel::Apollonian)).await;

		let translation = &editor.active_document().network_interface.document_network().nodes[&transform_node_id].inputs[1];
		assert!(matches!(translation, NodeInput::Node { .. }), "the wired translation should stay wired, not {translation:?}");
	}

	#[tokio::test]
	async fn the_direction_radio_is_disabled_for_a_direction_fed_from_the_graph() {
		use graphene_std::math_nodes::gradient_direction::{DirectionInput, IDENTIFIER};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = create_gradient_list_layer(&mut editor).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.select_tool(ToolType::Gradient).await;
		editor.handle_message(choose_direction(GradientDirection::Across)).await;

		// Exposing the inserted node's direction leaves it to the graph
		let reference = DefinitionIdentifier::ProtoNode(IDENTIFIER);
		let network_interface = &editor.active_document().network_interface;
		let direction_node_id = network_interface
			.document_network()
			.nodes
			.keys()
			.copied()
			.find(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&reference))
			.expect("a 'Gradient Direction' node should have been inserted");
		let input_connector = InputConnector::node(direction_node_id, DirectionInput);
		let mut frontend_messages = editor
			.handle_message(NodeGraphMessage::ExposeInput {
				input_connector,
				set_to_exposed: true,
				start_transaction: false,
			})
			.await;

		// The pointer moving over the canvas has the tool read the selected gradient again
		let pointer_move = || GradientToolMessage::PointerMove {
			constrain_axis: Key::Shift,
			lock_angle: Key::Control,
		};
		frontend_messages.extend(editor.handle_message(pointer_move()).await);
		assert_eq!(latest_radio(&frontend_messages, "Along"), Some((None, true)), "an exposed direction should leave the radio disabled");
		assert_ne!(
			latest_radio(&frontend_messages, "Standard").map(|(_, disabled)| disabled),
			Some(true),
			"the model radio should stay enabled"
		);

		// Choosing a direction leaves the exposed one as it is
		editor.handle_message(choose_direction(GradientDirection::Along)).await;
		let node = &editor.active_document().network_interface.document_network().nodes[&direction_node_id];
		assert_eq!(
			node.input(DirectionInput).and_then(NodeInput::as_value),
			Some(&TaggedValue::GradientDirection(GradientDirection::Across))
		);

		// With nothing selected, the radio shows what a new gradient gets
		let mut frontend_messages = editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		frontend_messages.extend(editor.handle_message(pointer_move()).await);
		assert_eq!(latest_radio(&frontend_messages, "Along"), Some((Some(GradientDirection::Along as u32), false)));
	}

	#[tokio::test]
	async fn with_nothing_selected_the_model_and_direction_are_what_new_gradients_get() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Gradient).await;
		editor.handle_message(choose_direction(GradientDirection::Across)).await;
		editor.handle_message(choose_model(GradientModel::Apollonian)).await;

		let (_, fill_id) = fill_gradient_rectangle(&mut editor).await;
		assert_eq!(
			fill_model_and_direction(&editor, fill_id),
			model_and_direction_holding(GradientModel::Apollonian, GradientDirection::Across)
		);
	}

	#[tokio::test]
	async fn alt_dragging_a_radial_gradients_start_moves_its_focus_within_the_unmoved_end_circle() {
		use graphene_std::vector::gradient_standard::radius_curvature;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		let line = |editor: &EditorTestUtils| (gradient_point(editor, layer, DVec2::ZERO), gradient_point(editor, layer, DVec2::X));
		let (center, end) = line(&editor);
		let radius = center.distance(end);

		// The focus moves off the center, re-aiming the line through the circle's center to its far side, which the end curvature keeps the circle through
		let focus_offset = DVec2::new(0.25, 0.15) * radius;
		drag_between(&mut editor, center, center + focus_offset, ModifierKeys::ALT).await;
		let (start, end) = line(&editor);
		let length = focus_offset.length() + radius;
		assert!(start.abs_diff_eq(center + focus_offset, 1e-6), "the focus should move to the pointer, not {start}");
		assert!(
			end.abs_diff_eq(center - focus_offset.normalize() * radius, 1e-6),
			"the end should land on the circle's far side, not {end}"
		);
		assert_curvatures(curvature_values(&editor, curvature_node_id), [-1., radius_curvature(radius / length)], "the refocused gradient");

		// Dragged back onto the center, the focus makes the radial form again, keeping the line's direction
		drag_between(&mut editor, start, center + DVec2::new(1., -1.), ModifierKeys::ALT).await;
		let (start, end) = line(&editor);
		assert!(start.abs_diff_eq(center, 1e-6), "the focus should snap onto the center, not {start}");
		assert!(
			end.abs_diff_eq(center - focus_offset.normalize() * radius, 1e-6),
			"the line should keep its direction, not end at {end}"
		);
		assert_curvatures(curvature_values(&editor, curvature_node_id), GradientForm::Radial.curvatures(), "the recentered focus");

		// Each move is its own step in the history
		editor.handle_message(DocumentMessage::Undo).await;
		editor.handle_message(DocumentMessage::Undo).await;
		let (start, undone_end) = line(&editor);
		assert!(
			start.abs_diff_eq(center, 1e-6) && undone_end.abs_diff_eq(center + DVec2::X * radius, 1e-6),
			"undoing should restore the line"
		);
		assert_curvatures(curvature_values(&editor, curvature_node_id), GradientForm::Radial.curvatures(), "undoing both moves");

		// Without Alt, the start moves the line's start as it always has, leaving the end curvature alone
		drag_between(&mut editor, center, center + focus_offset, ModifierKeys::empty()).await;
		let (start, unmoved_end) = line(&editor);
		assert!(start.abs_diff_eq(center + focus_offset, 1e-6) && unmoved_end.abs_diff_eq(undone_end, 1e-6));
		assert_curvatures(curvature_values(&editor, curvature_node_id), GradientForm::Radial.curvatures(), "moving the start without Alt");
	}

	#[tokio::test]
	async fn a_wired_fill_transform_leaves_the_focus_of_its_gradient_in_place() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, fill_node_id) = fill_gradient_layer(&mut editor).await;
		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Radial),
			})
			.await;

		// A wire feeds the transform, which the tool reads as the identity, so zooming in gives the unit-sized gradient room on screen
		let transform_source = editor
			.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::extract_transform::IDENTIFIER))
			.await;
		editor
			.handle_message(NodeGraphMessage::CreateWire {
				output_connector: OutputConnector::primary_output(transform_source),
				input_connector: InputConnector::node(fill_node_id, fill::TransformInput),
			})
			.await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 200. }).await;

		// The start offers no focus to move, since re-aiming the line can't be written, so Alt-dragging it leaves the end circle's curvature alone
		let center = gradient_point(&editor, layer, DVec2::ZERO);
		let radius = center.distance(gradient_point(&editor, layer, DVec2::X));
		let hovered = detect_hover_target(center, editor.active_document(), &ViewportMessageHandler::default());
		assert!(
			matches!(hovered, GradientHoverTarget::Endpoint { moves_focus: false, .. }),
			"the start should be hovered without a focus, not {hovered:?}"
		);
		drag_between(&mut editor, center, center + DVec2::new(-0.3, 0.2) * radius, ModifierKeys::ALT).await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), GradientForm::Radial.curvatures(), "the radial gradient with a wired transform");
	}

	#[tokio::test]
	async fn alt_dragging_a_radial_fill_gradients_start_moves_its_focus_writing_its_fill_nodes_curvatures() {
		use graphene_std::vector::gradient_standard::radius_curvature;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, fill_node_id) = fill_gradient_layer(&mut editor).await;
		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Radial),
			})
			.await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), GradientForm::Radial.curvatures(), "the radial gradient");

		// The focus moves off the center while the end circle stays put
		let (center, end) = (gradient_point(&editor, layer, DVec2::ZERO), gradient_point(&editor, layer, DVec2::X));
		let radius = center.distance(end);
		let focus_offset = DVec2::new(-0.3, 0.2) * radius;
		drag_between(&mut editor, center, center + focus_offset, ModifierKeys::ALT).await;

		let (start, end) = (gradient_point(&editor, layer, DVec2::ZERO), gradient_point(&editor, layer, DVec2::X));
		assert!(start.abs_diff_eq(center + focus_offset, 1e-6), "the focus should move to the pointer, not {start}");
		assert!(
			end.abs_diff_eq(center - focus_offset.normalize() * radius, 1e-6),
			"the end should land on the circle's far side, not {end}"
		);
		let length = focus_offset.length() + radius;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), [-1., radius_curvature(radius / length)], "the refocused gradient");

		editor.handle_message(DocumentMessage::Undo).await;
		assert_curvatures(fill_curvatures(&editor, fill_node_id), GradientForm::Radial.curvatures(), "undoing the move");
	}

	#[tokio::test]
	async fn dragging_the_aspect_handle_squashes_a_radial_gradient_into_an_ellipse_keeping_its_line() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		let transform = |editor: &EditorTestUtils| super::resolve_gradient(layer, &editor.active_document().network_interface).unwrap().1.transform;
		let original = transform(&editor);

		// The handle atop the end circle, dragged halfway down toward the line, halves the gradient's height
		let handle = gradient_point(&editor, layer, DVec2::Y);
		let center = gradient_point(&editor, layer, DVec2::ZERO);
		drag_between(&mut editor, handle, center.lerp(handle, 0.5), ModifierKeys::empty()).await;
		let squashed = transform(&editor);
		assert!(squashed.matrix2.x_axis.abs_diff_eq(original.matrix2.x_axis, 1e-9) && squashed.translation.abs_diff_eq(original.translation, 1e-9));
		assert!(
			squashed.matrix2.y_axis.abs_diff_eq(original.matrix2.y_axis / 2., 1e-9),
			"the height should halve, not become {squashed:?}"
		);
		assert_curvatures(curvature_values(&editor, curvature_node_id), GradientForm::Radial.curvatures(), "the squashed circle's curvatures");

		editor.handle_message(DocumentMessage::Undo).await;
		assert!(transform(&editor).abs_diff_eq(original, 1e-9), "undoing should restore the circle");
	}

	#[tokio::test]
	async fn dragging_the_start_circles_aspect_handle_on_its_negative_side_stretches_the_gradient() {
		use graphene_std::vector::gradient_standard::curvature_radius;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		let curvatures = [0.85, 0.3];
		set_curvatures(&mut editor, curvature_node_id, curvatures).await;
		let transform = |editor: &EditorTestUtils| super::resolve_gradient(layer, &editor.active_document().network_interface).unwrap().1.transform;
		let original = transform(&editor);

		// The handle on the start circle's negative side, dragged halfway toward its center, halves the gradient's height
		let radius = curvature_radius(curvatures[0]);
		let (handle, center) = (gradient_point(&editor, layer, DVec2::new(radius, -radius)), gradient_point(&editor, layer, DVec2::new(radius, 0.)));
		let hovered = detect_hover_target(handle, editor.active_document(), &ViewportMessageHandler::default());
		assert_eq!(hovered, GradientHoverTarget::Aspect, "the handle should be hovered rather than the start circle's rim it sits on");
		drag_between(&mut editor, handle, center.lerp(handle, 0.5), ModifierKeys::empty()).await;

		let stretched = transform(&editor);
		assert!(stretched.matrix2.x_axis.abs_diff_eq(original.matrix2.x_axis, 1e-9) && stretched.translation.abs_diff_eq(original.translation, 1e-9));
		assert!(
			stretched.matrix2.y_axis.abs_diff_eq(original.matrix2.y_axis / 2., 1e-9),
			"the height should halve, not become {stretched:?}"
		);
		assert_curvatures(curvature_values(&editor, curvature_node_id), curvatures, "the stretched gradient's curvatures");
	}

	#[test]
	fn semi_minor_axes_too_short_on_screen_are_lengthened_and_lose_their_aspect_handles() {
		use crate::consts::GRADIENT_SEMI_MINOR_AXIS_MIN_LENGTH;
		use graphene_std::vector::gradient_standard::radius_curvature;

		let unit_to_viewport = DAffine2::from_scale_angle_translation(DVec2::splat(190.), 0., DVec2::new(10., 50.));
		let axes = |curvatures| super::drawn_aspect_axes(curvatures, unit_to_viewport).collect::<Vec<_>>();

		// A circle large on screen reaches its radius to each side, with a handle at each tip
		let large = axes([0., radius_curvature(0.5)]);
		assert_eq!(large.len(), 2);
		assert!(large.iter().all(|axis| axis.has_handle && (axis.tip.distance(axis.center) - 95.).abs() < 1e-9));

		// A point and a circle small on screen both reach the minimum length to each side, without handles, and a line has none
		for curvatures in [[-1., 0.], [radius_curvature(0.05), 0.]] {
			let short = axes(curvatures);
			assert_eq!(short.len(), 2, "{curvatures:?}");
			assert!(
				short
					.iter()
					.all(|axis| !axis.has_handle && (axis.tip.distance(axis.center) - GRADIENT_SEMI_MINOR_AXIS_MIN_LENGTH).abs() < 1e-9)
			);
		}
		assert!(axes([0., 0.]).is_empty());
	}

	#[tokio::test]
	async fn dragging_a_points_semi_minor_axis_grows_it_into_a_circle() {
		use graphene_std::vector::gradient_standard::radius_curvature;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		set_curvatures(&mut editor, curvature_node_id, [-1., 0.]).await;

		// The start point's axis, beyond the reach of the start point itself, has no handle to stretch with, so it slides the center
		let on_axis = gradient_point(&editor, layer, DVec2::ZERO) + DVec2::new(0., 16.);
		let hovered = detect_hover_target(on_axis, editor.active_document(), &ViewportMessageHandler::default());
		assert_eq!(hovered, GradientHoverTarget::ContourCenter, "the start point's axis should be hovered");

		// Slid a quarter of the way along the line, the point becomes the circle centered there
		drag_between(&mut editor, on_axis, on_axis + DVec2::new(0.25 * 190., 10.), ModifierKeys::empty()).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [radius_curvature(0.25), 0.], "the grown start");
	}

	#[tokio::test]
	async fn dragging_a_circles_semi_minor_axis_slides_its_center_from_where_it_was_pressed() {
		use crate::messages::tool::common_functionality::gradient_gizmos::{GradientEnd, center_curvature};
		use graphene_std::vector::gradient_standard::curvature_radius;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, curvature_node_id) = radial_gradient_list_layer(&mut editor).await;
		set_curvatures(&mut editor, curvature_node_id, [0., 0.6]).await;

		// Pressed partway along the end circle's axis and moved a tenth of the line toward the end, its center moves that far
		let center = 1. - curvature_radius(0.6);
		let pressed = gradient_point(&editor, layer, DVec2::new(center, 0.4));
		let moved = gradient_point(&editor, layer, DVec2::new(center + 0.1, 0.3));
		drag_between(&mut editor, pressed, moved, ModifierKeys::empty()).await;
		assert_curvatures(curvature_values(&editor, curvature_node_id), [0., center_curvature(GradientEnd::End, center + 0.1)], "the slid end");
	}

	#[tokio::test]
	async fn only_the_insertion_guide_marks_where_a_press_would_insert_a_stop() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _) = fill_gradient_layer(&mut editor).await;
		let marked_by_tool = |editor: &EditorTestUtils| {
			let snap_session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
			snap_session.shown().map(|shown| shown.marked_by_tool)
		};

		// On the line, where a press inserts a stop, the tool marks the spot with its insertion guide rather than the snapping's dot
		let on_line = gradient_point(&editor, layer, DVec2::new(0.3, 0.));
		editor.move_mouse(on_line.x, on_line.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		assert_eq!(marked_by_tool(&editor), Some(true), "the insertion point should be marked by the tool");

		// Off it, where a press draws a new gradient, the snapping's dot marks where it would start
		let off_line = gradient_point(&editor, layer, DVec2::new(0.3, 0.5));
		editor.move_mouse(off_line.x, off_line.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		assert_eq!(marked_by_tool(&editor), Some(false), "a new gradient's start should be marked by the snapping");
	}

	#[tokio::test]
	async fn dragging_the_aspect_handle_of_a_fill_gradient_stretches_its_transform() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		fill_gradient_layer(&mut editor).await;
		editor
			.handle_message(GradientToolMessage::UpdateOptions {
				options: super::GradientOptionsUpdate::Form(GradientForm::Radial),
			})
			.await;

		// The handle atop the radial gradient's end circle, around the start point, pulled halfway back toward the line
		let (gradient, to_viewport) = get_gradient_from_fill(&mut editor).await;
		let unit_to_viewport = to_viewport * gradient.transform;
		let handle = unit_to_viewport.transform_point2(DVec2::Y);
		drag_between(&mut editor, handle, unit_to_viewport.transform_point2(DVec2::new(0., 0.5)), ModifierKeys::empty()).await;

		let (stretched, _) = get_gradient_from_fill(&mut editor).await;
		assert!(stretched.transform.matrix2.x_axis.abs_diff_eq(gradient.transform.matrix2.x_axis, 1e-9));
		assert!(
			stretched.transform.matrix2.y_axis.abs_diff_eq(gradient.transform.matrix2.y_axis / 2., 1e-9),
			"{:?}",
			stretched.transform
		);

		editor.handle_message(DocumentMessage::Undo).await;
		let (restored, _) = get_gradient_from_fill(&mut editor).await;
		assert!(restored.transform.abs_diff_eq(gradient.transform, 1e-9), "undoing should restore the transform");
	}

	#[tokio::test]
	async fn a_linear_gradient_has_no_aspect_handle_to_hover_or_drag() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, fill_node_id) = fill_gradient_layer(&mut editor).await;
		let (original, _) = get_gradient_from_fill(&mut editor).await;

		// A gradient length across from the start point lies only on its flat contour, so a drag from there toward the line keeps it flat rather than stretching the gradient
		let across_from_start = gradient_point(&editor, layer, DVec2::Y);
		let hovered = detect_hover_target(across_from_start, editor.active_document(), &ViewportMessageHandler::default());
		assert_eq!(hovered, GradientHoverTarget::ContourRim, "the start's flat contour should be hovered");

		let toward_line = gradient_point(&editor, layer, DVec2::new(0., 0.5));
		drag_between(&mut editor, across_from_start, toward_line, ModifierKeys::empty()).await;
		let (dragged, _) = get_gradient_from_fill(&mut editor).await;
		assert!(
			dragged.transform.abs_diff_eq(original.transform, 1e-9),
			"the gradient shouldn't stretch, becoming {:?}",
			dragged.transform
		);
		assert_curvatures(fill_curvatures(&editor, fill_node_id), [0., 0.], "the linear gradient");
	}

	/// The positions of the stops of the gradient a Fill node holds, in order along the ramp.
	async fn fill_stop_positions(editor: &mut EditorTestUtils) -> Vec<f64> {
		let (gradient, _) = get_gradient_from_fill(editor).await;
		let mut stops = gradient.stops.clone();
		stops.sort(false);
		stops.iter().map(|stop| stop.position).collect()
	}

	#[tokio::test]
	async fn alt_or_a_double_click_drag_takes_an_end_stop_off_its_end() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _) = fill_gradient_layer(&mut editor).await;
		let at = |editor: &EditorTestUtils, position: f64| gradient_point(editor, layer, DVec2::new(position, 0.));
		let hovered = |editor: &EditorTestUtils, point: DVec2| detect_hover_target(point, editor.active_document(), &ViewportMessageHandler::default());

		// Ctrl-dragging an end moves it at a locked angle, leaving its stop on it
		let (end, target) = (at(&editor, 1.), at(&editor, 0.8));
		drag_between(&mut editor, end, target, ModifierKeys::CONTROL).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 1.], 1e-6);
		let (original, _) = get_gradient_from_fill(&mut editor).await;

		// Alt-dragging the start takes its stop along the line, leaving the line where it was and the start with no stop of its own
		let (start, target) = (at(&editor, 0.), at(&editor, 0.3));
		assert!(matches!(hovered(&editor, start), GradientHoverTarget::Endpoint { has_stop: true, .. }));
		drag_between(&mut editor, start, target, ModifierKeys::ALT).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0.3, 1.], 1e-6);
		let (moved, _) = get_gradient_from_fill(&mut editor).await;
		assert!(moved.transform.abs_diff_eq(original.transform, 1e-9), "the line shouldn't move");
		assert!(matches!(hovered(&editor, start), GradientHoverTarget::Endpoint { has_stop: false, .. }));

		// The second press of a double-click on the end, turned into a drag, does the same
		let (end, target) = (at(&editor, 1.), at(&editor, 0.8));
		editor.move_mouse(end.x, end.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(end.x, end.y, ModifierKeys::empty()).await;
		editor.left_mouseup(end.x, end.y, ModifierKeys::empty()).await;
		drag_between(&mut editor, end, target, ModifierKeys::empty()).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0.3, 0.8], 1e-6);
	}

	#[tokio::test]
	async fn alt_dragging_a_stop_leaves_a_copy_where_it_began_until_alt_is_let_go() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _) = fill_gradient_layer(&mut editor).await;
		let at = |editor: &EditorTestUtils, position: f64| gradient_point(editor, layer, DVec2::new(position, 0.));

		// Alt-dragging the end takes its stop off it rather than leaving a copy, which would look the same
		let (end, target) = (at(&editor, 1.), at(&editor, 0.8));
		drag_between(&mut editor, end, target, ModifierKeys::ALT).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 0.8], 1e-6);

		// Alt-dragging that stop, now along the line, leaves a copy, which letting go of Alt mid-drag takes back
		let (from, to) = (at(&editor, 0.8), at(&editor, 0.5));
		editor.move_mouse(from.x, from.y, ModifierKeys::ALT, MouseKeys::empty()).await;
		editor.left_mousedown(from.x, from.y, ModifierKeys::ALT).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::ALT, MouseKeys::LEFT).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 0.5, 0.8], 1e-6);
		editor.move_mouse(to.x + 1., to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(to.x + 1., to.y, ModifierKeys::empty()).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 0.5 + 1. / 190.], 1e-6);
	}

	#[tokio::test]
	async fn deleting_a_stop_keeps_the_line_past_the_outermost_stops() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _) = fill_gradient_layer(&mut editor).await;
		let at = |editor: &EditorTestUtils, position: f64| gradient_point(editor, layer, DVec2::new(position, 0.));
		let click = async |editor: &mut EditorTestUtils, point: DVec2| {
			editor.move_mouse(point.x, point.y, ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.left_mousedown(point.x, point.y, ModifierKeys::empty()).await;
			editor.left_mouseup(point.x, point.y, ModifierKeys::empty()).await;
		};

		// The end's stop taken off it leaves the line running past the outermost stop
		let (end, target) = (at(&editor, 1.), at(&editor, 0.8));
		drag_between(&mut editor, end, target, ModifierKeys::ALT).await;
		let (original, _) = get_gradient_from_fill(&mut editor).await;

		// Deleting a stop between the others leaves the line alone
		let middle = at(&editor, 0.3);
		click(&mut editor, middle).await;
		click(&mut editor, middle).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 0.3, 0.8], 1e-4);
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 0.8], 1e-4);
		assert!(get_gradient_from_fill(&mut editor).await.0.transform.abs_diff_eq(original.transform, 1e-9), "the line shouldn't move");

		// Deleting the start's stop moves the start onto the next stop, while the end keeps its stretch past the last stop
		let (inserted, start, end) = (at(&editor, 0.6), at(&editor, 0.), at(&editor, 1.));
		click(&mut editor, inserted).await;
		click(&mut editor, start).await;
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert_stops_at_positions(&fill_stop_positions(&mut editor).await, &[0., 0.5], 1e-4);
		assert!(at(&editor, 0.).abs_diff_eq(inserted, 1e-6), "the start should move onto the next stop");
		assert!(at(&editor, 1.).abs_diff_eq(end, 1e-6), "the end should stay put");
	}

	#[tokio::test]
	async fn drag_on_blank_layer_starts_gradient_chain() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_gradient_stops;
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: NodeId::new(),
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		let document = editor.active_document();
		assert!(
			get_upstream_gradient_value_node_id(layer, &document.network_interface).is_some(),
			"the drag should start a gradient chain"
		);
		let stops = get_gradient_stops(layer, &document.network_interface).expect("the new chain should resolve stops");
		assert_eq!(stops.len(), 2);
	}

	#[tokio::test]
	async fn drag_on_a_layer_drawing_shared_geometry_paints_its_fill() {
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let rectangle = editor.active_document().metadata().all_layers().next().unwrap();

		// A new layer above the rectangle, whose content is wired from the end of the rectangle's chain so both draw it
		let sharing_id = NodeId::new();
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: sharing_id,
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let sharing = LayerNodeIdentifier::new_unchecked(sharing_id);
		let shared_id = editor
			.active_document()
			.network_interface
			.upstream_output_connector(&InputConnector::layer_secondary_input(rectangle.to_node()), &[])
			.and_then(|output| output.node_id())
			.expect("the rectangle should have a chain");
		editor
			.active_document_mut()
			.network_interface
			.create_wire(&OutputConnector::primary_output(shared_id), &InputConnector::layer_secondary_input(sharing_id), &[]);
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![sharing_id] }).await;

		editor.drag_tool(ToolType::Gradient, 10., 50., 90., 50., ModifierKeys::empty()).await;

		let network_interface = &editor.active_document().network_interface;
		assert!(
			get_upstream_gradient_value_node_id(sharing, network_interface).is_none(),
			"a layer drawing shared geometry isn't blank, so it mustn't get a whole-expanse gradient"
		);
		assert_eq!(
			network_interface
				.upstream_output_connector(&InputConnector::layer_secondary_input(sharing_id), &[])
				.and_then(|output| output.node_id()),
			Some(shared_id),
			"the layer should still draw the shared rectangle"
		);

		let fill_node_id = get_fill_node_id_with_direct_fill_input(rectangle, network_interface).expect("the rectangle should have a Fill node");
		let paint = network_interface
			.document_network()
			.nodes
			.get(&fill_node_id)
			.and_then(|node| node.input(fill::PaintInput))
			.and_then(|input| input.as_value());
		assert!(matches!(paint, Some(TaggedValue::GradientRamp(_))), "the shared rectangle's Fill should take the gradient");
	}

	#[tokio::test]
	async fn replaces_a_whole_expanse_color_with_a_gradient() {
		use crate::messages::tool::common_functionality::graph_modification_utils::{get_gradient_stops, get_upstream_color_value_node_id};
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: NodeId::new(),
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		// Nudging leaves a 'Transform' node that must survive the swap, and the fill paints the whole expanse
		editor
			.handle_message(DocumentMessage::NudgeSelectedLayers {
				delta_x: 10.,
				delta_y: 0.,
				resize: Key::Shift,
				resize_opposite: Key::Alt,
			})
			.await;
		editor.select_primary_color(Color::GREEN).await;
		editor.click_tool(ToolType::Fill, MouseKeys::LEFT, DVec2::new(2., 2.), ModifierKeys::empty()).await;
		assert!(get_upstream_color_value_node_id(layer, &editor.active_document().network_interface).is_some());

		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		let document = editor.active_document();
		assert!(
			get_upstream_gradient_value_node_id(layer, &document.network_interface).is_some(),
			"the drag should start a gradient chain"
		);
		assert_eq!(get_gradient_stops(layer, &document.network_interface).expect("the new chain should resolve stops").len(), 2);
		assert!(
			get_upstream_color_value_node_id(layer, &document.network_interface).is_none(),
			"the color it replaced should be gone from the chain"
		);

		// The layer's own placement is not the paint's, so nudging survives a swap
		let transform_reference = DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER);
		let chain_transforms = document
			.network_interface
			.upstream_flow_back_from_nodes(vec![layer.to_node()], &[], super::FlowType::HorizontalFlow)
			.filter(|node_id| document.network_interface.reference(node_id, &[]).as_ref() == Some(&transform_reference))
			.count();
		assert_eq!(chain_transforms, 1, "the layer's Transform node should survive the swap");
	}

	#[tokio::test]
	async fn chain_started_past_a_transform_sits_beside_it() {
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer_id = NodeId::new();
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: layer_id,
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let layer = LayerNodeIdentifier::new_unchecked(layer_id);
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer_id] }).await;
		// Sitting away from where fresh nodes are dropped, so the chain's placement can't coincide with it
		editor.active_document_mut().network_interface.shift_node(&layer_id, IVec2::new(20, 4), &[]);

		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;
		let transform_id = editor
			.active_document()
			.network_interface
			.upstream_output_connector(&InputConnector::layer_secondary_input(layer_id), &[])
			.and_then(|output| output.node_id())
			.expect("the drag's placement should leave a Transform node feeding the layer");

		// Each chain node sits one chain width left of the one it feeds, so the new value node lands beside the Transform
		let network_interface = &editor.active_document().network_interface;
		let gradient_value_id = get_upstream_gradient_value_node_id(layer, network_interface).expect("the drag should start a gradient chain");
		let layer_position = network_interface.position(&layer_id, &[]).expect("the layer should have a position");
		assert_eq!(network_interface.position(&transform_id, &[]), Some(layer_position - IVec2::new(crate::consts::NODE_CHAIN_WIDTH, 0)));
		assert_eq!(
			network_interface.position(&gradient_value_id, &[]),
			Some(layer_position - IVec2::new(2 * crate::consts::NODE_CHAIN_WIDTH, 0))
		);
		assert!(network_interface.is_chain(&gradient_value_id, &[]), "the value node should stay part of the layer's chain");
	}

	#[tokio::test]
	async fn drag_on_nudged_blank_layer_reuses_its_transform() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_gradient_stops;
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: NodeId::new(),
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		// Nudging an empty layer leaves a 'Transform' node in its chain, which the gradient then adopts as its placement
		editor
			.handle_message(DocumentMessage::NudgeSelectedLayers {
				delta_x: 10.,
				delta_y: 0.,
				resize: Key::Shift,
				resize_opposite: Key::Alt,
			})
			.await;
		let layer_content_input = InputConnector::layer_secondary_input(layer.to_node());
		let transform_id = editor
			.active_document()
			.network_interface
			.upstream_output_connector(&layer_content_input, &[])
			.and_then(|output| output.node_id())
			.expect("the nudge should leave a Transform node feeding the layer");

		editor.drag_tool(ToolType::Gradient, 0., 0., 100., 0., ModifierKeys::empty()).await;

		let network_interface = &editor.active_document().network_interface;
		let gradient_value_id = get_upstream_gradient_value_node_id(layer, network_interface).expect("the drag should start a gradient chain");
		assert_eq!(get_gradient_stops(layer, network_interface).expect("the new chain should resolve stops").len(), 2);

		// The gradient paints through the nudge's Transform node rather than adding a second one
		let transform_reference = DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER);
		let chain_transforms = network_interface
			.upstream_flow_back_from_nodes(vec![layer.to_node()], &[], super::FlowType::HorizontalFlow)
			.filter(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&transform_reference))
			.count();
		assert_eq!(chain_transforms, 1, "the gradient should adopt the existing Transform node");
		assert_eq!(
			network_interface
				.upstream_output_connector(&InputConnector::primary_input(transform_id), &[])
				.and_then(|output| output.node_id()),
			Some(gradient_value_id),
			"the gradient should be painted through the preserved Transform node"
		);
	}

	/// Draws the rectangle that the snapping tests paint their gradients on, which is far from everything they snap to.
	async fn draw_painted_rectangle(editor: &mut EditorTestUtils) {
		editor.draw_rect(0., 0., 400., 400.).await;
	}

	/// The ends of the one gradient held by a 'Fill' node, in the viewport.
	async fn fill_gradient_ends(editor: &mut EditorTestUtils) -> (DVec2, DVec2) {
		let (gradient, transform) = get_gradient_from_fill(editor).await;
		(transform.transform_point2(gradient.start()), transform.transform_point2(gradient.end()))
	}

	/// Asserts a viewport position is where it was expected to within a millionth of a pixel.
	fn assert_at(actual: DVec2, expected: DVec2, what: &str) {
		assert!(actual.abs_diff_eq(expected, 1e-6), "{what} is at {actual} but was expected at {expected}");
	}

	/// Moves a layer across the viewport without leaving the Gradient tool, and returns where the top left corner of its bounding box lands.
	async fn move_layer(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier, offset: DVec2) -> DVec2 {
		editor
			.handle_message(GraphOperationMessage::TransformChange {
				layer,
				transform: DAffine2::from_translation(offset),
				transform_in: TransformIn::Viewport,
				skip_rerender: false,
			})
			.await;

		let [corner, _] = editor.active_document().metadata().bounding_box_viewport(layer).expect("the layer should have bounds");
		corner
	}

	#[tokio::test]
	async fn a_new_gradient_pressed_near_the_corner_of_another_layer_starts_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;

		// The corner of an ellipse's bounding box, which lies outside the ellipse so the press paints the rectangle
		editor.draw_ellipse(200., 150., 300., 250.).await;
		let corner = DVec2::new(200., 150.);

		let end = DVec2::new(120., 320.);
		editor.drag_tool(ToolType::Gradient, corner.x - 4., corner.y - 3., end.x, end.y, ModifierKeys::empty()).await;

		let (start, drawn_end) = fill_gradient_ends(&mut editor).await;
		assert_at(start, corner, "the start");
		assert_at(drawn_end, end, "the end");
	}

	#[tokio::test]
	async fn a_gradient_end_dragged_near_the_corner_of_another_layer_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;
		editor.draw_ellipse(200., 150., 300., 250.).await;
		let corner = DVec2::new(200., 150.);

		let (start, end) = (DVec2::new(60., 60.), DVec2::new(120., 320.));
		editor.drag_tool(ToolType::Gradient, start.x, start.y, end.x, end.y, ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, end.x, end.y, corner.x - 4., corner.y - 3., ModifierKeys::empty()).await;

		let (dragged_start, dragged_end) = fill_gradient_ends(&mut editor).await;
		assert_at(dragged_start, start, "the start");
		assert_at(dragged_end, corner, "the end");
	}

	#[tokio::test]
	async fn an_end_dragged_with_shift_stays_on_its_angle_step_and_stops_where_that_meets_an_edge() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;
		editor.draw_rect(250., 100., 350., 300.).await;

		let start = DVec2::new(50., 300.);
		editor.drag_tool(ToolType::Gradient, start.x, start.y, 150., 300., ModifierKeys::empty()).await;

		// The line rising at 15 degrees from the start meets the rectangle's left side far from its corners and middle
		let step = DVec2::from_angle(-15_f64.to_radians());
		let meets_the_side = start + step * (250. - start.x) / step.x;

		// The pointer strays a few pixels off that line, just past the side that a free end would snap onto
		let pointer = meets_the_side + DVec2::new(3., 4.);
		editor.drag_tool(ToolType::Gradient, 150., 300., pointer.x, pointer.y, ModifierKeys::SHIFT).await;

		let (dragged_start, dragged_end) = fill_gradient_ends(&mut editor).await;
		assert_at(dragged_start, start, "the start");
		assert_at(dragged_end, meets_the_side, "the end");
	}

	#[tokio::test]
	async fn a_stop_dragged_along_the_gradient_line_lands_where_the_line_crosses_an_edge() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;

		// The gradient line crosses the left side of this rectangle 15 pixels from the middle of that side
		editor.draw_rect(220., 250., 300., 380.).await;
		editor.drag_tool(ToolType::Gradient, 50., 300., 350., 300., ModifierKeys::empty()).await;

		// A stop is added by clicking the line, then dragged a few pixels past and off the line from where it crosses the side
		editor.click_tool(ToolType::Gradient, MouseKeys::LEFT, DVec2::new(120., 300.), ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Gradient, 120., 300., 223., 305., ModifierKeys::empty()).await;

		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_stops_at_positions(&gradient.stops.positions(false), &[0., (220. - 50.) / 300., 1.], 1e-6);
	}

	#[tokio::test]
	async fn a_stop_inserted_by_clicking_near_an_edge_lands_where_the_line_crosses_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;
		editor.draw_rect(220., 260., 300., 390.).await;

		// A slanted line, so the side a free point would snap onto lies away from where the line crosses it
		let (start, end) = (DVec2::new(50., 350.), DVec2::new(350., 250.));
		editor.drag_tool(ToolType::Gradient, start.x, start.y, end.x, end.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Gradient, MouseKeys::LEFT, DVec2::new(222., 297.), ModifierKeys::empty()).await;

		let (gradient, _) = get_gradient_from_fill(&mut editor).await;
		assert_stops_at_positions(&gradient.stops.positions(false), &[0., (220. - start.x) / (end.x - start.x), 1.], 1e-6);
	}

	#[tokio::test]
	async fn a_drag_after_a_finished_one_snaps_to_what_changed_in_between() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;
		editor.draw_ellipse(200., 150., 300., 250.).await;
		let ellipse = editor.get_selected_layer().await.expect("the ellipse should be selected");

		editor.drag_tool(ToolType::Gradient, 60., 60., 120., 320., ModifierKeys::empty()).await;
		let corner = move_layer(&mut editor, ellipse, DVec2::new(40., 0.)).await;

		editor.drag_tool(ToolType::Gradient, corner.x - 4., corner.y - 3., 120., 320., ModifierKeys::empty()).await;
		let (start, _) = fill_gradient_ends(&mut editor).await;
		assert_at(start, corner, "the start");
	}

	#[tokio::test]
	async fn a_drag_after_an_aborted_one_snaps_to_what_changed_in_between() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_painted_rectangle(&mut editor).await;
		editor.draw_ellipse(200., 150., 300., 250.).await;
		let ellipse = editor.get_selected_layer().await.expect("the ellipse should be selected");

		// A drag that Escape cancels partway
		editor.select_tool(ToolType::Gradient).await;
		editor.move_mouse(60., 60., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(60., 60., ModifierKeys::empty()).await;
		editor.move_mouse(120., 320., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(120., 320., ModifierKeys::empty()).await;
		let corner = move_layer(&mut editor, ellipse, DVec2::new(40., 0.)).await;

		editor.drag_tool(ToolType::Gradient, corner.x - 4., corner.y - 3., 120., 320., ModifierKeys::empty()).await;
		let (start, _) = fill_gradient_ends(&mut editor).await;
		assert_at(start, corner, "the start");
	}

	#[tokio::test]
	async fn the_end_of_a_gradient_that_is_all_its_layer_draws_does_not_snap_to_where_it_began() {
		use graph_craft::document::NodeId;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewCustomLayer {
				id: NodeId::new(),
				nodes: Vec::new(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		// The gradient's line is the layer's only geometry, so it would offer the end a place to snap back to
		let (start, end) = (DVec2::new(100., 200.), DVec2::new(300., 200.));
		editor.drag_tool(ToolType::Gradient, start.x, start.y, end.x, end.y, ModifierKeys::empty()).await;

		let beside_the_end = end + DVec2::new(5., 4.);
		editor.drag_tool(ToolType::Gradient, end.x, end.y, beside_the_end.x, beside_the_end.y, ModifierKeys::empty()).await;

		let (gradient, transform) = get_gradient_from_chain(&mut editor).await;
		assert_at(transform.transform_point2(gradient.start()), start, "the start");
		assert_at(transform.transform_point2(gradient.end()), beside_the_end, "the end");
	}
}
