mod support;
#[path = "../../compiler/benches/workloads/mod.rs"]
mod workloads;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use graph_craft::document::NodeNetwork;
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, PreparedRegistry, compile};
use graphene_compiler::ids::DocumentId;
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler_adapter::import_document;
use rustc_hash::FxHashMap;
use std::hint::black_box;
use std::time::Duration;
use support::{DOCUMENT, imported, open_demo, real_expansion, real_registry};

const REFERENCE_VALUES: usize = 200_000;
const REFERENCE_KEYS: u64 = 50_000;

struct Demo {
	document: NodeNetwork,
	store: Store,
	flushing_cache: CompileCache,
	warm_cache: CompileCache,
}

fn compile_snapshot(id: DocumentId, store: &Store, cache: &mut CompileCache) -> usize {
	let document = SingleDocument {
		id,
		snapshot: store.current_snapshot().expect("the store is refreshed"),
	};
	compile(id, &document, cache).exports.len()
}

fn canary(criterion: &mut Criterion) {
	let real = PreparedRegistry::new(&real_registry());
	let expansion = real_expansion();
	let synthetic_registry = PreparedRegistry::new(&workloads::registry());

	let mut demos: Vec<Demo> = DEMO_ART
		.iter()
		.map(|&name| {
			let document = open_demo(name);
			let store = imported(&document, &expansion);
			let mut flushing_cache = CompileCache::from_prepared(&real).with_flush_threshold(1);
			let mut warm_cache = CompileCache::from_prepared(&real);
			compile_snapshot(DOCUMENT, &store, &mut flushing_cache);
			compile_snapshot(DOCUMENT, &store, &mut warm_cache);
			Demo {
				document,
				store,
				flushing_cache,
				warm_cache,
			}
		})
		.collect();
	let synthetic_stores: Vec<Store> = [workloads::chain(4096, "f64"), workloads::chain(4096, "String"), workloads::lattice(64, 64), workloads::instances(64)]
		.into_iter()
		.map(|mut store| {
			store.snapshot(&NoLinks);
			store
		})
		.collect();

	let mut group = criterion.benchmark_group("canary");
	group.sample_size(30).warm_up_time(Duration::from_secs(3)).measurement_time(Duration::from_secs(5));
	let demo_count = demos.len();
	group.bench_function("everything", |bencher| {
		bencher.iter_batched_ref(
			|| {
				let demo_caches: Vec<CompileCache> = (0..demo_count).map(|_| CompileCache::from_prepared(&real)).collect();
				let synthetic_caches: Vec<CompileCache> = synthetic_stores.iter().map(|_| CompileCache::from_prepared(&synthetic_registry)).collect();
				(demo_caches, synthetic_caches)
			},
			|(demo_caches, synthetic_caches)| {
				for (demo, cold_cache) in demos.iter_mut().zip(demo_caches.iter_mut()) {
					let mut store = Store::default();
					import_document(&mut store, &expansion, &demo.document).expect("the demo imports");
					black_box(store.snapshot(&NoLinks).root_hash());

					black_box(compile_snapshot(DOCUMENT, &demo.store, cold_cache));
					black_box(compile_snapshot(DOCUMENT, &demo.store, &mut demo.flushing_cache));
					black_box(compile_snapshot(DOCUMENT, &demo.store, &mut demo.warm_cache));
				}
				for (store, cache) in synthetic_stores.iter().zip(synthetic_caches.iter_mut()) {
					black_box(compile_snapshot(workloads::DOCUMENT, store, cache));
				}
			},
			BatchSize::LargeInput,
		);
	});
	group.bench_function("reference", |bencher| bencher.iter(|| black_box(reference_workload())));
	group.finish();
}

fn reference_workload() -> usize {
	let mut state = 0x9E37_79B9_7F4A_7C15_u64;
	let mut values: Vec<u64> = (0..REFERENCE_VALUES)
		.map(|_| {
			state ^= state << 13;
			state ^= state >> 7;
			state ^= state << 17;
			state
		})
		.collect();
	values.sort_unstable();

	let distinct: FxHashMap<u64, usize> = values.iter().enumerate().map(|(index, &value)| (value % REFERENCE_KEYS, index)).collect();
	distinct.len()
}

criterion_group!(benches, canary);
criterion_main!(benches);
