//! What the Select tool draws over the canvas: outlines, measurements, the transform cage, the pivot, and what the gesture under way adds.

use super::choosing::{not_artboard, shallowest_beside_selected};
use super::pointer_target::{PointerTarget, transform_cage};
use super::press::Press;
use super::{NestedSelectionBehavior, SelectToolData};
use crate::consts::{COLOR_OVERLAY_WHITE, PIVOT_CROSSHAIR_LENGTH, PIVOT_CROSSHAIR_LENGTH_OVERLAPPING};
use crate::messages::portfolio::document::guides::utility_types::GuideFocus;
use crate::messages::portfolio::document::overlays::document_view::DocumentView;
use crate::messages::portfolio::document::overlays::utility_functions::{WIREFRAME_OPACITY, layer_wireframes};
use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, RenderedLayers};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::tool::common_functionality::layer_origin::{self, FollowedOrigin};
use crate::messages::tool::common_functionality::measure;
use crate::messages::tool::common_functionality::pivot::{Pivot, PivotGizmo, PivotGizmoType};
use crate::messages::tool::common_functionality::shape_size::ShapeSize;
use crate::messages::tool::common_functionality::transformation_cage::CageGeometry;
use crate::messages::tool::common_functionality::utility_functions::text_bounding_box;
use crate::messages::tool::tool_messages::tool_prelude::*;
use graphene_std::renderer::{Quad, Rect};
use std::sync::Arc;

impl SelectToolData {
	pub(super) fn draw_overlays(&mut self, mut overlay_context: OverlayContext, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		self.follow_pointer(context, responses);

		let ToolActionMessageContext { document, input, pivot_gizmo, .. } = &*context;

		let selected_nodes = document.network_interface.selected_nodes();
		let selected_layers = selected_nodes.selected_visible_and_unlocked_layers(&document.network_interface);
		let artwork: Vec<_> = selected_layers.filter(not_artboard(document)).collect();

		// The pivot goes behind any origin it's at, so the pins there are drawn after it
		let pivot = pivot_gizmo.shown_position(document);
		let pivoted = pivot_gizmo.pivoted_layer(document);
		let origins_over_pivot = pivot.map(|pivot| layer_origin::overlapping_pivot(document, pivoted, pivot)).unwrap_or_default();
		layer_origin::draw_for_selected_layers(&mut overlay_context, document, pivoted, |layer| !origins_over_pivot.contains(&layer));

		if overlay_context.visibility_settings.selection_outline() {
			draw_outlines(&artwork, context.document, &mut overlay_context);
		}

		// Only highlight layers if the viewport is not being panned (middle mouse button is pressed)
		// TODO: Don't use `Key::MouseMiddle` directly, instead take it as a variable from the input mappings list like in all other places; or find a better way than checking the key state
		if !matches!(self.press, Some(Press::Area(_))) && !input.keyboard.get(Key::MouseMiddle as usize) {
			self.draw_hovered_layer(&artwork, context, &mut overlay_context);
		}

		// The cage would get in the way of a gizmo being dragged
		let cage = transform_cage(document, &artwork).filter(|_| !matches!(self.press, Some(Press::Gizmo { .. })));
		let shown_cage = cage.filter(|_| overlay_context.visibility_settings.transform_cage());
		let around_pivot = || pivot.and_then(|_| CageGeometry::around_selection(&document.network_interface));
		let moves_apart = pivot_gizmo.state.gizmo_type == PivotGizmoType::Individual;
		let followed = shown_cage.or_else(around_pivot).map(|cage| FollowedCage::new(cage, &artwork, moves_apart, document));

		if let Some((cage, followed)) = shown_cage.zip(followed.clone()) {
			let skew_edge = match &self.press {
				Some(Press::Cage(drag)) => drag.skewed_edge(),
				None if matches!(self.hovered.target, PointerTarget::Gizmo) => None,
				_ => cage.edge_with_skew_handles(input.mouse.position),
			};
			overlay_context.with_rendered_layers(move |overlay_context, rendered| {
				let cage = followed.in_render(rendered);
				cage.render_overlays(overlay_context, true);
				if let Some(edge) = skew_edge {
					cage.render_skew_gizmos(overlay_context, edge);
				}
			});
		}

		if let Some((position, followed)) = pivot.zip(followed) {
			// The crosshair reaches out past whatever else is drawn where the pivot is
			let on_cage_handle = shown_cage.is_some_and(|cage| cage.has_handle_over_pivot(position));
			let crosshair_length = if origins_over_pivot.is_empty() && !on_cage_handle {
				PIVOT_CROSSHAIR_LENGTH
			} else {
				PIVOT_CROSSHAIR_LENGTH_OVERLAPPING
			};

			let behind_pins = !origins_over_pivot.is_empty();
			let followed_pivot = FollowedPivot::new(position, pivot_gizmo, document);
			overlay_context.with_rendered_layers(move |overlay_context, rendered| {
				let cage = followed.in_render(rendered);
				let position = followed_pivot.in_render(&cage, &followed, rendered);

				let quad = cage.quad();
				overlay_context.pivot(position, (quad.top_left() - quad.top_right()).to_angle(), crosshair_length, behind_pins);
			});
			layer_origin::draw_for_selected_layers(&mut overlay_context, document, pivoted, |layer| origins_over_pivot.contains(&layer));
		}

		if let Some(Press::Layers(drag)) = &self.press {
			drag.draw_axes(context, &mut overlay_context);
		}
		if matches!(self.press, None | Some(Press::Gizmo { .. })) {
			self.gizmo_manager.draw(document, input, &mut overlay_context);
		}
		match &self.press {
			Some(Press::Area(area)) => area.draw(context, &mut overlay_context),
			Some(Press::Layers(drag)) => drag.draw_distance(document, &mut overlay_context),
			_ => {}
		}
	}

