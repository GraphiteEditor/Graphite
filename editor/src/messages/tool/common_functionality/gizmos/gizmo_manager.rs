use super::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, SHAPES, ShapeGizmo, ShapeSource, is_invertible};
use super::shape_gizmos::handles::{is_path_edited, pointer_is_near};
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::portfolio::document::graph_operation::transform_utils::get_current_transform;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::utility_functions::pointer_label;
use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, RenderedLayers};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::edit_target::{EditTarget, Insertion};
use crate::messages::tool::common_functionality::graph_modification_utils::{NodeGraphLayer, ProtoNodeParameters};
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use glam::{DAffine2, DVec2};
use graph_craft::ProtoNodeIdentifier;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::transform_nodes::transform;
use graphene_std::vector::generator_nodes::ellipse;

/// A layer with a shape that has gizmos, as the document has it.
#[derive(Clone, Debug)]
struct ShapeLayer {
	layer: LayerNodeIdentifier,
	/// The node that generates the shape.
	node: NodeId,
	identifier: ProtoNodeIdentifier,
	shape: Box<dyn ShapeGizmo>,
}

impl ShapeLayer {
	fn of(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<Self> {
		let node_graph_layer = NodeGraphLayer::new(layer, &document.network_interface);
		let identifiers = SHAPES.each_ref().map(|(identifier, _)| identifier.clone());
		let (index, node) = node_graph_layer.first_upstream_node_of(&identifiers)?;
		let identifier = identifiers[index].clone();

		let parameters = node_graph_layer.find_node_parameters(identifier.clone())?;
		let bounds = document.metadata().bounding_box_with_transform(layer, DAffine2::IDENTITY);
		let shape = read_shape(&identifier, ShapeSource { parameters, bounds })?;
		Some(Self { layer, node, identifier, shape })
	}

	/// The inputs of all that dragging a handle can change, which is the shape's node and the layer's Transform node, if it has one.
	fn inputs(&self, document: &DocumentMessageHandler) -> [Option<Vec<NodeInput>>; 2] {
		let shape = document.network_interface.document_network().nodes.get(&self.node).map(|node| &node.inputs);
		let transform = NodeGraphLayer::new(self.layer, &document.network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(transform::IDENTIFIER));
		[shape, transform].map(|inputs| inputs.cloned())
	}

	/// The shape as the render has it, and that render's transform from the layer's space to the viewport.
	fn in_render(&self, rendered: &RenderedLayers) -> Option<(Box<dyn ShapeGizmo>, DAffine2)> {
		let (to_viewport, _) = rendered.layer(self.layer)?;
		let parameters = ProtoNodeParameters::new(self.identifier.clone(), rendered.shape_inputs(self.node)?);
		let bounds = rendered.bounding_box(&[self.layer], to_viewport);
		Some((read_shape(&self.identifier, ShapeSource { parameters, bounds })?, to_viewport))
	}
}

fn read_shape(identifier: &ProtoNodeIdentifier, source: ShapeSource) -> Option<Box<dyn ShapeGizmo>> {
	let (_, read) = SHAPES.iter().find(|(shape, _)| shape == identifier)?;
	read(&source)
}

/// The handle under the pointer or being dragged.
#[derive(Clone, Debug)]
struct HeldHandle {
	/// The shape it's on, which is kept as it was when a drag began.
	on: ShapeLayer,
	handle: GizmoHandle,
	drag: Option<GizmoDrag>,
	/// The inputs of the shape's node as the drag began, and those of the layer's Transform node.
	inputs_before: [Option<Vec<NodeInput>>; 2],
}

/// Finds, draws, and drags the handles that change the parameters of selected shapes.
///
/// Each kind of shape says where its handles are and what dragging them does by its [`ShapeGizmo`].
#[derive(Clone, Debug, Default)]
pub struct GizmoManager {
	/// The selected shapes that the pointer has come to, which show their handles.
	shapes: Vec<ShapeLayer>,
	held: Option<HeldHandle>,
}

impl GizmoManager {
	/// The nodes that shapes are made by, which the gizmos change the parameters of.
	pub fn edit_target() -> EditTarget {
		let shapes = SHAPES.iter().map(|(identifier, _)| identifier.clone()).chain([ellipse::IDENTIFIER]);
		EditTarget::FirstApplicable(shapes.map(|identifier| EditTarget::proto_node(identifier, Insertion::Never)).collect())
	}

