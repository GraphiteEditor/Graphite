//! Dragging the selected layers, or copies of them, by their artwork or the pin at an origin, and what a click on them does instead.

use super::choosing::{LastClick, choose_deepest, choose_shallowest, not_artboard, select_layers};
use super::press::{PressKeys, put_back_pivot};
use super::{NestedSelectionBehavior, SelectToolPointerKeys};
use crate::consts::{COLOR_OVERLAY_GREEN, COLOR_OVERLAY_GREEN_25, COLOR_OVERLAY_RED, COLOR_OVERLAY_RED_25, SELECTION_TOLERANCE};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::tool::common_functionality::layer_origin;
use crate::messages::tool::common_functionality::pivot::PivotGizmo;
use crate::messages::tool::common_functionality::snap_session::{BoxFeatures, FeatureMap, Locus, Moving, PointOptions, SnapSession, SnapView, snapping_hints};
use crate::messages::tool::common_functionality::transformation_cage::{CageGeometry, SnappingBox};
use crate::messages::tool::common_functionality::utility_functions::{name_layer_action, push_nearest_anchors};
use crate::messages::tool::tool_messages::tool_prelude::*;
use glam::DMat2;
use graphene_std::renderer::{Quad, Rect};

/// What letting go does if the layers were never dragged.
#[derive(Clone, Copy, Debug)]
pub(super) enum Click {
	/// Nothing, since the press selected the layer there.
	Selected,
	/// Goes down to the layer beneath the selected one.
	DrillThrough(LayerNodeIdentifier),
	/// Selects the layer there alone if the press reached for the deepest one, or with the keys for that, takes it out of the selection.
	/// Otherwise what's selected stays that way.
	Choose {
		/// Whether any of the selected artwork is there, rather than only the pin at an origin.
		on_artwork: bool,
		/// The keys held at the press.
		keys: PressKeys,
		nesting: NestedSelectionBehavior,
	},
}

/// The layers being dragged, which slide together by however far the pointer asks from where it took hold. Positions are in document space.
/// Nothing selected partway joins them.
pub(super) struct LayerDrag {
	/// The layers being dragged, which are the copies while there are any.
	layers: Vec<LayerNodeIdentifier>,
	/// What copies are being dragged of.
	originals: Option<Originals>,
	/// The layers left in place partway by going on with duplicates of them. They aren't snapped to, since each duplicate begins right on top of one.
	placed: Vec<LayerNodeIdentifier>,
	/// Whether the layers being dragged are copies that have yet to render.
	copies_pending: bool,
	/// Where the pointer took hold.
	grip: DVec2,
	/// How far the layers have been moved so far.
	slid: DVec2,
	/// Where the guides for the axes that Shift holds the drag to cross: at the origin it's dragged by, or else the middle of the layers as it began.
	guides_cross: DVec2,
	/// The layer's own X and Y axes in document space, if it's dragged by its origin.
	own_axes: Option<DMat2>,
	/// Whether Shift holds the drag to an axis.
	axis_align: bool,
	/// The corners, the middles of the edges, and the center of the box around the layers, then some of their anchors, each from where it began.
	features: Vec<FeatureMap>,
	/// The corner nearest where the pointer took hold, which is the feature that lands on the grid.
	lead: usize,
	/// Which of the features make up the box, if the layers have one.
	box_features: Option<BoxFeatures>,
	has_dragged: bool,
	click: Click,
}

/// What was dragged before Alt swapped in copies of it.
struct Originals {
	/// Everything that was selected, which may include layers that are locked or hidden.
	selected: Vec<LayerNodeIdentifier>,
	/// The layers being dragged.
	layers: Vec<LayerNodeIdentifier>,
}

impl LayerDrag {
	/// Takes hold of the layers where the pointer is, by the origin of the one with a `pin` there.
	pub fn begin(layers: Vec<LayerNodeIdentifier>, pin: Option<LayerNodeIdentifier>, click: Click, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) -> Self {
		let ToolActionMessageContext {
			document,
			document_id,
			input,
			snap_session,
			pivot_gizmo,
			..
		} = context;
		let metadata = document.metadata();
		let viewport_to_document = metadata.document_to_viewport.inverse();
		let grip = viewport_to_document.transform_point2(input.mouse.position);

		let origin = pin.map(|layer| layer_origin::origin_frame_in_document(document, layer));
		let bounds = layers.iter().filter_map(|&layer| metadata.bounding_box_viewport(layer).map(Rect::from_box));
		let middle = bounds
			.reduce(Rect::combine_bounds)
			.map(|bounds| metadata.rendered_document_to_viewport.inverse().transform_point2(bounds.center()));

		let (mut starts, mut lead, mut box_features) = (Vec::new(), 0, None);
		if let Some(corners) = box_around(&layers, document) {
			let SnappingBox { points, features, nearest_corner } = SnappingBox::new(corners, grip);
			(starts, lead, box_features) = (points, nearest_corner, Some(features));
			push_nearest_anchors(&mut starts, document, &layers, grip);
		}

		responses.add(DocumentMessage::StartTransaction);
		pivot_gizmo.pivot.carried = Some(DVec2::ZERO);

		let mut drag = Self {
			layers,
			originals: None,
			placed: Vec::new(),
			copies_pending: false,
			grip,
			slid: DVec2::ZERO,
			guides_cross: origin.map(|origin| origin.translation).or(middle).unwrap_or(grip),
			own_axes: origin.map(|origin| origin.matrix2),
			axis_align: false,
			features: starts.into_iter().map(FeatureMap::sliding_from).collect(),
			lead,
			box_features,
			has_dragged: false,
			click,
		};
		drag.begin_snapping_gesture(snap_session, SnapView::new(document, *document_id, input), &[]);
		drag
	}

