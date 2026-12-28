mod animation;
mod name_field;
mod pointer;
mod reveal;

pub use name_field::{GraphName, GraphNameField, edited_name};
pub use pointer::{PointerHits, connector_under_pointer, tooltip_target};

use super::node_graph_message_handler::NodeGraphMessageHandler;
use super::utility_types::FrontendGraphDataType;
use crate::messages::portfolio::document::DocumentMessageHandler;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NetworkConnectorKey, NodeNetworkInterface, OutputConnector, Previewing};
use crate::messages::prelude::{Message, PortfolioMessage, Responses, ViewportMessageHandler};
use glam::DVec2;
use graph_craft::document::NodeId;
use graph_ui::GraphUiConfig;
use graph_ui::animation::{Glided, Glides};
use graph_ui::card::{Card, Connector, DataType, Selection};
use graph_ui::dot::Dot;
use graph_ui::error_badge::ErrorBadge;
use graph_ui::geometry::NodeGeometry;
use graph_ui::highlights::{self, Highlights, NodePart};
use graph_ui::layer::Layer;
use graph_ui::network_connector::{NetworkConnector, NetworkConnectorKind, network_connector_row_offset};
use graph_ui::placed::Placed;
use graph_ui::replicated_map::{Keyed, ReplicatedMap, ReplicatedMapEdit};
use graph_ui::scene::GraphUiSceneEdit;
use graph_ui::wire::{InputKey, OutputKey, Wire, WireInProgress, WireKey, WireStyle};
use pointer::TooltipTarget;
use reveal::GraphReveal;
use std::collections::{BTreeSet, HashMap, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectorKey {
	Input(InputConnector),
	Output(OutputConnector),
}

impl From<NetworkConnectorKey> for ConnectorKey {
	fn from(connector: NetworkConnectorKey) -> Self {
		match connector {
			NetworkConnectorKey::Import(index) => ConnectorKey::Output(OutputConnector::Import(index)),
			NetworkConnectorKey::Export(index) => ConnectorKey::Input(InputConnector::Export(index)),
		}
	}
}

impl From<ConnectorKey> for highlights::ConnectorKey {
	fn from(connector: ConnectorKey) -> Self {
		match connector {
			ConnectorKey::Input(input) => highlights::ConnectorKey::Input(input_key(input)),
			ConnectorKey::Output(output) => highlights::ConnectorKey::Output(output_key(output)),
		}
	}
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum GraphUiPart {
	All,
	NetworkConnectors,
	Errors,
	InsertionTarget,
	PlacingNode,
	Moved { nodes: Vec<NodeId> },
}

pub struct GraphUiSceneBuilder<'a> {
	network_interface: &'a NodeNetworkInterface,
	network_path: &'a [NodeId],
	node_graph_handler: &'a NodeGraphMessageHandler,
	selected_nodes: Vec<NodeId>,
	selected: Selection,
}

impl<'a> GraphUiSceneBuilder<'a> {
	pub fn of(document: &'a DocumentMessageHandler) -> Self {
		let network_interface = &document.network_interface;
		let network_path = document.breadcrumb_network_path();
		Self {
			network_interface,
			network_path,
			node_graph_handler: &document.node_graph_handler,
			selected_nodes: network_interface.selected_nodes_in_nested_network(network_path).unwrap_or_default().0,
			selected: if network_path == document.selection_network_path() {
				Selection::Active
			} else {
				Selection::Inactive
			},
		}
	}

	pub fn update(&self, part: GraphUiPart, scene: &mut GraphUiSceneEdit) {
		match part {
			GraphUiPart::All => {
				let dragging = self.network_interface.dragging(self.network_path);
				let glides = &self.node_graph_handler.graph_ui.glides;
				let (placing_card, placing_layer) = self.placing_node();
				replace_rows(self.cards(), placing_card, dragging, glides, &mut scene.settled.cards, &mut scene.moving.cards);
				replace_rows(self.layers(), placing_layer, dragging, glides, &mut scene.settled.layers, &mut scene.moving.layers);
				replace_rows(self.dots(), None, dragging, glides, &mut scene.settled.dots, &mut scene.moving.dots);
				place_wires(self.wires(), scene);
				scene.network_connectors.replace_all(self.network_connectors());
				scene.errors.replace_all(self.errors());
			}
			GraphUiPart::NetworkConnectors => scene.network_connectors.replace_all(self.network_connectors()),
			GraphUiPart::Errors => scene.errors.replace_all(self.errors()),
			GraphUiPart::InsertionTarget => self.update_insertion_target(scene),
			GraphUiPart::PlacingNode => {
				let (card, layer) = self.placing_node();
				card.into_iter().for_each(|card| scene.moving.cards.put(card));
				layer.into_iter().for_each(|layer| scene.moving.layers.put(layer));
			}
			GraphUiPart::Moved { nodes } => self.update_moved(scene, nodes),
		}
	}

	fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
		self.network_interface.nested_network(self.network_path).into_iter().flat_map(|network| network.nodes.keys().copied())
	}

	fn selection(&self, key: NodeId) -> Selection {
		if self.selected_nodes.contains(&key) { self.selected } else { Selection::None }
	}

	/// The node being placed, as a card or a layer, which is drawn from its own network since it isn't in the document yet.
	fn placing_node(&self) -> (Option<Placed<Card>>, Option<Placed<Layer>>) {
		let placing_node = self.node_graph_handler.placing_node.as_ref();
		let Some(placing_node) = placing_node.filter(|placing_node| placing_node.network_path == self.network_path) else {
			return (None, None);
		};

		let preview = GraphUiSceneBuilder {
			network_interface: &placing_node.preview,
			network_path: &[],
			node_graph_handler: self.node_graph_handler,
			selected_nodes: vec![placing_node.node_id],
			selected: Selection::Active,
		};
		let card = preview.card(placing_node.node_id).map(|Placed { cell, look }| Placed {
			cell: cell + placing_node.cell,
			look: Card { placing: true, ..look },
		});
		let layer = preview.layer(placing_node.node_id).map(|Placed { cell, look }| Placed {
			cell: cell + placing_node.cell,
			look: Layer { placing: true, ..look },
		});
		(card, layer)
	}

	fn cards(&self) -> Vec<Placed<Card>> {
		self.nodes().filter_map(|key| self.card(key)).collect()
	}

	fn card(&self, key: NodeId) -> Option<Placed<Card>> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		if network_interface.is_layer(&key, network_path) || network_interface.is_redirect_dot(&key, network_path) {
			return None;
		}
		let NodeGeometry { cell, shape, .. } = self.geometry(key)?;
		let name = network_interface.display_name(&key, network_path);
		let look = Card {
			key,
			shape,
			name,
			renaming: self.node_graph_handler.graph_ui.editing_name == Some(GraphName::Node(key)),
			icon: network_interface.node_icon(&key, network_path),
			primary_input: self.input(key, 0),
			primary_output: self.output(key, 0),
			secondary_inputs: (1..network_interface.number_of_inputs(&key, network_path)).filter_map(|index| self.input(key, index)).collect(),
			secondary_outputs: (1..network_interface.number_of_outputs(&key, network_path)).filter_map(|index| self.output(key, index)).collect(),
			selection: self.selection(key),
			visible: network_interface.is_visible(&key, network_path),
			previewed: network_interface.previewing(network_path).previews(key),
			placing: false,
		};
		Some(Placed { cell, look })
	}

	fn geometry(&self, key: NodeId) -> Option<NodeGeometry> {
		self.network_interface.with_layout(self.network_path, |layout| layout.geometry(&key)).flatten()
	}

	fn layers(&self) -> Vec<Placed<Layer>> {
		self.nodes().filter_map(|key| self.layer(key)).collect()
	}

	fn layer(&self, key: NodeId) -> Option<Placed<Layer>> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		if !network_interface.is_layer(&key, network_path) {
			return None;
		}
		let NodeGeometry { cell, chain_length, shape, .. } = self.geometry(key)?;
		let look = Layer {
			key,
			shape,
			chain_length,
			name: network_interface.display_name(&key, network_path),
			renaming: self.node_graph_handler.graph_ui.editing_name == Some(GraphName::Node(key)),
			has_left_input_wire: network_interface.has_left_input_wire(&key, network_path),
			primary_input: self.input(key, 0),
			primary_output: self.output(key, 0),
			secondary_input: (1..network_interface.number_of_inputs(&key, network_path)).find_map(|index| self.input(key, index)),
			primary_input_connected_to_layer: network_interface.primary_input_connected_to_layer(&key, network_path),
			primary_output_connected_to_layer: network_interface.primary_output_connected_to_layer(&key, network_path),
			visible: network_interface.is_visible(&key, network_path),
			read_only: network_interface.is_read_only(network_path),
			selection: self.selection(key),
			previewed: network_interface.previewing(network_path).previews(key),
			placing: false,
		};
		Some(Placed { cell, look })
	}

	fn dots(&self) -> Vec<Placed<Dot>> {
		self.nodes().filter_map(|key| self.dot(key)).collect()
	}

	fn dot(&self, key: NodeId) -> Option<Placed<Dot>> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		if !network_interface.is_redirect_dot(&key, network_path) {
			return None;
		}
		let input = self.input(key, 0);
		let output = self.output(key, 0);
		let NodeGeometry { cell, shape, .. } = self.geometry(key)?;
		let look = Dot {
			key,
			shape,
			data_type: output.as_ref().map_or(DataType::General, |output| output.data_type),
			wired: input.is_some_and(|input| input.connected) || output.is_some_and(|output| output.connected),
			selected: self.selected_nodes.contains(&key),
			previewed: network_interface.previewing(network_path).previews(key),
		};
		Some(Placed { cell, look })
	}

	fn wires(&self) -> Vec<Wire> {
		let inputs = self.network_interface.node_graph_input_connectors(self.network_path).into_iter();
		let target = self.insertion_target();
		inputs.flat_map(|input| self.input_wires(input, target)).chain(self.preview_wire()).collect()
	}

	fn input_wires(&self, input: InputConnector, target: Option<WireKey>) -> impl Iterator<Item = Wire> + '_ {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let wires = network_interface.input_wires(&input, network_path).into_iter();
		let outputs = wires.filter_map(move |wire| network_interface.upstream_output_connector(&wire, network_path));
		let to = input_key(input);
		outputs.enumerate().map(move |(item, output)| self.wire_row(WireKey::Input { input: to, item }, output, to, target))
	}

	fn preview_wire(&self) -> Option<Wire> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let input = InputConnector::Export(0);

		let Previewing::Yes { previewed } = network_interface.previewing(network_path) else { return None };

		if network_interface.upstream_output_connector(&input, network_path) == Some(previewed.to_connector()) {
			return None;
		}
		Some(self.wire_row(WireKey::Preview, previewed.to_connector(), input_key(input), None))
	}

	fn wire_row(&self, key: WireKey, output: OutputConnector, to: InputKey, target: Option<WireKey>) -> Wire {
		let output_type = self.network_interface.output_type(&output, self.network_path);
		Wire {
			key,
			from: output_key(output),
			to,
			data_type: data_type(output_type.displayed_type()),
			list: output_type.is_list(),
			insertion_target: Some(key) == target,
		}
	}

	fn insertion_target(&self) -> Option<WireKey> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let wire = self.node_graph_handler.wire_insertion_preview?;
		let input = network_interface.fed_input(&wire, network_path);
		let item = network_interface.input_wires(&input, network_path).iter().position(|shown| *shown == wire)?;
		Some(WireKey::Input { input: input_key(input), item })
	}

	fn network_connectors(&self) -> Vec<NetworkConnector> {
		[NetworkConnectorKind::Import, NetworkConnectorKind::Export]
			.into_iter()
			.flat_map(|kind| self.network_connectors_of(kind))
			.collect()
	}

	fn network_connectors_of(&self, kind: NetworkConnectorKind) -> Vec<NetworkConnector> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let count = match kind {
			NetworkConnectorKind::Import => network_interface.number_of_imports(network_path),
			NetworkConnectorKind::Export => network_interface.number_of_exports(network_path),
		};
		let row = |key: NetworkConnectorKey, position: DVec2, connector: Option<Connector>| NetworkConnector {
			key,
			position: position.as_ivec2(),
			connector,
			editable: !network_path.is_empty(),
			renaming: self.node_graph_handler.graph_ui.editing_name == Some(GraphName::NetworkConnector(key)),
		};
		let named = (0..count).filter_map(|index| {
			let key = NetworkConnectorKey::new(kind, index);
			Some(row(key, self.position(key.into())?, Some(self.connector(key.into())?)))
		});
		let empty = network_interface.empty_import_export_connectors(kind == NetworkConnectorKind::Import, network_path);
		named
			.chain(empty.into_iter().map(|(index, position)| row(NetworkConnectorKey::new(kind, index), position, None)))
			.collect()
	}

	fn errors(&self) -> Vec<ErrorBadge> {
		let errors = self.node_graph_handler.node_graph_errors(self.network_interface, self.network_path);
		errors.into_iter().map(|(key, text)| ErrorBadge { key, text }).collect()
	}

	fn update_moved(&self, scene: &mut GraphUiSceneEdit, nodes: Vec<NodeId>) {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let downstream_layers = nodes.iter().filter_map(|node| network_interface.downstream_layer_for_chain_node(node, network_path));
		let rows: BTreeSet<NodeId> = nodes.iter().copied().chain(downstream_layers).collect();
		self.place_node_rows(rows, scene);
		scene.network_connectors.replace_all(self.network_connectors());
		place_wires(all_wires(scene), scene);
	}

	fn place_node_rows(&self, nodes: impl IntoIterator<Item = NodeId>, scene: &mut GraphUiSceneEdit) {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let dragging = network_interface.dragging(network_path);
		let glides = &self.node_graph_handler.graph_ui.glides;
		for node in nodes {
			let Some(NodeGeometry { cell, chain_length, .. }) = self.geometry(node) else { continue };

			let placed = replace_row(node, dragging, glides, &mut scene.settled.cards, &mut scene.moving.cards, |card| {
				(card.cell != cell).then(|| Placed { cell, look: card.look.clone() })
			}) || replace_row(node, dragging, glides, &mut scene.settled.layers, &mut scene.moving.layers, |layer| {
				let has_left_input_wire = network_interface.has_left_input_wire(&node, network_path);
				let changed = (layer.cell, layer.look.chain_length, layer.look.has_left_input_wire) != (cell, chain_length, has_left_input_wire);
				let look = || Layer {
					chain_length,
					has_left_input_wire,
					..layer.look.clone()
				};
				changed.then(|| Placed { cell, look: look() })
			}) || replace_row(node, dragging, glides, &mut scene.settled.dots, &mut scene.moving.dots, |dot| {
				(dot.cell != cell).then(|| Placed { cell, look: dot.look.clone() })
			});
			if !placed {
				self.put_node_rows(node, dragging, scene);
			}
		}
	}

	fn put_node_rows(&self, node: NodeId, dragging: bool, scene: &mut GraphUiSceneEdit) {
		let glides = &self.node_graph_handler.graph_ui.glides;
		if let Some(card) = self.card(node) {
			place_row(card, dragging, glides, &mut scene.settled.cards, &mut scene.moving.cards);
		}
		if let Some(layer) = self.layer(node) {
			place_row(layer, dragging, glides, &mut scene.settled.layers, &mut scene.moving.layers);
		}
		if let Some(dot) = self.dot(node) {
			place_row(dot, dragging, glides, &mut scene.settled.dots, &mut scene.moving.dots);
		}
	}

	fn input(&self, node: NodeId, index: usize) -> Option<Connector> {
		self.connector(ConnectorKey::Input(InputConnector::node_at_index(node, index)))
	}

	fn output(&self, node: NodeId, index: usize) -> Option<Connector> {
		self.connector(ConnectorKey::Output(OutputConnector::node(node, index)))
	}

	fn connector(&self, key: ConnectorKey) -> Option<Connector> {
		let (network_interface, network_path) = (self.network_interface, self.network_path);
		let (name, connector_type, connected) = match key {
			ConnectorKey::Input(input) => network_interface.graph_ui_input(&input, network_path),
			ConnectorKey::Output(output) => network_interface.graph_ui_output(&output, network_path),
		}?;
		Some(Connector {
			index: match key {
				ConnectorKey::Input(input) => input.input_index(),
				ConnectorKey::Output(output) => output.index(),
			} as u32,
			name,
			data_type: data_type(connector_type.displayed_type()),
			connected,
		})
	}

	fn position(&self, key: ConnectorKey) -> Option<DVec2> {
		match key {
			ConnectorKey::Input(input) => self.network_interface.input_position(&input, self.network_path),
			ConnectorKey::Output(output) => self.network_interface.output_position(&output, self.network_path),
		}
	}

	fn update_insertion_target(&self, scene: &mut GraphUiSceneEdit) {
		let target = self.insertion_target();
		let wires = all_wires(scene).into_iter().map(|wire| Wire {
			insertion_target: Some(wire.key) == target,
			..wire
		});
		place_wires(wires.collect(), scene);
	}
}

