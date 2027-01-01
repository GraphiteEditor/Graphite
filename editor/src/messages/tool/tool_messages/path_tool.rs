use super::select_tool::extend_lasso;
use super::tool_prelude::*;
use crate::consts::{
	COLOR_OVERLAY_BLUE, COLOR_OVERLAY_BLUE_05, COLOR_OVERLAY_GRAY, COLOR_OVERLAY_GREEN, COLOR_OVERLAY_GREEN_25, COLOR_OVERLAY_RED, COLOR_OVERLAY_RED_25, DEFAULT_STROKE_WIDTH,
	DOUBLE_CLICK_MILLISECONDS, DRAG_DIRECTION_MODE_DETERMINATION_THRESHOLD, DRAG_THRESHOLD, DRILL_THROUGH_THRESHOLD, SEGMENT_INSERTION_DISTANCE, SEGMENT_OVERLAY_SIZE, SELECTION_THRESHOLD,
	SNAP_POINT_TOLERANCE,
};
use crate::messages::input_mapper::utility_types::macros::{action_shortcut, action_shortcut_manual};
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::overlays::utility_functions::{path_overlays, selected_segments};
use crate::messages::portfolio::document::overlays::utility_types::{DrawHandles, OverlayContext};
use crate::messages::portfolio::document::utility_types::document_metadata::{DocumentMetadata, LayerNodeIdentifier};
use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use crate::messages::portfolio::document::utility_types::transformation::Axis;
use crate::messages::portfolio::ingest::utility_types::{ApplicationDataItem, ApplicationDataVector};
use crate::messages::preferences::SelectionMode;
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::pivot::{PivotGizmo, PivotGizmoType, PivotToolSource, pin_pivot_widget, pivot_gizmo_type_widget, pivot_reference_point_widget};
use crate::messages::tool::common_functionality::shape_editor::{
	ClosestSegment, HandleSmoothness, MoldingPartner, OpposingHandleLengths, SelectedLayerState, SelectedPointsInfo, SelectionChange, SelectionShape, SelectionShapeType, ShapeState,
};
use crate::messages::tool::common_functionality::snap_session::{FeatureMap, Locus, Moving, PointOptions, SnapSession, SnapView, nudge_translation, snapping_hints};
use crate::messages::tool::common_functionality::tap_or_hold::TapOrHold;
use crate::messages::tool::common_functionality::utility_functions::{calculate_segment_angle, fit_handles_to_segment_pair, make_path_editable_is_allowed};
use graphene_std::Color;
use graphene_std::list::List;
use graphene_std::renderer::Quad;
use graphene_std::transform::ReferencePoint;
use graphene_std::uuid::NodeId;
use graphene_std::vector::algorithms::util::pathseg_tangent;
use graphene_std::vector::click_target::ClickTargetType;
use graphene_std::vector::misc::pathseg_points;
use graphene_std::vector::misc::{HandleId, ManipulatorPointId, dvec2_to_point, point_to_dvec2, segment_to_handles};
use graphene_std::vector::{HandleExt, PointId, SegmentId, Vector, VectorGeometry, VectorModification, VectorModificationType, WorkingVector};
use kurbo::{DEFAULT_ACCURACY, ParamCurve, ParamCurveNearest, PathSeg, Rect};
use std::vec;

#[derive(Default, ExtractField)]
pub struct PathTool {
	fsm_state: PathToolFsmState,
	tool_data: PathToolData,
	options: PathToolOptions,
}

#[derive(Default)]
pub struct PathToolOptions {
	path_overlay_mode: PathOverlayMode,
	path_editing_mode: PathEditingMode,
}

#[impl_message(Message, ToolMessage, Path)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PathToolMessage {
	// Standard messages
	Abort,
	SelectionChanged,
	Overlays {
		context: OverlayContext,
	},

	// Tool-specific messages
	BreakPath,
	DeselectAllSelected,
	/// Turns around each path flow holding the selection, so it runs from its other end.
	ReversePathFlows,
	Delete,
	DeleteAndBreakPath,
	DragStop {
		extend_selection: Key,
		shrink_selection: Key,
	},
	Enter {
		extend_selection: Key,
		shrink_selection: Key,
	},
	Escape,
	ClosePath,
	ConnectPointsByPosition {
		layer: LayerNodeIdentifier,
		start_position: DVec2,
		end_position: DVec2,
	},
	DoubleClick {
		extend_selection: Key,
		shrink_selection: Key,
	},
	GRS {
		// Should be `Key::KeyG` (Grab), `Key::KeyR` (Rotate), or `Key::KeyS` (Scale)
		key: Key,
	},
	GrowSelection,
	ManipulatorMakeHandlesSharp,
	ManipulatorMakeHandlesSmooth,
	MouseDown {
		extend_selection: Key,
		lasso_select: Key,
		handle_drag_from_anchor: Key,
		drag_restore_handle: Key,
		segment_editing_modifier: Key,
		smoothness_modifier: Key,
	},
	NudgeSelectedPoints {
		delta_x: f64,
		delta_y: f64,
	},
	PointerMove {
		smoothness_modifier: Key,
		move_anchor_with_handles: Key,
		snap_angle: Key,
		lock_angle: Key,
		delete_segment: Key,
		segment_editing_modifier: Key,
	},
	PointerOutsideViewport {
		smoothness_modifier: Key,
		move_anchor_with_handles: Key,
		snap_angle: Key,
		lock_angle: Key,
		delete_segment: Key,
		segment_editing_modifier: Key,
	},
	/// Pulls the handles of the selected anchors and segments, and the selected handles, back onto their anchors.
	RetractHandles,
	RightClick,
	SelectAll,
	SelectedPointUpdated,
	SelectedPointXChanged {
		new_x: f64,
	},
	SelectedPointYChanged {
		new_y: f64,
	},
	SetPivot {
		position: ReferencePoint,
	},
	ShrinkSelection,
	/// Pulls the handles of the selected anchors out of them, smooth and following their segments.
	SpreadHandles,
	SwapSelectedHandles,
	UpdateOptions {
		options: PathOptionsUpdate,
	},
	UpdateSelectedPointsStatus {
		overlay_context: OverlayContext,
	},
	StartSlidingPoint,
	Copy,
	Cut,
	Paste {
		#[cfg_attr(feature = "wasm", tsify(type = "unknown"))]
		paths: Vec<ApplicationDataVector>,
	},
	DeleteSelected,
	Duplicate,
	TogglePointEditing,
	ToggleSegmentEditing,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Eq, Hash, Copy, Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub enum PathOverlayMode {
	AllHandles = 0,
	#[default]
	SelectedPointHandles = 1,
	FrontierHandles = 2,
}

#[derive(PartialEq, Eq, Hash, Copy, Clone, Debug)]
pub struct PathEditingMode {
	point_editing_mode: bool,
	segment_editing_mode: bool,
}

impl Default for PathEditingMode {
	fn default() -> Self {
		Self {
			point_editing_mode: true,
			segment_editing_mode: false,
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Eq, Clone, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum PathOptionsUpdate {
	OverlayModeType(PathOverlayMode),
	PointEditingMode { enabled: bool },
	SegmentEditingMode { enabled: bool },
	PivotGizmoType(PivotGizmoType),
	SetPivotGizmoEnabled(bool),
	TogglePivotPinned,
}

impl ToolMetadata for PathTool {
	fn icon_name(&self) -> String {
		"VectorPathTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Path Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Edits the anchor points, handles, and segments of vector paths. Drag points or handles to reshape a path, drag a segment to bend it, or click a segment to insert a point on it.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Path
	}
}

impl ToolEditTarget for PathTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::path()
	}
}

impl ToolGuideGrabbing for PathTool {}

impl ToolContextMenu for PathTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, PathToolFsmState::Ready)
	}

	fn context_menu_sections(&mut self, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) -> MenuListEntrySections {
		let ToolActionMessageContext { document, input, shape_editor, .. } = context;
		let position = input.mouse.position;
		let PathEditingMode {
			point_editing_mode,
			segment_editing_mode,
		} = self.options.path_editing_mode;

		// Like a click, a right-click on a point or segment outside the selection selects it alone, so the menu acts on what was clicked.
		// Also like a click, anchors are left out unless points are being edited, and segments unless segments are.
		let nearest_point = shape_editor
			.find_nearest_visible_point_indices(
				&document.network_interface,
				position,
				SELECTION_THRESHOLD,
				self.options.path_overlay_mode,
				self.tool_data.frontier_handles_info.as_ref(),
			)
			.filter(|(_, point)| point_editing_mode || point.as_anchor().is_none());
		if let Some((layer, point)) = nearest_point {
			let selected = shape_editor.selected_shape_state.get(&layer).is_some_and(|state| state.is_point_selected(point));
			if !selected {
				shape_editor.deselect_all_points();
				shape_editor.deselect_all_segments();
				shape_editor.select_point_by_layer_and_id(point, layer);
				responses.add(PathToolMessage::SelectedPointUpdated);
				responses.add(OverlaysMessage::Draw);
			}
		} else if segment_editing_mode && let Some(segment) = shape_editor.upper_closest_segment(&document.network_interface, position, SEGMENT_INSERTION_DISTANCE) {
			let (layer, segment) = (segment.layer(), segment.segment());
			let selected = shape_editor.selected_shape_state.get(&layer).is_some_and(|state| state.is_segment_selected(segment));
			if !selected {
				shape_editor.deselect_all_points();
				shape_editor.deselect_all_segments();
				if let Some(state) = shape_editor.selected_shape_state.get_mut(&layer) {
					state.select_segment(segment);
				}
				responses.add(PathToolMessage::SelectedPointUpdated);
				responses.add(OverlaysMessage::Draw);
			}
		}

		let has_selected_points = shape_editor.selected_points().next().is_some();
		let has_selection = has_selected_points || shape_editor.selected_segments().next().is_some();
		let selected_anchor_count = shape_editor.selected_points().filter(|point| point.as_anchor().is_some()).count();
		let has_selected_anchors = selected_anchor_count > 0;
		let can_reverse = shape_editor.can_reverse_path_flows(&document.network_interface);

		vec![
			vec![
				MenuListEntry::new("Make Smooth")
					.label("Make Smooth")
					.tooltip_description("Keep both handles of the selected anchors unbent, each 180° apart.")
					.on_commit(|_| PathToolMessage::ManipulatorMakeHandlesSmooth.into())
					.disabled(!has_selected_points),
				MenuListEntry::new("Make Sharp")
					.label("Make Sharp")
					.tooltip_description("Let the handles of the selected anchors bend apart.")
					.on_commit(|_| PathToolMessage::ManipulatorMakeHandlesSharp.into())
					.disabled(!has_selected_points),
				MenuListEntry::new("Retract Handles")
					.label("Retract Handles")
					.tooltip_description("Pull the handles of the selected anchors and segments, and any selected handles, back onto their anchors, as double-clicking a curved anchor does.")
					.on_commit(|_| PathToolMessage::RetractHandles.into())
					.disabled(!has_selection),
				MenuListEntry::new("Spread Handles")
					.label("Spread Handles")
					.tooltip_description("Pull the handles of the selected anchors out of them into a smooth curve, as double-clicking a sharp anchor does.")
					.on_commit(|_| PathToolMessage::SpreadHandles.into())
					.disabled(!has_selected_anchors),
			],
			vec![
				MenuListEntry::new("Join")
					.label("Join Endpoints")
					.tooltip_description("Connect the two selected endpoints with a segment, closing a path or joining two.")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::ClosePath))
					.on_commit(|_| PathToolMessage::ClosePath.into())
					.disabled(selected_anchor_count != 2),
				MenuListEntry::new("Break Path")
					.label("Break Path")
					.tooltip_description("Split the path at the selected anchors.")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::BreakPath))
					.on_commit(|_| PathToolMessage::BreakPath.into())
					.disabled(!has_selected_anchors),
				MenuListEntry::new("Delete and Break Path")
					.label("Delete and Break Path")
					.tooltip_description("Remove the selected anchors along with the segments that reach them, leaving a gap.")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::DeleteAndBreakPath))
					.on_commit(|_| PathToolMessage::DeleteAndBreakPath.into())
					.disabled(!has_selected_anchors),
				MenuListEntry::new("Delete")
					.label("Delete")
					.icon("Trash")
					.tooltip_description("Remove the selected anchors and segments, bridging the gaps they leave.")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::Delete))
					.on_commit(|_| PathToolMessage::Delete.into())
					.disabled(!has_selection),
			],
			vec![
				MenuListEntry::new("Reverse Path Flow")
					.label("Reverse Path Flow")
					.tooltip_description("Turn around each path flow holding the selection, so it runs from its other end.")
					.on_commit(|_| PathToolMessage::ReversePathFlows.into())
					.disabled(!can_reverse),
			],
			vec![
				MenuListEntry::new("Select All")
					.label("Select All")
					.icon("SelectAll")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::SelectAll))
					.on_commit(|_| PathToolMessage::SelectAll.into()),
				MenuListEntry::new("Deselect All")
					.label("Deselect All")
					.icon("DeselectAll")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::DeselectAllSelected))
					.on_commit(|_| PathToolMessage::DeselectAllSelected.into())
					.disabled(!has_selection),
				MenuListEntry::new("Grow Selection")
					.label("Grow Selection")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::GrowSelection))
					.on_commit(|_| PathToolMessage::GrowSelection.into())
					.disabled(!has_selection),
				MenuListEntry::new("Shrink Selection")
					.label("Shrink Selection")
					.tooltip_shortcut(action_shortcut!(PathToolMessageDiscriminant::ShrinkSelection))
					.on_commit(|_| PathToolMessage::ShrinkSelection.into())
					.disabled(!has_selection),
			],
		]
	}

	fn context_menu_layer_sections(&self) -> LayerSections {
		// The clipboard entries act on the selected points while the Path tool is active
		LayerSections::Clipboard
	}
}

impl LayoutHolder for PathTool {
	fn layout(&self) -> Layout {
		let coordinates = self.tool_data.selection_status.as_one().as_ref().map(|point| point.coordinates);
		let (x, y) = coordinates.map(|point| (Some(point.x), Some(point.y))).unwrap_or((None, None));

		let selection_status = &self.tool_data.selection_status;
		let handle_smoothness = selection_status.handle_smoothness();

		let x_location = NumberInput::new(x)
			.unit(" px")
			.label("X")
			.tooltip_label("Point X")
			.tooltip_description("Horizontal position of the selected anchor or handle in document coordinates. Available when exactly one point is selected.")
			.sizing(WidgetSizing::default().min_width(80))
			.disabled(x.is_none())
			.min(-((1_u64 << f64::MANTISSA_DIGITS) as f64))
			.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
			.on_update(move |number_input: &NumberInput| {
				if let Some(new_x) = number_input.value.or(x) {
					PathToolMessage::SelectedPointXChanged { new_x }.into()
				} else {
					Message::NoOp
				}
			})
			.widget_instance();

		let y_location = NumberInput::new(y)
			.unit(" px")
			.label("Y")
			.tooltip_label("Point Y")
			.tooltip_description("Vertical position of the selected anchor or handle in document coordinates. Available when exactly one point is selected.")
			.sizing(WidgetSizing::default().min_width(80))
			.disabled(y.is_none())
			.min(-((1_u64 << f64::MANTISSA_DIGITS) as f64))
			.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
			.on_update(move |number_input: &NumberInput| {
				if let Some(new_y) = number_input.value.or(y) {
					PathToolMessage::SelectedPointYChanged { new_y }.into()
				} else {
					Message::NoOp
				}
			})
			.widget_instance();

		let related_seperator = Separator::new(SeparatorStyle::Related).widget_instance();
		let unrelated_seperator = Separator::new(SeparatorStyle::Unrelated).widget_instance();

		let smooth_handles_description = "Keep both handles unbent, each 180° apart, when moving either.";
		let smooth_handles_state = handle_smoothness
			.map(|smoothness| smoothness != HandleSmoothness::Sharp)
			// TODO: Remove `unwrap_or_default` once checkboxes are capable of displaying a mixed state
			.unwrap_or_default();
		let checkbox_id = CheckboxId::new();
		let smooth_handles_checkbox = CheckboxInput::new(smooth_handles_state)
			.disabled(!self.tool_data.can_toggle_smoothness)
			.on_update(|&CheckboxInput { checked, .. }| {
				if checked {
					PathToolMessage::ManipulatorMakeHandlesSmooth.into()
				} else {
					PathToolMessage::ManipulatorMakeHandlesSharp.into()
				}
			})
			.tooltip_label("Smooth Handles")
			.tooltip_description(smooth_handles_description)
			.for_label(checkbox_id)
			.widget_instance();
		let smooth_handles_label = TextLabel::new("Smooth Handles")
			.disabled(!self.tool_data.can_toggle_smoothness)
			.tooltip_label("Smooth Handles")
			.tooltip_description(smooth_handles_description)
			.for_checkbox(checkbox_id)
			.widget_instance();

		let point_editing_mode = CheckboxInput::new(self.options.path_editing_mode.point_editing_mode)
			// TODO(Keavon): Replace with a real icon
			.icon("Dot")
			.tooltip_label("Point Editing Mode")
			.tooltip_description("To multi-select modes, perform the shortcut shown.")
			.tooltip_shortcut(action_shortcut_manual!(Key::Shift, Key::MouseLeft))
			.on_update(|_| PathToolMessage::TogglePointEditing.into())
			.widget_instance();
		let segment_editing_mode = CheckboxInput::new(self.options.path_editing_mode.segment_editing_mode)
			// TODO(Keavon): Replace with a real icon
			.icon("Remove")
			.tooltip_label("Segment Editing Mode")
			.tooltip_description("To multi-select modes, perform the shortcut shown.")
			.tooltip_shortcut(action_shortcut_manual!(Key::Shift, Key::MouseLeft))
			.on_update(|_| PathToolMessage::ToggleSegmentEditing.into())
			.widget_instance();

		let path_overlay_mode_widget = RadioInput::new(vec![
			RadioEntryData::new("all")
				.icon("HandleVisibilityAll")
				.tooltip_label("Show All Handles")
				.tooltip_description("Show all handles regardless of selection.")
				.on_update(move |_| {
					PathToolMessage::UpdateOptions {
						options: PathOptionsUpdate::OverlayModeType(PathOverlayMode::AllHandles),
					}
					.into()
				}),
			RadioEntryData::new("selected")
				.icon("HandleVisibilitySelected")
				.tooltip_label("Show Connected Handles")
				.tooltip_description("Show only handles of the segments connected to selected points.")
				.on_update(move |_| {
					PathToolMessage::UpdateOptions {
						options: PathOptionsUpdate::OverlayModeType(PathOverlayMode::SelectedPointHandles),
					}
					.into()
				}),
			RadioEntryData::new("frontier")
				.icon("HandleVisibilityFrontier")
				.tooltip_label("Show Frontier Handles")
				.tooltip_description("Show only handles at the frontiers of the segments connected to selected points.")
				.on_update(move |_| {
					PathToolMessage::UpdateOptions {
						options: PathOptionsUpdate::OverlayModeType(PathOverlayMode::FrontierHandles),
					}
					.into()
				}),
		])
		.selected_index(Some(self.options.path_overlay_mode as u32))
		.widget_instance();

		// Works only if a single layer is selected and its type is Vector
		let path_node_button = TextButton::new("Make Path Editable")
			.icon("Path")
			.tooltip_label("Make Path Editable")
			.tooltip_description(
				"Enables the Pen and Path tools to directly edit layer geometry resulting from nondestructive operations. This inserts a 'Path' node as the last operation of the selected layer.",
			)
			.on_update(|_| NodeGraphMessage::AddPathNode.into())
			.disabled(!self.tool_data.make_path_editable_is_allowed)
			.widget_instance();

		let [_checkbox, _dropdown] = {
			let pivot_gizmo_type_widget = pivot_gizmo_type_widget(self.tool_data.pivot_gizmo.state, PivotToolSource::Path);
			[pivot_gizmo_type_widget[0].clone(), pivot_gizmo_type_widget[2].clone()]
		};

		let has_something = !self.tool_data.selection_before_retract_or_spread.is_empty();
		let _pivot_reference = pivot_reference_point_widget(
			has_something || !self.tool_data.pivot_gizmo.state.is_pivot(),
			self.tool_data.pivot_gizmo.pivot.to_pivot_position(),
			PivotToolSource::Path,
		);

		let _pin_pivot = pin_pivot_widget(self.tool_data.pivot_gizmo.pin_active(), false, PivotToolSource::Path);

		Layout(vec![LayoutGroup::row(vec![
			x_location,
			related_seperator.clone(),
			y_location,
			unrelated_seperator.clone(),
			smooth_handles_checkbox,
			related_seperator.clone(),
			smooth_handles_label,
			unrelated_seperator.clone(),
			point_editing_mode,
			related_seperator.clone(),
			segment_editing_mode,
			unrelated_seperator.clone(),
			path_overlay_mode_widget,
			unrelated_seperator.clone(),
			path_node_button,
			// checkbox.clone(),
			// related_seperator.clone(),
			// dropdown.clone(),
			// unrelated_seperator,
			// pivot_reference,
			// related_seperator.clone(),
			// pin_pivot,
		])])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for PathTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		let updating_point = message == ToolMessage::Path(PathToolMessage::SelectedPointUpdated);

		match message {
			ToolMessage::Path(PathToolMessage::UpdateOptions { options }) => match options {
				PathOptionsUpdate::OverlayModeType(overlay_mode_type) => {
					self.options.path_overlay_mode = overlay_mode_type;
					responses.add(OverlaysMessage::Draw);
				}
				PathOptionsUpdate::PointEditingMode { enabled } => {
					self.options.path_editing_mode.point_editing_mode = enabled;
					responses.add(OverlaysMessage::Draw);
				}
				PathOptionsUpdate::SegmentEditingMode { enabled } => {
					self.options.path_editing_mode.segment_editing_mode = enabled;
					responses.add(OverlaysMessage::Draw);
				}
				PathOptionsUpdate::PivotGizmoType(gizmo_type) => {
					if !self.tool_data.pivot_gizmo.state.enabled {
						self.tool_data.pivot_gizmo.state.gizmo_type = gizmo_type;
						responses.add(ToolMessage::UpdateHints);
						let pivot_gizmo = self.tool_data.pivot_gizmo();
						responses.add(TransformLayerMessage::SetPivotGizmo { pivot_gizmo });
						responses.add(NodeGraphMessage::RunDocumentGraph);
						self.send_layout(responses, LayoutTarget::ToolOptions);
					}
				}
				PathOptionsUpdate::SetPivotGizmoEnabled(enabled) => {
					self.tool_data.pivot_gizmo.state.enabled = enabled;
					responses.add(ToolMessage::UpdateHints);
					responses.add(NodeGraphMessage::RunDocumentGraph);
					self.send_layout(responses, LayoutTarget::ToolOptions);
				}

				PathOptionsUpdate::TogglePivotPinned => {
					self.tool_data.pivot_gizmo.pivot.pinned = !self.tool_data.pivot_gizmo.pivot.pinned;
					responses.add(ToolMessage::UpdateHints);
					responses.add(NodeGraphMessage::RunDocumentGraph);
					self.send_layout(responses, LayoutTarget::ToolOptions);
				}
			},
			ToolMessage::Path(PathToolMessage::SwapSelectedHandles) => {
				// Holding Tab swaps once, not again with each repeat of the held key
				if !context.input.key_repeat && context.shape_editor.handle_with_pair_selected(&context.document.network_interface) {
					context.shape_editor.alternate_selected_handles(&context.document.network_interface);
					responses.add(PathToolMessage::SelectedPointUpdated);
					responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::None });
					responses.add(OverlaysMessage::Draw);
				}
			}
			_ => {
				let was_dragging = matches!(self.fsm_state, PathToolFsmState::Dragging(_));
				self.fsm_state.process_event(message, &mut self.tool_data, context, &self.options, responses, true);

				// However a drag ends, its snapping gesture ends with it
				if was_dragging && !matches!(self.fsm_state, PathToolFsmState::Dragging(_)) {
					self.tool_data.end_snapping_gesture(context.snap_session, responses);
				}
			}
		}

		if updating_point {
			self.send_layout(responses, LayoutTarget::ToolOptions);
		}
	}

	// Different actions depending on state may be wanted:
	fn actions(&self) -> ActionList {
		match self.fsm_state {
			PathToolFsmState::Ready => actions!(PathToolMessageDiscriminant;
				DoubleClick,
				MouseDown,
				Delete,
				NudgeSelectedPoints,
				Enter,
				SelectAll,
				DeselectAllSelected,
				GrowSelection,
				ShrinkSelection,
				BreakPath,
				DeleteAndBreakPath,
				ClosePath,
				PointerMove,
				StartSlidingPoint,
				Copy,
				Cut,
				DeleteSelected,
				Paste,
				Duplicate,
				TogglePointEditing,
				ToggleSegmentEditing,
				Escape
			),
			PathToolFsmState::Dragging(_) => actions!(PathToolMessageDiscriminant;
				Escape,
				RightClick,
				DoubleClick,
				DragStop,
				PointerMove,
				Delete,
				BreakPath,
				DeleteAndBreakPath,
				SwapSelectedHandles,
				StartSlidingPoint,
				Copy,
				Cut,
				DeleteSelected,
				Paste,
				Duplicate,
				TogglePointEditing,
				ToggleSegmentEditing
			),
			PathToolFsmState::Drawing { .. } => actions!(PathToolMessageDiscriminant;
				DoubleClick,
				DragStop,
				PointerMove,
				Delete,
				Enter,
				BreakPath,
				DeleteAndBreakPath,
				Escape,
				RightClick,
				StartSlidingPoint,
				TogglePointEditing,
				ToggleSegmentEditing
			),
			PathToolFsmState::SlidingPoint => actions!(PathToolMessageDiscriminant;
				PointerMove,
				DragStop,
				Escape,
				RightClick
			),
		}
	}
}

