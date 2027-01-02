//! Drawing a box or lasso around layers to select them.

use super::NestedSelectionBehavior;
use super::choosing::{filter_nested_selection, not_artboard, select_layers};
use super::press::PressKeys;
use crate::consts::SELECTION_TOLERANCE;
use crate::messages::portfolio::document::overlays::utility_functions::{WIREFRAME_OPACITY, layer_wireframes};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::preferences::SelectionMode;
use crate::messages::tool::common_functionality::marquee::Marquee;
use crate::messages::tool::common_functionality::polygonal_lasso::polygonal_lasso_hint;
use crate::messages::tool::common_functionality::shape_editor::SelectionShapeType;
use crate::messages::tool::tool_messages::tool_prelude::*;
use graphene_std::renderer::Quad;
use graphene_std::vector::algorithms::shapes::polyline_bezpath;

pub(super) struct AreaSelection {
	marquee: Marquee,
	/// The layers that stay selected along with those in the area.
	kept: Vec<LayerNodeIdentifier>,
	has_drawn: bool,
	nesting: NestedSelectionBehavior,
}

impl AreaSelection {
	pub fn begin(kept: Vec<LayerNodeIdentifier>, keys: PressKeys, nesting: NestedSelectionBehavior, context: &ToolActionMessageContext) -> Self {
		let shape = if keys.lasso { SelectionShapeType::Lasso } else { SelectionShapeType::Box };
		Self {
			marquee: Marquee::begin(shape, context.input.mouse.position, context.document.metadata().document_to_viewport),
			kept,
			has_drawn: false,
			nesting,
		}
	}

	pub fn moved(&mut self, context: &ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		self.has_drawn = true;
		self.marquee.follow_pointer(context.input, context.document.metadata().document_to_viewport);
		responses.add(OverlaysMessage::Draw);
	}

	pub fn is_polygonal(&self) -> bool {
		self.marquee.is_polygonal()
	}

	/// Places another corner of a polygonal lasso, for each click after its first side is dragged.
	pub fn pressed_again(&mut self, context: &ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		self.marquee.place_corner(context.input.mouse.position, context.document.metadata().document_to_viewport);
		responses.add(OverlaysMessage::Draw);
	}

	/// Goes on as a polygonal lasso if it was drawn as a straight line with the key for that still held, or else selects what's in it.
	pub fn released(mut self, subtract: bool, context: &ToolActionMessageContext, responses: &mut VecDeque<Message>) -> Option<Self> {
		if self.is_polygonal() {
			return Some(self);
		}
		if context.input.keyboard.key(Key::Control) && self.marquee.begin_placing_corners(context.document.metadata().document_to_viewport) {
			responses.add(OverlaysMessage::Draw);
			return Some(self);
		}

		self.select(subtract, context, responses);
		None
	}

	/// Selects the layers in the area, or with `subtract`, takes them out of the selection.
	pub fn select(self, subtract: bool, context: &ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		let ToolActionMessageContext { document, preferences, .. } = context;
		let metadata = document.metadata();
		let document_to_viewport = metadata.document_to_viewport;

		// A click takes in what's within reach of it
		let [start, end] = self.marquee.ends(document_to_viewport);
		let area = if start == end { [start - SELECTION_TOLERANCE, start + SELECTION_TOLERANCE] } else { [start, end] };
		let polygon = self.marquee.finished_polygon(document_to_viewport);
		let mode = self.marquee.mode(preferences.get_selection_mode());
		let within: HashSet<_> = self.layers_within(Quad::from_box(area), &polygon, mode, context).into_iter().collect();

		let selected: HashSet<_> = document.network_interface.selected_nodes().selected_layers(metadata).collect();
		responses.add(OverlaysMessage::Draw);

		if subtract {
			let left: Vec<_> = selected.into_iter().filter(|layer| !layer.ancestors(metadata).any(|around| within.contains(&around))).collect();
			select_layers(&left, responses);
		} else if within != selected {
			let outermost = |layer: LayerNodeIdentifier| layer.ancestors(metadata).filter(not_artboard(document)).last().unwrap_or(layer);
			let mut layers: HashSet<_> = match self.nesting {
				NestedSelectionBehavior::Deepest => filter_nested_selection(metadata, &within),
				NestedSelectionBehavior::Shallowest => within.into_iter().map(outermost).collect(),
			};
			layers.extend(self.kept);
			select_layers(&Vec::from_iter(layers), responses);
		}
	}

	/// The layers that a box in the viewport, or a polygon if it's a lasso, touches or encloses.
	fn layers_within(&self, quad: Quad, polygon: &[DVec2], mode: SelectionMode, context: &ToolActionMessageContext) -> Vec<LayerNodeIdentifier> {
		let ToolActionMessageContext { document, viewport, .. } = context;
		let is_box = self.marquee.shape == SelectionShapeType::Box;
		if !is_box && polygon.len() < 2 {
			return Vec::new();
		}
		let lasso = polyline_bezpath(polygon.iter().copied(), true);

		let mut layers: Vec<_> = if is_box {
			document.intersect_quad_no_artboards(quad, viewport).collect()
		} else {
			document.intersect_polygon_no_artboards(lasso.clone(), viewport).collect()
		};
		if mode == SelectionMode::Enclosed {
			if is_box {
				layers.retain(|layer| document.is_layer_fully_inside(layer, quad));
			} else {
				layers = document.layers_fully_inside_polygon(layers, viewport, lasso);
			}
		}
		layers
	}

	/// Draws the area and outlines the layers that it would select.
	pub fn draw(&self, context: &ToolActionMessageContext, overlay_context: &mut OverlayContext) {
		let ToolActionMessageContext { document, preferences, .. } = context;
		let document_to_viewport = document.metadata().document_to_viewport;
		let mode = self.marquee.mode(preferences.get_selection_mode());

		if overlay_context.visibility_settings.selection_outline() {
			let quad = Quad::from_box(self.marquee.ends(document_to_viewport));
			let mut layers = self.layers_within(quad, &self.marquee.drawn_polygon(document_to_viewport), mode, context);
			if mode == SelectionMode::Touched && self.nesting == NestedSelectionBehavior::Deepest {
				layers.retain(|layer| !layer.has_children(document.metadata()));
			}
			layer_wireframes(document, layers, WIREFRAME_OPACITY, overlay_context);
		}

		self.marquee.draw(mode, document_to_viewport, overlay_context);
	}

	/// What the keys and mouse do once it's been drawn.
	pub fn hints(&self) -> Option<Vec<HintGroup>> {
		if !self.has_drawn {
			return None;
		}

		// TODO: Re-select deselected layers during drag when Shift is pressed, and re-deselect if Shift is released before drag ends.
		// TODO: (See https://discord.com/channels/731730685944922173/1216976541947531264/1321360311298818048)
		let mut groups = vec![HintGroup(vec![HintInfo::keys([Key::Shift], "Extend"), HintInfo::keys([Key::Alt], "Subtract")])];
		if self.marquee.shape == SelectionShapeType::Lasso {
			groups.push(polygonal_lasso_hint(self.is_polygonal()));
		}
		Some(groups)
	}
}