	pub fn moved(&mut self, keys: &SelectToolPointerKeys, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		let ToolActionMessageContext {
			document,
			document_id,
			input,
			snap_session,
			pivot_gizmo,
			..
		} = context;

		// A key pressed without the pointer moving leaves this a click
		let pointer = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);
		if !self.has_dragged && pointer == self.grip {
			return;
		}
		self.has_dragged = true;

		self.let_go_of_deselected(document);
		if self.layers.is_empty() {
			return;
		}

		// Alt swaps the dragged layers for copies or puts the originals back, and the snapping starts over to suit
		let duplicate = input.keyboard.key(keys.duplicate);
		let swapped = duplicate != self.originals.is_some();
		let mut removed_copies = Vec::new();
		if swapped && duplicate {
			self.start_duplicates(document, responses);
		} else if swapped {
			removed_copies = self.layers.clone();
			self.stop_duplicates(document, responses);
		}
		if swapped || (self.copies_pending && self.are_rendered(document)) {
			self.begin_snapping_gesture(snap_session, SnapView::new(document, *document_id, input), &removed_copies);
		}

		// Shift holds the drag to the nearer axis through where it began
		self.axis_align = input.keyboard.key(keys.axis_align);
		let held_axes = self.axis_align.then(|| self.shift_axes(document, input.mouse.position)).flatten();
		let held_direction = held_axes.map(|(axes, nearer)| axes[nearer]);

		// The swap only takes effect once its messages are processed, after which the same move slides what's then dragged
		if swapped {
			responses.add(SelectToolMessage::PointerMove { modifier_keys: keys.clone() });
			return;
		}
		let moved = self.slide(snap_session, SnapView::new(document, *document_id, input), held_direction);
		pivot_gizmo.pivot.carried = Some(self.slid);

