use crate::content_hash::ContentHash;
use crate::description::{ConstantDescription, ValueDescription};
use crate::ids::ValueSlot;
use crate::types::TypeHandle;
use std::any::Any;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Constant {
	Integer(i64),
	Text(Box<str>),
}

pub(crate) struct Value {
	pub(crate) ty: TypeHandle,
	pub(crate) hash: ContentHash,
	pub(crate) payload: Arc<dyn Any + Send + Sync>,
	#[expect(dead_code, reason = "kept for compile-time evaluation the compiler doesn't do yet")]
	pub(crate) constant: Option<Constant>,
}

impl From<ValueDescription> for Value {
	fn from(description: ValueDescription) -> Self {
		Self {
			ty: description.ty,
			hash: description.hash,
			payload: description.payload,
			constant: description.constant.map(|constant| match constant {
				ConstantDescription::Integer(integer) => Constant::Integer(integer),
				ConstantDescription::Text(text) => Constant::Text(text.into()),
			}),
		}
	}
}

#[derive(Default)]
pub(crate) struct ValueArena {
	slots: Vec<Option<Value>>,
	free: Vec<ValueSlot>,
}

impl ValueArena {
	pub(crate) fn insert(&mut self, value: Value) -> ValueSlot {
		if let Some(slot) = self.free.pop() {
			self.slots[slot.0 as usize] = Some(value);
			return slot;
		}

		let slot = ValueSlot(u32::try_from(self.slots.len()).expect("fewer than 2^32 live values"));
		self.slots.push(Some(value));
		slot
	}

	pub(crate) fn replace(&mut self, slot: ValueSlot, value: Value) {
		self.slots[slot.0 as usize] = Some(value);
	}

	pub(crate) fn remove(&mut self, slot: ValueSlot) {
		if self.slots[slot.0 as usize].take().is_some() {
			self.free.push(slot);
		}
	}

	pub(crate) fn get(&self, slot: ValueSlot) -> Option<&Value> {
		self.slots[slot.0 as usize].as_ref()
	}
}