	/// Finds the selected shapes to show handles on, and the handle that a press would take hold of.
	pub fn hover(&mut self, pointer: DVec2, document: &DocumentMessageHandler) {
		let network_interface = &document.network_interface;
		let selected_nodes = network_interface.selected_nodes();
		let layers = selected_nodes.selected_visible_and_unlocked_layers(network_interface);

		// The parameters of a shape with an edited path would leave those edits behind
		let editable = layers.filter(|&layer| pointer_is_near(layer, document, pointer) && !is_path_edited(layer, document));
		self.shapes = editable.filter_map(|layer| ShapeLayer::of(layer, document)).collect();

		let within_reach = self.shapes.iter().flat_map(|shape_layer| {
			let to_viewport = document.metadata().transform_to_viewport(shape_layer.layer);
			let handles = handles_of(&*shape_layer.shape, to_viewport, pointer).filter(|handle| handle.has_room);
			handles.filter_map(move |handle| Some((handle.reached_from(pointer)?, shape_layer, handle)))
		});

		// Of those equally near, this is the first of the topmost shape's
		let nearest = within_reach.min_by(|(a, ..), (b, ..)| a.total_cmp(b));
		self.held = nearest.map(|(_, on, handle)| HeldHandle {
			on: on.clone(),
			handle,
			drag: None,
			inputs_before: [None, None],
		});
	}

