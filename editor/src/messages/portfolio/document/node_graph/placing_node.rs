//! Placing a new node, which follows the pointer, drawn faded over the graph, until it's placed or canceled.

use super::document_node_definitions::{DefinitionIdentifier, resolve_document_node_type};
use super::graph_ui::{GraphName, GraphUiPart};
use super::node_graph_message_handler::NodeGraphMessageHandler;
use crate::consts::GRID_SIZE;
use crate::messages::input_mapper::utility_types::pointer::MouseKeys;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeNetworkInterface, NodeTemplate, NodeTypePersistentMetadata};
use crate::messages::prelude::*;
use crate::messages::tool::tool_messages::tool_prelude::Key;
use ::graph_ui::animation::Glided;
use ::graph_ui::wire::WireStyle;
use glam::{DVec2, IVec2};
use graph_craft::document::NodeId;

/// How far the pointer can move from where it pressed a button for that to still be a click with a shaky hand, rather than dragging a node out of it, in pixels.
const CLICK_ALLOWED_TRAVEL: f64 = 8.;

/// A new node following the pointer, kept out of the document until it's placed so that canceling it has nothing to undo.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacingNode {
	pub node_id: NodeId,
	/// What it was made from, for placing another like it, or `None` for a subgraph with nothing in it.
	node_type: Option<DefinitionIdentifier>,
	node_template: NodeTemplate,
	/// The network it will be added to.
	pub(super) network_path: Vec<NodeId>,
	/// A network of only this node, at the grid's origin, so it can be drawn and measured like any other.
	pub(super) preview: NodeNetworkInterface,
	/// The grid cell it's held over.
	pub(super) cell: IVec2,
	/// The press that will place it once released, if there's been one.
	press: Option<PlacingPress>,
	/// Whether the pointer has been over the graph yet, before which it doesn't auto-pan.
	entered_graph: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PlacingPress {
	Canvas,
	/// On the button it's being dragged out of, at this point in viewport space.
	Button {
		at: DVec2,
	},
}

impl PlacingNode {
	fn new(node_type: Option<DefinitionIdentifier>, network_path: &[NodeId]) -> Option<Self> {
		let node_template = match &node_type {
			Some(node_type) => resolve_document_node_type(node_type)?.default_node_template(),
			None => NodeTemplate::empty_subgraph(),
		};

		let node_id = NodeId::new();
		let mut preview = NodeNetworkInterface::default();
		preview.insert_node(node_id, node_template.clone(), &[]);

		Some(Self {
			node_id,
			node_type,
			node_template,
			network_path: network_path.to_vec(),
			preview,
			cell: IVec2::ZERO,
			press: None,
			entered_graph: false,
		})
	}

	/// Holds it at a point in node graph space, returning the grid cell it was brought from if that's another one.
	fn hold_at(&mut self, point: DVec2) -> Option<IVec2> {
		// By the middle of its first row, or by its thumbnail if it's a layer
		let is_layer = matches!(self.node_template.node_type_metadata, NodeTypePersistentMetadata::Layer(_));
		let held_by = if is_layer { DVec2::new(2., 1.) } else { DVec2::new(2.5, 1.) };

		let cell = (point / GRID_SIZE as f64 - held_by).round().as_ivec2();
		let previous_cell = std::mem::replace(&mut self.cell, cell);
		(previous_cell != cell).then_some(previous_cell)
	}

	/// The wire it would be inserted onto if placed where it is, with the index of its input the wire would feed.
	pub(super) fn wire_to_insert_on(&self, network_interface: &NodeNetworkInterface, wire_style: WireStyle) -> Option<(usize, InputConnector)> {
		let input = self.preview.first_exposed_input(&self.node_id, &[])?;
		self.preview.input_from_connector(&input, &[])?.as_value()?;

		let bounds = self.preview.node_bounding_box(&self.node_id, &[])?.map(|corner| corner + self.cell.as_dvec2() * GRID_SIZE as f64);
		let is_layer = self.preview.is_layer(&self.node_id, &[]);
		let wires = NodeGraphMessageHandler::wires_in(network_interface, &self.network_path);
		let wire = NodeGraphMessageHandler::wire_beneath(network_interface, wire_style, &self.network_path, bounds, is_layer, wires)?;

		Some((input.input_index(), wire))
	}
}

