//! The gesture under way in the Select tool, from the press that begins it until it's released or canceled.

use super::area_selection::AreaSelection;
use super::choosing::{LastClick, choose_deepest, choose_shallowest};
use super::layer_drag::{Click, LayerDrag};
use super::pointer_target::PointerTarget;
use super::{NestedSelectionBehavior, SelectToolMessage, SelectToolPointerKeys};
use crate::messages::portfolio::document::overlays::utility_types::OverlaysType;
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::gizmos::gizmo_manager::GizmoManager;
use crate::messages::tool::common_functionality::pivot::{PivotGizmo, PivotGizmoType};
use crate::messages::tool::common_functionality::snap_session::{Moving, PointOptions, SnapView, snapping_hints};
use crate::messages::tool::common_functionality::transformation_cage::{CageDrag, CageDragKeys};
use crate::messages::tool::tool_messages::tool_prelude::*;

/// Held while skewing with the transform cage, lets the edge go across itself as well as along it.
const FREE_SKEW_KEY: Key = Key::Control;

/// The gesture under way, with everything it needs, which all goes when it ends.
#[allow(clippy::large_enum_variant)]
pub(super) enum Press {
	/// Drags a handle that changes a parameter of a shape, or moves an end of a line, which the gizmo manager holds.
	Gizmo {
		line_end: bool,
	},
	Pivot(PivotDrag),
	/// Resizes, skews, or turns the selected layers.
	Cage(CageDrag),
	Layers(LayerDrag),
	/// Draws a box or lasso.
	Area(AreaSelection),
}

/// The keys held at a press, which decide what it begins.
#[derive(Clone, Copy, Debug)]
pub(super) struct PressKeys {
	pub extend: bool,
	pub subtract: bool,
	pub deepest: bool,
	pub lasso: bool,
}

impl Press {
	/// Takes hold of what's under the pointer.
	pub fn begin(
		target: PointerTarget,
		keys: PressKeys,
		nesting: NestedSelectionBehavior,
		gizmo_manager: &mut GizmoManager,
		context: &mut ToolActionMessageContext,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let ToolActionMessageContext {
			document,
			document_id,
			input,
			snap_session,
			pivot_gizmo,
			..
		} = context;
		let view = SnapView::new(document, *document_id, input);
		let selected_nodes = document.network_interface.selected_nodes();
		let mut selected: Vec<_> = selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface).collect();

		let unselected = match target {
			PointerTarget::Gizmo => {
				gizmo_manager.begin_drag(view);
				let held_line = gizmo_manager.held_line();
				let moving = Moving {
					layers: held_line.into_iter().collect(),
					..Default::default()
				};
				snap_session.begin_gesture(view, moving);
				responses.add(DocumentMessage::StartTransaction);
				responses.add(OverlaysMessage::Draw);
				return Self::Gizmo { line_end: held_line.is_some() };
			}
			PointerTarget::Pivot => {
				responses.add(DocumentMessage::StartTransaction);
				return Self::Pivot(PivotDrag::begin(context));
			}
			PointerTarget::Cage(cage, grab) => {
				responses.add(DocumentMessage::StartTransaction);
				let (center, frames) = (pivot_gizmo.position_in_document(document), pivot_gizmo.individual_frames(document));
				return Self::Cage(CageDrag::begin(grab, &cage, &selected, center, frames, view, snap_session));
			}
			PointerTarget::Selected { pin, on_artwork, beneath } => {
				let click = beneath.map_or(Click::Choose { on_artwork, keys, nesting }, Click::DrillThrough);
				return Self::Layers(LayerDrag::begin(selected, pin, click, context, responses));
			}
			PointerTarget::Unselected(layer) => Some(layer),
			PointerTarget::Open => None,
		};

