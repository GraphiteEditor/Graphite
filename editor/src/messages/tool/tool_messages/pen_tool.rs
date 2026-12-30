use super::tool_prelude::*;
use crate::consts::{COLOR_OVERLAY_BLUE, COLOR_OVERLAY_BLUE_05, HIDE_HANDLE_DISTANCE, SEGMENT_OVERLAY_SIZE};
use crate::messages::input_mapper::utility_types::pointer::MouseKeys;
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
use crate::messages::portfolio::document::overlays::utility_functions::path_overlays;
use crate::messages::portfolio::document::overlays::utility_types::{DrawHandles, OverlayContext};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::color_selector::{
	DrawingToolState, apply_fill_color_pick, apply_fill_enabled, apply_stroke_color_pick, apply_stroke_enabled, apply_working_colors, reset_colors_on_deactivation, swap_fill_and_stroke,
	sync_drawing_state,
};
use crate::messages::tool::common_functionality::graph_modification_utils::{self, merge_layers};
use crate::messages::tool::common_functionality::resize::translation_transform_set;
use crate::messages::tool::common_functionality::shape_editor::{HandleSmoothness, ShapeState};
use crate::messages::tool::common_functionality::snap_session::{FeatureMap, Locus, Moving, PointOptions, SnapSession, SnapView, snapping_hints};
use crate::messages::tool::common_functionality::stroke_options::{StrokeOptionsUpdate, apply_stroke_option, create_stroke_options_popover_widget};
use crate::messages::tool::common_functionality::tap_or_hold::TapOrHold;
use crate::messages::tool::common_functionality::utility_functions::{calculate_segment_angle, closest_point, is_almost_smooth, should_extend};
use crate::messages::tool::utility_types::DocumentToolData;
use glam::DMat2;
use graph_craft::document::NodeId;
use graphene_std::Color;
use graphene_std::vector::misc::{HandleId, HandleType, ManipulatorPointId, dvec2_to_point};
use graphene_std::vector::misc::{is_linear, pathseg_points};
use graphene_std::vector::style::FillChoice;
use graphene_std::vector::{PointId, SegmentId, VectorGeometry, VectorModificationType};
use kurbo::{BezPath, CubicBez, PathSeg};

#[derive(Default, ExtractField)]
pub struct PenTool {
	fsm_state: PenToolFsmState,
	tool_data: PenToolData,
	options: PenOptions,
}

pub struct PenOptions {
	drawing: DrawingToolState,
	pen_overlay_mode: PenOverlayMode,
}

impl Default for PenOptions {
	fn default() -> Self {
		Self {
			drawing: DrawingToolState::new(true),
			pen_overlay_mode: PenOverlayMode::FrontierHandles,
		}
	}
}

#[impl_message(Message, ToolMessage, Pen)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PenToolMessage {
	// Standard messages
	Abort,
	SelectionChanged,
	SwitchedToAnotherTool,
	WorkingColorChanged,
	Overlays {
		context: OverlayContext,
	},

	// Tool-specific messages
	/// Sent by a press appending to the selected layer, to add the drawing's first anchor to it at a viewport position.
	AddPointLayerPosition {
		layer: LayerNodeIdentifier,
		viewport: DVec2,
	},
	Confirm,
	DragStart {
		append_to_selected: Key,
	},
	DragStop,
	/// Sent by a press to place its anchor, after the graph has re-evaluated if the press merged two layers.
	PlacePressedAnchor {
		merged: bool,
	},
	PointerMove {
		snap_angle: Key,
		smoothness_modifier: Key,
		lock_angle: Key,
		move_anchor_with_handles: Key,
	},
	PointerOutsideViewport {
		snap_angle: Key,
		smoothness_modifier: Key,
		lock_angle: Key,
		move_anchor_with_handles: Key,
	},
	/// Sent once the document has reverted a history step and the graph has re-evaluated, so an in-progress drawing rewinds to the previous anchor.
	Undo,
	/// Sent once the document has re-applied a history step and the graph has re-evaluated, so an in-progress drawing advances to the restored anchor.
	Redo,
	UpdateOptions {
		options: PenOptionsUpdate,
	},
	RecalculateLatestPointsPosition,
	RemovePreviousHandle,
	GRS {
		grab: Key,
		rotate: Key,
		scale: Key,
	},
	FinalPosition {
		final_position: DVec2,
	},
	SwapHandles,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum PenToolFsmState {
	#[default]
	Ready,
	/// The smoothness is absent while the dragged handle has no opposite handle for Alt to act on.
	DraggingHandle(Option<HandleSmoothness>),
	PlacingAnchor,
	GRSHandle,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Eq, Hash, Copy, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PenOverlayMode {
	AllHandles = 0,
	FrontierHandles = 1,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PenOptionsUpdate {
	FillColor(FillChoice),
	FillEnabled(bool),
	StrokeOption(StrokeOptionsUpdate),
	StrokeColor(Option<Color>),
	StrokeEnabled(bool),
	SwapFillAndStroke,
	WorkingColorsChanged,
	OverlayModeType(PenOverlayMode),
}

impl ToolMetadata for PenTool {
	fn icon_name(&self) -> String {
		"VectorPenTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Pen Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Draws paths point-by-point with precise curves. Click to place a sharp corner, or click and drag to pull out handles for a smooth curve through the new point.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Pen
	}
}

impl ToolEditTarget for PenTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::path()
	}
}

impl ToolGuideGrabbing for PenTool {}

impl ToolContextMenu for PenTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, PenToolFsmState::Ready)
	}
}

impl LayoutHolder for PenTool {
	fn layout(&self) -> Layout {
		let mut widgets = self.options.drawing.fill.create_widgets(
			"Fill:",
			|checkbox: &CheckboxInput| {
				PenToolMessage::UpdateOptions {
					options: PenOptionsUpdate::FillEnabled(checkbox.checked),
				}
				.into()
			},
			|color: &ColorInput| {
				PenToolMessage::UpdateOptions {
					options: PenOptionsUpdate::FillColor(FillChoice::from(&color.value)),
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
				.on_update(|_| {
					PenToolMessage::UpdateOptions {
						options: PenOptionsUpdate::SwapFillAndStroke,
					}
					.into()
				})
				.widget_instance(),
		);
		widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());

		widgets.append(&mut self.options.drawing.stroke.create_widgets(
			"Stroke:",
			|checkbox: &CheckboxInput| {
				PenToolMessage::UpdateOptions {
					options: PenOptionsUpdate::StrokeEnabled(checkbox.checked),
				}
				.into()
			},
			|color: &ColorInput| {
				PenToolMessage::UpdateOptions {
					options: PenOptionsUpdate::StrokeColor(color.value.as_solid().map(Color::from)),
				}
				.into()
			},
		));

		let weight_disabled = self.options.drawing.stroke.enabled == Some(false);
		widgets.push(create_stroke_options_popover_widget(&self.options.drawing, weight_disabled, |update| {
			PenToolMessage::UpdateOptions {
				options: PenOptionsUpdate::StrokeOption(update),
			}
			.into()
		}));

		widgets.push(Separator::new(SeparatorStyle::Section).widget_instance());

		widgets.push(
			RadioInput::new(vec![
				RadioEntryData::new("all")
					.icon("HandleVisibilityAll")
					.tooltip_label("Show All Handles")
					.tooltip_description("Show all handles regardless of selection.")
					.on_update(move |_| {
						PenToolMessage::UpdateOptions {
							options: PenOptionsUpdate::OverlayModeType(PenOverlayMode::AllHandles),
						}
						.into()
					}),
				RadioEntryData::new("frontier")
					.icon("HandleVisibilityFrontier")
					.tooltip_label("Show Frontier Handles")
					.tooltip_description("Show only handles at the frontiers of the segments connected to selected points.")
					.on_update(move |_| {
						PenToolMessage::UpdateOptions {
							options: PenOptionsUpdate::OverlayModeType(PenOverlayMode::FrontierHandles),
						}
						.into()
					}),
			])
			.selected_index(Some(self.options.pen_overlay_mode as u32))
			.widget_instance(),
		);

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for PenTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		// Switching to another tool resets the fill/stroke colors so the next activation starts from the working colors (the swap state persists)
		if matches!(&message, ToolMessage::Pen(PenToolMessage::SwitchedToAnotherTool)) {
			reset_colors_on_deactivation(&mut self.options.drawing, context.global_tool_data);
			return;
		}

		if matches!(&message, ToolMessage::Pen(PenToolMessage::Abort)) && self.fsm_state == PenToolFsmState::Ready {
			// Escape with nothing under way puts back to sleep whatever resting the pointer had woken
			context.snap_session.sleep_all();
			responses.add(OverlaysMessage::Draw);
		}

		if matches!(&message, ToolMessage::Pen(PenToolMessage::SelectionChanged))
			&& self.fsm_state == PenToolFsmState::Ready
			&& sync_drawing_state(&mut self.options.drawing, true, true, context.global_tool_data, context.document)
		{
			self.send_layout(responses, LayoutTarget::ToolOptions);
		}

		let ToolMessage::Pen(PenToolMessage::UpdateOptions { options }) = message else {
			self.fsm_state.process_event(message, &mut self.tool_data, context, &self.options, responses, true);
			return;
		};

		match options {
			PenOptionsUpdate::OverlayModeType(overlay_mode_type) => {
				self.options.pen_overlay_mode = overlay_mode_type;
				responses.add(OverlaysMessage::Draw);
			}
			PenOptionsUpdate::StrokeOption(update) => {
				apply_stroke_option(&mut self.options.drawing, update, context.document, responses);
			}
			PenOptionsUpdate::FillColor(fill_choice) => {
				apply_fill_color_pick(&mut self.options.drawing, fill_choice, context.document, responses);
			}
			PenOptionsUpdate::FillEnabled(enabled) => {
				apply_fill_enabled(&mut self.options.drawing, enabled, context.global_tool_data, context.document, responses);
			}
			PenOptionsUpdate::StrokeColor(color) => {
				apply_stroke_color_pick(&mut self.options.drawing, color, context.document, responses);
			}
			PenOptionsUpdate::StrokeEnabled(enabled) => {
				apply_stroke_enabled(&mut self.options.drawing, enabled, context.global_tool_data, context.document, responses);
			}
			PenOptionsUpdate::SwapFillAndStroke => {
				swap_fill_and_stroke(&mut self.options.drawing, context.document, responses);
			}
			PenOptionsUpdate::WorkingColorsChanged => {
				apply_working_colors(&mut self.options.drawing, context.global_tool_data, context.document);
			}
		}

		self.send_layout(responses, LayoutTarget::ToolOptions);
	}

	fn actions(&self) -> ActionList {
		match self.fsm_state {
			PenToolFsmState::Ready | PenToolFsmState::GRSHandle => actions!(PenToolMessageDiscriminant;
				DragStart,
				DragStop,
				Confirm,
				Abort,
				PointerMove,
				FinalPosition
			),
			// Only a handle drag has handles to swap, so elsewhere Tab is left to the Select/Path toggle
			PenToolFsmState::DraggingHandle(_) => actions!(PenToolMessageDiscriminant;
				DragStart,
				DragStop,
				PointerMove,
				Confirm,
				Abort,
				RemovePreviousHandle,
				GRS,
				SwapHandles
			),
			PenToolFsmState::PlacingAnchor => actions!(PenToolMessageDiscriminant;
				DragStart,
				DragStop,
				PointerMove,
				Confirm,
				Abort,
				RemovePreviousHandle,
				GRS
			),
		}
	}
}

impl ToolTransition for PenTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(PenToolMessage::Abort.into()),
			switched_to_another_tool: Some(PenToolMessage::SwitchedToAnotherTool.into()),
			selection_changed: Some(PenToolMessage::SelectionChanged.into()),
			graph_changed: Some(PenToolMessage::SelectionChanged.into()),
			working_color_changed: Some(PenToolMessage::WorkingColorChanged.into()),
			overlay_provider: Some(|context| PenToolMessage::Overlays { context }.into()),
			..Default::default()
		}
	}
}
#[derive(Clone, Debug, Default)]
struct ModifierState {
	snap_angle: bool,
	lock_angle: bool,
	smoothness_modifier: bool,
	move_anchor_with_handles: bool,
}
#[derive(Clone, Debug)]
struct LastPoint {
	id: PointId,
	pos: DVec2,
	in_segment: Option<SegmentId>,
	handle_start: DVec2,
}

/// The drawing as it stood before a press began placing its next segment, which canceling that press's drag goes back to.
#[derive(Clone, Debug)]
struct DrawingBeforePress {
	latest_points: Vec<LastPoint>,
	point_index: usize,
	handle_end: Option<DVec2>,
	angle: f64,
	path_closed: bool,
	prior_segment_layer: Option<LayerNodeIdentifier>,
	prior_segment_endpoint: Option<PointId>,
	prior_segment: Option<SegmentId>,
	prior_segments: Option<Vec<SegmentId>>,
}

/// The type of handle which is dragged by the cursor (under the cursor).
///
/// ![Terminology](https://files.keavon.com/-/EachNotedLovebird/capture.png)
#[derive(Clone, Debug, Default, PartialEq, Copy)]
enum TargetHandle {
	#[default]
	None,
	/// This is the handle being dragged and represents the out handle of the next preview segment that will be placed
	/// after the current preview segment is finalized. Its position is stored in `tool_data.next_handle_start`.
	///
	/// Pressing Tab swaps to the opposite handle type. The swapped handle can be either [`ManipulatorPointId::PreviewInHandle`]
	/// or, in the case of a bent segment, [`ManipulatorPointId::EndHandle`] or [`ManipulatorPointId::PrimaryHandle`].
	///
	/// When closing a path, the handle being dragged becomes the end handle of the currently placed anchor.
	///
	/// ![Terminology](https://files.keavon.com/-/EachNotedLovebird/capture.png)
	FuturePreviewOutHandle,
	/// The opposite handle that is drawn after placing an anchor and starting to drag the "next handle start",
	/// continuing until Tab is pressed to swap the handles.
	///
	/// ![Terminology](https://files.keavon.com/-/EachNotedLovebird/capture.png)
	PreviewInHandle,
	/// This is the primary handle of the segment from whose endpoint a new handle is being drawn.
	/// When closing the path, the handle being dragged will be the [`TargetHandle::PreviewInHandle`] (see its documentation);
	/// otherwise, it will be [`TargetHandle::FuturePreviewOutHandle`].
	///
	/// If a handle is dragged from a different endpoint within the same layer, the opposite handle will be
	/// `ManipulatorPoint::Primary` if that point is the starting point of its path.
	///
	/// ![Terminology](https://files.keavon.com/-/EachNotedLovebird/capture.png)
	PriorOutHandle(SegmentId),
	/// This is the end handle of the segment from whose endpoint a new handle is being drawn (same cases apply
	/// as mentioned in [`TargetHandle::PriorOutHandle`]). If a handle is dragged from a different endpoint within the same
	/// layer, the opposite handle will be `ManipulatorPoint::EndHandle` if that point is the end point of its path.
	///
	/// ![Terminology](https://files.keavon.com/-/EachNotedLovebird/capture.png)
	PriorInHandle(SegmentId),
}

#[derive(Clone, Debug, Default)]
struct PenToolData {
	latest_points: Vec<LastPoint>,
	point_index: usize,
	handle_end: Option<DVec2>,
	next_point: DVec2,
	next_handle_start: DVec2,

	handles_smooth: bool,

	angle: f64,
	auto_panning: AutoPanning,
	modifiers: ModifierState,

	/// The layer's transform to document space as it was when a press joined the layer to another, kept while that press waits for the merged path to place its anchor in.
	merging_from: Option<DAffine2>,
	/// The release, confirmation, and latest pointer move that arrive during that wait.
	held_input: Vec<PenToolMessage>,
	/// Kept from a press after the drawing's first, until its drag ends, so canceling the drag cancels only its segment.
	before_press: Option<DrawingBeforePress>,
	/// Before a drawing, the anchor in document space that a press would continue it from, and the view it was found in, since panning or zooming moves it from under the pointer.
	hovered_continuation: Option<(DVec2, DAffine2)>,

	previous_handle_start_pos: DVec2,
	previous_handle_end_pos: Option<DVec2>,
	smoothness_tap_or_hold: TapOrHold,
	grs_handles_smooth: bool,
	alt_pressed: bool,
	space_pressed: bool,
	/// The dragged handle, its anchor, and any opposite handle, which Space slides together from where they were in document space.
	anchor_slide: Vec<FeatureMap>,
	/// Tracks whether to switch from `HandleSmoothness::Smooth` to `HandleSmoothness::Sharp`
	/// after releasing Ctrl, specifically when Ctrl was held before the handle was dragged from the anchor.
	switch_to_sharp_on_ctrl_release: bool,
	/// Keeps the cursor hidden through each pointer move, including those sent by key presses, while the handles are swapped.
	handle_swapped: bool,
	/// Prevents conflicts when the handle's angle is already locked and it passes near the anchor,
	/// avoiding unintended direction changes. Specifically handles the case where a handle is being dragged,
	/// and Ctrl is pressed near the anchor to make it smooth with its opposite handle.
	angle_locked: bool,
	/// Ignores the lock-angle key (Ctrl) still held from the undo/redo shortcut until it is released and pressed again, so the restored preview isn't forced onto the previously locked angle.
	suppress_lock_angle: bool,
	/// Same as `suppress_lock_angle`, for the angle-snap key (Shift) held during the Ctrl+Shift+Z redo.
	suppress_snap_angle: bool,
	path_closed: bool,

	/// How the opposite handle follows the dragged one. Tapping Alt toggles between sharp and smooth, and holding it while moving makes them symmetric (or asymmetric if already symmetric).
	handle_smoothness: HandleSmoothness,
	/// The smoothness that tapping Alt broke from, which tapping it again goes back to.
	smoothness_before_break: Option<HandleSmoothness>,
	/// Whether the dragged handle has an opposite handle across its anchor.
	has_opposite_handle: bool,
	prior_segment_layer: Option<LayerNodeIdentifier>,
	current_layer: Option<LayerNodeIdentifier>,
	prior_segment_endpoint: Option<PointId>,
	prior_segment: Option<SegmentId>,

	/// For vector meshes, storing all the previous segments the last anchor point was connected to
	prior_segments: Option<Vec<SegmentId>>,
	handle_type: TargetHandle,
	handle_start_offset: Option<DVec2>,
	handle_end_offset: Option<DVec2>,
}

impl PenToolData {
	fn latest_point(&self) -> Option<&LastPoint> {
		self.latest_points.get(self.point_index)
	}

	fn latest_point_mut(&mut self) -> Option<&mut LastPoint> {
		self.latest_points.get_mut(self.point_index)
	}

	fn add_point(&mut self, point: LastPoint) {
		self.point_index = (self.point_index + 1).min(self.latest_points.len());
		self.latest_points.truncate(self.point_index);
		self.latest_points.push(point);
	}

	fn cleanup(&mut self, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		self.handle_end = None;
		self.latest_points.clear();
		self.point_index = 0;
		self.suppress_lock_angle = false;
		self.suppress_snap_angle = false;
		self.merging_from = None;
		self.held_input.clear();
		self.before_press = None;

		snap_session.end_gesture();
		responses.add(OverlaysMessage::Draw);
	}

	fn remember_before_press(&mut self) {
		self.before_press = Some(DrawingBeforePress {
			latest_points: self.latest_points.clone(),
			point_index: self.point_index,
			handle_end: self.handle_end,
			angle: self.angle,
			path_closed: self.path_closed,
			prior_segment_layer: self.prior_segment_layer,
			prior_segment_endpoint: self.prior_segment_endpoint,
			prior_segment: self.prior_segment,
			prior_segments: self.prior_segments.clone(),
		});
	}

	/// Puts the drawing back as it was before the press that began the canceled drag, returning false if the drag is the drawing's first.
	fn restore_before_press(&mut self) -> bool {
		let Some(before) = self.before_press.take() else { return false };

		self.latest_points = before.latest_points;
		self.point_index = before.point_index;
		self.handle_end = before.handle_end;
		self.angle = before.angle;
		self.path_closed = before.path_closed;
		self.prior_segment_layer = before.prior_segment_layer;
		self.prior_segment_endpoint = before.prior_segment_endpoint;
		self.prior_segment = before.prior_segment;
		self.prior_segments = before.prior_segments;

		self.handle_swapped = false;
		self.handle_end_offset = None;
		self.handle_start_offset = None;

		true
	}

	/// The anchor of any layer closest to a position in the viewport, within the snapping tolerance.
	fn closest_anchor(&self, document: &DocumentMessageHandler, viewport_position: DVec2, layers: impl Iterator<Item = LayerNodeIdentifier>) -> Option<(LayerNodeIdentifier, PointId, DVec2)> {
		closest_point(document, viewport_position, crate::consts::SNAP_POINT_TOLERANCE, layers, |_| false)
	}

