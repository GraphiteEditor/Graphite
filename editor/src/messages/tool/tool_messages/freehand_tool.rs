use super::tool_prelude::*;
use crate::consts::{DRAG_THRESHOLD, SNAP_POINT_TOLERANCE};
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::overlays::utility_functions::{end_directions, open_path_endpoint_overlays};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::messages::tool::common_functionality::color_selector::{
	DrawingToolState, apply_fill_color_pick, apply_fill_enabled, apply_stroke_color_pick, apply_stroke_enabled, apply_working_colors, reset_colors_on_deactivation, swap_fill_and_stroke_swatches,
	sync_drawing_state,
};
use crate::messages::tool::common_functionality::drag_smoothing::smoothed_line;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::path_flows::relative_handles;
use crate::messages::tool::common_functionality::resize::translation_transform_set;
use crate::messages::tool::common_functionality::stroke_options::{StrokeOptionsUpdate, apply_stroke_option, create_stroke_options_popover_widget};
use crate::messages::tool::common_functionality::utility_functions::{begin_gesture_step, closest_open_path_endpoint};
use crate::messages::tool::utility_types::DocumentToolData;
use glam::DVec2;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::vector::misc::{HandleId, point_to_dvec2};
use graphene_std::vector::style::FillChoice;
use graphene_std::vector::{PointId, SegmentId, VectorGeometry, VectorModification, VectorModificationType, path};
use graphene_std::{Color, NodeParameter};
use kurbo::{Affine, ParamCurve, PathSeg};

/// How far apart two positions along the path are still the same one, in the layer's space, which allows for rounding.
const SAME_POSITION_TOLERANCE: f64 = 1e-9;
/// The sine of the most that two segments can turn where they meet and still be joined smoothly, which is about half a degree.
const SMOOTH_JOIN_SINE: f64 = 0.01;

#[derive(Default, ExtractField)]
pub struct FreehandTool {
	fsm_state: FreehandToolFsmState,
	data: FreehandToolData,
	options: FreehandOptions,
}

pub struct FreehandOptions {
	drawing: DrawingToolState,
	/// Whether a drawn path is evened out into curves and straight lines once released, rather than kept as the polyline the pointer drew.
	smooth: bool,
}

impl Default for FreehandOptions {
	fn default() -> Self {
		Self {
			drawing: DrawingToolState::new(false),
			smooth: true,
		}
	}
}

#[impl_message(Message, ToolMessage, Freehand)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum FreehandToolMessage {
	// Standard messages
	Overlays {
		context: OverlayContext,
	},
	Abort,
	SelectionChanged,
	SwitchedToAnotherTool,
	WorkingColorChanged,

	// Tool-specific messages
	DragStart {
		append_to_selected: Key,
	},
	DragStop,
	PointerMove,
	/// Sent once a drawn path goes on from the end of another to make their anchor smooth, if the segments meeting there go on from each other.
	SmoothJoin {
		layer: LayerNodeIdentifier,
		anchor: PointId,
	},
	UpdateOptions {
		options: FreehandOptionsUpdate,
	},
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum FreehandOptionsUpdate {
	FillColor(FillChoice),
	FillEnabled(bool),
	StrokeOption(StrokeOptionsUpdate),
	StrokeColor(Option<Color>),
	StrokeEnabled(bool),
	Smooth(bool),
	WorkingColorsChanged,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum FreehandToolFsmState {
	#[default]
	Ready,
	Drawing,
}

impl ToolMetadata for FreehandTool {
	fn icon_name(&self) -> String {
		"VectorFreehandTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Freehand Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Draws a path along the route you trace with the pointer.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Freehand
	}
}

impl ToolEditTarget for FreehandTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::path()
	}
}

impl ToolGuideGrabbing for FreehandTool {}

impl ToolContextMenu for FreehandTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, FreehandToolFsmState::Ready)
	}
}

impl LayoutHolder for FreehandTool {
	fn layout(&self) -> Layout {
		let mut widgets = self.options.drawing.fill.create_widgets(
			"Fill:",
			|checkbox: &CheckboxInput| {
				FreehandToolMessage::UpdateOptions {
					options: FreehandOptionsUpdate::FillEnabled(checkbox.checked),
				}
				.into()
			},
			|color: &ColorInput| {
				FreehandToolMessage::UpdateOptions {
					options: FreehandOptionsUpdate::FillColor(FillChoice::from(&color.value)),
				}
				.into()
			},
		);

		widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
		widgets.push(
			IconButton::new("SwapHorizontal", 16)
				.tooltip_label("Swap Fill/Stroke Colors")
				.tooltip_description(
					"Swaps the fill and stroke colors of the selected layers and of new shapes. A gradient fill leaves the stroke with no color, since strokes only take solid colors.",
				)
				.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SwapFillAndStroke))
				.on_update(|_| ToolMessage::SwapFillAndStroke.into())
				.widget_instance(),
		);
		widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());

		widgets.append(&mut self.options.drawing.stroke.create_widgets(
			"Stroke:",
			|checkbox: &CheckboxInput| {
				FreehandToolMessage::UpdateOptions {
					options: FreehandOptionsUpdate::StrokeEnabled(checkbox.checked),
				}
				.into()
			},
			|color: &ColorInput| {
				FreehandToolMessage::UpdateOptions {
					options: FreehandOptionsUpdate::StrokeColor(color.value.as_solid().map(Color::from)),
				}
				.into()
			},
		));
		let weight_disabled = self.options.drawing.stroke.enabled == Some(false);
		widgets.push(create_stroke_options_popover_widget(&self.options.drawing, weight_disabled, |update| {
			FreehandToolMessage::UpdateOptions {
				options: FreehandOptionsUpdate::StrokeOption(update),
			}
			.into()
		}));

		widgets.push(Separator::new(SeparatorStyle::Section).widget_instance());

		let smooth_label = "Smooth";
		let smooth_description =
			"Evens out the hand's jitter once the path is released, leaving a few curves with sharp corners and straight lines where they were meant. Unticked, the path stays exactly as drawn.";
		let smooth_checkbox = CheckboxId::new();
		widgets.push(
			CheckboxInput::new(self.options.smooth)
				.tooltip_label(smooth_label)
				.tooltip_description(smooth_description)
				.for_label(smooth_checkbox)
				.on_update(|checkbox: &CheckboxInput| {
					FreehandToolMessage::UpdateOptions {
						options: FreehandOptionsUpdate::Smooth(checkbox.checked),
					}
					.into()
				})
				.widget_instance(),
		);
		widgets.push(
			TextLabel::new(smooth_label)
				.tooltip_label(smooth_label)
				.tooltip_description(smooth_description)
				.for_checkbox(smooth_checkbox)
				.widget_instance(),
		);

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for FreehandTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		// Switching to another tool resets the fill/stroke colors so the next activation starts from the working colors (the swap state persists)
		if matches!(&message, ToolMessage::Freehand(FreehandToolMessage::SwitchedToAnotherTool)) {
			reset_colors_on_deactivation(&mut self.options.drawing, context.global_tool_data);
			return;
		}

		if matches!(&message, ToolMessage::Freehand(FreehandToolMessage::SelectionChanged)) {
			if self.fsm_state != FreehandToolFsmState::Ready {
				return;
			}
			if sync_drawing_state(&mut self.options.drawing, false, true, context.global_tool_data, context.document) {
				self.send_layout(responses, LayoutTarget::ToolOptions);
			}
			return;
		}

		if matches!(&message, ToolMessage::SwapFillAndStroke) {
			swap_fill_and_stroke_swatches(&mut self.options.drawing, context.document);
			self.send_layout(responses, LayoutTarget::ToolOptions);
			return;
		}

		let ToolMessage::Freehand(FreehandToolMessage::UpdateOptions { options }) = message else {
			self.fsm_state.process_event(message, &mut self.data, context, &self.options, responses, true);
			return;
		};
		match options {
			FreehandOptionsUpdate::FillColor(fill_choice) => {
				apply_fill_color_pick(&mut self.options.drawing, fill_choice, context.document, responses);
			}
			FreehandOptionsUpdate::FillEnabled(enabled) => {
				apply_fill_enabled(&mut self.options.drawing, enabled, context.global_tool_data, context.document, responses);
			}
			FreehandOptionsUpdate::StrokeOption(update) => {
				apply_stroke_option(&mut self.options.drawing, update, context.document, responses);
			}
			FreehandOptionsUpdate::StrokeColor(color) => {
				apply_stroke_color_pick(&mut self.options.drawing, color, context.document, responses);
			}
			FreehandOptionsUpdate::StrokeEnabled(enabled) => {
				apply_stroke_enabled(&mut self.options.drawing, enabled, context.global_tool_data, context.document, responses);
			}
			FreehandOptionsUpdate::Smooth(smooth) => self.options.smooth = smooth,

			FreehandOptionsUpdate::WorkingColorsChanged => {
				apply_working_colors(&mut self.options.drawing, context.global_tool_data, context.document);
			}
		}

		self.send_layout(responses, LayoutTarget::ToolOptions);
	}

	fn actions(&self) -> ActionList {
		match self.fsm_state {
			FreehandToolFsmState::Ready => actions!(FreehandToolMessageDiscriminant;
				DragStart,
				DragStop,
				PointerMove,
			),
			FreehandToolFsmState::Drawing => actions!(FreehandToolMessageDiscriminant;
				DragStop,
				PointerMove,
				Abort,
			),
		}
	}
}

