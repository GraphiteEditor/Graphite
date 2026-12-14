use crate::card::DataType;
use crate::geometry::NodeShape;
use crate::replicated_map::Keyed;
use core_types::uuid::NodeId;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct Dot {
	pub key: NodeId,
	pub shape: NodeShape,
	pub data_type: DataType,
	pub wired: bool,
	pub selected: bool,
	pub previewed: bool,
}

impl Keyed for Dot {
	type Key = NodeId;

	fn key(&self) -> NodeId {
		self.key
	}
}
