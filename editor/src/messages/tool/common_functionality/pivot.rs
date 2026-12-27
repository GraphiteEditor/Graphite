//! Handler for the pivot overlay visible on the selected layer(s) whilst using the Select tool which controls the center of rotation/scale.

use super::layer_origin::{self, FollowedOrigin};
use crate::consts::{PIVOT_CROSSHAIR_LENGTH_OVERLAPPING, PIVOT_DIAMETER};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::transformation_cage::CageGeometry;
use crate::messages::tool::tool_messages::select_tool::SelectOptionsUpdate;
use crate::messages::tool::tool_messages::tool_prelude::*;
use glam::DVec2;
use graphene_std::transform::ReferencePoint;
use std::fmt;

pub fn pin_pivot_widget(active: bool, enabled: bool) -> WidgetInstance {
	IconButton::new(if active { "PinActive" } else { "PinInactive" }, 24)
		.tooltip_label(if active { "Unpin Custom Pivot" } else { "Pin Custom Pivot" })
		.tooltip_description("Unless pinned, the pivot will return to its prior reference point when a new selection is made.")
		.disabled(!enabled)
		.on_update(|_| {
			SelectToolMessage::SelectOptions {
				options: SelectOptionsUpdate::TogglePivotPinned,
			}
			.into()
		})
		.widget_instance()
}

pub fn pivot_reference_point_widget(disabled: bool, reference_point: ReferencePoint) -> WidgetInstance {
	ReferencePointInput::new(reference_point)
		.tooltip_label("Custom Pivot Reference Point")
		.tooltip_description("Places the pivot at a corner, edge, or center of the selection bounds, unless it is dragged elsewhere.")
		.disabled(disabled)
		.on_update(|pivot_input: &ReferencePointInput| SelectToolMessage::SetPivot { position: pivot_input.value }.into())
		.widget_instance()
}

pub fn pivot_gizmo_type_widget(state: PivotGizmoState) -> Vec<WidgetInstance> {
	let gizmo_type_entries = [PivotGizmoType::Pivot, PivotGizmoType::Average, PivotGizmoType::Active]
		.iter()
		.map(|gizmo_type| {
			MenuListEntry::new(format!("{gizmo_type:?}")).label(gizmo_type.to_string()).on_commit(|_| {
				SelectToolMessage::SelectOptions {
					options: SelectOptionsUpdate::PivotGizmoType(*gizmo_type),
				}
				.into()
			})
		})
		.collect();

	vec![
		CheckboxInput::new(state.enabled)
			.tooltip_label("Pivot Gizmo")
			.tooltip_description(
				"
				Enabled: the chosen gizmo type is shown and used to control rotation and scaling.\n\
				Disabled: rotation and scaling occurs about the center of the selection bounds.
				"
				.trim(),
			)
			.on_update(|optional_input: &CheckboxInput| {
				SelectToolMessage::SelectOptions {
					options: SelectOptionsUpdate::SetPivotGizmoEnabled(optional_input.checked),
				}
				.into()
			})
			.widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		DropdownInput::new(vec![gizmo_type_entries])
			.selected_index(Some(match state.gizmo_type {
				PivotGizmoType::Pivot => 0,
				PivotGizmoType::Average => 1,
				PivotGizmoType::Active => 2,
			}))
			.sized_to_selection(true)
			.tooltip_label("Pivot Gizmo Type")
			.tooltip_description(
				"
				Selects which gizmo type is shown and used as the center of rotation/scaling transformations.\n\
				\n\
				Custom Pivot: rotates and scales relative to the selection bounds, or elsewhere if dragged.\n\
				Origin (Average Point): rotates and scales about the average point of all selected layer origins.\n\
				Origin (Active Object): rotates and scales about the origin of the most recently selected layer.
				"
				.trim(),
			)
			.disabled(!state.enabled)
			.widget_instance(),
	]
}

/// What the selection pivots about, for the Select tool and for the transforms begun by keys in any tool.
#[derive(Clone, Debug, Default)]
pub struct PivotGizmo {
	pub pivot: Pivot,
	pub state: PivotGizmoState,
	/// The selected layers from the least to the most recently selected, which is the active layer.
	selected_in_order: Vec<LayerNodeIdentifier>,
	/// The pivot as it was when a drag of it began, restored if the drag is aborted.
	before_drag: Option<(Pivot, PivotGizmoType)>,
}

impl PivotGizmo {
	/// Takes in a change of which layers are selected.
	pub fn follow_selection(&mut self, document: &DocumentMessageHandler) {
		let network_interface = &document.network_interface;
		let selected: Vec<_> = network_interface.selected_nodes().selected_visible_and_unlocked_layers(network_interface).collect();
		self.selected_in_order.retain(|layer| selected.contains(layer));

		// Of several selected at once, the topmost counts as the last
		let newly_selected: Vec<_> = selected.into_iter().rev().filter(|layer| !self.selected_in_order.contains(layer)).collect();
		self.selected_in_order.extend(newly_selected);
	}

