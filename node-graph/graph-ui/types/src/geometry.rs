use crate::card::{Card, Connector};
use crate::dot::Dot;
use crate::layer::Layer;
use crate::metrics::{
	CARD_NAME_LEFT, CARD_NAME_MAX_WIDTH, CLICK_RADIUS, GRID_SIZE, INPUT_CONNECTOR_OFFSET, LAYER_BUTTON_SIZE, LAYER_CLICK_RADIUS, LAYER_DETAILS_MARGIN, LAYER_GRIP_WIDTH, LAYER_LEFT_MARGIN,
	LAYER_NAME_LEFT, LAYER_THUMBNAIL_IMAGE_INSET, LAYER_THUMBNAIL_MARGIN, LAYER_THUMBNAIL_WIDTH, OUTPUT_CONNECTOR_OFFSET, PORT_CLICK_RADIUS, SIDE_PORT_HALF_HEIGHT, SIDE_PORT_INWARD_REACH,
	SIDE_PORT_OUTWARD_REACH, STACK_ANCHOR_DISTANCE, STACK_CONNECTOR_SIZE, STACK_PORT_HALF_SIZE, WAYPOINT_GUTTER_OFFSET, WAYPOINT_GUTTER_RADIUS, WAYPOINT_HALF_SIZE,
};
use crate::network_connector::{NetworkConnector, NetworkConnectorKey};
use crate::placed::Placed;
use crate::replicated_map::ReplicatedMap;
use crate::scene::Rows;
use crate::wire::{InputKey, OutputKey, Wire};
use core_types::uuid::NodeId;
use glam::{DVec2, IVec2, UVec2};
use graph_layout::{CHAIN_WIDTH, NodeKind};
use graphene_hash::CacheHash;
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, CacheHash)]
pub struct NodeShape {
	pub size: UVec2,
	pub exposed_inputs: Arc<[usize]>,
	pub outputs: u32,
	pub primary_output_hidden: bool,
	pub name_width: f64,
	pub locked: bool,
}

impl NodeShape {
	fn inputs(&self) -> u32 {
		self.exposed_inputs.len() as u32
	}

	fn primary_input_hidden(&self) -> bool {
		self.exposed_inputs.first().is_some_and(|first| *first != 0)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
	Body,
	Input(u32),
	Output(u32),
	Visibility,
	Lock,
	Grip,
	Name,
}

#[derive(Clone, Copy, Debug)]
pub struct PartTarget {
	pub min: DVec2,
	pub max: DVec2,
	pub corner_radius: f64,
	pub part: Part,
}

impl PartTarget {
	fn around(center: DVec2, half_size: DVec2, corner_radius: f64, part: Part) -> Self {
		Self {
			min: center - half_size,
			max: center + half_size,
			corner_radius,
			part,
		}
	}

	fn over([min, max]: [DVec2; 2], corner_radius: f64, part: Part) -> Self {
		Self { min, max, corner_radius, part }
	}

	pub fn input_port(center: DVec2, input: u32) -> Self {
		Self {
			min: center - DVec2::new(SIDE_PORT_OUTWARD_REACH, SIDE_PORT_HALF_HEIGHT),
			max: center + DVec2::new(SIDE_PORT_INWARD_REACH, SIDE_PORT_HALF_HEIGHT),
			corner_radius: PORT_CLICK_RADIUS,
			part: Part::Input(input),
		}
	}

	pub fn output_port(center: DVec2, output: u32) -> Self {
		Self {
			min: center - DVec2::new(SIDE_PORT_INWARD_REACH, SIDE_PORT_HALF_HEIGHT),
			max: center + DVec2::new(SIDE_PORT_OUTWARD_REACH, SIDE_PORT_HALF_HEIGHT),
			corner_radius: PORT_CLICK_RADIUS,
			part: Part::Output(output),
		}
	}

	pub fn overlaps(&self, min: DVec2, max: DVec2) -> bool {
		if !min.cmplt(self.max).all() || !self.min.cmplt(max).all() {
			return false;
		}

		let radius = self.clamped_radius();
		let gap = (self.min + radius - max).max(min - (self.max - radius)).max(DVec2::ZERO);
		gap == DVec2::ZERO || gap.length_squared() < radius * radius
	}

