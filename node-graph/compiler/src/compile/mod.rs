mod lower;
mod output;
#[cfg(test)]
mod tests;
mod translation;

pub use output::{CompileError, CompileErrorKind, CompiledGraph};

use crate::Snapshot;
use crate::ids::StoreId;
use crate::ir::IrBuilder;
use lower::Lowering;
use rustc_hash::FxHashMap;
use translation::IdTranslation;

#[derive(Default)]
pub struct CompileCache {
	builder: IrBuilder,
	translations: FxHashMap<StoreId, IdTranslation>,
}

pub fn compile<'cache>(snapshot: &Snapshot, cache: &'cache mut CompileCache) -> CompiledGraph<'cache> {
	cache.builder.clear_nodes();

	let translation = cache.translations.entry(snapshot.store_id()).or_default();
	let (exports, errors) = Lowering::new(snapshot, &mut cache.builder, translation).lower_root();
	CompiledGraph {
		builder: &cache.builder,
		exports,
		errors,
	}
}