	/// The most recently selected layer.
	fn active_layer(&self) -> Option<LayerNodeIdentifier> {
		self.selected_in_order.last().copied()
	}

	/// The point in document space that the selection pivots about.
	pub fn position_in_document(&self, document: &DocumentMessageHandler) -> DVec2 {
		document.metadata().rendered_document_to_viewport.inverse().transform_point2(self.position(document))
	}

	/// The point that the selection pivots about, in the viewport as the latest render has it.
	fn position(&self, document: &DocumentMessageHandler) -> DVec2 {
		let network = &document.network_interface;
		let position = match self.state.gizmo_type {
			_ if !self.state.enabled => None,
			PivotGizmoType::Average => Some(network.selected_nodes().selected_visible_and_unlocked_layers_mean_average_origin(network)),
			PivotGizmoType::Pivot => self.pivot.position(document),
			PivotGizmoType::Active => self.active_layer().map(|layer| graph_modification_utils::get_viewport_origin(layer, network)),
		};
		let middle = || CageGeometry::around_selection(network).map(|cage| cage.position_of(DVec2::splat(0.5)));
		position.or_else(middle).unwrap_or_default()
	}

	/// Where the crosshair of the pivot is in the viewport as the latest render has it, if it's marked: the custom pivot, the average of the layers' origins, or that of the active layer.
	pub fn shown_position(&self, document: &DocumentMessageHandler) -> Option<DVec2> {
		let selected_nodes = document.network_interface.selected_nodes();
		let any_selected = selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface).next().is_some();
		if !any_selected || !self.state.enabled || !document.overlays_visibility_settings.pivot() {
			return None;
		}

		match self.state.gizmo_type {
			PivotGizmoType::Pivot => self.pivot.position(document),
			PivotGizmoType::Average | PivotGizmoType::Active => Some(self.position(document)),
		}
	}

	/// The active layer, if the selection pivots about its origin, which has the crosshair of the pivot in place of a pin.
	pub fn pivoted_layer(&self, document: &DocumentMessageHandler) -> Option<LayerNodeIdentifier> {
		let about_active = self.state.enabled && self.state.gizmo_type == PivotGizmoType::Active && document.overlays_visibility_settings.pivot();
		self.active_layer().filter(|_| about_active)
	}

	/// The origins that the pivot is at the average of, or none if it's a custom one.
	pub fn pivoted_origins(&self, document: &DocumentMessageHandler) -> Vec<FollowedOrigin> {
		let selected_nodes = document.network_interface.selected_nodes();
		let layers: Vec<_> = match self.state.gizmo_type {
			PivotGizmoType::Pivot => Vec::new(),
			PivotGizmoType::Average => selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface).collect(),
			PivotGizmoType::Active => self.active_layer().into_iter().collect(),
		};
		layers.into_iter().map(|layer| FollowedOrigin::of(document, layer)).collect()
	}

	/// Whether the pointer is over the crosshair of the pivot, or over what shows of it where it's behind the pin at a layer's origin.
	pub fn is_at(&self, document: &DocumentMessageHandler, pointer: DVec2) -> bool {
		let Some(pivot) = self.shown_position(document) else { return false };
		let pivoted = self.pivoted_layer(document);
		if layer_origin::overlapping_pivot(document, pivoted, pivot).is_empty() {
			return pointer.distance(pivot) < PIVOT_DIAMETER / 2.;
		}
		pointer.distance(pivot) <= PIVOT_CROSSHAIR_LENGTH_OVERLAPPING / 2. && layer_origin::origin_at(document, pivoted, pointer).is_none()
	}

	/// Whether the pivot is a custom one that stays where it was dragged to while the layers are resized, turned, or skewed, rather than going along with them.
	pub fn stays_put(&self) -> bool {
		self.state.is_pivot() && self.pivot.is_placed() && self.pivot.carried.is_none()
	}

	pub fn begin_drag(&mut self) {
		self.before_drag = Some((self.pivot.clone(), self.state.gizmo_type));
	}

	pub fn end_drag(&mut self) {
		self.before_drag = None;
	}

	/// Puts the pivot back where it was before the drag of it.
	pub fn cancel_drag(&mut self) {
		if let Some((pivot, gizmo_type)) = self.before_drag.take() {
			self.pivot = pivot;
			self.state.gizmo_type = gizmo_type;
		}
	}
}

/// What the control bar shows of the pivot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PivotControls {
	pub state: PivotGizmoState,
	pub reference_point: ReferencePoint,
	pub pinned: bool,
}

impl PivotControls {
	pub fn of(pivot_gizmo: &PivotGizmo) -> Self {
		Self {
			state: pivot_gizmo.state,
			reference_point: pivot_gizmo.pivot.reference_point(),
			pinned: pivot_gizmo.pivot.pinned,
		}
	}
}