	pub fn contains(&self, point: DVec2) -> bool {
		if !point.cmpge(self.min).all() || !point.cmplt(self.max).all() {
			return false;
		}

		let radius = self.clamped_radius();
		let inner = point.clamp(self.min + radius, self.max - radius);
		point.distance_squared(inner) <= radius * radius
	}

	fn clamped_radius(&self) -> f64 {
		self.corner_radius.min((self.max - self.min).min_element() / 2.)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, CacheHash)]
pub struct WireEnd {
	pub position: DVec2,
	pub vertical: bool,
}

pub fn is_thick_wire([from, to]: [WireEnd; 2]) -> bool {
	from.vertical && to.vertical
}

#[derive(Clone, Debug)]
pub struct NodeGeometry {
	pub cell: IVec2,
	pub kind: NodeKind,
	pub chain_length: u32,
	pub shape: NodeShape,
}

impl NodeGeometry {
	pub fn body(&self) -> PartTarget {
		match self.kind {
			NodeKind::Waypoint => PartTarget::around(self.dot_center(), WAYPOINT_HALF_SIZE, WAYPOINT_HALF_SIZE.y, Part::Body),
			NodeKind::Layer => PartTarget {
				min: self.top_left() - DVec2::new(self.chain_width(), 0.),
				max: self.top_left() + self.size(),
				corner_radius: LAYER_CLICK_RADIUS,
				part: Part::Body,
			},
			NodeKind::Node => PartTarget::over(self.card_body(), CLICK_RADIUS, Part::Body),
		}
	}

	pub fn parts(&self, mut visit: impl FnMut(PartTarget)) {
		match self.kind {
			NodeKind::Waypoint => self.waypoint_ports(&mut visit),
			NodeKind::Layer => self.layer_parts(&mut visit),
			NodeKind::Node => self.node_ports(&mut visit),
		}
		visit(self.body());
	}

	pub fn input_end(&self, index: usize) -> Option<WireEnd> {
		let position = self.input_anchor(self.place_of_input(index)?)?;
		let vertical = self.kind == NodeKind::Layer && index == 0;
		Some(WireEnd { position, vertical })
	}

	pub fn output_end(&self, index: usize) -> Option<WireEnd> {
		let position = self.output_anchor(u32::try_from(index).ok()?)?;
		let vertical = self.kind == NodeKind::Layer;
		Some(WireEnd { position, vertical })
	}

	pub fn input_at(&self, place: u32) -> Option<usize> {
		match self.kind {
			NodeKind::Node => {
				let row = place.checked_sub(self.input_rows().start)?;
				self.shape.exposed_inputs.get(row as usize).copied()
			}
			NodeKind::Layer | NodeKind::Waypoint => Some(place as usize),
		}
	}

	pub fn error_badge_anchor(&self) -> DVec2 {
		let offset = if self.kind == NodeKind::Layer {
			DVec2::new(LAYER_LEFT_MARGIN, -GRID_SIZE / 2.)
		} else {
			DVec2::ZERO
		};
		self.top_left() + offset
	}

	fn place_of_input(&self, index: usize) -> Option<u32> {
		let place = match self.kind {
			NodeKind::Node => {
				let row = self.shape.exposed_inputs.iter().position(|exposed| *exposed == index)?;
				self.input_rows().start as usize + row
			}
			NodeKind::Layer | NodeKind::Waypoint => index,
		};
		u32::try_from(place).ok()
	}

	fn input_anchor(&self, place: u32) -> Option<DVec2> {
		match (self.kind, place) {
			(NodeKind::Waypoint, 0) => Some(self.dot_center()),
			(NodeKind::Layer, 0) => Some(self.stack_input_anchor()),
			(NodeKind::Layer, 1) if self.has_side_input() => Some(self.side_input_anchor()),
			(NodeKind::Node, row) if self.input_rows().contains(&row) => Some(self.row_input_anchor(row)),
			_ => None,
		}
	}

