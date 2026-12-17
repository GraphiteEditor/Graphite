mod support;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeInput, NodeNetwork};
use graph_craft::util::DEMO_ART;
use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, PreparedRegistry, compile};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{InputDescription, ValueDescription};
use graphene_compiler::ids::{NetworkLocation, NodeId};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::preprocessor::Preprocessor;
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler::sink::GraphSink;
use graphene_compiler::types::TypeHandle;
use std::hint::black_box;
use std::sync::Arc;
use support::{DOCUMENT, import, imported, open_demo, real_preprocessor, real_registry};

fn number(value: u64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: TypeHandle::item(TypeHandle::concrete("f64")),
		hash: ContentHash([value, 0]),
		#[expect(clippy::cast_precision_loss, reason = "only distinct benchmark values are needed")]
		payload: Arc::new(value as f64),
		constant: None,
	})
}

fn edited_number_input(document: &NodeNetwork) -> Option<(NodeId, u32)> {
	document
		.nodes
		.iter()
		.filter_map(|(id, node)| {
			let (index, _) = (0..).zip(&node.inputs).find(|(_, input)| is_number_value(input))?;
			Some((NodeId(id.0), index))
		})
		.min_by_key(|(id, _)| id.0)
}

fn is_number_value(input: &NodeInput) -> bool {
	matches!(input, NodeInput::Value { tagged_value, .. } if matches!(**tagged_value, TaggedValue::Number(_)))
}

fn store_benches(criterion: &mut Criterion, demos: &[(&str, NodeNetwork)], preprocessor: &Preprocessor) {
	let mut group = criterion.benchmark_group("import and refresh");
	for (name, document) in demos {
		group.bench_function(*name, |bencher| {
			bencher.iter(|| {
				let mut store = Store::default();
				import(preprocessor, &mut store, document);
				black_box(store.snapshot(&NoLinks).root_hash())
			});
		});
	}
	group.finish();

	let mut group = criterion.benchmark_group("value edit");
	for (name, document) in demos {
		let Some((node, input)) = edited_number_input(document) else { continue };
		let mut store = imported(document, preprocessor);
		let mut run = 0;
		group.bench_function(*name, |bencher| {
			bencher.iter(|| {
				run += 1;
				store.set_input(NetworkLocation::Root, node, input, number(run)).expect("the input exists");
				black_box(store.snapshot(&NoLinks).root_hash())
			});
		});
	}
	group.finish();

	let mut group = criterion.benchmark_group("structural edit");
	for (name, document) in demos {
		let Some((node, _)) = edited_number_input(document) else { continue };
		let mut store = imported(document, preprocessor);
		let mut visible = true;
		group.bench_function(*name, |bencher| {
			bencher.iter(|| {
				visible = !visible;
				store.set_visibility(NetworkLocation::Root, node, visible).expect("the node exists");
				black_box(store.snapshot(&NoLinks).root_hash())
			});
		});
	}
	group.finish();
}

fn compile_benches(criterion: &mut Criterion, demos: &[(&str, NodeNetwork)], registry: &RegistryDescription, preprocessor: &Preprocessor) {
	let prepared = PreparedRegistry::new(registry);
	let stores: Vec<(&str, Store)> = demos.iter().map(|(name, document)| (*name, imported(document, preprocessor))).collect();
	let documents: Vec<(&str, SingleDocument)> = stores
		.iter()
		.map(|(name, store)| {
			let snapshot = store.current_snapshot().expect("the store is refreshed");
			(*name, SingleDocument { id: DOCUMENT, snapshot })
		})
		.collect();

	let mut group = criterion.benchmark_group("cold compile");
	for (name, document) in &documents {
		group.bench_function(*name, |bencher| {
			bencher.iter_batched_ref(
				|| CompileCache::from_prepared(&prepared),
				|cache| black_box(compile(DOCUMENT, document, cache).exports.len()),
				BatchSize::LargeInput,
			);
		});
	}
	group.finish();

	let mut group = criterion.benchmark_group("flushed compile");
	for (name, document) in &documents {
		let mut cache = CompileCache::from_prepared(&prepared).with_flush_threshold(1);
		compile(DOCUMENT, document, &mut cache);
		group.bench_function(*name, |bencher| bencher.iter(|| black_box(compile(DOCUMENT, document, &mut cache).exports.len())));
	}
	group.finish();

	let mut group = criterion.benchmark_group("recompile");
	for (name, document) in &documents {
		let mut cache = CompileCache::from_prepared(&prepared);
		compile(DOCUMENT, document, &mut cache);
		group.bench_function(*name, |bencher| bencher.iter(|| black_box(compile(DOCUMENT, document, &mut cache).exports.len())));
	}
	group.finish();
}

fn edit_benches(criterion: &mut Criterion, demos: &[(&str, NodeNetwork)], registry: &RegistryDescription, preprocessor: &Preprocessor) {
	let prepared = PreparedRegistry::new(registry);
	let mut group = criterion.benchmark_group("edit and recompile");
	for (name, document) in demos {
		let Some((node, input)) = edited_number_input(document) else { continue };

		for structural in [false, true] {
			let mut store = imported(document, preprocessor);
			let mut cache = CompileCache::from_prepared(&prepared);
			let mut run = 0;
			let mut edit_and_compile = |store: &mut Store, cache: &mut CompileCache| {
				run += 1;
				let edited = if structural {
					store.set_visibility(NetworkLocation::Root, node, run % 2 == 0)
				} else {
					store.set_input(NetworkLocation::Root, node, input, number(run))
				};
				edited.expect("the node exists");
				let document = SingleDocument {
					id: DOCUMENT,
					snapshot: store.snapshot(&NoLinks),
				};
				compile(DOCUMENT, &document, cache).lowered_nodes
			};

			edit_and_compile(&mut store, &mut cache);
			let kind = if structural { "structural" } else { "value" };
			println!("{name} {kind} edit lowers {} nodes", edit_and_compile(&mut store, &mut cache));
			group.bench_function(format!("{name}/{kind}"), |bencher| bencher.iter(|| black_box(edit_and_compile(&mut store, &mut cache))));
		}
	}
	group.finish();
}

fn demos(criterion: &mut Criterion) {
	let registry = real_registry();
	let preprocessor = real_preprocessor();
	let demos: Vec<(&str, NodeNetwork)> = DEMO_ART.iter().map(|&name| (name, open_demo(name))).collect();

	store_benches(criterion, &demos, &preprocessor);
	compile_benches(criterion, &demos, &registry, &preprocessor);
	edit_benches(criterion, &demos, &registry, &preprocessor);
}

criterion_group!(benches, demos);
criterion_main!(benches);