	/// The anchor of any path, leaving out artboards, that a point placed at a position in the viewport joins.
	fn joined_anchor(&self, document: &DocumentMessageHandler, viewport_position: DVec2) -> Option<(LayerNodeIdentifier, PointId, DVec2)> {
		let paths = document.metadata().all_layers().filter(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[]));
		self.closest_anchor(document, viewport_position, paths)
	}

	/// Where a point placed at a viewport position joins what's already drawn, in document space: on an anchor of any path, or else on the nearest point of a selected path's segment, which gains an anchor there.
	fn joined_point(&self, document: &DocumentMessageHandler, shape_editor: &ShapeState, viewport_position: DVec2) -> Option<DVec2> {
		if let Some((layer, _, position)) = self.joined_anchor(document, viewport_position) {
			return Some(layer_to_document(document, layer).transform_point2(position));
		}

		let segment = shape_editor.upper_closest_segment(&document.network_interface, viewport_position, crate::consts::SNAP_POINT_TOLERANCE)?;
		Some(document.metadata().document_to_viewport.inverse().transform_point2(segment.closest_point_to_viewport()))
	}

	/// The viewport position of the pointer's `joined_point`, or else of the pointer itself.
	fn joined_viewport_position(&self, document: &DocumentMessageHandler, shape_editor: &ShapeState, pointer: DVec2) -> DVec2 {
		self.joined_point(document, shape_editor, pointer)
			.map_or(pointer, |joined| document.metadata().document_to_viewport.transform_point2(joined))
	}

	/// The anchor of a selected path, or a path in a selected group, that a press at a viewport position continues drawing from, with its position in its layer's space.
	fn continued_anchor(&self, document: &DocumentMessageHandler, viewport_position: DVec2) -> Option<(LayerNodeIdentifier, PointId, DVec2)> {
		let selected_nodes = document.network_interface.selected_nodes();
		let metadata = document.metadata();
		let inside_selected_groups = selected_nodes
			.selected_layers_except_artboards(&document.network_interface)
			.flat_map(|layer| layer.descendants(metadata));
		let extendable = selected_nodes.selected_layers(metadata).chain(inside_selected_groups);

		self.closest_anchor(document, viewport_position, extendable)
	}

	/// Where a press at a viewport position begins drawing, in document space, if it joins what's already drawn: on an anchor it continues from, or else on its `joined_point`.
	fn joined_start(&self, document: &DocumentMessageHandler, shape_editor: &ShapeState, viewport_position: DVec2) -> Option<DVec2> {
		if let Some((layer, _, position)) = self.continued_anchor(document, viewport_position) {
			return Some(layer_to_document(document, layer).transform_point2(position));
		}

		self.joined_point(document, shape_editor, viewport_position)
	}

	/// Snaps the next stretch of drawing to everything but what follows the pointer, which is the anchor the handles are pulled from once it is in the path.
	fn begin_snapping_gesture(&mut self, snap_session: &mut SnapSession, view: SnapView, layer: Option<LayerNodeIdentifier>) {
		self.anchor_slide.clear();

		let mut moving = Moving::default();
		if let Some(layer) = layer {
			moving.edited.push(layer);

			if self.handle_end.is_none()
				&& let Some(point) = self.latest_point()
			{
				moving.anchors.push((layer, point.id));
			}
			if self.path_closed
				&& let Some(point) = self.prior_segment_endpoint
			{
				moving.anchors.push((self.prior_segment_layer.unwrap_or(layer), point));
			}
		}

		snap_session.begin_gesture_following_edits(view, moving);
	}

	/// Reads the modifier key states, applying the post-undo/redo angle-lock and angle-snap suppression.
	fn read_modifiers(&mut self, input: &InputPreprocessorMessageHandler, snap_angle: Key, smoothness_modifier: Key, lock_angle: Key, move_anchor_with_handles: Key) -> ModifierState {
		let lock_angle_held = input.keyboard.key(lock_angle);
		if self.suppress_lock_angle && !lock_angle_held {
			self.suppress_lock_angle = false;
		}

		let snap_angle_held = input.keyboard.key(snap_angle);
		if self.suppress_snap_angle && !snap_angle_held {
			self.suppress_snap_angle = false;
		}

		ModifierState {
			snap_angle: snap_angle_held && !self.suppress_snap_angle,
			lock_angle: lock_angle_held && !self.suppress_lock_angle,
			smoothness_modifier: input.keyboard.key(smoothness_modifier),
			move_anchor_with_handles: input.keyboard.key(move_anchor_with_handles),
		}
	}

	/// Check whether target handle is primary, end, or `self.handle_end`
	fn check_end_handle_type(&self, vector: &VectorGeometry) -> TargetHandle {
		match (self.handle_end, self.prior_segment_endpoint, self.prior_segment, self.path_closed) {
			(Some(_), _, _, false) => TargetHandle::PreviewInHandle,
			(None, Some(point), Some(segment), false) | (Some(_), Some(point), Some(segment), true) => {
				if vector.segment_start_from_id(segment) == Some(point) {
					TargetHandle::PriorOutHandle(segment)
				} else {
					TargetHandle::PriorInHandle(segment)
				}
			}
			_ => TargetHandle::None,
		}
	}

	fn check_grs_end_handle(&self, vector: &VectorGeometry) -> TargetHandle {
		let Some(point) = self.latest_point().map(|point| point.id) else { return TargetHandle::None };
		let Some(segment) = self.prior_segment else { return TargetHandle::None };

		if vector.segment_start_from_id(segment) == Some(point) {
			TargetHandle::PriorOutHandle(segment)
		} else {
			TargetHandle::PriorInHandle(segment)
		}
	}

	fn get_opposite_handle_type(&self, handle_type: TargetHandle, vector: &VectorGeometry) -> TargetHandle {
		match handle_type {
			TargetHandle::FuturePreviewOutHandle => self.check_end_handle_type(vector),
			TargetHandle::PreviewInHandle => match (self.path_closed, self.prior_segment_endpoint, self.prior_segment) {
				(true, Some(point), Some(segment)) => {
					if vector.segment_start_from_id(segment) == Some(point) {
						TargetHandle::PriorOutHandle(segment)
					} else {
						TargetHandle::PriorInHandle(segment)
					}
				}
				(false, _, _) => TargetHandle::FuturePreviewOutHandle,
				_ => TargetHandle::None,
			},
			_ => {
				if self.path_closed {
					TargetHandle::PreviewInHandle
				} else {
					TargetHandle::FuturePreviewOutHandle
				}
			}
		}
	}

	fn update_handle_type(&mut self, handle_type: TargetHandle) {
		self.handle_type = handle_type;
	}

	fn dragging_handle_state(&self) -> PenToolFsmState {
		PenToolFsmState::DraggingHandle(self.has_opposite_handle.then_some(self.handle_smoothness))
	}

	fn update_has_opposite_handle(&mut self, vector: &VectorGeometry) {
		let opposite = self.get_opposite_handle_type(self.handle_type, vector);
		self.has_opposite_handle = self.target_handle_position(opposite, vector).is_some();
	}

	/// Breaks the handles apart, or puts them back to following each other as they did before the break.
	fn toggle_handle_smoothness(&mut self, vector: Option<&VectorGeometry>) {
		if self.handle_smoothness != HandleSmoothness::Sharp {
			self.smoothness_before_break = Some(self.handle_smoothness);
			self.handle_smoothness = HandleSmoothness::Sharp;
			return;
		}

		let last_segment = self.prior_segment;
		if let Some(latest) = self.latest_point_mut() {
			latest.in_segment = last_segment;
		}

		// A retracted opposite handle has no length of its own to keep, so it mirrors the dragged one instead
		let opposite_retracted = vector.is_some_and(|vector| {
			let opposite = self.get_opposite_handle_type(self.handle_type, vector);
			self.target_handle_position(opposite, vector)
				.is_some_and(|position| position.distance_squared(self.next_point) < f64::EPSILON)
		});
		self.handle_smoothness = match self.smoothness_before_break.take() {
			_ if opposite_retracted => HandleSmoothness::Symmetric,
			Some(smoothness) => smoothness,
			None => HandleSmoothness::Smooth,
		};
	}

	fn update_target_handle_pos(&mut self, handle_type: TargetHandle, anchor_pos: DVec2, responses: &mut VecDeque<Message>, delta: DVec2, layer: LayerNodeIdentifier) {
		match handle_type {
			TargetHandle::FuturePreviewOutHandle => {
				self.next_handle_start = delta;
			}
			TargetHandle::PreviewInHandle => {
				if let Some(handle) = self.handle_end.as_mut() {
					*handle = delta;
				}
			}
			TargetHandle::PriorInHandle(segment) => {
				let relative_position = delta - anchor_pos;
				let modification_type = VectorModificationType::SetHandlePosition {
					handle: HandleId::end(segment),
					relative_position,
				};
				responses.add(GraphOperationMessage::Vector { layer, modification_type });
			}
			TargetHandle::PriorOutHandle(segment) => {
				let relative_position = delta - anchor_pos;
				let modification_type = VectorModificationType::SetHandlePosition {
					handle: HandleId::primary(segment),
					relative_position,
				};
				responses.add(GraphOperationMessage::Vector { layer, modification_type });
			}
			TargetHandle::None => {}
		}
	}

	fn target_handle_position(&self, handle_type: TargetHandle, vector: &VectorGeometry) -> Option<DVec2> {
		match handle_type {
			TargetHandle::PriorOutHandle(segment) => vector.position_of(ManipulatorPointId::PrimaryHandle(segment)),
			TargetHandle::PriorInHandle(segment) => vector.position_of(ManipulatorPointId::EndHandle(segment)),
			TargetHandle::PreviewInHandle => self.handle_end,
			TargetHandle::FuturePreviewOutHandle => Some(self.next_handle_start),
			TargetHandle::None => None,
		}
	}

	/// Remove the handles selected when swapping handles
	fn cleanup_target_selections(&self, shape_editor: &mut ShapeState, layer: Option<LayerNodeIdentifier>, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let Some(shape_state) = layer.and_then(|layer| shape_editor.selected_shape_state.get_mut(&layer)) else {
			return;
		};

		let Some(vector) = layer.and_then(|layer| document.network_interface.compute_modified_vector(layer)) else {
			return;
		};

		match self.check_end_handle_type(&vector) {
			TargetHandle::PriorInHandle(segment) => shape_state.deselect_point(ManipulatorPointId::EndHandle(segment)),
			TargetHandle::PriorOutHandle(segment) => shape_state.deselect_point(ManipulatorPointId::PrimaryHandle(segment)),
			_ => {}
		}
		responses.add(OverlaysMessage::Draw);
	}

	/// Takes back the drawing's first anchor if the drawing is canceled before a segment is drawn from it, along with its layer if that anchor is all the layer holds.
	/// Ending the drawing with Enter instead keeps the anchor, as intended for building point clouds.
	fn remove_lone_initial_anchor(&self, document: &DocumentMessageHandler, layer: Option<LayerNodeIdentifier>, responses: &mut VecDeque<Message>) {
		// A drawing begun from an anchor already in the layer leaves that anchor be
		let begun_from_existing_anchor = self.prior_segment_endpoint.is_some() && self.prior_segment_layer == layer;
		if self.point_index != 0 || begun_from_existing_anchor {
			return;
		}

		let Some(layer) = layer else { return };
		let Some(id) = self.latest_point().map(|point| point.id) else { return };
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };

		if vector.anchor_points().count() == 1 {
			responses.add(NodeGraphMessage::DeleteNodes {
				node_ids: vec![layer.to_node()],
				delete_children: true,
			});
			responses.add(NodeGraphMessage::RunDocumentGraph);
		} else {
			let modification_type = VectorModificationType::RemovePoint { id };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });
		}
	}

	/// Selects the handle which is currently dragged by the user.
	fn add_target_selections(&self, shape_editor: &mut ShapeState, layer: Option<LayerNodeIdentifier>) {
		let Some(shape_state) = layer.and_then(|layer| shape_editor.selected_shape_state.get_mut(&layer)) else {
			return;
		};

		match self.handle_type {
			TargetHandle::PriorInHandle(segment) => shape_state.select_point(ManipulatorPointId::EndHandle(segment)),
			TargetHandle::PriorOutHandle(segment) => shape_state.select_point(ManipulatorPointId::PrimaryHandle(segment)),
			_ => {}
		}
	}

	/// Check whether moving the initially created point.
	fn moving_start_point(&self) -> bool {
		self.point_index == 0 && self.latest_point().is_some_and(|point| point.pos == self.next_point)
	}

	// When the layer's space changes, its points are found again and their handles follow
	fn recalculate_latest_points_position(&mut self, document: &DocumentMessageHandler, layer_to_document: DAffine2) {
		let selected_nodes = document.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(document.metadata());
		if let (Some(layer), None) = (selected_layers.next(), selected_layers.next()) {
			let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };
			let into_merged = self.merging_from.map_or(DAffine2::IDENTITY, |previous| layer_to_document.inverse() * previous);

			for point in &mut self.latest_points {
				let Some(pos) = vector.position_from_id(point.id) else { continue };
				point.handle_start = pos + into_merged.transform_vector2(point.handle_start - point.pos);
				point.pos = pos;
			}
		}
	}

	/// Re-anchors the in-progress preview segment on the current anchor after undo or redo moved it, using the re-evaluated layer transform.
	fn resume_preview_from_current_anchor(&mut self, snap_session: &mut SnapSession, view: SnapView, transform: DAffine2, vector: &VectorGeometry, responses: &mut VecDeque<Message>) {
		// The segments meeting the current anchor are the ones whose handles the overlays show and the angle lock references
		let connected_segments: Vec<SegmentId> = self
			.latest_point()
			.map(|point| vector.all_connected(point.id).map(|handle| handle.segment).collect())
			.unwrap_or_default();
		(self.prior_segment, self.prior_segments) = match connected_segments.as_slice() {
			[] => (None, None),
			[segment] => (Some(*segment), None),
			_ => (None, Some(connected_segments)),
		};

		// Release any engaged angle lock, and ignore the lock-angle and snap-angle keys still held from the shortcut until they are pressed anew
		self.angle_locked = false;
		self.switch_to_sharp_on_ctrl_release = false;
		self.suppress_lock_angle = true;
		self.suppress_snap_angle = true;
		self.modifiers.lock_angle = false;
		self.modifiers.snap_angle = false;

		let mouse = view.input.mouse.position;
		self.place_anchor(snap_session, view, transform, mouse, responses);
	}

	/// If the user places the anchor on top of the previous anchor, its handles become sharp and the outgoing handle may be dragged.
	fn bend_from_previous_point(&mut self, document: &DocumentMessageHandler, transform: DAffine2, layer: LayerNodeIdentifier, shape_editor: &mut ShapeState, responses: &mut VecDeque<Message>) {
		self.handles_smooth = true;
		self.next_handle_start = self.next_point;
		let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };
		self.update_handle_type(TargetHandle::FuturePreviewOutHandle);
		self.handle_smoothness = HandleSmoothness::Symmetric;

		// Break the control
		let Some((last_pos, id)) = self.latest_point().map(|point| (point.pos, point.id)) else { return };

		let transform = document.metadata().document_to_viewport * transform;
		let on_top = transform.transform_point2(self.next_point).distance_squared(transform.transform_point2(last_pos)) < crate::consts::SNAP_POINT_TOLERANCE.powi(2);
		if on_top {
			self.handle_end = None;
			self.handle_smoothness = HandleSmoothness::Sharp;

			self.store_clicked_endpoint(document, transform.transform_point2(self.next_point));

			if self.modifiers.lock_angle {
				self.set_lock_angle(&vector, id, self.prior_segment);
				let last_segment = self.prior_segment;
				let Some(point) = self.latest_point_mut() else { return };
				point.in_segment = last_segment;
				self.switch_to_sharp_on_ctrl_release = true;
				return;
			}

			if let Some(point) = self.latest_point_mut() {
				point.in_segment = None;
			}

			return;
		}

		// Closing path
		let closing_path_on_point = self.close_path_on_point(&vector, document, id, &transform);
		if !closing_path_on_point {
			// Attempt to find nearest segment and close path on segment by creating an anchor point on it
			let tolerance = crate::consts::SNAP_POINT_TOLERANCE;
			if let Some(closest_segment) = shape_editor.upper_closest_segment(&document.network_interface, transform.transform_point2(self.next_point), tolerance) {
				let (point, _) = closest_segment.adjusted_insert(responses);

				self.update_handle_type(TargetHandle::PreviewInHandle);
				self.handle_end_offset = None;
				self.path_closed = true;
				self.next_handle_start = self.next_point;

				self.prior_segment_endpoint = Some(point);
				self.prior_segment_layer = Some(closest_segment.layer());
				self.prior_segments = None;
				self.prior_segment = None;

				self.handle_smoothness = HandleSmoothness::Sharp;
				if let (true, Some(prior_endpoint)) = (self.modifiers.lock_angle, self.prior_segment_endpoint) {
					self.set_lock_angle(&vector, prior_endpoint, self.prior_segment);
					self.switch_to_sharp_on_ctrl_release = true;
				}
			}
		}
	}

	fn close_path_on_point(&mut self, vector: &VectorGeometry, document: &DocumentMessageHandler, id: PointId, transform: &DAffine2) -> bool {
		for id in vector.anchor_points().filter(|&point| point != id) {
			let Some(pos) = vector.position_from_id(id) else { continue };
			let transformed_distance_between_squared = transform.transform_point2(pos).distance_squared(transform.transform_point2(self.next_point));
			let snap_point_tolerance_squared = crate::consts::SNAP_POINT_TOLERANCE.powi(2);

			if transformed_distance_between_squared < snap_point_tolerance_squared {
				self.update_handle_type(TargetHandle::PreviewInHandle);
				self.handle_end_offset = None;
				self.path_closed = true;
				self.next_handle_start = self.next_point;
				self.store_clicked_endpoint(document, transform.transform_point2(self.next_point));
				self.handle_smoothness = HandleSmoothness::Sharp;
				if let (true, Some(prior_endpoint)) = (self.modifiers.lock_angle, self.prior_segment_endpoint) {
					self.set_lock_angle(vector, prior_endpoint, self.prior_segment);
					self.switch_to_sharp_on_ctrl_release = true;
				}
				return true;
			}
		}
		false
	}

	/// Finishes the drag by placing the handle or segment, then closes the history step that the click opened.
	fn finish_placing_handle(&mut self, snap_session: &mut SnapSession, view: SnapView, transform: DAffine2, responses: &mut VecDeque<Message>) -> Option<PenToolFsmState> {
		self.before_press = None;
		let state = self.place_handle_or_segment(snap_session, view, transform, responses);
		responses.add(DocumentMessage::EndTransaction);
		state
	}

	/// The first drag of a path only records the initial anchor's outgoing handle, and every later drag inserts a segment.
	fn place_handle_or_segment(&mut self, snap_session: &mut SnapSession, view: SnapView, transform: DAffine2, responses: &mut VecDeque<Message>) -> Option<PenToolFsmState> {
		let document = view.document;
		let next_handle_start = self.next_handle_start;
		let handle_start = self.latest_point()?.handle_start;
		let mouse = view.input.mouse.position;
		self.handle_swapped = false;
		self.handle_end_offset = None;
		self.handle_start_offset = None;
		let Some(handle_end) = self.handle_end else {
			self.handle_end = Some(next_handle_start);
			self.place_anchor(snap_session, view, transform, mouse, responses);
			self.latest_point_mut()?.handle_start = next_handle_start;
			return None;
		};
		let next_point = self.next_point;
		self.place_anchor(snap_session, view, transform, mouse, responses);
		let mut handles = [handle_start - self.latest_point()?.pos, handle_end - next_point].map(Some);

		// Get close path
		let mut end = None;
		let selected_nodes = document.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(document.metadata());
		let layer = selected_layers.next().filter(|_| selected_layers.next().is_none()).or(self.current_layer)?;
		let vector = document.network_interface.compute_modified_vector(layer)?;
		let start = self.latest_point()?.id;
		let transform = document.metadata().document_to_viewport * transform;
		for id in vector.anchor_points().filter(|&point| point != start) {
			let Some(pos) = vector.position_from_id(id) else { continue };
			let transformed_distance_between_squared = transform.transform_point2(pos).distance_squared(transform.transform_point2(next_point));
			let snap_point_tolerance_squared = crate::consts::SNAP_POINT_TOLERANCE.powi(2);
			if transformed_distance_between_squared < snap_point_tolerance_squared {
				end = Some(id);
			}
		}
		let close_subpath = end.is_some();

		// Generate new point if not closing
		let end = end.unwrap_or_else(|| {
			let end = PointId::generate();
			let modification_type = VectorModificationType::InsertPoint { id: end, position: next_point };
			responses.add(GraphOperationMessage::Vector { layer, modification_type });

			end
		});

		// Retracing a straight edge would add a second copy and turn its endpoint into a junction.
		if close_subpath && handles == [Some(DVec2::ZERO); 2] && vector.segment_iter().any(|(_, curve, a, b)| ((a, b) == (start, end) || (a, b) == (end, start)) && is_linear(curve)) {
			self.path_closed = false;
			self.prior_segment_endpoint = None;
			return Some(PenToolFsmState::Ready);
		}

		// Continue the existing flow even when drawing out from its start. Junctions have no unique direction.
		let endpoint = |point| {
			let mut connected = vector.all_connected(point);
			let handle = connected.next()?;
			connected.next().is_none().then_some(handle.ty)
		};
		let mut direction = endpoint(start);
		if !close_subpath
			&& direction.is_none()
			&& let Some((a, b)) = Self::collapsed_side(&vector, start)
		{
			for id in vector.anchor_points().filter(|&p| p != a && p != b) {
				responses.add(GraphOperationMessage::Vector {
					layer,
					modification_type: VectorModificationType::RemovePoint { id },
				});
			}
			direction = Some(if a == start { HandleType::Primary } else { HandleType::End });
		}
		let reverse = match direction {
			Some(direction) => direction == HandleType::Primary,
			None => close_subpath && endpoint(end) == Some(HandleType::End),
		};
		let id = SegmentId::generate();
		let (points, at_start, at_end) = if reverse {
			handles.reverse();
			([end, start], HandleId::end(id), HandleId::primary(id))
		} else {
			([start, end], HandleId::primary(id), HandleId::end(id))
		};
		if self.path_closed
			&& let Some((handles, handle1_pos)) = match self.get_opposite_handle_type(TargetHandle::PreviewInHandle, &vector) {
				TargetHandle::PriorOutHandle(segment) => {
					let handles = [at_end, HandleId::primary(segment)];
					let handle1_pos = vector.position_of(handles[1].to_manipulator_point());
					handle1_pos.map(|pos| (handles, pos))
				}
				TargetHandle::PriorInHandle(segment) => {
					let handles = [at_end, HandleId::end(segment)];
					let handle1_pos = vector.position_of(handles[1].to_manipulator_point());
					handle1_pos.map(|pos| (handles, pos))
				}
				_ => None,
			} {
			let smooth = handles_are_smooth(next_point, handle1_pos, handle_end);
			responses.add(GraphOperationMessage::Vector {
				layer,
				modification_type: VectorModificationType::SetSmoothPair { handles, smooth },
			});
		}

		self.prior_segment = Some(id);

		let modification_type = VectorModificationType::InsertSegment { id, points, handles };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		// Keep the previous anchor smooth if its handles still line up
		if let Some((last_segment, last_point)) = self.latest_point().and_then(|point| point.in_segment).zip(self.latest_point()) {
			let end = vector.segment_end_from_id(last_segment) == Some(last_point.id);
			let handles = [if end { HandleId::end(last_segment) } else { HandleId::primary(last_segment) }, at_start];

			if let Some(h1) = vector.position_of(handles[0].to_manipulator_point()) {
				let smooth = handles_are_smooth(last_point.pos, h1, last_point.handle_start);
				responses.add(GraphOperationMessage::Vector {
					layer,
					modification_type: VectorModificationType::SetSmoothPair { handles, smooth },
				});
			}
		}
		if !close_subpath {
			self.add_point(LastPoint {
				id: end,
				pos: next_point,
				in_segment: self.handles_smooth.then_some(id),
				handle_start: next_handle_start,
			});
		}
		self.path_closed = false;
		self.prior_segment_endpoint = None;
		Some(if close_subpath { PenToolFsmState::Ready } else { PenToolFsmState::PlacingAnchor })
	}

	/// An outline collapsed to a line traces it twice. Only simplify an isolated straight loop with two distinct positions.
	fn collapsed_side(vector: &VectorGeometry, start: PointId) -> Option<(PointId, PointId)> {
		if vector.connected_count(start) != 2 {
			return None;
		}
		let contours = vector.oriented_contours();
		let [outline] = contours.as_slice() else { return None };
		if !outline.closed || outline.segments.len() < 3 || !outline.segments.iter().all(|s| matches!(s, PathSeg::Line(_))) {
			return None;
		}
		let mut sides = vector.segment_iter().filter(|(_, _, a, b)| vector.position_from_id(*a) != vector.position_from_id(*b));
		let pair = [sides.next()?, sides.next()?];
		let (_, _, a, b) = pair.into_iter().find(|(_, _, a, b)| *a == start || *b == start)?;
		let positions = [a, b].map(|p| vector.position_from_id(p));
		let isolated = vector.anchor_points().all(|p| positions.contains(&vector.position_from_id(p)) && vector.connected_count(p) == 2);
		(isolated && sides.next().is_none()).then_some((a, b))
	}

	/// Snaps the slide of the anchor and its handles while Space is held, and returns how far they move in layer space.
	fn space_anchor_handle_snap(&mut self, snap_session: &mut SnapSession, view: SnapView, transform: DAffine2, mouse: DVec2, vector: &VectorGeometry) -> Option<DVec2> {
		let reference_handle = if self.path_closed { TargetHandle::PreviewInHandle } else { TargetHandle::FuturePreviewOutHandle };
		let reference_position = transform.transform_point2(self.target_handle_position(reference_handle, vector)?);

		// Measuring the slide from where it began keeps an engaged snap held from one move to the next
		if self.anchor_slide.is_empty() {
			let opposite_handle = self.get_opposite_handle_type(reference_handle, vector);
			let opposite_position = match opposite_handle {
				TargetHandle::None | TargetHandle::FuturePreviewOutHandle => None,
				_ => self.target_handle_position(opposite_handle, vector).map(|position| transform.transform_point2(position)),
			};

			let starts = [Some(reference_position), Some(transform.transform_point2(self.next_point)), opposite_position];
			self.anchor_slide = starts.into_iter().flatten().map(FeatureMap::sliding_from).collect();
		}

		let lead = *self.anchor_slide.first()?;
		let viewport_to_document = view.document.metadata().document_to_viewport.inverse();
		let pointer = viewport_to_document.transform_point2(mouse + self.handle_start_offset.unwrap_or(DVec2::ZERO));
		let slide = snap_session.snap_features(view, &self.anchor_slide, 0, lead.parameters_for(pointer)?, PointOptions::default());

		Some(transform.inverse().transform_vector2(lead.position(slide) - reference_position))
	}

	/// Calculates the offset from the mouse when swapping handles, and swaps the handles.
	fn swap_handles(
		&mut self,
		layer: Option<LayerNodeIdentifier>,
		layer_to_viewport: DAffine2,
		document: &DocumentMessageHandler,
		shape_editor: &mut ShapeState,
		input: &InputPreprocessorMessageHandler,
		responses: &mut VecDeque<Message>,
	) {
		// Validate necessary data exists
		let Some(vector) = layer.and_then(|layer| document.network_interface.compute_modified_vector(layer)) else {
			return;
		};

		// Determine if we need to swap to opposite handle
		let should_swap_to_opposite = self.path_closed && matches!(self.handle_type, TargetHandle::PreviewInHandle | TargetHandle::PriorOutHandle(..) | TargetHandle::PriorInHandle(..))
			|| !self.path_closed && matches!(self.handle_type, TargetHandle::FuturePreviewOutHandle);

		// Determine if we need to swap to start handle
		let should_swap_to_start = !self.path_closed && !matches!(self.handle_type, TargetHandle::None | TargetHandle::FuturePreviewOutHandle);

		if should_swap_to_opposite {
			let opposite_type = self.get_opposite_handle_type(self.handle_type, &vector);
			// Update offset
			let Some(handle_pos) = self.target_handle_position(opposite_type, &vector) else {
				self.handle_swapped = false;
				return;
			};
			if (handle_pos - self.next_point).length() < 1e-6 {
				self.handle_swapped = false;
				return;
			}
			self.handle_end_offset = Some(layer_to_viewport.transform_point2(handle_pos) - input.mouse.position);

			// Update selections if in closed path mode
			if self.path_closed {
				self.cleanup_target_selections(shape_editor, layer, document, responses);
			}
			self.update_handle_type(opposite_type);
			self.add_target_selections(shape_editor, layer);
		} else if should_swap_to_start {
			self.cleanup_target_selections(shape_editor, layer, document, responses);

			// Calculate offset from mouse position to next handle start
			self.handle_start_offset = Some(layer_to_viewport.transform_point2(self.next_handle_start) - input.mouse.position);

			self.update_handle_type(TargetHandle::FuturePreviewOutHandle);
		}

		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::None });
	}

	/// Handles moving the initially created point
	fn handle_single_point_path_drag(&mut self, delta: DVec2, layer: LayerNodeIdentifier, responses: &mut VecDeque<Message>) -> Option<PenToolFsmState> {
		self.next_handle_start += delta;
		self.next_point += delta;

		let Some(latest) = self.latest_point_mut() else {
			return Some(self.dragging_handle_state());
		};

		latest.pos += delta;

		let modification_type = VectorModificationType::ApplyPointDelta { point: latest.id, delta };

		responses.add(GraphOperationMessage::Vector { layer, modification_type });

		responses.add(OverlaysMessage::Draw);
		Some(self.dragging_handle_state())
	}

	fn move_anchor_and_handles(&mut self, delta: DVec2, layer: LayerNodeIdentifier, responses: &mut VecDeque<Message>, vector: &VectorGeometry) {
		if self.handle_end.is_none()
			&& let Some(latest_pt) = self.latest_point_mut()
		{
			latest_pt.pos += delta;
		}

		let Some(end_point) = self.prior_segment_endpoint else { return };

		let modification_type_anchor = VectorModificationType::ApplyPointDelta { point: end_point, delta };
		responses.add(GraphOperationMessage::Vector {
			layer,
			modification_type: modification_type_anchor,
		});

		let reference_handle = if self.path_closed { TargetHandle::PreviewInHandle } else { TargetHandle::FuturePreviewOutHandle };

		// Move the end handle
		let end_handle_type = self.get_opposite_handle_type(reference_handle, vector);
		match end_handle_type {
			TargetHandle::PriorInHandle(..) | TargetHandle::PriorOutHandle(..) => {
				let Some(handle_pos) = self.target_handle_position(end_handle_type, vector) else { return };
				self.update_target_handle_pos(end_handle_type, self.next_point, responses, handle_pos + delta, layer);
			}
			_ => {}
		}
	}

	fn drag_handle(
		&mut self,
		snap_session: &mut SnapSession,
		view: SnapView,
		transform: DAffine2,
		mouse: DVec2,
		responses: &mut VecDeque<Message>,
		layer: Option<LayerNodeIdentifier>,
	) -> Option<PenToolFsmState> {
		let swap_symmetry = self.smoothness_tap_or_hold.held();
		let symmetric = if self.handle_smoothness == HandleSmoothness::Symmetric { !swap_symmetry } else { swap_symmetry };
		let document = view.document;
		let Some(layer) = layer else {
			return Some(self.dragging_handle_state());
		};
		let vector = document.network_interface.compute_modified_vector(layer)?;
		self.update_has_opposite_handle(&vector);
		let viewport_to_document = document.metadata().document_to_viewport.inverse();
		let mut mouse_pos = mouse;

		// Handles pressing Space to drag anchor and its handles
		if self.modifiers.move_anchor_with_handles {
			let Some(delta) = self.space_anchor_handle_snap(snap_session, view, transform, mouse, &vector) else {
				return Some(self.dragging_handle_state());
			};

			if self.moving_start_point() {
				return self.handle_single_point_path_drag(delta, layer, responses);
			}

			self.next_handle_start += delta;
			self.next_point += delta;

			if let Some(handle) = self.handle_end.as_mut() {
				*handle += delta;
				if !self.path_closed {
					responses.add(OverlaysMessage::Draw);
					return Some(self.dragging_handle_state());
				};
			}

			self.move_anchor_and_handles(delta, layer, responses, &vector);

			responses.add(OverlaysMessage::Draw);
			return Some(self.dragging_handle_state());
		}

		match self.handle_type {
			TargetHandle::FuturePreviewOutHandle => {
				let offset = self.handle_start_offset.unwrap_or(DVec2::ZERO);
				mouse_pos += offset;
				self.next_handle_start = self.compute_snapped_angle(snap_session, view, transform, symmetric, mouse_pos, Some(self.next_point), false);
			}
			_ => {
				mouse_pos += self.handle_end_offset.unwrap_or(DVec2::ZERO);
				let mouse_pos = self.compute_snapped_angle(snap_session, view, transform, symmetric, mouse_pos, Some(self.next_point), false);
				self.update_target_handle_pos(self.handle_type, self.next_point, responses, mouse_pos, layer);
			}
		}

		let mouse_pos = viewport_to_document.transform_point2(mouse_pos);
		let anchor = transform.transform_point2(self.next_point);
		let distance = (mouse_pos - anchor).length();

		if self.switch_to_sharp_on_ctrl_release && !self.modifiers.lock_angle {
			self.switch_to_sharp_on_ctrl_release = false;
			self.handle_smoothness = HandleSmoothness::Sharp;
		}

		if distance > 20. && self.handle_smoothness == HandleSmoothness::Sharp && self.modifiers.lock_angle && !self.angle_locked {
			self.angle_locked = true
		}

		match self.handle_smoothness {
			HandleSmoothness::Symmetric | HandleSmoothness::Smooth => {
				self.handles_smooth = true;
				self.apply_smooth_constraint(responses, layer, self.next_point, &vector);
				self.adjust_handle_length(responses, layer, &vector);
			}
			HandleSmoothness::Sharp => {
				self.handles_smooth = false;
				self.adjust_handle_length(responses, layer, &vector);
			}
		}

		if distance < 20. && self.handle_smoothness == HandleSmoothness::Sharp && self.modifiers.lock_angle && !self.angle_locked {
			let Some(endpoint) = self.prior_segment_endpoint else {
				return Some(self.dragging_handle_state());
			};
			self.set_lock_angle(&vector, endpoint, self.prior_segment);
			self.switch_to_sharp_on_ctrl_release = true;
			let last_segment = self.prior_segment;
			if let Some(latest) = self.latest_point_mut() {
				latest.in_segment = last_segment;
			}
		}

		responses.add(OverlaysMessage::Draw);

		Some(self.dragging_handle_state())
	}

	/// Mirrors the opposite handle or locks its length.
	fn adjust_handle_length(&mut self, responses: &mut VecDeque<Message>, layer: LayerNodeIdentifier, vector: &VectorGeometry) {
		let opposite_handle_type = self.get_opposite_handle_type(self.handle_type, vector);
		let swap_symmetry = self.smoothness_tap_or_hold.held();
		match self.handle_smoothness {
			HandleSmoothness::Smooth | HandleSmoothness::Sharp => {
				if swap_symmetry {
					// Store handle for later restoration only when the hold begins
					if !self.alt_pressed {
						self.previous_handle_end_pos = self.target_handle_position(opposite_handle_type, vector);
						self.alt_pressed = true;
					}

					// Set handle to opposite position of the other handle
					let Some(new_position) = self.target_handle_position(self.handle_type, vector).map(|handle| self.next_point * 2. - handle) else {
						return;
					};
					self.update_target_handle_pos(opposite_handle_type, self.next_point, responses, new_position, layer);
				} else if self.alt_pressed {
					// Restore the previous handle position when Alt is released
					if let Some(previous_handle) = self.previous_handle_end_pos {
						self.update_target_handle_pos(opposite_handle_type, self.next_point, responses, previous_handle, layer);
					}
					self.alt_pressed = false;
					self.previous_handle_end_pos = None;
				}
			}
			HandleSmoothness::Symmetric => {
				if !swap_symmetry {
					let Some(new_position) = self.target_handle_position(self.handle_type, vector).map(|handle| self.next_point * 2. - handle) else {
						return;
					};
					self.update_target_handle_pos(opposite_handle_type, self.next_point, responses, new_position, layer);
				}
			}
		}
	}

	fn apply_smooth_constraint(&mut self, responses: &mut VecDeque<Message>, layer: LayerNodeIdentifier, anchor_pos: DVec2, vector: &VectorGeometry) {
		let Some(handle) = self.target_handle_position(self.handle_type, vector) else { return };

		if (anchor_pos - handle).length() < 1e-6 && self.modifiers.lock_angle {
			return;
		}

		let Some(direction) = (anchor_pos - handle).try_normalize() else { return };

		let opposite_handle = self.get_opposite_handle_type(self.handle_type, vector);

		let Some(handle_offset) = self.target_handle_position(opposite_handle, vector).map(|handle| (handle - anchor_pos).length()) else {
			return;
		};

		let new_handle_position = anchor_pos + handle_offset * direction;

		self.update_target_handle_pos(opposite_handle, self.next_point, responses, new_handle_position, layer);
	}

	fn place_anchor(&mut self, snap_session: &mut SnapSession, view: SnapView, transform: DAffine2, mouse: DVec2, responses: &mut VecDeque<Message>) -> Option<PenToolFsmState> {
		let document = view.document;

		let relative = if self.path_closed { None } else { self.latest_point().map(|point| point.pos) };
		self.next_point = self.compute_snapped_angle(snap_session, view, transform, false, mouse, relative, true);

		let selected_nodes = document.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(document.metadata());
		selected_layers.next().filter(|_| selected_layers.next().is_none()).or(self.current_layer)?;

		// The anchor lands on one near enough to join, of this path or another, which is best-effort while a vector is momentarily unavailable (e.g. during undo)
		let layer_to_viewport = document.metadata().document_to_viewport * transform;
		if let Some((joined_layer, _, position)) = self.joined_anchor(document, layer_to_viewport.transform_point2(self.next_point)) {
			self.next_point = transform.inverse().transform_point2(layer_to_document(document, joined_layer).transform_point2(position));
		}

		if let Some(handle_end) = self.handle_end.as_mut() {
			*handle_end = self.next_point;
			self.next_handle_start = self.next_point;
		}
		responses.add(OverlaysMessage::Draw);

		Some(PenToolFsmState::PlacingAnchor)
	}

	/// Snaps a point placed from `relative`, keeping the line between them at a stepped or locked angle while the modifier keys ask for it.
	#[allow(clippy::too_many_arguments)]
	fn compute_snapped_angle(&mut self, snap_session: &mut SnapSession, view: SnapView, transform: DAffine2, symmetric: bool, mouse: DVec2, relative: Option<DVec2>, neighbor: bool) -> DVec2 {
		let ModifierState { snap_angle, lock_angle, .. } = self.modifiers;
		let pointer = view.document.metadata().document_to_viewport.inverse().transform_point2(mouse);
		let relative = relative.map(|relative| transform.transform_point2(relative));

		let required = relative
			.filter(|&relative| (snap_angle || lock_angle) && (relative - pointer).length_squared() > f64::EPSILON * 100.)
			.and_then(|relative| {
				let step = view.document.snapping_state.angle_step_radians();
				let angle = match DVec2::X.try_angle_to(relative - pointer) {
					Some(angle) if !lock_angle => (angle / step).round() * step,
					_ => self.angle,
				};
				Locus::line(relative, DVec2::from_angle(angle))
			});
		let options = PointOptions {
			previous: relative.filter(|_| neighbor),
			required,
			..Default::default()
		};

		let document_position = match relative.filter(|_| symmetric) {
			// The opposite handle mirrors this one through the anchor, and either may be the one to snap
			Some(anchor) => {
				let mirrored = FeatureMap {
					matrix: DMat2::from_diagonal(DVec2::splat(-1.)),
					offset: anchor * 2.,
				};
				snap_session.snap_features(view, &[FeatureMap::IDENTITY, mirrored], 0, pointer, options)
			}
			None => snap_session.snap_point(view, pointer, options),
		};

		// A dragged handle near its anchor retracts onto it, which holds with snapping off, as joining onto a path's endpoint does
		if !neighbor
			&& let Some(anchor) = relative
			&& view.document.metadata().document_to_viewport.transform_point2(anchor).distance(mouse) < crate::consts::SNAP_POINT_TOLERANCE
		{
			return transform.inverse().transform_point2(anchor);
		}

		if let Some(relative) = relative
			&& let Some(angle) = DVec2::X.try_angle_to(relative - document_position)
			&& (relative - document_position).length_squared() > f64::EPSILON * 100.
		{
			self.angle = angle;
		}

		transform.inverse().transform_point2(document_position)
	}

	/// Starts a path at the viewport position the press snapped to, and returns the layer it is drawn in.
	#[allow(clippy::too_many_arguments)]
	fn create_initial_point(
		&mut self,
		document: &DocumentMessageHandler,
		input: &InputPreprocessorMessageHandler,
		viewport: &ViewportMessageHandler,
		responses: &mut VecDeque<Message>,
		tool_options: &PenOptions,
		global_tool_data: &DocumentToolData,
		append: bool,
		shape_editor: &mut ShapeState,
		start: DVec2,
	) -> LayerNodeIdentifier {
		self.handle_type = TargetHandle::FuturePreviewOutHandle;

		let selected_nodes = document.network_interface.selected_nodes();
		self.handle_end = None;

		let metadata = document.metadata();
		let tolerance = crate::consts::SNAP_POINT_TOLERANCE;
		if let Some((layer, point, position)) = self.continued_anchor(document, start) {
			// A path inside a selected group becomes the selection, so the drawing goes on in it rather than in the group
			if !selected_nodes.selected_layers(metadata).any(|selected| selected == layer) {
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });
			}

			self.current_layer = Some(layer);
			self.extend_existing_path(document, layer, point, position);
			return layer;
		} else if let Some(closest_segment) = shape_editor.upper_closest_segment(&document.network_interface, start, tolerance) {
			let (point, segments) = closest_segment.adjusted_insert(responses);
			let layer = closest_segment.layer();
			let position = closest_segment.closest_point_document();

			// Setting any one of the new segments created as the previous segment
			self.prior_segment_endpoint = Some(point);
			self.prior_segment_layer = Some(layer);
			self.prior_segments = Some(segments.to_vec());

			self.current_layer = Some(layer);
			self.extend_existing_path(document, layer, point, position);
			return layer;
		}

		if append {
			if let Some((layer, point, _)) = closest_point(document, start, tolerance, document.metadata().all_layers(), |_| false) {
				let vector = document.network_interface.compute_modified_vector(layer).unwrap();
				let segment = vector.all_connected(point).collect::<Vec<_>>().first().map(|s| s.segment);

				if self.modifiers.lock_angle {
					self.set_lock_angle(&vector, point, segment);
					self.switch_to_sharp_on_ctrl_release = true;
				}
			}
			let mut selected_layers_except_artboards = selected_nodes.selected_layers_except_artboards(&document.network_interface);
			let existing_layer = selected_layers_except_artboards.next().filter(|_| selected_layers_except_artboards.next().is_none());
			if let Some(layer) = existing_layer {
				// Add point to existing layer
				responses.add(PenToolMessage::AddPointLayerPosition { layer, viewport: start });
				return layer;
			}
		}

		if let Some((layer, point, _position)) = closest_point(document, start, tolerance, document.metadata().all_layers(), |_| false) {
			let vector = document.network_interface.compute_modified_vector(layer).unwrap();
			let segment = vector.all_connected(point).collect::<Vec<_>>().first().map(|s| s.segment);
			self.handle_smoothness = HandleSmoothness::Sharp;
			if self.modifiers.lock_angle {
				self.set_lock_angle(&vector, point, segment);
				self.switch_to_sharp_on_ctrl_release = true;
			}
		}

		// New path layer
		let node_type = resolve_proto_node_type(graphene_std::vector::path::IDENTIFIER).expect("Path node does not exist");
		let nodes = vec![(NodeId(0), node_type.default_node_template())];

		let parent = document.new_layer_bounding_artboard(input, viewport);
		let layer = graph_modification_utils::new_custom(NodeId::new(), nodes, parent, responses);
		self.current_layer = Some(layer);
		tool_options.drawing.apply_fill_to_new_layer(layer, global_tool_data, responses);
		tool_options.drawing.apply_stroke_to_new_layer(layer, global_tool_data, responses);
		tool_options.drawing.apply_stroke_order_to_new_layer(layer, responses);
		self.prior_segment = None;
		self.prior_segments = None;
		responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });

		// Set up the first point at local origin (0,0) and position the layer at the viewport location via Transform
		let id = PointId::generate();
		self.add_point(LastPoint {
			id,
			pos: DVec2::ZERO,
			in_segment: None,
			handle_start: DVec2::ZERO,
		});
		self.next_point = DVec2::ZERO;
		self.next_handle_start = DVec2::ZERO;
		self.handle_end = None;
		responses.add(translation_transform_set(document, layer, start));
		responses.add(GraphOperationMessage::Vector {
			layer,
			modification_type: VectorModificationType::InsertPoint { id, position: DVec2::ZERO },
		});
		responses.add(NodeGraphMessage::RunDocumentGraph);

		layer
	}

	/// Perform extension of an existing path
	fn extend_existing_path(&mut self, document: &DocumentMessageHandler, layer: LayerNodeIdentifier, point: PointId, position: DVec2) {
		let vector = document.network_interface.compute_modified_vector(layer);
		let (handle_start, in_segment) = if let Some(vector) = &vector
			&& vector.connected_count(point) <= 1
		{
			vector
				.segment_iter()
				.find_map(|(segment_id, bezier, start, end)| {
					let is_end = point == end;
					let is_start = point == start;
					if !is_end && !is_start {
						return None;
					}

					let points = pathseg_points(bezier);
					let handle = match (points.p1, points.p2) {
						(Some(p1), Some(_)) if is_start => p1,
						(Some(_), Some(p2)) if !is_start => p2,
						(Some(p1), None) | (None, Some(p1)) => p1,
						_ => return None,
					};
					Some((segment_id, handle))
				})
				.map(|(segment_id, handle)| (position * 2. - handle, Some(segment_id)))
				.unwrap_or_else(|| (position, None))
		} else {
			(position, None)
		};

		let in_segment = if self.modifiers.lock_angle { self.prior_segment } else { in_segment };

		self.add_point(LastPoint {
			id: point,
			pos: position,
			in_segment,
			handle_start,
		});

		self.next_point = position;
		self.next_handle_start = handle_start;
		self.handle_smoothness = HandleSmoothness::Sharp;
		let Some(vector) = vector else { return };

		let segment = vector.all_connected(point).collect::<Vec<_>>().first().map(|s| s.segment);
		if self.modifiers.lock_angle {
			self.set_lock_angle(&vector, point, segment);
			self.switch_to_sharp_on_ctrl_release = true;
		}
	}

	// Stores the segment and point ID of the endpoint clicked at a viewport position
	fn store_clicked_endpoint(&mut self, document: &DocumentMessageHandler, clicked: DVec2) {
		self.prior_segment = None;
		self.prior_segment_endpoint = None;
		self.prior_segment_layer = None;
		self.prior_segments = None;

		if let Some((layer, point, _position)) = self.closest_anchor(document, clicked, document.metadata().all_layers()) {
			self.prior_segment_endpoint = Some(point);
			self.prior_segment_layer = Some(layer);
			let vector = document.network_interface.compute_modified_vector(layer).unwrap();
			let segment = vector.all_connected(point).collect::<Vec<_>>().first().map(|s| s.segment);
			self.prior_segment = segment;
		}
	}

	fn set_lock_angle(&mut self, vector: &VectorGeometry, anchor: PointId, segment: Option<SegmentId>) {
		let anchor_position = vector.position_from_id(anchor);

		let Some((anchor_position, segment)) = anchor_position.zip(segment) else {
			self.handle_smoothness = HandleSmoothness::Sharp;
			return;
		};

		match (self.handle_type, self.path_closed) {
			(TargetHandle::FuturePreviewOutHandle, _) | (TargetHandle::PreviewInHandle, true) => {
				if let Some(required_handle) = calculate_segment_angle(anchor, segment, vector, true) {
					self.angle = required_handle;
					self.handle_smoothness = HandleSmoothness::Smooth;
				}
			}
			(TargetHandle::PriorInHandle(..) | TargetHandle::PriorOutHandle(..), true) => {
				if let Some(angle) = self.handle_end.and_then(|handle_end| DVec2::X.try_angle_to(handle_end - anchor_position)) {
					self.angle = angle;
					self.handle_smoothness = HandleSmoothness::Smooth;
				}
			}
			_ => {
				if let Some(angle) = DVec2::X.try_angle_to(self.next_handle_start - anchor_position) {
					self.angle = angle;
					self.handle_smoothness = HandleSmoothness::Smooth;
				}
			}
		}
	}

	fn add_point_layer_position(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>, layer: LayerNodeIdentifier, viewport: DVec2) {
		// Add the first point
		let id = PointId::generate();
		let pos = document.metadata().transform_to_viewport(layer).inverse().transform_point2(viewport);
		let modification_type = VectorModificationType::InsertPoint { id, position: pos };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });
		self.add_point(LastPoint {
			id,
			pos,
			in_segment: None,
			handle_start: pos,
		});
		self.next_point = pos;
		self.next_handle_start = pos;
		self.handle_end = None;
	}
}

