use super::tool_prelude::*;
use crate::application::generate_uuid;
use crate::consts::{BRUSH_FLOW_DEFAULT, BRUSH_HARDNESS_DEFAULT, BRUSH_SIZE_DEFAULT};
use crate::messages::input_mapper::utility_types::pointer::PointerState;
use crate::messages::portfolio::document::graph_operation::transform_utils::get_current_transform;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_proto_node_type};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{FlowType, InputConnector, OutputConnector, TransactionStatus};
use crate::messages::tool::common_functionality::color_selector::{ToolColorOptions, selection_changed_since_last_sync, solid};
use crate::messages::tool::common_functionality::resize::viewport_zoom;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::Color;
use graphene_std::NodeParameter;
use graphene_std::brush::basic_brush::basic_brush as active_brush;
use graphene_std::brush::{Channel, Stroke, brush_strokes};
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;

const SAMPLE_MERGE_DISTANCE: f64 = 1.;
const SAMPLE_MERGE_PRESSURE: f64 = 0.01;

#[derive(Default, ExtractField)]
pub struct BrushTool {
	fsm_state: BrushToolFsmState,
	data: BrushToolData,
	options: BrushOptions,
}

pub struct BrushOptions {
	diameter: f64,
	hardness: f64,
	flow: f64,
	color: ToolColorOptions,
	scale_with_viewport: bool,
	last_synced_selection: Vec<LayerNodeIdentifier>,
}

impl Default for BrushOptions {
	fn default() -> Self {
		Self {
			diameter: BRUSH_SIZE_DEFAULT,
			hardness: BRUSH_HARDNESS_DEFAULT,
			flow: BRUSH_FLOW_DEFAULT,
			color: ToolColorOptions::default(),
			scale_with_viewport: false,
			last_synced_selection: Vec::new(),
		}
	}
}

impl BrushOptions {
	fn active_color(&self) -> Color {
		self.color.active_color().unwrap_or_default()
	}

	fn stroke_diameter(&self, document: &DocumentMessageHandler) -> f64 {
		if self.scale_with_viewport { self.diameter / viewport_zoom(document) } else { self.diameter }
	}
}

#[impl_message(Message, ToolMessage, Brush)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum BrushToolMessage {
	// Standard messages
	Abort,
	SelectionChanged,
	WorkingColorChanged,

	// Tool-specific messages
	DragStart,
	DragStop,
	/// Sent by a press that added a brush layer, to begin its stroke in there.
	DrawInAddedLayer,
	PointerMove,
	UpdateOptions {
		options: BrushToolMessageOptionsUpdate,
	},
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum BrushToolMessageOptionsUpdate {
	ChangeDiameter(f64),
	Color(Option<Color>),
	Diameter(f64),
	Hardness(f64),
	Flow(f64),
	ScaleWithViewport(bool),
	WorkingColorsChanged,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum BrushToolFsmState {
	#[default]
	Ready,
	AddingLayer,
	Drawing,
}

impl ToolMetadata for BrushTool {
	fn icon_name(&self) -> String {
		"RasterBrushTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Brush Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Paints raster strokes with a soft or hard round brush. Strokes are kept as data in the layer's Brush Strokes node, so the node can still change their color and size.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Brush
	}
}

impl ToolEditTarget for BrushTool {
	fn edit_target(&self) -> EditTarget {
		// The outlined node is extended only when its stroke style matches, and otherwise the tool starts a new group
		EditTarget::proto_node(brush_strokes::IDENTIFIER, Insertion::Never)
	}
}

impl ToolGuideGrabbing for BrushTool {}

impl ToolContextMenu for BrushTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, BrushToolFsmState::Ready)
	}
}

