use dyn_any::DynAny;
pub use uuid_generation::*;

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Uuid(#[serde(with = "u64_string")] u64);

mod u64_string {
	use serde::{self, Deserialize, Deserializer, Serializer};
	use std::str::FromStr;

	// The signature of a serialize_with function must follow the pattern:
	//
	//    fn serialize<S>(&T, S) -> Result<S::Ok, S::Error>
	//    where
	//        S: Serializer
	//
	// although it may also be generic over the input types T.
	pub fn serialize<S>(value: &u64, serializer: S) -> Result<S::Ok, S::Error>
	where
		S: Serializer,
	{
		serializer.serialize_str(&value.to_string())
	}

	// The signature of a deserialize_with function must follow the pattern:
	//
	//    fn deserialize<'de, D>(D) -> Result<T, D::Error>
	//    where
	//        D: Deserializer<'de>
	//
	// although it may also be generic over the output types T.
	pub fn deserialize<'de, D>(deserializer: D) -> Result<u64, D::Error>
	where
		D: Deserializer<'de>,
	{
		let s = String::deserialize(deserializer)?;
		u64::from_str(&s).map_err(serde::de::Error::custom)
	}
}

mod uuid_generation {
	use rand_chacha::ChaCha20Rng;
	use rand_chacha::rand_core::{Rng, SeedableRng};
	use std::cell::RefCell;
	use std::sync::Mutex;

	static GENERATOR: Mutex<Generator> = Mutex::new(Generator::Unseeded(None));
	thread_local! {
		static THREAD_RNG: RefCell<Option<ChaCha20Rng>> = const { RefCell::new(None) };
	}

	enum Generator {
		/// Holds a generator with a fixed seed once a UUID is wanted ahead of a seed being set.
		Unseeded(Option<ChaCha20Rng>),
		Seeded(ChaCha20Rng),
	}

	impl Generator {
		/// Keeps the first seed, since starting over on another could repeat UUIDs that are in use.
		fn seed(&mut self, random_seed: u64) {
			if let Self::Unseeded(_) = self {
				*self = Self::Seeded(ChaCha20Rng::seed_from_u64(random_seed));
			}
		}

		fn next(&mut self) -> u64 {
			const FIXED_SEED: u64 = 42;

			match self {
				Self::Unseeded(rng) => rng.get_or_insert_with(|| ChaCha20Rng::seed_from_u64(FIXED_SEED)).next_u64(),
				Self::Seeded(rng) => rng.next_u64(),
			}
		}
	}

	/// Seeds the UUIDs of every thread. Those generated earlier are the same for everyone, so this has to come before any that are saved.
	pub fn set_uuid_seed(random_seed: u64) {
		let Ok(mut generator) = GENERATOR.lock() else { panic!("UUID mutex poisoned") };
		generator.seed(random_seed);
	}

	/// Makes this thread generate UUIDs from its own generator seeded with `seed`, so they don't depend on other threads.
	pub fn seed_thread_uuids(seed: u64) {
		THREAD_RNG.set(Some(ChaCha20Rng::seed_from_u64(seed)));
	}

	/// Whether this thread generates UUIDs from its own generator.
	pub fn thread_uuids_seeded() -> bool {
		THREAD_RNG.with_borrow(Option::is_some)
	}

	pub fn generate_uuid() -> u64 {
		if let Some(uuid) = THREAD_RNG.with_borrow_mut(|rng| rng.as_mut().map(ChaCha20Rng::next_u64)) {
			return uuid;
		}

		let Ok(mut generator) = GENERATOR.lock() else { panic!("UUID mutex poisoned") };
		generator.next()
	}

	#[cfg(test)]
	mod tests {
		use super::*;

		#[test]
		fn a_seed_set_after_the_first_uuid_still_takes_effect_and_a_second_one_does_not() {
			let mut generator = Generator::Unseeded(None);
			generator.next();

			let mut expected = ChaCha20Rng::seed_from_u64(7);
			generator.seed(7);
			assert_eq!(generator.next(), expected.next_u64());

			generator.seed(8);
			assert_eq!(generator.next(), expected.next_u64());
		}
	}
}

#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, graphene_hash::CacheHash, PartialOrd, Ord, DynAny)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NodeId(pub u64);

impl NodeId {
	pub fn new() -> Self {
		Self(generate_uuid())
	}
}

impl std::fmt::Display for NodeId {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.0)
	}
}

#[repr(transparent)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, graphene_hash::CacheHash, PartialOrd, Ord, DynAny)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct VariableId(pub u64);

impl VariableId {
	pub fn new() -> Self {
		Self(generate_uuid())
	}
}

impl std::fmt::Display for VariableId {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "{}", self.0)
	}
}
