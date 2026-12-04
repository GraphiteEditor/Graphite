mod lower;
mod output;
mod passes;
mod slots;
#[cfg(test)]
mod tests;
mod translation;

pub use output::{CompileError, CompileErrorKind, CompiledGraph};

use crate::ids::{DocumentId, StoreId};
use crate::ir::IrBuilder;
use crate::link::DocumentSnapshots;
use lower::Lowering;
use passes::{IrConstruction, Passes};
use rustc_hash::FxHashMap;
use slots::SlotCache;
use translation::IdTranslation;

const DEFAULT_FLUSH_THRESHOLD: usize = 1 << 20;

pub struct CompileCache {
	builder: IrBuilder,
	translations: FxHashMap<StoreId, IdTranslation>,
	slots_by_root: FxHashMap<StoreId, SlotCache>,
	flush_threshold: usize,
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
			translations: FxHashMap::default(),
			slots_by_root: FxHashMap::default(),
			flush_threshold,
		}
	}

	fn flush_when_full(&mut self) {
		if self.builder.node_count() < self.flush_threshold {
			return;
		}

		self.builder.clear_nodes();
		for slots in self.slots_by_root.values_mut() {
			slots.clear();
		}
	}
}

pub fn compile<'cache>(root: DocumentId, documents: &impl DocumentSnapshots, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.flush_when_full();

	let mut detached_slots = SlotCache::default();
	let slots = match documents.snapshot(root) {
		Some(snapshot) => cache.slots_by_root.entry(snapshot.store_id()).or_default(),
		None => &mut detached_slots,
	};
	let passes = Passes {
		construction: IrConstruction {
			builder: &mut cache.builder,
			translations: &mut cache.translations,
		},
		errors: Vec::new(),
	};
	let lowered = Lowering::new(documents, passes, slots).lower_root(root);
	CompiledGraph {
		builder: &cache.builder,
		exports: lowered.exports,
		errors: lowered.errors,
		lowered_nodes: lowered.lowered_nodes,
	}
}