impl LayoutHolder for BrushTool {
	fn layout(&self) -> Layout {
		let widgets = vec![
			ColorInput::new(FillChoice::<SRGBA8>::from(self.options.color.fill_choice.as_ref().unwrap_or(&FillChoice::None)))
				.mixed(self.options.color.fill_choice.is_none())
				.narrow(true)
				.tooltip_label("Brush Color")
				.tooltip_description("The paint color for new strokes, which is always the primary working color.")
				.on_update(|color: &ColorInput| {
					BrushToolMessage::UpdateOptions {
						options: BrushToolMessageOptionsUpdate::Color(color.value.as_solid().map(Color::from)),
					}
					.into()
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.options.diameter))
				.label("Diameter")
				.tooltip_label("Diameter")
				.tooltip_description("The width of new strokes at full pen pressure, in document units, or in screen pixels with Scale with Viewport on. The [ and ] keys step it.")
				.min(1.)
				.unit(" px")
				.on_update(|number_input: &NumberInput| {
					BrushToolMessage::UpdateOptions {
						options: BrushToolMessageOptionsUpdate::Diameter(number_input.value.unwrap()),
					}
					.into()
				})
				.widget_instance(),
			PopoverButton::new()
				.popover_layout(Layout(vec![LayoutGroup::row({
					let scale_with_viewport_label = "Scale with Viewport";
					let scale_with_viewport_description = "Automatically scale the brush with viewport zoom.";
					let checkbox_id = CheckboxId::new();
					vec![
						CheckboxInput::new(self.options.scale_with_viewport)
							.tooltip_label(scale_with_viewport_label)
							.tooltip_description(scale_with_viewport_description)
							.for_label(checkbox_id)
							.on_update(|checkbox_input: &CheckboxInput| {
								BrushToolMessage::UpdateOptions {
									options: BrushToolMessageOptionsUpdate::ScaleWithViewport(checkbox_input.checked),
								}
								.into()
							})
							.widget_instance(),
						TextLabel::new(scale_with_viewport_label)
							.tooltip_label(scale_with_viewport_label)
							.tooltip_description(scale_with_viewport_description)
							.for_checkbox(checkbox_id)
							.widget_instance(),
					]
				})]))
				.tooltip_label("Diameter Options")
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			NumberInput::new(Some(self.options.hardness))
				.label("Hardness")
				.tooltip_label("Hardness")
				.tooltip_description("How crisp the edge of new strokes is, from a soft, gradual falloff at 0% to a sharp edge at 100%.")
				.min(0.)
				.max(100.)
				.mode_range()
				.unit("%")
				.on_update(|number_input: &NumberInput| {
					BrushToolMessage::UpdateOptions {
						options: BrushToolMessageOptionsUpdate::Hardness(number_input.value.unwrap()),
					}
					.into()
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			NumberInput::new(Some(self.options.flow))
				.label("Flow")
				.tooltip_label("Flow")
				.tooltip_description("How much paint new strokes lay down. Lower values give translucent strokes that build up where a stroke crosses over itself.")
				.min(1.)
				.max(100.)
				.mode_range()
				.unit("%")
				.on_update(|number_input: &NumberInput| {
					BrushToolMessage::UpdateOptions {
						options: BrushToolMessageOptionsUpdate::Flow(number_input.value.unwrap()),
					}
					.into()
				})
				.widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for BrushTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		if matches!(&message, ToolMessage::Brush(BrushToolMessage::SelectionChanged)) {
			if self.fsm_state == BrushToolFsmState::Ready && selection_changed_since_last_sync(&mut self.options.last_synced_selection, context.document) {
				self.sync_options_from_selection(context.document, responses);
			}
			return;
		}

		let ToolMessage::Brush(BrushToolMessage::UpdateOptions { options }) = message else {
			self.fsm_state.process_event(message, &mut self.data, context, &self.options, responses, true);
			return;
		};
		match options {
			BrushToolMessageOptionsUpdate::ChangeDiameter(change) => {
				let needs_rounding = ((self.options.diameter + change.abs() / 2.) % change.abs() - change.abs() / 2.).abs() > 0.5;
				if needs_rounding && change > 0. {
					self.options.diameter = (self.options.diameter / change.abs()).ceil() * change.abs();
				} else if needs_rounding && change < 0. {
					self.options.diameter = (self.options.diameter / change.abs()).floor() * change.abs();
				} else {
					self.options.diameter = (self.options.diameter / change.abs()).round() * change.abs() + change;
				}
				self.options.diameter = self.options.diameter.max(1.);
				self.send_layout(responses, LayoutTarget::ToolOptions);
			}
			BrushToolMessageOptionsUpdate::Diameter(diameter) => self.options.diameter = diameter,
			BrushToolMessageOptionsUpdate::Hardness(hardness) => self.options.hardness = hardness,
			BrushToolMessageOptionsUpdate::Flow(flow) => self.options.flow = flow,
			BrushToolMessageOptionsUpdate::Color(color) => {
				if let Some(color) = color {
					responses.add(ToolMessage::SelectWorkingColor { color, primary: true });
				}
			}
			BrushToolMessageOptionsUpdate::ScaleWithViewport(scale_with_viewport) => self.options.scale_with_viewport = scale_with_viewport,
			BrushToolMessageOptionsUpdate::WorkingColorsChanged => {
				self.options.color.fill_choice = Some(solid(context.global_tool_data.primary_color));
			}
		}

		self.send_layout(responses, LayoutTarget::ToolOptions);
	}

	fn actions(&self) -> ActionList {
		match self.fsm_state {
			BrushToolFsmState::Ready => actions!(BrushToolMessageDiscriminant;
				DragStart,
				DragStop,
				UpdateOptions,
			),
			BrushToolFsmState::AddingLayer | BrushToolFsmState::Drawing => actions!(BrushToolMessageDiscriminant;
				DragStop,
				PointerMove,
				Abort,
				UpdateOptions,
			),
		}
	}
}

impl ToolTransition for BrushTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(BrushToolMessage::Abort.into()),
			tool_finish_drag: Some(BrushToolMessage::DragStop.into()),
			selection_changed: Some(BrushToolMessage::SelectionChanged.into()),
			working_color_changed: Some(BrushToolMessage::WorkingColorChanged.into()),
			..Default::default()
		}
	}
}

