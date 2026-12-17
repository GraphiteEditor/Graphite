use crate::PaletteId;
use graph_craft::document::value::TaggedValue;
use graphene_hash::CacheHash;

#[derive(Debug, Clone, PartialEq, CacheHash, serde::Serialize, serde::Deserialize)]
pub struct VariableEntry {
	pub value: TaggedValue,
	pub name: Option<String>,
	pub position: Option<u64>,
	pub palette: Option<PaletteId>,
}

impl VariableEntry {
	pub fn value(&self) -> &TaggedValue {
		&self.value
	}

	pub fn from_value(value: TaggedValue) -> Self {
		Self { value, ..Default::default() }
	}

	pub fn set(&mut self, value: TaggedValue) {
		self.value = value;
	}

	pub fn into_value(self) -> TaggedValue {
		self.value
	}
}

impl Default for VariableEntry {
	fn default() -> Self {
		Self {
			value: TaggedValue::None,
			name: None,
			position: None,
			palette: None,
		}
	}
}