impl ToolTransition for FreehandTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			overlay_provider: Some(|context: OverlayContext| FreehandToolMessage::Overlays { context }.into()),
			tool_abort: Some(FreehandToolMessage::Abort.into()),
			tool_finish_drag: Some(FreehandToolMessage::DragStop.into()),
			switched_to_another_tool: Some(FreehandToolMessage::SwitchedToAnotherTool.into()),
			selection_changed: Some(FreehandToolMessage::SelectionChanged.into()),
			graph_changed: Some(FreehandToolMessage::SelectionChanged.into()),
			working_color_changed: Some(FreehandToolMessage::WorkingColorChanged.into()),
			..Default::default()
		}
	}
}

#[derive(Default)]
struct FreehandToolData {
	dragged: bool,
	layer: Option<LayerNodeIdentifier>,
	/// What a press begins drawing in once the pointer has gone somewhere, since a click adds nothing.
	pending: Option<PendingLayer>,
	/// Where the pointer has gone that isn't drawn yet, in document space, beginning with the press if there's still nothing drawn.
	undrawn: Vec<DVec2>,
	/// The anchors drawn so far with their positions in the layer's space, beginning with any endpoint being continued.
	drawn: Vec<(PointId, DVec2)>,
	/// Whether the first of the anchors drawn is the endpoint of a path being continued.
	continued: bool,
	/// Whether that's where the path sets out, so what's drawn runs toward it and the whole goes on as one path.
	runs_backward: bool,
	/// The heading that the path being continued arrives at its endpoint with, in the layer's space.
	continued_heading: Option<DVec2>,
	/// What the layer's Path node changed about its geometry before the path was drawn.
	modification_before: VectorModification,
}

#[derive(Clone)]
enum PendingLayer {
	Continue { layer: LayerNodeIdentifier, endpoint: PointId, position: DVec2 },
	AppendTo(LayerNodeIdentifier),
	NewIn { parent: LayerNodeIdentifier },
}

impl FreehandToolData {
	fn begin(&mut self, layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler) {
		let modification = layer.and_then(|layer| document.network_interface.layer_path_node(layer)).and_then(|(_, modification)| modification);
		*self = Self {
			layer,
			modification_before: modification.cloned().unwrap_or_default(),
			..Default::default()
		};
	}

	/// What a segment has at either side as it's drawn, in the order that it's stored.
	fn directed<T>(&self, [from, to]: [T; 2]) -> [T; 2] {
		if self.runs_backward { [to, from] } else { [from, to] }
	}

	/// Replaces the polyline drawn with a smoothed path, going on from any endpoint being continued.
	fn smooth_drawn(&self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let Some(layer) = self.layer else { return };
		// Something else can be wired into what changes the path, which is then left alone
		let Some((path_node, Some(_))) = document.network_interface.layer_path_node(layer) else { return };
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		if to_viewport.matrix2.determinant().abs() < f64::EPSILON {
			return;
		}

		let in_viewport: Vec<DVec2> = self.drawn.iter().map(|&(_, point)| to_viewport.transform_point2(point)).collect();
		let leaving = self.continued_heading.map(|heading| to_viewport.transform_vector2(heading));
		let smoothed = smoothed_line(&in_viewport, [leaving, None]);
		let segments: Vec<PathSeg> = (Affine::new(to_viewport.inverse().to_cols_array()) * smoothed).segments().collect();

		let mut modification = self.modification_before.clone();
		let first_point = self.drawn.first().filter(|_| self.continued).map(|&(anchor, _)| anchor);
		let first_point = first_point.unwrap_or_else(PointId::generate);
		if !self.continued {
			let Some(first) = segments.first() else { return };
			let position = point_to_dvec2(first.start());
			modification.modify(&VectorModificationType::InsertPoint { id: first_point, position });
		}

		// The handle and heading that each segment arrives with, if it's a curve, to tell whether the next goes on smoothly
		let mut arriving = None;
		let mut last_point = first_point;
		for segment in &segments {
			let handles = relative_handles(segment);

			let (id, end) = (SegmentId::generate(), PointId::generate());
			let [leaving_handle, arriving_handle] = self.directed([HandleId::primary(id), HandleId::end(id)]);
			modification.modify(&VectorModificationType::InsertPoint {
				id: end,
				position: point_to_dvec2(segment.end()),
			});
			modification.modify(&VectorModificationType::InsertSegment {
				id,
				points: self.directed([last_point, end]),
				handles: self.directed(handles),
			});

			let leaving = handles[0].map(|handle| (leaving_handle, handle));
			if let Some(handles) = smooth_pair(arriving, leaving) {
				modification.modify(&VectorModificationType::SetSmoothPair { handles, smooth: true });
			}
			arriving = handles[1].map(|handle| (arriving_handle, -handle));
			last_point = end;
		}

		let input_connector = InputConnector::node_at_index(path_node, path::ModificationInput::INDEX);
		let is_exposed = document.network_interface.input_from_connector(&input_connector, &[]).is_some_and(|input| input.is_exposed());
		responses.add(NodeGraphMessage::SetInput {
			input_connector,
			input: NodeInput::value(TaggedValue::VectorModification(Box::new(modification)), is_exposed),
		});
		responses.add(NodeGraphMessage::RunDocumentGraph);
		if self.continued {
			responses.add(FreehandToolMessage::SmoothJoin { layer, anchor: first_point });
		}
	}
}