	/// Outlines the layer under the pointer that a click would select, and with Alt held, measures from the selected artwork to it or to a guide there.
	fn draw_hovered_layer(&self, artwork: &[LayerNodeIdentifier], context: &ToolActionMessageContext, overlay_context: &mut OverlayContext) {
		let ToolActionMessageContext { document, input, viewport, .. } = context;
		let metadata = document.metadata();
		let selected_nodes = document.network_interface.selected_nodes();

		// TODO: Don't use `Key::Alt` directly, instead take it as a variable from the input mappings list like in all other places
		let is_reshaping = matches!(&self.press, Some(Press::Cage(drag)) if !drag.is_turn());
		let measuring = overlay_context.visibility_settings.quick_measurement() && !is_reshaping && input.keyboard.get(Key::Alt as usize);
		let bounds_of_artwork = || {
			let bounds = artwork.iter().filter_map(|&layer| metadata.bounding_box_document(layer).map(Rect::from_box));
			bounds.reduce(Rect::combine_bounds)
		};

		// A guide under the pointer, locked or not, is measured to rather than any layer beneath it
		let hovered_guide = measuring.then(|| document.guides.guide_at(&DocumentView::of(document, viewport), input.mouse.position)).flatten();
		if let Some(guide) = hovered_guide
			&& let Some(selected_bounds) = bounds_of_artwork()
		{
			measure::overlay_to_guide(selected_bounds, guide.direction.across(), guide.position, metadata.document_to_viewport, overlay_context);
		}

		// Artboards are measured to, though they're not outlined
		let clicked = document.click_list_with_artboards(input, viewport).last();
		let Some(clicked) = clicked.filter(|&layer| !selected_nodes.selected_layers_contains(layer, metadata)) else {
			return;
		};
		let clicked_artboard = document.network_interface.is_artboard(&clicked.to_node(), &[]);

		// A press here would pick up a guide instead, so no layer is outlined
		let guide_takes_press = matches!(document.guides.focus(), Some(GuideFocus::Hovered(_)));
		let outlining = overlay_context.visibility_settings.hover_outline() && !clicked_artboard && !guide_takes_press;
		if !outlining && !measuring {
			return;
		}
		let chosen = match self.nested_selection_behavior {
			_ if clicked_artboard => None,
			NestedSelectionBehavior::Deepest => document.find_deepest(&[clicked]),
			NestedSelectionBehavior::Shallowest => shallowest_beside_selected(clicked, document),
		};
		let layer = chosen.unwrap_or(clicked);

		if outlining {
			draw_hover_outline(layer, WIREFRAME_OPACITY, document, overlay_context);

			// The one that a double-click then goes on to is outlined more faintly
			if self.nested_selection_behavior == NestedSelectionBehavior::Shallowest {
				let mut selected = selected_nodes.clone();
				selected.add_selected_nodes(vec![layer.to_node()]);
				let is_inside_selected = |layer: &LayerNodeIdentifier| layer.parent(metadata).is_some_and(|parent| selected.selected_layers_contains(parent, metadata));
				if let Some(deeper) = clicked.ancestors(metadata).filter(not_artboard(document)).find(is_inside_selected) {
					draw_hover_outline(deeper, WIREFRAME_OPACITY / 2., document, overlay_context);
				}
			}
		}

		// A layer that's part of the selection is measured to by what was clicked within it
		if measuring && hovered_guide.is_none() {
			let measured = if selected_nodes.selected_layers_contains(layer, metadata) { clicked } else { layer };
			if let Some((selected_bounds, hovered_bounds)) = bounds_of_artwork().zip(metadata.bounding_box_document(measured)) {
				measure::overlay(selected_bounds, Rect::from_box(hovered_bounds), metadata.document_to_viewport, overlay_context);
			}
		}
	}
}