impl ToolTransition for PathTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(PathToolMessage::Abort.into()),
			selection_changed: Some(PathToolMessage::SelectionChanged.into()),
			overlay_provider: Some(|context| PathToolMessage::Overlays { context }.into()),
			..Default::default()
		}
	}
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DraggingState {
	point_select_state: PointSelectState,
	handle_smoothness: Option<HandleSmoothness>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum PointSelectState {
	HandleWithPair,
	#[default]
	HandleNoPair,
	Anchor,
}

#[derive(Clone, Copy)]
pub struct SlidingSegmentData {
	segment_id: SegmentId,
	bezier: PathSeg,
	start: PointId,
}

#[derive(Clone, Copy)]
pub struct SlidingPointInfo {
	anchor: PointId,
	layer: LayerNodeIdentifier,
	connected_segments: [SlidingSegmentData; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PathToolFsmState {
	#[default]
	Ready,
	Dragging(DraggingState),
	Drawing {
		selection_shape: SelectionShapeType,
	},
	SlidingPoint,
}

/// The most selected points that snap while being dragged together, counting the one under the pointer.
pub const MAX_SNAPPING_POINTS: usize = 16;

/// The selected points being dragged, which slide together by however far the pointer asks from where the drag began.
#[derive(Clone, Debug, Default)]
struct Slide {
	/// Where the point under the pointer was when the drag began, in document space.
	start: DVec2,
	/// The point under the pointer and the selected points nearest it, each from where it began in document space.
	features: Vec<FeatureMap>,
	/// The unselected anchor that the point under the pointer joins back to with a straight segment.
	previous: Option<DVec2>,
}

/// A sharp pair of handles that holding Alt joins while it's held, and where the opposite handle goes back to once Alt is let go.
#[derive(Clone, Copy, Debug)]
struct TemporarilySymmetricHandles {
	layer: LayerNodeIdentifier,
	handles: [HandleId; 2],
	opposite: HandleId,
	/// The opposite handle's offset from its anchor, in layer space.
	opposite_offset: DVec2,
}

#[derive(Default)]
struct PathToolData {
	lasso_polygon: Vec<DVec2>,
	selection_mode: Option<SelectionMode>,
	drag_start_pos: DVec2,
	previous_mouse_position: DVec2,
	/// Tapping the key breaks or smooths the handles, and holding it as the pointer moves makes them symmetric.
	smoothness_tap_or_hold: TapOrHold,
	/// Holding the key as the pointer moves drags the anchors along with their handles, while tapping it is left to snapping.
	anchor_tap_or_hold: TapOrHold,
	opposing_handle_lengths: Option<OpposingHandleLengths>,
	temporarily_symmetric: Option<TemporarilySymmetricHandles>,
	/// Describes information about the selected point(s), if any, across one or multiple shapes and manipulator point types (anchor or handle).
	/// The available information varies depending on whether `None`, `One`, or `Multiple` points are currently selected.
	/// NOTE: It must be updated using `update_selection_status` to ensure `can_toggle_smoothness` stays synchronized with the current selection.
	selection_status: SelectionStatus,
	/// Whether the current selection's handles can be toggled between smooth and sharp.
	can_toggle_smoothness: bool,
	segment: Option<ClosestSegment>,
	slide: Option<Slide>,
	double_click_handled: bool,
	delete_segment_pressed: bool,
	segment_editing_modifier: bool,
	multiple_toggle_pressed: bool,
	auto_panning: AutoPanning,
	saved_points_before_anchor_select_toggle: HashMap<LayerNodeIdentifier, Vec<ManipulatorPointId>>,
	select_anchor_toggled: bool,
	saved_selection_before_handle_drag: HashMap<LayerNodeIdentifier, (HashSet<ManipulatorPointId>, HashSet<SegmentId>)>,
	handle_drag_toggle: bool,
	selection_before_retract_or_spread: HashMap<LayerNodeIdentifier, Vec<ManipulatorPointId>>,
	last_click_time: u64,
	dragging_state: DraggingState,
	angle: f64,
	pivot_gizmo: PivotGizmo,
	ordered_points: Vec<ManipulatorPointId>,
	opposite_handle_position: Option<DVec2>,
	last_clicked_point_was_selected: bool,
	last_clicked_segment_was_selected: bool,
	snapping_axis: Option<Axis>,
	alt_clicked_on_anchor: bool,
	alt_dragging_from_anchor: bool,
	angle_locked: bool,
	temporary_smooth_handles: bool,
	molding_info: Option<(DVec2, DVec2)>,
	molding_segment: bool,
	/// The handles across the molded segment's two ends from its own, as they were before molding.
	molding_partners: [Option<MoldingPartner>; 2],
	/// Whether taps of Alt have joined both of the molded segment's ends to those partners or broken both from them, rather than leaving each as it began.
	molding_joined: Option<bool>,
	frontier_handles_info: Option<HashMap<LayerNodeIdentifier, HashMap<SegmentId, Vec<PointId>>>>,
	adjacent_anchor_offset: Option<DVec2>,
	sliding_point_info: Option<SlidingPointInfo>,
	started_drawing_from_inside: bool,
	first_selected_with_single_click: bool,
	/// The nodes selected before entering box/lasso selection changed the selection, restored if aborted.
	selection_before_drawing: Option<Vec<NodeId>>,
	stored_selection: Option<HashMap<LayerNodeIdentifier, SelectedLayerState>>,
	last_drill_through_click_position: Option<DVec2>,
	drill_through_cycle_index: usize,
	drill_through_cycle_count: usize,
	hovered_layers: Vec<LayerNodeIdentifier>,
	/// Snapshot of each selected layer's outline geometry at drag start, drawn in gray as a "before" reference.
	/// The `bool` flags whether the snapshot came from `path_aware_outline_targets`, in which case the draw
	/// site uses `transform_to_viewport_if_feeds` to match the Path tool's coordinate space.
	ghost_outline: Vec<(Vec<ClickTargetType>, LayerNodeIdentifier, bool)>,
	make_path_editable_is_allowed: bool,
}

impl PathToolData {
	fn abort_drawing(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		if let Some(mut nodes) = self.selection_before_drawing.take() {
			let network = document.network_interface.document_network();
			nodes.retain(|node_id| network.nodes.contains_key(node_id));
			responses.add(NodeGraphMessage::SelectedNodesSet { nodes });
			self.first_selected_with_single_click = false;
			self.last_drill_through_click_position = None;
		}
		self.started_drawing_from_inside = false;
		self.lasso_polygon.clear();
		responses.add(OverlaysMessage::Draw);
	}

	fn save_points_before_anchor_toggle(&mut self, points: HashMap<LayerNodeIdentifier, Vec<ManipulatorPointId>>) -> PathToolFsmState {
		self.saved_points_before_anchor_select_toggle = points;
		PathToolFsmState::Dragging(self.dragging_state)
	}

	pub fn selection_quad(&self, metadata: &DocumentMetadata) -> Quad {
		let bbox = self.selection_box(metadata);
		Quad::from_box(bbox)
	}

	pub fn calculate_selection_mode_from_direction(&mut self, metadata: &DocumentMetadata) -> SelectionMode {
		let bbox = self.selection_box(metadata);
		let above_threshold = bbox[1].distance_squared(bbox[0]) > DRAG_DIRECTION_MODE_DETERMINATION_THRESHOLD.powi(2);

		if self.selection_mode.is_none() && above_threshold {
			let mode = if bbox[1].x < bbox[0].x {
				SelectionMode::Touched
			} else {
				// This also covers the case where they're equal: the area is zero, so we use `Enclosed` to ensure the selection ends up empty, as nothing will be enclosed by an empty area
				SelectionMode::Enclosed
			};
			self.selection_mode = Some(mode);
		}

		self.selection_mode.unwrap_or(SelectionMode::Touched)
	}

	/// The viewport-space rectangle spanned by the drag so far, which has zero size until the pointer moves.
	pub fn selection_box(&self, metadata: &DocumentMetadata) -> [DVec2; 2] {
		let previous_mouse = metadata.document_to_viewport.transform_point2(self.previous_mouse_position);
		[self.drag_start_pos, previous_mouse]
	}

	fn update_selection_status(&mut self, shape_editor: &mut ShapeState, document: &DocumentMessageHandler) {
		let selection_status = get_selection_status(&document.network_interface, shape_editor);

		self.can_toggle_smoothness = match &selection_status {
			SelectionStatus::None => false,
			SelectionStatus::One(single_selected_point) => {
				let vector = document.network_interface.compute_modified_vector(single_selected_point.layer).unwrap();
				if vector.handle_pair_of(single_selected_point.id).is_some() {
					let anchor = vector.anchor_of(single_selected_point.id).expect("Cannot find connected anchor");
					vector.all_connected(anchor).count() <= 2
				} else {
					false
				}
			}
			SelectionStatus::Multiple(_) => true,
		};
		self.selection_status = selection_status;
	}

	fn remove_saved_points(&mut self) {
		self.saved_points_before_anchor_select_toggle.clear();
	}

	/// Forgets any segment mold, once the drag that began it is over.
	fn end_molding(&mut self) {
		self.molding_info = None;
		self.molding_segment = false;
		self.molding_partners = Default::default();
		self.molding_joined = None;
	}

	fn reset_drill_through_cycle(&mut self) {
		self.last_drill_through_click_position = None;
		self.drill_through_cycle_index = 0;
	}

	fn next_drill_through_cycle(&mut self, position: DVec2) -> usize {
		if self.last_drill_through_click_position.is_none_or(|last_pos| last_pos.distance(position) > DRILL_THROUGH_THRESHOLD) {
			// New position, reset cycle
			self.drill_through_cycle_index = 0;
		} else {
			// Same position, advance cycle
			self.drill_through_cycle_index = (self.drill_through_cycle_index + 1) % self.drill_through_cycle_count.max(1);
		}
		self.last_drill_through_click_position = Some(position);
		self.drill_through_cycle_index
	}

	fn peek_drill_through_index(&self) -> usize {
		if self.drill_through_cycle_count == 0 {
			0
		} else {
			(self.drill_through_cycle_index + 1) % self.drill_through_cycle_count.max(1)
		}
	}

	fn has_drill_through_mouse_moved(&self, position: DVec2) -> bool {
		self.last_drill_through_click_position.is_none_or(|last_pos| last_pos.distance(position) > DRILL_THROUGH_THRESHOLD)
	}

	fn set_ghost_outline(&mut self, shape_editor: &ShapeState, document: &DocumentMessageHandler) {
		self.ghost_outline.clear();
		for &layer in shape_editor.selected_shape_state.keys() {
			// Mirror the Path tool's view (e.g. pre-solidified centerline) when an upstream Path node exists,
			// otherwise fall back to the layer's recorded outline geometry
			let (outline, path_aware) = if let Some(targets) = document.network_interface.path_aware_outline_targets(layer) {
				(targets, true)
			} else {
				(document.metadata().layer_with_free_points_outline(layer).collect(), false)
			};

			self.ghost_outline.push((outline, layer, path_aware));
		}
	}

	// TODO: This function is for basic point select mode. We definitely need to make a new one for the segment select mode.
	#[allow(clippy::too_many_arguments)]
	fn mouse_down(
		&mut self,
		shape_editor: &mut ShapeState,
		snap_session: &mut SnapSession,
		view: SnapView,
		viewport: &ViewportMessageHandler,
		responses: &mut VecDeque<Message>,
		extend_selection: bool,
		lasso_select: bool,
		handle_drag_from_anchor: bool,
		drag_zero_handle: bool,
		segment_editing_modifier: bool,
		path_overlay_mode: PathOverlayMode,
		segment_editing_mode: bool,
		point_editing_mode: bool,
	) -> PathToolFsmState {
		let SnapView { document, input, .. } = view;

		self.double_click_handled = false;
		self.opposing_handle_lengths = None;
		self.temporarily_symmetric = None;

		self.drag_start_pos = input.mouse.position;

		if input.time - self.last_click_time > DOUBLE_CLICK_MILLISECONDS {
			self.selection_before_retract_or_spread.clear();
			self.stored_selection = None;
		}

		self.last_click_time = input.time;

		let mut old_selection = HashMap::new();

		for (layer, state) in &shape_editor.selected_shape_state {
			let selected_points = state.selected_points().collect::<HashSet<_>>();
			let selected_segments = state.selected_segments().collect::<HashSet<_>>();
			old_selection.insert(*layer, (selected_points, selected_segments));
		}

		// Check if the point is already selected; if not, select the first point within the threshold (in pixels)
		// Don't select the points which are not shown currently in PathOverlayMode
		if let Some((already_selected, mut selection_info)) = shape_editor.get_point_selection_state(
			&document.network_interface,
			input.mouse.position,
			SELECTION_THRESHOLD,
			path_overlay_mode,
			self.frontier_handles_info.as_ref(),
			point_editing_mode,
		) {
			responses.add(DocumentMessage::StartTransaction);

			self.set_ghost_outline(shape_editor, document);

			self.last_clicked_point_was_selected = already_selected;

			// If the point is already selected and shift (`extend_selection`) is used, keep the selection unchanged.
			// Otherwise, select the first point within the threshold.
			if !(already_selected && extend_selection)
				&& let Some(updated_selection_info) = shape_editor.change_point_selection(
					&document.network_interface,
					input.mouse.position,
					SELECTION_THRESHOLD,
					extend_selection,
					path_overlay_mode,
					self.frontier_handles_info.as_ref(),
				) {
				selection_info = updated_selection_info;
			}

			if let Some(selected_points) = selection_info {
				self.drag_start_pos = input.mouse.position;

				// If selected points contain only handles and there was some selection before, then it is stored and becomes restored upon release
				let mut dragging_only_handles = true;
				for point in &selected_points.points {
					if matches!(point.point_id, ManipulatorPointId::Anchor(_)) {
						dragging_only_handles = false;
						break;
					}
				}
				if dragging_only_handles && !self.handle_drag_toggle && !old_selection.is_empty() {
					self.saved_selection_before_handle_drag = old_selection;
				}

				// Alt held at drag start on a handle breaks it from its partner, rather than holding the pair symmetric as Alt held during the drag would
				if handle_drag_from_anchor && dragging_only_handles {
					shape_editor.break_selected_smooth_handles(&document.network_interface, responses);
					self.smoothness_tap_or_hold.spend();
				}

				// Alt held at drag start on an anchor retracts its handles, unless it's a lone anchor with none to retract
				if handle_drag_from_anchor
					&& let Some((layer, point)) = shape_editor.find_nearest_point_indices(&document.network_interface, input.mouse.position, SELECTION_THRESHOLD)
					&& let (Some(point_id), Some(vector)) = (point.as_anchor(), document.network_interface.compute_modified_vector(layer))
					&& let Some(first_handle) = vector.all_connected(point_id).next()
				{
					self.alt_clicked_on_anchor = true;
					let smooth_pairs = vector.smooth_pairs();
					for handle in vector.all_connected(point_id) {
						let modification_type = handle.set_relative_position(DVec2::ZERO);
						responses.add(GraphOperationMessage::Vector { layer, modification_type });
						for &handles in &smooth_pairs {
							if handles.contains(&handle) {
								let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
								responses.add(GraphOperationMessage::Vector { layer, modification_type });
							}
						}
					}

					shape_editor.deselect_all_points();
					shape_editor.select_point_by_layer_and_id(first_handle.to_manipulator_point(), layer);
					responses.add(PathToolMessage::SelectedPointUpdated);
				}

				if let Some((Some(point), Some(vector), layer)) = shape_editor
					.find_nearest_point_indices(&document.network_interface, input.mouse.position, SELECTION_THRESHOLD)
					.map(|(layer, point)| (point.as_anchor(), document.network_interface.compute_modified_vector(layer), layer))
				{
					let handles = vector
						.all_connected(point)
						.filter(|handle| vector.handle_length(*handle) < 1e-6)
						.map(|handle| handle.to_manipulator_point())
						.collect::<Vec<_>>();
					let endpoint = vector.anchor_endpoints().any(|anchor| point == anchor);

					if drag_zero_handle && (handles.len() == 1 && !endpoint) {
						shape_editor.deselect_all_points();
						shape_editor.select_points_by_layer_and_id(&HashMap::from([(layer, handles)]));
						shape_editor.convert_selected_manipulators_to_smooth_handles(responses, document);
					}
				}

				self.start_dragging_point(selected_points, snap_session, view, shape_editor);
				responses.add(OverlaysMessage::Draw);
			}
			PathToolFsmState::Dragging(self.dragging_state)
		}
		// We didn't find a point nearby, so we will see if there is a segment to select or insert a point on, within the distance hovering highlights it
		else if let Some(segment) = shape_editor.upper_closest_segment(&document.network_interface, input.mouse.position, SEGMENT_INSERTION_DISTANCE) {
			responses.add(DocumentMessage::StartTransaction);

			self.set_ghost_outline(shape_editor, document);

			if segment_editing_mode && !segment_editing_modifier {
				let layer = segment.layer();
				let segment_id = segment.segment();
				let already_selected = shape_editor.selected_shape_state.get(&layer).is_some_and(|state| state.is_segment_selected(segment_id));
				self.last_clicked_segment_was_selected = already_selected;

				if !(already_selected && extend_selection) {
					let retain_existing_selection = extend_selection || already_selected;
					if !retain_existing_selection {
						shape_editor.deselect_all_segments();
						shape_editor.deselect_all_points();
					}

					// Add to selected segments
					if let Some(selected_shape_state) = shape_editor.selected_shape_state.get_mut(&layer) {
						selected_shape_state.select_segment(segment_id);
					}

					// TODO: If the segment connected to one of the endpoints is also selected then select that point
				}

				self.drag_start_pos = input.mouse.position;
				let viewport_to_document = document.metadata().document_to_viewport.inverse();
				self.previous_mouse_position = viewport_to_document.transform_point2(input.mouse.position);

				// Dragged segments slide unsnapped
				self.slide = Some(Slide {
					start: self.previous_mouse_position,
					..Default::default()
				});

				responses.add(OverlaysMessage::Draw);
				PathToolFsmState::Dragging(self.dragging_state)
			} else {
				let points = pathseg_points(segment.pathseg());

				let [pos1, pos2] = match (points.p1, points.p2) {
					(Some(p1), Some(p2)) => [p1, p2],
					(Some(p1), None) | (None, Some(p1)) => [p1, points.p3],
					(None, None) => [points.p0 + (points.p3 - points.p0) / 3., points.p3 + (points.p0 - points.p3) / 3.],
				};
				self.molding_info = Some((pos1, pos2));
				self.molding_partners = segment.molding_partners(document);
				self.molding_joined = None;
				PathToolFsmState::Dragging(self.dragging_state)
			}
		}
		// If no other layers are selected and this is a single-click, then also select the layer (exception)
		else if let Some(layer) = document.click(input, viewport) {
			if shape_editor.selected_shape_state.is_empty() {
				self.selection_before_drawing = Some(document.network_interface.selected_nodes().selected_nodes().copied().collect());
				self.first_selected_with_single_click = true;
				// This ensures we don't need to double click a second time to get the drill through to work
				self.last_drill_through_click_position = Some(input.mouse.position);
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });
			} else {
				self.selection_before_drawing = None;
			}

			self.started_drawing_from_inside = true;

			self.drag_start_pos = input.mouse.position;
			self.previous_mouse_position = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);

			let selection_shape = if lasso_select { SelectionShapeType::Lasso } else { SelectionShapeType::Box };
			PathToolFsmState::Drawing { selection_shape }
		}
		// Start drawing
		else {
			self.selection_before_drawing = None;
			self.drag_start_pos = input.mouse.position;
			self.previous_mouse_position = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);

			let selection_shape = if lasso_select { SelectionShapeType::Lasso } else { SelectionShapeType::Box };
			PathToolFsmState::Drawing { selection_shape }
		}
	}

	fn start_dragging_point(&mut self, selected_points: SelectedPointsInfo, snap_session: &mut SnapSession, view: SnapView, shape_editor: &ShapeState) {
		let document = view.document;

		// The drag snaps to none of the selected points, nor to the segments that end at their anchors
		let mut moving = Moving::default();
		for (&layer, state) in &shape_editor.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
			if state.selected_points_count() > 0 {
				moving.edited.push(layer);
			}

			for point in state.selected_points() {
				let Some(anchor) = vector.anchor_of(point) else { continue };
				moving.anchors.push((layer, anchor));
				let Some([handle1, handle2]) = vector.handle_pair_of(point) else { continue };
				let Some(handle) = point.as_handle() else { continue };
				// Check which handle is selected and which is opposite
				let opposite = if handle == handle1 { handle2 } else { handle1 };

				self.opposite_handle_position = if self.opposite_handle_position.is_none() {
					vector.position_of(opposite.to_manipulator_point())
				} else {
					self.opposite_handle_position
				};
			}
		}

		let viewport_to_document = document.metadata().document_to_viewport.inverse();
		self.previous_mouse_position = viewport_to_document.transform_point2(view.input.mouse.position - selected_points.offset);
		self.prepare_slide(self.previous_mouse_position, shape_editor, document);

		snap_session.begin_gesture(view, moving);
	}

	/// Readies the selected points to slide together from `start`, where the point under the pointer was when the drag began, in document space.
	fn prepare_slide(&mut self, start: DVec2, shape_editor: &ShapeState, document: &DocumentMessageHandler) {
		// Points that join a drag under way are given starts as if they had slid along from the beginning
		let slid_so_far = self.previous_mouse_position - start;

		let mut starts = Vec::new();
		let mut previous = None;
		for (&layer, state) in &shape_editor.selected_shape_state {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
			let to_document = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);

			for point in state.selected_points() {
				let Some(position) = vector.position_of(point) else { continue };
				let point_start = to_document.transform_point2(position) - slid_so_far;
				starts.push(point_start);

				if let Some(anchor) = point.as_anchor()
					&& point_start.abs_diff_eq(start, 1e-6)
					&& let Some(neighbor) = unselected_neighbor_joined_straight(anchor, state, &vector)
				{
					previous = Some(to_document.transform_point2(neighbor));
				}
			}
		}

		// Points far from the pointer seldom decide where a drag lands, so only the nearest snap. O(n log n) in the selected points.
		starts.retain(|point_start| point_start.is_finite() && !point_start.abs_diff_eq(start, 1e-6));
		starts.sort_by(|a, b| a.distance_squared(start).total_cmp(&b.distance_squared(start)));
		starts.truncate(MAX_SNAPPING_POINTS - 1);

		let features = std::iter::once(start).chain(starts).map(FeatureMap::sliding_from).collect();
		self.slide = Some(Slide { start, features, previous });
	}

	/// Slides the selected points by however far the pointer asks from where the drag began, snapping whichever of them lands best, and returns how far they move in the viewport.
	fn slide_selected_points(&self, snap_session: &mut SnapSession, view: SnapView) -> DVec2 {
		let document_to_viewport = view.document.metadata().document_to_viewport;
		let pointer = document_to_viewport.inverse().transform_point2(view.input.mouse.position);
		let Some(slide) = &self.slide else {
			return document_to_viewport.transform_vector2(pointer - self.previous_mouse_position);
		};

		// The axis lock holds the slide to a screen axis through where the point under the pointer began
		let required = self.snapping_axis.and_then(|axis| {
			let screen_axis = match axis {
				Axis::Y => DVec2::Y,
				Axis::X | Axis::Both => DVec2::X,
			};
			Locus::line(DVec2::ZERO, document_to_viewport.inverse().transform_vector2(screen_axis))
		});

		let free = pointer - slide.start;
		let slid = if slide.features.is_empty() {
			required.map_or(free, |axis| axis.nearest(free))
		} else {
			let options = PointOptions {
				previous: slide.previous,
				required,
				..Default::default()
			};
			snap_session.snap_features(view, &slide.features, 0, free, options)
		};

		document_to_viewport.transform_vector2(slide.start + slid - self.previous_mouse_position)
	}

	/// Lets go of what the drag was sliding and snapping, however the drag ended.
	fn end_snapping_gesture(&mut self, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		self.slide = None;
		self.snapping_axis = None;

		snap_session.end_gesture();
		responses.add(OverlaysMessage::Draw);
	}

	fn update_smooth_handles(&mut self, symmetric: bool, toggle_smoothness: bool, shape_editor: &mut ShapeState, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) -> bool {
		// Letting go of Alt breaks the pair the hold joined and puts the opposite handle back where it was
		if !symmetric && let Some(held) = self.temporarily_symmetric.take() {
			let TemporarilySymmetricHandles {
				layer,
				handles,
				opposite,
				opposite_offset,
			} = held;
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
			let modification_type = opposite.set_relative_position(opposite_offset);
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
			return true;
		}

		let hold_begins = symmetric && self.opposing_handle_lengths.is_none();
		if !toggle_smoothness && !hold_begins {
			return false;
		}

		// A lone dragged handle's own pair tells whether it's smooth, since the selection status may predate the press that selected it
		let dragged_handle = self
			.try_get_selected_handle_and_anchor(shape_editor, document)
			.and_then(|(layer, _, _, handle)| Some((layer, handle, document.network_interface.compute_modified_vector(layer)?)));
		let is_smooth = match &dragged_handle {
			Some((_, handle, vector)) => handle.as_handle().is_some_and(|handle| vector.other_smooth_handle(handle).is_some()),
			None => self.selection_status.handle_smoothness().is_some_and(|smoothness| smoothness != HandleSmoothness::Sharp),
		};

		if toggle_smoothness {
			self.opposing_handle_lengths = None;
			if is_smooth {
				shape_editor.break_selected_smooth_handles(&document.network_interface, responses);
			} else {
				shape_editor.convert_selected_manipulators_to_smooth_handles(responses, document);
			}

			// The hints, and the next tap on several points, read the new smoothness from the refreshed selection status
			responses.add(PathToolMessage::SelectedPointUpdated);
			return true;
		}

		// A broken pair (rather than the handle at the end of an open path) is joined, so from the next move on the drag mirrors the opposite handle
		if !is_smooth
			&& let Some((layer, selected_handle_id, vector)) = dragged_handle
			&& let Some(handles) = vector.handle_pair_of(selected_handle_id)
			&& let Some((opposite, opposite_offset)) = handles.iter().filter(|&&h| h.to_manipulator_point() != selected_handle_id).find_map(|&h| {
				let opposite_position = vector.position_of(h.to_manipulator_point())?;
				let anchor_position = vector.position_from_id(vector.anchor_of(h.to_manipulator_point())?)?;
				Some((h, opposite_position - anchor_position))
			}) {
			let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: true };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });

			// A retracted opposite handle stays joined to the one pulling it out, while any other goes back once Alt is let go
			if opposite_offset == DVec2::ZERO {
				responses.add(PathToolMessage::SelectedPointUpdated);
			} else {
				self.temporarily_symmetric = Some(TemporarilySymmetricHandles {
					layer,
					handles,
					opposite,
					opposite_offset,
				});
			}

			self.opposing_handle_lengths = Some(shape_editor.opposing_handle_lengths(document));
			return true;
		}

		self.opposing_handle_lengths = Some(shape_editor.opposing_handle_lengths(document));
		false
	}

	/// Attempts to get a single selected handle, with its layer. Also retrieves the position of the anchor it is connected to. Used for the purpose of snapping the angle.
	fn try_get_selected_handle_and_anchor(&self, shape_editor: &ShapeState, document: &DocumentMessageHandler) -> Option<(LayerNodeIdentifier, DVec2, DVec2, ManipulatorPointId)> {
		// Only count selections within a single layer, whichever of the selected layers that is
		let mut layers_with_selected_points = shape_editor.selected_shape_state.iter().filter(|(_, selection)| selection.selected_points_count() > 0);
		let (layer, selection) = layers_with_selected_points.next()?;
		if layers_with_selected_points.next().is_some() {
			return None;
		}

		// Do not allow selections of multiple points to count
		if selection.selected_points_count() != 1 {
			return None;
		}

		// Only count selected handles
		let selected_handle = selection.selected_points().next()?.as_handle()?;
		let handle_id = selected_handle.to_manipulator_point();

		let layer_to_document = document.metadata().transform_to_document_if_feeds(*layer, &document.network_interface);
		let vector = document.network_interface.compute_modified_vector(*layer)?;

		let handle_position_local = vector.position_of(selected_handle.to_manipulator_point())?;
		let anchor_id = vector.anchor_of(selected_handle.to_manipulator_point())?;
		let anchor_position_local = vector.position_from_id(anchor_id)?;

		let handle_position_document = layer_to_document.transform_point2(handle_position_local);
		let anchor_position_document = layer_to_document.transform_point2(anchor_position_local);

		Some((*layer, handle_position_document, anchor_position_document, handle_id))
	}

	#[allow(clippy::too_many_arguments)]
	fn calculate_handle_angle(
		&mut self,
		shape_editor: &mut ShapeState,
		document: &DocumentMessageHandler,
		responses: &mut VecDeque<Message>,
		relative_vector: DVec2,
		handle_vector: DVec2,
		layer: LayerNodeIdentifier,
		handle_id: ManipulatorPointId,
		lock_angle: bool,
		snap_angle: bool,
		tangent_to_neighboring_tangents: bool,
	) -> f64 {
		let current_angle = DVec2::X.try_angle_to(handle_vector).unwrap_or(self.angle);

		if let Some(vector) = document.network_interface.compute_modified_vector(layer) {
			let adjacent_anchor = check_handle_over_adjacent_anchor(handle_id, &vector);
			let mut required_angle = None;

			// If the handle is dragged over one of its adjacent anchors while holding down the Ctrl key, compute the angle based on the tangent formed with the neighboring anchor points.
			if adjacent_anchor.is_some() && lock_angle && !self.angle_locked {
				let anchor = vector.anchor_of(handle_id);
				let (angle, anchor_position) = calculate_adjacent_anchor_tangent(handle_id, anchor, adjacent_anchor, &vector);

				let layer_to_document = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);

				self.adjacent_anchor_offset = vector
					.anchor_position_of(handle_id)
					.and_then(|handle_anchor| anchor_position.map(|adjacent_anchor| layer_to_document.transform_point2(adjacent_anchor) - layer_to_document.transform_point2(handle_anchor)));

				required_angle = angle;
			}

			// If the handle is dragged near its adjacent anchors while holding down the Ctrl key, compute the angle using the tangent direction of neighboring segments.
			if relative_vector.length() < 25. && lock_angle && !self.angle_locked {
				required_angle = calculate_lock_angle(self, shape_editor, responses, document, &vector, handle_id, tangent_to_neighboring_tangents);
			}

			// Finalize and apply angle locking if a valid target angle was determined.
			if let Some(angle) = required_angle {
				self.angle = angle;
				self.angle_locked = true;
				return angle;
			}
		}

		// Start the angle lock by saving the current angle (if possible)
		if let Some(new_angle) = DVec2::X.try_angle_to(relative_vector)
			&& lock_angle
			&& !self.angle_locked
		{
			self.angle_locked = true;
			self.angle = new_angle;
			return self.angle;
		}

		// When the angle is locked we use the old angle
		if self.angle_locked {
			return self.angle;
		}

		// Round the angle to the closest increment
		let mut handle_angle = current_angle;
		if snap_angle && !lock_angle {
			let snap_resolution = document.snapping_state.angle_step_radians();
			handle_angle = (handle_angle / snap_resolution).round() * snap_resolution;
		}

		self.angle = handle_angle;

		handle_angle
	}

	fn get_normalized_tangent(&mut self, point: PointId, segment: SegmentId, vector: &VectorGeometry) -> Option<DVec2> {
		let other_point = vector.other_point(segment, point)?;
		let position = vector.position_of(ManipulatorPointId::Anchor(point))?;

		let mut handles = vector.all_connected(other_point);
		let other_handle = handles.find(|handle| handle.segment == segment)?;

		let target_position = if vector.handle_length(other_handle) == 0. {
			vector.position_of(ManipulatorPointId::Anchor(other_point))?
		} else {
			vector.position_of(other_handle.to_manipulator_point())?
		};

		let tangent_vector = target_position - position;
		tangent_vector.try_normalize()
	}

	fn update_closest_segment(&mut self, shape_editor: &mut ShapeState, position: DVec2, document: &DocumentMessageHandler, path_overlay_mode: PathOverlayMode, point_editing_mode: bool) {
		// Check if there is no point nearby
		// If the point mode is deactivated then don't override closest segment even if there is a closer point
		if shape_editor
			.find_nearest_visible_point_indices(&document.network_interface, position, SELECTION_THRESHOLD, path_overlay_mode, self.frontier_handles_info.as_ref())
			.is_some()
			&& point_editing_mode
		{
			self.segment = None;
		}
		// If already hovering on a segment, then recalculate its closest point
		else if let Some(closest_segment) = &mut self.segment {
			closest_segment.update_closest_point(document.metadata(), &document.network_interface, position);

			let layer = closest_segment.layer();
			let segment_id = closest_segment.segment();

			if closest_segment.too_far(position, SEGMENT_INSERTION_DISTANCE) {
				self.segment = None;
			}

			// Check if that segment exists or it has been removed
			if let Some(vector_data) = document.network_interface.compute_modified_vector(layer)
				&& !(vector_data.segment_ids().contains(&segment_id))
			{
				self.segment = None;
			}
		}
		// If not, check that if there is some closest segment or not
		else if let Some(closest_segment) = shape_editor.upper_closest_segment(&document.network_interface, position, SEGMENT_INSERTION_DISTANCE) {
			self.segment = Some(closest_segment);
		}
	}

	fn start_sliding_point(&mut self, shape_editor: &mut ShapeState, document: &DocumentMessageHandler) -> bool {
		let single_anchor_selected = shape_editor.selected_points().count() == 1 && shape_editor.selected_points().any(|point| matches!(point, ManipulatorPointId::Anchor(_)));

		if single_anchor_selected {
			let Some(anchor) = shape_editor.selected_points().next() else { return false };
			let Some(layer) = document.network_interface.selected_nodes().selected_layers(document.metadata()).next() else {
				return false;
			};
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return false };

			let Some(point_id) = anchor.as_anchor() else { return false };

			let mut connected_segments = [None, None];
			for (segment, bezier, start, end) in vector.segment_iter() {
				if start == point_id || end == point_id {
					match (connected_segments[0], connected_segments[1]) {
						(None, None) => connected_segments[0] = Some(SlidingSegmentData { segment_id: segment, bezier, start }),
						(Some(_), None) => connected_segments[1] = Some(SlidingSegmentData { segment_id: segment, bezier, start }),
						_ => {
							warn!("more than two segments connected to the anchor point");
							return false;
						}
					}
				}
			}
			let connected_segments = if let [Some(seg1), Some(seg2)] = connected_segments {
				[seg1, seg2]
			} else {
				warn!("expected exactly two connected segments");
				return false;
			};

			self.sliding_point_info = Some(SlidingPointInfo {
				anchor: point_id,
				layer,
				connected_segments,
			});
			return true;
		}
		false
	}

	fn slide_point(&mut self, target_position: DVec2, responses: &mut VecDeque<Message>, network_interface: &NodeNetworkInterface, shape_editor: &ShapeState) {
		let Some(sliding_point_info) = self.sliding_point_info else { return };
		let anchor = sliding_point_info.anchor;
		let layer = sliding_point_info.layer;

		let Some(vector) = network_interface.compute_modified_vector(layer) else { return };
		let transform = network_interface.document_metadata().transform_to_viewport_if_feeds(layer, network_interface);
		let layer_pos = transform.inverse().transform_point2(target_position);

		let segments = sliding_point_info.connected_segments;

		let t1 = segments[0].bezier.nearest(dvec2_to_point(layer_pos), DEFAULT_ACCURACY).t;
		let position1 = point_to_dvec2(segments[0].bezier.eval(t1));

		let t2 = segments[1].bezier.nearest(dvec2_to_point(layer_pos), DEFAULT_ACCURACY).t;
		let position2 = point_to_dvec2(segments[1].bezier.eval(t2));

		let (closer_segment, further_segment, t_value, new_position) = if position2.distance(layer_pos) < position1.distance(layer_pos) {
			(segments[1], segments[0], t2, position2)
		} else {
			(segments[0], segments[1], t1, position1)
		};

		// Move the anchor to the new position
		let Some(current_position) = vector.position_of(ManipulatorPointId::Anchor(anchor)) else {
			return;
		};
		let delta = new_position - current_position;

		shape_editor.move_anchor(anchor, &vector, delta, layer, None, responses);

		// Make a split at the t_value
		let first = closer_segment.bezier.subsegment(0_f64..t_value);
		let second = closer_segment.bezier.subsegment(t_value..1.);

		let closer_segment_other_point = if anchor == closer_segment.start {
			closer_segment.bezier.end()
		} else {
			closer_segment.bezier.start()
		};

		let (split_segment, other_segment) = if first.start() == closer_segment_other_point { (first, second) } else { (second, first) };
		let split_segment_points = pathseg_points(split_segment);

		// Primary handle maps to primary handle and secondary maps to secondary
		let closer_primary_handle = HandleId::primary(closer_segment.segment_id);
		let Some(handle_position) = split_segment_points.p1 else { return };
		let relative_position1 = handle_position - split_segment_points.p0;
		let modification_type = closer_primary_handle.set_relative_position(relative_position1);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		let closer_secondary_handle = HandleId::end(closer_segment.segment_id);
		let Some(handle_position) = split_segment_points.p2 else { return };
		let relative_position2 = handle_position - split_segment_points.p3;
		let modification_type = closer_secondary_handle.set_relative_position(relative_position2);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// The new anchor's handles stay smooth along the path's tangent there
		let closer_tangent = pathseg_tangent(closer_segment.bezier, t_value);
		let end_direction = if anchor == closer_segment.start { -closer_tangent } else { closer_tangent };

		let further_segment_points = pathseg_points(further_segment.bezier);

		let (further_other_point, start_handle, end_handle, start_handle_pos) = if anchor == further_segment.start {
			(
				further_segment_points.p3,
				HandleId::end(further_segment.segment_id),
				HandleId::primary(further_segment.segment_id),
				further_segment_points.p2,
			)
		} else {
			(
				further_segment_points.p0,
				HandleId::primary(further_segment.segment_id),
				HandleId::end(further_segment.segment_id),
				further_segment_points.p1,
			)
		};
		// The far anchor's handle keeps its direction (and stays collapsed if it has zero length) so the path stays smooth past it
		let Some(start_handle_position) = start_handle_pos else { return };
		let start_direction = start_handle_position - further_other_point;

		// Refit the further segment to cover the part of the closer segment it absorbs
		let (relative_pos1, relative_pos2) = fit_handles_to_segment_pair(further_other_point, new_position, start_direction, end_direction, further_segment.bezier, other_segment);

		let modification_type = start_handle.set_relative_position(relative_pos1);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		let modification_type = end_handle.set_relative_position(relative_pos2);
		responses.add(GraphOperationMessage::Vector { layer, modification_type });
	}

	#[allow(clippy::too_many_arguments)]
	fn drag(
		&mut self,
		symmetric: bool,
		lock_angle: bool,
		snap_angle: bool,
		snap_axis: bool,
		shape_editor: &mut ShapeState,
		snap_session: &mut SnapSession,
		view: SnapView,
		responses: &mut VecDeque<Message>,
	) {
		let SnapView { document, input, .. } = view;

		// First check if selection is not just a single handle point
		let selected_points = shape_editor.selected_points();
		let single_handle_selected = selected_points.count() == 1
			&& shape_editor
				.selected_points()
				.any(|point| matches!(point, ManipulatorPointId::EndHandle(_) | ManipulatorPointId::PrimaryHandle(_)));

		// The axis lock follows the screen axis the pointer has come furthest along since the drag began, and a tie keeps the axis already held
		let travel = (input.mouse.position - self.drag_start_pos).abs();
		let axis = match self.snapping_axis {
			Some(Axis::Y) if travel.y >= travel.x => Axis::Y,
			_ if travel.x >= travel.y => Axis::X,
			_ => Axis::Y,
		};
		self.snapping_axis = (snap_axis && !single_handle_selected).then_some(axis);

		let document_to_viewport = document.metadata().document_to_viewport;
		let previous_mouse = document_to_viewport.transform_point2(self.previous_mouse_position);
		let current_mouse = input.mouse.position;
		let raw_delta = document_to_viewport.inverse().transform_vector2(current_mouse - previous_mouse);

		let snapped_delta = if let Some((layer, handle_position, anchor_position, handle_id)) = self.try_get_selected_handle_and_anchor(shape_editor, document) {
			let cursor_position = handle_position + raw_delta;

			let handle_angle = self.calculate_handle_angle(
				shape_editor,
				document,
				responses,
				handle_position - anchor_position,
				cursor_position - anchor_position,
				layer,
				handle_id,
				lock_angle,
				snap_angle,
				symmetric,
			);

			let adjacent_anchor_offset = self.adjacent_anchor_offset.unwrap_or(DVec2::ZERO);
			let constrained_direction = DVec2::new(handle_angle.cos(), handle_angle.sin());
			let projected_length = (cursor_position - anchor_position - adjacent_anchor_offset).dot(constrained_direction);
			let constrained_target = anchor_position + adjacent_anchor_offset + constrained_direction * projected_length;

			// A held angle keeps the handle on its line through the anchor, where it can still stop at what the line crosses
			let required = (lock_angle || snap_angle)
				.then(|| Locus::line(anchor_position + adjacent_anchor_offset, constrained_direction))
				.flatten();

			// The handle is offered lines from its anchor, such as level with it or touching a curve
			let options = PointOptions {
				previous: Some(anchor_position + adjacent_anchor_offset),
				required,
				..Default::default()
			};
			let snapped = snap_session.snap_point(view, constrained_target, options);

			// A handle dragged near its anchor retracts onto it, with snapping on or off
			let near_anchor = document_to_viewport.transform_point2(cursor_position).distance(document_to_viewport.transform_point2(anchor_position)) < SNAP_POINT_TOLERANCE;
			let snapped = if near_anchor { anchor_position } else { snapped };
			document_to_viewport.transform_vector2(snapped - handle_position)
		} else {
			self.slide_selected_points(snap_session, view)
		};

		let handle_lengths = if symmetric { None } else { self.opposing_handle_lengths.take() };
		let opposite = if lock_angle { None } else { self.opposite_handle_position };
		let mut was_alt_dragging = false;
		let mut skip_opposite = false;

		if self.snapping_axis.is_none() {
			if self.alt_clicked_on_anchor && !self.alt_dragging_from_anchor && self.drag_start_pos.distance(input.mouse.position) > DRAG_THRESHOLD {
				// Checking which direction the dragging begins
				self.alt_dragging_from_anchor = true;
				let Some(layer) = document.network_interface.selected_nodes().selected_layers(document.metadata()).next() else {
					return;
				};
				let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };
				let Some(point_id) = vector.anchor_of(*shape_editor.selected_points().next().unwrap()) else {
					return;
				};

				if vector.connected_count(point_id) == 2 {
					let connected_segments: Vec<HandleId> = vector.all_connected(point_id).collect();
					let segment1 = connected_segments[0];
					let Some(tangent1) = self.get_normalized_tangent(point_id, segment1.segment, &vector) else {
						return;
					};
					let segment2 = connected_segments[1];
					let Some(tangent2) = self.get_normalized_tangent(point_id, segment2.segment, &vector) else {
						return;
					};

					let delta = input.mouse.position - self.drag_start_pos;
					let handle = if delta.dot(tangent1) >= delta.dot(tangent2) {
						segment1.to_manipulator_point()
					} else {
						segment2.to_manipulator_point()
					};

					// Now change the selection to this handle
					shape_editor.deselect_all_points();
					shape_editor.select_point_by_layer_and_id(handle, layer);

					responses.add(PathToolMessage::SelectionChanged);
				}
			}

			if self.alt_dragging_from_anchor && !symmetric && self.alt_clicked_on_anchor {
				was_alt_dragging = true;
				self.alt_dragging_from_anchor = false;
				self.alt_clicked_on_anchor = false;
			}

			if self.temporary_smooth_handles && !lock_angle {
				shape_editor.break_selected_smooth_handles(&document.network_interface, responses);
				self.temporary_smooth_handles = false;
				skip_opposite = true;
			}
		}

		shape_editor.move_selected_points_and_segments(handle_lengths, document, snapped_delta, symmetric, true, was_alt_dragging, opposite, skip_opposite, responses);
		self.previous_mouse_position += document_to_viewport.inverse().transform_vector2(snapped_delta);
	}

	fn pivot_gizmo(&self) -> PivotGizmo {
		self.pivot_gizmo.clone()
	}

	fn sync_history(&mut self, points: &[ManipulatorPointId]) {
		self.ordered_points.retain(|layer| points.contains(layer));
		self.ordered_points.extend(points.iter().find(|&layer| !self.ordered_points.contains(layer)));
		self.pivot_gizmo.point = self.ordered_points.last().copied()
	}
}

