use graphene_compiler::Store;
use graphene_compiler::compile::{CompileCache, compile};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription, ValueDescription};
use graphene_compiler::ids::{DocumentId, NetworkId, NetworkLocation, NodeId};
use graphene_compiler::link::{NoLinks, SingleDocument};
use graphene_compiler::registry::{AdapterDescription, AdapterKind, NodeMetadataDescription, RegistryDescription, SignatureDescription};
use graphene_compiler::sink::GraphSink;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DOCUMENT: DocumentId = DocumentId(0);
const ROOT: NetworkLocation = NetworkLocation::Root;
const DEFINITION_ID: NetworkId = NetworkId(1);
const DEFINITION: NetworkLocation = NetworkLocation::Definition(DEFINITION_ID);
const DEFINITION_LENGTH: u64 = 64;
const RUNS: usize = 11;

fn concrete(name: &str) -> TypeDescription {
	TypeDescription::Concrete(name.to_string())
}

fn item(element: &str) -> TypeDescription {
	TypeDescription::Item(Box::new(concrete(element)))
}

fn wire(output: TypeDescription) -> TypeDescription {
	TypeDescription::Function {
		argument: Box::new(concrete("Context")),
		output: Box::new(output),
	}
}

fn signature(identifier: &str, inputs: Vec<TypeDescription>, output: TypeDescription) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs,
		output,
	}
}

fn registry() -> RegistryDescription {
	RegistryDescription {
		context: concrete("Context"),
		signatures: vec![
			signature("Combine", vec![wire(item("f64")), wire(item("f64"))], item("f64")),
			signature("Offset", vec![wire(item("f64")), wire(item("f64"))], item("f64")),
			signature("Parse", vec![wire(item("String"))], item("f64")),
		],
		nodes: vec![NodeMetadataDescription {
			identifier: "Parse".to_string(),
			compile_metadata: CompileMetadataDescription::default(),
			adapter: Some(AdapterDescription {
				kind: AdapterKind::Conversion,
				secondary_inputs: Vec::new(),
			}),
		}],
		nullification: None,
	}
}

fn value(ty: TypeDescription, content: u64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty,
		hash: ContentHash([content, 0]),
		payload: Arc::new(content),
		constant: None,
	})
}

fn reads(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}

fn node(implementation: ImplementationDescription, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs,
		call_argument: concrete("Context"),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn proto(identifier: &str, inputs: Vec<InputDescription>) -> NodeDescription {
	node(ImplementationDescription::ProtoNode(identifier.to_string()), inputs)
}

fn previous_or_value(index: u64) -> InputDescription {
	if index == 0 { value(item("f64"), 0) } else { reads(index - 1) }
}

fn chain(length: u64, offset_type: &str) -> Store {
	let mut store = Store::default();
	for index in 0..length {
		let offset = value(item(offset_type), index);
		store.add_node(ROOT, NodeId(index), proto("Offset", vec![previous_or_value(index), offset])).unwrap();
	}
	store.set_export(ROOT, 0, Some(reads(length - 1))).unwrap();
	store
}

fn lattice(width: u64, depth: u64) -> Store {
	let mut store = Store::default();
	let id = |layer: u64, column: u64| layer * width + column;
	for column in 0..width {
		store
			.add_node(ROOT, NodeId(id(0, column)), proto("Offset", vec![value(item("f64"), column), value(item("f64"), 1)]))
			.unwrap();
	}
	for layer in 1..depth {
		for column in 0..width {
			let inputs = vec![reads(id(layer - 1, column)), reads(id(layer - 1, (column + 1) % width))];
			store.add_node(ROOT, NodeId(id(layer, column)), proto("Combine", inputs)).unwrap();
		}
	}
	for column in 0..width {
		store.set_export(ROOT, u32::try_from(column).unwrap(), Some(reads(id(depth - 1, column)))).unwrap();
	}
	store
}

fn instances(count: u64) -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID).unwrap();
	for index in 0..DEFINITION_LENGTH {
		let previous = if index == 0 { InputDescription::Import { index: 0 } } else { reads(index - 1) };
		store.add_node(DEFINITION, NodeId(index), proto("Offset", vec![previous, value(item("f64"), index)])).unwrap();
	}
	store.set_export(DEFINITION, 0, Some(reads(DEFINITION_LENGTH - 1))).unwrap();

	for instance in 0..count {
		let id = DEFINITION_LENGTH + instance;
		let input = if instance == 0 { value(item("f64"), 0) } else { reads(id - 1) };
		store.add_node(ROOT, NodeId(id), node(ImplementationDescription::Network(DEFINITION_ID), vec![input])).unwrap();
	}
	store.set_export(ROOT, 0, Some(reads(DEFINITION_LENGTH + count - 1))).unwrap();
	store
}

fn median(mut samples: Vec<Duration>) -> Duration {
	samples.sort();
	samples[samples.len() / 2]
}

fn measure(name: &str, lowered_nodes_per_compile: u64, mut store: Store, registry: &RegistryDescription) {
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};

	let cold = median(
		(0..RUNS)
			.map(|_| {
				let mut cache = CompileCache::new(registry);
				let start = Instant::now();
				let compiled = compile(DOCUMENT, &document, &mut cache);
				assert_eq!(compiled.errors, []);
				start.elapsed()
			})
			.collect(),
	);

	let mut cache = CompileCache::new(registry);
	compile(DOCUMENT, &document, &mut cache);
	let recompile = median((0..RUNS).map(|_| time(|| compile(DOCUMENT, &document, &mut cache).lowered_nodes)).collect());

	#[expect(clippy::cast_precision_loss, reason = "a rate only needs a few significant digits")]
	let per_node = cold.as_nanos() as f64 / lowered_nodes_per_compile as f64;
	println!("{name:>24} {lowered_nodes_per_compile:>9} {cold:>12.3?} {per_node:>10.1} ns {recompile:>10.3?}");
}

fn time<Output>(work: impl FnOnce() -> Output) -> Duration {
	let start = Instant::now();
	std::hint::black_box(work());
	start.elapsed()
}

fn profile(workload: &str, registry: &RegistryDescription) {
	let mut store = match workload {
		"chain" => chain(65_536, "f64"),
		"adapted" => chain(65_536, "String"),
		"lattice" => lattice(256, 256),
		_ => instances(1024),
	};
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};
	for _ in 0..50 {
		let mut cache = CompileCache::new(registry);
		std::hint::black_box(compile(DOCUMENT, &document, &mut cache).lowered_nodes);
	}
}

fn main() {
	let registry = registry();
	if let Some(workload) = std::env::args().nth(1) {
		profile(&workload, &registry);
		return;
	}

	println!("{:>24} {:>9} {:>12} {:>13} {:>10}", "workload", "lowered", "cold", "per node", "recompile");
	for length in [1024, 4096, 16_384, 65_536] {
		measure(&format!("chain {length}"), length, chain(length, "f64"), &registry);
	}
	for length in [1024, 4096, 16_384, 65_536] {
		measure(&format!("adapted chain {length}"), length, chain(length, "String"), &registry);
	}
	for side in [32, 64, 128, 256] {
		measure(&format!("lattice {side}x{side}"), side * side, lattice(side, side), &registry);
	}
	for count in [16, 64, 256, 1024] {
		measure(&format!("instances {count}x{DEFINITION_LENGTH}"), count * (DEFINITION_LENGTH + 1), instances(count), &registry);
	}
}