	fn output_anchor(&self, place: u32) -> Option<DVec2> {
		match (self.kind, place) {
			(NodeKind::Waypoint, 0) => Some(self.dot_center()),
			(NodeKind::Layer, 0) => Some(self.stack_output_anchor()),
			(NodeKind::Node, row) if self.output_rows().contains(&row) => Some(self.row_output_anchor(row)),
			_ => None,
		}
	}

	fn card_body(&self) -> [DVec2; 2] {
		let top_left = self.top_left() + DVec2::new(0., GRID_SIZE / 2.);
		[top_left, top_left + self.size() - DVec2::new(0., GRID_SIZE)]
	}

	fn layer_body(&self) -> [DVec2; 2] {
		let top_left = self.top_left();
		let chain_width = self.chain_width();
		let left = if chain_width > 0. { -chain_width } else { LAYER_LEFT_MARGIN };
		[top_left + DVec2::X * left, top_left + self.size()]
	}

	fn thumbnail_block(&self) -> [DVec2; 2] {
		let left = self.top_left() + DVec2::X * LAYER_LEFT_MARGIN;
		[left, left + DVec2::new(LAYER_THUMBNAIL_WIDTH, self.size().y)]
	}

	fn visibility(&self) -> [DVec2; 2] {
		let [_, max] = self.layer_body();
		let top_left = DVec2::new(max.x - LAYER_BUTTON_SIZE / 2., self.middle() - LAYER_BUTTON_SIZE / 2.);
		[top_left, top_left + LAYER_BUTTON_SIZE]
	}

	fn grip(&self) -> [DVec2; 2] {
		let [right_of_grip, _] = self.lock().unwrap_or(self.visibility());
		[right_of_grip - DVec2::X * LAYER_GRIP_WIDTH, right_of_grip + DVec2::Y * LAYER_BUTTON_SIZE]
	}

	fn lock(&self) -> Option<[DVec2; 2]> {
		let [min, max] = self.visibility();
		self.shape.locked.then(|| [min - DVec2::X * LAYER_BUTTON_SIZE, max - DVec2::X * LAYER_BUTTON_SIZE])
	}

	fn dot_center(&self) -> DVec2 {
		self.top_left() + DVec2::new(0., GRID_SIZE)
	}

	fn waypoint_ports(&self, visit: &mut impl FnMut(PartTarget)) {
		let center = self.dot_center();
		let gutter = |x_offset: f64, part| PartTarget::around(center + DVec2::new(x_offset, 0.), DVec2::splat(WAYPOINT_GUTTER_RADIUS), WAYPOINT_GUTTER_RADIUS, part);
		visit(gutter(-WAYPOINT_GUTTER_OFFSET, Part::Input(0)));
		visit(gutter(WAYPOINT_GUTTER_OFFSET, Part::Output(0)));
	}

	fn node_ports(&self, visit: &mut impl FnMut(PartTarget)) {
		for row in self.input_rows() {
			visit(PartTarget::input_port(self.row_input_anchor(row), row));
		}
		for row in self.output_rows() {
			visit(PartTarget::output_port(self.row_output_anchor(row), row));
		}
	}

	fn layer_parts(&self, visit: &mut impl FnMut(PartTarget)) {
		visit(PartTarget::around(self.stack_input_anchor(), STACK_PORT_HALF_SIZE, PORT_CLICK_RADIUS, Part::Input(0)));
		if self.has_side_input() {
			visit(PartTarget::input_port(self.side_input_anchor(), 1));
		}
		visit(PartTarget::around(self.stack_output_anchor(), STACK_PORT_HALF_SIZE, PORT_CLICK_RADIUS, Part::Output(0)));

		visit(PartTarget::over(self.visibility(), CLICK_RADIUS, Part::Visibility));
		if let Some(lock) = self.lock() {
			visit(PartTarget::over(lock, CLICK_RADIUS, Part::Lock));
		}

		let [grip_min, grip_max] = self.grip();
		visit(PartTarget::over([grip_min, grip_max], 0., Part::Grip));

		let name_left = self.top_left().x + LAYER_NAME_LEFT;
		let name_right = (name_left + self.shape.name_width).min(grip_min.x);
		if name_right > name_left {
			visit(PartTarget {
				min: DVec2::new(name_left, grip_min.y),
				max: DVec2::new(name_right, grip_max.y),
				corner_radius: CLICK_RADIUS,
				part: Part::Name,
			});
		}
	}