impl BrushTool {
	fn sync_options_from_selection(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let Some(strokes_node) = selected_strokes_node(document) else { return };
		let Some(node) = document.network_interface.document_network().nodes.get(&strokes_node) else {
			return;
		};
		let value = |index: usize| node.inputs.get(index).and_then(|input| input.as_value());
		if let Some(TaggedValue::Number(diameter)) = value(brush_strokes::DiameterInput::INDEX) {
			self.options.diameter = if self.options.scale_with_viewport { *diameter * viewport_zoom(document) } else { *diameter };
		}
		if let Some(TaggedValue::Number(hardness)) = value(brush_strokes::HardnessInput::INDEX) {
			self.options.hardness = *hardness;
		}
		if let Some(TaggedValue::Number(flow)) = value(brush_strokes::FlowInput::INDEX) {
			self.options.flow = *flow;
		}
		if let Some(TaggedValue::Color(color)) = value(brush_strokes::ColorInput::INDEX)
			&& *color != self.options.active_color()
		{
			responses.add(ToolMessage::SelectWorkingColor { color: *color, primary: true });
		} else {
			self.send_layout(responses, LayoutTarget::ToolOptions);
		}
	}
}

#[derive(Clone, Debug, Default)]
struct BrushToolData {
	stroke: Stroke,
	stroke_node_id: Option<NodeId>,
	strokes_before: Vec<Stroke>,
	layer: Option<LayerNodeIdentifier>,
	transform: DAffine2,
	last_sample: (DVec2, Option<f64>),
	/// Where the pointer has gone since the press that added a brush layer, for its stroke to begin with.
	path_while_adding_layer: Vec<PointerState>,
	released_while_adding_layer: bool,
}

enum BrushTarget {
	Existing { strokes_node_id: NodeId, strokes: Vec<Stroke> },
	NewGroup { parent: LayerNodeIdentifier, insert_index: usize },
	FillEmpty { layer: LayerNodeIdentifier },
}

impl BrushToolData {
	fn resolve_target(&mut self, document: &DocumentMessageHandler, options: &BrushOptions) -> Option<(LayerNodeIdentifier, BrushTarget)> {
		self.layer = None;

		let selected_nodes = document.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(document.metadata());
		let selected_layer = selected_layers.next().filter(|_| selected_layers.next().is_none())?;

		if self.load_brush_layer(document, selected_layer) {
			return Some((
				selected_layer,
				BrushTarget::NewGroup {
					parent: selected_layer,
					insert_index: 0,
				},
			));
		}

		let parent = selected_layer.parent(document.metadata()).filter(|&parent| parent != LayerNodeIdentifier::ROOT_PARENT)?;
		let brush_layer = parent
			.ancestors(document.metadata())
			.take_while(|&ancestor| ancestor != LayerNodeIdentifier::ROOT_PARENT)
			.find(|&ancestor| self.load_brush_layer(document, ancestor))?;

		let Some(output) = document.network_interface.upstream_output_connector(&InputConnector::node_at_index(selected_layer.to_node(), 1), &[]) else {
			return Some((brush_layer, BrushTarget::FillEmpty { layer: selected_layer }));
		};

		let new_group = || {
			let insert_index = parent.children(document.metadata()).position(|child| child == selected_layer).unwrap_or_default();
			BrushTarget::NewGroup { parent, insert_index }
		};
		let OutputConnector::Node { node_id: strokes_node_id, .. } = output else {
			return Some((brush_layer, new_group()));
		};
		if document.network_interface.reference(&strokes_node_id, &[]) != Some(DefinitionIdentifier::ProtoNode(brush_strokes::IDENTIFIER)) {
			return Some((brush_layer, new_group()));
		}
		let strokes = document
			.network_interface
			.document_network()
			.nodes
			.get(&strokes_node_id)
			.and_then(|node| node.inputs.get(brush_strokes::StrokesInput::INDEX))
			.and_then(|input| input.as_value())
			.and_then(|value| if let TaggedValue::Strokes(strokes) = value { Some(strokes.clone()) } else { None });
		match strokes {
			Some(strokes) if Self::style_matches(document, strokes_node_id, options) => Some((brush_layer, BrushTarget::Existing { strokes_node_id, strokes })),
			_ => Some((brush_layer, new_group())),
		}
	}