fn draw_hover_outline(layer: LayerNodeIdentifier, opacity: f32, document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	if !layer.has_children(document.metadata()) {
		layer_wireframes(document, [layer], opacity, overlay_context);
	} else if let Some(bounds) = document.metadata().bounding_box_viewport(layer) {
		overlay_context.contrasting(opacity, |overlay_context| overlay_context.quad(Quad::from_box(bounds), Some(COLOR_OVERLAY_WHITE), None));
	}
}

/// Draws the wireframes of the selected layers, and dashed boxes around those that are text.
fn draw_outlines(artwork: &[LayerNodeIdentifier], document: &DocumentMessageHandler, overlay_context: &mut OverlayContext) {
	layer_wireframes(document, artwork.iter().copied(), WIREFRAME_OPACITY, overlay_context);

	for (layer, text_box) in artwork.iter().filter_map(|&layer| Some((layer, text_bounding_box(layer, document)?))) {
		let layer_to_viewport = document.metadata().transform_to_viewport(layer);
		let transformed_quad = layer_to_viewport * text_box;
		overlay_context.contrasting(WIREFRAME_OPACITY, |overlay_context| {
			overlay_context.follow_layer(layer, layer_to_viewport, move |overlay_context, movement| {
				overlay_context.dashed_quad(movement * transformed_quad, Some(COLOR_OVERLAY_WHITE), None, Some(7.), Some(5.), None);
			});
		});
	}
}

/// The pivot of the selection, with what it takes to place it in each render it's drawn over.
#[derive(Clone)]
struct FollowedPivot {
	/// Where it was in the viewport when the overlays were made.
	position: DVec2,
	/// Where it is in document space, for one that was dragged somewhere. That only goes along with the layers while they're moved, not while they're resized, turned, or skewed.
	stays_at: Option<DVec2>,
	/// A custom pivot, which may be at a reference point of the box around the selection.
	custom: Option<Pivot>,
	/// The origins that it's at the average of.
	origins: Vec<FollowedOrigin>,
}

impl FollowedPivot {
	fn new(position: DVec2, pivot_gizmo: &PivotGizmo, document: &DocumentMessageHandler) -> Self {
		Self {
			position,
			stays_at: pivot_gizmo.pivot.placed_in_document().filter(|_| pivot_gizmo.stays_put()),
			custom: pivot_gizmo.state.is_pivot().then(|| pivot_gizmo.pivot.clone()),
			origins: pivot_gizmo.pivoted_origins(document),
		}
	}