/// Whether a row is drawn with the settled rows beneath everything moving.
fn stays<T: Keyed<Key = NodeId> + PartialEq>(row: &Placed<T>, dragging: bool, glides: &Glides, settled: &ReplicatedMap<Placed<T>>) -> bool {
	// A row restyled in place during a drag, like a layer with its chain area growing over the nodes in it, stays beneath them
	!glides.rows.contains_key(&Glided::Node(row.key())) && (!dragging || settled.get(&row.key()).is_some_and(|settled_row| settled_row.cell == row.cell))
}

/// Replaces all rows, with `placing` being one that's always drawn over the settled rows.
fn replace_rows<T: Keyed<Key = NodeId> + PartialEq>(
	rows: Vec<Placed<T>>,
	placing: Option<Placed<T>>,
	dragging: bool,
	glides: &Glides,
	settled: &mut ReplicatedMapEdit<Placed<T>>,
	moving: &mut ReplicatedMapEdit<Placed<T>>,
) {
	let (still, moved): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| stays(row, dragging, glides, settled));
	settled.replace_all(still);
	moving.replace_all(moved.into_iter().chain(placing));
}

fn place_row<T: Keyed<Key = NodeId> + PartialEq>(row: Placed<T>, dragging: bool, glides: &Glides, settled: &mut ReplicatedMapEdit<Placed<T>>, moving: &mut ReplicatedMapEdit<Placed<T>>) {
	let key = row.key();
	if stays(&row, dragging, glides, settled) {
		moving.remove(&key);
		settled.put(row);
	} else {
		settled.remove(&key);
		moving.put(row);
	}
}