	fn load_brush_layer(&mut self, document: &DocumentMessageHandler, candidate: LayerNodeIdentifier) -> bool {
		self.transform = DAffine2::IDENTITY;

		for node_id in document.network_interface.upstream_flow_back_from_nodes(vec![candidate.to_node()], &[], FlowType::HorizontalFlow) {
			let Some(node) = document.network_interface.document_network().nodes.get(&node_id) else {
				continue;
			};
			let Some(reference) = document.network_interface.reference(&node_id, &[]) else {
				continue;
			};

			if reference == DefinitionIdentifier::ProtoNode(active_brush::IDENTIFIER) && node_id != candidate.to_node() {
				self.layer = Some(candidate);
				return true;
			}

			if reference == DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER) {
				self.transform = get_current_transform(&node.inputs) * self.transform;
			}
		}

		self.transform = DAffine2::IDENTITY;
		false
	}

	fn style_matches(document: &DocumentMessageHandler, strokes_node: NodeId, options: &BrushOptions) -> bool {
		let Some(node) = document.network_interface.document_network().nodes.get(&strokes_node) else {
			return false;
		};
		let value = |index: usize| node.inputs.get(index).and_then(|input| input.as_value());
		matches!(value(brush_strokes::ColorInput::INDEX), Some(TaggedValue::Color(color)) if *color == options.active_color())
			&& matches!(value(brush_strokes::DiameterInput::INDEX), Some(TaggedValue::Number(diameter)) if {
				let target = options.stroke_diameter(document);
				(*diameter - target).abs() <= diameter.abs().max(target.abs()) * (f64::EPSILON * 8.)
			})
			&& matches!(value(brush_strokes::HardnessInput::INDEX), Some(TaggedValue::Number(hardness)) if *hardness == options.hardness)
			&& matches!(value(brush_strokes::FlowInput::INDEX), Some(TaggedValue::Number(flow)) if *flow == options.flow)
	}

	/// Adds the pointer's state to the stroke, unless it's lifted or has barely changed since the last one added. Returns whether it was added.
	fn trace(&mut self, pointer: &PointerState, viewport_to_layer: DAffine2) -> bool {
		if pointer.pressure == Some(0.) {
			return false;
		}

		let (last_position, last_pressure) = self.last_sample;
		let moved = pointer.position.distance(last_position) >= SAMPLE_MERGE_DISTANCE;
		let pressure_changed = match (pointer.pressure, last_pressure) {
			(Some(pressure), Some(last_pressure)) => (pressure - last_pressure).abs() >= SAMPLE_MERGE_PRESSURE,
			(pressure, last_pressure) => pressure.is_some() != last_pressure.is_some(),
		};
		if !moved && !pressure_changed {
			return false;
		}

		self.push_sample(viewport_to_layer.transform_point2(pointer.position), pointer.pressure, pointer.time.unwrap_or(0.));
		self.last_sample = (pointer.position, pointer.pressure);
		true
	}

	fn push_sample(&mut self, position: DVec2, pressure: Option<f64>, elapsed_milliseconds: f64) {
		self.stroke.position.push(position);
		if let Channel::Samples(times) = &mut self.stroke.time {
			times.push(elapsed_milliseconds / 1000.);
		}
		if let Channel::Samples(pressures) = &mut self.stroke.pressure {
			pressures.push(pressure.unwrap_or(1.) as f32);
		}
	}

	fn update_stroke(&self, responses: &mut VecDeque<Message>) {
		let Some(stroke_node_id) = self.stroke_node_id else { return };
		let mut strokes = self.strokes_before.clone();
		strokes.push(self.stroke.clone());
		responses.add(NodeGraphMessage::SetInputValue {
			node_id: stroke_node_id,
			input_index: brush_strokes::StrokesInput::INDEX,
			value: TaggedValue::Strokes(strokes).into(),
		});
	}
}