impl Fsm for PenToolFsmState {
	type ToolData = PenToolData;
	type ToolOptions = PenOptions;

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
			shape_editor,
			snap_session,
			viewport,
			..
		} = tool_action_data;
		let view = SnapView::new(document, *document_id, input);
		let selected_nodes = document.network_interface.selected_nodes();
		let mut selected_layers = selected_nodes.selected_layers(document.metadata());
		let layer = selected_layers.next().filter(|_| selected_layers.next().is_none()).or(tool_data.current_layer);

		let mut transform = layer.map(|layer| document.metadata().transform_to_document(layer)).unwrap_or_default();

		if !transform.inverse().is_finite() {
			let parent_transform = layer.and_then(|layer| layer.parent(document.metadata())).map(|layer| document.metadata().transform_to_document(layer));

			transform = parent_transform.unwrap_or(DAffine2::IDENTITY);
		}

		if !transform.inverse().is_finite() {
			transform = DAffine2::IDENTITY;
		}

		let ToolMessage::Pen(event) = event else { return self };

		// A press waiting for its layers to merge keeps its release, confirmation, and latest move for once its anchor is placed
		if tool_data.merging_from.is_some() {
			match event {
				PenToolMessage::DragStop | PenToolMessage::Confirm => {
					tool_data.held_input.push(event);
					return self;
				}
				PenToolMessage::PointerMove { .. } => {
					// A move reads where the pointer is when it's handled, so only the latest one counts
					if matches!(tool_data.held_input.last(), Some(PenToolMessage::PointerMove { .. })) {
						tool_data.held_input.pop();
					}
					tool_data.held_input.push(event);
					return self;
				}
				PenToolMessage::DragStart { .. } | PenToolMessage::PointerOutsideViewport { .. } | PenToolMessage::GRS { .. } => return self,
				_ => {}
			}
		}

		match (self, event) {
			(PenToolFsmState::PlacingAnchor | PenToolFsmState::GRSHandle, PenToolMessage::GRS { grab, rotate, scale }) => {
				let Some(layer) = layer else { return PenToolFsmState::PlacingAnchor };

				let Some(latest) = tool_data.latest_point() else { return PenToolFsmState::PlacingAnchor };
				if latest.handle_start == latest.pos {
					return PenToolFsmState::PlacingAnchor;
				}

				let latest_pos = latest.pos;
				let latest_handle_start = latest.handle_start;
				let Some(vector) = document.network_interface.compute_modified_vector(layer) else {
					return PenToolFsmState::PlacingAnchor;
				};

				let viewport = document.metadata().document_to_viewport * transform;
				let last_point = viewport.transform_point2(latest.pos);
				let handle = viewport.transform_point2(latest.handle_start);

				if input.keyboard.key(grab) {
					responses.add(TransformLayerMessage::BeginGrabPen { last_point, handle });
				} else if input.keyboard.key(rotate) {
					responses.add(TransformLayerMessage::BeginRotatePen { last_point, handle });
				} else if input.keyboard.key(scale) {
					responses.add(TransformLayerMessage::BeginScalePen { last_point, handle });
				}

				tool_data.previous_handle_start_pos = latest.handle_start;
				let opposite_handle = tool_data.check_grs_end_handle(&vector);
				tool_data.previous_handle_end_pos = tool_data.target_handle_position(opposite_handle, &vector);
				let Some(opposite_handle_pos) = tool_data.target_handle_position(opposite_handle, &vector) else {
					return PenToolFsmState::GRSHandle;
				};
				tool_data.grs_handles_smooth = is_almost_smooth(latest_pos, latest_handle_start, opposite_handle_pos);
				PenToolFsmState::GRSHandle
			}
			(PenToolFsmState::GRSHandle, PenToolMessage::FinalPosition { final_position }) => {
				let Some(layer) = layer else { return PenToolFsmState::GRSHandle };
				let vector = document.network_interface.compute_modified_vector(layer);
				let Some(vector) = vector else { return PenToolFsmState::GRSHandle };

				// Keep the preview segment's endpoint tracking the cursor while the outgoing handle is transformed by the GRS operation
				tool_data.place_anchor(snap_session, view, transform, input.mouse.position, responses);

				if let Some(latest_pt) = tool_data.latest_point_mut() {
					let layer_space_to_viewport = document.metadata().document_to_viewport * transform;
					let final_pos = layer_space_to_viewport.inverse().transform_point2(final_position);
					latest_pt.handle_start = final_pos;
				}

				responses.add(OverlaysMessage::Draw);
				let Some(latest) = tool_data.latest_point() else {
					return PenToolFsmState::GRSHandle;
				};
				let opposite_handle = tool_data.check_grs_end_handle(&vector);
				let Some(opposite_handle_pos) = tool_data.target_handle_position(opposite_handle, &vector) else {
					return PenToolFsmState::GRSHandle;
				};

				if tool_data.grs_handles_smooth {
					let Some(direction) = (latest.pos - latest.handle_start).try_normalize() else {
						return PenToolFsmState::GRSHandle;
					};

					if (latest.pos - latest.handle_start).length_squared() < f64::EPSILON {
						return PenToolFsmState::GRSHandle;
					}
					let relative_distance = (opposite_handle_pos - latest.pos).length();
					let relative_position = relative_distance * direction + latest.pos;
					tool_data.update_target_handle_pos(opposite_handle, latest.pos, responses, relative_position, layer);
				}

				responses.add(OverlaysMessage::Draw);

				PenToolFsmState::GRSHandle
			}
			(PenToolFsmState::GRSHandle, PenToolMessage::Confirm) => {
				tool_data.next_point = input.mouse.position;
				tool_data.next_handle_start = input.mouse.position;

				responses.add(OverlaysMessage::Draw);
				responses.add(PenToolMessage::PointerMove {
					snap_angle: Key::Control,
					smoothness_modifier: Key::Alt,
					lock_angle: Key::Shift,
					move_anchor_with_handles: Key::Space,
				});

				PenToolFsmState::PlacingAnchor
			}
			(PenToolFsmState::GRSHandle, PenToolMessage::Abort) => {
				tool_data.next_point = input.mouse.position;
				tool_data.next_handle_start = input.mouse.position;

				let Some(layer) = layer else { return PenToolFsmState::GRSHandle };

				// The undo that canceled the transform may have taken the layer away, and its catch-up then ends the drawing
				let Some(vector) = document.network_interface.compute_modified_vector(layer) else {
					return PenToolFsmState::PlacingAnchor;
				};
				let opposite_handle = tool_data.check_grs_end_handle(&vector);

				let previous = tool_data.previous_handle_start_pos;
				if let Some(latest) = tool_data.latest_point_mut() {
					latest.handle_start = previous;
				} else {
					return PenToolFsmState::PlacingAnchor;
				}

				responses.add(OverlaysMessage::Draw);
				responses.add(PenToolMessage::PointerMove {
					snap_angle: Key::Control,
					smoothness_modifier: Key::Alt,
					lock_angle: Key::Shift,
					move_anchor_with_handles: Key::Space,
				});

				let Some((previous_pos, latest)) = tool_data.previous_handle_end_pos.zip(tool_data.latest_point()) else {
					return PenToolFsmState::PlacingAnchor;
				};
				tool_data.update_target_handle_pos(opposite_handle, latest.pos, responses, previous_pos, layer);

				PenToolFsmState::PlacingAnchor
			}
			(_, PenToolMessage::SelectionChanged) => {
				responses.add(OverlaysMessage::Draw);
				self
			}
			(PenToolFsmState::Ready, PenToolMessage::Overlays { context: mut overlay_context }) => {
				match tool_options.pen_overlay_mode {
					PenOverlayMode::AllHandles => {
						path_overlays(document, DrawHandles::All, shape_editor, &mut overlay_context);
					}
					PenOverlayMode::FrontierHandles => {
						path_overlays(document, DrawHandles::None, shape_editor, &mut overlay_context);
					}
				}
				// A press continuing from an anchor is marked on that anchor, and one inserting an anchor into a segment is marked where it goes in
				let tolerance = crate::consts::SNAP_POINT_TOLERANCE;
				let document_to_viewport = document.metadata().document_to_viewport;
				let press_position = snap_session.shown_position().map_or(input.mouse.position, |position| document_to_viewport.transform_point2(position));

				let close_to_point = closest_point(document, press_position, tolerance, document.metadata().all_layers(), |_| false).is_some();
				if let Some((anchor, _)) = tool_data.hovered_continuation.filter(|&(_, found_in)| found_in == document_to_viewport) {
					overlay_context.hover_manipulator_anchor(document_to_viewport.transform_point2(anchor), false);
				} else if !close_to_point && let Some(closest_segment) = shape_editor.upper_closest_segment(&document.network_interface, press_position, tolerance) {
					let pos = closest_segment.closest_point_to_viewport();
					let perp = closest_segment.calculate_perp(document);
					overlay_context.manipulator_anchor(pos, true, None);
					overlay_context.line(pos - perp * SEGMENT_OVERLAY_SIZE, pos + perp * SEGMENT_OVERLAY_SIZE, Some(COLOR_OVERLAY_BLUE), None);
				}
				self
			}
			(_, PenToolMessage::Overlays { context: mut overlay_context }) => {
				let display_anchors = overlay_context.visibility_settings.anchors();
				let display_handles = overlay_context.visibility_settings.handles();

				let valid = |point: DVec2, handle: DVec2| point.distance_squared(handle) >= HIDE_HANDLE_DISTANCE * HIDE_HANDLE_DISTANCE;

				let transform = document.metadata().document_to_viewport * transform;

				// The currently-being-placed anchor
				let next_anchor = transform.transform_point2(tool_data.next_point);
				// The currently-being-placed anchor's outgoing handle (the one currently being dragged out)
				let next_handle_start = transform.transform_point2(tool_data.next_handle_start);

				// The most recently placed anchor
				let anchor_start = tool_data.latest_point().map(|point| transform.transform_point2(point.pos));
				// The most recently placed anchor's incoming handle (opposite the one currently being dragged out)
				let handle_end = tool_data.handle_end.map(|point| transform.transform_point2(point));
				// The most recently placed anchor's outgoing handle (which is currently influencing the currently-being-placed segment)
				let handle_start = tool_data.latest_point().map(|point| transform.transform_point2(point.handle_start));

				if let (Some((start, handle_start)), Some(handle_end)) = (tool_data.latest_point().map(|point| (point.pos, point.handle_start)), tool_data.handle_end) {
					let end = tool_data.next_point;
					let bezier = PathSeg::Cubic(CubicBez::new(dvec2_to_point(start), dvec2_to_point(handle_start), dvec2_to_point(handle_end), dvec2_to_point(end)));
					if (end - start).length_squared() > f64::EPSILON {
						// Draw the curve for the currently-being-placed segment
						overlay_context.outline_bezier(bezier, transform);
					}
				}

				if display_handles {
					// Draw the line between the currently-being-placed anchor and its currently-being-dragged-out outgoing handle (opposite the one currently being dragged out)
					overlay_context.line(next_anchor, next_handle_start, None, None);
				}

				match tool_options.pen_overlay_mode {
					PenOverlayMode::AllHandles => {
						path_overlays(document, DrawHandles::All, shape_editor, &mut overlay_context);
					}
					PenOverlayMode::FrontierHandles => {
						if let Some(layer) = tool_data.current_layer {
							if let Some(latest_segment) = tool_data.prior_segment {
								let selected_anchors_data = HashMap::from([(layer, vec![latest_segment])]);
								path_overlays(document, DrawHandles::SelectedAnchors(selected_anchors_data), shape_editor, &mut overlay_context);
							}
							// If a vector mesh then there can be more than one prior segments
							else if let Some(segments) = tool_data.prior_segments.clone() {
								let selected_anchors_data = HashMap::from([(layer, segments)]);
								path_overlays(document, DrawHandles::SelectedAnchors(selected_anchors_data), shape_editor, &mut overlay_context);
							} else {
								path_overlays(document, DrawHandles::None, shape_editor, &mut overlay_context);
							};
						}
					}
				}

				if let (Some(anchor_start), Some(handle_start), Some(handle_end)) = (anchor_start, handle_start, handle_end) {
					if display_handles {
						// Draw the line between the most recently placed anchor and its outgoing handle (which is currently influencing the currently-being-placed segment)
						overlay_context.line(anchor_start, handle_start, None, None);

						// Draw the line between the currently-being-placed anchor and its incoming handle (opposite the one currently being dragged out)
						overlay_context.line(next_anchor, handle_end, None, None);
					}

					if self == PenToolFsmState::PlacingAnchor && anchor_start != handle_start && tool_data.modifiers.lock_angle {
						// Draw the line between the currently-being-placed anchor and last-placed point (lock angle bent overlays)
						overlay_context.dashed_line(anchor_start, next_anchor, None, None, Some(4.), Some(4.), Some(0.5));
					}

					// Draw the line between the currently-being-placed anchor and last-placed point (snap angle bent overlays)
					if self == PenToolFsmState::PlacingAnchor && anchor_start != handle_start && tool_data.modifiers.snap_angle {
						overlay_context.dashed_line(anchor_start, next_anchor, None, None, Some(4.), Some(4.), Some(0.5));
					}

					if matches!(self, PenToolFsmState::DraggingHandle(_)) && valid(next_anchor, handle_end) && display_handles {
						// Draw the handle circle for the currently-being-dragged-out incoming handle (opposite the one currently being dragged out)
						let selected = tool_data.handle_type == TargetHandle::PreviewInHandle;
						if display_handles {
							overlay_context.manipulator_handle(handle_end, selected, None);
							overlay_context.manipulator_handle(handle_end, selected, None);
						}
					}

					if valid(anchor_start, handle_start) && display_handles {
						// Draw the handle circle for the most recently placed anchor's outgoing handle (which is currently influencing the currently-being-placed segment)
						overlay_context.manipulator_handle(handle_start, false, None);
					}
				} else {
					// Draw the whole path and its manipulators when the user is clicking-and-dragging out from the most recently placed anchor to set its outgoing handle, during which it would otherwise not have its overlays drawn
					match tool_options.pen_overlay_mode {
						PenOverlayMode::AllHandles => {
							path_overlays(document, DrawHandles::All, shape_editor, &mut overlay_context);
						}
						PenOverlayMode::FrontierHandles => {
							path_overlays(document, DrawHandles::None, shape_editor, &mut overlay_context);
						}
					}
				}

				if matches!(self, PenToolFsmState::DraggingHandle(_)) && valid(next_anchor, next_handle_start) && display_handles {
					// Draw the handle circle for the currently-being-dragged-out outgoing handle (the one currently being dragged out, under the user's cursor)
					let selected = tool_data.handle_type == TargetHandle::FuturePreviewOutHandle;
					overlay_context.manipulator_handle(next_handle_start, selected, None);
				}

				if matches!(self, PenToolFsmState::DraggingHandle(_)) && display_anchors {
					// Draw the anchor square for the most recently placed anchor
					overlay_context.manipulator_anchor(next_anchor, false, None);
				}

				if self == PenToolFsmState::PlacingAnchor {
					let tolerance = crate::consts::SNAP_POINT_TOLERANCE;
					let close_to_point = tool_data.closest_anchor(document, next_anchor, document.metadata().all_layers()).is_some();

					// An anchor the press would close the path onto or connect to is marked, unlike the one it's drawn from, which a press bends from
					let drawn_from = layer.zip(tool_data.latest_point().map(|point| point.id));
					if let Some((joined_layer, _, position)) = tool_data
						.joined_anchor(document, next_anchor)
						.filter(|&(joined_layer, point, _)| Some((joined_layer, point)) != drawn_from)
					{
						let layer_to_viewport = document.metadata().document_to_viewport * layer_to_document(document, joined_layer);
						overlay_context.hover_manipulator_anchor(layer_to_viewport.transform_point2(position), false);
					} else if !close_to_point && let Some(closest_segment) = shape_editor.upper_closest_segment(&document.network_interface, next_anchor, tolerance) {
						let pos = closest_segment.closest_point_to_viewport();
						let perp = closest_segment.calculate_perp(document);
						overlay_context.manipulator_anchor(pos, true, None);
						overlay_context.line(pos - perp * SEGMENT_OVERLAY_SIZE, pos + perp * SEGMENT_OVERLAY_SIZE, Some(COLOR_OVERLAY_BLUE), None);
					}
				}

				// Display a filled overlay of the shape if the new point closes the path
				if let Some(latest_point) = tool_data.latest_point() {
					let handle_start = latest_point.handle_start;
					let handle_end = tool_data.handle_end.unwrap_or(tool_data.next_handle_start);
					let next_point = tool_data.next_point;
					let start = latest_point.id;

					if let Some(layer) = layer
						&& let Some(mut vector) = document.network_interface.compute_modified_vector(layer)
					{
						let closest_point = vector.anchor_points().filter(|&id| id != start).find(|&id| {
							vector.position_from_id(id).is_some_and(|pos| {
								let dist_sq = transform.transform_point2(pos).distance_squared(transform.transform_point2(next_point));
								dist_sq < crate::consts::SNAP_POINT_TOLERANCE.powi(2)
							})
						});

						// We have the point. Join the 2 vertices and check if any path is closed.
						if let Some(end) = closest_point {
							let segment_id = SegmentId::generate();
							vector.push(segment_id, start, end, (Some(handle_start), Some(handle_end)));

							let grouped_segments = vector.auto_join_paths();
							let closed_paths = grouped_segments.iter().filter(|path| path.is_closed() && path.contains(segment_id));

							let mut fill_region = BezPath::new();
							for path in closed_paths {
								let segments = path.edges.iter().filter_map(|edge| {
									vector
										.segment_with_pool_endpoints(edge.id)
										.map(|(segment, start, end)| if start == edge.start { (segment, start, end) } else { (segment.reverse(), end, start) })
								});
								if let Some(bezpath) = vector.bezpath_from_segments_ignore_discontinuities(segments) {
									fill_region.extend(bezpath.elements().iter().copied());
								}
							}

							let fill_color = COLOR_OVERLAY_BLUE_05;
							overlay_context.fill_path(&fill_region, transform, fill_color);
						}
					}
				}

				self
			}
			(_, PenToolMessage::WorkingColorChanged) => {
				responses.add(PenToolMessage::UpdateOptions {
					options: PenOptionsUpdate::WorkingColorsChanged,
				});
				self
			}
			(PenToolFsmState::Ready, PenToolMessage::DragStart { append_to_selected }) => {
				responses.add(DocumentMessage::StartTransaction);
				responses.add(DocumentMessage::NameInteraction { action: "Drew a Path Segment".into() });
				tool_data.handle_smoothness = HandleSmoothness::Sharp;
				tool_data.smoothness_before_break = None;
				tool_data.smoothness_tap_or_hold.begin_drag(tool_data.modifiers.smoothness_modifier);

				// Get the closest point and the segment it is on
				let append = input.keyboard.key(append_to_selected);

				// The path starts on whatever the pointer was shown snapping to before the press, or else on whatever the press joins
				tool_data.hovered_continuation = None;
				let document_to_viewport = document.metadata().document_to_viewport;
				let pointer = document_to_viewport.inverse().transform_point2(input.mouse.position);
				let pointer = tool_data.joined_start(document, shape_editor, input.mouse.position).unwrap_or(pointer);
				let start = document_to_viewport.transform_point2(snap_session.snap_press(view, pointer));

				tool_data.store_clicked_endpoint(document, start);
				let drawn_layer = tool_data.create_initial_point(document, input, viewport, responses, tool_options, global_tool_data, append, shape_editor, start);
				tool_data.begin_snapping_gesture(snap_session, view, Some(drawn_layer));

				// A new layer has no vector yet, and its first anchor has no opposite handle anyway
				tool_data.has_opposite_handle = false;
				if let Some(vector) = document.network_interface.compute_modified_vector(drawn_layer) {
					tool_data.update_has_opposite_handle(&vector);
				}

				// Enter the dragging handle state while the mouse is held down, allowing the user to move the mouse and position the handle
				tool_data.dragging_handle_state()
			}
			(_, PenToolMessage::AddPointLayerPosition { layer, viewport }) => {
				tool_data.add_point_layer_position(document, responses, layer, viewport);

				// The handle is pulled from the anchor just added, which snapping must now leave alone
				tool_data.begin_snapping_gesture(snap_session, view, Some(layer));

				self
			}
			(state, PenToolMessage::RecalculateLatestPointsPosition) => {
				tool_data.recalculate_latest_points_position(document, transform);
				state
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::DragStart { .. }) => {
				tool_data.remember_before_press();
				tool_data.smoothness_before_break = None;
				tool_data.smoothness_tap_or_hold.begin_drag(tool_data.modifiers.smoothness_modifier);

				// The anchor goes where its preview is shown for where the pointer is pressed
				let pointer = tool_data.joined_viewport_position(document, shape_editor, input.mouse.position);
				tool_data.place_anchor(snap_session, view, transform, pointer, responses);
				snap_session.land_press(view, transform.transform_point2(tool_data.next_point));
				let next_anchor = (document.metadata().document_to_viewport * transform).transform_point2(tool_data.next_point);

				// Each segment placement is its own history step, spanning from this click through the release that finalizes it
				responses.add(DocumentMessage::StartTransaction);
				responses.add(DocumentMessage::NameInteraction { action: "Drew a Path Segment".into() });

				// Merge two layers if the point is connected to the end point of another path

				// This might not be the correct solution to artboards being included as the other layer,
				// which occurs due to the `compute_modified_vector` call in `should_extend` using the click targets for a layer instead of vector.
				let layers = LayerNodeIdentifier::ROOT_PARENT
					.descendants(document.metadata())
					.filter(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[]));
				if let Some((other_layer, _, _)) = should_extend(document, next_anchor, crate::consts::SNAP_POINT_TOLERANCE, layers) {
					let selected_nodes = document.network_interface.selected_nodes();
					let mut selected_layers = selected_nodes.selected_layers(document.metadata());
					if let Some(current_layer) = selected_layers
						.next()
						.filter(|current_layer| selected_layers.next().is_none() && *current_layer != other_layer)
						.or(tool_data.current_layer.filter(|layer| *layer != other_layer))
					{
						merge_layers(document, current_layer, other_layer, responses);
						tool_data.merging_from = Some(transform);
					}
				}

				// Merging changes the space the layer's points are in, so the anchor is placed once the merged path has been evaluated
				let merged = tool_data.merging_from.is_some();
				let place = PenToolMessage::PlacePressedAnchor { merged }.into();
				if merged {
					responses.add(DeferMessage::AfterGraphRun { messages: vec![place] });
				} else {
					responses.add(place);
				}

				PenToolFsmState::PlacingAnchor
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::PlacePressedAnchor { merged }) => {
				// The preview is carried into the merged layer's space, unless the wait for that layer was called off
				if merged {
					let Some(previous) = tool_data.merging_from.take() else { return self };
					tool_data.next_point = (transform.inverse() * previous).transform_point2(tool_data.next_point);
				}

				if let Some(layer) = layer {
					tool_data.handle_smoothness = HandleSmoothness::Symmetric;
					tool_data.bend_from_previous_point(document, transform, layer, shape_editor, responses);

					let pressed = (document.metadata().document_to_viewport * transform).transform_point2(tool_data.next_point);
					tool_data.place_anchor(snap_session, view, transform, pressed, responses);
					tool_data.begin_snapping_gesture(snap_session, view, Some(layer));

					if let Some(vector) = document.network_interface.compute_modified_vector(layer) {
						tool_data.update_has_opposite_handle(&vector);
					}
				}

				// The input held back during the wait follows the press
				for held in tool_data.held_input.drain(..) {
					responses.add(held);
				}

				tool_data.dragging_handle_state()
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::RemovePreviousHandle) => {
				if let Some(last_point) = tool_data.latest_point_mut() {
					last_point.handle_start = last_point.pos;
					responses.add(OverlaysMessage::Draw);
				} else {
					log::trace!("No latest point available to modify handle_start.");
				}
				self
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::Undo) => {
				let vector = layer.and_then(|layer| document.network_interface.compute_modified_vector(layer));
				let anchor_exists = |point: &LastPoint| vector.as_ref().is_some_and(|vector| vector.position_from_id(point.id).is_some());

				// Rewind past the anchors the reverted path no longer contains, remembering them so redo can advance back through them
				while tool_data.point_index > 0 && !tool_data.latest_point().is_some_and(anchor_exists) {
					tool_data.point_index -= 1;
				}

				// Undoing the initial anchor removed the whole in-progress path, so the drawing is over
				let initial_anchor_remains = tool_data.latest_point().is_some_and(anchor_exists);
				let Some(vector) = vector.filter(|_| initial_anchor_remains) else {
					tool_data.cleanup(snap_session, responses);
					tool_data.cleanup_target_selections(shape_editor, layer, document, responses);
					responses.add(OverlaysMessage::Draw);

					return PenToolFsmState::Ready;
				};

				tool_data.resume_preview_from_current_anchor(snap_session, view, transform, &vector, responses);
				self
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::Redo) => {
				let Some(vector) = layer.and_then(|layer| document.network_interface.compute_modified_vector(layer)) else {
					return self;
				};

				// Advance only through the remembered anchors the re-applied step actually brought back
				let anchor_exists = |point: &LastPoint| vector.position_from_id(point.id).is_some();
				let mut advanced = false;
				while tool_data.latest_points.get(tool_data.point_index + 1).is_some_and(anchor_exists) {
					tool_data.point_index += 1;
					advanced = true;
				}

				if advanced {
					tool_data.resume_preview_from_current_anchor(snap_session, view, transform, &vector, responses);
				}
				self
			}
			// The history step changed the path beneath the handle being transformed, so cancel the transform (returning to anchor placement) before catching up
			(PenToolFsmState::GRSHandle, PenToolMessage::Undo) => {
				responses.add(TransformLayerMessage::CancelTransformOperation);
				responses.add(PenToolMessage::Undo);
				self
			}
			(PenToolFsmState::GRSHandle, PenToolMessage::Redo) => {
				responses.add(TransformLayerMessage::CancelTransformOperation);
				responses.add(PenToolMessage::Redo);
				self
			}
			(PenToolFsmState::DraggingHandle(_), PenToolMessage::DragStop) => {
				tool_data.cleanup_target_selections(shape_editor, layer, document, responses);
				let state = tool_data.finish_placing_handle(snap_session, view, transform, responses).unwrap_or(PenToolFsmState::PlacingAnchor);

				// A closed path is finished, and an open one goes on with the anchor just placed to snap to
				if state == PenToolFsmState::Ready {
					tool_data.cleanup(snap_session, responses);
				} else {
					tool_data.begin_snapping_gesture(snap_session, view, layer);
				}

				state
			}
			(
				PenToolFsmState::DraggingHandle(_),
				PenToolMessage::PointerMove {
					snap_angle,
					smoothness_modifier,
					lock_angle,
					move_anchor_with_handles,
				},
			) => {
				tool_data.modifiers = tool_data.read_modifiers(input, snap_angle, smoothness_modifier, lock_angle, move_anchor_with_handles);

				let tapped = tool_data.smoothness_tap_or_hold.update(tool_data.modifiers.smoothness_modifier, input.mouse.position);
				let vector = layer.and_then(|layer| document.network_interface.compute_modified_vector(layer));
				if tapped {
					tool_data.toggle_handle_smoothness(vector.as_ref());
				}
				let Some(vector) = vector else { return self };

				if tool_data.modifiers.move_anchor_with_handles && !tool_data.space_pressed {
					let reference_handle = if tool_data.path_closed {
						TargetHandle::PreviewInHandle
					} else {
						TargetHandle::FuturePreviewOutHandle
					};
					let layer_to_viewport = document.metadata().document_to_viewport * transform;
					let handle_start = layer.map(|_| layer_to_viewport.transform_point2(tool_data.target_handle_position(reference_handle, &vector).unwrap()));
					tool_data.handle_start_offset = handle_start.map(|start| start - input.mouse.position);
					tool_data.space_pressed = true;
				}

				if !tool_data.modifiers.move_anchor_with_handles {
					tool_data.space_pressed = false;
					tool_data.anchor_slide.clear();
				}

				if !tool_data.modifiers.lock_angle {
					tool_data.angle_locked = false;
				}

				// Don't end the path if the handle can't be resolved this frame
				let state = tool_data.drag_handle(snap_session, view, transform, input.mouse.position, responses, layer).unwrap_or(self);

				if tool_data.handle_swapped {
					responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::None });
				}

				// Auto-panning
				let messages = [
					PenToolMessage::PointerOutsideViewport {
						snap_angle,
						smoothness_modifier,
						lock_angle,
						move_anchor_with_handles,
					}
					.into(),
					PenToolMessage::PointerMove {
						snap_angle,
						smoothness_modifier,
						lock_angle,
						move_anchor_with_handles,
					}
					.into(),
				];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				state
			}
			(
				PenToolFsmState::PlacingAnchor,
				PenToolMessage::PointerMove {
					snap_angle,
					smoothness_modifier,
					lock_angle,
					move_anchor_with_handles,
				},
			) => {
				tool_data.switch_to_sharp_on_ctrl_release = false;
				tool_data.alt_pressed = false;
				tool_data.modifiers = tool_data.read_modifiers(input, snap_angle, smoothness_modifier, lock_angle, move_anchor_with_handles);
				// Don't end the path if the anchor can't be resolved this frame
				let pointer = tool_data.joined_viewport_position(document, shape_editor, input.mouse.position);
				let state = tool_data.place_anchor(snap_session, view, transform, pointer, responses).unwrap_or(self);

				// Auto-panning
				let messages = [
					PenToolMessage::PointerOutsideViewport {
						snap_angle,
						smoothness_modifier,
						lock_angle,
						move_anchor_with_handles,
					}
					.into(),
					PenToolMessage::PointerMove {
						snap_angle,
						smoothness_modifier,
						lock_angle,
						move_anchor_with_handles,
					}
					.into(),
				];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				state
			}
			(PenToolFsmState::DraggingHandle(_), PenToolMessage::SwapHandles) => {
				// Holding Tab swaps once, not again with each repeat of the held key
				if input.key_repeat {
					return self;
				}

				if !tool_data.handle_swapped {
					tool_data.handle_swapped = true
				}
				tool_data.swap_handles(layer, document.metadata().document_to_viewport * transform, document, shape_editor, input, responses);
				responses.add(OverlaysMessage::Draw);
				self
			}
			(
				PenToolFsmState::Ready,
				PenToolMessage::PointerMove {
					snap_angle,
					smoothness_modifier,
					lock_angle,
					move_anchor_with_handles,
				},
			) => {
				tool_data.modifiers = tool_data.read_modifiers(input, snap_angle, smoothness_modifier, lock_angle, move_anchor_with_handles);

				// Show where a press would start the path, on whatever it joins
				let document_to_viewport = document.metadata().document_to_viewport;
				let free = document_to_viewport.inverse().transform_point2(input.mouse.position);
				let continued = tool_data.continued_anchor(document, input.mouse.position);
				let pointer = match continued {
					Some((layer, _, position)) => layer_to_document(document, layer).transform_point2(position),
					None => tool_data.joined_point(document, shape_editor, input.mouse.position).unwrap_or(free),
				};
				let landed = snap_session.snap_point(view, pointer, PointOptions::default());

				// A press continuing from an anchor is shown by that anchor alone, since no new point is started, including one the pointer was brought onto
				let continued = continued.or_else(|| (landed != free).then(|| tool_data.continued_anchor(document, document_to_viewport.transform_point2(landed))).flatten());
				let continued_position = continued.map(|(layer, _, position)| layer_to_document(document, layer).transform_point2(position));
				tool_data.hovered_continuation = continued_position.map(|position| (position, document_to_viewport));
				if tool_data.hovered_continuation.is_some() {
					snap_session.forget();
				}

				responses.add(OverlaysMessage::Draw);
				self
			}
			(PenToolFsmState::DraggingHandle(mode), PenToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				let _ = tool_data.auto_panning.shift_viewport(input, viewport, responses);

				PenToolFsmState::DraggingHandle(mode)
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::PointerOutsideViewport { .. }) => {
				if !input.mouse.mouse_keys.contains(MouseKeys::LEFT) {
					return self;
				}
				// Auto-panning
				let _ = tool_data.auto_panning.shift_viewport(input, viewport, responses);

				PenToolFsmState::PlacingAnchor
			}
			(
				state,
				PenToolMessage::PointerOutsideViewport {
					snap_angle,
					smoothness_modifier,
					lock_angle,
					move_anchor_with_handles,
				},
			) => {
				// Auto-panning
				let messages = [
					PenToolMessage::PointerOutsideViewport {
						snap_angle,
						smoothness_modifier,
						lock_angle,
						move_anchor_with_handles,
					}
					.into(),
					PenToolMessage::PointerMove {
						snap_angle,
						smoothness_modifier,
						lock_angle,
						move_anchor_with_handles,
					}
					.into(),
				];
				tool_data.auto_panning.stop(&messages, responses);

				state
			}
			(PenToolFsmState::DraggingHandle(..), PenToolMessage::Confirm) => {
				// Enter ends the path, and by design keeps a lone anchor whether or not its press has been released, as only Escape and right-click take one back
				if let Some(layer) = layer
					&& document.network_interface.compute_modified_vector(layer).is_some()
				{
					tool_data.finish_placing_handle(snap_session, view, transform, responses);
					responses.add(DocumentMessage::EndTransaction);
				}
				tool_data.cleanup(snap_session, responses);
				tool_data.cleanup_target_selections(shape_editor, layer, document, responses);

				responses.add(OverlaysMessage::Draw);

				PenToolFsmState::Ready
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::Confirm) => {
				// By design, Enter keeps a lone anchor, which is how a click and then Shift-clicks, each ended by Enter, build up a point cloud.
				// Only canceling with Escape or right-click takes a lone anchor back.
				responses.add(DocumentMessage::EndTransaction);
				tool_data.cleanup(snap_session, responses);
				tool_data.cleanup_target_selections(shape_editor, layer, document, responses);

				PenToolFsmState::Ready
			}
			(PenToolFsmState::DraggingHandle(..), PenToolMessage::Abort) => {
				responses.add(DocumentMessage::AbortTransaction);
				tool_data.cleanup_target_selections(shape_editor, layer, document, responses);

				// Canceling the drawing's first drag cancels the drawing
				if !tool_data.restore_before_press() {
					tool_data.cleanup(snap_session, responses);
					return PenToolFsmState::Ready;
				}

				// Canceling a later drag cancels only its segment, so drawing goes on from the previous anchor
				tool_data.begin_snapping_gesture(snap_session, view, layer);
				tool_data.place_anchor(snap_session, view, transform, input.mouse.position, responses).unwrap_or(PenToolFsmState::Ready)
			}
			(PenToolFsmState::PlacingAnchor, PenToolMessage::Abort) => {
				responses.add(DocumentMessage::AbortTransaction);
				tool_data.remove_lone_initial_anchor(document, layer, responses);
				tool_data.cleanup(snap_session, responses);
				tool_data.cleanup_target_selections(shape_editor, layer, document, responses);
				responses.add(OverlaysMessage::Draw);

				PenToolFsmState::Ready
			}
			(_, PenToolMessage::Abort) => PenToolFsmState::Ready,
			_ => self,
		}
	}

	fn update_hints(&self, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			PenToolFsmState::Ready | PenToolFsmState::GRSHandle => HintData(vec![
				HintGroup(vec![
					HintInfo::mouse(MouseMotion::Lmb, "Draw Path"),
					// TODO: Only show this if a single layer is selected and it's of a valid type (e.g. a vector path but not raster or artboard)
					HintInfo::keys([Key::Shift], "Append to Selected Layer").prepend_plus(),
				]),
				snapping_hints(),
			]),
			PenToolFsmState::PlacingAnchor => HintData(vec![
				HintGroup(vec![
					HintInfo::mouse(MouseMotion::Rmb, ""),
					HintInfo::keys([Key::Escape], "").prepend_slash(),
					HintInfo::keys([Key::Enter], "End Path").prepend_slash(),
				]),
				HintGroup(vec![HintInfo::keys([Key::Shift], "15° Increments"), HintInfo::keys([Key::Control], "Lock Angle")]),
				HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Add Point"), HintInfo::mouse(MouseMotion::LmbDrag, "Spread Handles")]),
				HintGroup(vec![
					HintInfo::mouse(MouseMotion::Lmb, ""),
					HintInfo::mouse(MouseMotion::LmbDrag, "Bend Prev. Point").prepend_slash(),
					HintInfo::keys([Key::Control], "Lock Angle").prepend_plus(),
				]),
				snapping_hints(),
			]),
			PenToolFsmState::DraggingHandle(handle_smoothness) => {
				let mut dragging_hint_data = HintData(Vec::new());
				dragging_hint_data.0.push(HintGroup(vec![
					HintInfo::mouse(MouseMotion::Rmb, ""),
					HintInfo::keys([Key::Escape], "Cancel Segment").prepend_slash(),
					HintInfo::keys([Key::Enter], "End Path"),
				]));

				// Alt is left out while there's no opposite handle for it to act on
				let mut toggle_group = match handle_smoothness {
					Some(HandleSmoothness::Sharp) => vec![HintInfo::keys([Key::Alt], "Smooth Handles")],
					Some(HandleSmoothness::Symmetric | HandleSmoothness::Smooth) => vec![HintInfo::keys([Key::Alt], "Break Handles")],
					None => Vec::new(),
				};
				toggle_group.push(HintInfo::keys([Key::Tab], "Swap Dragged Handle"));

				let mut hold_group = vec![HintInfo::keys([Key::Shift], "15° Increments"), HintInfo::keys([Key::Control], "Lock Angle")];
				match handle_smoothness {
					Some(HandleSmoothness::Symmetric) => hold_group.push(HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Asymmetric Handles")),
					Some(HandleSmoothness::Smooth | HandleSmoothness::Sharp) => hold_group.push(HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Symmetric Handles")),
					None => {}
				}
				hold_group.push(HintInfo::keys([Key::Space], "Drag Anchor"));

				dragging_hint_data.0.push(HintGroup(toggle_group));
				dragging_hint_data.0.push(HintGroup(hold_group));
				dragging_hint_data.0.push(snapping_hints());
				dragging_hint_data
			}
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Default });
	}
}