	/// Where it is in the viewport of the render, given the box around the selection there.
	fn in_render(&self, cage: &CageGeometry, followed: &FollowedCage, rendered: &RenderedLayers) -> DVec2 {
		if !self.origins.is_empty() {
			return self.origins.iter().map(|origin| origin.in_render(rendered).translation).sum::<DVec2>() / self.origins.len() as f64;
		}
		if let Some(on_cage) = self.custom.as_ref().and_then(|pivot| pivot.position_on(cage)) {
			return on_cage;
		}
		if let Some((stays_at, document_to_viewport)) = self.stays_at.zip(rendered.document_to_viewport()) {
			return document_to_viewport.transform_point2(stays_at);
		}
		followed.movement(rendered).transform_point2(self.position)
	}
}

/// The box around the selection, with what it takes to fit it to the selection in each render it's drawn over.
#[derive(Clone)]
struct FollowedCage {
	cage: CageGeometry,
	/// The first selected layer, or the one of its descendants that it moves with, and its transform to the viewport, as if the selection moves as one.
	followed: Option<(LayerNodeIdentifier, DAffine2)>,
	/// Everything selected if any of it can go otherwise than with the followed one, so that the box around it has to come from the same render:
	/// when it's resized by its own parameters, or each layer is transformed about its own origin.
	measured: Arc<[LayerNodeIdentifier]>,
}

impl FollowedCage {
	fn new(cage: CageGeometry, artwork: &[LayerNodeIdentifier], moves_apart: bool, document: &DocumentMessageHandler) -> Self {
		let metadata = document.metadata();
		let followed = artwork.first().map(|&layer| metadata.layer_to_follow(layer));

		let moves_apart = moves_apart && artwork.len() > 1;
		let is_measured = !cage.transform_tampered && (moves_apart || artwork.iter().any(|&layer| ShapeSize::of(layer, document).is_some()));
		let is_rendered = |layer: &LayerNodeIdentifier| document.network_interface.is_layer_visible(*layer);
		let with_descendants = |&layer: &LayerNodeIdentifier| std::iter::once(layer).chain(layer.descendants(metadata).filter(is_rendered));
		let measured = artwork.iter().filter(|_| is_measured).flat_map(with_descendants);

		Self {
			cage,
			followed: followed.map(|layer| (layer, metadata.transform_to_viewport(layer))),
			measured: measured.collect(),
		}
	}

	/// How far the selection has moved in the viewport as of the render.
	fn movement(&self, rendered: &RenderedLayers) -> DAffine2 {
		self.followed.map_or(DAffine2::IDENTITY, |(layer, layer_to_viewport)| rendered.movement(layer, layer_to_viewport))
	}

	fn in_render(&self, rendered: &RenderedLayers) -> CageGeometry {
		let cage = self.cage.moved_by(self.movement(rendered));
		let bounds = rendered.bounding_box(&self.measured, cage.transform).unwrap_or(cage.bounds);
		CageGeometry { bounds, ..cage }
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;
	use crate::test_utils::test_prelude::*;
	use graphene_std::renderer::RenderMetadata;

	/// The layers as the latest render has them.
	fn rendered_layers(editor: &EditorTestUtils) -> RenderedLayers {
		let metadata = editor.active_document().metadata();
		let click_targets = metadata.all_layers().filter_map(|layer| Some((layer.to_node(), metadata.click_targets(layer)?.to_vec())));
		let render_metadata = RenderMetadata {
			upstream_footprints: metadata.upstream_footprints.clone(),
			local_transforms: metadata.local_transforms.clone(),
			click_targets: click_targets.collect(),
			..Default::default()
		};
		RenderedLayers::new(&render_metadata, &HashMap::new(), None, metadata.rendered_document_to_viewport)
	}

	#[tokio::test]
	async fn the_cage_goes_around_layers_that_each_turned_in_place_as_the_render_has_them() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let mut layers = Vec::new();
		for x in [100., 400.] {
			editor.drag_tool(ToolType::Line, x, 100., x + 80., 120., ModifierKeys::empty()).await;
			layers.push(editor.get_selected_layer().await.unwrap());
		}
		editor.handle_message(DocumentMessage::SelectAllLayers).await;
		let around = |editor: &EditorTestUtils| CageGeometry::around_layers(&layers, &editor.active_document().network_interface).unwrap();
		let followed = FollowedCage::new(around(&editor), &layers, true, editor.active_document());

		for (&layer, x) in layers.iter().zip([100., 400.]) {
			let transform = DAffine2::from_scale_angle_translation(DVec2::ONE, std::f64::consts::FRAC_PI_2, DVec2::new(x, 100.));
			let (transform_in, skip_rerender) = (TransformIn::Local, false);
			editor
				.handle_message(GraphOperationMessage::TransformSet {
					layer,
					transform,
					transform_in,
					skip_rerender,
				})
				.await;
		}
		let (expected, cage) = (around(&editor).quad(), followed.in_render(&rendered_layers(&editor)).quad());
		assert!(
			cage.0.iter().zip(expected.0).all(|(corner, expected)| corner.distance(expected) < 1e-6),
			"{cage:?} rather than {expected:?}"
		);
	}

