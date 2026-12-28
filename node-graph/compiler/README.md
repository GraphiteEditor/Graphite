# Graph compiler

The graph compiler turns document graphs into typed IR that an executor builds and runs.
It runs on every graph edit, so its performance is part of the editor's responsiveness.

| Crate | Purpose |
| --- | --- |
| `interface` (`graphene-compiler-interface`) | The types at the compiler's boundary: graph descriptions, deltas, sinks, types and registry descriptions |
| `core` (`graphene-compiler`) | Stores document graphs, hashes them by content and compiles them into IR, reusing work for unchanged content |
| `workspace` (`graphene-workspace`) | A set of document stores that link to each other, compiled as one |
| `adapter` (`graphene-compiler-adapter`) | Imports `graph-craft` document networks and the node registry into the compiler's terms |
| `executor` (`graphene-compiler-executor`) | Builds compiled graphs into node instances and evaluates them |

## Contributing

Coordinate changes to these crates with @TrueDoctor before opening a PR.

## Benchmarks

Measure performance with the criterion benches, comparing your branch against a baseline saved on master.

While iterating on a change, run the canary with the `fast-bench` profile, which skips LTO to build much faster.
The canary compiles the demo artwork and generated graphs as one quick workload:

```sh
git switch master
cargo bench --profile fast-bench -p graphene-compiler-adapter --bench canary -- --save-baseline master
git switch your-branch
cargo bench --profile fast-bench -p graphene-compiler-adapter --bench canary -- --baseline master
```

Next to it runs a fixed reference workload that shows how fast the machine is running.
If the reference moved between the two runs, the machine's speed changed and the comparison isn't reliable.

Before opening a PR, run the full suite with the default profile, which uses LTO like the shipped editor.
Criterion keeps baselines regardless of profile, so build both sides of a comparison with the same one:

```sh
git switch master
cargo bench -p graphene-compiler -p graphene-compiler-adapter -p graphene-compiler-executor -- --save-baseline master
git switch your-branch
cargo bench -p graphene-compiler -p graphene-compiler-adapter -p graphene-compiler-executor -- --baseline master
```

| Bench | Measures |
| --- | --- |
| `core/benches/synthetic.rs` | Cold compiles and recompiles of generated graphs (chains, lattices, instances) that each stress one dimension |
| `adapter/benches/demos.rs` | Importing, editing and compiling the demo artwork |
| `executor/benches/end_to_end.rs` | Compiling and updating the demo artwork through the runtime, compared with the legacy executor |

Close other programs and keep the machine on AC power while benchmarking.

CI posts instruction counts on each PR.
They come from Callgrind, which simulates caches and branch prediction but only models the hardware, so they can be off from real-world performance.
Confirm any change they show with the criterion benches.