impl Fsm for BrushToolFsmState {
	type ToolData = BrushToolData;
	type ToolOptions = BrushOptions;

	fn transition(
		self,
		event: ToolMessage,
		tool_data: &mut Self::ToolData,
		tool_action_data: &mut ToolActionMessageContext,
		tool_options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let ToolActionMessageContext { document, input, .. } = tool_action_data;

		let ToolMessage::Brush(event) = event else { return self };
		match (self, event) {
			(BrushToolFsmState::AddingLayer, BrushToolMessage::PointerMove) => {
				if !tool_data.released_while_adding_layer {
					tool_data.path_while_adding_layer.extend(input.take_pointer_path());
				}

				BrushToolFsmState::AddingLayer
			}
			(BrushToolFsmState::AddingLayer, BrushToolMessage::DragStop) => {
				tool_data.released_while_adding_layer = true;

				BrushToolFsmState::AddingLayer
			}
			(BrushToolFsmState::AddingLayer, BrushToolMessage::Abort) => {
				tool_data.path_while_adding_layer.clear();
				responses.add(DocumentMessage::AbortTransaction);

				BrushToolFsmState::Ready
			}
			(BrushToolFsmState::Ready, BrushToolMessage::DragStart) | (BrushToolFsmState::AddingLayer, BrushToolMessage::DrawInAddedLayer) => {
				let in_added_layer = self == BrushToolFsmState::AddingLayer;
				let path = if in_added_layer { std::mem::take(&mut tool_data.path_while_adding_layer) } else { Vec::new() };
				let press = path.first().copied().unwrap_or(input.mouse);

				// A command given while the layer was being added has ended the step that did that
				if !in_added_layer || document.network_interface.transaction_status() == TransactionStatus::Finished {
					responses.add(DocumentMessage::StartTransaction);
				}

				let Some((brush_layer, target)) = tool_data.resolve_target(document, tool_options) else {
					if in_added_layer {
						log::error!("The brush layer that was just added can't be found to draw in");
						responses.add(DocumentMessage::AbortTransaction);
						return BrushToolFsmState::Ready;
					}

					let parent = document.new_layer_parent(true);
					new_brush_layer(document, responses);
					tool_data.path_while_adding_layer = vec![press];
					tool_data.released_while_adding_layer = false;

					// The stroke begins ahead of any input that follows, unless only a graph run can tell where the layer's parent is
					let draw = BrushToolMessage::DrawInAddedLayer;
					if parent == LayerNodeIdentifier::ROOT_PARENT || document.metadata().is_evaluated(parent) {
						responses.add(draw);
					} else {
						responses.add(DeferMessage::AfterGraphRun { messages: vec![draw.into()] });
					}
					return BrushToolFsmState::AddingLayer;
				};

				let viewport_to_layer = (document.metadata().downstream_transform_to_viewport(brush_layer) * tool_data.transform).inverse();

				let pressure = press.pressure;
				tool_data.stroke = Stroke {
					time: Channel::Samples(Vec::new()),
					seed: generate_uuid(),
					..Default::default()
				};
				if pressure.is_some() {
					tool_data.stroke.pressure = Channel::Samples(Vec::new());
				}
				tool_data.push_sample(viewport_to_layer.transform_point2(press.position), pressure, press.time.unwrap_or(0.));
				tool_data.last_sample = (press.position, pressure);
				for pointer in path.iter().skip(1) {
					tool_data.trace(pointer, viewport_to_layer);
				}

				match target {
					BrushTarget::Existing { strokes_node_id, strokes } => {
						tool_data.stroke_node_id = Some(strokes_node_id);
						tool_data.strokes_before = strokes;
					}
					BrushTarget::NewGroup { parent, insert_index } => {
						let group_id = NodeId::new();
						let strokes_node_id = NodeId::new();
						tool_data.stroke_node_id = Some(strokes_node_id);
						tool_data.strokes_before = Vec::new();
						responses.add(GraphOperationMessage::NewBrushGroupLayer {
							id: group_id,
							strokes_node_id,
							parent,
							insert_index,
							color: tool_options.active_color(),
							diameter: tool_options.stroke_diameter(document),
							hardness: tool_options.hardness,
							flow: tool_options.flow,
						});
						responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![group_id] });
					}
					BrushTarget::FillEmpty { layer } => {
						let strokes_node_id = NodeId::new();
						tool_data.stroke_node_id = Some(strokes_node_id);
						tool_data.strokes_before = Vec::new();
						responses.add(GraphOperationMessage::NewBrushStrokesNode {
							layer,
							strokes_node_id,
							color: tool_options.active_color(),
							diameter: tool_options.stroke_diameter(document),
							hardness: tool_options.hardness,
							flow: tool_options.flow,
						});
					}
				}
				tool_data.update_stroke(responses);

				// The pointer can be let go of during a wait for the graph
				if in_added_layer && tool_data.released_while_adding_layer {
					responses.add(BrushToolMessage::DragStop);
				}

				BrushToolFsmState::Drawing
			}

