mod lower;
mod output;
#[cfg(test)]
mod tests;
mod translation;

pub use output::{CompileError, CompileErrorKind, CompiledGraph};

use crate::Snapshot;
use crate::ids::StoreId;
use crate::ir::{IrArena, IrInterner};
use lower::Lowering;
use rustc_hash::FxHashMap;
use translation::IdTranslation;

#[derive(Default)]
pub struct CompileCache {
	interner: IrInterner,
	translations: FxHashMap<StoreId, IdTranslation>,
	arena: IrArena,
}

pub fn compile<'cache>(snapshot: &Snapshot, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.arena.clear();

	let translation = cache.translations.entry(snapshot.store_id()).or_default();
	let (exports, errors) = Lowering::new(snapshot, &mut cache.interner, translation, &mut cache.arena).lower_root();
	CompiledGraph { arena: &cache.arena, exports, errors }
}
