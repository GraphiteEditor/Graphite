mod context;
mod lower;
mod output;
mod passes;
mod registry;
mod slots;
#[cfg(test)]
mod tests;
mod translation;

pub use output::{CompileError, CompileErrorKind, CompiledGraph};

use crate::ids::{DocumentId, StoreId};
use crate::ir::IrBuilder;
use crate::link::DocumentSnapshots;
use crate::registry::RegistryDescription;
use lower::Lowering;
use passes::{CoercionCache, ContextAnalysis, IrConstruction, ModificationConstants, Passes, SelectionCache, Typing};
use registry::Registry;
use rustc_hash::FxHashMap;
use slots::SlotCache;
use translation::IdTranslation;

const DEFAULT_FLUSH_THRESHOLD: usize = 1 << 20;

pub struct CompileCache {
	builder: IrBuilder,
	registry: Registry,
	selections: SelectionCache,
	coercions: CoercionCache,
	context_analysis: ContextAnalysis,
	modification_constants: ModificationConstants,
	translations: FxHashMap<StoreId, IdTranslation>,
	slots_by_root: FxHashMap<StoreId, SlotCache>,
	flush_threshold: usize,
}

impl CompileCache {
	#[must_use]
	pub fn new(registry: &RegistryDescription) -> Self {
		Self::with_flush_threshold(registry, DEFAULT_FLUSH_THRESHOLD)
	}

	#[must_use]
	pub fn with_flush_threshold(registry: &RegistryDescription, flush_threshold: usize) -> Self {
		let mut builder = IrBuilder::default();
		let registry = Registry::new(registry, builder.interner_mut());
		Self {
			builder,
			registry,
			selections: SelectionCache::default(),
			coercions: CoercionCache::default(),
			context_analysis: ContextAnalysis::default(),
			modification_constants: ModificationConstants::default(),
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
		self.context_analysis.clear();
		self.modification_constants.clear();
		for slots in self.slots_by_root.values_mut() {
			slots.clear();
		}
	}
}

pub fn compile<'cache>(root: DocumentId, documents: &impl DocumentSnapshots, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.flush_when_full();

	let mut detached_slots = SlotCache::default();
	let mut expected_visits = 0;
	let slots = match documents.snapshot(root) {
		Some(snapshot) => {
			if cache.builder.node_count() == 0 {
				cache.builder.reserve_nodes(snapshot.node_count() * 2);
			}
			let slots = cache.slots_by_root.entry(snapshot.store_id()).or_default();
			if slots.injections_changed(documents) {
				slots.clear();
			}
			if slots.is_empty() {
				expected_visits = snapshot.node_count();
				slots.reserve(expected_visits);
			}
			slots
		}
		None => &mut detached_slots,
	};
	let passes = Passes {
		construction: IrConstruction {
			builder: &mut cache.builder,
			translations: &mut cache.translations,
		},
		typing: Typing {
			registry: &cache.registry,
			selections: &mut cache.selections,
			coercions: &mut cache.coercions,
		},
		context: &mut cache.context_analysis,
		modification_constants: &mut cache.modification_constants,
		errors: Vec::new(),
		warnings: Vec::new(),
	};
	let lowered = Lowering::new(documents, passes, slots, expected_visits).lower_root(root);
	CompiledGraph {
		builder: &cache.builder,
		exports: lowered.exports,
		errors: lowered.errors,
		warnings: lowered.warnings,
		lowered_nodes: lowered.lowered_nodes,
	}
}
