use crate::card::DataType;
use crate::geometry::WireEnd;
use crate::replicated_map::Keyed;
use core_types::uuid::NodeId;
use dyn_any::DynAny;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct Wire {
	pub key: WireKey,
	pub from: OutputKey,
	pub to: InputKey,
	pub data_type: DataType,
	pub list: bool,
	pub insertion_target: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash)]
pub enum WireKey {
	Input(InputKey),
	Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash)]
pub enum OutputKey {
	Node { node: NodeId, index: usize },
	Import(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash)]
pub enum InputKey {
	Node { node: NodeId, index: usize },
	Export(usize),
}

impl Keyed for Wire {
	type Key = WireKey;

	fn key(&self) -> WireKey {
		self.key
	}
}

#[derive(Clone, Copy, Debug, PartialEq, CacheHash, DynAny)]
pub struct WireInProgress {
	pub ends: [WireEnd; 2],
	pub data_type: DataType,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Copy, Clone, Debug, PartialEq, Default, CacheHash, DynAny)]
pub enum WireStyle {
	#[default]
	Direct = 0,
	GridAligned = 1,
}
