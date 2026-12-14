mod context;
mod instance_tree;
mod lookup;
mod lower;
mod output;
mod passes;
mod registry;
mod slots;
#[cfg(test)]
mod tests;
mod translation;

pub use instance_tree::{InstancePathId, InstanceSegment, ProtoInstance, SegmentReporting};
pub use output::{CompileError, CompileErrorKind, CompiledGraph, LoweredProto};

use crate::Store;
use crate::ids::{DocumentId, StoreId};
use crate::ir::{IrBuilder, IrInterner};
use crate::link::DocumentSnapshots;
use crate::registry::RegistryDescription;
use instance_tree::InstanceTree;
use lower::Lowering;
use passes::{CoercionCache, ContextAnalysis, IrConstruction, ModificationConstants, Passes, SelectionCache, Typing};
use registry::Registry;
use rustc_hash::FxHashMap;
use slots::SlotCache;
use std::sync::Arc;
use translation::IdTranslation;

const DEFAULT_FLUSH_THRESHOLD: usize = 1 << 20;

pub struct PreparedRegistry {
	registry: Arc<Registry>,
	interner: IrInterner,
}

impl PreparedRegistry {
	#[must_use]
	pub fn new(description: &RegistryDescription) -> Self {
		let mut interner = IrInterner::default();
		let registry = Arc::new(Registry::new(description, &mut interner));
		Self { registry, interner }
	}
}

pub struct CompileCache {
	builder: IrBuilder,
	registry: Arc<Registry>,
	selections: SelectionCache,
	coercions: CoercionCache,
	context_analysis: ContextAnalysis,
	modification_constants: ModificationConstants,
	translations: FxHashMap<StoreId, IdTranslation>,
	instance_tree: InstanceTree,
	slots_by_root: FxHashMap<StoreId, SlotCache>,
	flush_threshold: usize,
	arena_generation: u64,
}

impl CompileCache {
	#[must_use]
	pub fn new(registry: &RegistryDescription) -> Self {
		Self::from_prepared(&PreparedRegistry::new(registry))
	}

	#[must_use]
	pub fn with_flush_threshold(self, flush_threshold: usize) -> Self {
		Self { flush_threshold, ..self }
	}

	#[must_use]
	pub fn from_prepared(prepared: &PreparedRegistry) -> Self {
		Self {
			builder: IrBuilder::with_interner(prepared.interner.clone()),
			registry: Arc::clone(&prepared.registry),
			selections: SelectionCache::default(),
			coercions: CoercionCache::default(),
			context_analysis: ContextAnalysis::default(),
			modification_constants: ModificationConstants::default(),
			translations: FxHashMap::default(),
			instance_tree: InstanceTree::default(),
			slots_by_root: FxHashMap::default(),
			flush_threshold: DEFAULT_FLUSH_THRESHOLD,
			arena_generation: 0,
		}
	}

	#[must_use]
	pub fn arena_generation(&self) -> u64 {
		self.arena_generation
	}

	pub fn release(&mut self, store: &Store) {
		self.translations.remove(&store.id());
		self.slots_by_root.remove(&store.id());
	}

	fn flush_when_full(&mut self) {
		if self.builder.node_count() < self.flush_threshold {
			return;
		}

		self.builder.clear_nodes();
		self.arena_generation += 1;
		self.context_analysis.clear();
		self.modification_constants.clear();
		self.instance_tree.clear();
		for slots in self.slots_by_root.values_mut() {
			slots.clear();
		}
	}
}

pub fn compile<'cache>(root: DocumentId, documents: &impl DocumentSnapshots, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.flush_when_full();

	let mut expected_visits = 0;
	let root_slots = match documents.snapshot(root) {
		Some(snapshot) => {
			if cache.builder.node_count() == 0 {
				cache.builder.reserve_nodes(snapshot.node_count() * 2);
			}
			let slots = cache.slots_by_root.entry(snapshot.store_id()).or_default();
			if slots.injections_changed(documents) {
				slots.clear();
				slots.lower_with_host(documents.host());
			}
			if slots.is_empty() {
				expected_visits = snapshot.node_count();
				slots.reserve(expected_visits);
			}
			Some(slots)
		}
		None => None,
	};
	let mut detached_slots = SlotCache::default();
	let passes = Passes {
		construction: IrConstruction {
			builder: &mut cache.builder,
			translations: &mut cache.translations,
			instance_tree: &mut cache.instance_tree,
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
	let slots = root_slots.unwrap_or(&mut detached_slots);
	let lowered = Lowering::new(documents, passes, slots, expected_visits).lower_root(root);
	CompiledGraph {
		builder: &cache.builder,
		instance_tree: &cache.instance_tree,
		exports: lowered.exports,
		errors: lowered.errors,
		warnings: lowered.warnings,
		lowered_nodes: lowered.lowered_nodes,
		lowered_protos: lowered.lowered_protos,
		arena_generation: cache.arena_generation,
	}
}