	fn top_left(&self) -> DVec2 {
		self.cell.as_dvec2() * GRID_SIZE
	}

	fn size(&self) -> DVec2 {
		self.shape.size.as_dvec2() * GRID_SIZE
	}

	fn middle(&self) -> f64 {
		self.top_left().y + self.size().y / 2.
	}

	fn input_rows(&self) -> Range<u32> {
		let first = u32::from(self.shape.primary_input_hidden());
		first..first + self.shape.inputs()
	}

	fn output_rows(&self) -> Range<u32> {
		u32::from(self.shape.primary_output_hidden)..self.shape.outputs
	}

	fn row_input_anchor(&self, row: u32) -> DVec2 {
		self.top_left() + DVec2::new(0., GRID_SIZE * (row as f64 + 1.))
	}

	fn row_output_anchor(&self, row: u32) -> DVec2 {
		self.top_left() + DVec2::new(self.size().x, GRID_SIZE * (row as f64 + 1.))
	}

	fn stack_input_anchor(&self) -> DVec2 {
		let [min, max] = self.thumbnail_block();
		DVec2::new((min.x + max.x) / 2., max.y + STACK_ANCHOR_DISTANCE)
	}

	fn stack_output_anchor(&self) -> DVec2 {
		let [min, max] = self.thumbnail_block();
		DVec2::new((min.x + max.x) / 2., min.y - STACK_ANCHOR_DISTANCE)
	}

	fn side_input_anchor(&self) -> DVec2 {
		DVec2::new(self.top_left().x, self.middle())
	}

	fn has_side_input(&self) -> bool {
		self.shape.inputs() > 1
	}

	fn chain_width(&self) -> f64 {
		if self.has_side_input() {
			(self.chain_length as i32 * CHAIN_WIDTH + 1) as f64 * GRID_SIZE
		} else {
			0.
		}
	}
}

impl Placed<Card> {
	fn geometry(&self) -> NodeGeometry {
		NodeGeometry {
			cell: self.cell,
			kind: NodeKind::Node,
			chain_length: 0,
			shape: self.look.shape.clone(),
		}
	}

	pub fn body(&self) -> [DVec2; 2] {
		self.geometry().card_body()
	}

	pub fn rows(&self) -> u32 {
		self.look.shape.size.y.saturating_sub(1)
	}

	pub fn name_box(&self) -> [DVec2; 2] {
		let [body_top_left, _] = self.body();
		let top_left = body_top_left + DVec2::X * CARD_NAME_LEFT;
		[top_left, top_left + DVec2::new(CARD_NAME_MAX_WIDTH, GRID_SIZE)]
	}

	pub fn inputs(&self) -> impl Iterator<Item = (DVec2, &Connector)> {
		let geometry = self.geometry();
		rows(&self.look.primary_input, &self.look.secondary_inputs).map(move |(row, input)| (geometry.row_input_anchor(row) + INPUT_CONNECTOR_OFFSET, input))
	}

	pub fn outputs(&self) -> impl Iterator<Item = (DVec2, &Connector)> {
		let geometry = self.geometry();
		rows(&self.look.primary_output, &self.look.secondary_outputs).map(move |(row, output)| (geometry.row_output_anchor(row) + OUTPUT_CONNECTOR_OFFSET, output))
	}
}

fn rows<'a>(primary: &'a Option<Connector>, secondary: &'a [Connector]) -> impl Iterator<Item = (u32, &'a Connector)> {
	primary.iter().map(|connector| (0, connector)).chain((1..).zip(secondary))
}

impl Placed<Layer> {
	fn geometry(&self) -> NodeGeometry {
		NodeGeometry {
			cell: self.cell,
			kind: NodeKind::Layer,
			chain_length: self.look.chain_length,
			shape: self.look.shape.clone(),
		}
	}