/// The two handles as a smooth pair, if the heading arriving with one goes on in that leaving with the other.
fn smooth_pair(arriving: Option<(HandleId, DVec2)>, leaving: Option<(HandleId, DVec2)>) -> Option<[HandleId; 2]> {
	let ((previous, arriving), (next, leaving)) = arriving.zip(leaving)?;
	let goes_on = arriving.dot(leaving) > 0. && arriving.perp_dot(leaving).abs() <= SMOOTH_JOIN_SINE * arriving.length() * leaving.length();
	goes_on.then_some([previous, next])
}

/// Whether the anchor is the end of an open path that it sets out from rather than arrives at.
fn is_path_start(vector: &VectorGeometry, anchor: PointId) -> bool {
	vector.connected_count(anchor) == 1 && vector.start_connected(anchor).next().is_some()
}

/// The heading that an open path would go on with from its endpoint, in the layer's space.
fn heading_out(vector: &VectorGeometry, endpoint: PointId) -> Option<DVec2> {
	let (_, segment, _, end) = vector.segment_iter().find(|&(_, _, start, end)| start == endpoint || end == endpoint)?;
	let (departure, arrival) = end_directions(segment)?;
	Some(if end == endpoint { arrival } else { -departure })
}

impl Fsm for FreehandToolFsmState {
	type ToolData = FreehandToolData;
	type ToolOptions = FreehandOptions;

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
			global_tool_data,
			input,
			viewport,
			shape_editor,
			..
		} = tool_action_data;

		let ToolMessage::Freehand(event) = event else { return self };
		match (self, event) {
			(_, FreehandToolMessage::Overlays { context: mut overlay_context }) => {
				// The endpoint of a selected path that a press would continue, which is only marked while anchors are shown
				let selected_nodes = document.network_interface.selected_nodes();
				let continued = (self == FreehandToolFsmState::Ready && overlay_context.visibility_settings.anchors())
					.then(|| {
						closest_open_path_endpoint(
							document,
							input.mouse.position,
							SNAP_POINT_TOLERANCE,
							selected_nodes.selected_visible_layers(&document.network_interface),
						)
					})
					.flatten();
				open_path_endpoint_overlays(document, shape_editor, continued, &mut overlay_context);
				self
			}
			(FreehandToolFsmState::Ready, FreehandToolMessage::PointerMove) => {
				responses.add(OverlaysMessage::Draw);
				self
			}
			(FreehandToolFsmState::Ready, FreehandToolMessage::DragStart { append_to_selected }) => {
				let selected_nodes = document.network_interface.selected_nodes();
				let mut appendable_layers = selected_nodes
					.selected_visible_layers(&document.network_interface)
					.filter(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[]));
				let lone_layer = appendable_layers.next().filter(|_| appendable_layers.next().is_none());

				tool_data.begin(None, document);
				tool_data.pending = Some(match lone_layer.filter(|_| input.keyboard.key(append_to_selected)) {
					Some(layer) => PendingLayer::AppendTo(layer),
					None => PendingLayer::NewIn {
						parent: document.new_layer_bounding_artboard(input, viewport),
					},
				});

				// Pressing on the endpoint of a selected open path continues that path in place instead, keeping the layer, its selection, and its style
				let selected_visible_layers = selected_nodes.selected_visible_layers(&document.network_interface);
				if let Some((layer, endpoint, position)) = closest_open_path_endpoint(document, input.mouse.position, SNAP_POINT_TOLERANCE, selected_visible_layers) {
					tool_data.pending = Some(PendingLayer::Continue { layer, endpoint, position });
				}

				tool_data.undrawn.push(document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position));

				FreehandToolFsmState::Drawing
			}
			(FreehandToolFsmState::Drawing, FreehandToolMessage::PointerMove) => {
				let document_to_viewport = document.metadata().document_to_viewport;
				let viewport_to_document = document_to_viewport.inverse();
				let passed = input.take_pointer_path().into_iter().map(|state| viewport_to_document.transform_point2(state.position));
				tool_data.undrawn.extend(passed);

				if let Some(pending) = tool_data.pending.clone() {
					let mut in_viewport = tool_data.undrawn.iter().map(|&position| document_to_viewport.transform_point2(position));
					let Some(press) = in_viewport.next() else { return self };
					if !in_viewport.any(|position| position.distance(press) > DRAG_THRESHOLD) {
						return self;
					}

					begin_gesture_step(responses);
					let mut undrawn = std::mem::take(&mut tool_data.undrawn);
					match pending {
						PendingLayer::Continue { layer, endpoint, position } => {
							tool_data.begin(Some(layer), document);
							tool_data.drawn.push((endpoint, position));
							tool_data.continued = true;
							if let Some(vector) = document.network_interface.compute_modified_vector(layer) {
								tool_data.runs_backward = is_path_start(&vector, endpoint);
								tool_data.continued_heading = heading_out(&vector, endpoint);
							}

							// The path goes on from its endpoint rather than from the press beside it
							undrawn.remove(0);
						}
						PendingLayer::AppendTo(layer) => tool_data.begin(Some(layer), document),
						PendingLayer::NewIn { parent } => {
							let layer = add_layer(parent, press, tool_options, document, global_tool_data, responses);
							tool_data.begin(None, document);
							tool_data.layer = Some(layer);
						}
					}
					tool_data.undrawn = undrawn;

					// The path is drawn once the layer is there
					responses.add(FreehandToolMessage::PointerMove);
					return self;
				}

				if let Some(layer) = tool_data.layer {
					let to_layer = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface).inverse() * document_to_viewport;

					// A new layer has its origin where the pointer was pressed, which rounding would put the path's start just beside
					let at_origin = |position: DVec2| if position.abs_diff_eq(DVec2::ZERO, SAME_POSITION_TOLERANCE) { DVec2::ZERO } else { position };
					let undrawn = std::mem::take(&mut tool_data.undrawn);
					extend_path(tool_data, undrawn.into_iter().map(|position| at_origin(to_layer.transform_point2(position))), responses);
				}

				FreehandToolFsmState::Drawing
			}
			(FreehandToolFsmState::Drawing, FreehandToolMessage::DragStop) => {
				if tool_data.dragged {
					if tool_options.smooth {
						tool_data.smooth_drawn(document, responses);
					}
					responses.add(DocumentMessage::CommitTransaction);
				} else if tool_data.pending.is_none() {
					responses.add(DocumentMessage::EndTransaction);
				}

				(tool_data.layer, tool_data.pending) = (None, None);

				FreehandToolFsmState::Ready
			}
			(FreehandToolFsmState::Drawing, FreehandToolMessage::Abort) => {
				responses.add(DocumentMessage::AbortTransaction);
				(tool_data.layer, tool_data.pending) = (None, None);

				FreehandToolFsmState::Ready
			}
			(_, FreehandToolMessage::SmoothJoin { layer, anchor }) => {
				let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return self };
				let handles: Vec<HandleId> = vector.all_connected(anchor).collect();
				let heading = |handle: &HandleId| Some((*handle, vector.position_of(handle.to_manipulator_point())? - vector.position_from_id(anchor)?));

				if let [first, second] = handles.as_slice()
					&& let Some(handles) = smooth_pair(heading(first).map(|(handle, toward)| (handle, -toward)), heading(second))
				{
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}
				self
			}
			(_, FreehandToolMessage::WorkingColorChanged) => {
				responses.add(FreehandToolMessage::UpdateOptions {
					options: FreehandOptionsUpdate::WorkingColorsChanged,
				});
				self
			}
			_ => self,
		}
	}

	fn update_hints(&self, _document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			FreehandToolFsmState::Ready => HintData(vec![HintGroup(vec![
				HintInfo::mouse(MouseMotion::LmbDrag, "Draw Path"),
				// TODO: Only show this if a single layer is selected and it's of a valid type (e.g. a vector path but not raster or artboard)
				HintInfo::keys([Key::Shift], "Append to Selected Layer").prepend_plus(),
			])]),
			FreehandToolFsmState::Drawing => HintData(vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])]),
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Default });
	}
}