	#[tokio::test]
	async fn a_pivot_dragged_off_the_selection_goes_along_with_the_view_of_the_render() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 200., 200.).await;
		let layer = editor.get_selected_layer().await.unwrap();

		let place = DVec2::new(500., 300.);
		let mut pivot_gizmo = PivotGizmo::default();
		pivot_gizmo.pivot.place(place, editor.active_document());
		let document = editor.active_document();
		let position = document.metadata().document_to_viewport.transform_point2(place);
		let cage = CageGeometry::around_layers(&[layer], &document.network_interface).unwrap();
		let followed = FollowedCage::new(cage, &[layer], false, document);
		let followed_pivot = FollowedPivot::new(position, &pivot_gizmo, document);

		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(70., 30.) }).await;
		let rendered = rendered_layers(&editor);
		let shown = followed_pivot.in_render(&followed.in_render(&rendered), &followed, &rendered);
		assert!(shown.distance(position + DVec2::new(70., 30.)) < 1e-6, "{shown}");
	}

	#[tokio::test]
	async fn the_cage_of_resized_shapes_is_measured_without_hidden_layers() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 200., 200.).await;
		let hidden = editor.get_selected_layer().await.unwrap();
		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;
		let group = editor.get_selected_layer().await.unwrap();
		editor.draw_rect(300., 100., 400., 200.).await;
		let shape = editor.get_selected_layer().await.unwrap();

		for (is_hidden, expected) in [(false, vec![shape, group, hidden]), (true, vec![shape, group])] {
			if is_hidden {
				let node_id = hidden.to_node();
				editor.handle_message(NodeGraphMessage::ToggleVisibility { node_id, network_path: Vec::new() }).await;
			}
			let document = editor.active_document();
			let cage = CageGeometry::around_layers(&[shape, group], &document.network_interface).unwrap();
			assert_eq!(FollowedCage::new(cage, &[shape, group], false, document).measured.to_vec(), expected);
		}
	}

	#[tokio::test]
	async fn the_cage_of_a_shape_that_turned_flat_is_where_the_shape_is() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_ellipse(100., 100., 200., 180.).await;
		let layer = editor.get_selected_layer().await.unwrap();

		// Squashed along a diagonal, which rounding error leaves barely thicker than nothing, then turned
		let turned = |angle: f64| {
			let squashed = DAffine2::from_angle(0.7) * DAffine2::from_scale(DVec2::new(1., 0.)) * DAffine2::from_angle(-0.7);
			let transform = DAffine2::from_translation(DVec2::new(150., 140.)) * DAffine2::from_angle(angle) * squashed;
			let (transform_in, skip_rerender) = (TransformIn::Local, false);
			GraphOperationMessage::TransformSet {
				layer,
				transform,
				transform_in,
				skip_rerender,
			}
		};
		editor.handle_message(turned(0.)).await;
		let cage = CageGeometry::around_layers(&[layer], &editor.active_document().network_interface).unwrap();
		let followed = FollowedCage::new(cage, &[layer], false, editor.active_document());

		for angle in [0., 0.3] {
			editor.handle_message(turned(angle)).await;
			let [min, max] = editor.active_document().metadata().bounding_box_viewport(layer).unwrap();
			let quad = followed.in_render(&rendered_layers(&editor)).quad();
			let middle = quad.0.iter().sum::<DVec2>() / 4.;
			assert!(middle.distance((min + max) / 2.) < 1., "{quad:?} around {min} to {max}");
		}
	}
}
