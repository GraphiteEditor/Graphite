use crate::geometry::NodeShape;
use crate::replicated_map::Keyed;
use core_types::uuid::NodeId;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct Card {
	pub key: NodeId,
	pub shape: NodeShape,
	pub name: String,
	pub renaming: bool,
	pub icon: &'static str,
	pub primary_input: Option<Connector>,
	pub primary_output: Option<Connector>,
	pub secondary_inputs: Vec<Connector>,
	pub secondary_outputs: Vec<Connector>,
	pub selection: Selection,
	pub visible: bool,
	pub previewed: bool,
	/// Whether it's a new node following the pointer until it's placed.
	pub placing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, CacheHash)]
pub enum Selection {
	None,
	Inactive,
	Active,
}

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct Connector {
	pub index: u32,
	pub name: String,
	pub data_type: DataType,
	pub connected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, CacheHash)]
pub enum DataType {
	General,
	Number,
	Artboard,
	Graphic,
	Vector,
	Sampler,
	Typography,
	Invalid,
}

impl Keyed for Card {
	type Key = NodeId;

	fn key(&self) -> NodeId {
		self.key
	}
}