	pub fn body(&self) -> [DVec2; 2] {
		self.geometry().layer_body()
	}

	pub fn left_input_wire(&self) -> Option<DVec2> {
		let geometry = self.geometry();
		let [min, _] = geometry.layer_body();
		(self.look.has_left_input_wire && geometry.chain_width() > 0.).then(|| DVec2::new(min.x, geometry.middle()))
	}

	pub fn thumbnail_block(&self) -> [DVec2; 2] {
		self.geometry().thumbnail_block()
	}

	pub fn thumbnail(&self) -> [DVec2; 2] {
		let [min, max] = self.thumbnail_block();
		[min + DVec2::X * LAYER_THUMBNAIL_MARGIN, max - DVec2::X * LAYER_THUMBNAIL_MARGIN]
	}

	pub fn thumbnail_image(&self) -> [DVec2; 2] {
		let [min, max] = self.thumbnail();
		[min + LAYER_THUMBNAIL_IMAGE_INSET, max - LAYER_THUMBNAIL_IMAGE_INSET]
	}

	pub fn stack_output(&self) -> DVec2 {
		let [min, max] = self.thumbnail_block();
		DVec2::new((min.x + max.x - STACK_CONNECTOR_SIZE.x) / 2., min.y - STACK_CONNECTOR_SIZE.y)
	}

	pub fn stack_input(&self) -> DVec2 {
		let [min, max] = self.thumbnail_block();
		DVec2::new((min.x + max.x - STACK_CONNECTOR_SIZE.x) / 2., max.y)
	}

	pub fn secondary_input_connector(&self) -> DVec2 {
		self.geometry().side_input_anchor() + INPUT_CONNECTOR_OFFSET
	}

	pub fn name_box(&self) -> [DVec2; 2] {
		let geometry = self.geometry();
		let top_left = DVec2::new(geometry.top_left().x + LAYER_NAME_LEFT, geometry.middle() - GRID_SIZE / 2.);
		[top_left, top_left + DVec2::new(geometry.size().x - LAYER_NAME_LEFT - LAYER_DETAILS_MARGIN, GRID_SIZE)]
	}

	pub fn visibility(&self) -> [DVec2; 2] {
		self.geometry().visibility()
	}

	pub fn grip(&self) -> [DVec2; 2] {
		self.geometry().grip()
	}

	pub fn lock(&self) -> Option<[DVec2; 2]> {
		self.geometry().lock()
	}
}

impl Placed<Dot> {
	fn geometry(&self) -> NodeGeometry {
		NodeGeometry {
			cell: self.cell,
			kind: NodeKind::Waypoint,
			chain_length: 0,
			shape: self.look.shape.clone(),
		}
	}

	pub fn center(&self) -> DVec2 {
		self.geometry().dot_center()
	}
}

impl Rows {
	fn geometry(&self, node: &NodeId) -> Option<NodeGeometry> {
		let card = || self.cards.get(node).map(Placed::<Card>::geometry);
		let layer = || self.layers.get(node).map(Placed::<Layer>::geometry);
		let dot = || self.dots.get(node).map(Placed::<Dot>::geometry);
		card().or_else(layer).or_else(dot)
	}
}

pub fn node_geometry(rows: &[&Rows], node: &NodeId) -> Option<NodeGeometry> {
	rows.iter().find_map(|rows| rows.geometry(node))
}

pub fn wire_ends(wire: &Wire, rows: &[&Rows], network_connectors: &ReplicatedMap<NetworkConnector>) -> Option<[WireEnd; 2]> {
	let from = match wire.from {
		OutputKey::Node { node, index } => node_geometry(rows, &node)?.output_end(index)?,
		OutputKey::Import(index) => network_connectors.get(&NetworkConnectorKey::Import(index))?.wire_end()?,
	};
	let to = match wire.to {
		InputKey::Node { node, index } => node_geometry(rows, &node)?.input_end(index)?,
		InputKey::Export(index) => network_connectors.get(&NetworkConnectorKey::Export(index))?.wire_end()?,
	};
	Some([from, to])
}
