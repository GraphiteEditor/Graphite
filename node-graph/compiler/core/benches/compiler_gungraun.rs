mod workloads;

use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, PreparedRegistry, compile};
use graphene_compiler::ids::{NetworkLocation, NodeId};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::sink::GraphSink;
use gungraun::prelude::*;
use std::hint::black_box;
use workloads::{DEFINITION_LENGTH, DOCUMENT};

#[derive(Clone, Copy)]
enum Workload {
	Chain,
	AdaptedChain,
	Lattice,
	Instances,
}

impl Workload {
	fn store(self) -> Store {
		match self {
			Self::Chain => workloads::chain(1024, "f64"),
			Self::AdaptedChain => workloads::chain(1024, "String"),
			Self::Lattice => workloads::lattice(32, 32),
			Self::Instances => workloads::instances(16),
		}
	}

	fn source(self) -> NodeId {
		match self {
			Self::Chain | Self::AdaptedChain | Self::Lattice => NodeId(0),
			Self::Instances => NodeId(DEFINITION_LENGTH),
		}
	}

	fn uncompiled(self) -> Compilation {
		Compilation {
			store: self.store(),
			cache: CompileCache::from_prepared(&PreparedRegistry::new(&workloads::registry())),
		}
	}

	fn compiled(self) -> Compilation {
		let mut compilation = self.uncompiled();
		compilation.compile();
		compilation
	}

	fn compiled_then_value_edited(self) -> Compilation {
		let mut compilation = self.compiled();
		let edited = workloads::value(workloads::item("f64"), 1);
		compilation.store.set_input(NetworkLocation::Root, self.source(), 0, edited).unwrap();
		compilation
	}

	fn compiled_then_hidden(self) -> Compilation {
		let mut compilation = self.compiled();
		compilation.store.set_visibility(NetworkLocation::Root, self.source(), false).unwrap();
		compilation
	}
}

struct Compilation {
	store: Store,
	cache: CompileCache,
}

impl Compilation {
	fn compile(&mut self) -> usize {
		let document = SingleDocument {
			id: DOCUMENT,
			snapshot: self.store.snapshot(&NoLinks),
		};
		compile(DOCUMENT, &document, &mut self.cache).lowered_nodes
	}
}

#[library_benchmark]
#[benches::workloads(args = [Workload::Chain, Workload::AdaptedChain, Workload::Lattice, Workload::Instances], setup = Workload::uncompiled)]
fn cold_compile(mut compilation: Compilation) -> Compilation {
	black_box(compilation.compile());
	compilation
}

#[library_benchmark]
#[benches::workloads(args = [Workload::Chain, Workload::AdaptedChain, Workload::Lattice, Workload::Instances], setup = Workload::compiled)]
fn unchanged_recompile(mut compilation: Compilation) -> Compilation {
	black_box(compilation.compile());
	compilation
}

#[library_benchmark]
#[benches::workloads(args = [Workload::Chain, Workload::AdaptedChain, Workload::Lattice, Workload::Instances], setup = Workload::compiled_then_value_edited)]
fn value_edit_recompile(mut compilation: Compilation) -> Compilation {
	black_box(compilation.compile());
	compilation
}

#[library_benchmark]
#[benches::workloads(args = [Workload::Chain, Workload::AdaptedChain, Workload::Lattice, Workload::Instances], setup = Workload::compiled_then_hidden)]
fn hidden_node_recompile(mut compilation: Compilation) -> Compilation {
	black_box(compilation.compile());
	compilation
}

library_benchmark_group!(name = compiler_group; benchmarks = cold_compile, unchanged_recompile, value_edit_recompile, hidden_node_recompile);

main!(library_benchmark_groups = compiler_group);