/// Adds a styled layer for a path to be drawn in, with its origin at the position in the viewport.
fn add_layer(
	parent: LayerNodeIdentifier,
	origin: DVec2,
	options: &FreehandOptions,
	document: &DocumentMessageHandler,
	global_tool_data: &DocumentToolData,
	responses: &mut VecDeque<Message>,
) -> LayerNodeIdentifier {
	responses.add(DocumentMessage::DeselectAllLayers);

	let node_type = resolve_proto_node_type(graphene_std::vector::path::IDENTIFIER).expect("Path node does not exist");
	let nodes = vec![(NodeId(0), node_type.default_node_template())];
	let layer = graph_modification_utils::new_custom(NodeId::new(), nodes, parent, responses);

	options.drawing.apply_fill_to_new_layer(layer, global_tool_data, responses);
	options.drawing.apply_stroke_to_new_layer(layer, global_tool_data, responses);
	options.drawing.apply_stroke_order_to_new_layer(layer, responses);
	responses.add(translation_transform_set(document, layer, origin));
	layer
}

/// Continues the path through each of the positions in the layer's space, or starts it at the first of them if it has no end yet.
fn extend_path(tool_data: &mut FreehandToolData, positions: impl IntoIterator<Item = DVec2>, responses: &mut VecDeque<Message>) {
	let Some(layer) = tool_data.layer else { return };
	let mut modification_types = Vec::new();

	for position in positions {
		let previous = tool_data.drawn.last().copied();
		let repeated = previous.is_some_and(|(_, end)| position.abs_diff_eq(end, SAME_POSITION_TOLERANCE));
		if repeated || !position.is_finite() {
			continue;
		}

		let id = PointId::generate();
		modification_types.push(VectorModificationType::InsertPoint { id, position });
		tool_data.drawn.push((id, position));

		if let Some((end, _)) = previous {
			modification_types.push(VectorModificationType::InsertSegment {
				id: SegmentId::generate(),
				points: tool_data.directed([end, id]),
				handles: [None, None],
			});
		}
	}

	if !modification_types.is_empty() {
		tool_data.dragged = true;
		responses.add(GraphOperationMessage::VectorEdits { layer, modification_types });
	}
}

