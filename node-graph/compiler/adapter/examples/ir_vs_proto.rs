#[path = "../benches/support/mod.rs"]
mod support;

use core_types::runtime::{AsyncRuntime, Spawn, Task};
use graph_craft::document::{NodeId, NodeNetwork};
use graph_craft::graphene_compiler::Compiler;
use graph_craft::proto::{ConstructionArgs, TypingContext};
use graph_craft::util::DEMO_ART;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler::link::SingleDocument;
use graphene_compiler::registry::RegistryDescription;
use graphene_std::variable_types::ResolvedVariables;
use interpreted_executor::node_registry::NODE_REGISTRY;
use interpreted_executor::util::wrap_network_in_scope;
use preprocessor::Preprocessor;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::sync::Arc;
use support::demo_artwork::open_demo;
use support::{DOCUMENT, imported, real_preprocessor, real_registry};

const VALUE: &str = "<value>";
const CLONED_NODE: &str = "core_types::value::ClonedNode";

type IdentifierCounts = BTreeMap<String, usize>;

struct NoSpawner;

impl Spawn for NoSpawner {
	fn spawn(&self, _task: Task) {}
}

fn main() {
	let registry = real_registry();
	let ir_preprocessor = real_preprocessor();
	let preprocessor = Preprocessor::new();

	for name in DEMO_ART {
		let document = open_demo(name);
		println!("{name}");

		let proto = match proto_identifiers(document.clone(), &preprocessor) {
			Ok(counts) => counts,
			Err(error) => {
				println!("  the old pipeline fails: {error}");
				continue;
			}
		};
		let ir = ir_identifiers(&document, &registry, &ir_preprocessor);

		let identifiers: FxHashSet<&String> = proto.keys().chain(ir.keys()).collect();
		let mut differences: Vec<(&String, usize, usize)> = identifiers
			.into_iter()
			.map(|identifier| (identifier, proto.get(identifier).copied().unwrap_or(0), ir.get(identifier).copied().unwrap_or(0)))
			.filter(|(_, proto_count, ir_count)| proto_count != ir_count)
			.collect();
		differences.sort();

		println!("  {:>6} {:>6}  proto nodes {}, IR nodes {}", "proto", "IR", proto.values().sum::<usize>(), ir.values().sum::<usize>());
		for (identifier, proto_count, ir_count) in differences {
			println!("  {proto_count:>6} {ir_count:>6}  {identifier}");
		}
	}
}

fn proto_identifiers(document: NodeNetwork, preprocessor: &Preprocessor) -> Result<IdentifierCounts, String> {
	let runtime = AsyncRuntime::new(Arc::new(NoSpawner)).handle();
	let mut network = wrap_network_in_scope(document, Arc::default(), runtime, ResolvedVariables::default());
	preprocessor.preprocess(&mut network, &Default::default()).map_err(|error| error.to_string())?;
	let proto_network = Compiler {}.compile_single(network).map_err(|error| error.to_string())?.network;

	let mut typing = TypingContext::new(&NODE_REGISTRY);
	typing.update(&proto_network).map_err(|errors| format!("{errors:?}"))?;

	let nodes: FxHashMap<NodeId, _> = proto_network.nodes.iter().map(|(id, node)| (*id, node)).collect();
	let mut reached = FxHashSet::default();
	let mut pending = vec![proto_network.output];
	let mut counts = IdentifierCounts::new();

	while let Some(id) = pending.pop() {
		if !reached.insert(id) {
			continue;
		}
		let Some(node) = nodes.get(&id) else { continue };

		let identifier = node.identifier.as_str();
		let counted = if identifier == CLONED_NODE { VALUE } else { identifier };
		*counts.entry(counted.to_string()).or_default() += 1;

		for (_, promotion) in typing.promotions(id).into_iter().flatten() {
			*counts.entry(promotion.adapter_identifier().as_str().to_string()).or_default() += 1;
		}
		if let ConstructionArgs::Nodes(inputs) = &node.construction_args {
			pending.extend(inputs.iter().copied());
		}
	}
	Ok(counts)
}

fn ir_identifiers(document: &NodeNetwork, registry: &RegistryDescription, preprocessor: &graphene_compiler::preprocessor::Preprocessor) -> IdentifierCounts {
	let store = imported(document, preprocessor);
	let snapshot = SingleDocument {
		id: DOCUMENT,
		snapshot: store.current_snapshot().expect("the store is refreshed"),
	};
	let mut cache = CompileCache::new(registry);
	let compiled = compile(DOCUMENT, &snapshot, &mut cache);
	if let Some(error) = compiled.errors.first() {
		println!("  the IR has {} errors, the first: {error:?}", compiled.errors.len());
	}

	let mut reached = FxHashSet::default();
	let mut pending: Vec<IrNodeId> = compiled.exports.iter().flatten().copied().collect();
	let mut counts = IdentifierCounts::new();

	while let Some(id) = pending.pop() {
		if !reached.insert(id) {
			continue;
		}
		*counts.entry(ir_identifier(&compiled, id)).or_default() += 1;
		pending.extend_from_slice(compiled.inputs(id));
	}
	counts
}

fn ir_identifier(compiled: &CompiledGraph, id: IrNodeId) -> String {
	match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => compiled.identifier(identifier).to_string(),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => VALUE.to_string(),
	}
}