impl Fsm for PathToolFsmState {
	type ToolData = PathToolData;
	type ToolOptions = PathToolOptions;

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
			input,
			viewport,
			shape_editor,
			snap_session,
			..
		} = tool_action_data;

		update_dynamic_hints(self, responses, shape_editor, document, tool_data, tool_options, input.mouse.position);

		let ToolMessage::Path(event) = event else { return self };

		// TODO(mTvare6): Remove once gizmos are implemented for path_tool
		tool_data.pivot_gizmo.state.enabled = false;

		match (self, event) {
			(_, PathToolMessage::SelectionChanged) => {
				// Target the newly selected layers that can be edited, leaving out hidden and locked ones as G/R/S do
				let target_layers = document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface).collect();

				shape_editor.set_selected_layers(target_layers);

				let new_state = make_path_editable_is_allowed(&mut document.network_interface).is_some();
				if tool_data.make_path_editable_is_allowed != new_state {
					responses.add(MenuBarMessage::SendLayout);
				}
				responses.add(OverlaysMessage::Draw);
				self
			}
			(_, PathToolMessage::UpdateSelectedPointsStatus { overlay_context }) => {
				let display_anchors = overlay_context.visibility_settings.anchors();
				let display_handles = overlay_context.visibility_settings.handles();

				shape_editor.update_selected_anchors_status(display_anchors);
				shape_editor.update_selected_handles_status(display_handles);

				let new_points = shape_editor.selected_points().copied().collect::<Vec<_>>();
				tool_data.sync_history(&new_points);

				self
			}
			(_, PathToolMessage::TogglePointEditing) => {
				// Clicked on the point edit mode button
				let point_edit = tool_options.path_editing_mode.point_editing_mode;
				let segment_edit = tool_options.path_editing_mode.segment_editing_mode;
				let multiple_toggle = tool_data.multiple_toggle_pressed;

				if point_edit && !segment_edit {
					return self;
				}

				match (multiple_toggle, point_edit) {
					(true, true) => {
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::PointEditingMode { enabled: false },
						});
					}
					(true, false) => {
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::PointEditingMode { enabled: true },
						});
					}
					(_, _) => {
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::PointEditingMode { enabled: true },
						});
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::SegmentEditingMode { enabled: false },
						});

						// Select all of the end points of selected segments
						let selected_layers = shape_editor.selected_layers().cloned().collect::<Vec<_>>();

						for layer in selected_layers {
							let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

							let selected_state = shape_editor.selected_shape_state.entry(layer).or_default();

							for (segment, _, start, end) in vector.segment_iter() {
								if selected_state.is_segment_selected(segment) {
									selected_state.select_point(ManipulatorPointId::Anchor(start));
									selected_state.select_point(ManipulatorPointId::Anchor(end));
								}
							}
						}

						// Deselect all of the segments
						shape_editor.deselect_all_segments();
					}
				}

				self
			}
			(_, PathToolMessage::ToggleSegmentEditing) => {
				// Clicked on the point edit mode button
				let segment_edit = tool_options.path_editing_mode.segment_editing_mode;
				let point_edit = tool_options.path_editing_mode.point_editing_mode;

				let multiple_toggle = tool_data.multiple_toggle_pressed;

				if segment_edit && !point_edit {
					return self;
				}

				match (multiple_toggle, segment_edit) {
					(true, true) => {
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::SegmentEditingMode { enabled: false },
						});
					}
					(true, false) => {
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::SegmentEditingMode { enabled: true },
						});
					}
					(_, _) => {
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::PointEditingMode { enabled: false },
						});
						responses.add(PathToolMessage::UpdateOptions {
							options: PathOptionsUpdate::SegmentEditingMode { enabled: true },
						});

						// Select all the segments which have both of the ends selected
						let selected_layers = shape_editor.selected_layers().cloned().collect::<Vec<_>>();

						for layer in selected_layers {
							let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

							let selected_state = shape_editor.selected_shape_state.entry(layer).or_default();

							for (segment, _, start, end) in vector.segment_iter() {
								let first_selected = selected_state.is_point_selected(ManipulatorPointId::Anchor(start));
								let second_selected = selected_state.is_point_selected(ManipulatorPointId::Anchor(end));
								if first_selected && second_selected {
									selected_state.select_segment(segment);
								}
							}
						}
					}
				}

				self
			}
			(_, PathToolMessage::Overlays { context: mut overlay_context }) => {
				// Set this to show ghost line only if drag actually happened
				if matches!(self, Self::Dragging(_)) && tool_data.drag_start_pos.distance(input.mouse.position) > DRAG_THRESHOLD {
					for (outline, layer, path_aware) in &tool_data.ghost_outline {
						let transform = if *path_aware {
							document.metadata().transform_to_viewport_if_feeds(*layer, &document.network_interface)
						} else {
							document.metadata().transform_to_viewport(*layer)
						};
						overlay_context.outline(outline.iter(), transform, Some(COLOR_OVERLAY_GRAY));
					}
				}

				// TODO: find the segment IDs of which the selected points are a part of

				match tool_options.path_overlay_mode {
					PathOverlayMode::AllHandles => {
						path_overlays(document, DrawHandles::All, shape_editor, &mut overlay_context);
						tool_data.frontier_handles_info = None;
					}
					PathOverlayMode::SelectedPointHandles => {
						let selected_segments = selected_segments(&document.network_interface, shape_editor);

						path_overlays(document, DrawHandles::SelectedAnchors(selected_segments), shape_editor, &mut overlay_context);
						tool_data.frontier_handles_info = None;
					}
					PathOverlayMode::FrontierHandles => {
						let selected_segments = selected_segments(&document.network_interface, shape_editor);

						// Match the behavior of `PathOverlayMode::SelectedPointHandles` when only one point is selected
						if shape_editor.selected_points().count() == 1 {
							path_overlays(document, DrawHandles::SelectedAnchors(selected_segments), shape_editor, &mut overlay_context);
						} else {
							let mut segment_endpoints_by_layer = HashMap::new();

							for layer in document.network_interface.selected_nodes().selected_layers(document.metadata()) {
								let mut segment_endpoints: HashMap<SegmentId, Vec<PointId>> = HashMap::new();

								let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
								let Some(state) = shape_editor.selected_shape_state.get_mut(&layer) else { continue };

								let selected_points = state.selected_points();
								let selected_anchors = selected_points
									.filter_map(|point_id| if let ManipulatorPointId::Anchor(p) = point_id { Some(p) } else { None })
									.collect::<Vec<_>>();

								let Some(focused_segments) = selected_segments.get(&layer) else { continue };

								// The points which are part of only one segment will be rendered
								let mut selected_segments_by_point: HashMap<PointId, Vec<SegmentId>> = HashMap::new();

								for (segment_id, _, start, end) in vector.segment_iter() {
									if focused_segments.contains(&segment_id) {
										selected_segments_by_point.entry(start).or_default().push(segment_id);
										selected_segments_by_point.entry(end).or_default().push(segment_id);
									}
								}

								for (point, attached_segments) in selected_segments_by_point {
									if attached_segments.len() == 1 {
										segment_endpoints.entry(attached_segments[0]).or_default().push(point);
									}
									// Handle the edge case where a point, although not explicitly selected, is shared by two segments.
									else if !selected_anchors.contains(&point) {
										segment_endpoints.entry(attached_segments[0]).or_default().push(point);
										segment_endpoints.entry(attached_segments[1]).or_default().push(point);
									}
								}

								segment_endpoints_by_layer.insert(layer, segment_endpoints);
							}

							// Caching segment endpoints for use in point selection logic
							tool_data.frontier_handles_info = Some(segment_endpoints_by_layer.clone());

							// Now frontier anchors can be sent for rendering overlays
							path_overlays(document, DrawHandles::FrontierHandles(segment_endpoints_by_layer), shape_editor, &mut overlay_context);
						}
					}
				}

				match self {
					Self::Ready => {
						tool_data.update_closest_segment(
							shape_editor,
							input.mouse.position,
							document,
							tool_options.path_overlay_mode,
							tool_options.path_editing_mode.point_editing_mode,
						);

						// If there exists an underlying anchor, we show a hover overlay
						(|| {
							if !tool_options.path_editing_mode.point_editing_mode {
								return;
							}

							let nearest_visible_point_indices = shape_editor.find_nearest_visible_point_indices(
								&document.network_interface,
								input.mouse.position,
								SELECTION_THRESHOLD,
								tool_options.path_overlay_mode,
								tool_data.frontier_handles_info.as_ref(),
							);

							let Some((layer, manipulator_point_id)) = nearest_visible_point_indices else { return };
							let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };
							let Some(position) = vector.position_of(manipulator_point_id) else {
								error!("No position for hovered point");
								return;
							};

							let transform = document.metadata().transform_to_viewport(layer);
							let position = transform.transform_point2(position);
							let selected = shape_editor.selected_shape_state.entry(layer).or_default().is_point_selected(manipulator_point_id);

							match manipulator_point_id {
								ManipulatorPointId::Anchor(_) => overlay_context.hover_manipulator_anchor(position, selected),
								_ => overlay_context.hover_manipulator_handle(position, selected),
							}
						})();

						if let Some(closest_segment) = &tool_data.segment {
							if tool_options.path_editing_mode.segment_editing_mode && !tool_data.segment_editing_modifier {
								let transform = document.metadata().transform_to_viewport_if_feeds(closest_segment.layer(), &document.network_interface);

								overlay_context.outline_overlay_bezier(closest_segment.pathseg(), transform);

								// Draw the anchors again
								let display_anchors = overlay_context.visibility_settings.anchors();
								if display_anchors {
									let start_pos = transform.transform_point2(point_to_dvec2(closest_segment.pathseg().start()));
									let end_pos = transform.transform_point2(point_to_dvec2(closest_segment.pathseg().end()));
									let start_id = closest_segment.points()[0];
									let end_id = closest_segment.points()[1];
									if let Some(shape_state) = shape_editor.selected_shape_state.get_mut(&closest_segment.layer()) {
										overlay_context.manipulator_anchor(start_pos, shape_state.is_point_selected(ManipulatorPointId::Anchor(start_id)), None);
										overlay_context.manipulator_anchor(end_pos, shape_state.is_point_selected(ManipulatorPointId::Anchor(end_id)), None);
									}
								}
							} else {
								// We want this overlay also when in segment_editing_mode
								let perp = closest_segment.calculate_perp(document);
								let point = closest_segment.closest_point(document.metadata(), &document.network_interface);

								// Draw an X on the segment
								if tool_data.delete_segment_pressed {
									let angle = 45_f64.to_radians();
									let tilted_line = DVec2::from_angle(angle).rotate(perp);
									let tilted_perp = tilted_line.perp();

									overlay_context.line(
										point - tilted_line * SEGMENT_OVERLAY_SIZE,
										point + tilted_line * SEGMENT_OVERLAY_SIZE,
										Some(COLOR_OVERLAY_RED),
										Some(1.5),
									);
									overlay_context.line(
										point - tilted_perp * SEGMENT_OVERLAY_SIZE,
										point + tilted_perp * SEGMENT_OVERLAY_SIZE,
										Some(COLOR_OVERLAY_RED),
										Some(1.5),
									);
								}
								// Draw a line on the segment
								else {
									overlay_context.line(point - perp * SEGMENT_OVERLAY_SIZE, point + perp * SEGMENT_OVERLAY_SIZE, Some(COLOR_OVERLAY_BLUE), None);
								}
							}
						}

						// Show outlines for hovered layers with appropriate highlighting
						let currently_selected_layer = document.network_interface.selected_nodes().selected_layers(document.metadata()).next();
						let next_selected_index = tool_data.peek_drill_through_index();
						let mouse_has_moved = tool_data.has_drill_through_mouse_moved(input.mouse.position);

						for (index, &hovered_layer) in tool_data.hovered_layers.iter().enumerate() {
							// Skip already highlighted selected layer
							if Some(hovered_layer) == currently_selected_layer {
								continue;
							}

							// Determine highlight color based on drill-through state
							let color = match (index, mouse_has_moved) {
								// If the layer is the next selected one and mouse has not moved, highlight it blue
								(i, false) if i == next_selected_index => COLOR_OVERLAY_BLUE,
								// If the layer is the first hovered one and mouse has moved, highlight it blue
								(0, true) => COLOR_OVERLAY_BLUE,
								// Otherwise, use gray
								_ => COLOR_OVERLAY_GRAY,
							};

							// TODO: Make this draw underneath all other overlays
							// Mirror the Path tool's view (e.g. pre-solidified centerline) when an upstream Path node exists
							if let Some(targets) = document.network_interface.path_aware_outline_targets(hovered_layer) {
								let layer_to_viewport = document.metadata().transform_to_viewport_if_feeds(hovered_layer, &document.network_interface);
								overlay_context.outline(targets.iter(), layer_to_viewport, Some(color));
							} else {
								let layer_to_viewport = document.metadata().transform_to_viewport(hovered_layer);
								overlay_context.outline(document.metadata().layer_with_free_points_outline(hovered_layer), layer_to_viewport, Some(color));
							}
						}
					}
					Self::Drawing { selection_shape } => {
						let fill_color = Some(COLOR_OVERLAY_BLUE_05);

						let selection_mode = match tool_action_data.preferences.get_selection_mode() {
							SelectionMode::Directional => tool_data.calculate_selection_mode_from_direction(document.metadata()),
							selection_mode => selection_mode,
						};

						let quad = tool_data.selection_quad(document.metadata());

						let select_segments = tool_options.path_editing_mode.segment_editing_mode;
						let select_points = tool_options.path_editing_mode.point_editing_mode;
						let (points_inside, segments_inside) = match selection_shape {
							SelectionShapeType::Box => {
								let previous_mouse = document.metadata().document_to_viewport.transform_point2(tool_data.previous_mouse_position);
								let bbox = Rect::new(tool_data.drag_start_pos.x, tool_data.drag_start_pos.y, previous_mouse.x, previous_mouse.y).abs();
								shape_editor.get_inside_points_and_segments(
									&document.network_interface,
									SelectionShape::Box(bbox),
									tool_options.path_overlay_mode,
									tool_data.frontier_handles_info.as_ref(),
									select_segments,
									select_points,
									selection_mode,
								)
							}
							SelectionShapeType::Lasso => shape_editor.get_inside_points_and_segments(
								&document.network_interface,
								SelectionShape::Lasso(&tool_data.lasso_polygon),
								tool_options.path_overlay_mode,
								tool_data.frontier_handles_info.as_ref(),
								select_segments,
								select_points,
								selection_mode,
							),
						};

						for (layer, points) in points_inside {
							let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

							for point in points {
								let Some(position) = vector.position_of(point) else { continue };

								let transform = document.metadata().transform_to_viewport(layer);
								let position = transform.transform_point2(position);

								let selected = shape_editor.selected_shape_state.entry(layer).or_default().is_point_selected(point);

								match point {
									ManipulatorPointId::Anchor(_) => overlay_context.hover_manipulator_anchor(position, selected),
									_ => overlay_context.hover_manipulator_handle(position, selected),
								}
							}
						}

						for (layer, segments) in segments_inside {
							let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };

							let transform = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);

							for (segment, bezier, _, _) in vector.segment_iter() {
								if segments.contains(&segment) {
									overlay_context.outline_overlay_bezier(bezier, transform);
								}
							}
						}

						match (selection_shape, selection_mode, tool_data.started_drawing_from_inside) {
							// Don't draw box if it is from inside a shape and selection just began
							(SelectionShapeType::Box, SelectionMode::Enclosed, false) => overlay_context.dashed_quad(quad, None, fill_color, Some(4.), Some(4.), Some(0.5)),
							(SelectionShapeType::Lasso, SelectionMode::Enclosed, _) => overlay_context.dashed_polygon(&tool_data.lasso_polygon, None, fill_color, Some(4.), Some(4.), Some(0.5)),
							(SelectionShapeType::Box, _, false) => overlay_context.quad(quad, None, fill_color),
							(SelectionShapeType::Lasso, _, _) => overlay_context.polygon(&tool_data.lasso_polygon, None, fill_color),
							(SelectionShapeType::Box, _, _) => {}
						}
					}
					Self::Dragging(_) => {
						// Draw the snapping axis lines through where the point under the pointer began
						if let Some(axis) = tool_data.snapping_axis {
							let slide_start = tool_data.slide.as_ref().map(|slide| document.metadata().document_to_viewport.transform_point2(slide.start));
							let origin = slide_start.unwrap_or(tool_data.drag_start_pos);
							let viewport_diagonal = viewport.size().into_dvec2().length();

							match axis {
								Axis::Y => {
									overlay_context.line(origin - DVec2::Y * viewport_diagonal, origin + DVec2::Y * viewport_diagonal, Some(COLOR_OVERLAY_GREEN), None);
									overlay_context.line(origin - DVec2::X * viewport_diagonal, origin + DVec2::X * viewport_diagonal, Some(COLOR_OVERLAY_RED_25), None);
								}
								Axis::X | Axis::Both => {
									overlay_context.line(origin - DVec2::X * viewport_diagonal, origin + DVec2::X * viewport_diagonal, Some(COLOR_OVERLAY_RED), None);
									overlay_context.line(origin - DVec2::Y * viewport_diagonal, origin + DVec2::Y * viewport_diagonal, Some(COLOR_OVERLAY_GREEN_25), None);
								}
							}
						}
					}
					Self::SlidingPoint => {}
				}

				responses.add(PathToolMessage::SelectedPointUpdated);
				responses.add(PathToolMessage::UpdateSelectedPointsStatus { overlay_context });
				self
			}

			// Mouse down
			(
				_,
				PathToolMessage::MouseDown {
					extend_selection,
					lasso_select,
					handle_drag_from_anchor,
					drag_restore_handle,
					segment_editing_modifier,
					smoothness_modifier,
				},
			) => {
				tool_data.smoothness_tap_or_hold.begin_drag(input.keyboard.get(smoothness_modifier as usize));
				tool_data.anchor_tap_or_hold.begin_drag(false);

				let extend_selection = input.keyboard.get(extend_selection as usize);
				let lasso_select = input.keyboard.get(lasso_select as usize);
				let handle_drag_from_anchor = input.keyboard.get(handle_drag_from_anchor as usize);
				let drag_zero_handle = input.keyboard.get(drag_restore_handle as usize);
				let segment_editing_modifier = input.keyboard.get(segment_editing_modifier as usize);

				tool_data.selection_mode = None;
				tool_data.lasso_polygon = vec![input.mouse.position];

				tool_data.mouse_down(
					shape_editor,
					snap_session,
					SnapView::new(document, *document_id, input),
					viewport,
					responses,
					extend_selection,
					lasso_select,
					handle_drag_from_anchor,
					drag_zero_handle,
					segment_editing_modifier,
					tool_options.path_overlay_mode,
					tool_options.path_editing_mode.segment_editing_mode,
					tool_options.path_editing_mode.point_editing_mode,
				)
			}
			(
				PathToolFsmState::Drawing { selection_shape },
				PathToolMessage::PointerMove {
					smoothness_modifier,
					move_anchor_with_handles,
					snap_angle,
					lock_angle,
					delete_segment,
					segment_editing_modifier,
				},
			) => {
				tool_data.previous_mouse_position = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);

				tool_data.started_drawing_from_inside = false;
				tool_data.stored_selection = None;

				if selection_shape == SelectionShapeType::Lasso {
					for pointer in input.take_pointer_path() {
						extend_lasso(&mut tool_data.lasso_polygon, pointer.position);
					}
				}

				responses.add(OverlaysMessage::Draw);

				// Auto-panning
				let messages = [
					PathToolMessage::PointerOutsideViewport {
						smoothness_modifier,
						move_anchor_with_handles,
						snap_angle,
						lock_angle,
						delete_segment,
						segment_editing_modifier,
					}
					.into(),
					PathToolMessage::PointerMove {
						smoothness_modifier,
						move_anchor_with_handles,
						snap_angle,
						lock_angle,
						delete_segment,
						segment_editing_modifier,
					}
					.into(),
				];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				PathToolFsmState::Drawing { selection_shape }
			}
			(
				PathToolFsmState::Dragging(_),
				PathToolMessage::PointerMove {
					smoothness_modifier,
					move_anchor_with_handles,
					snap_angle,
					lock_angle,
					delete_segment,
					segment_editing_modifier,
				},
			) => {
				let selected_only_handles = !shape_editor.selected_points().any(|point| matches!(point, ManipulatorPointId::Anchor(_)));
				tool_data.stored_selection = None;

				if !tool_data.saved_selection_before_handle_drag.is_empty() && (tool_data.drag_start_pos.distance(input.mouse.position) > DRAG_THRESHOLD) && (selected_only_handles) {
					tool_data.handle_drag_toggle = true;
				}

				let smoothness_tapped = tool_data.smoothness_tap_or_hold.update(input.keyboard.get(smoothness_modifier as usize), input.mouse.position);
				let symmetric_state = tool_data.smoothness_tap_or_hold.held();

				// Logic for molding segment
				if let Some(segment) = &mut tool_data.segment
					&& let Some(molding_segment_handles) = tool_data.molding_info
				{
					// Past the threshold, the press on the segment molds it rather than clicking to insert a point
					if tool_data.drag_start_pos.distance(input.mouse.position) > DRAG_THRESHOLD {
						tool_data.molding_segment = true;
					}

					// Tapping Alt breaks both of the segment's ends from the handles beside them, or joins both, starting with a break if either began smooth
					if smoothness_tapped {
						let any_began_smooth = tool_data.molding_partners.iter().flatten().any(|partner| partner.smooth);
						tool_data.molding_joined = Some(!tool_data.molding_joined.unwrap_or(any_began_smooth));
					}

					let molding = (tool_data.molding_partners, tool_data.molding_joined, symmetric_state);
					segment.mold_handle_positions(document, responses, molding_segment_handles, input.mouse.position, molding);

					return PathToolFsmState::Dragging(tool_data.dragging_state);
				}

				tool_data.anchor_tap_or_hold.update(input.keyboard.get(move_anchor_with_handles as usize), input.mouse.position);

				// The points wait while the key may be tapped, so that if it's held, the anchors move along by the whole move
				if tool_data.anchor_tap_or_hold.may_be_tap() {
					tool_action_data.snap_session.follow_step_key(input);
					return PathToolFsmState::Dragging(tool_data.dragging_state);
				}

				let anchor_and_handle_toggled = tool_data.anchor_tap_or_hold.held();
				let began_holding = anchor_and_handle_toggled && !tool_data.select_anchor_toggled;
				let released_from_toggle = tool_data.select_anchor_toggled && !anchor_and_handle_toggled;

				if began_holding {
					responses.add(PathToolMessage::SelectedPointUpdated);
					tool_data.select_anchor_toggled = true;

					let mut points_to_save = HashMap::new();
					for (layer, state) in &shape_editor.selected_shape_state {
						points_to_save.insert(*layer, state.selected_points().collect::<Vec<_>>());
					}
					tool_data.save_points_before_anchor_toggle(points_to_save);

					shape_editor.select_anchor_and_connected_handles(&document.network_interface);
				} else if released_from_toggle {
					responses.add(PathToolMessage::SelectedPointUpdated);
					tool_data.select_anchor_toggled = false;
					shape_editor.deselect_all_points();
					shape_editor.select_points_by_layer_and_id(&tool_data.saved_points_before_anchor_select_toggle);
					tool_data.remove_saved_points();
				}

				// The points that Space brings into a point drag or lets go of are the ones that slide from then on
				if (began_holding || released_from_toggle)
					&& let Some(start) = tool_data.slide.as_ref().filter(|slide| !slide.features.is_empty()).map(|slide| slide.start)
				{
					tool_data.prepare_slide(start, shape_editor, document);
				}

				let lock_angle_state = input.keyboard.get(lock_angle as usize);
				let snap_angle_state = input.keyboard.get(snap_angle as usize);

				if !lock_angle_state {
					tool_data.angle_locked = false;
					tool_data.adjacent_anchor_offset = None;
				}

				if !tool_data.update_smooth_handles(symmetric_state, smoothness_tapped, tool_action_data.shape_editor, tool_action_data.document, responses) {
					tool_data.drag(
						symmetric_state,
						lock_angle_state,
						snap_angle_state,
						snap_angle_state,
						tool_action_data.shape_editor,
						tool_action_data.snap_session,
						SnapView::new(tool_action_data.document, tool_action_data.document_id, input),
						responses,
					);
				}

				// Auto-panning
				let messages = [
					PathToolMessage::PointerOutsideViewport {
						smoothness_modifier,
						move_anchor_with_handles,
						snap_angle,
						lock_angle,
						delete_segment,
						segment_editing_modifier,
					}
					.into(),
					PathToolMessage::PointerMove {
						smoothness_modifier,
						move_anchor_with_handles,
						snap_angle,
						lock_angle,
						delete_segment,
						segment_editing_modifier,
					}
					.into(),
				];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				PathToolFsmState::Dragging(tool_data.dragging_state)
			}
			(PathToolFsmState::SlidingPoint, PathToolMessage::PointerMove { .. }) => {
				tool_data.slide_point(input.mouse.position, responses, &document.network_interface, shape_editor);
				PathToolFsmState::SlidingPoint
			}
			(
				PathToolFsmState::Ready,
				PathToolMessage::PointerMove {
					delete_segment,
					segment_editing_modifier,
					snap_angle,
					..
				},
			) => {
				tool_data.delete_segment_pressed = input.keyboard.get(delete_segment as usize);
				tool_data.segment_editing_modifier = input.keyboard.get(segment_editing_modifier as usize);
				tool_data.multiple_toggle_pressed = input.keyboard.get(snap_angle as usize);
				tool_data.selection_before_retract_or_spread.clear();
				tool_data.adjacent_anchor_offset = None;
				tool_data.stored_selection = None;

				if tool_data.has_drill_through_mouse_moved(input.mouse.position) {
					tool_data.reset_drill_through_cycle();
				}

				// When moving the cursor around we want to update the hovered layers
				let new_hovered_layers: Vec<LayerNodeIdentifier> = document
					.click_list_no_parents(input, viewport)
					.filter(|&layer| {
						// Filter out artboards and parent holders, and already selected layers
						!document.network_interface.is_artboard(&layer.to_node(), &[])
					})
					.collect();

				if tool_data.hovered_layers != new_hovered_layers {
					tool_data.hovered_layers = new_hovered_layers;
				}

				responses.add(OverlaysMessage::Draw);

				self
			}
			(PathToolFsmState::Drawing { selection_shape: selection_type }, PathToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				if let Some(offset) = tool_data.auto_panning.shift_viewport(input, viewport, responses) {
					tool_data.drag_start_pos += offset;
					tool_data.lasso_polygon.iter_mut().for_each(|point| *point += offset);
					if selection_type == SelectionShapeType::Lasso {
						extend_lasso(&mut tool_data.lasso_polygon, input.mouse.position);
					}
				}

				PathToolFsmState::Drawing { selection_shape: selection_type }
			}
			(PathToolFsmState::Dragging(dragging_state), PathToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				if let Some(offset) = tool_data.auto_panning.shift_viewport(input, viewport, responses) {
					tool_data.drag_start_pos += offset;
				}

				PathToolFsmState::Dragging(dragging_state)
			}
			(
				state,
				PathToolMessage::PointerOutsideViewport {
					smoothness_modifier,
					move_anchor_with_handles,
					snap_angle,
					lock_angle,
					delete_segment,
					segment_editing_modifier,
				},
			) => {
				// Auto-panning
				let messages = [
					PathToolMessage::PointerOutsideViewport {
						smoothness_modifier,
						move_anchor_with_handles,
						snap_angle,
						lock_angle,
						delete_segment,
						segment_editing_modifier,
					}
					.into(),
					PathToolMessage::PointerMove {
						smoothness_modifier,
						move_anchor_with_handles,
						snap_angle,
						lock_angle,
						delete_segment,
						segment_editing_modifier,
					}
					.into(),
				];
				tool_data.auto_panning.stop(&messages, responses);

				state
			}
			(PathToolFsmState::Drawing { selection_shape }, PathToolMessage::Enter { extend_selection, shrink_selection }) => {
				let extend_selection = input.keyboard.get(extend_selection as usize);
				let shrink_selection = input.keyboard.get(shrink_selection as usize);

				let selection_change = if shrink_selection {
					SelectionChange::Shrink
				} else if extend_selection {
					SelectionChange::Extend
				} else {
					SelectionChange::Clear
				};

				let document_to_viewport = document.metadata().document_to_viewport;
				let previous_mouse = document_to_viewport.transform_point2(tool_data.previous_mouse_position);
				if tool_data.drag_start_pos == previous_mouse {
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![] });
				} else {
					let selection_mode = match tool_action_data.preferences.get_selection_mode() {
						SelectionMode::Directional => tool_data.calculate_selection_mode_from_direction(document.metadata()),
						selection_mode => selection_mode,
					};

					match selection_shape {
						SelectionShapeType::Box => {
							let bbox = Rect::new(tool_data.drag_start_pos.x, tool_data.drag_start_pos.y, previous_mouse.x, previous_mouse.y).abs();

							shape_editor.select_all_in_shape(
								&document.network_interface,
								SelectionShape::Box(bbox),
								selection_change,
								tool_options.path_overlay_mode,
								tool_data.frontier_handles_info.as_ref(),
								tool_options.path_editing_mode.segment_editing_mode,
								tool_options.path_editing_mode.point_editing_mode,
								selection_mode,
							);
						}
						SelectionShapeType::Lasso => shape_editor.select_all_in_shape(
							&document.network_interface,
							SelectionShape::Lasso(&tool_data.lasso_polygon),
							selection_change,
							tool_options.path_overlay_mode,
							tool_data.frontier_handles_info.as_ref(),
							tool_options.path_editing_mode.segment_editing_mode,
							tool_options.path_editing_mode.point_editing_mode,
							selection_mode,
						),
					}
				}

				tool_data.selection_before_drawing = None;
				responses.add(OverlaysMessage::Draw);

				PathToolFsmState::Ready
			}
			(PathToolFsmState::Dragging { .. }, PathToolMessage::Escape | PathToolMessage::RightClick) => {
				if tool_data.handle_drag_toggle && tool_data.drag_start_pos.distance(input.mouse.position) > DRAG_THRESHOLD {
					shape_editor.deselect_all_points();
					shape_editor.deselect_all_segments();

					for (layer, (selected_points, selected_segments)) in &tool_data.saved_selection_before_handle_drag {
						let Some(state) = shape_editor.selected_shape_state.get_mut(layer) else { continue };
						selected_points.iter().for_each(|point| state.select_point(*point));
						selected_segments.iter().for_each(|segment| state.select_segment(*segment));
					}

					tool_data.saved_selection_before_handle_drag.clear();
					tool_data.handle_drag_toggle = false;
				}
				tool_data.end_molding();
				tool_data.angle_locked = false;
				responses.add(DocumentMessage::AbortTransaction);
				PathToolFsmState::Ready
			}
			(PathToolFsmState::Drawing { .. }, PathToolMessage::Escape | PathToolMessage::RightClick) => {
				tool_data.abort_drawing(document, responses);
				PathToolFsmState::Ready
			}
			(PathToolFsmState::Ready, PathToolMessage::Escape) => {
				snap_session.sleep_all();
				responses.add(OverlaysMessage::Draw);
				self
			}
			(PathToolFsmState::SlidingPoint, PathToolMessage::Escape | PathToolMessage::RightClick) => {
				tool_data.sliding_point_info = None;

				responses.add(DocumentMessage::AbortTransaction);
				responses.add(OverlaysMessage::Draw);

				PathToolFsmState::Ready
			}
			// Mouse up
			(PathToolFsmState::Drawing { selection_shape }, PathToolMessage::DragStop { extend_selection, shrink_selection }) => {
				let extend_selection = input.keyboard.get(extend_selection as usize);
				let shrink_selection = input.keyboard.get(shrink_selection as usize);

				let select_kind = if shrink_selection {
					SelectionChange::Shrink
				} else if extend_selection {
					SelectionChange::Extend
				} else {
					SelectionChange::Clear
				};

				let document_to_viewport = document.metadata().document_to_viewport;
				let previous_mouse = document_to_viewport.transform_point2(tool_data.previous_mouse_position);

				let selection_mode = match tool_action_data.preferences.get_selection_mode() {
					SelectionMode::Directional => tool_data.calculate_selection_mode_from_direction(document.metadata()),
					selection_mode => selection_mode,
				};
				tool_data.started_drawing_from_inside = false;

				// A lasso closed back on its start still encloses an area, so only one that never left the press is a click
				let clicked = match selection_shape {
					SelectionShapeType::Box => tool_data.drag_start_pos.distance(previous_mouse) < 1e-8,
					SelectionShapeType::Lasso => tool_data.lasso_polygon.iter().all(|point| point.distance(tool_data.drag_start_pos) < 1e-8),
				};

				if clicked {
					// Clicked inside or outside the shape then deselect all of the points/segments
					if document.click(input, viewport).is_some() && tool_data.stored_selection.is_none() {
						tool_data.stored_selection = Some(shape_editor.selected_shape_state.clone());
					}

					shape_editor.deselect_all_points();
					shape_editor.deselect_all_segments();
				} else {
					match selection_shape {
						SelectionShapeType::Box => {
							let bbox = Rect::new(tool_data.drag_start_pos.x, tool_data.drag_start_pos.y, previous_mouse.x, previous_mouse.y).abs();

							shape_editor.select_all_in_shape(
								&document.network_interface,
								SelectionShape::Box(bbox),
								select_kind,
								tool_options.path_overlay_mode,
								tool_data.frontier_handles_info.as_ref(),
								tool_options.path_editing_mode.segment_editing_mode,
								tool_options.path_editing_mode.point_editing_mode,
								selection_mode,
							);
						}
						SelectionShapeType::Lasso => shape_editor.select_all_in_shape(
							&document.network_interface,
							SelectionShape::Lasso(&tool_data.lasso_polygon),
							select_kind,
							tool_options.path_overlay_mode,
							tool_data.frontier_handles_info.as_ref(),
							tool_options.path_editing_mode.segment_editing_mode,
							tool_options.path_editing_mode.point_editing_mode,
							selection_mode,
						),
					}
				}
				tool_data.selection_before_drawing = None;
				responses.add(OverlaysMessage::Draw);
				responses.add(PathToolMessage::SelectedPointUpdated);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::DragStop { extend_selection, .. }) => {
				tool_data.ghost_outline.clear();
				let extend_selection = input.keyboard.get(extend_selection as usize);
				let drag_occurred = tool_data.drag_start_pos.distance(input.mouse.position) > DRAG_THRESHOLD;
				let mut segment_dissolved = false;
				let mut point_inserted = false;

				let nearest_point = shape_editor.find_nearest_visible_point_indices(
					&document.network_interface,
					input.mouse.position,
					SELECTION_THRESHOLD,
					tool_options.path_overlay_mode,
					tool_data.frontier_handles_info.as_ref(),
				);

				let nearest_segment = tool_data.segment.clone();
				let molded = tool_data.molding_segment;
				tool_data.end_molding();

				if let Some(segment) = &mut tool_data.segment {
					let segment_mode = tool_options.path_editing_mode.segment_editing_mode;
					let point_mode = tool_options.path_editing_mode.point_editing_mode;
					// If segment mode and the insertion modifier is pressed or it is in point editing mode

					if !drag_occurred && !molded && ((point_mode && !segment_mode) || (segment_mode && tool_data.segment_editing_modifier)) {
						if tool_data.delete_segment_pressed {
							if let Some(vector) = document.network_interface.compute_modified_vector(segment.layer()) {
								shape_editor.dissolve_segment(responses, segment.layer(), &vector, segment.segment(), segment.points());
								segment_dissolved = true;
							}
						} else {
							let is_segment_selected = shape_editor
								.selected_shape_state
								.get(&segment.layer())
								.is_some_and(|state| state.is_segment_selected(segment.segment()));

							segment.adjusted_insert_and_select(shape_editor, responses, extend_selection, point_mode, is_segment_selected);
							point_inserted = true;
						}
					}

					tool_data.segment = None;

					if segment_dissolved || point_inserted {
						responses.add(DocumentMessage::EndTransaction);
						return PathToolFsmState::Ready;
					}
				}

				let segment_mode = tool_options.path_editing_mode.segment_editing_mode;
				let point_mode = tool_options.path_editing_mode.point_editing_mode;

				if let (Some((layer, nearest_point)), true) = (nearest_point, point_mode) {
					let clicked_selected = shape_editor.selected_points().any(|&point| nearest_point == point);
					if !drag_occurred && extend_selection {
						if clicked_selected && tool_data.last_clicked_point_was_selected {
							shape_editor.selected_shape_state.entry(layer).or_default().deselect_point(nearest_point);
						} else {
							shape_editor.selected_shape_state.entry(layer).or_default().select_point(nearest_point);
						}
						responses.add(OverlaysMessage::Draw);
					}
					if !drag_occurred && !extend_selection && clicked_selected {
						if tool_data.selection_before_retract_or_spread.is_empty() {
							let mut saved_points = HashMap::new();
							for (layer, state) in &shape_editor.selected_shape_state {
								saved_points.insert(*layer, state.selected_points().collect::<Vec<_>>());
							}
							tool_data.selection_before_retract_or_spread = saved_points;
						}

						shape_editor.deselect_all_points();
						shape_editor.deselect_all_segments();

						shape_editor.selected_shape_state.entry(layer).or_default().select_point(nearest_point);

						responses.add(OverlaysMessage::Draw);
					}
				}
				// Segment editing mode
				else if let Some(nearest_segment) = nearest_segment {
					if segment_mode {
						let clicked_selected = shape_editor.selected_segments().any(|&segment| segment == nearest_segment.segment());
						if !drag_occurred && extend_selection {
							if clicked_selected && tool_data.last_clicked_segment_was_selected {
								shape_editor
									.selected_shape_state
									.entry(nearest_segment.layer())
									.or_default()
									.deselect_segment(nearest_segment.segment());

								// If in segment editing mode only, and upon deselecting a segment, we deselect its anchors, except one another selected segment ends at
								if segment_mode && !point_mode {
									let vector = document.network_interface.compute_modified_vector(nearest_segment.layer());
									let state = shape_editor.selected_shape_state.entry(nearest_segment.layer()).or_default();
									for point_id in nearest_segment.points() {
										let shared = vector
											.as_ref()
											.is_some_and(|vector| vector.all_connected(point_id).any(|handle| state.is_segment_selected(handle.segment)));
										if !shared {
											state.deselect_point(ManipulatorPointId::Anchor(point_id));
										}
									}
								}
							} else {
								shape_editor.selected_shape_state.entry(nearest_segment.layer()).or_default().select_segment(nearest_segment.segment());
							}

							responses.add(OverlaysMessage::Draw);
						}
						if !drag_occurred && !extend_selection && clicked_selected {
							shape_editor.deselect_all_segments();
							shape_editor.deselect_all_points();
							shape_editor.selected_shape_state.entry(nearest_segment.layer()).or_default().select_segment(nearest_segment.segment());

							responses.add(OverlaysMessage::Draw);
						}
					}

					// If only in segment select mode, we also select both endpoints of the clicked segment, unless the click deselected it
					let point_mode = tool_options.path_editing_mode.point_editing_mode;
					let state = shape_editor.selected_shape_state.entry(nearest_segment.layer()).or_default();
					if !point_mode && state.is_segment_selected(nearest_segment.segment()) {
						let [start, end] = nearest_segment.points();
						state.select_point(ManipulatorPointId::Anchor(start));
						state.select_point(ManipulatorPointId::Anchor(end));
					}
				}
				// Deselect all points if the user clicks the filled region of the shape
				else if tool_data.drag_start_pos.distance(input.mouse.position) <= DRAG_THRESHOLD {
					shape_editor.deselect_all_points();
					shape_editor.deselect_all_segments();
				}

				if tool_data.temporary_smooth_handles {
					tool_data.temporary_smooth_handles = false;
				}

				// Releasing the drag during Alt's hold keeps where it left the handles but leaves them sharp
				if let Some(TemporarilySymmetricHandles { layer, handles, .. }) = tool_data.temporarily_symmetric.take() {
					let modification_type = VectorModificationType::SetSmoothPair { handles, smooth: false };
					responses.add(GraphOperationMessage::Vector { layer, modification_type });
				}

				if tool_data.handle_drag_toggle && drag_occurred {
					shape_editor.deselect_all_points();
					shape_editor.deselect_all_segments();

					for (layer, (selected_points, selected_segments)) in &tool_data.saved_selection_before_handle_drag {
						let Some(state) = shape_editor.selected_shape_state.get_mut(layer) else { continue };
						selected_points.iter().for_each(|point| state.select_point(*point));
						selected_segments.iter().for_each(|segment| state.select_segment(*segment));
					}

					tool_data.saved_selection_before_handle_drag.clear();
					tool_data.handle_drag_toggle = false;
				}

				tool_data.alt_dragging_from_anchor = false;
				tool_data.alt_clicked_on_anchor = false;
				tool_data.angle_locked = false;

				if tool_data.select_anchor_toggled {
					shape_editor.deselect_all_points();
					shape_editor.select_points_by_layer_and_id(&tool_data.saved_points_before_anchor_select_toggle);
					tool_data.remove_saved_points();
					tool_data.select_anchor_toggled = false;
				}

				tool_data.sliding_point_info = None;

				// Close the transaction the press opened, which adds no undo step when nothing changed, as for a plain click
				responses.add(DocumentMessage::EndTransaction);
				responses.add(PathToolMessage::SelectedPointUpdated);
				responses.add(OverlaysMessage::Draw);
				tool_data.opposite_handle_position = None;
				tool_data.opposing_handle_lengths = None;

				PathToolFsmState::Ready
			}

			// Delete key
			(_, PathToolMessage::Delete) => {
				// With no points or segments to delete, Delete removes the selected layers as it does with every other tool
				if shape_editor.selected_points().next().is_none() && shape_editor.selected_segments().next().is_none() {
					responses.add(DocumentMessage::DeleteSelectedLayers);
					return PathToolFsmState::Ready;
				}

				// Delete the selected points and clean up overlays
				let point_mode = tool_options.path_editing_mode.point_editing_mode;
				let segment_mode = tool_options.path_editing_mode.segment_editing_mode;
				let only_segment_mode = segment_mode && !point_mode;

				let transaction_started = shape_editor.delete_selected_segments(document, responses, true);
				if only_segment_mode {
					shape_editor.delete_hanging_selected_anchors(document, responses, !transaction_started);
				} else {
					shape_editor.delete_selected_points(document, responses, !transaction_started);
				}
				responses.add(PathToolMessage::SelectionChanged);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::BreakPath) => {
				shape_editor.break_path_at_selected_point(document, responses);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::ReversePathFlows) => {
				shape_editor.reverse_selected_path_flows(document, responses);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::DeleteAndBreakPath) => {
				shape_editor.delete_point_and_break_path(document, responses);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::ClosePath) => {
				responses.add(DocumentMessage::AddTransaction);
				shape_editor.close_selected_path(document, responses);
				responses.add(DocumentMessage::EndTransaction);

				responses.add(OverlaysMessage::Draw);

				self
			}
			(_, PathToolMessage::ConnectPointsByPosition { layer, start_position, end_position }) => {
				// Get the merged vector
				let Some(vector) = document.network_interface.compute_modified_vector(layer) else {
					return self;
				};

				// Find points by their positions (with small tolerance for floating point comparison)
				const POSITION_TOLERANCE: f64 = 1e-6;

				let mut start_point_id = None;
				let mut end_point_id = None;

				// Get the merged layer's transform to convert local positions to document space
				let layer_transform = document.metadata().transform_to_document(layer);

				for (point_id, local_pos) in vector.anchors() {
					// Transform the local position to document space for comparison
					let doc_pos = layer_transform.transform_point2(local_pos);

					let start_distance = (doc_pos - start_position).length();
					let end_distance = (doc_pos - end_position).length();

					if start_point_id.is_none() && start_distance < POSITION_TOLERANCE {
						start_point_id = Some(point_id);
					}
					if end_point_id.is_none() && end_distance < POSITION_TOLERANCE {
						end_point_id = Some(point_id);
					}
					if start_point_id.is_some() && end_point_id.is_some() {
						break;
					}
				}

				if let (Some(start_id), Some(end_id)) = (start_point_id, end_point_id) {
					// Create segment directly
					responses.add(DocumentMessage::StartTransaction);

					let segment_id = SegmentId::generate();
					let modification_type = VectorModificationType::InsertSegment {
						id: segment_id,
						points: [end_id, start_id],
						handles: [None, None],
					};

					responses.add(GraphOperationMessage::Vector { layer, modification_type });
					responses.add(DocumentMessage::EndTransaction);
					responses.add(OverlaysMessage::Draw);
				}

				self
			}
			(_, PathToolMessage::StartSlidingPoint) => {
				responses.add(DocumentMessage::StartTransaction);
				if tool_data.start_sliding_point(shape_editor, document) {
					PathToolFsmState::SlidingPoint
				} else {
					PathToolFsmState::Ready
				}
			}
			(_, PathToolMessage::Copy) => {
				// TODO: Add support for selected segments

				let mut buffer = Vec::new();

				for (&layer, layer_selection_state) in &shape_editor.selected_shape_state {
					if layer_selection_state.is_empty() {
						continue;
					}

					let Some(old_vector) = document.network_interface.compute_modified_vector(layer) else { continue };

					// Also get the transform node that is applied on the layer if it exists
					let transform = document.metadata().transform_to_document(layer);

					let mut new_vector = WorkingVector::default();

					let mut selected_points_by_segment = HashSet::new();
					old_vector
						.segment_iter()
						.filter(|(segment, _, _, _)| layer_selection_state.is_segment_selected(*segment))
						.for_each(|(_, _, start, end)| {
							selected_points_by_segment.insert(start);
							selected_points_by_segment.insert(end);
						});

					// Add all the selected points
					for (point, position) in old_vector.anchors() {
						if layer_selection_state.is_point_selected(ManipulatorPointId::Anchor(point)) || selected_points_by_segment.contains(&point) {
							new_vector.point_ids.push(point);
							new_vector.point_positions.push(position);
						}
					}

					let find_index = |new_vector: &WorkingVector, id: PointId| new_vector.point_ids.iter().position(|&point_id| point_id == id);
					let path_beginnings = old_vector.path_beginnings();

					// Add segments which have selected ends
					for (segment_id, segment, start, end) in old_vector.segment_iter() {
						let both_ends_selected = layer_selection_state.is_point_selected(ManipulatorPointId::Anchor(start)) && layer_selection_state.is_point_selected(ManipulatorPointId::Anchor(end));

						let segment_selected = layer_selection_state.is_segment_selected(segment_id);

						if both_ends_selected || segment_selected {
							let Some((start_index, end_index)) = find_index(&new_vector, start).zip(find_index(&new_vector, end)) else {
								error!("Point does not exist in the copied selection");
								return PathToolFsmState::Ready;
							};
							new_vector.segment_ids.push(segment_id);
							new_vector.segment_start.push(start_index);
							new_vector.segment_end.push(end_index);
							new_vector.segment_handles.push(segment_to_handles(&segment));
							new_vector.segment_begins_path.push(path_beginnings.contains(&segment_id));
						}
					}

					for handles in old_vector.smooth_pairs() {
						if new_vector.segment_ids.contains(&handles[0].segment) && new_vector.segment_ids.contains(&handles[1].segment) {
							new_vector.smooth_pairs.push(handles);
						}
					}

					// The clipboard stores a modification that rebuilds the copied selection from nothing
					let (mut copied, mut copied_paths) = (Vector::default(), List::new());
					new_vector.reweave(&mut copied, &mut copied_paths);
					buffer.push((layer, VectorModification::create_from_vector(&copied, &copied_paths), transform));
				}

				responses.add(ClipboardMessage::WriteItems {
					items: vec![ApplicationDataItem::Vector(buffer)],
				});

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::Cut) => {
				responses.add(PathToolMessage::Copy);
				// Delete the selected points/segments
				responses.add(PathToolMessage::DeleteSelected);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::Paste { paths }) => {
				shape_editor.deselect_all_points();
				responses.add(DocumentMessage::AddTransaction);
				let mut new_layers = Vec::new();
				for (layer, new_vector, transform) in paths {
					// If layer is not selected then create a new selected layer
					let layer = if shape_editor.selected_shape_state.contains_key(&layer) {
						layer
					} else {
						let Some(node_type) = resolve_proto_node_type(graphene_std::vector::path::IDENTIFIER) else {
							error!("Could not resolve node type for Path");
							continue;
						};
						let nodes = vec![(NodeId(0), node_type.default_node_template())];

						let parent = document.new_layer_parent(false);

						let layer = graph_modification_utils::new_custom(NodeId::new(), nodes, parent, responses);

						// Defaults chosen because the pasted geometry has no inherent associated style
						let color = Some(Color::BLACK);
						let stroke = graphene_std::vector::style::Stroke::new(DEFAULT_STROKE_WIDTH);
						responses.add(GraphOperationMessage::StrokeSet { layer, color, stroke });

						responses.add(GraphOperationMessage::FillColorSet { layer, color: Some(Color::WHITE) });

						new_layers.push(layer);

						responses.add(GraphOperationMessage::TransformSet {
							layer,
							transform,
							transform_in: TransformIn::Local,
							skip_rerender: false,
						});

						layer
					};

					// Materialize the copied snapshot so its points and segments can replay with fresh IDs
					let (mut pasted_vector, mut pasted_paths) = (Vector::default(), List::new());
					new_vector.apply(&mut pasted_vector, &mut pasted_paths);
					let pasted = VectorGeometry::new(pasted_vector, pasted_paths);

					// Create new point IDs and add those into the existing vector content
					let mut points_map = HashMap::new();
					for (point, position) in pasted.anchors() {
						let new_point_id = PointId::generate();
						points_map.insert(point, new_point_id);

						let modification_type = VectorModificationType::InsertPoint { id: new_point_id, position };

						responses.add(GraphOperationMessage::Vector { layer, modification_type });
					}

					// Create new segment IDs and add the segments into the existing vector content
					let mut segments_map = HashMap::new();
					let path_beginnings = pasted.path_beginnings();
					for (segment_id, bezier, start, end) in pasted.segment_iter() {
						let new_segment_id = SegmentId::generate();

						segments_map.insert(segment_id, new_segment_id);

						let points = pathseg_points(bezier);
						let handles = [points.p1.map(|handle| handle - points.p0), points.p2.map(|handle| handle - points.p3)];

						let points = [points_map[&start], points_map[&end]];
						let modification_type = VectorModificationType::InsertSegment { id: new_segment_id, points, handles };

						responses.add(GraphOperationMessage::Vector { layer, modification_type });

						// Every pasted path stays a path of its own, even where it sets out from the end of another
						if path_beginnings.contains(&segment_id) {
							let modification_type = VectorModificationType::SetPathBreak {
								segment: new_segment_id,
								breaks: true,
							};
							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}

					// Carry over the smooth pairs
					for handles in pasted.smooth_pairs() {
						let to_new_handle = |handle: HandleId| -> HandleId {
							HandleId {
								ty: handle.ty,
								segment: segments_map[&handle.segment],
							}
						};
						let new_handles = [to_new_handle(handles[0]), to_new_handle(handles[1])];
						let modification_type = VectorModificationType::SetSmoothPair { handles: new_handles, smooth: true };

						responses.add(GraphOperationMessage::Vector { layer, modification_type });
					}

					shape_editor.selected_shape_state.entry(layer).or_insert(Default::default());

					// Set selection to newly inserted points
					let Some(state) = shape_editor.selected_shape_state.get_mut(&layer) else {
						error!("No state for layer: {layer:?}");
						continue;
					};

					// If point editing mode is enabled, select all the pasted points
					if tool_options.path_editing_mode.point_editing_mode {
						points_map.values().for_each(|point| state.select_point(ManipulatorPointId::Anchor(*point)));
					}
					// If segment editing mode is enabled, select all the pasted segments
					if tool_options.path_editing_mode.segment_editing_mode {
						segments_map.values().for_each(|segment| state.select_segment(*segment));
					}
				}

				// If there are new layers created, we need to center them in the viewport
				if !new_layers.is_empty() {
					responses.add(Message::Defer(DeferMessage::AfterGraphRun {
						messages: vec![PortfolioMessage::CenterLayers { layers: new_layers }.into()],
					}));
				}

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::DeleteSelected) => {
				// Delete the selected points and segments
				let deleted_some_point = shape_editor.delete_point_and_break_path(document, responses);
				shape_editor.delete_selected_segments(document, responses, !deleted_some_point);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::Duplicate) => {
				responses.add(DocumentMessage::AddTransaction);

				// Copy the existing selected geometry and paste it in the existing layers
				for (layer, layer_selection_state) in shape_editor.selected_shape_state.clone() {
					if layer_selection_state.is_empty() {
						continue;
					}
					let Some(old_vector) = document.network_interface.compute_modified_vector(layer) else {
						continue;
					};

					// Add all the selected points
					let mut selected_points_by_segment = HashSet::new();
					old_vector
						.segment_iter()
						.filter(|(segment, _, _, _)| layer_selection_state.is_segment_selected(*segment))
						.for_each(|(_, _, start, end)| {
							selected_points_by_segment.insert(start);
							selected_points_by_segment.insert(end);
						});

					let mut points_map = HashMap::new();
					for (point, position) in old_vector.anchors() {
						// TODO: Either the point is selected or it is an endpoint of a selected segment

						if layer_selection_state.is_point_selected(ManipulatorPointId::Anchor(point)) || selected_points_by_segment.contains(&point) {
							// Insert the same point with a new id
							let new_id = PointId::generate();
							points_map.insert(point, new_id);

							let modification_type = VectorModificationType::InsertPoint { id: new_id, position };

							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}

					let mut segments_map = HashMap::new();
					let path_beginnings = old_vector.path_beginnings();

					for (segment_id, bezier, start, end) in old_vector.segment_iter() {
						let both_ends_selected = layer_selection_state.is_point_selected(ManipulatorPointId::Anchor(start)) && layer_selection_state.is_point_selected(ManipulatorPointId::Anchor(end));

						let segment_selected = layer_selection_state.is_segment_selected(segment_id);

						if both_ends_selected || segment_selected {
							let new_id = SegmentId::generate();
							segments_map.insert(segment_id, new_id);

							let points = pathseg_points(bezier);
							let handles = [points.p1.map(|handle| handle - points.p0), points.p2.map(|handle| handle - points.p3)];

							let points = [points_map[&start], points_map[&end]];
							let modification_type = VectorModificationType::InsertSegment { id: new_id, points, handles };

							responses.add(GraphOperationMessage::Vector { layer, modification_type });

							// Every duplicated path stays a path of its own, even where it sets out from the end of another
							if path_beginnings.contains(&segment_id) {
								let modification_type = VectorModificationType::SetPathBreak { segment: new_id, breaks: true };
								responses.add(GraphOperationMessage::Vector { layer, modification_type });
							}
						}
					}

					for handles in old_vector.smooth_pairs() {
						let to_new_handle = |handle: HandleId| -> HandleId {
							HandleId {
								ty: handle.ty,
								segment: segments_map[&handle.segment],
							}
						};

						if segments_map.contains_key(&handles[0].segment) && segments_map.contains_key(&handles[1].segment) {
							let new_handles = [to_new_handle(handles[0]), to_new_handle(handles[1])];
							let modification_type = VectorModificationType::SetSmoothPair { handles: new_handles, smooth: true };

							responses.add(GraphOperationMessage::Vector { layer, modification_type });
						}
					}

					shape_editor.deselect_all_points();
					shape_editor.deselect_all_segments();

					// Set selection to newly inserted points and segments
					let Some(state) = shape_editor.selected_shape_state.get_mut(&layer) else {
						error!("No state for layer: {layer:?}");
						continue;
					};
					if tool_options.path_editing_mode.point_editing_mode {
						points_map.values().for_each(|point| state.select_point(ManipulatorPointId::Anchor(*point)));
					}
					if tool_options.path_editing_mode.segment_editing_mode {
						segments_map.values().for_each(|segment| state.select_segment(*segment));
					}
				}

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::DoubleClick { extend_selection, shrink_selection }) => {
				// Double-clicked on a point (retract or spread its handles)
				let nearest_point = shape_editor.find_nearest_point_indices(&document.network_interface, input.mouse.position, SELECTION_THRESHOLD);

				let mut get_drill_through_layer = || -> Option<LayerNodeIdentifier> {
					let drill_through_layers = document.click_list_no_parents(input, viewport).collect::<Vec<LayerNodeIdentifier>>();
					if drill_through_layers.is_empty() {
						tool_data.reset_drill_through_cycle();
						None
					} else {
						tool_data.drill_through_cycle_count = drill_through_layers.len();
						let cycle_index = tool_data.next_drill_through_cycle(input.mouse.position);
						let layer = drill_through_layers.get(cycle_index);
						if cycle_index == 0 { drill_through_layers.first().copied() } else { layer.copied() }
					}
				};

				if nearest_point.is_some() {
					// Retract the selected points' handles, or spread them if they're already retracted
					if !tool_data.double_click_handled && tool_data.drag_start_pos.distance(input.mouse.position) <= DRAG_THRESHOLD {
						responses.add(DocumentMessage::StartTransaction);

						shape_editor.select_points_by_layer_and_id(&tool_data.selection_before_retract_or_spread);
						shape_editor.retract_or_spread_selected_handles(&document.network_interface, responses);
						tool_data.selection_before_retract_or_spread.clear();

						responses.add(DocumentMessage::EndTransaction);
						responses.add(DeferMessage::AfterGraphRun {
							messages: vec![PathToolMessage::SelectedPointUpdated.into()],
						});
					}

					return PathToolFsmState::Ready;
				}
				// Double-clicked on a filled region
				else if let Some(layer) = &get_drill_through_layer() {
					let extend_selection = input.keyboard.get(extend_selection as usize);
					let shrink_selection = input.keyboard.get(shrink_selection as usize);

					if shape_editor.is_selected_layer(*layer) {
						if extend_selection && !tool_data.first_selected_with_single_click {
							responses.add(NodeGraphMessage::SelectedNodesRemove { nodes: vec![layer.to_node()] });

							if let Some(selection) = &tool_data.stored_selection {
								let mut selection = selection.clone();
								selection.remove(layer);
								shape_editor.selected_shape_state = selection;
								tool_data.stored_selection = None;
							}
						} else if shrink_selection && !tool_data.first_selected_with_single_click {
							// Only deselect all the points of the double clicked layer
							if let Some(selection) = &tool_data.stored_selection {
								let selection = selection.clone();
								shape_editor.selected_shape_state = selection;
								tool_data.stored_selection = None;
							}

							let state = shape_editor.selected_shape_state.get_mut(layer).expect("No state for selected layer");
							state.deselect_all_points_in_layer();
							state.deselect_all_segments_in_layer();
						} else if !tool_data.first_selected_with_single_click {
							// Select according to the selected editing mode
							let point_editing_mode = tool_options.path_editing_mode.point_editing_mode;
							let segment_editing_mode = tool_options.path_editing_mode.segment_editing_mode;
							shape_editor.select_connected(document, *layer, input.mouse.position, point_editing_mode, segment_editing_mode);

							// Select all the other layers back again
							if let Some(selection) = &tool_data.stored_selection {
								let mut selection = selection.clone();
								selection.remove(layer);

								for (layer, state) in selection {
									shape_editor.selected_shape_state.insert(layer, state);
								}
								tool_data.stored_selection = None;
							}
						}

						// If it was the very first click without there being an existing selection,
						// then the single-click behavior and double-click behavior should not collide
						tool_data.first_selected_with_single_click = false;
					} else if extend_selection {
						responses.add(NodeGraphMessage::SelectedNodesAdd { nodes: vec![layer.to_node()] });

						if let Some(selection) = &tool_data.stored_selection {
							shape_editor.selected_shape_state = selection.clone();
							tool_data.stored_selection = None;
						}
					} else {
						responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });
					}

					responses.add(OverlaysMessage::Draw);
				}
				// Double clicked on the background
				else {
					responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![] });
				}

				PathToolFsmState::Ready
			}
			(PathToolFsmState::Drawing { .. }, PathToolMessage::Abort) => {
				tool_data.abort_drawing(document, responses);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::Abort) => {
				tool_data.end_molding();
				responses.add(OverlaysMessage::Draw);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::NudgeSelectedPoints { delta_x, delta_y }) => {
				// The move is given turned with the canvas tilt, like the nudge itself
				let translation = nudge_translation(document, DVec2::new(delta_x, delta_y), selected_positions_in_document(shape_editor, document));
				let delta = DVec2::from_angle(document.document_ptz.tilt()).rotate(translation);

				// Like a drag without Alt, a nudged handle turns its smooth partner without making it the same length
				shape_editor.move_selected_points_and_segments(None, document, delta, false, false, false, tool_data.opposite_handle_position, false, responses);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::SelectAll) => {
				shape_editor.select_all_anchors_in_selected_layers(document);

				let point_editing_mode = tool_options.path_editing_mode.point_editing_mode;
				let segment_editing_mode = tool_options.path_editing_mode.segment_editing_mode;

				if point_editing_mode {
					shape_editor.select_all_anchors_in_selected_layers(document);
				}
				if segment_editing_mode {
					shape_editor.select_all_segments_in_selected_layers(document);
				}

				responses.add(OverlaysMessage::Draw);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::DeselectAllSelected) => {
				shape_editor.deselect_all_points();
				shape_editor.deselect_all_segments();

				responses.add(OverlaysMessage::Draw);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::GrowSelection) => {
				shape_editor.grow_selection_along_topology(document);

				responses.add(OverlaysMessage::Draw);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::ShrinkSelection) => {
				shape_editor.shrink_selection_along_topology(document);

				responses.add(OverlaysMessage::Draw);

				PathToolFsmState::Ready
			}
			(_, PathToolMessage::SelectedPointXChanged { new_x }) => {
				if let Some(&SingleSelectedPoint { coordinates, id, layer, .. }) = tool_data.selection_status.as_one() {
					shape_editor.reposition_control_point(&id, &document.network_interface, DVec2::new(new_x, coordinates.y), layer, responses);
				}
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::SelectedPointYChanged { new_y }) => {
				if let Some(&SingleSelectedPoint { coordinates, id, layer, .. }) = tool_data.selection_status.as_one() {
					shape_editor.reposition_control_point(&id, &document.network_interface, DVec2::new(coordinates.x, new_y), layer, responses);
				}
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::SelectedPointUpdated) => {
				tool_data.dragging_state = DraggingState {
					point_select_state: shape_editor.get_dragging_state(&document.network_interface),
					handle_smoothness: shape_editor.selected_handle_smoothness(&document.network_interface),
				};

				let old = tool_data.make_path_editable_is_allowed;
				tool_data.make_path_editable_is_allowed = make_path_editable_is_allowed(&mut document.network_interface).is_some();
				tool_data.update_selection_status(shape_editor, document);

				if old != tool_data.make_path_editable_is_allowed {
					responses.add(MenuBarMessage::SendLayout);
				}

				self
			}
			(_, PathToolMessage::ManipulatorMakeHandlesSmooth) => {
				responses.add(DocumentMessage::StartTransaction);
				shape_editor.convert_selected_manipulators_to_smooth_handles(responses, document);
				responses.add(DocumentMessage::EndTransaction);
				responses.add(PathToolMessage::SelectionChanged);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::ManipulatorMakeHandlesSharp) => {
				responses.add(DocumentMessage::StartTransaction);
				shape_editor.break_selected_smooth_handles(&document.network_interface, responses);
				responses.add(DocumentMessage::EndTransaction);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::RetractHandles) => {
				responses.add(DocumentMessage::StartTransaction);
				shape_editor.retract_selected_handles(&document.network_interface, responses);
				responses.add(DocumentMessage::EndTransaction);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::SpreadHandles) => {
				responses.add(DocumentMessage::StartTransaction);
				shape_editor.spread_selected_handles(&document.network_interface, responses);
				responses.add(DocumentMessage::EndTransaction);
				PathToolFsmState::Ready
			}
			(_, PathToolMessage::SetPivot { position }) => {
				responses.add(DocumentMessage::StartTransaction);

				tool_data.pivot_gizmo.pivot.last_non_none_reference_point = position;
				let position: Option<DVec2> = position.into();
				tool_data.pivot_gizmo.pivot.set_normalized_position(position.unwrap());
				let pivot_gizmo = tool_data.pivot_gizmo();
				responses.add(TransformLayerMessage::SetPivotGizmo { pivot_gizmo });
				responses.add(NodeGraphMessage::RunDocumentGraph);

				self
			}
			(_, _) => PathToolFsmState::Ready,
		}
	}

	fn update_hints(&self, _document: &DocumentMessageHandler, _responses: &mut VecDeque<Message>) {
		// Moved logic to update_dynamic_hints
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Default });
	}
}

