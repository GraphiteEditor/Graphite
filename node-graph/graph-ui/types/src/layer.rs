use crate::card::{Connector, Selection};
use crate::geometry::NodeShape;
use crate::replicated_map::Keyed;
use core_types::uuid::NodeId;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct Layer {
	pub key: NodeId,
	pub shape: NodeShape,
	pub chain_length: u32,
	pub name: String,
	pub renaming: bool,
	pub has_left_input_wire: bool,
	pub primary_input: Option<Connector>,
	pub primary_output: Option<Connector>,
	pub secondary_input: Option<Connector>,
	pub primary_input_connected_to_layer: bool,
	pub primary_output_connected_to_layer: bool,
	pub visible: bool,
	pub read_only: bool,
	pub selection: Selection,
	pub previewed: bool,
	/// Whether it's a new node following the pointer until it's placed.
	pub placing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, CacheHash)]
pub enum LayerButton {
	Visibility,
	Lock,
	Grip,
}

impl Keyed for Layer {
	type Key = NodeId;

	fn key(&self) -> NodeId {
		self.key
	}
}
