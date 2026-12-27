//! What's under the pointer for the Select tool, which a press takes hold of, and the cursor and hints go by.

use super::choosing::{LastClick, not_artboard};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::tool::common_functionality::gizmos::gizmo_manager::GizmoManager;
use crate::messages::tool::common_functionality::layer_origin;
use crate::messages::tool::common_functionality::transformation_cage::{CageGeometry, CageGrab};
use crate::messages::tool::tool_messages::tool_prelude::*;

/// What's under the pointer, given in the order that one comes before another.
#[derive(Default)]
pub(super) enum PointerTarget {
	/// The crosshair of the pivot.
	Pivot,
	/// A handle of a selected shape, which the gizmo manager holds.
	Gizmo,
	/// Part of the transform cage. Turning it comes after the selected layers, unless it's by a corner.
	Cage(CageGeometry, CageGrab),
	/// The selected layers, by any of them or by the pin at an origin.
	Selected {
		/// The layer with its origin's pin there, which something else may be over.
		pin: Option<LayerNodeIdentifier>,
		/// Whether any of the selected artwork is there on top.
		on_artwork: bool,
		/// The layer beneath the selected one, if the keys held have a click go down to that.
		beneath: Option<LayerNodeIdentifier>,
	},
	/// The innermost layer there on top, which isn't selected.
	Unselected(LayerNodeIdentifier),
	#[default]
	Open,
}

/// What's under the pointer, and what else there is to say of it at rest.
#[derive(Default)]
pub(super) struct Hovered {
	pub target: PointerTarget,
	/// Whether clicking for the deepest layer goes down to the one beneath the selected layer.
	pub cycles: bool,
}

impl Hovered {
	/// Finds what's under the pointer, and which gizmos show there.
	pub fn find(gizmo_manager: &mut GizmoManager, last_click: Option<&LastClick>, context: &ToolActionMessageContext) -> Self {
		let ToolActionMessageContext {
			document,
			input,
			viewport,
			pivot_gizmo,
			..
		} = context;
		let pointer = input.mouse.position;
		let [extend, subtract, deepest] = [Key::Shift, Key::Alt, Key::Accel].map(|key| input.keyboard.key(key));

		// A press for the deepest layer passes over the gizmos
		let on_pivot = pivot_gizmo.is_at(document, pointer);
		if on_pivot || deepest {
			gizmo_manager.release();
		} else {
			gizmo_manager.hover(pointer, document);
		}

		let selected_nodes = document.network_interface.selected_nodes();
		let selected: Vec<_> = selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface).collect();
		let artwork: Vec<_> = selected.iter().copied().filter(not_artboard(document)).collect();
		let cage_grab = transform_cage(document, &artwork).and_then(|cage| Some((cage, cage.grab_at(pointer)?)));
		let on_cage_edge = matches!(cage_grab, Some((_, CageGrab::Resize(_) | CageGrab::Skew(_))));

		let beneath = last_click.filter(|_| !on_pivot && !on_cage_edge).and_then(|last_click| last_click.layer_beneath_selected(context));
		let cycles = beneath.is_some();
		let beneath = beneath.filter(|_| deepest && !extend && !subtract);

		// The outline of a stroke can reach past the corners of the cage, which has its box around the paths alone
		let on_corner = cage_grab.is_some_and(|(cage, _)| cage.is_past_corner(pointer)) && beneath.is_none();

		let find = || {
			if on_pivot {
				return PointerTarget::Pivot;
			}
			if gizmo_manager.is_held() {
				return PointerTarget::Gizmo;
			}
			if let Some((cage, grab)) = cage_grab.filter(|_| on_cage_edge) {
				return PointerTarget::Cage(cage, grab);
			}

			let pin = layer_origin::origin_at(document, pivot_gizmo.pivoted_layer(document), pointer);
			if let Some((cage, grab)) = cage_grab.filter(|_| on_corner && pin.is_none()) {
				return PointerTarget::Cage(cage, grab);
			}

			let clicked = document.find_deepest(&document.click_list(input, viewport).collect::<Vec<_>>());
			let on_artwork = clicked.is_some_and(|clicked| selected.iter().any(|&layer| clicked.starts_with(layer, document.metadata())));
			if on_artwork || pin.is_some() || beneath.is_some() {
				return PointerTarget::Selected { pin, on_artwork, beneath };
			}
			if let Some((cage, grab)) = cage_grab {
				return PointerTarget::Cage(cage, grab);
			}
			clicked.map_or(PointerTarget::Open, PointerTarget::Unselected)
		};
		Self { target: find(), cycles }
	}

	/// Whether it's a handle that a press takes hold of, ahead of any guide there.
	pub fn is_handle(&self) -> bool {
		matches!(
			self.target,
			PointerTarget::Pivot | PointerTarget::Gizmo | PointerTarget::Cage(..) | PointerTarget::Selected { pin: Some(_), .. }
		)
	}

	pub fn cursor(&self, gizmo_manager: &GizmoManager) -> MouseCursorIcon {
		match &self.target {
			PointerTarget::Pivot | PointerTarget::Selected { pin: Some(_), .. } => MouseCursorIcon::Move,
			PointerTarget::Gizmo => gizmo_manager.cursor().filter(|cursor| *cursor != MouseCursorIcon::Default).unwrap_or(MouseCursorIcon::SelectLayers),
			PointerTarget::Cage(cage, grab) => cage.cursor(*grab),
			PointerTarget::Selected { .. } | PointerTarget::Unselected(_) | PointerTarget::Open => MouseCursorIcon::SelectLayers,
		}
	}
}

/// The transform cage around the selected artwork. A lone line has none, since its corners would be on the ends, where the line has handles to move them by.
pub(super) fn transform_cage(document: &DocumentMessageHandler, artwork: &[LayerNodeIdentifier]) -> Option<CageGeometry> {
	if let &[layer] = artwork
		&& GizmoManager::has_line_ends(layer, document)
	{
		return None;
	}
	CageGeometry::around_layers(artwork, &document.network_interface)
}