#[derive(Debug, PartialEq, Default)]
enum SelectionStatus {
	#[default]
	None,
	One(SingleSelectedPoint),
	Multiple(MultipleSelectedPoints),
}

impl SelectionStatus {
	fn as_one(&self) -> Option<&SingleSelectedPoint> {
		match self {
			SelectionStatus::One(one) => Some(one),
			_ => None,
		}
	}

	fn handle_smoothness(&self) -> Option<HandleSmoothness> {
		match self {
			Self::None => None,
			Self::One(one) => Some(one.handle_smoothness),
			Self::Multiple(multiple) => multiple.handle_smoothness,
		}
	}
}

#[derive(Debug, PartialEq)]
struct MultipleSelectedPoints {
	handle_smoothness: Option<HandleSmoothness>,
}

#[derive(Debug, PartialEq)]
struct SingleSelectedPoint {
	coordinates: DVec2,
	id: ManipulatorPointId,
	layer: LayerNodeIdentifier,
	handle_smoothness: HandleSmoothness,
}

/// Sets the cumulative description of the selected points: if `None` are selected, if `One` is selected, or if `Multiple` are selected.
/// Applies to any selected points, whether they are anchors or handles; and whether they are from a single shape or across multiple shapes.
fn get_selection_status(network_interface: &NodeNetworkInterface, shape_state: &mut ShapeState) -> SelectionStatus {
	let mut selection_layers = shape_state.selected_shape_state.iter().map(|(k, v)| (*k, v.selected_points_count()));
	let total_selected_points = selection_layers.clone().map(|(_, v)| v).sum::<usize>();

	// Check to see if only one manipulator group in a single shape is selected
	if total_selected_points == 1 {
		let Some(layer) = selection_layers.find(|(_, v)| *v > 0).map(|(k, _)| k) else {
			return SelectionStatus::None;
		};
		let Some(vector) = network_interface.compute_modified_vector(layer) else {
			return SelectionStatus::None;
		};
		let Some(&point) = shape_state.selected_points().next() else {
			return SelectionStatus::None;
		};
		let Some(local_position) = vector.position_of(point) else {
			return SelectionStatus::None;
		};

		let coordinates = network_interface
			.document_metadata()
			.transform_to_document_if_feeds(layer, network_interface)
			.transform_point2(local_position);
		let handle_smoothness = if vector.is_smooth(point) { HandleSmoothness::Smooth } else { HandleSmoothness::Sharp };

		return SelectionStatus::One(SingleSelectedPoint {
			coordinates,
			layer,
			id: point,
			handle_smoothness,
		});
	};

	// Check to see if multiple manipulator groups are selected
	if total_selected_points > 1 {
		return SelectionStatus::Multiple(MultipleSelectedPoints {
			handle_smoothness: shape_state.selected_handle_smoothness(network_interface),
		});
	}

	SelectionStatus::None
}