impl NodeGraphMessageHandler {
	/// Has a new node follow the pointer, starting from where it is now.
	pub(super) fn start_placing_node(
		&mut self,
		node_type: Option<DefinitionIdentifier>,
		network_interface: &NodeNetworkInterface,
		network_path: &[NodeId],
		ipp: &InputPreprocessorMessageHandler,
		viewport: &ViewportMessageHandler,
		responses: &mut VecDeque<Message>,
	) {
		self.cancel_placing_node(responses);

		let Some(mut placing_node) = PlacingNode::new(node_type.clone(), network_path) else {
			log::error!("Could not find the definition of {node_type:?} to place");
			return;
		};
		// A button still held is one it's being dragged out of, since a click only acts once released
		if ipp.mouse.mouse_keys.contains(MouseKeys::LEFT) {
			placing_node.press = Some(PlacingPress::Button { at: ipp.mouse.position });
		}
		self.placing_node = Some(placing_node);

		// It appears at the pointer, rather than gliding there
		self.hold_placing_node(network_interface, network_path, ipp, viewport, responses);
		responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::PlacingNode });
		responses.add(NodeGraphMessage::UpdateWireInsertionPreview);
		responses.add(NodeGraphMessage::UpdateHoveredConnector);
		self.update_node_graph_hints(responses);
	}

	/// Glides the node being placed to the pointer, returning whether that has its wire found anew.
	pub(super) fn move_placing_node(
		&mut self,
		network_interface: &NodeNetworkInterface,
		open_network_path: &[NodeId],
		ipp: &InputPreprocessorMessageHandler,
		viewport: &ViewportMessageHandler,
		responses: &mut VecDeque<Message>,
	) -> bool {
		let Some((node_id, cells_back)) = self.hold_placing_node(network_interface, open_network_path, ipp, viewport, responses) else {
			return false;
		};

		self.graph_ui.glide([(Glided::Node(node_id), cells_back.as_dvec2() * GRID_SIZE as f64)], responses);
		responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::PlacingNode });
		responses.add(NodeGraphMessage::UpdateWireInsertionPreview);
		true
	}

	/// Holds the node being placed at the pointer, returning it with how many grid cells back it came from if it moved. It stays in view at the graph's edge while the pointer is elsewhere,
	/// like on the button it came from.
	fn hold_placing_node(
		&mut self,
		network_interface: &NodeNetworkInterface,
		open_network_path: &[NodeId],
		ipp: &InputPreprocessorMessageHandler,
		viewport: &ViewportMessageHandler,
		responses: &mut VecDeque<Message>,
	) -> Option<(NodeId, IVec2)> {
		let placing_node = self.placing_node.as_mut()?;

		// Its network can go away or become read-only beneath it, as when an undo removes the subgraph it's in
		let network_path = placing_node.network_path.as_slice();
		let available = network_path == open_network_path && !network_interface.is_read_only(network_path);
		let Some(network_metadata) = network_interface.network_metadata(network_path).filter(|_| available) else {
			self.cancel_placing_node(responses);
			return None;
		};

		placing_node.entered_graph |= is_over_graph(ipp.mouse.position, viewport);

		let location = ipp.mouse.position.clamp(DVec2::ZERO, viewport.size().into_dvec2());
		let node_graph_to_viewport = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport;
		let previous_cell = placing_node.hold_at(node_graph_to_viewport.inverse().transform_point2(location))?;
		Some((placing_node.node_id, previous_cell - placing_node.cell))
	}

	/// Takes a press of the left button on the canvas, which places the node being placed once it's released.
	pub(super) fn press_placing_node(&mut self) {
		if let Some(placing_node) = &mut self.placing_node {
			placing_node.press = Some(PlacingPress::Canvas);
		}
	}

	/// Pans the graph while the pointer is past its edge, once the node being placed has been over the graph. That's only while it's dragged with the button held,
	/// since without that the pointer may be on its way to something else.
	pub(super) fn auto_pan_placing_node(&mut self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler, responses: &mut VecDeque<Message>) {
		let entered_graph = self.placing_node.as_ref().is_some_and(|placing_node| placing_node.entered_graph);
		if entered_graph && ipp.mouse.mouse_keys.contains(MouseKeys::LEFT) {
			self.auto_panning.setup_by_mouse_position(ipp, viewport, &auto_pan_messages(), responses);
		} else {
			self.auto_panning.stop(&auto_pan_messages(), responses);
		}
	}

	/// Ends the press that places the node being placed. Dragged out of its button, it's canceled by letting go before reaching the graph.
	pub(super) fn release_placing_node(&mut self, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler, responses: &mut VecDeque<Message>) {
		let Some(placing_node) = &mut self.placing_node else { return };
		let pointer = ipp.mouse.position;

		match placing_node.press.take() {
			// Released from another press, like the click that began placing it or a drag panning the graph
			None => return,
			// Hardly dragged at all, so it was a click on the button, which has it follow the pointer
			Some(PlacingPress::Button { at }) if at.distance(pointer) <= CLICK_ALLOWED_TRAVEL => return,
			Some(PlacingPress::Button { .. }) if !is_over_graph(pointer, viewport) => {
				self.cancel_placing_node(responses);
				return;
			}
			Some(_) => {}
		}

		let node_type = placing_node.node_type.clone();
		responses.add(NodeGraphMessage::FinishPlacingNode);
		if ipp.keyboard.get(Key::Alt as usize) {
			responses.add(NodeGraphMessage::StartPlacingNode { node_type });
		}
	}

	/// Adds the node being placed to the document where it's held, selected and inserted onto the wire beneath it, within a transaction already started.
	pub(super) fn insert_placed_node(&mut self, network_interface: &mut NodeNetworkInterface, wire_style: WireStyle, responses: &mut VecDeque<Message>) {
		let Some(placing_node) = self.placing_node.take() else { return };
		self.placing_node_ended(responses);

		let network_path = placing_node.network_path.as_slice();
		if network_interface.nested_network(network_path).is_none() || network_interface.is_read_only(network_path) {
			return;
		}

		let insertion = placing_node.wire_to_insert_on(network_interface, wire_style);
		let node_id = placing_node.node_id;
		let mut node_template = placing_node.node_template;
		if let Some(node_type) = &placing_node.node_type {
			Self::give_text_node_default_font(node_type, &mut node_template, responses);
		}

		network_interface.insert_node(node_id, node_template, network_path);
		network_interface.shift_node(&node_id, placing_node.cell, network_path);
		if let Some(selected_nodes) = network_interface.selected_nodes_mut(network_path) {
			selected_nodes.set_selected_nodes(vec![node_id]);
			responses.add(EventMessage::SelectionChanged);
		}

		if let Some((input_index, wire)) = insertion {
			network_interface.insert_node_between(&node_id, &wire, input_index, network_path);
			network_interface.connect_read_node_to_map(&node_id, network_path);
			responses.add(NodeGraphMessage::RunDocumentGraph);
		}
		responses.add(NodeGraphMessage::SendGraph);

		// A new subgraph has no name of its own yet
		if placing_node.node_type.is_none() {
			responses.add(NodeGraphMessage::BeginEditName { name: GraphName::Node(node_id) });
		}
	}

	/// Drops the node being placed, returning whether there was one.
	pub fn cancel_placing_node(&mut self, responses: &mut VecDeque<Message>) -> bool {
		let canceled = self.placing_node.take().is_some();
		if canceled {
			self.placing_node_ended(responses);
		}
		canceled
	}

	fn placing_node_ended(&mut self, responses: &mut VecDeque<Message>) {
		self.auto_panning.stop(&auto_pan_messages(), responses);
		self.clear_wire_insertion_preview(responses);
		responses.add(PortfolioMessage::UpdateGraphUi { part: GraphUiPart::All });
		responses.add(NodeGraphMessage::UpdateHoveredConnector);
		self.update_node_graph_hints(responses);
	}
}

fn auto_pan_messages() -> [Message; 2] {
	[
		NodeGraphMessage::PointerOutsideViewport { shift: Key::Shift }.into(),
		NodeGraphMessage::PointerMove { shift: Key::Shift }.into(),
	]
}

/// Whether a point in viewport space is over the node graph rather than the UI around it.
fn is_over_graph(point: DVec2, viewport: &ViewportMessageHandler) -> bool {
	point.cmpge(DVec2::ZERO).all() && point.cmple(viewport.size().into_dvec2()).all()
}