impl Default for PivotControls {
	fn default() -> Self {
		Self::of(&PivotGizmo::default())
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Default, PartialEq, Eq, Clone, Copy, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum PivotGizmoType {
	// Pivot
	#[default]
	Pivot,
	// Origin
	Average,
	Active,
	// TODO: Add "Individual"
}

#[derive(PartialEq, Eq, Clone, Copy, Default, Debug)]
pub struct PivotGizmoState {
	pub enabled: bool,
	pub gizmo_type: PivotGizmoType,
}

impl PivotGizmoState {
	pub fn is_pivot(&self) -> bool {
		self.gizmo_type == PivotGizmoType::Pivot && self.enabled
	}
}

impl fmt::Display for PivotGizmoType {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			PivotGizmoType::Pivot => write!(f, "Custom Pivot"),
			PivotGizmoType::Average => write!(f, "Origin (Average Point)"),
			PivotGizmoType::Active => write!(f, "Origin (Active Object)"),
			// TODO: Add "Origin (Individual)"
		}
	}
}

/// Where a custom pivot is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PivotPlacement {
	/// At a corner, edge, or center of the box around the selection.
	Reference(ReferencePoint),
	/// Where it was dragged to, in document space.
	Dragged(DVec2),
}

#[derive(Clone, Debug)]
pub struct Pivot {
	placement: PivotPlacement,
	/// The reference point last chosen, which the pivot goes back to for a new selection.
	pub last_reference_point: ReferencePoint,
	/// Whether the pivot stays where it is when the selection changes.
	pub pinned: bool,
	/// How far the layers have moved so far in document space, while they're being moved, since one that was dragged somewhere goes along with them.
	pub carried: Option<DVec2>,
}

impl Default for Pivot {
	fn default() -> Self {
		Self {
			placement: PivotPlacement::Reference(ReferencePoint::Center),
			last_reference_point: ReferencePoint::Center,
			pinned: false,
			carried: None,
		}
	}
}

impl Pivot {
	/// Where the pivot is in the viewport as the latest render has it, unless it's at a reference point of a selection with nothing in it.
	fn position(&self, document: &DocumentMessageHandler) -> Option<DVec2> {
		match self.placement {
			PivotPlacement::Reference(_) => self.position_on(&CageGeometry::around_selection(&document.network_interface)?),
			PivotPlacement::Dragged(_) => Some(document.metadata().rendered_document_to_viewport.transform_point2(self.placed_in_document()?)),
		}
	}

	/// Where the pivot is in document space, if it was dragged somewhere, along with how far it's being carried.
	pub fn placed_in_document(&self) -> Option<DVec2> {
		let PivotPlacement::Dragged(position) = self.placement else { return None };
		Some(position + self.carried.unwrap_or_default())
	}

	/// Where the pivot is in the viewport on the box around the selection, if it's at a reference point.
	pub fn position_on(&self, around_selection: &CageGeometry) -> Option<DVec2> {
		let PivotPlacement::Reference(reference_point) = self.placement else { return None };
		Some(around_selection.position_of(Option::<DVec2>::from(reference_point)?))
	}

	/// The reference point that the pivot is at, or none if it was dragged somewhere else.
	pub fn reference_point(&self) -> ReferencePoint {
		match self.placement {
			PivotPlacement::Reference(reference_point) => reference_point,
			PivotPlacement::Dragged(_) => ReferencePoint::None,
		}
	}

	/// Whether the pivot is somewhere of its own rather than at a reference point.
	pub fn is_placed(&self) -> bool {
		matches!(self.placement, PivotPlacement::Dragged(_))
	}

	/// Puts the pivot at a position in document space, or at the reference point that's there.
	pub fn place(&mut self, position: DVec2, document: &DocumentMessageHandler) {
		let box_to_viewport = CageGeometry::around_selection(&document.network_interface).map(|cage| cage.box_to_viewport());
		let box_to_viewport = box_to_viewport.filter(|transform| transform.matrix2.determinant().abs() > f64::EPSILON);
		let in_box = box_to_viewport.map(|transform| (transform.inverse() * document.metadata().rendered_document_to_viewport).transform_point2(position));

		self.placement = match in_box.map_or(ReferencePoint::None, ReferencePoint::from) {
			ReferencePoint::None => PivotPlacement::Dragged(position),
			reference_point => PivotPlacement::Reference(reference_point),
		};
	}

	/// Puts the pivot at a reference point, where it also goes for each new selection.
	pub fn choose_reference_point(&mut self, reference_point: ReferencePoint) {
		if reference_point == ReferencePoint::None {
			return;
		}
		self.placement = PivotPlacement::Reference(reference_point);
		self.last_reference_point = reference_point;
		self.pinned = false;
	}

	/// Moves a pivot that was dragged somewhere along with the layers, by a distance in document space.
	pub fn move_with_layers(&mut self, offset: DVec2) {
		if let PivotPlacement::Dragged(position) = &mut self.placement {
			*position += offset;
		}
	}

	/// Leaves the pivot where the layers it went along with were let go.
	pub fn settle(&mut self) {
		let carried = self.carried.take().unwrap_or_default();
		self.move_with_layers(carried);
	}
}