fn calculate_lock_angle(
	tool_data: &mut PathToolData,
	shape_state: &mut ShapeState,
	responses: &mut VecDeque<Message>,
	document: &DocumentMessageHandler,
	vector: &VectorGeometry,
	handle_id: ManipulatorPointId,
	tangent_to_neighboring_tangents: bool,
) -> Option<f64> {
	let anchor = vector.anchor_of(handle_id)?;
	let anchor_position = vector.position_from_id(anchor);
	let current_segment = handle_id.get_segment();
	let points_connected = vector.connected_count(anchor);

	let (anchor_position, segment) = anchor_position.zip(current_segment)?;
	if points_connected == 1 {
		calculate_segment_angle(anchor, segment, vector, false)
	} else {
		let opposite_handle = vector
			.handle_pair_of(handle_id)
			.iter()
			.flatten()
			.find(|&h| h.to_manipulator_point() != handle_id)
			.copied()
			.map(|h| h.to_manipulator_point());
		let opposite_handle_position = opposite_handle.and_then(|h| vector.position_of(h)).filter(|pos| (pos - anchor_position).length() > 1e-6);

		if let Some(opposite_pos) = opposite_handle_position {
			if !vector.is_smooth(handle_id) {
				shape_state.convert_selected_manipulators_to_smooth_handles(responses, document);
				tool_data.temporary_smooth_handles = true;
			}
			if let Some(angle) = DVec2::X.try_angle_to(opposite_pos - anchor_position) {
				return Some(angle);
			}
		}
		let angle_1 = vector
			.adjacent_segment(&handle_id)
			.and_then(|(_, adjacent_segment)| calculate_segment_angle(anchor, adjacent_segment, vector, false));

		let angle_2 = calculate_segment_angle(anchor, segment, vector, false);

		match (angle_1, angle_2) {
			(Some(angle_1), Some(angle_2)) => {
				let angle = Some((angle_1 + angle_2) / 2.);
				if tangent_to_neighboring_tangents {
					angle.map(|angle| angle + std::f64::consts::FRAC_PI_2)
				} else {
					angle
				}
			}
			(Some(angle_1), None) => Some(angle_1),
			(None, Some(angle_2)) => Some(angle_2),
			(None, None) => None,
		}
	}
}

