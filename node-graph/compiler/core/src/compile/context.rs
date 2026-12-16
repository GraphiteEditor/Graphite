use crate::description::CompileMetadataDescription;
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ContextFeatures(u64);

impl ContextFeatures {
	pub(crate) const NONE: Self = Self(0);

	pub(crate) fn union(self, other: Self) -> Self {
		Self(self.0 | other.0)
	}

	pub(crate) fn intersection(self, other: Self) -> Self {
		Self(self.0 & other.0)
	}

	pub(crate) fn without(self, other: Self) -> Self {
		Self(self.0 & !other.0)
	}

	pub(crate) fn is_empty(self) -> bool {
		self.0 == 0
	}
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ContextUse {
	pub(crate) reads: ContextFeatures,
	pub(crate) binds: ContextFeatures,
	pub(crate) forbidden_reads: ContextFeatures,
}

#[derive(Default)]
pub(crate) struct ContextFeatureNames {
	bits: FxHashMap<String, u32>,
	names: Vec<String>,
}

impl ContextFeatureNames {
	pub(crate) fn new<'a>(metadata: impl IntoIterator<Item = &'a CompileMetadataDescription>) -> Self {
		let mut names: Vec<&str> = metadata
			.into_iter()
			.flat_map(|metadata| metadata.reads.iter().chain(&metadata.binds).chain(&metadata.forbidden_reads))
			.map(String::as_str)
			.collect();
		names.sort_unstable();
		names.dedup();
		debug_assert!(names.len() <= 64, "context features fit in 64 bits");

		let names: Vec<String> = names.into_iter().take(64).map(str::to_string).collect();
		Self {
			bits: (0..).zip(&names).map(|(bit, name)| (name.clone(), bit)).collect(),
			names,
		}
	}

	pub(crate) fn names(&self, features: ContextFeatures) -> impl Iterator<Item = &str> {
		self.names.iter().enumerate().filter(move |&(bit, _)| features.0 & (1 << bit) != 0).map(|(_, name)| name.as_str())
	}

	pub(crate) fn context_use(&self, metadata: &CompileMetadataDescription) -> ContextUse {
		ContextUse {
			reads: self.features(&metadata.reads),
			binds: self.features(&metadata.binds),
			forbidden_reads: self.features(&metadata.forbidden_reads),
		}
	}

	fn features(&self, names: &[String]) -> ContextFeatures {
		ContextFeatures(names.iter().filter_map(|name| self.bits.get(name)).fold(0, |features, bit| features | (1 << bit)))
	}
}