fn replace_row<T: Keyed<Key = NodeId> + PartialEq>(
	node: NodeId,
	dragging: bool,
	glides: &Glides,
	settled: &mut ReplicatedMapEdit<Placed<T>>,
	moving: &mut ReplicatedMapEdit<Placed<T>>,
	replaced: impl FnOnce(&Placed<T>) -> Option<Placed<T>>,
) -> bool {
	let Some(row) = moving.get(&node).or_else(|| settled.get(&node)) else { return false };
	if let Some(row) = replaced(row) {
		place_row(row, dragging, glides, settled, moving);
	}
	true
}

fn all_wires(scene: &GraphUiSceneEdit) -> Vec<Wire> {
	scene.settled.wires.iter().chain(scene.moving.wires.iter()).cloned().collect()
}

fn place_wires(wires: Vec<Wire>, scene: &mut GraphUiSceneEdit) {
	let settled = |node: NodeId| scene.settled.cards.get(&node).is_some() || scene.settled.layers.get(&node).is_some() || scene.settled.dots.get(&node).is_some();
	let between_settled_nodes = |wire: &Wire| match (wire.from, wire.to) {
		(OutputKey::Node { node: from, .. }, InputKey::Node { node: to, .. }) => settled(from) && settled(to),
		_ => false,
	};
	let (tiled, loose): (Vec<Wire>, Vec<Wire>) = wires.into_iter().partition(|wire| !wire.insertion_target && between_settled_nodes(wire));
	scene.settled.wires.replace_all(tiled);
	scene.moving.wires.replace_all(loose);
}