			(BrushToolFsmState::Drawing, BrushToolMessage::PointerMove) => {
				let Some(layer) = tool_data.layer else { return BrushToolFsmState::Drawing };
				let layer_to_viewport = document.metadata().downstream_transform_to_viewport(layer) * tool_data.transform;
				let viewport_to_layer = layer_to_viewport.inverse();

				let mut added = false;
				for pointer in input.take_pointer_path() {
					added |= tool_data.trace(&pointer, viewport_to_layer);
				}
				if added {
					tool_data.update_stroke(responses);
				}

				BrushToolFsmState::Drawing
			}

			(BrushToolFsmState::Drawing, BrushToolMessage::DragStop) => {
				if tool_data.stroke_node_id.is_some() {
					responses.add(DocumentMessage::EndTransaction);
				} else {
					responses.add(DocumentMessage::AbortTransaction);
				}
				tool_data.stroke_node_id = None;
				tool_data.stroke = Stroke::default();
				tool_data.strokes_before = Vec::new();

				BrushToolFsmState::Ready
			}
			(BrushToolFsmState::Drawing, BrushToolMessage::Abort) => {
				responses.add(DocumentMessage::AbortTransaction);
				tool_data.stroke_node_id = None;
				tool_data.stroke = Stroke::default();
				tool_data.strokes_before = Vec::new();

				BrushToolFsmState::Ready
			}
			(_, BrushToolMessage::WorkingColorChanged) => {
				responses.add(BrushToolMessage::UpdateOptions {
					options: BrushToolMessageOptionsUpdate::WorkingColorsChanged,
				});
				self
			}
			_ => self,
		}
	}

	fn update_hints(&self, _document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			BrushToolFsmState::Ready => HintData(vec![
				HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Draw")]),
				HintGroup(vec![HintInfo::multi_keys([[Key::BracketLeft], [Key::BracketRight]], "Shrink/Grow Brush")]),
			]),
			BrushToolFsmState::AddingLayer | BrushToolFsmState::Drawing => {
				HintData(vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])])
			}
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Default });
	}
}

fn selected_strokes_node(document: &DocumentMessageHandler) -> Option<NodeId> {
	let selected_nodes = document.network_interface.selected_nodes();
	let mut selected_layers = selected_nodes.selected_layers(document.metadata());
	let selected_layer = selected_layers.next().filter(|_| selected_layers.next().is_none())?;

	let group = if is_brush_layer(document, selected_layer) {
		selected_layer.children(document.metadata()).next()?
	} else {
		let parent = selected_layer.parent(document.metadata()).filter(|&parent| parent != LayerNodeIdentifier::ROOT_PARENT)?;
		if !parent
			.ancestors(document.metadata())
			.take_while(|&ancestor| ancestor != LayerNodeIdentifier::ROOT_PARENT)
			.any(|ancestor| is_brush_layer(document, ancestor))
		{
			return None;
		}
		selected_layer
	};

	let OutputConnector::Node { node_id, .. } = document.network_interface.upstream_output_connector(&InputConnector::node_at_index(group.to_node(), 1), &[])? else {
		return None;
	};
	(document.network_interface.reference(&node_id, &[]) == Some(DefinitionIdentifier::ProtoNode(brush_strokes::IDENTIFIER))).then_some(node_id)
}

