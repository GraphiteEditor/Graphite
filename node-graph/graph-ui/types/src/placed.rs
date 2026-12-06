use crate::replicated_map::Keyed;
use glam::IVec2;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct Placed<T> {
	pub cell: IVec2,
	pub look: T,
}

impl<T: Keyed> Keyed for Placed<T> {
	type Key = T::Key;

	fn key(&self) -> T::Key {
		self.look.key()
	}
}