/// The position of the one unselected anchor joined to `anchor`, if the segment joining them has no handles to bend it as `anchor` moves.
fn unselected_neighbor_joined_straight(anchor: PointId, state: &SelectedLayerState, vector: &VectorGeometry) -> Option<DVec2> {
	let mut unselected = vector.connected_points(anchor).filter(|&neighbor| !state.is_point_selected(ManipulatorPointId::Anchor(neighbor)));
	let (Some(neighbor), None) = (unselected.next(), unselected.next()) else { return None };

	let (_, segment, _, _) = vector
		.segment_iter()
		.find(|&(_, _, start, end)| [start, end] == [anchor, neighbor] || [start, end] == [neighbor, anchor])?;
	let points = pathseg_points(segment);
	let zero_length = |handle: Option<DVec2>, end: DVec2| handle.is_none_or(|handle| handle.abs_diff_eq(end, 1e-6));
	if !zero_length(points.p1, points.p0) || !zero_length(points.p2, points.p3) {
		return None;
	}

	vector.position_from_id(neighbor)
}

/// The document positions of the selected points, along with both ends of each selected segment.
fn selected_positions_in_document(shape_editor: &ShapeState, document: &DocumentMessageHandler) -> impl Iterator<Item = DVec2> {
	shape_editor.selected_shape_state.iter().flat_map(|(&layer, state)| {
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else {
			return Vec::new();
		};
		let to_document = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);

		let selected_points = state.selected_points().filter(|point| !shape_editor.is_point_ignored(point));
		let segment_ends = vector
			.segment_iter()
			.filter(|&(segment, ..)| state.is_segment_selected(segment))
			.flat_map(|(_, _, start, end)| [start, end]);
		let positions = selected_points.filter_map(|point| vector.position_of(point));
		let positions = positions.chain(segment_ends.filter_map(|point| vector.position_from_id(point)));

		positions.map(|position| to_document.transform_point2(position)).collect()
	})
}

fn check_handle_over_adjacent_anchor(handle_id: ManipulatorPointId, vector: &VectorGeometry) -> Option<PointId> {
	let (anchor, handle_position) = vector.anchor_of(handle_id).zip(vector.position_of(handle_id))?;

	let check_if_close = |point_id: &PointId| {
		let Some(anchor_position) = vector.position_from_id(*point_id) else {
			return false;
		};
		(anchor_position - handle_position).length() < 10.
	};

	vector.connected_points(anchor).find(check_if_close)
}
fn calculate_adjacent_anchor_tangent(currently_dragged_handle: ManipulatorPointId, anchor: Option<PointId>, adjacent_anchor: Option<PointId>, vector: &VectorGeometry) -> (Option<f64>, Option<DVec2>) {
	// Early return if no anchor or no adjacent anchors

	let Some((dragged_handle_anchor, adjacent_anchor)) = anchor.zip(adjacent_anchor) else {
		return (None, None);
	};
	let adjacent_anchor_position = vector.position_from_id(adjacent_anchor);

	let handles: Vec<_> = vector.all_connected(adjacent_anchor).filter(|handle| vector.handle_length(*handle) > 1e-6).collect();

	match handles.len() {
		0 => {
			// Find non-shared segments
			let non_shared_segment: Vec<_> = vector
				.segment_iter()
				.filter_map(|(segment_id, _, start, end)| {
					let touches_adjacent = start == adjacent_anchor || end == adjacent_anchor;
					let shares_with_dragged = start == dragged_handle_anchor || end == dragged_handle_anchor;

					if touches_adjacent && !shares_with_dragged { Some(segment_id) } else { None }
				})
				.collect();

			match non_shared_segment.first() {
				Some(&segment) => {
					let angle = calculate_segment_angle(adjacent_anchor, segment, vector, true);
					(angle, adjacent_anchor_position)
				}
				None => (None, None),
			}
		}

		1 => {
			let segment = handles[0].segment;
			let angle = calculate_segment_angle(adjacent_anchor, segment, vector, true);
			(angle, adjacent_anchor_position)
		}

		2 => {
			// Use the angle formed by the handle of the shared segment relative to its associated anchor point.
			let Some(shared_segment_handle) = handles
				.iter()
				.find(|handle| handle.opposite().to_manipulator_point() == currently_dragged_handle)
				.map(|handle| handle.to_manipulator_point())
			else {
				return (None, None);
			};

			let angle = vector
				.position_of(shared_segment_handle)
				.zip(adjacent_anchor_position)
				.and_then(|(handle, anchor)| DVec2::X.try_angle_to(handle - anchor));

			(angle, adjacent_anchor_position)
		}

		_ => (None, None),
	}
}

fn update_dynamic_hints(
	state: PathToolFsmState,
	responses: &mut VecDeque<Message>,
	shape_editor: &mut ShapeState,
	document: &DocumentMessageHandler,
	tool_data: &PathToolData,
	tool_options: &PathToolOptions,
	position: DVec2,
) {
	let hint_data = match state {
		PathToolFsmState::Ready => {
			// Show point sliding hints only when there is an anchor with smooth handles selected
			let single_anchor_selected = shape_editor.selected_points().count() == 1 && shape_editor.selected_points().any(|point| matches!(point, ManipulatorPointId::Anchor(_)));
			let at_least_one_anchor_selected = shape_editor.selected_points().any(|point| matches!(point, ManipulatorPointId::Anchor(_)));
			let at_least_one_point_selected = shape_editor.selected_points().count() >= 1;

			let mut single_smooth_anchor_selected = false;
			if single_anchor_selected
				&& let (Some(anchor), Some(layer)) = (
					shape_editor.selected_points().next(),
					document.network_interface.selected_nodes().selected_layers(document.metadata()).next(),
				)
				&& let Some(vector) = document.network_interface.compute_modified_vector(layer)
			{
				single_smooth_anchor_selected = vector.is_smooth(*anchor)
			}

			let drag_selected_hints = vec![HintInfo::mouse(MouseMotion::LmbDrag, "Drag Selected")];
			let mut delete_selected_hints = vec![HintInfo::keys([Key::Backspace], "Delete Selected")];

			if at_least_one_anchor_selected {
				delete_selected_hints.push(HintInfo::keys([Key::Accel], "No Dissolve").prepend_plus());
				delete_selected_hints.push(HintInfo::keys([Key::Shift], "Cut Anchor").prepend_plus());
			}

			let segment_edit = tool_options.path_editing_mode.segment_editing_mode;
			let point_edit = tool_options.path_editing_mode.point_editing_mode;

			let hovering_segment = tool_data.segment.is_some();
			let hovering_point = shape_editor
				.find_nearest_visible_point_indices(
					&document.network_interface,
					position,
					SELECTION_THRESHOLD,
					tool_options.path_overlay_mode,
					tool_data.frontier_handles_info.as_ref(),
				)
				.is_some();

			let mut hint_data = if hovering_segment {
				if segment_edit {
					// Hovering a segment in segment editing mode
					vec![
						HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Select Segment"), HintInfo::keys([Key::Shift], "Extend").prepend_plus()]),
						HintGroup(vec![HintInfo::keys_and_mouse([Key::Control], MouseMotion::Lmb, "Insert Point on Segment")]),
						HintGroup(vec![HintInfo::keys_and_mouse([Key::Control], MouseMotion::LmbDrag, "Mold Segment")]),
					]
				} else {
					// Hovering a segment in point editing mode
					vec![
						HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Insert Point on Segment")]),
						HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Mold Segment")]),
						HintGroup(vec![HintInfo::keys_and_mouse([Key::Alt], MouseMotion::Lmb, "Delete Segment")]),
					]
				}
			} else if hovering_point {
				if point_edit {
					// Hovering over a point in point editing mode
					vec![HintGroup(vec![
						HintInfo::mouse(MouseMotion::Lmb, "Select Point"),
						HintInfo::keys([Key::Shift], "Extend").prepend_plus(),
					])]
				} else {
					// Hovering over a point in segment selection mode (will select a nearby segment)
					vec![HintGroup(vec![
						HintInfo::mouse(MouseMotion::Lmb, "Select Segment"),
						HintInfo::keys([Key::Shift], "Extend").prepend_plus(),
					])]
				}
			} else {
				vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Select Area"),
					HintInfo::keys([Key::Control], "Lasso").prepend_plus(),
				])]
			};

			if at_least_one_anchor_selected {
				// TODO: Show "Retract Handles" or "Spread Handles" for double-click based on the current state
				hint_data.push(HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDouble, "Convert Anchor Point"),
					HintInfo::keys_and_mouse([Key::Alt], MouseMotion::Lmb, "Retract Handles"),
					HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Spread Handles"),
				]));
			}

			if at_least_one_point_selected {
				let mut groups = vec![
					HintGroup(drag_selected_hints),
					HintGroup(vec![HintInfo::multi_keys([[Key::KeyG], [Key::KeyR], [Key::KeyS]], "Grab/Rotate/Scale Selected")]),
				];

				if single_smooth_anchor_selected {
					groups.push(HintGroup(vec![HintInfo::multi_keys([[Key::KeyG], [Key::KeyG]], "Slide")]));
				}

				groups.push(HintGroup(vec![HintInfo::arrow_keys("Nudge Selected"), HintInfo::keys([Key::Shift], "10x").prepend_plus()]));
				groups.push(HintGroup(delete_selected_hints));

				hint_data.append(&mut groups);
			}

			if at_least_one_anchor_selected || shape_editor.selected_segments().next().is_some() {
				hint_data.push(HintGroup(vec![HintInfo::multi_keys(
					[[Key::Shift, Key::FakeKeyPlus], [Key::Shift, Key::Minus]],
					"Grow/Shrink Selection",
				)]));
			}

			HintData(hint_data)
		}
		PathToolFsmState::Dragging(dragging_state) => {
			let handle_smoothness = dragging_state.handle_smoothness;
			let mut dragging_hint_data = HintData(Vec::new());
			dragging_hint_data
				.0
				.push(HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]));

			let drag_anchor = HintInfo::keys([Key::Space], "Drag Anchor");

			// Tab and Alt act on the handle's partner across its anchor, so a handle without one leaves them out
			let has_partner = dragging_state.point_select_state == PointSelectState::HandleWithPair;
			let toggle_group = if has_partner {
				let is_smooth = handle_smoothness.is_some_and(|smoothness| smoothness != HandleSmoothness::Sharp);
				vec![
					HintInfo::keys([Key::Tab], "Swap Dragged Handle"),
					HintInfo::keys([Key::Alt], if is_smooth { "Break Handles" } else { "Smooth Handles" }),
				]
			} else {
				Vec::new()
			};
			let hold_group = match dragging_state.point_select_state {
				PointSelectState::HandleNoPair | PointSelectState::HandleWithPair => {
					let mut hints = vec![];
					if has_partner {
						hints.push(HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Symmetric Handles"));
					}
					hints.push(HintInfo::keys([Key::Shift], "15° Increments"));
					hints.push(HintInfo::keys([Key::Control], "Lock Angle"));
					hints.push(drag_anchor);
					hints
				}
				PointSelectState::Anchor => Vec::new(),
			};

			if !toggle_group.is_empty() {
				dragging_hint_data.0.push(HintGroup(toggle_group));
			}

			if !hold_group.is_empty() {
				dragging_hint_data.0.push(HintGroup(hold_group));
			}

			// Dragged points snap, while segments slide or mold where the pointer takes them
			let dragging_points = tool_data.slide.as_ref().is_some_and(|slide| !slide.features.is_empty());
			if dragging_points {
				dragging_hint_data.0.push(snapping_hints(document));
			}

			if tool_data.molding_segment && !dragging_points {
				let mut molding_hints = vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])];

				// Tapping Alt breaks or joins the handles beside both ends of the segment, and holding it makes them symmetric
				let mut partners = tool_data.molding_partners.iter().flatten().peekable();
				let joined = tool_data.molding_joined.unwrap_or(partners.clone().any(|partner| partner.smooth));
				if partners.peek().is_some() {
					molding_hints.push(HintGroup(vec![HintInfo::keys([Key::Alt], if joined { "Break Handles" } else { "Smooth Handles" })]));
					molding_hints.push(HintGroup(vec![HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Symmetric Handles")]));
				}

				HintData(molding_hints)
			} else {
				dragging_hint_data
			}
		}
		PathToolFsmState::Drawing { .. } => HintData(vec![
			HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
			HintGroup(vec![
				HintInfo::mouse(MouseMotion::LmbDrag, "Select Area"),
				HintInfo::keys([Key::Shift], "Extend").prepend_plus(),
				HintInfo::keys([Key::Alt], "Subtract").prepend_plus(),
			]),
		]),
		PathToolFsmState::SlidingPoint => HintData(vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])]),
	};
	hint_data.send_layout(responses);
	responses.add(ToolMessage::UpdateHints);
}

#[cfg(test)]
mod test_path_tool {
	use crate::consts::NUDGE_AMOUNT;
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	use crate::messages::layout::utility_types::layout_widget::LayoutTarget;
	use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
	use crate::messages::portfolio::document::utility_types::misc::GridType;
	use crate::test_utils::test_prelude::*;
	use graphene_std::vector::misc::ManipulatorPointId;
	use graphene_std::vector::{PointId, SegmentId, VectorModificationType};

	// Anchors for the paths the tests draw, away from every shape the tests snap to
	const A: DVec2 = DVec2::new(100., 100.);
	const B: DVec2 = DVec2::new(200., 220.);
	const C: DVec2 = DVec2::new(380., 160.);
	const D: DVec2 = DVec2::new(460., 300.);