		for message in document.translations(&self.layers, moved, false) {
			responses.add_front(message);
		}
	}

	/// Leaves any of the layers that have been deselected, hidden, or locked meanwhile where they are.
	fn let_go_of_deselected(&mut self, document: &DocumentMessageHandler) {
		let editable = document.network_interface.selected_editable_layers();
		self.layers.retain(|layer| editable.contains(layer));
	}

	/// Leaves the layers where they are now and goes on with copies of them, as part of the drag's own step of history.
	pub fn place_duplicate(&mut self, document: &mut DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		self.let_go_of_deselected(document);
		let placed = document.metadata().outermost_layers(&self.layers);
		if placed.is_empty() {
			return;
		}
		self.layers = document.duplicate_layers(placed.clone(), responses);
		self.placed.extend(placed);
		self.copies_pending = true;
		self.has_dragged = true;

		select_layers(&self.layers, responses);
		responses.add(NodeGraphMessage::RunDocumentGraph);
	}

	/// Leaves the layers where they are, as a step of history if they were dragged.
	pub fn finished(&self, pivot_gizmo: &mut PivotGizmo, responses: &mut VecDeque<Message>) {
		responses.add(DocumentMessage::EndTransaction);
		pivot_gizmo.pivot.settle();

		if self.has_dragged {
			let has_copies = self.originals.is_some();
			let copies = self.placed.len() + if has_copies { self.layers.len() } else { 0 };
			let (verb, count) = if has_copies || copies > 0 { ("Duplicated", copies) } else { ("Moved", self.layers.len()) };
			responses.add(name_layer_action(verb, count));
		}
	}

	/// Leaves the layers where they are, or carries out the click. Gives the click for another one to go on from.
	pub fn released(self, subtract: bool, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) -> Option<LastClick> {
		let ToolActionMessageContext {
			document,
			document_id,
			input,
			viewport,
			pivot_gizmo,
			..
		} = context;
		self.finished(pivot_gizmo, responses);
		if self.has_dragged {
			return None;
		}

		match self.click {
			Click::Selected => {}
			Click::DrillThrough(layer) => {
				put_back_pivot(pivot_gizmo, responses);
				select_layers(&[layer], responses);
			}
			Click::Choose { .. } if subtract => self.subtract_clicked(document, viewport, responses),
			Click::Choose { on_artwork: false, .. } => {}
			Click::Choose { on_artwork: true, keys, nesting } => {
				if let Some(clicked) = document.find_deepest(&document.click_list(input, viewport).collect::<Vec<_>>()) {
					self.choose_clicked(clicked, keys, nesting, document, responses);
				}
			}
		}

		Some(LastClick {
			document_id: *document_id,
			position: document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position),
			drilled_through: matches!(self.click, Click::DrillThrough(_)),
		})
	}

	/// Selects the clicked layer alone if the press reached for the deepest one, or with the key that extends a selection, takes it out.
	fn choose_clicked(&self, clicked: LayerNodeIdentifier, keys: PressKeys, nesting: NestedSelectionBehavior, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let mut layers = self.layers.clone();
		let remove = keys.extend;

		match nesting {
			NestedSelectionBehavior::Shallowest if !keys.deepest => choose_shallowest(clicked, &mut layers, remove, true, document, responses),
			NestedSelectionBehavior::Deepest if remove => choose_deepest(clicked, &mut layers, true, responses),
			_ => {
				let selected: Vec<_> = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect();
				if selected != [clicked] {
					responses.add(DocumentMessage::DeselectAllLayers);
					select_layers(&[clicked], responses);
				}
			}
		}
	}

	/// Deselects the layer where the pointer took hold, along with any it's inside of.
	fn subtract_clicked(&self, document: &DocumentMessageHandler, viewport: &ViewportMessageHandler, responses: &mut VecDeque<Message>) {
		let grip = document.metadata().document_to_viewport.transform_point2(self.grip);
		let around_grip = Quad::from_box([grip - SELECTION_TOLERANCE, grip + SELECTION_TOLERANCE]);
		let Some(clicked) = document.intersect_quad_no_artboards(around_grip, viewport).last() else {
			return;
		};

		let selected_nodes = document.network_interface.selected_nodes();
		let selected = selected_nodes.selected_layers(document.metadata());
		let left: Vec<_> = selected.filter(|&layer| !clicked.starts_with(layer, document.metadata())).collect();
		select_layers(&left, responses);
	}

	/// Whether every layer being dragged is in the latest render.
	fn are_rendered(&self, document: &DocumentMessageHandler) -> bool {
		self.layers.iter().all(|&layer| document.metadata().click_targets(layer).is_some())
	}

	/// Starts the snapping over to suit what is being dragged, as when a drag begins, Alt swaps copies in or out, or a duplicate is placed.
	fn begin_snapping_gesture(&mut self, snap_session: &mut SnapSession, view: SnapView, removed_copies: &[LayerNodeIdentifier]) {
		let dragging_copies = self.originals.is_some();
		self.copies_pending = dragging_copies && !self.are_rendered(view.document);

		// Until the next render, the scene still shows copies being taken away, and originals where their new copies are
		let originals = self.originals.as_ref().map(|originals| originals.layers.clone()).unwrap_or_default();
		let mut layers = self.layers.clone();
		layers.extend(removed_copies);
		layers.extend(&self.placed);
		if self.copies_pending {
			layers.extend(&originals);
		}

		let moving = Moving {
			layers,
			copied: originals,
			..Default::default()
		};

		// Once Alt has swapped layers in or out, the scene must take in the renders that show where they now are
		if dragging_copies || !removed_copies.is_empty() {
			snap_session.begin_gesture_following_edits(view, moving);
		} else {
			snap_session.begin_gesture(view, moving);
		}
	}

	/// Slides the layers by however far the pointer asks from where it took hold, and returns how far they move this time.
	fn slide(&mut self, snap_session: &mut SnapSession, view: SnapView, held_direction: Option<DVec2>) -> DVec2 {
		let viewport_to_document = view.document.metadata().document_to_viewport.inverse();
		let free = viewport_to_document.transform_point2(view.input.mouse.position) - self.grip;

		// A held direction keeps the slide on its line through where the drag began, where it can still stop at what the line crosses
		let required = held_direction.and_then(|direction| Locus::line(DVec2::ZERO, viewport_to_document.transform_vector2(direction)));

		let slid = if !self.features.is_empty() {
			let options = PointOptions {
				required,
				box_features: self.box_features,
				..Default::default()
			};
			snap_session.snap_features(view, &self.features, self.lead, free, options)
		} else {
			required.map_or(free, |line| line.nearest(free))
		};

		// Only what has not yet been applied moves the layers, so the total stays right however the canvas has moved since
		let moved = slid - self.slid;
		self.slid = slid;
		moved
	}

	/// The X and Y directions in the viewport that Shift holds a drag to, which are those of a layer dragged by its origin,
	/// and which of the two is nearer to the direction the pointer has gone in, once it has moved.
	fn shift_axes(&self, document: &DocumentMessageHandler, pointer: DVec2) -> Option<([DVec2; 2], usize)> {
		let to_viewport = document.metadata().document_to_viewport;
		let axes = self.own_axes.map_or(DMat2::IDENTITY, |own_axes| layer_origin::own_axes(to_viewport.matrix2 * own_axes));
		let axes = [axes.x_axis, axes.y_axis];

		let travel = (pointer - to_viewport.transform_point2(self.grip)).try_normalize()?;
		let nearer = if travel.dot(axes[0]).abs() >= travel.dot(axes[1]).abs() { 0 } else { 1 };
		Some((axes, nearer))
	}

	/// Leaves the originals where they began and goes on dragging copies of them.
	fn start_duplicates(&mut self, document: &mut DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		responses.extend(document.translations(&self.layers, -self.slid, true));
		let copies = document.duplicate_layers(document.metadata().outermost_layers(&self.layers), responses);

		let selected = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect();
		select_layers(&copies, responses);
		responses.add(NodeGraphMessage::RunDocumentGraph);

		let layers = std::mem::replace(&mut self.layers, copies);
		self.originals = Some(Originals { selected, layers });
	}

	/// Deletes the copies and goes on dragging the originals.
	fn stop_duplicates(&mut self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let Some(Originals { mut selected, layers }) = self.originals.take() else { return };

		for layer in document.metadata().outermost_layers(&self.layers) {
			responses.add(NodeGraphMessage::DeleteNodes {
				node_ids: vec![layer.to_node()],
				delete_children: true,
			});
		}

		responses.extend(document.translations(&layers, self.slid, true));
		selected.retain(|&layer| document.metadata().layer_exists(layer));
		select_layers(&selected, responses);
		responses.add(NodeGraphMessage::RunDocumentGraph);
		responses.add(NodeGraphMessage::SelectedNodesUpdated);
		responses.add(NodeGraphMessage::SendGraph);
		self.layers = layers;
	}

	/// Draws the axes that Shift holds the drag to.
	pub fn draw_axes(&self, context: &ToolActionMessageContext, overlay_context: &mut OverlayContext) {
		let ToolActionMessageContext { document, input, viewport, .. } = context;
		if !self.axis_align {
			return;
		}
		let Some((axes, nearer)) = self.shift_axes(document, input.mouse.position) else { return };

		let center = document.metadata().document_to_viewport.transform_point2(self.guides_cross);
		let viewport_diagonal = viewport.size().into_dvec2().length();
		let shades = [[COLOR_OVERLAY_RED_25, COLOR_OVERLAY_RED], [COLOR_OVERLAY_GREEN_25, COLOR_OVERLAY_GREEN]];
		for (index, axis) in axes.into_iter().enumerate() {
			let color = shades[index][(index == nearer) as usize];
			overlay_context.line(center - axis * viewport_diagonal, center + axis * viewport_diagonal, Some(color), None);
		}
	}

	/// Draws how far the layers have been dragged.
	pub fn draw_distance(&self, document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
		let ends = [self.grip, self.grip + self.slid].map(|end| document.metadata().document_to_viewport.transform_point2(end));
		overlay_context.translation_box(self.slid, Quad::from_box(ends), None);
	}

	/// What the keys and mouse do once the drag has begun.
	pub fn hints(&self, document: &DocumentMessageHandler) -> Option<Vec<HintGroup>> {
		self.has_dragged.then(|| {
			vec![
				HintGroup(vec![HintInfo::keys([Key::Alt], "Move Duplicate"), HintInfo::keys([Key::KeyD], "Place Duplicate")]),
				HintGroup(vec![HintInfo::keys([Key::Shift], "Constrain to Axis")]),
				snapping_hints(document),
			]
		})
	}
}

/// The corners of the box the transform cage draws around the layers, in document space and in order around it.
fn box_around(layers: &[LayerNodeIdentifier], document: &DocumentMessageHandler) -> Option<[DVec2; 4]> {
	let metadata = document.metadata();
	let artwork: Vec<_> = layers.iter().copied().filter(not_artboard(document)).collect();

	if let Some(cage) = CageGeometry::around_layers(&artwork, &document.network_interface) {
		return Some((metadata.rendered_document_to_viewport.inverse() * cage.quad()).0);
	}

	// Without a cage to follow, the upright box around them in the document
	let as_rendered = |layer: &LayerNodeIdentifier| metadata.bounding_box_with_transform(*layer, metadata.transform_to_document_as_rendered(*layer));
	let bounds = layers.iter().filter_map(as_rendered).reduce(Quad::combine_bounds)?;
	Some(Quad::from_box(bounds).0)
}
