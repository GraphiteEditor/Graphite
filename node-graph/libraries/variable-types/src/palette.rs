use core_types::uuid::generate_uuid;
use dyn_any::DynAny;

#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, graphene_hash::CacheHash, PartialOrd, Ord, DynAny, serde::Serialize, serde::Deserialize)]
pub struct PaletteId(pub u64);

impl PaletteId {
	pub fn new() -> Self {
		Self(generate_uuid())
	}
}

impl std::fmt::Display for PaletteId {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.0)
	}
}

#[derive(Debug, Clone, Default, PartialEq, Hash, graphene_hash::CacheHash, serde::Serialize, serde::Deserialize)]
pub struct PaletteEntry {
	pub name: Option<String>,
	pub description: Option<String>,
	pub columns: Option<u64>,
	pub position: Option<u64>,
}