#[derive(Clone, Debug, Default)]
pub struct GraphUiState {
	highlights: Highlights,
	glides: Glides,
	reveal: GraphReveal,
	animating: bool,
	pub(super) time: f64,
	tooltip: Option<(Option<TooltipTarget>, String, String)>,
	pub(super) editing_name: Option<GraphName>,
	name_field: Option<(GraphName, GraphNameField)>,
	error_text_sizes: HashMap<String, DVec2>,
}

impl GraphUiState {
	pub fn change_highlights(&mut self, change: impl FnOnce(&mut Highlights), responses: &mut VecDeque<Message>) {
		let mut highlights = self.highlights.clone();
		change(&mut highlights);
		if self.highlights != highlights {
			self.start_grows(&mut highlights);
			self.highlights = highlights;
			self.follow_animations(responses);
			responses.add(PortfolioMessage::SubmitActiveGraphRender);
		}
	}
}

pub fn config(document: &DocumentMessageHandler, viewport: &ViewportMessageHandler, wire_style: WireStyle) -> Option<GraphUiConfig> {
	let node_graph_handler = &document.node_graph_handler;
	let graph_metadata = document.network_interface.network_metadata(document.breadcrumb_network_path());
	let visible = document.graph_view_overlay_open || node_graph_handler.graph_ui.reveal.animation().is_some();
	graph_metadata.filter(|_| visible).map(|metadata| {
		let navigation = &metadata.persistent_metadata.navigation_metadata;
		// The stored transform isn't kept up to date while the closed graph fades out, as the rulers return and move the viewport
		let view = match document.graph_view_overlay_open {
			true => navigation.node_graph_to_viewport,
			false => document
				.navigation_handler
				.calculate_offset_transform(viewport.center_in_viewport_space().into(), &navigation.node_graph_ptz),
		};
		GraphUiConfig {
			view,
			fade_artwork: document.graph_fade_artwork_percentage / 100.,
			wire_in_progress: wire_in_progress(node_graph_handler),
			reorder_bar: reorder_bar(document),
			box_selection: node_graph_handler
				.box_selection
				.filter(|(_, dragged)| *dragged)
				.map(|(corners, _)| corners.map(|corner| view.transform_point2(corner).max(DVec2::ZERO).floor())),
			highlights: node_graph_handler.graph_ui.highlights.clone(),
			wire_style,
			glides: node_graph_handler.graph_ui.glides.clone(),
			reveal: node_graph_handler.graph_ui.reveal.animation(),
		}
	})
}

