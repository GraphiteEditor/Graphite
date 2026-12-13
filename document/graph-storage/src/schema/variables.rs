use std::collections::HashMap;

use crate::{Attributes, PaletteId, TimeStamp, Value, VariableId};
use graph_craft::document::value::TaggedValue;
use serde::{Deserialize, Serialize};

/// A single variable with LWW consistency
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VariableEntry {
	/// Timestamp for adding the complete variable entry
	pub presence: TimeStamp,
	/// Timestamp of last write to the value for tiebreaking
	pub value_timestamp: TimeStamp,
	pub value: Value,
	pub attributes: Attributes,
}

impl VariableEntry {
	pub fn tagged_value(&self) -> Option<TaggedValue> {
		crate::from_value(&self.value).ok()
	}
}

/// A single variable palette
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VariablePaletteEntry {
	pub attributes: Attributes,
}

pub type VariableStore = HashMap<VariableId, VariableEntry>;
pub type VariablePaletteStore = HashMap<PaletteId, VariablePaletteEntry>;