fn layer_to_document(document: &DocumentMessageHandler, layer: LayerNodeIdentifier) -> DAffine2 {
	document.metadata().document_to_viewport.inverse() * document.metadata().transform_to_viewport_if_feeds(layer, &document.network_interface)
}

/// Whether an anchor's two handles both reach out from it, in line through it, making it smooth. A retracted handle leaves the anchor sharp.
fn handles_are_smooth(anchor: DVec2, handle1: DVec2, handle2: DVec2) -> bool {
	let reaches_out = |handle: DVec2| handle.distance_squared(anchor) > f64::EPSILON;
	reaches_out(handle1) && reaches_out(handle2) && is_almost_smooth(anchor, handle1, handle2)
}

#[cfg(test)]
mod test_pen_tool {
	use super::is_almost_smooth;
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;
	use crate::messages::tool::common_functionality::snap_session::WAKE_DWELL_ON_APPROACH;
	use crate::test_utils::EditorTestUtils;
	use crate::test_utils::test_prelude::*;
	use glam::{DAffine2, DVec2};
	use graphene_std::vector::misc::{BooleanOperation, HandleId, ManipulatorPointId};
	use graphene_std::vector::{PointId, SegmentId, VectorGeometry};

	fn assert_expected_anchors(editor: &EditorTestUtils, expected_anchors: &[DVec2]) {
		let (layer, vector) = drawn_path(editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);
		let mut viewport_points: Vec<DVec2> = vector.anchor_positions().into_iter().map(|pos| layer_to_viewport.transform_point2(pos)).collect();

		for (expected_index, &expected_position) in expected_anchors.iter().enumerate() {
			let Some(viewport_index) = viewport_points.iter().position(|viewport| viewport.distance_squared(expected_position) < 1e-10) else {
				panic!("The expected anchor index {expected_index} and position {expected_position} was not found in the actual anchors {viewport_points:?}");
			};
			viewport_points.remove(viewport_index);
		}
		assert!(viewport_points.is_empty(), "Viewport point(s) were not matched: {viewport_points:?}");
	}