fn is_brush_layer(document: &DocumentMessageHandler, candidate: LayerNodeIdentifier) -> bool {
	document
		.network_interface
		.upstream_flow_back_from_nodes(vec![candidate.to_node()], &[], FlowType::HorizontalFlow)
		.any(|node_id| node_id != candidate.to_node() && document.network_interface.reference(&node_id, &[]) == Some(DefinitionIdentifier::ProtoNode(active_brush::IDENTIFIER)))
}

fn new_brush_layer(document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) -> LayerNodeIdentifier {
	responses.add(DocumentMessage::DeselectAllLayers);

	let brush_node = resolve_proto_node_type(active_brush::IDENTIFIER)
		.expect("Brush node does not exist")
		.node_template_input_override([None, Some(NodeInput::value(TaggedValue::BrushCache(Default::default()), false))]);

	let id = NodeId::new();
	responses.add(GraphOperationMessage::NewCustomLayer {
		id,
		nodes: vec![(NodeId(0), brush_node)],
		parent: document.new_layer_parent(true),
		insert_index: 0,
	});
	responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![id] });

	LayerNodeIdentifier::new_unchecked(id)
}

#[cfg(test)]
mod test_brush {
	use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys};
	use crate::test_utils::test_prelude::*;
	use glam::DVec2;
	use graph_craft::document::value::TaggedValue;

	/// Where each stroke in the document was drawn through, in its layer's space.
	fn stroke_positions(editor: &EditorTestUtils) -> Vec<Vec<DVec2>> {
		let network = editor.active_document().network_interface.document_network();
		let inputs = network.nodes.values().flat_map(|node| &node.inputs);
		let strokes = inputs.filter_map(|input| match input.as_value() {
			Some(TaggedValue::Strokes(strokes)) => Some(strokes),
			_ => None,
		});
		strokes.flatten().map(|stroke| stroke.position.clone()).collect()
	}

	fn pointer(x: f64, y: f64, mouse_keys: MouseKeys) -> EditorPointerState {
		EditorPointerState {
			editor_position: DVec2::new(x, y),
			mouse_keys,
			..Default::default()
		}
	}

	/// Draws an artboard, then presses with the Brush tool at (100, 100) and drags to (150, 170), all before the graph has run.
	async fn drag_brush_in_unevaluated_artboard() -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let modifier_keys = ModifierKeys::empty();
		let press = |x: f64, y: f64| InputPreprocessorMessage::PointerDown {
			editor_mouse_state: pointer(x, y, MouseKeys::LEFT),
			modifier_keys,
		};
		editor.dispatch(ToolMessage::ActivateTool { tool_type: ToolType::Artboard });
		editor.dispatch(press(60., 40.));
		editor.dispatch(InputPreprocessorMessage::PointerMove {
			editor_mouse_state: pointer(500., 400., MouseKeys::LEFT),
			modifier_keys,
			earlier: Vec::new(),
		});
		editor.dispatch(InputPreprocessorMessage::PointerUp {
			editor_mouse_state: pointer(500., 400., MouseKeys::empty()),
			modifier_keys,
		});

		editor.dispatch(ToolMessage::ActivateTool { tool_type: ToolType::Brush });
		editor.dispatch(press(100., 100.));
		editor.dispatch(InputPreprocessorMessage::PointerMove {
			editor_mouse_state: pointer(150., 170., MouseKeys::LEFT),
			modifier_keys,
			earlier: vec![pointer(120., 160., MouseKeys::LEFT)],
		});

		editor
	}

	/// Checks that one stroke was drawn, through these viewport positions.
	fn assert_stroke_in_artboard(editor: &EditorTestUtils, viewport_positions: &[(f64, f64)]) {
		let document = editor.active_document();
		let artboard = document.metadata().all_layers().find(|layer| document.network_interface.is_artboard(&layer.to_node(), &[])).unwrap();
		let to_artboard = document.metadata().transform_to_viewport(artboard).inverse();
		let expected: Vec<_> = viewport_positions.iter().map(|&point| to_artboard.transform_point2(point.into())).collect();

		let positions = stroke_positions(editor);
		assert_eq!(positions.len(), 1, "one stroke should have been drawn: {positions:?}");
		let matches = positions[0].len() == expected.len() && positions[0].iter().zip(&expected).all(|(a, b)| a.abs_diff_eq(*b, 1e-6));
		assert!(matches, "drawn through {:?} rather than {expected:?}", positions[0]);
	}

	#[tokio::test]
	async fn a_stroke_begun_in_an_artboard_yet_to_be_evaluated_lands_where_it_is_drawn() {
		let mut editor = drag_brush_in_unevaluated_artboard().await;
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		editor.move_mouse(180., 120., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(180., 120., ModifierKeys::empty()).await;

		assert_stroke_in_artboard(&editor, &[(100., 100.), (120., 160.), (150., 170.), (180., 120.)]);
	}

	#[tokio::test]
	async fn a_stroke_finished_in_an_artboard_yet_to_be_evaluated_ends_where_it_was_let_go() {
		let mut editor = drag_brush_in_unevaluated_artboard().await;
		editor.dispatch(InputPreprocessorMessage::PointerUp {
			editor_mouse_state: pointer(150., 170., MouseKeys::empty()),
			modifier_keys: ModifierKeys::empty(),
		});
		editor.dispatch(InputPreprocessorMessage::PointerMove {
			editor_mouse_state: pointer(300., 300., MouseKeys::empty()),
			modifier_keys: ModifierKeys::empty(),
			earlier: Vec::new(),
		});
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");

		assert_stroke_in_artboard(&editor, &[(100., 100.), (120., 160.), (150., 170.)]);
	}

	#[tokio::test]
	async fn right_clicking_cancels_a_stroke_that_is_waiting_for_its_artboard() {
		let mut editor = drag_brush_in_unevaluated_artboard().await;
		editor.dispatch(InputPreprocessorMessage::PointerDown {
			editor_mouse_state: pointer(150., 170., MouseKeys::LEFT | MouseKeys::RIGHT),
			modifier_keys: ModifierKeys::empty(),
		});
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");

		assert!(stroke_positions(&editor).is_empty(), "nothing should have been drawn");
		assert_eq!(editor.active_document().metadata().all_layers().count(), 1, "only the artboard should be left");
	}

	#[tokio::test]
	async fn a_stroke_waiting_for_its_artboard_through_a_command_is_a_step_of_history_by_itself() {
		let mut editor = drag_brush_in_unevaluated_artboard().await;
		editor.dispatch(DocumentMessage::AddTransaction);
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		assert_stroke_in_artboard(&editor, &[(100., 100.), (120., 160.), (150., 170.)]);

		editor.handle_message(DocumentMessage::Undo).await;
		assert!(stroke_positions(&editor).is_empty(), "the stroke should be undone");
		assert_eq!(
			editor.active_document().metadata().all_layers().count(),
			2,
			"the artboard and the layer added for the stroke should be left"
		);
	}

	#[tokio::test]
	async fn a_stroke_in_a_new_layer_goes_everywhere_the_pointer_went_before_the_graph_keeps_up() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Artboard, 60., 40., 500., 400., ModifierKeys::empty()).await;
		let metadata = editor.active_document().metadata();
		let to_artboard = metadata.transform_to_viewport(metadata.all_layers().next().unwrap()).inverse();
		editor.select_tool(ToolType::Brush).await;

		let modifier_keys = ModifierKeys::empty();
		editor.dispatch(InputPreprocessorMessage::PointerDown {
			editor_mouse_state: pointer(100., 100., MouseKeys::LEFT),
			modifier_keys,
		});
		editor.dispatch(InputPreprocessorMessage::PointerMove {
			editor_mouse_state: pointer(180., 120., MouseKeys::LEFT),
			modifier_keys,
			earlier: vec![pointer(120., 160., MouseKeys::LEFT), pointer(150., 170., MouseKeys::LEFT)],
		});
		editor.dispatch(InputPreprocessorMessage::PointerUp {
			editor_mouse_state: pointer(180., 120., MouseKeys::empty()),
			modifier_keys,
		});
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");

		let positions = stroke_positions(&editor);
		assert_eq!(positions.len(), 1, "one stroke should have been drawn: {positions:?}");
		let expected = [(100., 100.), (120., 160.), (150., 170.), (180., 120.)].map(|point| to_artboard.transform_point2(point.into()));
		let matches = positions[0].len() == expected.len() && positions[0].iter().zip(&expected).all(|(a, b)| a.abs_diff_eq(*b, 1e-6));
		assert!(matches, "drawn through {:?} rather than {expected:?}", positions[0]);

		// Both the layer and its stroke came from the one press, leaving only the artboard without it
		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(editor.active_document().metadata().all_layers().count(), 1);
	}
}
