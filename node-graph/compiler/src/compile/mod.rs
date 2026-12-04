mod lower;
mod output;
mod passes;
mod slots;
#[cfg(test)]
mod tests;
mod translation;

pub use output::{CompileError, CompileErrorKind, CompiledGraph};

use crate::Snapshot;
use crate::ids::StoreId;
use crate::ir::IrBuilder;
use lower::Lowering;
use passes::{IrConstruction, Passes};
use rustc_hash::FxHashMap;
use slots::SlotCache;
use translation::IdTranslation;

const DEFAULT_FLUSH_THRESHOLD: usize = 1 << 20;

pub struct CompileCache {
	builder: IrBuilder,
	stores: FxHashMap<StoreId, StoreCache>,
	flush_threshold: usize,
}

#[derive(Default)]
struct StoreCache {
	translation: IdTranslation,
	slots: SlotCache,
}

impl Default for CompileCache {
	fn default() -> Self {
		Self::with_flush_threshold(DEFAULT_FLUSH_THRESHOLD)
	}
}

impl CompileCache {
	#[must_use]
	pub fn with_flush_threshold(flush_threshold: usize) -> Self {
		Self {
			builder: IrBuilder::default(),
			stores: FxHashMap::default(),
			flush_threshold,
		}
	}

	fn flush_when_full(&mut self) {
		if self.builder.node_count() < self.flush_threshold {
			return;
		}

		self.builder.clear_nodes();
		for store in self.stores.values_mut() {
			store.slots.clear();
		}
	}
}

pub fn compile<'cache>(snapshot: &Snapshot, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.flush_when_full();

	let store = cache.stores.entry(snapshot.store_id()).or_default();
	let passes = Passes {
		construction: IrConstruction {
			builder: &mut cache.builder,
			translation: &mut store.translation,
		},
		errors: Vec::new(),
	};
	let lowered = Lowering::new(snapshot, passes, &mut store.slots).lower_root();
	CompiledGraph {
		builder: &cache.builder,
		exports: lowered.exports,
		errors: lowered.errors,
		lowered_nodes: lowered.lowered_nodes,
	}
}
