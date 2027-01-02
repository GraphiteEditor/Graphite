//! Handler for the pivot overlay visible on the selected layer(s) whilst using the Select tool which controls the center of rotation/scale.

use super::layer_origin::{self, FollowedOrigin, LayerFrames};
use crate::consts::{PIVOT_CROSSHAIR_LENGTH_OVERLAPPING, PIVOT_DIAMETER};
use crate::messages::portfolio::document::overlays::utility_types::OverlaysType;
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

/// The button opening the choice of what the selection rotates, scales, and skews about, for beside the reference point that only a custom pivot has.
pub fn pivot_options_widget(state: PivotGizmoState, pivot_shown: bool) -> WidgetInstance {
	// Both fit the rows of either type, so nothing moves when switching between them
	const LABEL_WIDTH: u32 = 52;
	const POPOVER_WIDTH: u32 = 200;

	let choose = |gizmo_type: PivotGizmoType| -> Message {
		SelectToolMessage::SelectOptions {
			options: SelectOptionsUpdate::PivotGizmoType(gizmo_type),
		}
		.into()
	};

	let label = |text: &str| TextLabel::new(text).sizing(WidgetSizing::fixed(LABEL_WIDTH)).table_align(true);

	let types = vec![
		RadioEntryData::new("custom")
			.label("Custom")
			.tooltip_label("Custom Pivot")
			.tooltip_description("A reference point on the selection bounds, or wherever the pivot is dragged.")
			.on_update(move |_| choose(PivotGizmoType::Pivot)),
		RadioEntryData::new("origins")
			.label("Origins")
			.tooltip_label("Layer Origins")
			.tooltip_description("The origins of the selected layers.")
			.on_update(move |_| choose(state.origins_type)),
	];
	let type_row = vec![
		label("Pivot").bold(true).widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		RadioInput::new(types).selected_index(Some(if state.is_pivot() { 0 } else { 1 })).widget_instance(),
	];

	let options_row = if state.is_pivot() {
		let show_label = "Show Pivot";
		let show_description = "Marks the point the selection pivots about, which can be dragged elsewhere.";
		let checkbox_id = CheckboxId::new();
		vec![
			label("Show")
				.tooltip_label(show_label)
				.tooltip_description(show_description)
				.for_checkbox(checkbox_id)
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			CheckboxInput::new(pivot_shown)
				.on_update(|checkbox: &CheckboxInput| {
					DocumentMessage::SetOverlaysVisibility {
						visible: checkbox.checked,
						overlays_type: Some(OverlaysType::Pivot),
					}
					.into()
				})
				.tooltip_label(show_label)
				.tooltip_description(show_description)
				.for_label(checkbox_id)
				.widget_instance(),
		]
	} else {
		let origins_types = [
			(PivotGizmoType::Average, "All selected layers pivot together about the average of their origins."),
			(PivotGizmoType::Active, "All selected layers pivot together about the origin of the most recently selected."),
			(PivotGizmoType::Individual, "Each selected layer pivots about its own origin."),
		];
		let selected_index = origins_types.iter().position(|&(origins_type, _)| origins_type == state.gizmo_type).map(|index| index as u32);
		let entries = origins_types.map(|(origins_type, description)| {
			MenuListEntry::new(format!("{origins_type:?}"))
				.label(origins_type.to_string())
				.tooltip_label(origins_type.to_string())
				.tooltip_description(description)
				.on_commit(move |_| choose(origins_type))
		});
		vec![
			label("Multiple").widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			DropdownInput::new(vec![entries.into()]).selected_index(selected_index).widget_instance(),
		]
	};

	PopoverButton::new()
		.popover_layout(Layout(vec![LayoutGroup::row(type_row), LayoutGroup::row(options_row)]))
		.popover_min_width(Some(POPOVER_WIDTH))
		.tooltip_label("Pivot Options")
		.tooltip_description("The center point for rotating and scaling with `R` and `S`, and for rotating with the transform cage. Hold Alt to also resize or skew the cage about this point.")
		.widget_instance()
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

	/// The point in document space that the selection pivots about, which with individual origins is only what a shared one would be.
	pub fn position_in_document(&self, document: &DocumentMessageHandler) -> DVec2 {
		document.metadata().rendered_document_to_viewport.inverse().transform_point2(self.position(document))
	}

	/// The point that the selection pivots about, in the viewport as the latest render has it.
	fn position(&self, document: &DocumentMessageHandler) -> DVec2 {
		let network = &document.network_interface;
		let position = match self.state.gizmo_type {
			PivotGizmoType::Average | PivotGizmoType::Individual => Some(network.selected_nodes().selected_visible_and_unlocked_layers_mean_average_origin(network)),
			PivotGizmoType::Pivot => self.pivot.position(document),
			PivotGizmoType::Active => self.active_layer().map(|layer| graph_modification_utils::get_viewport_origin(layer, network)),
		};
		let middle = || CageGeometry::around_selection(network).map(|cage| cage.position_of(DVec2::splat(0.5)));
		position.or_else(middle).unwrap_or_default()
	}

	/// The frames of the selected layers, if each is transformed about its own origin.
	pub fn individual_frames(&self, document: &DocumentMessageHandler) -> Option<LayerFrames> {
		(self.state.gizmo_type == PivotGizmoType::Individual).then(|| LayerFrames::of_selected(document))
	}

	/// Whether the pivot is marked: if it's set to be, while it's dragged, or always where several layers share one that's at their origins, since those alone don't tell where it is.
	fn is_shown(&self, document: &DocumentMessageHandler) -> bool {
		let settings = &document.overlays_visibility_settings;
		let is_shared = || {
			let selected_nodes = document.network_interface.selected_nodes();
			let several = selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface).nth(1).is_some();
			several && matches!(self.state.gizmo_type, PivotGizmoType::Average | PivotGizmoType::Active)
		};
		settings.all() && (settings.pivot || self.before_drag.is_some() || is_shared())
	}

	/// Where the crosshair of the pivot is in the viewport as the latest render has it, if it's marked: the custom pivot, the average of the layers' origins, or that of the active layer.
	pub fn shown_position(&self, document: &DocumentMessageHandler) -> Option<DVec2> {
		let selected_nodes = document.network_interface.selected_nodes();
		let any_selected = selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface).next().is_some();
		if !any_selected || !self.is_shown(document) {
			return None;
		}

		match self.state.gizmo_type {
			PivotGizmoType::Pivot => self.pivot.position(document),
			PivotGizmoType::Average | PivotGizmoType::Active => Some(self.position(document)),
			PivotGizmoType::Individual => None,
		}
	}

	/// The active layer, if the selection pivots about its origin, which has the crosshair of the pivot in place of a pin.
	pub fn pivoted_layer(&self, document: &DocumentMessageHandler) -> Option<LayerNodeIdentifier> {
		let about_active = self.state.gizmo_type == PivotGizmoType::Active && self.is_shown(document);
		self.active_layer().filter(|_| about_active)
	}

	/// The origins that the pivot is at the average of, or none if it's a custom one or each layer has its own.
	pub fn pivoted_origins(&self, document: &DocumentMessageHandler) -> Vec<FollowedOrigin> {
		let selected_nodes = document.network_interface.selected_nodes();
		let layers: Vec<_> = match self.state.gizmo_type {
			PivotGizmoType::Pivot | PivotGizmoType::Individual => Vec::new(),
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
	/// Whether the pivot is set to be shown.
	pub shown: bool,
}

impl PivotControls {
	pub fn of(pivot_gizmo: &PivotGizmo, shown: bool) -> Self {
		Self {
			state: pivot_gizmo.state,
			reference_point: pivot_gizmo.pivot.reference_point(),
			pinned: pivot_gizmo.pivot.pinned,
			shown,
		}
	}
}

impl Default for PivotControls {
	fn default() -> Self {
		Self::of(&PivotGizmo::default(), false)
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
	Individual,
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct PivotGizmoState {
	pub gizmo_type: PivotGizmoType,
	/// The type that was last used of those based on origins, which choosing origins goes back to.
	pub origins_type: PivotGizmoType,
}

impl Default for PivotGizmoState {
	fn default() -> Self {
		Self {
			gizmo_type: PivotGizmoType::Pivot,
			origins_type: PivotGizmoType::Average,
		}
	}
}

impl PivotGizmoState {
	pub fn is_pivot(&self) -> bool {
		self.gizmo_type == PivotGizmoType::Pivot
	}

	pub fn choose(&mut self, gizmo_type: PivotGizmoType) {
		self.gizmo_type = gizmo_type;
		if !self.is_pivot() {
			self.origins_type = gizmo_type;
		}
	}
}

impl fmt::Display for PivotGizmoType {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			PivotGizmoType::Pivot => write!(f, "Custom Pivot"),
			PivotGizmoType::Average => write!(f, "Average Point"),
			PivotGizmoType::Active => write!(f, "Active Layer"),
			PivotGizmoType::Individual => write!(f, "Individual Origins"),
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