		// A press beside what's selected deselects it, unless it's to be added to or taken from
		if !keys.extend && !keys.subtract {
			responses.add(DocumentMessage::DeselectAllLayers);
			put_back_pivot(pivot_gizmo, responses);
			selected.clear();
		}
		let Some(clicked) = unselected else {
			return Self::Area(AreaSelection::begin(selected, keys, nesting, context));
		};
		if nesting == NestedSelectionBehavior::Shallowest && !keys.deepest {
			choose_shallowest(clicked, &mut selected, false, keys.extend, document, responses);
		} else {
			choose_deepest(clicked, &mut selected, false, responses);
		}
		Self::Layers(LayerDrag::begin(selected, None, Click::Selected, context, responses))
	}

	/// Follows the pointer. Gives what goes on, if it isn't over.
	pub fn moved(
		mut self,
		keys: SelectToolPointerKeys,
		gizmo_manager: &mut GizmoManager,
		auto_panning: &mut AutoPanning,
		context: &mut ToolActionMessageContext,
		responses: &mut VecDeque<Message>,
	) -> Option<Self> {
		let held = |key: Key| context.input.keyboard.key(key);

		// Letting go of its key finishes a polygonal lasso
		if let Self::Area(area) = &mut self
			&& area.is_polygonal()
			&& !held(Key::Control)
		{
			return self.finished(context, responses);
		}

		match &mut self {
			Self::Layers(drag) => drag.moved(&keys, context, responses),
			Self::Area(area) => area.moved(context, responses),
			Self::Pivot(drag) => drag.moved(context, responses),
			Self::Gizmo { .. } => {
				let view = SnapView::new(context.document, context.document_id, context.input);
				gizmo_manager.drag(view, context.snap_session, responses);
				responses.add(OverlaysMessage::Draw);
			}
			Self::Cage(drag) => {
				let keys = CageDragKeys {
					about_center: held(keys.center),
					constrain: held(keys.axis_align),
					free_skew: held(FREE_SKEW_KEY),
				};
				let view = SnapView::new(context.document, context.document_id, context.input);
				drag.moved(keys, view, context.snap_session, responses);
			}
		}

		if self.pans() {
			auto_panning.setup_by_mouse_position(context.input, context.viewport, &panning_messages(keys), responses);
		}
		Some(self)
	}

	/// Whether the view pans for as long as the pointer is past its edge.
	pub fn pans(&self) -> bool {
		match self {
			Self::Layers(_) | Self::Pivot(_) => true,
			Self::Cage(drag) => drag.is_resize(),
			Self::Area(area) => !area.is_polygonal(),
			&Self::Gizmo { line_end } => line_end,
		}
	}

	/// Carries out what the press did, given whether the key for taking layers out of the selection is held. Gives what goes on, if it isn't over.
	pub fn released(
		self,
		subtract: bool,
		gizmo_manager: &mut GizmoManager,
		last_click: &mut Option<LastClick>,
		context: &mut ToolActionMessageContext,
		responses: &mut VecDeque<Message>,
	) -> Option<Self> {
		match self {
			Self::Gizmo { .. } => {
				let is_unchanged = gizmo_manager.is_unchanged(context.document);
				gizmo_manager.release();
				responses.add(if is_unchanged { DocumentMessage::AbortTransaction } else { DocumentMessage::EndTransaction });
			}
			Self::Pivot(drag) => drag.released(context, responses),
			Self::Cage(drag) => {
				let view = SnapView::new(context.document, context.document_id, context.input);
				end_transaction(drag.is_held_still(view), drag.name_action(), responses);
			}
			Self::Layers(drag) => *last_click = drag.released(subtract, context, responses),
			Self::Area(area) => return area.released(subtract, context, responses).map(Self::Area),
		}
		None
	}

	/// Leaves what it holds of layers that have been deselected, hidden, or locked as it is, even if they're selected again later in the drag.
	/// Dragged layers are gone through as the pointer moves instead, since swapping copies in and out changes what's selected.
	pub fn let_go_of_deselected(&mut self, gizmo_manager: &mut GizmoManager, document: &DocumentMessageHandler) {
		match self {
			Self::Gizmo { .. } => gizmo_manager.let_go_of_deselected(document),
			Self::Cage(drag) => drag.let_go_of_deselected(document),
			Self::Pivot(_) | Self::Layers(_) | Self::Area(_) => {}
		}
	}

	/// Finishes a polygonal lasso, which leaves any other press to go on.
	pub fn finished(self, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) -> Option<Self> {
		match self {
			Self::Area(area) if area.is_polygonal() => {
				area.select(context.input.keyboard.key(Key::Alt), context, responses);
				None
			}
			press => Some(press),
		}
	}

	/// Leaves everything where it is for a command given partway through it. A press that has yet to become a drag isn't a click.
	pub fn finished_partway(self, gizmo_manager: &mut GizmoManager, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		match self {
			Self::Layers(drag) => drag.finished(context.pivot_gizmo, responses),
			press => _ = press.released(false, gizmo_manager, &mut None, context, responses),
		}
	}

	/// Puts everything back as it was before the press.
	pub fn canceled(self, gizmo_manager: &mut GizmoManager, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		// A box or lasso has no step of history under way
		if !matches!(self, Self::Area(_)) {
			responses.add(DocumentMessage::AbortTransaction);
		}
		responses.add(OverlaysMessage::Draw);

		match self {
			Self::Gizmo { .. } => gizmo_manager.release(),
			// The pivot lives in the tool rather than the document, so aborting the transaction doesn't put it back
			Self::Pivot(_) => context.pivot_gizmo.cancel_drag(),
			Self::Layers(_) => context.pivot_gizmo.pivot.carried = None,
			Self::Cage(_) | Self::Area(_) => {}
		}
	}

	/// Whether it began a snapping gesture, which ends with it.
	pub fn snaps(&self) -> bool {
		!matches!(self, Self::Area(_))
	}

	/// The cursor, or `None` to leave the one shown.
	pub fn cursor(&self) -> Option<MouseCursorIcon> {
		match self {
			Self::Pivot(_) => Some(MouseCursorIcon::SelectLayers),
			Self::Cage(drag) => drag.cursor(),
			Self::Gizmo { .. } | Self::Layers(_) | Self::Area(_) => None,
		}
	}

	/// What the keys and mouse do during the press, or `None` to leave the hints shown until it's a drag.
	pub fn hints(&self, document: &DocumentMessageHandler) -> Option<HintData> {
		let groups = match self {
			Self::Gizmo { line_end: true } => vec![
				HintGroup(vec![
					HintInfo::keys([Key::Shift], "15° Increments"),
					HintInfo::keys([Key::Alt], "From Center"),
					HintInfo::keys([Key::Control], "Lock Angle"),
				]),
				snapping_hints(document),
			],
			Self::Gizmo { line_end: false } | Self::Pivot(_) => vec![snapping_hints(document)],
			Self::Cage(drag) => vec![drag.hints(), snapping_hints(document)],
			Self::Layers(drag) => drag.hints(document)?,
			Self::Area(area) => area.hints()?,
		};
		let cancel = HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]);
		Some(HintData([cancel].into_iter().chain(groups).collect()))
	}
}