	/// The single Pen-drawn path layer and its vector, or `None` once the layer has been undone away.
	fn drawn_path(editor: &EditorTestUtils) -> Option<(LayerNodeIdentifier, VectorGeometry)> {
		let document = editor.active_document();
		let path_identifier = DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER);
		let mut path_layers = document
			.metadata()
			.all_layers()
			.filter(|&layer| is_layer_fed_by_node_of_name(layer, &document.network_interface, &path_identifier));

		let layer = path_layers.next()?;
		assert!(path_layers.next().is_none(), "Expected a single path layer");
		let vector = document.network_interface.compute_modified_vector(layer).expect("Path layer has no vector");
		Some((layer, vector))
	}

	fn assert_path_shape(editor: &EditorTestUtils, points: usize, segments: usize) {
		let (_, vector) = drawn_path(editor).expect("Expected a drawn path");
		assert_eq!(vector.anchor_points().count(), points, "Unexpected point count");
		assert_eq!(vector.segment_ids().len(), segments, "Unexpected segment count");
	}

	/// Asserts the path's anchors sit at the given viewport positions, in placement order, and that each segment joins consecutive anchors.
	fn assert_anchors(editor: &EditorTestUtils, expected: &[DVec2]) {
		let (layer, vector) = drawn_path(editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);

		let anchor_ids = vector.anchor_points().collect::<Vec<_>>();
		assert_eq!(anchor_ids.len(), expected.len(), "Unexpected point count");
		for (index, (&id, &expected_position)) in anchor_ids.iter().zip(expected).enumerate() {
			let position = layer_to_viewport.transform_point2(vector.position_from_id(id).unwrap());
			assert!(
				position.distance(expected_position) < 1e-6,
				"Anchor {index} is at {position:?} but was expected at {expected_position:?}"
			);
		}

		let segment_ids = vector.segment_ids();
		assert_eq!(segment_ids.len(), expected.len().saturating_sub(1), "Unexpected segment count");
		for (index, &segment) in segment_ids.iter().enumerate() {
			assert_eq!(vector.segment_start_from_id(segment), Some(anchor_ids[index]), "Segment {index} does not start at anchor {index}");
			assert_eq!(vector.segment_end_from_id(segment), Some(anchor_ids[index + 1]), "Segment {index} does not end at anchor {}", index + 1);
		}
	}

	async fn click_pen(editor: &mut EditorTestUtils, position: DVec2) {
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, position, ModifierKeys::empty()).await;
	}

	async fn undo(editor: &mut EditorTestUtils) {
		editor.handle_message(DocumentMessage::Undo).await;
	}

	async fn redo(editor: &mut EditorTestUtils) {
		editor.handle_message(DocumentMessage::Redo).await;
	}

	const A: DVec2 = DVec2::new(100., 100.);
	const B: DVec2 = DVec2::new(200., 100.);
	const C: DVec2 = DVec2::new(200., 200.);
	const D: DVec2 = DVec2::new(100., 200.);

	async fn create_a_rectangle() -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();

		editor.new_document().await;

		editor.select_primary_color(Color::RED).await;
		// Draw a rectangle not at the origin (so will end up with a non-identity transform)
		editor.draw_rect(A.x, A.y, C.x, C.y).await;

		editor
	}

	/// Using the path tool to merge layers (by setting the endpoint to an anchor of another layer) should produce only expected anchor positions.
	#[tokio::test]
	async fn merging_layers_simple() {
		let mut editor = create_a_rectangle().await;

		// Start the pen somewhere random
		let pen_start = DVec2::new(999., 999.);
		click_pen(&mut editor, pen_start).await;
		// Connect to the top right of the rectangle
		click_pen(&mut editor, B).await;

		// Validate that these anchors are the only ones that exist
		let expected_anchors = [A, B, C, D, pen_start];
		assert_expected_anchors(&editor, &expected_anchors);
	}

	#[tokio::test]
	async fn merging_two_pen_paths() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Create First Pen path
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, C).await;

		// Abort the first pen process
		editor.handle_message(ToolMessage::Pen(PenToolMessage::Abort)).await;

		// Create a second pen stroke
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;

		// Validate that these anchors are the only ones that exist
		let expected_anchors = [A, B, C];
		assert_expected_anchors(&editor, &expected_anchors);
	}

	#[tokio::test]
	async fn merging_layers_in_group_with_offset() {
		let mut editor = create_a_rectangle().await;

		// Group rectangle
		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;

		let group = editor.active_document().metadata().all_layers().next().unwrap();
		let offset = DVec2::new(50., 60.);
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: group,
				transform: DAffine2::from_translation(offset),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		// Start the pen somewhere random
		let pen_start = DVec2::new(999., 999.);
		click_pen(&mut editor, pen_start).await;
		// Connect to the top right of the rectangle (offset by the group transform)
		click_pen(&mut editor, B + offset).await;

		let expected_anchors = [A + offset, B + offset, C + offset, D + offset, pen_start];
		assert_expected_anchors(&editor, &expected_anchors);
	}

	#[tokio::test]
	async fn merging_layers_in_different_groups_with_offsets() {
		let mut editor = create_a_rectangle().await;

		// Group rectangle into Group 1
		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;

		let group1 = editor.active_document().metadata().all_layers().next().unwrap();
		let offset1 = DVec2::new(50., 60.);
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: group1,
				transform: DAffine2::from_translation(offset1),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		// Nest Group 1 inside Group 2 with a different offset
		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;

		let group2 = editor.active_document().metadata().all_layers().next().unwrap();
		let offset2 = DVec2::new(30., -20.);
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: group2,
				transform: DAffine2::from_translation(offset2),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		let total_offset = offset1 + offset2;

		// Start the pen somewhere random
		let pen_start = DVec2::new(999., 999.);
		click_pen(&mut editor, pen_start).await;
		// Connect to the top right of the rectangle (offset by the nested group transforms)
		click_pen(&mut editor, B + total_offset).await;

		let expected_anchors = [A + total_offset, B + total_offset, C + total_offset, D + total_offset, pen_start];
		assert_expected_anchors(&editor, &expected_anchors);
	}

	#[tokio::test]
	async fn merging_layers_in_artboard_with_offset() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let offset = DVec2::new(60., 70.);
		editor.drag_tool(ToolType::Artboard, 0., 0., 500., 500., ModifierKeys::empty()).await;
		let artboard = editor.active_document().metadata().all_layers().next().unwrap();
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: artboard,
				transform: DAffine2::from_translation(offset),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		editor.select_primary_color(Color::RED).await;
		editor.draw_rect(A.x + offset.x, A.y + offset.y, C.x + offset.x, C.y + offset.y).await;

		let pen_start = DVec2::new(999., 999.);
		click_pen(&mut editor, pen_start).await;
		click_pen(&mut editor, B + offset).await;

		let expected_anchors = [A + offset, B + offset, C + offset, D + offset, pen_start];
		assert_expected_anchors(&editor, &expected_anchors);
	}

	#[tokio::test]
	async fn merging_layers_in_artboards_with_different_offsets() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Create first artboard with offset
		editor.drag_tool(ToolType::Artboard, 0., 0., 400., 400., ModifierKeys::empty()).await;
		let artboard1 = editor.active_document().metadata().all_layers().next().unwrap();
		let offset1 = DVec2::new(50., 60.);
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: artboard1,
				transform: DAffine2::from_translation(offset1),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		// Draw rectangle in first artboard
		editor.select_primary_color(Color::RED).await;
		editor.draw_rect(A.x + offset1.x, A.y + offset1.y, C.x + offset1.x, C.y + offset1.y).await;

		// Create second artboard with different offset
		let offset2 = DVec2::new(-30., 40.);
		let artboard2_origin = DVec2::new(600., 600.);
		editor
			.drag_tool(
				ToolType::Artboard,
				artboard2_origin.x,
				artboard2_origin.y,
				artboard2_origin.x + 400.,
				artboard2_origin.y + 400.,
				ModifierKeys::empty(),
			)
			.await;
		let artboard2 = editor.active_document().metadata().all_layers().next().unwrap();
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer: artboard2,
				transform: DAffine2::from_translation(offset2),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			})
			.await;

		// Start pen in second artboard
		let pen_start = artboard2_origin + offset2 + DVec2::new(50., 50.);
		click_pen(&mut editor, pen_start).await;

		// Connect to anchor B of the rectangle in the first artboard
		click_pen(&mut editor, B + offset1).await;

		let expected_anchors = [A + offset1, B + offset1, C + offset1, D + offset1, pen_start];
		assert_expected_anchors(&editor, &expected_anchors);
	}

	async fn test_boolean_operation(operation: BooleanOperation) {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		editor.select_primary_color(Color::RED).await;
		editor.draw_rect(A.x, A.y, C.x, C.y).await;
		editor.draw_rect(150., 150., 250., 250.).await;

		// Select both rectangles and create boolean operation layer
		let layers: Vec<_> = editor.active_document().metadata().all_layers().collect();
		editor
			.handle_message(NodeGraphMessage::SelectedNodesSet {
				nodes: layers.iter().map(|l| l.to_node()).collect(),
			})
			.await;

		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::BooleanOperation(operation),
			})
			.await;

		let bool_layer = editor.active_document().metadata().all_layers().next().unwrap();
		let bool_vector = editor.active_document().network_interface.compute_modified_vector(bool_layer).expect("Boolean layer vector");
		let bool_to_viewport = editor.active_document().metadata().transform_to_viewport(bool_layer);
		let mut expected_anchors: Vec<DVec2> = bool_vector.anchor_positions().into_iter().map(|pos| bool_to_viewport.transform_point2(pos)).collect();

		// Connect pen to one of the anchors of the boolean operation
		let connect_anchor = expected_anchors[0];
		let pen_start = DVec2::new(999., 999.);
		click_pen(&mut editor, pen_start).await;
		click_pen(&mut editor, connect_anchor).await;

		expected_anchors.push(pen_start);
		assert_expected_anchors(&editor, &expected_anchors);
	}

	#[tokio::test]
	async fn merging_layers_with_different_boolean_outputs() {
		for operation in [BooleanOperation::Union, BooleanOperation::SubtractFront, BooleanOperation::Intersect, BooleanOperation::Difference] {
			test_boolean_operation(operation).await;
		}
	}

	/// Cancels the drawing with Escape, or else with a right-click.
	async fn cancel(editor: &mut EditorTestUtils, right_click: bool) {
		if right_click {
			editor.click_tool(ToolType::Pen, MouseKeys::RIGHT, D, ModifierKeys::empty()).await;
		} else {
			editor.press(Key::Escape, ModifierKeys::empty()).await;
		}
	}

	#[tokio::test]
	async fn enter_after_a_single_click_keeps_its_anchor_as_a_single_point_path() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		assert_anchors(&editor, &[A]);
	}

	/// Presses Enter while the press at a position is still held, then releases it.
	async fn press_enter_and_then_release(editor: &mut EditorTestUtils, position: DVec2, modifier_keys: ModifierKeys) {
		editor.move_mouse(position.x, position.y, modifier_keys, MouseKeys::empty()).await;
		editor.left_mousedown(position.x, position.y, modifier_keys).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		editor.left_mouseup(position.x, position.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn enter_while_still_pressing_a_new_paths_first_anchor_keeps_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Pen).await;

		press_enter_and_then_release(&mut editor, A, ModifierKeys::empty()).await;

		assert_anchors(&editor, &[A]);
	}

	#[tokio::test]
	async fn enter_while_pressing_an_existing_lone_anchor_to_continue_from_it_keeps_its_layer() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		press_enter_and_then_release(&mut editor, A, ModifierKeys::empty()).await;

		assert_anchors(&editor, &[A]);
	}

	#[tokio::test]
	async fn enter_while_still_pressing_a_shift_click_keeps_its_point_in_the_point_cloud() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		press_enter_and_then_release(&mut editor, B, ModifierKeys::SHIFT).await;

		assert_path_shape(&editor, 2, 0);
		assert_expected_anchors(&editor, &[A, B]);
	}

	#[tokio::test]
	async fn esc_or_right_click_after_a_single_click_leaves_no_layer() {
		for right_click in [false, true] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;

			click_pen(&mut editor, A).await;
			cancel(&mut editor, right_click).await;

			assert!(drawn_path(&editor).is_none(), "Canceling (right-click: {right_click}) should take back the lone anchor and its layer");
		}
	}

	#[tokio::test]
	async fn a_click_and_then_shift_clicks_each_ended_by_enter_build_up_a_point_cloud() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		for position in [B, C] {
			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, position, ModifierKeys::SHIFT).await;
			editor.press(Key::Enter, ModifierKeys::empty()).await;
		}

		assert_path_shape(&editor, 3, 0);
		assert_expected_anchors(&editor, &[A, B, C]);
	}

	#[tokio::test]
	async fn esc_or_right_click_after_a_shift_click_onto_a_point_cloud_takes_back_only_that_false_start() {
		for right_click in [false, true] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			click_pen(&mut editor, A).await;
			editor.press(Key::Enter, ModifierKeys::empty()).await;

			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, B, ModifierKeys::SHIFT).await;
			cancel(&mut editor, right_click).await;

			assert_anchors(&editor, &[A]);
		}
	}

	#[tokio::test]
	async fn esc_or_right_click_after_a_shift_click_takes_back_its_lone_anchor() {
		for right_click in [false, true] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			click_pen(&mut editor, A).await;
			click_pen(&mut editor, B).await;
			editor.press(Key::Enter, ModifierKeys::empty()).await;

			// Shift adds the click to the selected path as an anchor of its own
			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, D, ModifierKeys::SHIFT).await;
			cancel(&mut editor, right_click).await;

			assert_path_shape(&editor, 2, 1);
		}
	}

	#[tokio::test]
	async fn tab_while_pulling_out_a_handle_keeps_the_pen_tool() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		editor.move_mouse(B.x, B.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(B.x, B.y, ModifierKeys::empty()).await;
		editor.move_mouse(B.x + 60., B.y + 40., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.press(Key::Tab, ModifierKeys::empty()).await;

		let active_tool = editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.tool_data.active_tool_type;
		assert_eq!(active_tool, ToolType::Pen, "Tab mid-drag should swap the handles without leaving the Pen tool");
	}

	#[tokio::test]
	async fn each_segment_and_the_closing_click_are_their_own_history_steps() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		click_pen(&mut editor, A).await;
		assert_path_shape(&editor, 3, 3);

		undo(&mut editor).await;
		assert_path_shape(&editor, 3, 2);
		undo(&mut editor).await;
		assert_path_shape(&editor, 2, 1);
		undo(&mut editor).await;
		assert_path_shape(&editor, 1, 0);
		undo(&mut editor).await;
		assert!(drawn_path(&editor).is_none(), "Undoing the initial point should remove the path layer");

		for (points, segments) in [(1, 0), (2, 1), (3, 2), (3, 3)] {
			redo(&mut editor).await;
			assert_path_shape(&editor, points, segments);
		}
	}

	#[tokio::test]
	async fn undo_while_drawing_rewinds_one_segment_and_keeps_drawing_from_the_previous_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		assert_anchors(&editor, &[A, B, C]);

		undo(&mut editor).await;
		assert_anchors(&editor, &[A, B]);

		// The next anchor continues the same path from B, and placing it discards the rewound tail so redo has nothing left to re-apply
		click_pen(&mut editor, D).await;
		assert_anchors(&editor, &[A, B, D]);
		redo(&mut editor).await;
		assert_anchors(&editor, &[A, B, D]);

		// Rewinding twice in a row walks back one anchor each time
		undo(&mut editor).await;
		undo(&mut editor).await;
		assert_anchors(&editor, &[A]);
		click_pen(&mut editor, C).await;
		assert_anchors(&editor, &[A, C]);
	}

	#[tokio::test]
	async fn redo_while_drawing_advances_one_segment_and_keeps_drawing_from_the_restored_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;

		undo(&mut editor).await;
		undo(&mut editor).await;
		assert_anchors(&editor, &[A]);

		redo(&mut editor).await;
		assert_anchors(&editor, &[A, B]);

		// Redo with nothing further to re-apply changes nothing
		redo(&mut editor).await;
		assert_anchors(&editor, &[A, B, C]);
		redo(&mut editor).await;
		assert_anchors(&editor, &[A, B, C]);

		click_pen(&mut editor, D).await;
		assert_anchors(&editor, &[A, B, C, D]);
	}

	#[tokio::test]
	async fn undo_of_the_initial_point_ends_the_drawing() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		assert_anchors(&editor, &[A]);

		undo(&mut editor).await;
		assert!(drawn_path(&editor).is_none(), "Undoing the initial point should remove the path layer");

		// The tool is idle again, so the next clicks start a fresh path
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		assert_anchors(&editor, &[B, C]);
	}

	#[tokio::test]
	async fn undo_is_refused_while_a_segment_is_being_placed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		editor.move_mouse(B.x, B.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(B.x, B.y, ModifierKeys::empty()).await;

		undo(&mut editor).await;
		assert_anchors(&editor, &[A]);

		editor.left_mouseup(B.x, B.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, &[A, B]);

		undo(&mut editor).await;
		assert_anchors(&editor, &[A]);
	}

	#[tokio::test]
	async fn undo_during_a_handle_transform_cancels_the_transform_and_rewinds() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;

		// Drag out C's handle so there is one to transform, then start grabbing it
		let handle = C + DVec2::new(50., 50.);
		editor.move_mouse(C.x, C.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(C.x, C.y, ModifierKeys::empty()).await;
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, &[A, B, C]);
		editor.press(Key::KeyG, ModifierKeys::empty()).await;
		assert!(transforming(&editor), "Expected the handle transform to be in progress");

		undo(&mut editor).await;
		assert!(!transforming(&editor), "Expected the undo to cancel the handle transform");
		assert_anchors(&editor, &[A, B]);

		click_pen(&mut editor, D).await;
		assert_anchors(&editor, &[A, B, D]);
	}

	#[tokio::test]
	async fn undo_during_a_transform_of_the_first_anchors_handle_ends_the_drawing() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// The first anchor's handle is dragged out, then grabbed
		let handle = A + DVec2::new(50., 50.);
		editor.select_tool(ToolType::Pen).await;
		press_and_drag(&mut editor, A, handle).await;
		editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;
		editor.press(Key::KeyG, ModifierKeys::empty()).await;
		assert!(transforming(&editor), "Expected the handle transform to be in progress");

		// Undoing the first anchor takes away its layer, which the canceled transform must not expect to find
		undo(&mut editor).await;
		assert!(!transforming(&editor), "Expected the undo to cancel the handle transform");
		assert!(drawn_path(&editor).is_none(), "Expected the undo to take back the drawing");
	}

	fn transforming(editor: &EditorTestUtils) -> bool {
		editor.editor.dispatcher.message_handlers.tool_message_handler.transform_layer_handler.is_transforming()
	}

	#[tokio::test]
	async fn modifiers_held_from_the_undo_shortcut_do_not_constrain_the_rewound_preview() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let along_the_line = DVec2::new(300., 100.);
		let off_the_line = DVec2::new(300., 200.);
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, along_the_line).await;

		// Ctrl stays held through the undo, as it does when pressing Ctrl+Z
		let key_down = InputPreprocessorMessage::KeyDown {
			key: Key::Control,
			modifier_keys: ModifierKeys::CONTROL,
			key_repeat: false,
			time: None,
		};
		editor.handle_message(key_down).await;
		undo(&mut editor).await;
		assert_anchors(&editor, &[A, B]);

		// Were the still-held Ctrl treated as lock-angle, this anchor would be projected onto the horizontal line through B
		editor.move_mouse(off_the_line.x, off_the_line.y, ModifierKeys::CONTROL, MouseKeys::empty()).await;
		editor.left_mousedown(off_the_line.x, off_the_line.y, ModifierKeys::CONTROL).await;
		editor.left_mouseup(off_the_line.x, off_the_line.y, ModifierKeys::CONTROL).await;
		assert_anchors(&editor, &[A, B, off_the_line]);
	}

	/// Leaves nothing selected, so the Pen starts a path of its own rather than adding to the shape drawn last.
	async fn deselect_all(editor: &mut EditorTestUtils) {
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
	}

	/// The path's anchors in viewport space, in placement order.
	fn anchor_positions(editor: &EditorTestUtils) -> Vec<DVec2> {
		let (layer, vector) = drawn_path(editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);
		vector.anchor_positions().into_iter().map(|position| layer_to_viewport.transform_point2(position)).collect()
	}

	#[tokio::test]
	async fn a_path_drawn_with_fill_unticked_gets_no_fill() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_fill_id;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(300., 300., 400., 400.).await;
		deselect_all(&mut editor).await;
		editor.select_tool(ToolType::Pen).await;
		editor
			.handle_message(PenToolMessage::UpdateOptions {
				options: super::PenOptionsUpdate::FillEnabled(false),
			})
			.await;

		// Clicking without reselecting the tool, since that would sync the options afresh
		for point in [A, DVec2::new(150., 200.), B] {
			editor.move_mouse(point.x, point.y, ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.left_mousedown(point.x, point.y, ModifierKeys::empty()).await;
			editor.left_mouseup(point.x, point.y, ModifierKeys::empty()).await;
		}
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let (layer, _) = drawn_path(&editor).expect("Expected a drawn path");
		assert!(get_fill_id(layer, &editor.active_document().network_interface).is_none(), "the path should have no Fill node");
	}

	async fn set_space_held(editor: &mut EditorTestUtils, held: bool) {
		let (key, modifier_keys, key_repeat) = (Key::Space, ModifierKeys::empty(), false);
		let message = if held {
			InputPreprocessorMessage::KeyDown {
				key,
				modifier_keys,
				key_repeat,
				time: None,
			}
		} else {
			InputPreprocessorMessage::KeyUp {
				key,
				modifier_keys,
				key_repeat,
				time: None,
			}
		};
		editor.handle_message(message).await;
	}

	#[tokio::test]
	async fn an_anchor_placed_near_a_corner_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 200., 300., 400.).await;
		deselect_all(&mut editor).await;

		click_pen(&mut editor, DVec2::new(304., 397.)).await;
		assert_anchors(&editor, &[DVec2::new(300., 400.)]);
	}

	#[tokio::test]
	async fn a_path_starts_where_its_press_was_shown_after_resting_there_wakes_a_nearer_snap() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Snapping is off while drawing so the corner stays six pixels left of the other rectangle's side
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		editor.draw_rect(206., 160., 300., 300.).await;
		editor.draw_rect(100., 100., 200., 200.).await;
		editor.active_document_mut().snapping_state.snapping_enabled = true;
		deselect_all(&mut editor).await;
		editor.select_tool(ToolType::Pen).await;

		// The pointer rests on the side beside the corner, where a press is shown starting on the corner, for long enough to wake it
		let (corner, pointer) = (DVec2::new(200., 200.), DVec2::new(206., 200.));
		editor.handle_message(InputPreprocessorMessage::CurrentTime { timestamp: 1000 }).await;
		editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor
			.handle_message(InputPreprocessorMessage::CurrentTime {
				timestamp: 1000 + WAKE_DWELL_ON_APPROACH,
			})
			.await;
		editor.handle_message(BroadcastMessage::TriggerEvent(EventMessage::AnimationFrame)).await;

		let document_to_viewport = editor.active_document().metadata().document_to_viewport;
		let snap_session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let shown = snap_session.shown_position().map(|position| document_to_viewport.transform_point2(position));
		assert!(shown.is_some_and(|shown| shown.abs_diff_eq(corner, 1e-6)), "the press is shown at {shown:?} rather than on the corner");
		assert!(!snap_session.wants_ticks(), "resting on the corner should have woken it");

		// The woken corner's level line crosses the side right under the pointer, but the path starts where the press was shown
		editor.left_mousedown(pointer.x, pointer.y, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, &[corner]);
	}

	#[tokio::test]
	async fn a_segment_drawn_to_the_side_of_an_ellipse_ends_where_it_touches_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_ellipse(300., 200., 500., 320.).await;
		deselect_all(&mut editor).await;
		let (center, radii) = (DVec2::new(400., 260.), DVec2::new(100., 60.));

		// Where a line from the first anchor would touch a true ellipse, which the drawn one comes within a small fraction of a pixel of
		let start = DVec2::new(60., 40.);
		let toward = (center - start) / radii;
		let angle = toward.to_angle() + (-1. / toward.length()).acos();
		let touch = center + DVec2::from_angle(angle) * radii;

		click_pen(&mut editor, start).await;
		click_pen(&mut editor, touch + DVec2::new(3., -2.)).await;

		let anchors = anchor_positions(&editor);
		let [first, end] = anchors.as_slice() else { panic!("Expected two anchors, found {anchors:?}") };
		assert!(first.distance(start) < 1e-6, "the segment starts at {first}");
		assert!(end.distance(touch) < 0.5, "the segment ends at {end} and not at {touch}");

		// The segment runs square to the way the ellipse faces there, to within a tenth of a degree
		let facing = ((*end - center) / (radii * radii)).normalize();
		assert!((*end - start).normalize().dot(facing).abs() < 2e-3);
	}

	#[tokio::test]
	async fn a_segment_held_to_an_angle_step_still_stops_where_it_meets_an_edge() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(200., 100., 300., 300.).await;
		deselect_all(&mut editor).await;

		// The pointer strays from 30 degrees below level, and the segment keeps to that angle and ends on the rectangle's side
		let start = DVec2::new(50., 150.);
		click_pen(&mut editor, start).await;
		editor.click_tool(ToolType::Pen, MouseKeys::LEFT, DVec2::new(204., 232.), ModifierKeys::SHIFT).await;

		let meeting = DVec2::new(200., start.y + 150. * 30_f64.to_radians().tan());
		assert_anchors(&editor, &[start, meeting]);
	}

	#[tokio::test]
	async fn clicking_near_the_first_anchor_closes_the_path_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		click_pen(&mut editor, A + DVec2::new(3., -2.)).await;
		assert_path_shape(&editor, 3, 3);

		// The last segment runs from C back to A rather than to a new anchor beside it
		let (_, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let anchors: Vec<_> = vector.anchor_points().collect();
		let closing = vector.segment_ids()[2];
		assert_eq!(vector.segment_start_from_id(closing), Some(anchors[2]));
		assert_eq!(vector.segment_end_from_id(closing), Some(anchors[0]));
		assert!(anchor_positions(&editor)[0].distance(A) < 1e-6);
	}

	/// Draws a path from A to B, begins another at D, and brings the pointer to where a click would end it on the first one's last anchor.
	async fn bring_a_second_path_to_the_end_of_the_first(editor: &mut EditorTestUtils) -> DVec2 {
		click_pen(editor, A).await;
		click_pen(editor, B).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		click_pen(editor, D).await;

		let join = B + DVec2::new(3., 2.);
		editor.move_mouse(join.x, join.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		join
	}

	fn assert_the_two_paths_are_joined(editor: &EditorTestUtils) {
		assert_path_shape(editor, 3, 2);

		let anchors = anchor_positions(editor);
		for expected in [A, B, D] {
			assert!(anchors.iter().any(|anchor| anchor.distance(expected) < 1e-6), "no anchor is at {expected} among {anchors:?}");
		}
	}

	#[tokio::test]
	async fn ending_a_path_on_the_end_of_another_joins_the_two() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let join = bring_a_second_path_to_the_end_of_the_first(&mut editor).await;

		editor.left_mousedown(join.x, join.y, ModifierKeys::empty()).await;
		editor.left_mouseup(join.x, join.y, ModifierKeys::empty()).await;
		assert_the_two_paths_are_joined(&editor);
	}

	/// Presses at a position without the graph being evaluated afterward, as when more input arrives before the graph has caught up.
	fn press_without_evaluating(editor: &mut EditorTestUtils, position: DVec2) {
		let editor_mouse_state = pointer_state(position, MouseKeys::LEFT);
		let modifier_keys = ModifierKeys::empty();
		editor.editor.handle_message(InputPreprocessorMessage::PointerDown { editor_mouse_state, modifier_keys });
	}

	fn pointer_state(editor_position: DVec2, mouse_keys: MouseKeys) -> EditorPointerState {
		EditorPointerState {
			editor_position,
			mouse_keys,
			..Default::default()
		}
	}

	#[tokio::test]
	async fn a_new_path_joined_to_another_before_it_is_evaluated_keeps_both_where_they_were_drawn() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let modifier_keys = ModifierKeys::empty();
		for position in [D, B] {
			let editor_mouse_state = pointer_state(position, MouseKeys::empty());
			let earlier = Vec::new();
			editor.dispatch(InputPreprocessorMessage::PointerMove {
				editor_mouse_state,
				modifier_keys,
				earlier,
			});
			press_without_evaluating(&mut editor, position);
			editor.dispatch(InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys });
		}

		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		assert_the_two_paths_are_joined(&editor);
	}

	#[tokio::test]
	async fn a_release_that_comes_before_the_paths_have_merged_still_joins_them() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let join = bring_a_second_path_to_the_end_of_the_first(&mut editor).await;

		press_without_evaluating(&mut editor, join);
		let editor_mouse_state = pointer_state(join, MouseKeys::empty());
		let modifier_keys = ModifierKeys::empty();
		editor.editor.handle_message(InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys });

		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		assert_the_two_paths_are_joined(&editor);
	}

	#[tokio::test]
	async fn a_pointer_that_moves_before_the_paths_have_merged_leaves_the_join_where_it_was_pressed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let join = bring_a_second_path_to_the_end_of_the_first(&mut editor).await;

		press_without_evaluating(&mut editor, join);
		let away = join + DVec2::new(40., 60.);
		let editor_mouse_state = pointer_state(away, MouseKeys::LEFT);
		let modifier_keys = ModifierKeys::empty();
		editor.editor.handle_message(InputPreprocessorMessage::PointerMove {
			editor_mouse_state,
			modifier_keys,
			earlier: Vec::new(),
		});

		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		editor.left_mouseup(away.x, away.y, ModifierKeys::empty()).await;
		assert_the_two_paths_are_joined(&editor);
	}

	/// Where every anchor and handle of the drawn path is in the viewport, in an order that lets two drawings be compared.
	fn manipulator_positions(editor: &EditorTestUtils) -> Vec<DVec2> {
		let (layer, vector) = drawn_path(editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);

		let handles = vector
			.segment_ids()
			.into_iter()
			.flat_map(|segment| [ManipulatorPointId::PrimaryHandle(segment), ManipulatorPointId::EndHandle(segment)])
			.filter_map(|handle| vector.position_of(handle));
		let mut positions: Vec<DVec2> = vector
			.anchor_positions()
			.into_iter()
			.chain(handles)
			.map(|position| layer_to_viewport.transform_point2(position))
			.collect();
		positions.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
		positions
	}

	#[tokio::test]
	async fn a_drag_released_before_the_paths_have_merged_shapes_the_join_as_one_released_after() {
		let away = |join: DVec2| join + DVec2::new(40., 60.);

		// Pressing on the end of the first path, dragging out a handle, and releasing once the paths have merged
		let mut settled = EditorTestUtils::create();
		settled.new_document().await;
		let join = bring_a_second_path_to_the_end_of_the_first(&mut settled).await;
		settled.left_mousedown(join.x, join.y, ModifierKeys::empty()).await;
		settled.move_mouse(away(join).x, away(join).y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		settled.left_mouseup(away(join).x, away(join).y, ModifierKeys::empty()).await;

		// The same drag, all of it arriving before the graph has caught up
		let mut hurried = EditorTestUtils::create();
		hurried.new_document().await;
		let join = bring_a_second_path_to_the_end_of_the_first(&mut hurried).await;
		press_without_evaluating(&mut hurried, join);
		let modifier_keys = ModifierKeys::empty();
		let editor_mouse_state = pointer_state(away(join), MouseKeys::LEFT);
		hurried.editor.handle_message(InputPreprocessorMessage::PointerMove {
			editor_mouse_state,
			modifier_keys,
			earlier: Vec::new(),
		});
		let editor_mouse_state = pointer_state(away(join), MouseKeys::empty());
		hurried.editor.handle_message(InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys });
		hurried.eval_graph_until_finished().await.expect("The graph should evaluate");

		assert_the_two_paths_are_joined(&hurried);
		let (settled, hurried) = (manipulator_positions(&settled), manipulator_positions(&hurried));
		assert!(settled.len() > 3, "the settled drag should have drawn handles, not only the three anchors");
		assert_eq!(settled.len(), hurried.len(), "settled {settled:?}, hurried {hurried:?}");
		assert!(settled.iter().zip(&hurried).all(|(a, b)| a.distance(*b) < 1e-6), "settled {settled:?}, hurried {hurried:?}");
	}

	#[tokio::test]
	async fn escape_before_the_paths_have_merged_leaves_only_the_first_path() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let join = bring_a_second_path_to_the_end_of_the_first(&mut editor).await;

		press_without_evaluating(&mut editor, join);
		let (key, modifier_keys, key_repeat) = (Key::Escape, ModifierKeys::empty(), false);
		editor.editor.handle_message(InputPreprocessorMessage::KeyDown {
			key,
			modifier_keys,
			key_repeat,
			time: None,
		});

		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		editor.left_mouseup(join.x, join.y, ModifierKeys::empty()).await;
		assert_anchors(&editor, &[A, B]);
	}

	/// A pointer or key input to the Pen, which tests give either with the graph keeping up or all before it has evaluated any of them.
	#[derive(Clone, Copy)]
	enum DrawingInput {
		Move(DVec2),
		Press(DVec2),
		Drag(DVec2),
		Release(DVec2),
		KeyDown(Key),
		KeyUp(Key),
	}

	fn click(position: DVec2) -> [DrawingInput; 3] {
		[DrawingInput::Move(position), DrawingInput::Press(position), DrawingInput::Release(position)]
	}

	/// Draws with the Pen in a new document, evaluating the graph after each input if `settled`, or else only once they have all been given.
	async fn draw(inputs: &[DrawingInput], settled: bool) -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Pen).await;

		let mut modifier_keys = ModifierKeys::empty();
		for &input in inputs {
			// Shift stays held for the inputs that follow, since each one reports the modifiers held with it
			match input {
				DrawingInput::KeyDown(Key::Shift) => modifier_keys.insert(ModifierKeys::SHIFT),
				DrawingInput::KeyUp(Key::Shift) => modifier_keys.remove(ModifierKeys::SHIFT),
				_ => {}
			}

			let message = match input {
				DrawingInput::Move(position) => InputPreprocessorMessage::PointerMove {
					editor_mouse_state: pointer_state(position, MouseKeys::empty()),
					modifier_keys,
					earlier: Vec::new(),
				},
				DrawingInput::Press(position) => InputPreprocessorMessage::PointerDown {
					editor_mouse_state: pointer_state(position, MouseKeys::LEFT),
					modifier_keys,
				},
				DrawingInput::Drag(position) => InputPreprocessorMessage::PointerMove {
					editor_mouse_state: pointer_state(position, MouseKeys::LEFT),
					modifier_keys,
					earlier: Vec::new(),
				},
				DrawingInput::Release(position) => InputPreprocessorMessage::PointerUp {
					editor_mouse_state: pointer_state(position, MouseKeys::empty()),
					modifier_keys,
				},
				DrawingInput::KeyDown(key) => InputPreprocessorMessage::KeyDown {
					key,
					modifier_keys,
					key_repeat: false,
					time: None,
				},
				DrawingInput::KeyUp(key) => InputPreprocessorMessage::KeyUp {
					key,
					modifier_keys,
					key_repeat: false,
					time: None,
				},
			};

			if settled {
				editor.handle_message(message).await;
			} else {
				editor.editor.handle_message(message);
			}
		}

		// Input given all at once comes before the graph has evaluated any path it drew
		if !settled {
			let document = editor.active_document();
			let path_identifier = DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER);
			let mut paths = document
				.metadata()
				.all_layers()
				.filter(|&layer| is_layer_fed_by_node_of_name(layer, &document.network_interface, &path_identifier));
			assert!(paths.all(|layer| !document.metadata().is_evaluated(layer)), "The graph evaluated a path before its input ended");
		}

		editor.eval_graph_until_finished().await.expect("The graph should evaluate");
		editor
	}

	/// Asserts two drawings have their anchors and handles in the same places.
	fn assert_same_drawing(settled: &EditorTestUtils, hurried: &EditorTestUtils) {
		let (settled, hurried) = (manipulator_positions(settled), manipulator_positions(hurried));
		assert_eq!(settled.len(), hurried.len(), "settled {settled:?}, hurried {hurried:?}");
		assert!(settled.iter().zip(&hurried).all(|(a, b)| a.distance(*b) < 1e-6), "settled {settled:?}, hurried {hurried:?}");
	}

	#[tokio::test]
	async fn a_press_before_a_new_paths_layer_is_evaluated_places_its_anchor_where_pressed() {
		let inputs = [click(A).as_slice(), &[DrawingInput::Move(B), DrawingInput::Press(B)]].concat();
		let mut settled = draw(&inputs, true).await;
		let mut hurried = draw(&inputs, false).await;

		// The pressed anchor's handles are dragged out once the graph has caught up
		for editor in [&mut settled, &mut hurried] {
			editor.move_mouse(C.x, C.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
			editor.left_mouseup(C.x, C.y, ModifierKeys::empty()).await;
		}

		assert_anchors(&hurried, &[A, B]);
		assert_same_drawing(&settled, &hurried);
	}

	#[tokio::test]
	async fn a_click_before_a_new_paths_layer_is_evaluated_places_its_anchor() {
		let editor = draw(&[click(A), click(B)].concat(), false).await;
		assert_anchors(&editor, &[A, B]);
	}

	#[tokio::test]
	async fn clicking_the_first_anchor_before_a_new_paths_layer_is_evaluated_closes_the_path_on_it() {
		let editor = draw(&[click(A), click(B), click(C), click(A + DVec2::new(3., -2.))].concat(), false).await;
		assert_path_shape(&editor, 3, 3);

		// The last segment runs from C back to A rather than to a new anchor beside it
		let (_, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let anchors: Vec<_> = vector.anchor_points().collect();
		let closing = vector.segment_ids()[2];
		assert_eq!(vector.segment_start_from_id(closing), Some(anchors[2]));
		assert_eq!(vector.segment_end_from_id(closing), Some(anchors[0]));
		assert!(anchor_positions(&editor)[0].distance(A) < 1e-6);
	}

	#[tokio::test]
	async fn esc_before_a_new_paths_layer_is_evaluated_leaves_the_document_as_it_was() {
		let node_count = |editor: &EditorTestUtils| editor.active_document().network_interface.document_network().nodes.len();
		let mut untouched = EditorTestUtils::create();
		untouched.new_document().await;

		let editor = draw(&[click(A).as_slice(), &[DrawingInput::KeyDown(Key::Escape), DrawingInput::KeyUp(Key::Escape)]].concat(), false).await;
		assert!(drawn_path(&editor).is_none(), "Escape should take back the lone anchor and its layer");
		assert_eq!(node_count(&editor), node_count(&untouched), "Escape should leave no nodes behind");
	}

	#[tokio::test]
	async fn enter_before_a_new_paths_layer_is_evaluated_keeps_its_anchor_where_clicked() {
		let editor = draw(&[click(A).as_slice(), &[DrawingInput::KeyDown(Key::Enter), DrawingInput::KeyUp(Key::Enter)]].concat(), false).await;
		assert_anchors(&editor, &[A]);
	}

	#[tokio::test]
	async fn a_point_cloud_shift_clicked_before_its_layer_is_evaluated_gets_each_point_where_clicked() {
		use DrawingInput::*;
		let enter = [KeyDown(Key::Enter), KeyUp(Key::Enter)];
		let shift_click = [KeyDown(Key::Shift), Move(B), Press(B), Release(B), KeyUp(Key::Shift)];
		let editor = draw(&[click(A).as_slice(), &enter, &shift_click, &enter].concat(), false).await;

		assert_path_shape(&editor, 2, 0);
		assert_expected_anchors(&editor, &[A, B]);
	}

	#[tokio::test]
	async fn clicking_a_new_paths_anchor_before_its_layer_is_evaluated_continues_the_path_from_it() {
		let enter = [DrawingInput::KeyDown(Key::Enter), DrawingInput::KeyUp(Key::Enter)];
		let editor = draw(&[click(A).as_slice(), &enter, &click(A), &click(B)].concat(), false).await;
		assert_anchors(&editor, &[A, B]);
	}

	#[tokio::test]
	async fn space_before_a_new_paths_layer_is_evaluated_slides_the_anchor_being_dragged_from() {
		use DrawingInput::*;
		let (handle, slid) = (DVec2::new(160., 130.), DVec2::new(190., 170.));
		let inputs = [Move(A), Press(A), Drag(handle), KeyDown(Key::Space), Drag(handle), Drag(slid), Release(slid), KeyUp(Key::Space)];
		let mut settled = draw(&inputs, true).await;
		let mut hurried = draw(&inputs, false).await;

		// The next anchor puts the slid anchor's handle in the path
		for editor in [&mut settled, &mut hurried] {
			click_pen(editor, D).await;
		}

		assert_anchors(&hurried, &[A + slid - handle, D]);
		assert_same_drawing(&settled, &hurried);
	}

	#[tokio::test]
	async fn g_before_a_new_paths_layer_is_evaluated_grabs_the_handle_where_it_is() {
		use DrawingInput::*;
		let (handle, grip, travel) = (DVec2::new(160., 130.), DVec2::new(500., 150.), DVec2::new(40., 70.));
		let grabbed = [Move(grip), KeyDown(Key::KeyG), KeyUp(Key::KeyG), Move(grip + travel), KeyDown(Key::Enter), KeyUp(Key::Enter)];
		let inputs = [[Move(A), Press(A), Drag(handle), Release(handle)].as_slice(), &grabbed].concat();
		let mut settled = draw(&inputs, true).await;
		let mut hurried = draw(&inputs, false).await;

		// The next segment starts with the moved handle
		for editor in [&mut settled, &mut hurried] {
			click_pen(editor, D).await;
		}

		let (layer, vector) = drawn_path(&hurried).expect("Expected a drawn path");
		let outgoing = vector
			.position_of(ManipulatorPointId::PrimaryHandle(vector.segment_ids()[0]))
			.expect("The segment should have an outgoing handle");
		let outgoing = hurried.active_document().metadata().transform_to_viewport(layer).transform_point2(outgoing);
		assert!(outgoing.distance(handle + travel) < 1e-6, "the handle is at {outgoing} rather than {}", handle + travel);
		assert_same_drawing(&settled, &hurried);
	}

	#[tokio::test]
	async fn tab_before_a_new_paths_layer_is_evaluated_swaps_to_the_handle_where_it_is() {
		use DrawingInput::*;
		let (swapped_from, dragged_to) = (C + DVec2::new(10., 10.), C + DVec2::new(40., -20.));
		let swapped = [Drag(C), KeyDown(Key::Tab), KeyUp(Key::Tab), Drag(swapped_from), Drag(dragged_to), Release(dragged_to)];
		let inputs = [click(A).as_slice(), &[Move(B), Press(B)], &swapped].concat();
		let settled = draw(&inputs, true).await;
		let hurried = draw(&inputs, false).await;

		assert_anchors(&hurried, &[A, B]);
		assert_same_drawing(&settled, &hurried);
	}

	#[tokio::test]
	async fn a_join_from_a_turned_layer_keeps_the_handle_dragged_out_of_the_previous_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		// The second path's layer is turned and stretched once its first anchor is down
		click_pen(&mut editor, D).await;
		let layer = editor.get_selected_layer().await.expect("The second path should be selected");
		let transform = DAffine2::from_scale_angle_translation(DVec2::new(1.5, 0.8), 0.6, DVec2::ZERO);
		let (transform_in, skip_rerender) = (TransformIn::Local, false);
		let turn = GraphOperationMessage::TransformChange {
			layer,
			transform,
			transform_in,
			skip_rerender,
		};
		editor.handle_message(turn).await;

		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layer).expect("The second path should have a vector");
		let first = document.metadata().transform_to_viewport(layer).transform_point2(vector.anchor_positions()[0]);

		// Its next anchor has a handle dragged out of it
		let (anchor, handle) = (DVec2::new(260., 240.), DVec2::new(300., 270.));
		editor.move_mouse(anchor.x, anchor.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(anchor.x, anchor.y, ModifierKeys::empty()).await;
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;

		click_pen(&mut editor, B + DVec2::new(3., 2.)).await;
		assert_path_shape(&editor, 4, 3);

		let anchors = anchor_positions(&editor);
		for expected in [A, B, first, anchor] {
			assert!(anchors.iter().any(|anchor| anchor.distance(expected) < 1e-6), "no anchor is at {expected} among {anchors:?}");
		}

		// The joining segment leaves that anchor toward where its handle was dragged
		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);
		let leaves_the_anchor = |&segment: &SegmentId| {
			let start = vector.segment_start_from_id(segment).and_then(|point| vector.position_from_id(point));
			start.is_some_and(|start| layer_to_viewport.transform_point2(start).distance(anchor) < 1e-6)
		};
		let joining = vector
			.segment_ids()
			.iter()
			.copied()
			.find(|segment| leaves_the_anchor(segment))
			.expect("A segment should leave the anchor");
		let leaving = vector.position_of(ManipulatorPointId::PrimaryHandle(joining)).expect("The joining segment should have a handle");
		let leaving = layer_to_viewport.transform_point2(leaving);
		assert!(leaving.distance(handle) < 1e-6, "the joining segment's handle is at {leaving}");
	}

	/// Finds the point ID whose viewport position is within tolerance of `target`.
	fn get_anchor_near(vector: &VectorGeometry, layer_to_viewport: DAffine2, target: DVec2) -> PointId {
		vector
			.anchors()
			.find(|&(_id, pos)| layer_to_viewport.transform_point2(pos).distance(target) < 1e-6)
			.map(|(id, _pos)| id)
			.unwrap_or_else(|| panic!("No anchor found near {target}"))
	}

	/// Finds the segment that connects two given point IDs (in either direction).
	fn get_segment_between(vector: &VectorGeometry, point_a: PointId, point_b: PointId) -> SegmentId {
		vector
			.segment_ids()
			.into_iter()
			.find(|&segment| {
				let start = vector.segment_start_from_id(segment);
				let end = vector.segment_end_from_id(segment);
				(start == Some(point_a) && end == Some(point_b)) || (start == Some(point_b) && end == Some(point_a))
			})
			.unwrap_or_else(|| panic!("No segment found between the given anchors"))
	}

	/// Finds the handle position on `segment` that corresponds to `point`.
	fn get_handle_at(vector: &VectorGeometry, segment: SegmentId, point: PointId) -> Option<DVec2> {
		if vector.segment_start_from_id(segment) == Some(point) {
			vector.position_of(ManipulatorPointId::PrimaryHandle(segment))
		} else {
			vector.position_of(ManipulatorPointId::EndHandle(segment))
		}
	}

	#[tokio::test]
	async fn an_anchor_moved_with_space_lands_on_a_corner_and_carries_its_handles_along() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(400., 300., 500., 380.).await;
		deselect_all(&mut editor).await;
		click_pen(&mut editor, A).await;

		// The next anchor is pressed and its handle dragged out, which the opposite handle mirrors
		let (anchor, handle) = (DVec2::new(250., 100.), DVec2::new(320., 130.));
		editor.move_mouse(anchor.x, anchor.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(anchor.x, anchor.y, ModifierKeys::empty()).await;
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;

		// Holding Space slides all three until the anchor comes a few pixels from the corner
		set_space_held(&mut editor, true).await;
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		let released = handle + DVec2::new(153., 198.);
		editor.move_mouse(released.x, released.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;
		set_space_held(&mut editor, false).await;

		let corner = DVec2::new(400., 300.);
		assert_anchors(&editor, &[A, corner]);

		// The incoming handle stays opposite the outgoing one, which was dragged out from the anchor before it moved
		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let segment = vector.segment_ids()[0];
		let incoming = vector.position_of(ManipulatorPointId::EndHandle(segment)).expect("The segment should have an incoming handle");
		let incoming = editor.active_document().metadata().transform_to_viewport(layer).transform_point2(incoming);
		assert!(incoming.distance(corner + anchor - handle) < 1e-6, "the incoming handle is at {incoming}");
	}

	#[tokio::test]
	async fn a_handle_grabbed_with_g_follows_the_pointer_when_zoomed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.handle_message(NavigationMessage::CanvasZoomIncrease { center_on_mouse: false }).await;
		let zoom = editor.active_document().metadata().document_to_viewport.matrix2.x_axis.length();
		assert!((zoom - 1.).abs() > 0.1, "the view should be zoomed, not at {zoom}");

		// The second anchor's outgoing handle is dragged out, then grabbed and moved by as much as the pointer
		let (start, anchor, handle) = (DVec2::new(100., 300.), DVec2::new(250., 220.), DVec2::new(330., 230.));
		click_pen(&mut editor, start).await;
		editor.move_mouse(anchor.x, anchor.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(anchor.x, anchor.y, ModifierKeys::empty()).await;
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(handle.x, handle.y, ModifierKeys::empty()).await;

		let (grip, travel) = (DVec2::new(500., 150.), DVec2::new(40., 70.));
		editor.move_mouse(grip.x, grip.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.press(Key::KeyG, ModifierKeys::empty()).await;
		editor.move_mouse(grip.x + travel.x, grip.y + travel.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		// The next segment starts with the moved handle
		click_pen(&mut editor, DVec2::new(450., 400.)).await;
		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let segment = vector.segment_ids()[1];
		let outgoing = vector.position_of(ManipulatorPointId::PrimaryHandle(segment)).expect("The segment should have an outgoing handle");
		let outgoing = editor.active_document().metadata().transform_to_viewport(layer).transform_point2(outgoing);
		assert!(outgoing.distance(handle + travel) < 1e-6, "the handle is at {outgoing} rather than {}", handle + travel);
	}

	/// Presses at a point and drags to another, leaving the button held.
	async fn press_and_drag(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) {
		editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(from.x, from.y, ModifierKeys::empty()).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
	}

	#[tokio::test]
	async fn enter_while_pressing_the_first_anchor_closes_the_path() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		press_and_drag(&mut editor, A, A + DVec2::new(20., 30.)).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		editor.left_mouseup(A.x + 20., A.y + 30., ModifierKeys::empty()).await;
		assert_path_shape(&editor, 3, 3);

		// The drawing has ended, so the next click starts a path of its own
		deselect_all(&mut editor).await;
		click_pen(&mut editor, D + DVec2::new(200., 0.)).await;
		let document = editor.active_document();
		assert_eq!(
			document.metadata().all_layers().filter(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[])).count(),
			2
		);
	}

	async fn turn_off_snapping(editor: &mut EditorTestUtils) {
		editor
			.handle_message(DocumentMessage::SetSnapping {
				closure: Some(|state| &mut state.snapping_enabled),
				snapping_state: false,
			})
			.await;
	}

	#[tokio::test]
	async fn a_path_begun_beside_another_paths_end_starts_on_it_with_snapping_off() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		turn_off_snapping(&mut editor).await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		deselect_all(&mut editor).await;

		// The second path is begun a few pixels from the first one's end
		click_pen(&mut editor, B + DVec2::new(3., 2.)).await;
		click_pen(&mut editor, C).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let document = editor.active_document();
		let starts: Vec<DVec2> = document
			.metadata()
			.all_layers()
			.filter_map(|layer| {
				let vector = document.network_interface.compute_modified_vector(layer)?;
				let start = *vector.anchor_positions().first()?;
				Some(document.metadata().transform_to_viewport(layer).transform_point2(start))
			})
			.collect();
		assert!(
			starts.iter().any(|start| start.distance(B) < 1e-6),
			"The second path should start on B, but the paths start at {starts:?}"
		);
	}

	#[tokio::test]
	async fn a_handle_bumped_while_closing_a_path_snaps_back_onto_its_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		turn_off_snapping(&mut editor).await;

		// The path is closed by a press on its first anchor that slips a few pixels before letting go
		let slipped = A + DVec2::new(3., 2.);
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		press_and_drag(&mut editor, A, slipped).await;
		editor.left_mouseup(slipped.x, slipped.y, ModifierKeys::empty()).await;

		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let to_viewport = editor.active_document().metadata().transform_to_viewport(layer);
		let anchor = vector
			.anchor_points()
			.find(|&point| vector.position_from_id(point).is_some_and(|position| to_viewport.transform_point2(position).distance(A) < 1e-6))
			.expect("Expected the first anchor to stay put");
		let handles: Vec<DVec2> = vector
			.all_connected(anchor)
			.filter_map(|handle| vector.position_of(handle.to_manipulator_point()))
			.map(|handle| to_viewport.transform_point2(handle) - A)
			.collect();
		assert!(
			handles.iter().all(|handle| handle.length() < 1e-6),
			"The slip should have left the handles retracted, but they reach out to {handles:?}"
		);
	}

	#[tokio::test]
	async fn extending_backwards_keeps_the_curve_handles_at_their_anchors() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		click_pen(&mut editor, A).await;
		let handle = D + DVec2::new(30., 10.);
		editor.drag_path(&[D, handle], ModifierKeys::empty()).await;
		click_pen(&mut editor, B).await;
		let (layer, vector) = drawn_path(&editor).unwrap();
		let transform = editor.active_document().metadata().transform_to_viewport(layer);
		let d = get_anchor_near(&vector, transform, D);
		let da = get_segment_between(&vector, d, get_anchor_near(&vector, transform, A));
		let incoming = get_handle_at(&vector, da, d).unwrap();
		assert!(transform.transform_point2(incoming).distance(2. * D - handle) < 1e-4);
		assert!(vector.smooth_pair_containing(HandleId::primary(da)).is_some());
		assert!(vector.oriented_contours()[0].closed);
	}

	#[tokio::test]
	async fn extending_a_retraced_edge_keeps_one_stroke() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		for point in [(A + B) / 2., B, B, C] {
			click_pen(&mut editor, point).await;
		}
		let (_, vector) = drawn_path(&editor).unwrap();
		assert_eq!(vector.oriented_contours().len(), 1);
	}

	#[tokio::test]
	async fn extending_a_flat_rectangle_keeps_one_stroke() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(A.x, A.y, B.x, B.y).await;
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, D).await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		let vector = editor.active_document().network_interface.compute_modified_vector(layer).unwrap();
		assert_eq!(vector.oriented_contours().len(), 1);
		assert_eq!(vector.oriented_contours()[0].segments.len(), 2);
	}

	#[tokio::test]
	async fn resuming_from_either_endpoint_closes_one_stroke() {
		for (initial, resumed) in [(&[A, B, C, D][..], &[A, D][..]), (&[A, B, C, D], &[D, A]), (&[A, B], &[A, D, C, B]), (&[A, B, C], &[A, C])] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			for &point in initial {
				click_pen(&mut editor, point).await;
			}
			editor.press(Key::Enter, ModifierKeys::empty()).await;
			for &point in resumed {
				click_pen(&mut editor, point).await;
			}
			let (_, vector) = drawn_path(&editor).unwrap();
			let contours = vector.oriented_contours();
			assert_eq!(contours.len(), 1, "{resumed:?}");
			assert!(contours[0].closed);
			assert_eq!(contours[0].segments.len(), initial.len() + resumed.len() - 2);
		}
	}

	#[tokio::test]
	async fn enter_while_closing_an_extended_path_keeps_every_anchor() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		// Starting on the open end extends the selected path, which Enter then closes on its other end
		click_pen(&mut editor, C).await;
		press_and_drag(&mut editor, A, A + DVec2::new(20., 30.)).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		editor.left_mouseup(A.x + 20., A.y + 30., ModifierKeys::empty()).await;
		assert_path_shape(&editor, 3, 3);
	}

	#[tokio::test]
	async fn escape_during_a_closing_drag_cancels_only_the_closing_segment() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		press_and_drag(&mut editor, A, A + DVec2::new(20., 30.)).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(A.x + 20., A.y + 30., ModifierKeys::empty()).await;
		assert_anchors(&editor, &[A, B, C]);

		// Drawing goes on from C, and undo still rewinds through every anchor placed before the canceled segment
		click_pen(&mut editor, D).await;
		assert_anchors(&editor, &[A, B, C, D]);
		undo(&mut editor).await;
		assert_anchors(&editor, &[A, B, C]);
		click_pen(&mut editor, D + DVec2::new(50., 0.)).await;
		assert_anchors(&editor, &[A, B, C, D + DVec2::new(50., 0.)]);
	}

	#[tokio::test]
	async fn escape_during_a_bend_of_the_previous_anchor_cancels_only_the_bend() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		press_and_drag(&mut editor, B, B + DVec2::new(60., 40.)).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(B.x + 60., B.y + 40., ModifierKeys::empty()).await;

		// Drawing goes on from B, with its outgoing handle where the canceled bend left it
		click_pen(&mut editor, C).await;
		assert_anchors(&editor, &[A, B, C]);
		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let segment = vector.segment_ids()[1];
		let outgoing = vector
			.position_of(ManipulatorPointId::PrimaryHandle(segment))
			.map(|handle| editor.active_document().metadata().transform_to_viewport(layer).transform_point2(handle));
		assert!(outgoing.is_none_or(|outgoing| outgoing.distance(B) < 1e-6), "B's outgoing handle is at {outgoing:?}");
	}

	#[tokio::test]
	async fn closing_right_after_a_smooth_anchor_keeps_its_handles_smooth() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		press_and_drag(&mut editor, C, C + DVec2::new(40., 0.)).await;
		editor.left_mouseup(C.x + 40., C.y, ModifierKeys::empty()).await;
		click_pen(&mut editor, A).await;
		assert_path_shape(&editor, 3, 3);

		// C's incoming handle ends the segment from B, and its outgoing handle starts the closing segment
		let (_, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let [_, into_c, closing] = vector.segment_ids()[..] else { panic!("Expected three segments") };
		let pair = [HandleId::end(into_c), HandleId::primary(closing)];
		let smooth_pairs = vector.smooth_pairs();
		assert!(
			smooth_pairs.iter().any(|handles| *handles == pair || *handles == [pair[1], pair[0]]),
			"C's handles aren't smooth: {smooth_pairs:?}"
		);
	}

	#[tokio::test]
	async fn clicked_anchors_are_sharp_rather_than_smooth() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// B is clicked, leaving it sharp, and C is dragged out smooth before the path closes on A with a click
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		press_and_drag(&mut editor, C, C + DVec2::new(40., 0.)).await;
		editor.left_mouseup(C.x + 40., C.y, ModifierKeys::empty()).await;
		click_pen(&mut editor, D).await;
		click_pen(&mut editor, A).await;
		assert_path_shape(&editor, 4, 4);

		// Only C's pair of handles is smooth
		let (_, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let [_, into_c, out_of_c, _] = vector.segment_ids()[..] else { panic!("Expected four segments") };
		let pair = [HandleId::end(into_c), HandleId::primary(out_of_c)];
		let smooth_pairs = vector.smooth_pairs();
		assert_eq!(smooth_pairs.len(), 1, "Only C should be smooth, but the smooth pairs are {smooth_pairs:?}");
		assert!(smooth_pairs[0] == pair || smooth_pairs[0] == [pair[1], pair[0]], "C's handles aren't smooth: {smooth_pairs:?}");
	}

	#[tokio::test]
	async fn tapping_alt_while_pulling_out_handles_breaks_them() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// C's handles are pulled out, then Alt is tapped with the pointer at rest before the drag swings away
		let swung = C + DVec2::new(40., 30.);
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		press_and_drag(&mut editor, C, C + DVec2::new(40., 0.)).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		editor.move_mouse(swung.x, swung.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(swung.x, swung.y, ModifierKeys::empty()).await;
		click_pen(&mut editor, D).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let (_, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let smooth_pairs = vector.smooth_pairs();
		assert!(smooth_pairs.is_empty(), "Tapping Alt should have left C sharp, but the smooth pairs are {smooth_pairs:?}");
	}

	/// The handles reaching out from the drawn path's anchor at a viewport position, relative to it in viewport space.
	fn handles_of_anchor_at(editor: &EditorTestUtils, position: DVec2) -> Vec<DVec2> {
		let (layer, vector) = drawn_path(editor).expect("Expected a drawn path");
		let to_viewport = editor.active_document().metadata().transform_to_viewport(layer);
		let anchor = vector
			.anchor_points()
			.find(|&point| vector.position_from_id(point).is_some_and(|anchor| to_viewport.transform_point2(anchor).distance(position) < 1e-6))
			.expect("Expected an anchor at the position");

		vector
			.all_connected(anchor)
			.filter_map(|handle| vector.position_of(handle.to_manipulator_point()))
			.map(|handle| to_viewport.transform_point2(handle) - position)
			.collect()
	}

	fn assert_handles_of_anchor_at(editor: &EditorTestUtils, position: DVec2, expected: [DVec2; 2]) {
		let handles = handles_of_anchor_at(editor, position);
		let found = |handle: DVec2| handles.iter().any(|found| found.distance(handle) < 1e-6);
		assert!(expected.into_iter().all(found), "Expected the handles {expected:?}, but found {handles:?}");
	}

	async fn tap_alt(editor: &mut EditorTestUtils) {
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn tapping_alt_again_while_pulling_out_handles_makes_them_symmetric_again() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// C's handles are broken, the dragged one swings away, and then they're put back together
		let swung = C + DVec2::new(60., 30.);
		let released = C + DVec2::new(50., 20.);
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		press_and_drag(&mut editor, C, C + DVec2::new(40., 0.)).await;
		tap_alt(&mut editor).await;
		editor.move_mouse(swung.x, swung.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		tap_alt(&mut editor).await;
		editor.move_mouse(released.x, released.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;
		click_pen(&mut editor, D).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		assert_handles_of_anchor_at(&editor, C, [DVec2::new(50., 20.), DVec2::new(-50., -20.)]);
	}

	#[tokio::test]
	async fn holding_alt_on_broken_handles_mirrors_them_until_let_go() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// C's handles are broken with the incoming one left 40 px back, then Alt is held through a swing and let go
		let swung = C + DVec2::new(60., 30.);
		let released = C + DVec2::new(50., 20.);
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		press_and_drag(&mut editor, C, C + DVec2::new(40., 0.)).await;
		tap_alt(&mut editor).await;
		editor.key_down(Key::Alt, ModifierKeys::ALT).await;
		editor.move_mouse(swung.x, swung.y, ModifierKeys::ALT, MouseKeys::LEFT).await;
		editor.key_up(Key::Alt, ModifierKeys::empty()).await;
		editor.move_mouse(released.x, released.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(released.x, released.y, ModifierKeys::empty()).await;
		click_pen(&mut editor, D).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		assert_handles_of_anchor_at(&editor, C, [DVec2::new(50., 20.), DVec2::new(-40., 0.)]);
	}

	#[tokio::test]
	async fn a_path_inside_a_selected_group_is_extended_and_closed_in_place() {
		use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;
		let (path, _) = drawn_path(&editor).expect("Expected a drawn path");
		let group = path.parent(editor.active_document().metadata());

		// With the group selected, pressing the path's last anchor extends it, and pressing its first closes it
		click_pen(&mut editor, C).await;
		click_pen(&mut editor, A).await;
		assert_path_shape(&editor, 3, 3);
		let (closed, _) = drawn_path(&editor).expect("Expected a drawn path");
		assert_eq!(closed, path, "the path should be extended rather than merged into a new layer");
		assert_eq!(closed.parent(editor.active_document().metadata()), group, "the path should stay in its group");
	}

	#[tokio::test]
	async fn drawing_from_a_segment_with_two_paths_selected_continues_that_path() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Two straight paths, the second drawn last, then both selected
		let mut layers = Vec::new();
		for offset in [DVec2::ZERO, DVec2::new(0., 300.)] {
			editor.handle_message(DocumentMessage::DeselectAllLayers).await;
			click_pen(&mut editor, A + offset).await;
			click_pen(&mut editor, B + offset).await;
			editor.press(Key::Enter, ModifierKeys::empty()).await;
			layers.push(editor.get_selected_layer().await.expect("the drawn path should be selected"));
		}
		let nodes = layers.iter().map(|layer| layer.to_node()).collect();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

		// Pressing the first path's segment starts drawing from a point inserted there, and the next press extends it
		let on_segment = (A + B) / 2.;
		let next = on_segment + DVec2::new(0., 80.);
		click_pen(&mut editor, on_segment).await;
		click_pen(&mut editor, next).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		let document = editor.active_document();
		let vector = document.network_interface.compute_modified_vector(layers[0]).expect("the first path should have a vector");
		let to_viewport = document.metadata().transform_to_viewport(layers[0]);
		let joined = vector.segment_iter().any(|(_, _, start, end)| {
			let [start, end] = [start, end].map(|point| vector.position_from_id(point).map(|position| to_viewport.transform_point2(position)));
			let near = |position: Option<DVec2>, target: DVec2| position.is_some_and(|position| position.distance(target) < 1e-6);
			(near(start, on_segment) && near(end, next)) || (near(start, next) && near(end, on_segment))
		});
		assert!(joined, "the first path should have a segment from the inserted point to the next anchor");
	}

	#[tokio::test]
	async fn space_held_mid_drag_moves_the_anchor_from_where_it_was_pressed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;

		// Pressing the second anchor and dragging out its handle, then holding Space and moving on
		editor.move_mouse(B.x, B.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(B.x, B.y, ModifierKeys::empty()).await;
		let handle = B + DVec2::new(60., 0.);
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.key_down(Key::Space, ModifierKeys::empty()).await;
		let travel = DVec2::new(0., 50.);
		editor.move_mouse(handle.x + travel.x, handle.y + travel.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.key_up(Key::Space, ModifierKeys::empty()).await;
		editor.left_mouseup(handle.x + travel.x, handle.y + travel.y, ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;

		assert_anchors(&editor, &[A, B + travel]);
	}

	#[tokio::test]
	async fn the_transform_sits_before_the_fill_and_stroke_so_resizing_keeps_the_stroke_weight() {
		use crate::messages::portfolio::document::utility_types::network_interface::FlowType;
		use graph_craft::ProtoNodeIdentifier;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		click_pen(&mut editor, A).await;
		click_pen(&mut editor, B).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;

		let (layer, _) = drawn_path(&editor).expect("Expected a drawn path");
		let network_interface = &editor.active_document().network_interface;
		let chain = network_interface
			.upstream_flow_back_from_nodes(vec![layer.to_node()], &[], FlowType::HorizontalFlow)
			.filter_map(|node_id| network_interface.reference(&node_id, &[]))
			.collect::<Vec<_>>();
		let position = |identifier: ProtoNodeIdentifier| chain.iter().position(|reference| *reference == DefinitionIdentifier::ProtoNode(identifier.clone()));

		let transform = position(graphene_std::transform_nodes::transform::IDENTIFIER).expect("The path should have a Transform node");
		let fill = position(graphene_std::vector_nodes::fill::IDENTIFIER).expect("The path should have a Fill node");
		let stroke = position(graphene_std::vector_nodes::stroke::IDENTIFIER).expect("The path should have a Stroke node");
		assert!(transform > fill && transform > stroke, "the Transform should be upstream of the Fill and Stroke in {chain:?}");
	}

	#[tokio::test]
	async fn extending_from_anchor_with_multiple_segments_does_not_create_smooth_handle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// 1. Draw a path through A, B, and C with curved handles dragged out at B
		click_pen(&mut editor, A).await;
		let handle = B + DVec2::new(50., 0.);
		editor.drag_path(&[B, handle], ModifierKeys::empty()).await;
		click_pen(&mut editor, C).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		assert_path_shape(&editor, 3, 2);

		// 2. Extend from anchor B to D by clicking on B and then D (without dragging)
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, D).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		assert_path_shape(&editor, 4, 3);

		// 3. Verify the new branch leaving B does not create a smooth handle
		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);

		let b_id = get_anchor_near(&vector, layer_to_viewport, B);
		let d_id = get_anchor_near(&vector, layer_to_viewport, D);
		let bd_segment = get_segment_between(&vector, b_id, d_id);

		if let Some(handle_pos) = get_handle_at(&vector, bd_segment, b_id) {
			let handle_pos = layer_to_viewport.transform_point2(handle_pos);
			assert!(handle_pos.distance(B) < 1e-4, "Handle at B for the new segment should remain at the anchor");
		}
	}

	#[tokio::test]
	async fn extending_from_anchor_with_single_segment_uses_smooth_handle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// 1. Draw a single segment A→B with a curved handle dragged out at B
		click_pen(&mut editor, A).await;
		let handle = B + DVec2::new(50., 0.);
		editor.drag_path(&[B, handle], ModifierKeys::empty()).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		assert_path_shape(&editor, 2, 1);

		// 2. Extend from B to C by clicking B then C (only one segment is attached to B)
		click_pen(&mut editor, B).await;
		click_pen(&mut editor, C).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		assert_path_shape(&editor, 3, 2);

		// 3. Verify the new segment leaving B carries a smooth handle
		let (layer, vector) = drawn_path(&editor).expect("Expected a drawn path");
		let layer_to_viewport = editor.active_document().metadata().transform_to_viewport(layer);

		let b_id = get_anchor_near(&vector, layer_to_viewport, B);
		let c_id = get_anchor_near(&vector, layer_to_viewport, C);
		let bc_segment = get_segment_between(&vector, b_id, c_id);

		let a_id = get_anchor_near(&vector, layer_to_viewport, A);
		let ab_segment = get_segment_between(&vector, a_id, b_id);
		let existing_handle_at_b = get_handle_at(&vector, ab_segment, b_id).expect("Segment AB should have a handle at B");
		let existing_handle_pos = layer_to_viewport.transform_point2(existing_handle_at_b);

		let new_handle_at_b = get_handle_at(&vector, bc_segment, b_id).expect("The new segment should have a handle at B");
		let new_handle_pos = layer_to_viewport.transform_point2(new_handle_at_b);

		// When only one segment is connected, the handle should not collapse to the
		// anchor, and must be smooth with the existing handle at B.
		assert!(
			new_handle_pos.distance(B) > 1e-4,
			"Handle at B should not collapse to the anchor when only one segment is connected (got {new_handle_pos})"
		);
		assert!(
			is_almost_smooth(B, existing_handle_pos, new_handle_pos),
			"New handle should be smooth with the existing handle at B (existing: {existing_handle_pos}, new: {new_handle_pos})"
		);
	}
}