#[cfg(test)]
mod test_freehand {
	use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys};
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::messages::tool::common_functionality::graph_modification_utils::{NodeGraphLayer, get_stroke_options, get_stroke_width};
	use crate::messages::tool::common_functionality::stroke_options::StrokeOptionsUpdate;
	use crate::messages::tool::tool_messages::freehand_tool::FreehandOptionsUpdate;
	use crate::test_utils::test_prelude::*;
	use glam::{DAffine2, DMat2, DVec2};
	use graphene_std::vector::VectorGeometry;
	use graphene_std::vector::style::StrokeCap;
	use std::sync::Arc;

	async fn get_vector_and_transform_list(editor: &mut EditorTestUtils) -> Vec<(VectorGeometry, DAffine2)> {
		let document = editor.active_document();
		let layers = document.metadata().all_layers();

		layers
			.filter_map(|layer| {
				let graph_layer = NodeGraphLayer::new(layer, &document.network_interface);
				// Only get layers with path nodes
				let _ = graph_layer.upstream_visible_node_id_from_name_in_layer(&DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER))?;

				let vector = document.network_interface.compute_modified_vector(layer)?;
				let transform = document.metadata().transform_to_viewport(layer);
				Some((Arc::unwrap_or_clone(vector), transform))
			})
			.collect()
	}

	fn verify_path_points(vector_and_transform_list: &[(VectorGeometry, DAffine2)], expected_captured_points: &[DVec2], tolerance: f64) -> Result<(), String> {
		assert_eq!(vector_and_transform_list.len(), 1, "There should be one item of Vector geometry");

		let (vector, transform) = vector_and_transform_list
			.iter()
			.find(|(data, _)| data.anchor_points().next().is_some())
			.ok_or("Could not find path data")?;

		let point_count = vector.anchor_points().count();
		let segment_count = vector.segment_ids().len();

		let actual_positions: Vec<DVec2> = vector.anchor_positions().iter().map(|&position| transform.transform_point2(position)).collect();

		if segment_count != point_count - 1 {
			return Err(format!("Expected segments to be one less than points, got {segment_count} segments for {point_count} points"));
		}

		if point_count != expected_captured_points.len() {
			return Err(format!("Expected {} points, got {}", expected_captured_points.len(), point_count));
		}

		for (i, (&expected, &actual)) in expected_captured_points.iter().zip(actual_positions.iter()).enumerate() {
			let distance = (expected - actual).length();
			if distance >= tolerance {
				return Err(format!("Point {i} position mismatch: expected {expected:?}, got {actual:?} (distance: {distance})"));
			}
		}

		Ok(())
	}

	#[tokio::test]
	async fn a_path_goes_everywhere_the_pointer_went_between_its_events() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Freehand).await;
		set_freehand_option(&mut editor, FreehandOptionsUpdate::Smooth(false)).await;

		let points = [DVec2::new(100., 100.), DVec2::new(120., 160.), DVec2::new(150., 170.), DVec2::new(180., 120.)];
		editor.left_mousedown(points[0].x, points[0].y, ModifierKeys::empty()).await;
		editor.move_mouse_through(&points[1..3], points[3], ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(points[3].x, points[3].y, ModifierKeys::empty()).await;

		let vector_and_transform_list = get_vector_and_transform_list(&mut editor).await;
		verify_path_points(&vector_and_transform_list, &points, 1e-6).expect("The path should go through every point");
	}

	#[tokio::test]
	async fn test_freehand_transformed_artboard() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.drag_tool(ToolType::Artboard, 0., 0., 500., 500., ModifierKeys::empty()).await;

		let metadata = editor.active_document().metadata();
		let artboard = metadata.all_layers().next().unwrap();

		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: artboard,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(1.5, 0.8), 0.3, DVec2::new(10., -5.)),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		editor.select_tool(ToolType::Freehand).await;
		set_freehand_option(&mut editor, FreehandOptionsUpdate::Smooth(false)).await;

		let mouse_points = [DVec2::new(150., 100.), DVec2::new(200., 150.), DVec2::new(250., 130.), DVec2::new(300., 170.)];

		editor.drag_path(&mouse_points, ModifierKeys::empty()).await;

		let vector_and_transform_list = get_vector_and_transform_list(&mut editor).await;
		verify_path_points(&vector_and_transform_list, &mouse_points, 1.).expect("Path points verification failed");
	}

	#[tokio::test]
	async fn test_append_to_selected_layer_with_shift() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.select_tool(ToolType::Freehand).await;
		set_freehand_option(&mut editor, FreehandOptionsUpdate::Smooth(false)).await;

		let initial_points = [DVec2::new(100., 100.), DVec2::new(200., 200.), DVec2::new(300., 100.)];

		let first_point = initial_points[0];
		editor.move_mouse(first_point.x, first_point.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(first_point.x, first_point.y, ModifierKeys::empty()).await;

		for &point in &initial_points[1..] {
			editor.move_mouse(point.x, point.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		}

		let last_initial_point = initial_points[initial_points.len() - 1];
		editor
			.mouseup(
				EditorPointerState {
					editor_position: last_initial_point,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		let initial_vector_and_transform = get_vector_and_transform_list(&mut editor).await;
		assert!(!initial_vector_and_transform.is_empty(), "No vector geometry found after initial drawing");

		let (initial_vector, _) = &initial_vector_and_transform[0];
		let initial_point_count = initial_vector.anchor_points().count();
		let initial_segment_count = initial_vector.segment_ids().len();

		let existing_layer_id = {
			let document = editor.active_document();

			document.metadata().all_layers().next().unwrap()
		};

		editor
			.handle_message(NodeGraphMessage::SelectedNodesSet {
				nodes: vec![existing_layer_id.to_node()],
			})
			.await;

		let second_path_points = [DVec2::new(400., 100.), DVec2::new(500., 200.), DVec2::new(600., 100.)];

		let first_second_point = second_path_points[0];
		editor.move_mouse(first_second_point.x, first_second_point.y, ModifierKeys::SHIFT, MouseKeys::empty()).await;

		editor
			.mousedown(
				EditorPointerState {
					editor_position: first_second_point,
					mouse_keys: MouseKeys::LEFT,
					..Default::default()
				},
				ModifierKeys::SHIFT,
			)
			.await;

		for &point in &second_path_points[1..] {
			editor.move_mouse(point.x, point.y, ModifierKeys::SHIFT, MouseKeys::LEFT).await;
		}

		let last_second_point = second_path_points[second_path_points.len() - 1];
		editor
			.mouseup(
				EditorPointerState {
					editor_position: last_second_point,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::SHIFT,
			)
			.await;

		let final_vector_and_transform = get_vector_and_transform_list(&mut editor).await;
		assert!(!final_vector_and_transform.is_empty(), "No vector geometry found after second drawing");

		// Verify we still have only one layer
		let layer_count = {
			let document = editor.active_document();
			document.metadata().all_layers().count()
		};
		assert_eq!(layer_count, 1, "Expected only one layer after drawing with Shift key");

		let (final_vector, _) = &final_vector_and_transform[0];
		let final_point_count = final_vector.anchor_points().count();
		let final_segment_count = final_vector.segment_ids().len();

		assert!(
			final_point_count > initial_point_count,
			"Expected more points after appending to layer, initial: {initial_point_count}, after append: {final_point_count}"
		);

		let expected_new_points = second_path_points.len();
		let expected_new_segments = expected_new_points - 1;

		assert_eq!(
			final_point_count,
			initial_point_count + expected_new_points,
			"Expected {} total points after append",
			initial_point_count + expected_new_points
		);

		assert_eq!(
			final_segment_count,
			initial_segment_count + expected_new_segments,
			"Expected {} total segments after append",
			initial_segment_count + expected_new_segments
		);
	}

	#[tokio::test]
	async fn test_line_weight_affects_stroke_width() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.select_tool(ToolType::Freehand).await;

		let custom_line_weight = 5.;
		editor
			.handle_message(ToolMessage::Freehand(FreehandToolMessage::UpdateOptions {
				options: FreehandOptionsUpdate::StrokeOption(StrokeOptionsUpdate::LineWeight(custom_line_weight)),
			}))
			.await;

		let points = [DVec2::new(100., 100.), DVec2::new(200., 200.), DVec2::new(300., 100.)];

		let first_point = points[0];
		editor.move_mouse(first_point.x, first_point.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(first_point.x, first_point.y, ModifierKeys::empty()).await;

		for &point in &points[1..] {
			editor.move_mouse(point.x, point.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		}

		let last_point = points[points.len() - 1];
		editor
			.mouseup(
				EditorPointerState {
					editor_position: last_point,
					mouse_keys: MouseKeys::empty(),
					..Default::default()
				},
				ModifierKeys::empty(),
			)
			.await;

		let document = editor.active_document();
		let layer = document.metadata().all_layers().next().unwrap();

		let stroke_width = get_stroke_width(layer, &document.network_interface);

		assert!(stroke_width.is_some(), "Stroke width should be available on the created path");

		assert_eq!(
			stroke_width.unwrap(),
			custom_line_weight,
			"Stroke width should match the custom line weight (expected {}, got {})",
			custom_line_weight,
			stroke_width.unwrap()
		);
	}

	/// An arch from (100, 300) up over (200, 200) and down to (300, 300), then a straight line back to the left, shaken by up to a pixel.
	fn shaky_arch_and_line() -> Vec<DVec2> {
		let arch = (0..=150).map(|step| DVec2::new(200., 300.) - DVec2::from_angle(f64::from(step) * std::f64::consts::PI / 150.) * 100.);
		let line = (1..=80).map(|step| DVec2::new(300. - 2. * f64::from(step), 300.));
		let shake = |(index, point): (usize, DVec2)| point + DVec2::new([0., 1., -1.][index % 3], [1., -1., 0., 1., 0.][index % 5]);
		arch.chain(line).enumerate().map(shake).collect()
	}

	#[tokio::test]
	async fn a_smoothed_path_has_a_few_curves_and_lines_with_its_corners_kept() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Freehand).await;
		let drawn = shaky_arch_and_line();
		editor.drag_path(&drawn, ModifierKeys::empty()).await;

		let layer = editor.get_selected_layer().await.unwrap();
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).unwrap();
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let positions: Vec<DVec2> = vector.anchors().map(|(_, position)| to_viewport.transform_point2(position)).collect();

		assert!((3..=8).contains(&vector.segment_ids().len()), "{} segments", vector.segment_ids().len());
		assert!(positions.iter().any(|position| position.distance(DVec2::new(300., 300.)) < 5.), "the corner is gone: {positions:?}");
		assert!(positions.iter().any(|position| position.distance(drawn[drawn.len() - 1]) < 1e-6), "it ends elsewhere: {positions:?}");
		let lines = vector.segment_iter().filter(|(_, segment, ..)| matches!(segment, kurbo::PathSeg::Line(_))).count();
		assert_eq!(lines, 1, "only the way back is straight");
		assert_eq!(vector.smooth_pairs().len(), vector.segment_ids().len() - 2, "every anchor within the arch is smooth");

		// None of the polyline's points are left behind in the document
		let (_, modification) = document.network_interface.layer_path_node(layer).unwrap();
		let stored = serde_json::to_value(modification.unwrap()).unwrap();
		assert_eq!(stored["points"]["remove"], serde_json::json!([]));

		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(layer_count(&editor), 0, "one undo takes back the whole path");
	}

	#[tokio::test]
	async fn a_smoothed_path_goes_on_from_the_endpoint_it_was_begun_on() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Freehand).await;
		let drawn = shaky_arch_and_line();
		editor.drag_path(&drawn, ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.unwrap();
		let (points_before, segments_before) = point_and_segment_counts(&editor, layer);

		let end = drawn[drawn.len() - 1];
		let down: Vec<DVec2> = (0..=30).map(|step| end + DVec2::new(0., 5. * f64::from(step))).collect();
		editor.drag_path(&down, ModifierKeys::empty()).await;
		assert_eq!(layer_count(&editor), 1);
		assert_eq!(point_and_segment_counts(&editor, layer), (points_before + 1, segments_before + 1), "a straight line adds one segment");

		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		assert_eq!(endpoints.len(), 2, "it's one open path");
		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(point_and_segment_counts(&editor, layer), (points_before, segments_before));
	}

	#[tokio::test]
	async fn a_path_gone_on_with_from_its_start_stays_one_path_running_one_way() {
		for is_smooth in [true, false] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			editor.select_tool(ToolType::Freehand).await;
			let drawn = shaky_arch_and_line();
			editor.drag_path(&drawn, ModifierKeys::empty()).await;
			let layer = editor.get_selected_layer().await.unwrap();

			set_freehand_option(&mut editor, FreehandOptionsUpdate::Smooth(is_smooth)).await;
			let down: Vec<DVec2> = (0..=30).map(|step| drawn[0] + DVec2::new(0., 5. * f64::from(step))).collect();
			editor.drag_path(&down, ModifierKeys::empty()).await;
			assert_eq!(layer_count(&editor), 1);

			let vector = editor.active_document().network_interface.compute_modified_vector(layer).unwrap();
			let ends = |anchor| (vector.start_connected(anchor).count(), vector.end_connected(anchor).count());
			let all: Vec<_> = vector.anchor_points().map(ends).collect();
			let count = |expected| all.iter().filter(|&&ends| ends == expected).count();
			assert_eq!((count((1, 0)), count((0, 1)), count((1, 1))), (1, 1, all.len() - 2), "smooth: {is_smooth}");
		}
	}

	#[tokio::test]
	async fn a_path_gone_on_with_too_briefly_to_smooth_is_left_as_it_was() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Freehand).await;
		let drawn = shaky_arch_and_line();
		editor.drag_path(&drawn, ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.unwrap();
		let before = point_and_segment_counts(&editor, layer);

		let end = drawn[drawn.len() - 1];
		editor.drag_path(&[end, end + DVec2::new(0., 2.)], ModifierKeys::empty()).await;
		assert_eq!(point_and_segment_counts(&editor, layer), before);
	}

	/// Draws an unsmoothed Freehand stroke through the given viewport positions and returns the layer it created, which the tool leaves selected.
	async fn draw_freehand_stroke(editor: &mut EditorTestUtils, points: &[DVec2]) -> LayerNodeIdentifier {
		editor.select_tool(ToolType::Freehand).await;
		set_freehand_option(editor, FreehandOptionsUpdate::Smooth(false)).await;
		editor.drag_path(points, ModifierKeys::empty()).await;
		editor.get_selected_layer().await.expect("The Freehand stroke should create and select a layer")
	}

	fn layer_count(editor: &EditorTestUtils) -> usize {
		editor.active_document().metadata().all_layers().count()
	}

	fn point_and_segment_counts(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> (usize, usize) {
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("Layer should have vector geometry");
		(vector.anchor_points().count(), vector.segment_ids().len())
	}

	/// The viewport positions of the layer's anchors, split into the endpoints of its open paths and every other anchor.
	fn endpoint_and_other_anchor_viewport_positions(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> (Vec<DVec2>, Vec<DVec2>) {
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("Layer should have vector geometry");
		let transform = document.metadata().transform_to_viewport(layer);

		let endpoints: Vec<_> = vector.anchor_endpoints().collect();
		let viewport_position = |id| vector.position_from_id(id).map(|position| transform.transform_point2(position));

		let endpoint_positions = endpoints.iter().filter_map(|&id| viewport_position(id)).collect();
		let other_positions = vector.anchor_points().filter(|id| !endpoints.contains(id)).filter_map(viewport_position).collect();
		(endpoint_positions, other_positions)
	}

	const INITIAL_STROKE: [DVec2; 3] = [DVec2::new(100., 100.), DVec2::new(200., 150.), DVec2::new(300., 100.)];

	#[tokio::test]
	async fn test_extend_open_path_from_endpoint() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let (initial_point_count, initial_segment_count) = point_and_segment_counts(&editor, layer);
		assert_eq!(initial_segment_count, initial_point_count - 1, "The initial stroke should be a single open path");

		// Press just inside the snapping tolerance of an endpoint, then keep drawing
		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let endpoint = *endpoints.last().expect("The stroke should have endpoints");
		let continuation = [endpoint + DVec2::new(2., -2.), DVec2::new(400., 150.), DVec2::new(500., 100.)];
		editor.drag_path(&continuation, ModifierKeys::empty()).await;

		assert_eq!(layer_count(&editor), 1, "Continuing from an endpoint should not create a new layer");
		assert_eq!(editor.get_selected_layer().await, Some(layer), "The selection should be left as it was");

		let (point_count, segment_count) = point_and_segment_counts(&editor, layer);
		assert_eq!(point_count, initial_point_count + continuation.len() - 1, "Each pointer move after the press should add a point");
		assert_eq!(segment_count, point_count - 1, "The continued stroke should form a single open path");
	}

	#[tokio::test]
	async fn test_stroke_away_from_endpoint_creates_new_layer() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let initial_counts = point_and_segment_counts(&editor, layer);

		editor.drag_path(&[DVec2::new(100., 300.), DVec2::new(200., 350.), DVec2::new(300., 300.)], ModifierKeys::empty()).await;

		assert_eq!(layer_count(&editor), 2, "A stroke starting away from any endpoint should create a new layer");
		assert_eq!(point_and_segment_counts(&editor, layer), initial_counts, "The existing path should be untouched");
	}

	#[tokio::test]
	async fn test_middle_anchor_does_not_extend() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Four pointer positions capture three points, so the path has an anchor that is not an endpoint
		let layer = draw_freehand_stroke(&mut editor, &[DVec2::new(100., 100.), DVec2::new(200., 150.), DVec2::new(300., 100.), DVec2::new(400., 150.)]).await;
		let initial_counts = point_and_segment_counts(&editor, layer);

		let (_, other_anchors) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let middle_anchor = *other_anchors.first().expect("The stroke should have an anchor between its endpoints");
		editor
			.drag_path(&[middle_anchor, middle_anchor + DVec2::new(0., 100.), middle_anchor + DVec2::new(0., 200.)], ModifierKeys::empty())
			.await;

		assert_eq!(layer_count(&editor), 2, "Only the endpoints of a path should be continued from");
		assert_eq!(point_and_segment_counts(&editor, layer), initial_counts, "The existing path should be untouched");
	}

	#[tokio::test]
	async fn test_closed_path_never_extends() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.draw_rect(100., 100., 300., 300.).await;
		let rectangle = editor.get_selected_layer().await.expect("The rectangle should be selected");
		let (endpoints, corners) = endpoint_and_other_anchor_viewport_positions(&editor, rectangle);
		assert!(endpoints.is_empty(), "A closed path has no endpoints");
		let corner = *corners.first().expect("The rectangle should have corner anchors");

		editor.select_tool(ToolType::Freehand).await;
		editor.drag_path(&[corner, corner + DVec2::new(100., 50.), corner + DVec2::new(200., 0.)], ModifierKeys::empty()).await;

		assert_eq!(layer_count(&editor), 2, "Pressing on a closed path's anchor should start a new layer");
	}

	#[tokio::test]
	async fn test_extend_after_layer_transform() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let (initial_point_count, _) = point_and_segment_counts(&editor, layer);

		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer,
				transform: DAffine2::from_scale_angle_translation(DVec2::new(1.5, 0.8), 0.3, DVec2::new(40., -25.)),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		let transform = editor.active_document().metadata().transform_to_viewport(layer);
		assert!(!transform.matrix2.abs_diff_eq(DMat2::IDENTITY, 1e-6), "The layer should be rotated and scaled");

		// Press within tolerance of where an endpoint now sits in the viewport, then keep drawing
		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let endpoint = *endpoints.first().expect("The stroke should have endpoints");
		let continuation = [endpoint + DVec2::new(-2., 2.), endpoint + DVec2::new(80., 60.), endpoint + DVec2::new(160., 20.)];
		editor.drag_path(&continuation, ModifierKeys::empty()).await;

		assert_eq!(layer_count(&editor), 1, "Continuing from a transformed layer's endpoint should not create a new layer");

		let (point_count, segment_count) = point_and_segment_counts(&editor, layer);
		assert_eq!(point_count, initial_point_count + continuation.len() - 1, "Each pointer move after the press should add a point");
		assert_eq!(segment_count, point_count - 1, "The continued stroke should form a single open path");

		// The new points are stored in the layer's local space, so they should sit under the pointer once transformed back to the viewport
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("Layer should have vector geometry");
		let transform = document.metadata().transform_to_viewport(layer);
		for &pointer_position in &continuation[1..] {
			let under_pointer = vector.anchor_positions().iter().any(|&position| transform.transform_point2(position).distance(pointer_position) < 1.);
			assert!(under_pointer, "Expected a point under the pointer at {pointer_position:?}");
		}
	}

	#[tokio::test]
	async fn test_endpoint_takes_priority_over_shift_append() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let (initial_point_count, _) = point_and_segment_counts(&editor, layer);

		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let endpoint = *endpoints.last().expect("The stroke should have endpoints");
		let continuation = [endpoint + DVec2::new(2., 2.), DVec2::new(400., 150.), DVec2::new(500., 100.)];
		editor.drag_path(&continuation, ModifierKeys::SHIFT).await;

		assert_eq!(layer_count(&editor), 1, "Shift should keep drawing on the selected layer");

		// Appending a disconnected subpath would leave the layer with one fewer segment than a single continued path has
		let (point_count, segment_count) = point_and_segment_counts(&editor, layer);
		assert_eq!(point_count, initial_point_count + continuation.len() - 1, "Each pointer move after the press should add a point");
		assert_eq!(segment_count, point_count - 1, "Shift on an endpoint should continue the path rather than append a new subpath");
	}

	#[tokio::test]
	async fn a_click_adds_nothing_and_leaves_the_selection_and_the_step_to_undo() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let initial_counts = point_and_segment_counts(&editor, layer);

		// Away from the path's ends, with a tremble that's too small to draw with, both on its own and appending to the layer
		let press = DVec2::new(600., 500.);
		for modifier_keys in [ModifierKeys::empty(), ModifierKeys::SHIFT] {
			editor.move_mouse(press.x, press.y, modifier_keys, MouseKeys::empty()).await;
			editor.left_mousedown(press.x, press.y, modifier_keys).await;
			editor.move_mouse(press.x + 0.5, press.y, modifier_keys, MouseKeys::LEFT).await;
			assert_eq!(layer_count(&editor), 1, "Pressing should not create a layer");
			editor.left_mouseup(press.x, press.y, modifier_keys).await;
		}
		assert_eq!(layer_count(&editor), 1, "Clicking should not create a layer");
		assert_eq!(point_and_segment_counts(&editor, layer), initial_counts, "Clicking should not add to the selected layer");
		assert_eq!(editor.get_selected_layer().await, Some(layer), "Clicking should leave the selection");

		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(layer_count(&editor), 0, "The drawn path should be the step to undo");
	}

	#[tokio::test]
	async fn test_press_and_release_on_endpoint_leaves_path_unchanged() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let initial_counts = point_and_segment_counts(&editor, layer);

		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let endpoint = *endpoints.last().expect("The stroke should have endpoints");
		editor.move_mouse(endpoint.x, endpoint.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(endpoint.x, endpoint.y, ModifierKeys::empty()).await;
		editor.left_mouseup(endpoint.x, endpoint.y, ModifierKeys::empty()).await;

		assert_eq!(layer_count(&editor), 1, "Releasing without moving should not create a layer");
		assert_eq!(point_and_segment_counts(&editor, layer), initial_counts, "Releasing without moving should leave the path unchanged");
	}

	#[tokio::test]
	async fn test_hidden_layer_endpoint_is_not_extended() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let initial_counts = point_and_segment_counts(&editor, layer);
		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let endpoint = *endpoints.first().expect("The stroke should have endpoints");

		// Where the hidden layer's endpoint would land without its transform
		let metadata = editor.active_document().metadata();
		let untransformed_endpoint = metadata
			.document_to_viewport
			.transform_point2(metadata.transform_to_viewport(layer).inverse().transform_point2(endpoint));

		editor
			.handle_message(NodeGraphMessage::ToggleVisibility {
				node_id: layer.to_node(),
				network_path: Vec::new(),
			})
			.await;
		assert_eq!(editor.get_selected_layer().await, Some(layer), "Hiding the layer should leave it selected");

		editor
			.drag_path(&[endpoint + DVec2::new(2., -2.), DVec2::new(400., 150.), DVec2::new(500., 100.)], ModifierKeys::empty())
			.await;
		assert_eq!(layer_count(&editor), 2, "A stroke at a hidden layer's endpoint should create a new layer");

		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		editor
			.drag_path(
				&[untransformed_endpoint, untransformed_endpoint + DVec2::new(100., 50.), untransformed_endpoint + DVec2::new(200., 0.)],
				ModifierKeys::empty(),
			)
			.await;
		assert_eq!(
			layer_count(&editor),
			3,
			"A stroke where the hidden layer's untransformed endpoint would sit should also create a new layer"
		);

		editor
			.handle_message(NodeGraphMessage::ToggleVisibility {
				node_id: layer.to_node(),
				network_path: Vec::new(),
			})
			.await;
		assert_eq!(point_and_segment_counts(&editor, layer), initial_counts, "The hidden layer should be untouched");
	}

	#[tokio::test]
	async fn test_locked_layer_endpoint_is_extended() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let layer = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let (initial_point_count, _) = point_and_segment_counts(&editor, layer);
		let (endpoints, _) = endpoint_and_other_anchor_viewport_positions(&editor, layer);
		let endpoint = *endpoints.last().expect("The stroke should have endpoints");

		editor
			.handle_message(NodeGraphMessage::ToggleLocked {
				node_id: layer.to_node(),
				network_path: Vec::new(),
			})
			.await;
		assert_eq!(editor.get_selected_layer().await, Some(layer), "Locking the layer should leave it selected");

		let continuation = [endpoint + DVec2::new(2., -2.), DVec2::new(400., 150.), DVec2::new(500., 100.)];
		editor.drag_path(&continuation, ModifierKeys::empty()).await;

		// Locking only blocks viewport picking by the Select tool, so a selected locked layer stays editable
		assert_eq!(layer_count(&editor), 1, "A selected locked layer's endpoint should still be continued from");

		let (point_count, segment_count) = point_and_segment_counts(&editor, layer);
		assert_eq!(point_count, initial_point_count + continuation.len() - 1, "Each pointer move after the press should add a point");
		assert_eq!(segment_count, point_count - 1, "The continued stroke should form a single open path");
	}

	async fn set_freehand_option(editor: &mut EditorTestUtils, options: FreehandOptionsUpdate) {
		editor.handle_message(ToolMessage::Freehand(FreehandToolMessage::UpdateOptions { options })).await;
	}

	fn stroke_cap(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Option<StrokeCap> {
		get_stroke_options(layer, &editor.active_document().network_interface).map(|options| options.cap)
	}

	const SECOND_STROKE: [DVec2; 3] = [DVec2::new(100., 300.), DVec2::new(200., 350.), DVec2::new(300., 300.)];
	const THIRD_STROKE: [DVec2; 3] = [DVec2::new(100., 500.), DVec2::new(200., 550.), DVec2::new(300., 500.)];

	#[tokio::test]
	async fn test_mixed_stroke_selection_gives_new_strokes_the_default_stroke() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// A stroked and an unstroked path, both selected, leave the Stroke checkbox mixed
		draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		let unstroked = draw_freehand_stroke(&mut editor, &SECOND_STROKE).await;
		set_freehand_option(&mut editor, FreehandOptionsUpdate::StrokeEnabled(false)).await;
		assert!(
			get_stroke_width(unstroked, &editor.active_document().network_interface).is_none(),
			"Unticking Stroke should remove the selected path's stroke"
		);
		editor.handle_message(DocumentMessage::SelectAllLayers).await;

		let layer = draw_freehand_stroke(&mut editor, &THIRD_STROKE).await;
		let stroke_width = get_stroke_width(layer, &editor.active_document().network_interface);
		assert_eq!(
			stroke_width,
			Some(crate::consts::DEFAULT_STROKE_WIDTH),
			"A path drawn while the selection's strokes are mixed should get the tool's default stroke"
		);
	}

	#[tokio::test]
	async fn test_deselecting_returns_stroke_options_to_their_defaults() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let first = draw_freehand_stroke(&mut editor, &INITIAL_STROKE).await;
		set_freehand_option(&mut editor, FreehandOptionsUpdate::StrokeOption(StrokeOptionsUpdate::Cap(StrokeCap::Round))).await;
		assert_eq!(stroke_cap(&editor, first), Some(StrokeCap::Round), "Setting the cap with a path selected should edit its stroke");

		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let second = draw_freehand_stroke(&mut editor, &SECOND_STROKE).await;
		assert_eq!(stroke_cap(&editor, second), Some(StrokeCap::default()), "A path drawn after deselecting should get the default cap");

		// A cap set with nothing selected becomes the default, which deselecting returns to
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		set_freehand_option(&mut editor, FreehandOptionsUpdate::StrokeOption(StrokeOptionsUpdate::Cap(StrokeCap::Square))).await;
		editor.handle_message(DocumentMessage::SelectAllLayers).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let third = draw_freehand_stroke(&mut editor, &THIRD_STROKE).await;
		assert_eq!(
			stroke_cap(&editor, third),
			Some(StrokeCap::Square),
			"A cap set with nothing selected should be the default for new paths"
		);
	}
}
