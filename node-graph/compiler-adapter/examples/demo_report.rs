#[path = "../benches/support/mod.rs"]
mod support;

use core_types::ProtoNodeIdentifier;
use graph_craft::util::DEMO_ART;
use graphene_compiler::compile::{CompileCache, CompiledGraph, compile};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::ir::{IrNodeId, IrNodeKind, IrType, IrTypeId};
use graphene_compiler::link::SingleDocument;
use rustc_hash::FxHashSet;
use support::{DOCUMENT, imported, open_demo, real_expansion, real_registry};

const CONTEXT_MODIFICATION: ProtoNodeIdentifier = graphene_core::context_modification::context_modification::IDENTIFIER;

fn main() {
	let registry = real_registry();
	let expansion = real_expansion();

	println!(
		"{:>26} {:>7} {:>9} {:>7} {:>8} {:>11} {:>16}",
		"document", "nodes", "IR nodes", "errors", "warnings", "nullified", "selections"
	);
	for name in DEMO_ART {
		let document = open_demo(name);
		let node_count = document.nodes.len() + document.definitions.values().map(|definition| definition.nodes.len()).sum::<usize>();

		let store = imported(&document, &expansion);
		let snapshot = SingleDocument {
			id: DOCUMENT,
			snapshot: store.current_snapshot().expect("the store is refreshed"),
		};
		let mut cache = CompileCache::new(&registry);
		let compiled = compile(DOCUMENT, &snapshot, &mut cache);

		let reachable = reachable_nodes(&compiled);
		let nullifications = reachable
			.iter()
			.filter(|&&id| matches!(compiled.node(id).kind, IrNodeKind::Proto { identifier, .. } if compiled.identifier(identifier) == CONTEXT_MODIFICATION.as_str()))
			.count();

		println!(
			"{name:>26} {node_count:>7} {:>9} {:>7} {:>8} {nullifications:>11} {:016x}",
			reachable.len(),
			compiled.errors.len(),
			compiled.warnings.len(),
			selection_fingerprint(&compiled, &reachable)
		);
		if let Some(error) = compiled.errors.first() {
			println!("{:>26} first error: {error:?}", "");
		}
	}
}

fn reachable_nodes(compiled: &CompiledGraph) -> FxHashSet<IrNodeId> {
	let mut visited = FxHashSet::default();
	let mut pending: Vec<IrNodeId> = compiled.exports.iter().flatten().copied().collect();
	while let Some(id) = pending.pop() {
		if visited.insert(id) {
			pending.extend_from_slice(compiled.inputs(id));
		}
	}
	visited
}

fn selection_fingerprint(compiled: &CompiledGraph, reachable: &FxHashSet<IrNodeId>) -> u64 {
	let mut selections: Vec<String> = reachable
		.iter()
		.filter_map(|&id| {
			let node = compiled.node(id);
			let IrNodeKind::Proto { identifier, .. } = node.kind else { return None };
			Some(format!("{}: {}", compiled.identifier(identifier), type_name(compiled, node.ty)))
		})
		.collect();
	selections.sort();
	ContentHash::of(&selections).0[0]
}

fn type_name(compiled: &CompiledGraph, ty: IrTypeId) -> String {
	match compiled.ty(ty) {
		IrType::Generic(name) => format!("'{}", compiled.type_name(name)),
		IrType::Concrete(name) => compiled.type_name(name).to_string(),
		IrType::Function { argument, output } => format!("{} -> {}", type_name(compiled, argument), type_name(compiled, output)),
		IrType::Item(element) => format!("Item<{}>", type_name(compiled, element)),
		IrType::List(element) => format!("List<{}>", type_name(compiled, element)),
	}
}