	/// Draws an open path through viewport positions with the Pen in a layer of its own, and returns that layer.
	async fn draw_path(editor: &mut EditorTestUtils, anchors: &[DVec2]) -> LayerNodeIdentifier {
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		for &anchor in anchors {
			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, anchor, ModifierKeys::empty()).await;
		}
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");
		assert_anchors(editor, layer, anchors);
		layer
	}

	/// The path's anchors in viewport space, in the order they were placed.
	fn anchors(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Vec<DVec2> {
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);

		vector.anchor_positions().iter().map(|&position| to_viewport.transform_point2(position)).collect()
	}

	fn assert_anchors(editor: &EditorTestUtils, layer: LayerNodeIdentifier, expected: &[DVec2]) {
		let anchors = anchors(editor, layer);
		assert_eq!(anchors.len(), expected.len(), "unexpected anchors {anchors:?}");

		for (index, (anchor, expected)) in anchors.iter().zip(expected).enumerate() {
			assert!(anchor.distance(*expected) < 1e-6, "anchor {index} is at {anchor} but was expected at {expected}");
		}
	}

	fn selected_points(editor: &EditorTestUtils) -> Vec<ManipulatorPointId> {
		editor.editor.dispatcher.message_handlers.tool_message_handler.shape_editor.selected_points().copied().collect()
	}

	/// Presses the Path tool at a viewport position, which picks up whatever point is there.
	async fn press_at(editor: &mut EditorTestUtils, position: DVec2) {
		editor.select_tool(ToolType::Path).await;
		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(position.x, position.y, ModifierKeys::empty()).await;
	}

	async fn move_to(editor: &mut EditorTestUtils, position: DVec2, modifier_keys: ModifierKeys) {
		editor.move_mouse(position.x, position.y, modifier_keys, MouseKeys::LEFT).await;
	}

	async fn drag(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) {
		press_at(editor, from).await;
		move_to(editor, to, ModifierKeys::empty()).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;
	}

	/// Whether the latest hints sent to the status bar among these frontend messages list the snapping keys.
	fn latest_hints_list_snapping_keys(frontend_messages: &[FrontendMessage]) -> bool {
		let latest_hints = frontend_messages.iter().rev().find_map(|message| match message {
			FrontendMessage::UpdateLayout {
				layout_target: LayoutTarget::StatusBarHints,
				diff,
			} => Some(diff),
			_ => None,
		});
		latest_hints.is_some_and(|diff| format!("{diff:?}").contains("Next Snap"))
	}

	#[tokio::test]
	async fn an_anchor_dragged_near_a_corner_of_another_layer_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(400., 300., 500., 380.).await;
		let layer = draw_path(&mut editor, &[A, B]).await;

		drag(&mut editor, B, DVec2::new(404., 297.)).await;
		assert_anchors(&editor, layer, &[A, DVec2::new(400., 300.)]);
	}

	#[tokio::test]
	async fn an_anchor_snaps_to_the_anchors_of_its_own_path_that_stay_put_but_not_to_itself_or_its_segments() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;
		press_at(&mut editor, B).await;

		// A few pixels from where it began, or from a segment ending at it, the anchor stays with the pointer
		let beside_where_it_began = B + DVec2::new(4., -5.);
		move_to(&mut editor, beside_where_it_began, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, beside_where_it_began, C]);

		let beside_its_segment = DVec2::new(128., 138.);
		move_to(&mut editor, beside_its_segment, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, beside_its_segment, C]);

		// The anchor at the far end of that segment stays put, so it can be landed on
		let beside_the_first_anchor = A + DVec2::new(4., 3.);
		move_to(&mut editor, beside_the_first_anchor, ModifierKeys::empty()).await;
		editor.left_mouseup(beside_the_first_anchor.x, beside_the_first_anchor.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, A, C]);
	}

	#[tokio::test]
	async fn anchors_dragged_together_keep_their_spacing_while_one_of_them_lands_on_a_corner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let corner = DVec2::new(500., 400.);
		editor.draw_rect(corner.x, corner.y, 560., 450.).await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::SHIFT).await;

		// The pointer carries the first anchor, while the second comes a few pixels from the rectangle's corner
		let pointer = A + corner - B + DVec2::new(-3., 4.);
		drag(&mut editor, A, pointer).await;
		assert_anchors(&editor, layer, &[A + corner - B, corner, C]);
	}

	#[tokio::test]
	async fn a_handle_held_to_an_angle_step_still_stops_where_it_meets_an_edge() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(40., 190., 100., 330.).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		// Dragging out of the second anchor with the Pen gives the segment an end handle that mirrors the drag
		let (start, anchor, dragged_out) = (DVec2::new(150., 420.), DVec2::new(200., 300.), DVec2::new(260., 325.));
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(anchor.x, anchor.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(anchor.x, anchor.y, ModifierKeys::empty()).await;
		editor.move_mouse(dragged_out.x, dragged_out.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(dragged_out.x, dragged_out.y, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");
		let handle_position = |editor: &EditorTestUtils| {
			let document = editor.active_document();
			let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
			let segment = vector.segment_ids()[0];
			let handle = vector.position_of(ManipulatorPointId::EndHandle(segment)).expect("the segment should have a handle at its end");
			document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface).transform_point2(handle)
		};
		let handle = anchor * 2. - dragged_out;
		assert!(handle_position(&editor).distance(handle) < 1e-6, "the handle is at {}", handle_position(&editor));

		// With its anchor selected to show it, the handle is dragged with Shift held toward the rectangle's right side
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, anchor, ModifierKeys::empty()).await;
		press_at(&mut editor, handle).await;
		let pointer = DVec2::new(102., 245.);
		move_to(&mut editor, pointer, ModifierKeys::SHIFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::SHIFT).await;

		// It keeps to the nearest 15 degree step, 30 degrees up from leftward, and ends where that line meets the side
		let meeting = DVec2::new(100., anchor.y - 100. * 30_f64.to_radians().tan());
		assert!(handle_position(&editor).distance(meeting) < 1e-6, "the handle is at {} rather than {meeting}", handle_position(&editor));

		// Dragged a few pixels short of level with its anchor, the handle comes level with it
		drag(&mut editor, meeting, DVec2::new(130., anchor.y + 3.)).await;
		let level = DVec2::new(130., anchor.y);
		assert!(handle_position(&editor).distance(level) < 1e-6, "the handle is at {} rather than {level}", handle_position(&editor));
	}

	#[tokio::test]
	async fn an_anchor_held_to_an_axis_stops_where_the_axis_meets_an_edge_and_moves_freely_once_let_go() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(350., 200., 420., 330.).await;
		let end = DVec2::new(200., 300.);
		let layer = draw_path(&mut editor, &[A, end]).await;
		press_at(&mut editor, end).await;

		// Shift holds the anchor level with where it began, since the pointer has come further across than down
		move_to(&mut editor, DVec2::new(260., 309.), ModifierKeys::SHIFT).await;
		assert_anchors(&editor, layer, &[A, DVec2::new(260., end.y)]);

		move_to(&mut editor, DVec2::new(353., 306.), ModifierKeys::SHIFT).await;
		assert_anchors(&editor, layer, &[A, DVec2::new(350., end.y)]);

		// Letting go of Shift lets the anchor follow the pointer again
		let free = DVec2::new(300., 250.);
		move_to(&mut editor, free, ModifierKeys::empty()).await;
		editor.left_mouseup(free.x, free.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, free]);
	}

	#[tokio::test]
	async fn a_second_drag_snaps_to_where_the_first_one_left_an_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C, D]).await;

		let left_at = DVec2::new(150., 420.);
		drag(&mut editor, A, left_at).await;
		assert_anchors(&editor, layer, &[left_at, B, C, D]);

		drag(&mut editor, D, left_at + DVec2::new(3., -4.)).await;
		assert_anchors(&editor, layer, &[left_at, B, C, left_at]);
	}

	#[tokio::test]
	async fn a_handle_lying_on_its_segment_lists_the_snapping_keys_while_dragged_with_only_segments_editable() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Dragging out of the second anchor along the path gives the segment an end handle lying on the segment
		let (start, anchor, dragged_out) = (DVec2::new(100., 300.), DVec2::new(300., 300.), DVec2::new(340., 300.));
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(anchor.x, anchor.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(anchor.x, anchor.y, ModifierKeys::empty()).await;
		editor.move_mouse(dragged_out.x, dragged_out.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(dragged_out.x, dragged_out.y, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		let handle = anchor * 2. - dragged_out;

		// With its anchor selected to show the handle, only segments are made editable, so hovering the handle also finds the segment beneath it
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, anchor, ModifierKeys::empty()).await;
		editor.handle_message(PathToolMessage::ToggleSegmentEditing).await;
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(PathToolMessage::Overlays { context: OverlayContext::default() }).await;

		// The handle goes on snapping past the drag threshold, so the hints go on listing the keys that steer it
		editor.left_mousedown(handle.x, handle.y, ModifierKeys::empty()).await;
		let mut frontend_messages = Vec::new();
		for x in [handle.x + 2., handle.x + 10.] {
			let editor_mouse_state = EditorPointerState {
				editor_position: DVec2::new(x, handle.y),
				mouse_keys: MouseKeys::LEFT,
				..Default::default()
			};
			let modifier_keys = ModifierKeys::empty();
			let earlier = Vec::new();
			let pointer_move = InputPreprocessorMessage::PointerMove {
				editor_mouse_state,
				modifier_keys,
				earlier,
			};
			frontend_messages.extend(editor.handle_message(pointer_move).await);
		}
		assert!(
			latest_hints_list_snapping_keys(&frontend_messages),
			"the hints should list the snapping keys while the handle is dragged"
		);
	}

	#[tokio::test]
	async fn escape_during_a_drag_puts_the_anchor_back_and_the_next_drag_still_snaps() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		let away = DVec2::new(260., 330.);
		press_at(&mut editor, B).await;
		move_to(&mut editor, away, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, away, C]);

		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(away.x, away.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, B, C]);

		drag(&mut editor, B, A + DVec2::new(4., 3.)).await;
		assert_anchors(&editor, layer, &[A, A, C]);
	}

	#[tokio::test]
	async fn nudged_points_move_until_the_one_furthest_along_lands_on_the_next_grid_line() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (first, second, unselected) = (DVec2::new(101., 102.), DVec2::new(157., 224.), DVec2::new(383., 166.));
		let layer = draw_path(&mut editor, &[first, second, unselected]).await;

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, first, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, second, ModifierKeys::SHIFT).await;

		let state = &mut editor.active_document_mut().snapping_state;
		state.grid_snapping = true;
		state.grid.grid_type = GridType::Rectangular { spacing: DVec2::splat(10.) };

		// The second point is furthest right, and the next line past it is at 160
		editor.handle_message(PathToolMessage::NudgeSelectedPoints { delta_x: NUDGE_AMOUNT, delta_y: 0. }).await;
		let moved = DVec2::new(3., 0.);
		assert_anchors(&editor, layer, &[first + moved, second + moved, unselected]);
	}

	#[tokio::test]
	async fn alt_clicking_an_anchor_without_segments_selects_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		// Deleting the middle anchor without joining its neighbors leaves both ends without segments
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::empty()).await;
		editor.handle_message(PathToolMessage::DeleteAndBreakPath).await;
		assert_anchors(&editor, layer, &[A, C]);

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::ALT).await;
		let selected = selected_points(&editor);
		assert!(
			matches!(selected[..], [ManipulatorPointId::Anchor(_)]),
			"only the Alt-clicked anchor should be selected, not {selected:?}"
		);
	}

	#[tokio::test]
	async fn alt_dragging_an_anchor_without_handles_spreads_a_symmetric_pair() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		// Alt is held from the press on the middle corner through a drag sideways
		let pulled = B + DVec2::new(60., 0.);
		editor.select_tool(ToolType::Path).await;
		editor.move_mouse(B.x, B.y, ModifierKeys::ALT, MouseKeys::empty()).await;
		editor.left_mousedown(B.x, B.y, ModifierKeys::ALT).await;
		editor.move_mouse(B.x + 30., B.y, ModifierKeys::ALT, MouseKeys::LEFT).await;
		editor.move_mouse(pulled.x, pulled.y, ModifierKeys::ALT, MouseKeys::LEFT).await;
		editor.left_mouseup(pulled.x, pulled.y, ModifierKeys::ALT).await;

		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		let anchor = vector.anchor_points().nth(1).expect("the path should have a middle anchor");
		let handles: Vec<DVec2> = vector
			.all_connected(anchor)
			.filter_map(|handle| vector.position_of(handle.to_manipulator_point()))
			.map(|position| to_viewport.transform_point2(position) - B)
			.collect();
		assert_eq!(handles.len(), 2, "the corner should have two handles, not {handles:?}");
		assert!(
			handles[0].length() > 10. && (handles[0] + handles[1]).length() < 1e-6,
			"the handles should be pulled out mirroring each other, not {handles:?}"
		);
	}

	/// Where along the path, counting anchors in the order they were placed, the selected anchors are.
	fn selected_anchor_indices(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Vec<usize> {
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let selected = selected_points(editor);

		vector
			.anchor_points()
			.enumerate()
			.filter(|&(_, point)| selected.contains(&ManipulatorPointId::Anchor(point)))
			.map(|(index, _)| index)
			.collect()
	}

	#[tokio::test]
	async fn shift_plus_and_minus_grow_and_shrink_the_selection_along_the_path() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C, D]).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::empty()).await;
		assert_eq!(selected_anchor_indices(&editor, layer), [1]);

		// Each grow reaches one segment further, until there's nowhere left to go
		editor.press(Key::Equal, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_indices(&editor, layer), [0, 1, 2]);
		editor.press(Key::Equal, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_indices(&editor, layer), [0, 1, 2, 3]);

		// A selection with no unselected anchors beside it has no edge to shrink from
		editor.press(Key::Minus, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_indices(&editor, layer), [0, 1, 2, 3]);

		// Growing on the numpad and then shrinking keeps a selected end of the path, beside no unselected anchor
		editor.handle_message(PathToolMessage::DeselectAllSelected).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::empty()).await;
		editor.press(Key::NumpadAdd, ModifierKeys::SHIFT).await;
		editor.press(Key::Minus, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_indices(&editor, layer), [0, 1]);
	}

	#[tokio::test]
	async fn copied_points_paste_back_as_the_same_curves_and_smooth_pairs() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		// Dragging out of the middle anchor with the Pen gives it a smooth pair of handles
		let dragged_out = B + DVec2::new(60., 25.);
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, A, ModifierKeys::empty()).await;
		editor.move_mouse(B.x, B.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(B.x, B.y, ModifierKeys::empty()).await;
		editor.move_mouse(dragged_out.x, dragged_out.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(dragged_out.x, dragged_out.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, C, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");
		let geometry = |editor: &EditorTestUtils| editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let original = geometry(&editor);
		assert_eq!(original.smooth_pairs().len(), 1, "the dragged-out anchor should be smooth");

		// Copy every point and paste them back into the same layer
		editor.select_tool(ToolType::Path).await;
		editor.handle_message(PathToolMessage::SelectAll).await;
		let clipboard = editor
			.copy_to_clipboard(ClipboardMessage::ReadSelection { content: None, cut: false })
			.await
			.expect("copying points should write a payload to the clipboard");
		assert!(clipboard.0.iter().all(|item| matches!(item.data, TransferData::ApplicationData(_))), "{clipboard:?}");
		editor.paste_from_clipboard(clipboard).await;

		// Each curve now appears a second time under a new ID
		let control_points = |segment: kurbo::PathSeg| match segment {
			kurbo::PathSeg::Line(line) => vec![line.p0, line.p1],
			kurbo::PathSeg::Quad(quad) => vec![quad.p0, quad.p1, quad.p2],
			kurbo::PathSeg::Cubic(cubic) => vec![cubic.p0, cubic.p1, cubic.p2, cubic.p3],
		};
		let same_curve = |a: kurbo::PathSeg, b: kurbo::PathSeg| {
			let (a, b) = (control_points(a), control_points(b));
			a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a.distance(*b) < 1e-9)
		};

		let pasted = geometry(&editor);
		let original_ids = original.segment_ids();
		let pasted_segments: Vec<_> = pasted.segment_iter().filter(|(id, ..)| !original_ids.contains(id)).map(|(_, segment, ..)| segment).collect();
		assert_eq!(pasted_segments.len(), original_ids.len());
		for (_, segment, ..) in original.segment_iter() {
			assert!(
				pasted_segments.iter().any(|&pasted| same_curve(pasted, segment)),
				"no pasted copy of {segment:?} among {pasted_segments:?}"
			);
		}

		assert_eq!(pasted.smooth_pairs().len(), 2, "the pasted copy of the smooth anchor should be smooth too");
	}

	// The ellipse's handles come from its generator, so the first typed position is the Path node's first edit to the handle
	#[tokio::test]
	async fn a_typed_handle_position_moves_the_handle_there() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_ellipse(100., 100., 300., 200.).await;
		let layer = editor.get_selected_layer().await.expect("the drawn ellipse should be selected");

		let handle_in_document = |editor: &EditorTestUtils, handle: ManipulatorPointId| {
			let document = editor.active_document();
			let vector = document.network_interface.compute_modified_vector(layer).expect("the ellipse should have a vector");
			let to_document = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);
			to_document.transform_point2(vector.position_of(handle).expect("the handle should exist"))
		};

		let segment = {
			let document = editor.active_document();
			let vector = document.network_interface.compute_modified_vector(layer).expect("the ellipse should have a vector");
			vector.segment_ids()[0]
		};
		let handle = ManipulatorPointId::PrimaryHandle(segment);
		let before = handle_in_document(&editor, handle);

		editor.select_tool(ToolType::Path).await;
		editor.editor.dispatcher.message_handlers.tool_message_handler.shape_editor.select_point_by_layer_and_id(handle, layer);
		editor.handle_message(PathToolMessage::SelectedPointUpdated).await;
		editor.handle_message(PathToolMessage::SelectedPointXChanged { new_x: before.x + 5. }).await;

		let after = handle_in_document(&editor, handle);
		assert!(after.distance(before + DVec2::new(5., 0.)) < 1e-6, "the handle moved from {before} to {after}");
	}

	/// Hovers a segment with the Path tool, which readies it for insertion or molding when the overlays are drawn, then presses on it.
	async fn press_on_segment(editor: &mut EditorTestUtils, position: DVec2) {
		editor.select_tool(ToolType::Path).await;
		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(PathToolMessage::Overlays { context: OverlayContext::default() }).await;
		editor.left_mousedown(position.x, position.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn one_click_on_a_segment_right_after_an_anchor_drag_inserts_an_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;
		drag(&mut editor, C, D).await;

		let between = (A + B) / 2.;
		press_on_segment(&mut editor, between).await;
		editor.left_mouseup(between.x, between.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, B, D, between]);
	}

	#[tokio::test]
	async fn a_mold_released_where_it_began_inserts_no_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		let between = (A + B) / 2.;
		press_on_segment(&mut editor, between).await;
		move_to(&mut editor, between + DVec2::new(30., -60.), ModifierKeys::empty()).await;
		move_to(&mut editor, between, ModifierKeys::empty()).await;
		editor.left_mouseup(between.x, between.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, B, C]);
	}

	/// Draws a path through three anchors, the middle one with a handle on each side, and selects only one of those handles.
	/// Returns the path's layer, the selected handle, and the anchors' positions.
	async fn select_only_a_handle(editor: &mut EditorTestUtils) -> (LayerNodeIdentifier, ManipulatorPointId, [DVec2; 3]) {
		// Dragging out of the middle anchor gives it a handle on each side
		let (start, middle, dragged_out, end) = (DVec2::new(100., 300.), DVec2::new(300., 200.), DVec2::new(380., 210.), DVec2::new(500., 320.));
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(middle.x, middle.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(middle.x, middle.y, ModifierKeys::empty()).await;
		editor.move_mouse(dragged_out.x, dragged_out.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(dragged_out.x, dragged_out.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, end, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");

		// Selecting the anchor shows its handles, then clicking one selects only that handle
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, middle, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, dragged_out, ModifierKeys::empty()).await;
		let [handle] = selected_points(editor)[..] else { panic!("only the handle should be selected") };
		assert!(handle.as_handle().is_some(), "{handle:?} should be a handle");

		(layer, handle, [start, middle, end])
	}

	#[tokio::test]
	async fn deleting_without_dissolving_while_only_a_handle_is_selected_retracts_the_handle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle, anchors) = select_only_a_handle(&mut editor).await;

		editor.handle_message(PathToolMessage::DeleteAndBreakPath).await;
		assert_anchors(&editor, layer, &anchors);

		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		assert_eq!(vector.position_of(handle), vector.anchor_position_of(handle), "the handle should be retracted onto its anchor");
	}

	#[tokio::test]
	async fn deleting_the_one_handle_of_a_quadratic_segment_makes_it_a_line() {
		let offset = DVec2::new(40., -60.);
		for deletion in [PathToolMessage::Delete, PathToolMessage::DeleteAndBreakPath] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_path(&mut editor, &[A, B]).await;
			let segments = |editor: &EditorTestUtils| {
				let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
				vector.segment_iter().map(|(id, segment, ..)| (id, segment)).collect::<Vec<_>>()
			};
			let segment = segments(&editor)[0].0;
			let handles = [Some(offset), None];
			let modification_type = VectorModificationType::SetHandles { segment, handles };
			editor.handle_message(GraphOperationMessage::Vector { layer, modification_type }).await;
			assert!(matches!(segments(&editor)[..], [(_, kurbo::PathSeg::Quad(_))]));

			editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::empty()).await;
			editor.click_tool(ToolType::Path, MouseKeys::LEFT, A + offset, ModifierKeys::empty()).await;
			editor.handle_message(deletion).await;
			assert!(matches!(segments(&editor)[..], [(_, kurbo::PathSeg::Line(_))]));
			assert_anchors(&editor, layer, &[A, B]);
		}
	}

	#[tokio::test]
	async fn deleting_an_anchor_between_straight_segments_joins_them_into_a_line() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::empty()).await;
		editor.handle_message(PathToolMessage::Delete).await;

		assert_anchors(&editor, layer, &[A, C]);
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let segments: Vec<_> = vector.segment_iter().map(|(_, segment, ..)| segment).collect();
		assert!(matches!(segments[..], [kurbo::PathSeg::Line(_)]), "{segments:?}");
	}

	#[tokio::test]
	async fn cutting_while_only_a_handle_is_selected_leaves_the_path_whole() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _, anchors) = select_only_a_handle(&mut editor).await;

		// Cutting at the handle's anchor would add a second anchor there
		editor.handle_message(PathToolMessage::BreakPath).await;
		assert_anchors(&editor, layer, &anchors);
	}

	#[tokio::test]
	async fn retracting_and_spreading_the_selected_anchors_handles() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, _, [_, middle, _]) = select_only_a_handle(&mut editor).await;

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, middle, ModifierKeys::empty()).await;
		let [ManipulatorPointId::Anchor(anchor)] = selected_points(&editor)[..] else {
			panic!("only the middle anchor should be selected")
		};
		let handle_lengths = |editor: &EditorTestUtils| {
			let vector = editor.active_document().network_interface.compute_modified_vector(layer).unwrap();
			vector.all_connected(anchor).map(|handle| vector.handle_length(handle)).collect::<Vec<_>>()
		};

		editor.handle_message(PathToolMessage::RetractHandles).await;
		let retracted = handle_lengths(&editor);
		assert!(
			retracted.len() == 2 && retracted.iter().all(|&length| length < 1e-6),
			"both handles should be on the anchor, but reach {retracted:?}"
		);

		editor.handle_message(PathToolMessage::SpreadHandles).await;
		let spread = handle_lengths(&editor);
		assert!(
			spread.len() == 2 && spread.iter().all(|&length| length > 1.),
			"both handles should reach out of the anchor, but reach {spread:?}"
		);
	}

	const SMOOTH_ANCHOR: DVec2 = DVec2::new(300., 200.);
	const RIGHT_HANDLE: DVec2 = DVec2::new(400., 200.);

	/// Draws a path whose middle anchor has level handles reaching 100 px each way, and selects only its right handle.
	async fn select_right_handle_of_smooth_anchor(editor: &mut EditorTestUtils) -> (LayerNodeIdentifier, ManipulatorPointId) {
		let (start, end) = (DVec2::new(100., 300.), DVec2::new(500., 320.));
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(SMOOTH_ANCHOR.x, SMOOTH_ANCHOR.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(SMOOTH_ANCHOR.x, SMOOTH_ANCHOR.y, ModifierKeys::empty()).await;
		editor.move_mouse(RIGHT_HANDLE.x, RIGHT_HANDLE.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(RIGHT_HANDLE.x, RIGHT_HANDLE.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, end, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, SMOOTH_ANCHOR, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, RIGHT_HANDLE, ModifierKeys::empty()).await;
		let [handle] = selected_points(editor)[..] else { panic!("only the handle should be selected") };

		(layer, handle)
	}

	/// The selected handle and its smooth partner, relative to their anchor in viewport space.
	fn handle_and_partner(editor: &EditorTestUtils, layer: LayerNodeIdentifier, handle: ManipulatorPointId) -> [DVec2; 2] {
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		let handle_id = handle.as_handle().expect("the selected point should be a handle");
		let other = vector.other_smooth_handle(handle_id).expect("the handles should still be smooth");
		[handle, other.to_manipulator_point()].map(|point| to_viewport.transform_point2(vector.position_of(point).expect("the handle should exist")) - SMOOTH_ANCHOR)
	}

	#[tokio::test]
	async fn a_handle_dragged_back_beside_its_anchor_retracts_onto_it_with_snapping_off() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(DocumentMessage::SetSnapping {
				closure: Some(|state| &mut state.snapping_enabled),
				snapping_state: false,
			})
			.await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		drag(&mut editor, RIGHT_HANDLE, SMOOTH_ANCHOR + DVec2::new(3., 2.)).await;

		let [retracted, _] = handle_and_partner(&editor, layer, handle);
		assert!(retracted.length() < 1e-6, "the handle should have retracted onto its anchor, but it reaches out to {retracted:?}");
	}

	/// The viewport position halfway along the segment that a handle belongs to.
	fn halfway_along_segment_of(editor: &EditorTestUtils, layer: LayerNodeIdentifier, handle: ManipulatorPointId) -> DVec2 {
		use kurbo::ParamCurve;

		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let segment = handle.get_segment().expect("the handle should belong to a segment");
		let (_, bezier, _, _) = vector.segment_iter().find(|&(id, ..)| id == segment).expect("the segment should exist");
		let halfway = bezier.eval(0.5);
		document
			.metadata()
			.transform_to_viewport_if_feeds(layer, &document.network_interface)
			.transform_point2(DVec2::new(halfway.x, halfway.y))
	}

	/// The handle across the anchor from the given one, relative to that anchor in viewport space, and whether the two are smooth.
	fn partner_of(editor: &EditorTestUtils, layer: LayerNodeIdentifier, handle: ManipulatorPointId) -> (DVec2, bool) {
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		let partner = vector.handle_pair_of(handle).and_then(|pair| pair.into_iter().find(|other| other.to_manipulator_point() != handle));
		let partner = partner.expect("the handle should have a partner");
		let position = vector.position_of(partner.to_manipulator_point()).expect("the partner should exist");
		(to_viewport.transform_point2(position) - SMOOTH_ANCHOR, vector.other_smooth_handle(partner).is_some())
	}

	#[tokio::test]
	async fn tapping_alt_while_molding_breaks_the_segment_from_its_smooth_neighbor_and_again_rejoins_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;
		let halfway = halfway_along_segment_of(&editor, layer, handle);

		// Alt is tapped once the segment is being molded, which leaves the handle across the anchor where it began
		press_on_segment(&mut editor, halfway).await;
		move_to(&mut editor, halfway + DVec2::new(0., -30.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		move_to(&mut editor, halfway + DVec2::new(0., -50.), ModifierKeys::empty()).await;

		let (partner, smooth) = partner_of(&editor, layer, handle);
		assert!(
			partner.distance(DVec2::new(-100., 0.)) < 1e-6 && !smooth,
			"the tap should have broken off the partner where it began, but it's at {partner:?}"
		);

		// A second tap joins the partner back, turning it in line with the molded handle at its own length
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		let released = halfway + DVec2::new(0., -60.);
		move_to(&mut editor, released, ModifierKeys::empty()).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;

		let [molded, partner] = handle_and_partner(&editor, layer, handle);
		assert!((partner.length() - 100.).abs() < 1e-6, "the rejoined partner is {} px long rather than 100 px", partner.length());
		assert!(molded.angle_to(-partner).abs() < 1e-6, "the rejoined partner should be in line with the molded handle");
	}

	#[tokio::test]
	async fn holding_alt_while_molding_makes_the_neighboring_handle_symmetric_until_let_go() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;
		let halfway = halfway_along_segment_of(&editor, layer, handle);

		// Alt is held while molding, which mirrors the molded handle across the anchor
		press_on_segment(&mut editor, halfway).await;
		move_to(&mut editor, halfway + DVec2::new(0., -5.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		move_to(&mut editor, halfway + DVec2::new(0., -40.), ModifierKeys::ALT).await;

		let [molded, partner] = handle_and_partner(&editor, layer, handle);
		assert!(
			molded.distance(-partner) < 1e-6,
			"holding Alt should have mirrored the molded handle, at {molded:?}, rather than leaving {partner:?}"
		);

		// Letting go puts the partner back to its own length, in line with the molded handle
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		let released = halfway + DVec2::new(0., -50.);
		move_to(&mut editor, released, ModifierKeys::empty()).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;

		let [molded, partner] = handle_and_partner(&editor, layer, handle);
		assert!((partner.length() - 100.).abs() < 1e-6, "the partner is {} px long rather than its own 100 px", partner.length());
		assert!(molded.angle_to(-partner).abs() < 1e-6, "the partner should be in line with the molded handle");
	}

	#[tokio::test]
	async fn tapping_alt_while_molding_breaks_or_joins_both_ends_together() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// The molded segment runs from a smooth anchor to a sharp one with retracted handles
		let (start, smooth, sharp, end) = (DVec2::new(100., 300.), DVec2::new(250., 200.), DVec2::new(450., 200.), DVec2::new(600., 300.));
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(smooth.x, smooth.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(smooth.x, smooth.y, ModifierKeys::empty()).await;
		editor.move_mouse(smooth.x + 50., smooth.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(smooth.x + 50., smooth.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, sharp, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, end, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");

		// Whether each of the two anchors keeps its handles smooth
		let smooth_at = |editor: &EditorTestUtils| {
			let document = editor.active_document();
			let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
			let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
			[smooth, sharp].map(|position| {
				let anchor = vector
					.anchor_points()
					.find(|&point| vector.position_from_id(point).is_some_and(|anchor| to_viewport.transform_point2(anchor).distance(position) < 1e-6))
					.expect("the anchor should stay put");
				vector.is_smooth(ManipulatorPointId::Anchor(anchor))
			})
		};

		// The first tap breaks both ends, and the second joins both
		let between = (smooth + sharp) / 2.;
		press_on_segment(&mut editor, between).await;
		move_to(&mut editor, between + DVec2::new(0., -30.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		move_to(&mut editor, between + DVec2::new(0., -40.), ModifierKeys::empty()).await;
		assert_eq!(smooth_at(&editor), [false, false], "the first tap should have broken both ends");

		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		let released = between + DVec2::new(0., -50.);
		move_to(&mut editor, released, ModifierKeys::empty()).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;
		assert_eq!(smooth_at(&editor), [true, true], "the second tap should have joined both ends");
	}

	#[tokio::test]
	async fn holding_alt_from_the_press_breaks_a_handle_from_its_partner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		// Alt is held from before the press until after the release, which splits the handle off to move on its own
		let raised = SMOOTH_ANCHOR + DVec2::new(40., -40.);
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.move_mouse(RIGHT_HANDLE.x, RIGHT_HANDLE.y, ModifierKeys::ALT, MouseKeys::empty()).await;
		editor.left_mousedown(RIGHT_HANDLE.x, RIGHT_HANDLE.y, ModifierKeys::ALT).await;
		move_to(&mut editor, SMOOTH_ANCHOR + DVec2::new(60., -20.), ModifierKeys::ALT).await;
		move_to(&mut editor, raised, ModifierKeys::ALT).await;
		editor.left_mouseup(raised.x, raised.y, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;

		let (partner, smooth) = partner_of(&editor, layer, handle);
		assert!(!smooth, "the handle should have been broken from its partner");
		assert!(partner.distance(DVec2::new(-100., 0.)) < 1e-6, "the partner should have stayed where it was, but it's at {partner:?}");
	}

	#[tokio::test]
	async fn nudging_a_handle_keeps_the_length_of_its_smooth_partner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		// The right handle is dragged in to 40 px, which leaves its partner at 100 px, then nudged
		drag(&mut editor, RIGHT_HANDLE, SMOOTH_ANCHOR + DVec2::new(40., 0.)).await;
		editor.handle_message(PathToolMessage::NudgeSelectedPoints { delta_x: 0., delta_y: -10. }).await;

		let [nudged, partner] = handle_and_partner(&editor, layer, handle);
		assert!((partner.length() - 100.).abs() < 1e-6, "the partner handle is {} px long rather than 100 px", partner.length());
		assert!(nudged.angle_to(-partner).abs() < 1e-6, "the handles should stay in line");
	}

	#[tokio::test]
	async fn nudging_after_an_alt_drag_keeps_the_partner_at_its_new_length() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		// Alt, held from partway through the drag until after the release, makes the partner match the dragged handle's 40 px
		let shortened = SMOOTH_ANCHOR + DVec2::new(40., 0.);
		press_at(&mut editor, RIGHT_HANDLE).await;
		move_to(&mut editor, RIGHT_HANDLE + DVec2::new(-5., 0.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		move_to(&mut editor, shortened, ModifierKeys::ALT).await;
		editor.left_mouseup(shortened.x, shortened.y, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		let [_, partner] = handle_and_partner(&editor, layer, handle);
		assert!((partner.length() - 40.).abs() < 1e-6, "the Alt drag left the partner {} px long rather than 40 px", partner.length());

		editor.handle_message(PathToolMessage::NudgeSelectedPoints { delta_x: 0., delta_y: -10. }).await;
		let [_, partner] = handle_and_partner(&editor, layer, handle);
		assert!((partner.length() - 40.).abs() < 1e-6, "the nudge left the partner {} px long rather than 40 px", partner.length());
	}

	#[tokio::test]
	async fn tapping_alt_while_dragging_a_handle_breaks_it_from_its_partner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		// Alt is tapped with the pointer at rest partway through the drag
		let raised = SMOOTH_ANCHOR + DVec2::new(0., -60.);
		press_at(&mut editor, RIGHT_HANDLE).await;
		move_to(&mut editor, RIGHT_HANDLE + DVec2::new(-5., 0.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		move_to(&mut editor, raised, ModifierKeys::empty()).await;
		editor.left_mouseup(raised.x, raised.y, ModifierKeys::empty()).await;

		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let handle_id = handle.as_handle().expect("the selected point should be a handle");
		assert!(vector.other_smooth_handle(handle_id).is_none(), "tapping Alt should have broken the handles");
	}

	#[tokio::test]
	async fn tapping_alt_again_in_the_same_drag_smooths_the_handles_back() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		// Alt is tapped twice with the pointer at rest, once to break the handles and again after moving to smooth them
		let raised = SMOOTH_ANCHOR + DVec2::new(60., -60.);
		press_at(&mut editor, RIGHT_HANDLE).await;
		move_to(&mut editor, RIGHT_HANDLE + DVec2::new(-5., 0.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		move_to(&mut editor, raised, ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		editor.left_mouseup(raised.x, raised.y, ModifierKeys::empty()).await;

		let [dragged, partner] = handle_and_partner(&editor, layer, handle);
		assert!(dragged.angle_to(-partner).abs() < 1e-6, "the second tap should have put the handles back in line");
	}

	#[tokio::test]
	async fn holding_alt_on_broken_handles_mirrors_the_partner_until_let_go() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle) = select_right_handle_of_smooth_anchor(&mut editor).await;

		// The partner across the anchor, relative to it in viewport space, and whether the two are joined
		let partner = |editor: &EditorTestUtils| {
			let document = editor.active_document();
			let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
			let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
			let handles = vector.handle_pair_of(handle).expect("the handle should have a partner");
			let partner = handles.into_iter().find(|other| other.to_manipulator_point() != handle).expect("the pair should hold another handle");
			let position = vector.position_of(partner.to_manipulator_point()).expect("the partner should exist");
			(to_viewport.transform_point2(position) - SMOOTH_ANCHOR, vector.other_smooth_handle(partner).is_some())
		};

		// The handles are broken by a tap, then Alt is held through a swing and let go before the drag ends
		let raised = SMOOTH_ANCHOR + DVec2::new(0., -80.);
		let released = SMOOTH_ANCHOR + DVec2::new(80., 0.);
		press_at(&mut editor, RIGHT_HANDLE).await;
		move_to(&mut editor, RIGHT_HANDLE + DVec2::new(-5., 0.), ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		move_to(&mut editor, SMOOTH_ANCHOR + DVec2::new(60., -60.), ModifierKeys::ALT).await;
		move_to(&mut editor, raised, ModifierKeys::ALT).await;

		let (held, _) = partner(&editor);
		assert!(held.distance(DVec2::new(0., 80.)) < 1e-6, "holding Alt should have mirrored the partner, which is at {held:?}");

		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		move_to(&mut editor, released, ModifierKeys::empty()).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;

		let (let_go, joined) = partner(&editor);
		assert!(
			let_go.distance(DVec2::new(-100., 0.)) < 1e-6,
			"letting go of Alt should have put the partner back, but it's at {let_go:?}"
		);
		assert!(!joined, "letting go of Alt should have left the handles broken");
	}

	#[tokio::test]
	async fn undo_works_after_a_plain_click_on_a_point() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		drag(&mut editor, C, D).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, B, D]);

		// The clicks add no undo steps of their own, so one undo takes back the drag
		editor.handle_message(DocumentMessage::Undo).await;
		assert_anchors(&editor, layer, &[A, B, C]);
	}

	#[tokio::test]
	async fn shift_snaps_the_angle_of_a_handle_on_either_of_two_selected_paths() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Two paths, each dragged out into a smooth middle anchor with a level handle to the right
		let mut paths = Vec::new();
		for offset in [DVec2::ZERO, DVec2::new(0., 300.)] {
			let (start, middle, handle, end) = (
				DVec2::new(100., 200.) + offset,
				DVec2::new(300., 100.) + offset,
				DVec2::new(380., 100.) + offset,
				DVec2::new(500., 220.) + offset,
			);
			editor.handle_message(DocumentMessage::DeselectAllLayers).await;
			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
			editor.move_mouse(middle.x, middle.y, ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.left_mousedown(middle.x, middle.y, ModifierKeys::empty()).await;
			editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
			editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;
			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, end, ModifierKeys::empty()).await;
			editor.press(Key::Enter, ModifierKeys::empty()).await;
			let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");
			paths.push((layer, middle, handle));
		}
		let nodes = paths.iter().map(|(layer, _, _)| layer.to_node()).collect();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

		for (layer, middle, handle) in paths {
			// Selecting the anchor shows its handles, then clicking one selects only that handle, which is dragged to 37° below level with Shift held
			editor.click_tool(ToolType::Path, MouseKeys::LEFT, middle, ModifierKeys::empty()).await;
			editor.click_tool(ToolType::Path, MouseKeys::LEFT, handle, ModifierKeys::empty()).await;
			let [selected_handle] = selected_points(&editor)[..] else {
				panic!("only the handle should be selected")
			};
			let target = middle + DVec2::from_angle(37_f64.to_radians()) * 100.;
			press_at(&mut editor, handle).await;
			move_to(&mut editor, target, ModifierKeys::SHIFT).await;
			editor.left_mouseup(target.x, target.y, ModifierKeys::SHIFT).await;

			let document = editor.active_document();
			let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
			let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
			let dragged = to_viewport.transform_point2(vector.position_of(selected_handle).expect("the handle should exist"));
			let degrees = (dragged - middle).to_angle().to_degrees();
			assert!((degrees - 30.).abs() < 1e-6, "the handle is at {degrees}° rather than snapped to 30°");
		}
	}

	#[tokio::test]
	async fn a_drag_from_beside_a_segment_beyond_its_hover_distance_leaves_the_selected_points() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::empty()).await;

		// Pressing 7 px from the middle of the second segment, past where hovering highlights it
		let normal = (C - B).perp().normalize();
		let beside = (B + C) / 2. + normal * 7.;
		editor.move_mouse(beside.x, beside.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		drag(&mut editor, beside, beside + DVec2::new(0., 40.)).await;

		assert_anchors(&editor, layer, &[A, B, C]);
	}

	#[tokio::test]
	async fn shift_clicking_a_selected_segment_in_segment_editing_mode_deselects_its_anchors() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_path(&mut editor, &[A, B, C]).await;
		editor.select_tool(ToolType::Path).await;
		editor.handle_message(PathToolMessage::ToggleSegmentEditing).await;

		// Clicks once drawing the overlays has found the segment under the pointer
		async fn click(editor: &mut EditorTestUtils, position: DVec2, modifier_keys: ModifierKeys) {
			editor.move_mouse(position.x, position.y, modifier_keys, MouseKeys::empty()).await;
			editor.handle_message(PathToolMessage::Overlays { context: OverlayContext::default() }).await;
			editor.left_mousedown(position.x, position.y, modifier_keys).await;
			editor.left_mouseup(position.x, position.y, modifier_keys).await;
		}

		let selected_anchor_positions = |editor: &EditorTestUtils| {
			let document = editor.active_document();
			let shape_editor = &editor.editor.dispatcher.message_handlers.tool_message_handler.shape_editor;
			let mut positions = Vec::new();
			for (&layer, state) in &shape_editor.selected_shape_state {
				let Some(vector) = document.network_interface.compute_modified_vector(layer) else { continue };
				let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
				positions.extend(
					state
						.selected_points()
						.filter_map(|point| vector.position_of(point))
						.map(|position| to_viewport.transform_point2(position)),
				);
			}
			positions.sort_by(|a, b| a.x.total_cmp(&b.x));
			positions
		};

		// Both segments are selected, then the first is Shift-clicked again, leaving the anchor it shares with the second
		let (first, second) = ((A + B) / 2., (B + C) / 2.);
		click(&mut editor, first, ModifierKeys::empty()).await;
		click(&mut editor, second, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_positions(&editor), vec![A, B, C]);
		click(&mut editor, first, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_positions(&editor), vec![B, C]);

		// Shift-clicking the second deselects its anchors too
		click(&mut editor, second, ModifierKeys::SHIFT).await;
		assert_eq!(selected_anchor_positions(&editor), Vec::<DVec2>::new());
	}

	#[tokio::test]
	async fn smoothing_an_anchor_on_top_of_its_neighbor_aims_its_handle_at_its_other_neighbor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// The second anchor is dragged out into a smooth one, so the segment from it curves
		let (start, curved, curved_handle, dragged, end) = (DVec2::new(100., 300.), DVec2::new(300., 150.), DVec2::new(400., 150.), DVec2::new(450., 300.), DVec2::new(600., 200.));
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(curved.x, curved.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(curved.x, curved.y, ModifierKeys::empty()).await;
		editor.move_mouse(curved_handle.x, curved_handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(curved_handle.x, curved_handle.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, dragged, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, end, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.expect("the drawn path should be selected");

		// The third anchor is dragged on top of the second, then double-clicked to make it smooth
		drag(&mut editor, dragged, curved).await;
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, curved, ModifierKeys::empty()).await;
		editor.double_click(curved).await;

		let [ManipulatorPointId::Anchor(anchor)] = selected_points(&editor)[..] else {
			panic!("only the smoothed anchor should be selected")
		};
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		let handle_positions = vector.all_connected(anchor).map(|handle| {
			let other_anchor = vector.other_point(handle.segment, anchor).and_then(|point| vector.position_from_id(point));
			let handle = vector.position_of(handle.to_manipulator_point());
			(
				other_anchor.map(|position| to_viewport.transform_point2(position)),
				handle.map(|position| to_viewport.transform_point2(position)),
			)
		});

		for (other_anchor, handle) in handle_positions {
			let (Some(other_anchor), Some(handle)) = (other_anchor, handle) else {
				panic!("both handles should exist")
			};

			// The handle toward the anchor underneath has no direction to take, so it stays put
			if other_anchor.distance(curved) < 1e-6 {
				assert!(handle.distance(curved) < 1e-6, "the handle toward the anchor underneath moved to {handle}");
				continue;
			}

			let angle = (handle - curved).angle_to(end - curved);
			assert!(angle.abs() < 1e-6, "the handle is {}° off the direction to the other neighbor", angle.to_degrees());
		}
	}

	#[tokio::test]
	async fn tab_during_a_handle_drag_swaps_the_dragged_handle_without_switching_tools() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Dragging out of the middle anchor gives it a handle on each side
		let (start, middle, dragged_out, end) = (DVec2::new(100., 300.), DVec2::new(300., 200.), DVec2::new(380., 210.), DVec2::new(500., 320.));
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, start, ModifierKeys::empty()).await;
		editor.move_mouse(middle.x, middle.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(middle.x, middle.y, ModifierKeys::empty()).await;
		editor.move_mouse(dragged_out.x, dragged_out.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(dragged_out.x, dragged_out.y, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, end, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		// Selecting the anchor shows its handles, then one of them is dragged
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, middle, ModifierKeys::empty()).await;
		press_at(&mut editor, dragged_out).await;
		move_to(&mut editor, dragged_out + DVec2::new(20., 30.), ModifierKeys::empty()).await;
		let dragged = selected_points(&editor);

		editor.press(Key::Tab, ModifierKeys::empty()).await;
		let active_tool = editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.tool_data.active_tool_type;
		assert_eq!(active_tool, ToolType::Path, "Tab mid-drag should leave the Path tool active");
		assert_ne!(selected_points(&editor), dragged, "Tab mid-drag should swap which handle is dragged");

		// Holding Tab repeats its key press, which shouldn't swap back
		let swapped = selected_points(&editor);
		editor
			.handle_message(InputPreprocessorMessage::KeyDown {
				key: Key::Tab,
				key_repeat: true,
				modifier_keys: ModifierKeys::empty(),
				time: None,
			})
			.await;
		assert_eq!(selected_points(&editor), swapped, "a repeat of the held Tab shouldn't swap the handles again");
	}

	#[tokio::test]
	async fn a_locked_paths_points_cant_be_dragged() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		// Locked with Ctrl+L while the Pen tool that drew it is still active, then the Path tool chosen with its hotkey
		editor.press(Key::KeyL, ModifierKeys::CONTROL).await;
		editor.press(Key::KeyA, ModifierKeys::empty()).await;
		editor.move_mouse(B.x, B.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(PathToolMessage::Overlays { context: OverlayContext::default() }).await;
		drag(&mut editor, B, B + DVec2::new(40., 60.)).await;
		assert_anchors(&editor, layer, &[A, B, C]);

		// Once unlocked, its points can be dragged again
		editor
			.handle_message(NodeGraphMessage::ToggleLocked {
				node_id: layer.to_node(),
				network_path: Vec::new(),
			})
			.await;
		drag(&mut editor, B, B + DVec2::new(40., 60.)).await;
		assert_anchors(&editor, layer, &[A, B + DVec2::new(40., 60.), C]);
	}

	#[tokio::test]
	async fn a_lasso_released_on_its_start_selects_what_it_encloses() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_path(&mut editor, &[A, B, C]).await;
		editor.select_tool(ToolType::Path).await;

		// A Ctrl-drag loop around the middle anchor, started away from the segments and released exactly where it began
		let start = B + DVec2::new(-50., 50.);
		let loop_points = [start, B + DVec2::new(50., 50.), B + DVec2::new(50., -50.), B + DVec2::new(-50., -50.), start];
		editor.drag_path(&loop_points, ModifierKeys::CONTROL).await;

		assert_eq!(selected_points(&editor).len(), 1, "the lasso should select the anchor it encloses");
	}

	#[tokio::test]
	async fn delete_without_selected_points_deletes_the_selected_layer() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		// A selected point is deleted on its own, leaving the layer
		press_at(&mut editor, B).await;
		editor.left_mouseup(B.x, B.y, ModifierKeys::empty()).await;
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert_anchors(&editor, layer, &[A, C]);

		// With nothing selected left to delete, the layer itself goes
		editor.press(Key::Delete, ModifierKeys::empty()).await;
		assert!(editor.get_selected_layer().await.is_none(), "the layer should have been deleted");
		assert!(editor.active_document().metadata().all_layers().next().is_none(), "the layer is still in the document");
	}

	/// The layer's path flows, each as its anchors' viewport positions in the order the flow runs through them.
	fn flow_anchors(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Vec<Vec<DVec2>> {
		use crate::messages::tool::common_functionality::path_flows::path_flows;

		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface);
		let position = |point| to_viewport.transform_point2(vector.position_from_id(point).expect("the anchor should exist"));

		path_flows(&vector)
			.iter()
			.map(|flow| flow.start().into_iter().chain(flow.segments.iter().map(|segment| segment.end)).map(position).collect())
			.collect()
	}

	/// Each of the layer's segments by its ID.
	fn segments_by_id(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> HashMap<SegmentId, kurbo::PathSeg> {
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		vector.segment_iter().map(|(id, segment, _, _)| (id, segment)).collect()
	}

	fn assert_flows(editor: &EditorTestUtils, layer: LayerNodeIdentifier, expected: &[&[DVec2]]) {
		let flows = flow_anchors(editor, layer);
		assert_eq!(flows.len(), expected.len(), "unexpected path flows {flows:?}");

		for (flow, expected) in flows.iter().zip(expected) {
			assert_eq!(flow.len(), expected.len(), "unexpected path flow {flow:?}, expected {expected:?}");
			for (anchor, expected) in flow.iter().zip(expected.iter()) {
				assert!(anchor.distance(*expected) < 1e-6, "path flow {flow:?} was expected to run through {expected:?}");
			}
		}
	}

	/// Adds a segment to the layer between the anchors at `from` and `to`, placing a new anchor at either where the layer has none,
	/// as a cubic with its handles on its anchors and without marking where its flow begins, as the Pen tool draws.
	async fn add_flow(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier, from: DVec2, to: DVec2) {
		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let to_layer = document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface).inverse();
		let existing = |position: DVec2| vector.anchors().find(|(_, anchor)| anchor.distance(to_layer.transform_point2(position)) < 1e-6).map(|(id, _)| id);

		let point_at = |position: DVec2, messages: &mut Vec<Message>| {
			existing(position).unwrap_or_else(|| {
				let id = PointId::generate();
				let modification_type = VectorModificationType::InsertPoint {
					id,
					position: to_layer.transform_point2(position),
				};
				messages.push(GraphOperationMessage::Vector { layer, modification_type }.into());
				id
			})
		};

		let mut messages = Vec::new();
		let start = point_at(from, &mut messages);
		let end = point_at(to, &mut messages);
		let segment = SegmentId::generate();
		messages.push(
			GraphOperationMessage::Vector {
				layer,
				modification_type: VectorModificationType::InsertSegment {
					id: segment,
					points: [start, end],
					handles: [Some(DVec2::ZERO), Some(DVec2::ZERO)],
				},
			}
			.into(),
		);
		for message in messages {
			editor.handle_message(message).await;
		}
	}

	#[tokio::test]
	async fn reversing_a_path_flow_runs_it_from_its_other_end() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;
		assert_flows(&editor, layer, &[&[A, B, C]]);

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::empty()).await;
		let segments_before: HashSet<SegmentId> = segments_by_id(&editor, layer).into_keys().collect();
		editor.handle_message(PathToolMessage::ReversePathFlows).await;
		assert_flows(&editor, layer, &[&[C, B, A]]);

		// A drawn flow is turned where it's stored, so its segments keep their IDs and the selected anchor stays selected
		assert_eq!(segments_by_id(&editor, layer).into_keys().collect::<HashSet<_>>(), segments_before);
		assert_eq!(selected_points(&editor).len(), 1);

		editor.handle_message(DocumentMessage::Undo).await;
		assert_flows(&editor, layer, &[&[A, B, C]]);
	}

	#[tokio::test]
	async fn reversing_a_curved_path_flow_keeps_its_shape_and_selected_handle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (layer, handle, [start, middle, end]) = select_only_a_handle(&mut editor).await;

		let handle_position = |editor: &EditorTestUtils, handle: ManipulatorPointId| {
			let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
			vector.position_of(handle).expect("the handle should exist")
		};
		let (segments_before, handle_before) = (segments_by_id(&editor, layer), handle_position(&editor, handle));

		editor.handle_message(PathToolMessage::ReversePathFlows).await;
		assert_flows(&editor, layer, &[&[end, middle, start]]);

		// Each segment runs the other way along the same curve
		let segments_after = segments_by_id(&editor, layer);
		assert_eq!(segments_after.len(), segments_before.len());
		for (id, before) in &segments_before {
			let (expected, after) = (before.reverse().to_cubic(), segments_after.get(id).expect("the segment should keep its ID").to_cubic());
			for (expected, after) in [expected.p0, expected.p1, expected.p2, expected.p3].into_iter().zip([after.p0, after.p1, after.p2, after.p3]) {
				assert!(expected.distance(after) < 1e-6, "segment {id:?} should run back along the same curve");
			}
		}

		let [selected] = selected_points(&editor)[..] else {
			panic!("only the handle should still be selected")
		};
		assert!(selected.as_handle().is_some(), "{selected:?} should be a handle");
		assert!(handle_position(&editor, selected).distance(handle_before) < 1e-6, "the selected handle should be the same handle");

		// The handles at the middle anchor stay smooth
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		assert_eq!(vector.smooth_pairs().len(), 1);
	}

	#[tokio::test]
	async fn reversing_a_path_flow_leaves_one_drawn_from_the_same_anchor_apart() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B]).await;
		add_flow(&mut editor, layer, A, C).await;
		assert_flows(&editor, layer, &[&[A, B], &[A, C]]);

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, B, ModifierKeys::empty()).await;
		editor.handle_message(PathToolMessage::ReversePathFlows).await;

		assert_flows(&editor, layer, &[&[B, A], &[A, C]]);
	}

	#[tokio::test]
	async fn reversing_selects_only_the_flow_of_a_segment_selected_at_a_junction() {
		use crate::messages::tool::common_functionality::path_flows::path_flows;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B]).await;
		add_flow(&mut editor, layer, C, B).await;
		add_flow(&mut editor, layer, D, B).await;
		assert_flows(&editor, layer, &[&[A, B], &[C, B], &[D, B]]);

		// Segment mode selects a segment along with its two ends, one of them here where every flow meets
		editor.select_tool(ToolType::Path).await;
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).expect("the path should have a vector");
		let first = path_flows(&vector)[0].segments[0].clone();
		let shape_editor = &mut editor.editor.dispatcher.message_handlers.tool_message_handler.shape_editor;
		let state = shape_editor.selected_shape_state.entry(layer).or_default();
		state.select_segment(first.id);
		state.select_point(ManipulatorPointId::Anchor(first.start));
		state.select_point(ManipulatorPointId::Anchor(first.end));

		editor.handle_message(PathToolMessage::ReversePathFlows).await;

		assert_flows(&editor, layer, &[&[B, A], &[C, B], &[D, B]]);
	}

	#[tokio::test]
	async fn reversing_a_shape_rebuilds_its_incoming_flow() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 300., 200.).await;
		let layer = editor.get_selected_layer().await.expect("the rectangle should be selected");

		let before = flow_anchors(&editor, layer);
		let [flow] = &before[..] else { panic!("the rectangle should be one flow, not {before:?}") };
		let corner = flow[0];

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, corner, ModifierKeys::empty()).await;
		editor.handle_message(PathToolMessage::ReversePathFlows).await;

		let reversed: Vec<DVec2> = flow.iter().rev().copied().collect();
		assert_flows(&editor, layer, &[&reversed]);
	}

	#[tokio::test]
	async fn the_context_menu_offers_reversing() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_path(&mut editor, &[A, B, C]).await;

		editor.click_tool(ToolType::Path, MouseKeys::LEFT, A, ModifierKeys::empty()).await;
		editor.click_tool(ToolType::Path, MouseKeys::RIGHT, A, ModifierKeys::empty()).await;

		let (_, menu) = editor.context_menu().expect("the Path tool's menu should show");
		let entry = menu
			.menu_list_children
			.iter()
			.flatten()
			.find(|entry| entry.value == "Reverse Path Flow")
			.expect("the menu should offer reversing");
		assert!(!entry.disabled);

		editor.pick_context_menu_entry(&["Reverse Path Flow"]).await;
		assert_flows(&editor, layer, &[&[C, B, A]]);
	}

	#[tokio::test]
	async fn breaking_an_ellipse_at_an_anchor_leaves_the_two_new_anchors_independent() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_ellipse(100., 100., 300., 200.).await;
		let layer = editor.get_selected_layer().await.expect("the drawn ellipse should be selected");

		let right = anchors(&editor, layer).into_iter().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
		editor.click_tool(ToolType::Path, MouseKeys::LEFT, right, ModifierKeys::empty()).await;
		editor.handle_message(PathToolMessage::BreakPath).await;
		assert_eq!(anchors(&editor, layer).len(), 5, "breaking should split the anchor in two");

		// Each handle with its anchor's position and its own, in layer space
		let handles = |editor: &EditorTestUtils| -> std::collections::HashMap<ManipulatorPointId, (DVec2, DVec2)> {
			let vector = editor.active_document().network_interface.compute_modified_vector(layer).unwrap();
			vector
				.segment_ids()
				.into_iter()
				.flat_map(|segment| [ManipulatorPointId::PrimaryHandle(segment), ManipulatorPointId::EndHandle(segment)])
				.filter_map(|handle| Some((handle, (vector.anchor_position_of(handle)?, vector.position_of(handle)?))))
				.collect()
		};
		let before = handles(&editor);

		let dragged_to = right + DVec2::new(50., 0.);
		drag(&mut editor, right, dragged_to).await;
		let after = handles(&editor);

		// The drag moves only one of the two split anchors, so the other one tells whether it took a handle along
		let anchors_at = |position: DVec2| anchors(&editor, layer).into_iter().filter(|anchor| anchor.distance(position) < 1e-6).count();
		assert_eq!(anchors_at(dragged_to), 1, "one split anchor should have been dragged");
		assert_eq!(anchors_at(right), 1, "the other split anchor should have stayed put");

		// Every handle moves exactly as its own anchor does, so the anchor left behind keeps its handle where it was
		for (handle, (anchor_before, position_before)) in &before {
			let (anchor_after, position_after) = after[handle];
			let anchor_moved = anchor_after - *anchor_before;
			let handle_moved = position_after - *position_before;
			assert!(
				(handle_moved - anchor_moved).length() < 1e-6,
				"{handle:?} moved by {handle_moved} while its anchor moved by {anchor_moved}"
			);
		}
	}

	#[tokio::test]
	async fn aborting_box_select_inside_unselected_layer_restores_empty_selection() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 260., 260.).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.select_tool(ToolType::Path).await;

		let start = DVec2::new(180., 180.);
		let end = DVec2::new(320., 320.);
		editor.move_mouse(start.x, start.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(start.x, start.y, ModifierKeys::empty()).await;
		move_to(&mut editor, end, ModifierKeys::empty()).await;
		assert!(editor.get_selected_layer().await.is_some());

		editor.mousedown(
			EditorPointerState {
				editor_position: end,
				mouse_keys: MouseKeys::LEFT | MouseKeys::RIGHT,
				..Default::default()
			},
			ModifierKeys::empty(),
		).await;
		editor.left_mouseup(end.x, end.y, ModifierKeys::empty()).await;

		assert!(editor.get_selected_layer().await.is_none());
	}

	#[tokio::test]
	async fn aborting_lasso_select_inside_unselected_layer_restores_empty_selection() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 260., 260.).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.select_tool(ToolType::Path).await;

		let start = DVec2::new(180., 180.);
		let end = DVec2::new(320., 320.);
		editor.move_mouse(start.x, start.y, ModifierKeys::CONTROL, MouseKeys::empty()).await;
		editor.left_mousedown(start.x, start.y, ModifierKeys::CONTROL).await;
		move_to(&mut editor, end, ModifierKeys::CONTROL).await;
		assert!(editor.get_selected_layer().await.is_some());

		editor.mousedown(
			EditorPointerState {
				editor_position: end,
				mouse_keys: MouseKeys::LEFT | MouseKeys::RIGHT,
				..Default::default()
			},
			ModifierKeys::CONTROL,
		).await;
		editor.left_mouseup(end.x, end.y, ModifierKeys::CONTROL).await;

		assert!(editor.get_selected_layer().await.is_none());
	}
}
