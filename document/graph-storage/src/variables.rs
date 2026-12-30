use crate::{Attributes, TimeStamp, VariableEntry, to_value};
use serde::Serialize;

impl VariableEntry {
	/// A new variable with the value
	pub fn new<T: Serialize + ?Sized>(value: &T, timestamp: TimeStamp) -> Self {
		let value = to_value(value).expect("VariableEntry::new value serializes");
		Self {
			presence: timestamp,
			value_timestamp: timestamp,
			value,
			attributes: Attributes {
				floor: timestamp,
				..Default::default()
			},
		}
	}
}

impl Default for VariableEntry {
	fn default() -> Self {
		Self::new::<Option<()>>(&None, TimeStamp::ORIGIN)
	}
}
