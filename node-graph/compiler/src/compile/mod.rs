mod lower;
mod output;
#[cfg(test)]
mod tests;
mod translation;

pub use output::{CompileError, CompileErrorKind, CompiledGraph};

use crate::Snapshot;
use crate::ir::{IrArena, IrInterner};
use lower::Lowering;
use translation::IdTranslation;

#[derive(Default)]
pub struct CompileCache {
	interner: IrInterner,
	translation: IdTranslation,
	arena: IrArena,
}

pub fn compile<'cache>(snapshot: &Snapshot, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.arena.clear();

	let (exports, errors) = Lowering::new(snapshot, &mut cache.interner, &mut cache.translation, &mut cache.arena).lower_root();
	CompiledGraph { arena: &cache.arena, exports, errors }
}