	/// Whether the layer is a line or arrow with handles on its ends.
	pub fn has_line_ends(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> bool {
		!is_path_edited(layer, document) && ShapeLayer::of(layer, document).is_some_and(|shape_layer| shape_layer.shape.is_line())
	}

	/// Whether a handle is under the pointer or being dragged.
	pub fn is_held(&self) -> bool {
		self.held.is_some()
	}

	/// The layer with the end of its line held, which moves with the end.
	pub fn held_line(&self) -> Option<LayerNodeIdentifier> {
		self.held.as_ref().filter(|held| held.on.shape.is_line()).map(|held| held.on.layer)
	}

	/// The cursor for the handle under the pointer.
	pub fn cursor(&self) -> Option<MouseCursorIcon> {
		self.held.as_ref().map(|held| held.handle.cursor.clone())
	}

	/// Begins to drag the handle under the pointer.
	pub fn begin_drag(&mut self, view: SnapView) {
		let Some(held) = &mut self.held else { return };
		held.inputs_before = held.on.inputs(view.document);
		held.drag = Some(GizmoDrag::new(held.on.layer, held.on.node, held.handle.id, held.handle.position, view));
	}

	/// Changes the shape as the pointer asks by dragging its handle.
	pub fn drag(&mut self, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		let Some(held) = &mut self.held else { return };
		let Some(drag) = &mut held.drag else { return };

		drag.follow_turn(view);
		held.handle.id = held.on.shape.drag(drag, view, snap_session, responses);
		responses.add(NodeGraphMessage::RunDocumentGraph);

		let engaged = snap_session.shown().and_then(|shown| shown.outcome.engaged_candidates().next());
		drag.snapped_to = engaged.map(|candidate| candidate.key.identity[0]);
	}

	/// Whether the shape is just as it was when the drag began, up to rounding error.
	pub fn is_unchanged(&self, document: &DocumentMessageHandler) -> bool {
		let Some(held) = &self.held else { return false };
		let [shape, transform] = held.on.inputs(document);
		let [shape_before, transform_before] = &held.inputs_before;

		// The drag adds a Transform node where there was none, which is as good as none once the shape is back in place
		let is_in_place = match (&transform, transform_before) {
			(Some(transform), None) => get_current_transform(transform).abs_diff_eq(DAffine2::IDENTITY, 1e-9),
			_ => are_same_inputs(&transform, transform_before),
		};
		is_in_place && are_same_inputs(&shape, shape_before)
	}

	/// Lets go of the handle being dragged if its layer has been deselected, hidden, or locked, which leaves the shape as it is.
	pub fn let_go_of_deselected(&mut self, document: &DocumentMessageHandler) {
		self.held.take_if(|held| !document.network_interface.selected_editable_layers().contains(&held.on.layer));
	}

	/// Lets go of whatever is held.
	pub fn release(&mut self) {
		*self = Self::default();
	}

	/// Draws the handles where they are in each render that the overlays are shown over.
	/// While one is held that's the only shape to show any, and while it's dragged they're hidden besides it.
	pub fn draw(&self, document: &DocumentMessageHandler, input: &InputPreprocessorMessageHandler, overlay_context: &mut OverlayContext) {
		let Some(held) = &self.held else {
			for shape_layer in &self.shapes {
				draw_shape(shape_layer.clone(), None, document, input, overlay_context);
			}
			return;
		};

		let Some(shape_layer) = ShapeLayer::of(held.on.layer, document) else { return };
		let label = shape_layer.shape.label(held.handle.id);
		draw_shape(shape_layer, Some((held.handle.id, held.drag.clone())), document, input, overlay_context);

		if let Some((name, value, unit)) = label {
			let rounded = (value * 100.).round() / 100.;
			pointer_label(&format!("{name}: {rounded}{unit}"), input, overlay_context);
		}
	}
}

fn are_same_inputs(a: &Option<Vec<NodeInput>>, b: &Option<Vec<NodeInput>>) -> bool {
	match (a, b) {
		(Some(a), Some(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| is_same_input(a, b)),
		_ => a.is_none() && b.is_none(),
	}
}

/// Whether the inputs have the same value, up to rounding error.
fn is_same_input(a: &NodeInput, b: &NodeInput) -> bool {
	let is_same = |a: f64, b: f64| (a - b).abs() <= 1e-9 * a.abs().max(1.);
	match (a.as_value(), b.as_value()) {
		(Some(TaggedValue::Number(a)), Some(TaggedValue::Number(b))) => is_same(*a, *b),
		(Some(TaggedValue::DVec2(a)), Some(TaggedValue::DVec2(b))) => is_same(a.x, b.x) && is_same(a.y, b.y),
		(Some(TaggedValue::BoxCorners(a)), Some(TaggedValue::BoxCorners(b))) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| is_same(*a, *b)),
		_ => a == b,
	}
}

/// The shape's handles, of which one squashed flat has none unless it's a line.
fn handles_of(shape: &dyn ShapeGizmo, to_viewport: DAffine2, pointer: DVec2) -> impl Iterator<Item = GizmoHandle> + use<> {
	let has_handles = shape.is_line() || is_invertible(to_viewport);
	has_handles.then(|| shape.handles(to_viewport, pointer)).into_iter().flatten()
}

fn draw_shape(shape_layer: ShapeLayer, held: Option<(HandleId, Option<GizmoDrag>)>, document: &DocumentMessageHandler, input: &InputPreprocessorMessageHandler, overlay_context: &mut OverlayContext) {
	let current_to_viewport = document.metadata().transform_to_viewport(shape_layer.layer);
	let pointer = input.mouse.position;

	overlay_context.with_rendered_layers(move |overlay_context, rendered| {
		let (shape, to_viewport) = shape_layer.in_render(rendered).unwrap_or_else(|| (shape_layer.shape.clone(), current_to_viewport));

		if let Some((id, drag)) = &held {
			shape.draw_guides(*id, drag.as_ref(), to_viewport, overlay_context);
		}

		// The held one goes over any that it meets
		let mut handles: Vec<_> = handles_of(&*shape, to_viewport, pointer).collect();
		handles.sort_by_key(|handle| held.as_ref().is_some_and(|(id, _)| *id == handle.id));
		for handle in handles {
			let (is_held, is_shown) = match &held {
				Some((id, drag)) if *id == handle.id => (true, drag.is_some() || handle.has_room),
				Some((id, drag)) => (false, drag.is_none() && handle.has_room && !shape.hides_beside(*id, handle.id)),
				None => (false, handle.has_room),
			};
			if is_shown {
				handle.draw(is_held, overlay_context);
			}
		}
	});
}
