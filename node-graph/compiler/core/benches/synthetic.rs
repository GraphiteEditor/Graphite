mod workloads;

use criterion::{BatchSize, BenchmarkGroup, Criterion, Throughput, criterion_group, criterion_main, measurement::WallTime};
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, PreparedRegistry, compile};
use graphene_compiler::link::{NoLinks, SingleDocument};
use std::hint::black_box;
use workloads::{DEFINITION_LENGTH, DOCUMENT};

const SMALL: u64 = 1024;
const LARGE: u64 = 65_536;

struct Workload {
	name: String,
	lowered_nodes: u64,
	store: Store,
}

impl Workload {
	fn chain(length: u64) -> Self {
		Self {
			name: format!("chain {length}"),
			lowered_nodes: length,
			store: workloads::chain(length, "f64"),
		}
	}

	fn adapted_chain(length: u64) -> Self {
		Self {
			name: format!("adapted chain {length}"),
			lowered_nodes: length,
			store: workloads::chain(length, "String"),
		}
	}

	fn lattice(side: u64) -> Self {
		Self {
			name: format!("lattice {side}x{side}"),
			lowered_nodes: side * side,
			store: workloads::lattice(side, side),
		}
	}

	fn instances(count: u64) -> Self {
		Self {
			name: format!("instances {count}x{DEFINITION_LENGTH}"),
			lowered_nodes: count * (DEFINITION_LENGTH + 1),
			store: workloads::instances(count),
		}
	}
}

fn workloads() -> Vec<Workload> {
	vec![
		Workload::chain(SMALL),
		Workload::chain(LARGE),
		Workload::adapted_chain(SMALL),
		Workload::adapted_chain(LARGE),
		Workload::lattice(32),
		Workload::lattice(256),
		Workload::instances(16),
		Workload::instances(1024),
	]
}

fn cold_compile(group: &mut BenchmarkGroup<WallTime>, workload: &mut Workload, prepared: &PreparedRegistry) {
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: workload.store.snapshot(&NoLinks),
	};

	group.throughput(Throughput::Elements(workload.lowered_nodes));
	group.bench_function(&workload.name, |bencher| {
		bencher.iter_batched_ref(
			|| CompileCache::from_prepared(prepared),
			|cache| black_box(compile(DOCUMENT, &document, cache).lowered_nodes),
			BatchSize::LargeInput,
		);
	});
}

fn recompile(group: &mut BenchmarkGroup<WallTime>, workload: &mut Workload, prepared: &PreparedRegistry) {
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: workload.store.snapshot(&NoLinks),
	};
	let mut cache = CompileCache::from_prepared(prepared);
	compile(DOCUMENT, &document, &mut cache);

	group.bench_function(&workload.name, |bencher| bencher.iter(|| black_box(compile(DOCUMENT, &document, &mut cache).lowered_nodes)));
}

fn synthetic(criterion: &mut Criterion) {
	let prepared = PreparedRegistry::new(&workloads::registry());
	let mut workloads = workloads();

	let mut group = criterion.benchmark_group("cold compile");
	group.sample_size(20);
	for workload in &mut workloads {
		cold_compile(&mut group, workload, &prepared);
	}
	group.finish();

	let mut group = criterion.benchmark_group("recompile");
	for workload in &mut workloads {
		recompile(&mut group, workload, &prepared);
	}
	group.finish();
}

criterion_group!(benches, synthetic);
criterion_main!(benches);