fn reorder_bar(document: &DocumentMessageHandler) -> Option<(NetworkConnectorKind, DVec2)> {
	let node_graph_handler = &document.node_graph_handler;
	let index = node_graph_handler.end_index?;
	let kind = if node_graph_handler.reordering_import.is_some() {
		NetworkConnectorKind::Import
	} else if node_graph_handler.reordering_export.is_some() {
		NetworkConnectorKind::Export
	} else {
		return None;
	};
	let (imports, exports) = document.network_interface.import_export_position(document.breadcrumb_network_path())?;
	let first_row_center = match kind {
		NetworkConnectorKind::Import => imports,
		NetworkConnectorKind::Export => exports,
	};
	Some((kind, first_row_center.as_dvec2() + DVec2::new(0., network_connector_row_offset(index))))
}

fn wire_in_progress(node_graph_handler: &NodeGraphMessageHandler) -> Option<WireInProgress> {
	Some(WireInProgress {
		ends: node_graph_handler.wire_in_progress_ends?,
		data_type: data_type(node_graph_handler.wire_in_progress_type),
	})
}

fn output_key(output: OutputConnector) -> OutputKey {
	match output {
		OutputConnector::Node { node_id, output_index } => OutputKey::Node { node: node_id, index: output_index },
		OutputConnector::Import(index) => OutputKey::Import(index),
	}
}

fn input_key(input: InputConnector) -> InputKey {
	match input {
		InputConnector::Node { node_id, input_index } => InputKey::Node { node: node_id, index: input_index },
		InputConnector::Export(index) => InputKey::Export(index),
	}
}

fn data_type(data_type: FrontendGraphDataType) -> DataType {
	match data_type {
		FrontendGraphDataType::General => DataType::General,
		FrontendGraphDataType::Number => DataType::Number,
		FrontendGraphDataType::Artboard => DataType::Artboard,
		FrontendGraphDataType::Graphic => DataType::Graphic,
		FrontendGraphDataType::Vector => DataType::Vector,
		FrontendGraphDataType::Sampler => DataType::Sampler,
		FrontendGraphDataType::Typography => DataType::Typography,
		FrontendGraphDataType::Invalid => DataType::Invalid,
	}
}