/// Drags the pivot by its crosshair.
pub(super) struct PivotDrag {
	/// Where the pointer took hold, in document space.
	grip: DVec2,
	/// Where the pivot is from the pointer, in the viewport.
	grab_offset: DVec2,
}

impl PivotDrag {
	fn begin(context: &mut ToolActionMessageContext) -> Self {
		let ToolActionMessageContext {
			document,
			document_id,
			input,
			snap_session,
			pivot_gizmo,
			..
		} = context;
		let pointer = input.mouse.position;
		let grab_offset = document.metadata().document_to_viewport.transform_point2(pivot_gizmo.position_in_document(document)) - pointer;
		pivot_gizmo.begin_drag();

		// The pivot snaps to the selected layers too, since they stay put while it moves
		snap_session.begin_gesture(SnapView::new(document, *document_id, input), Moving::default());

		let grip = document.metadata().document_to_viewport.inverse().transform_point2(pointer);
		Self { grip, grab_offset }
	}

	/// Whether the pointer is just where it took hold.
	fn is_held_still(&self, context: &ToolActionMessageContext) -> bool {
		context.document.metadata().document_to_viewport.inverse().transform_point2(context.input.mouse.position) == self.grip
	}

	fn moved(&self, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		// A pivot at an origin or the average of them becomes a custom one once it's dragged away
		if !self.is_held_still(context) {
			context.pivot_gizmo.state.gizmo_type = PivotGizmoType::Pivot;
		}

		let ToolActionMessageContext {
			document,
			document_id,
			input,
			snap_session,
			pivot_gizmo,
			..
		} = context;
		let position = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position + self.grab_offset);
		let snapped = snap_session.snap_point(SnapView::new(document, *document_id, input), position, PointOptions::default());
		pivot_gizmo.pivot.place(snapped, document);

		responses.add(OverlaysMessage::Draw);
	}

	fn released(self, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		let name = DocumentMessage::NameInteraction { action: "Moved the Pivot".into() };
		let held_still = self.is_held_still(context);
		end_transaction(held_still, name, responses);
		if held_still {
			context.pivot_gizmo.cancel_drag();
			return;
		}
		context.pivot_gizmo.end_drag();

		// One that was only marked for being shared has become a custom one, which stays where it was put in sight
		if context.pivot_gizmo.state.is_pivot() && !context.document.overlays_visibility_settings.pivot {
			let (visible, overlays_type) = (true, Some(OverlaysType::Pivot));
			responses.add(DocumentMessage::SetOverlaysVisibility { visible, overlays_type });
		}
	}
}

/// Ends the step of history that a drag began, which is taken back if the pointer was let go where it took hold.
fn end_transaction(held_still: bool, name: DocumentMessage, responses: &mut VecDeque<Message>) {
	if held_still {
		responses.add(DocumentMessage::AbortTransaction);
	} else {
		responses.add(name);
		responses.add(DocumentMessage::EndTransaction);
	}
}

/// Puts a pivot that isn't pinned back at its reference point, for when another layer is selected.
pub(super) fn put_back_pivot(pivot_gizmo: &PivotGizmo, responses: &mut VecDeque<Message>) {
	if !pivot_gizmo.pivot.pinned {
		let position = pivot_gizmo.pivot.last_reference_point;
		responses.add(SelectToolMessage::SetPivot { position });
	}
}

/// The messages that pan the view for as long as the pointer is past its edge.
pub(super) fn panning_messages(modifier_keys: SelectToolPointerKeys) -> [Message; 2] {
	let pans = SelectToolMessage::PointerOutsideViewport { modifier_keys: modifier_keys.clone() };
	[pans.into(), SelectToolMessage::PointerMove { modifier_keys }.into()]
}
