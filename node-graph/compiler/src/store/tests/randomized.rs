use super::*;
use crate::content_hash::ContentHash;
use crate::description::ValueDescription;
use crate::ids::{DocumentId, HashTarget, Link};
use crate::link::LinkedTargets;
use crate::store::graph::{HashContext, RehashOrder};
use std::sync::Arc;

const RUNS: u64 = 1000;
const STEPS_PER_RUN: u64 = 40;
const LINK: Link = Link {
	document: DocumentId(9),
	network: NetworkLocation::Root,
};

struct Random(u64);

impl Random {
	fn next(&mut self) -> u64 {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		self.0
	}

	fn below(&mut self, limit: u64) -> u64 {
		self.next() % limit
	}

	fn index_below(&mut self, limit: u32) -> u32 {
		u32::try_from(self.below(u64::from(limit))).expect("the limit fits in 32 bits")
	}
}

struct LinkedTarget {
	variant: u64,
	free_scope_keys: Vec<String>,
}

impl LinkedTarget {
	fn new(variant: u64) -> Self {
		let free_scope_keys = if variant == 2 { vec!["key".to_string()] } else { Vec::new() };
		Self { variant, free_scope_keys }
	}
}

impl LinkedTargets for LinkedTarget {
	fn network_hash(&self, _link: Link) -> Option<ContentHash> {
		(self.variant != 0).then_some(ContentHash([self.variant, 0]))
	}

	fn free_scope_keys(&self, _link: Link) -> &[String] {
		&self.free_scope_keys
	}
}

fn random_value(random: &mut Random) -> InputDescription {
	let content = random.below(3);
	let ty = if random.below(4) == 0 { "u32" } else { "f64" };
	InputDescription::Value(ValueDescription {
		ty: TypeDescription::Concrete(ty.to_string()),
		hash: ContentHash([content, 0]),
		payload: Arc::new(content),
		constant: None,
	})
}

fn random_input(random: &mut Random) -> InputDescription {
	match random.below(5) {
		0 | 1 => reads(random.below(6)),
		2 => random_value(random),
		3 => InputDescription::Scope(random_scope_key(random)),
		_ => import(0),
	}
}

fn random_scope_key(random: &mut Random) -> String {
	if random.below(2) == 0 { "key" } else { "other" }.to_string()
}

fn random_location(random: &mut Random) -> NetworkLocation {
	match random.below(3) {
		0 => NetworkLocation::Root,
		definition => NetworkLocation::Definition(NetworkId(definition)),
	}
}

fn random_node(random: &mut Random) -> NodeDescription {
	let implementation = match random.below(5) {
		0 => ImplementationDescription::Network(NetworkId(1 + random.below(2))),
		1 => ImplementationDescription::Linked(LINK),
		_ => ImplementationDescription::ProtoNode(if random.below(2) == 0 { "Add" } else { "Multiply" }.to_string()),
	};
	let inputs = (0..random.below(3)).map(|_| random_input(random)).collect();

	let mut node = NodeDescription {
		implementation,
		..proto_node("", inputs)
	};
	node.compile_metadata.constant_inputs = random.below(4);
	node
}

fn apply_random_operation(store: &mut Store, seed: u64) {
	let mut random = Random(seed);
	let location = random_location(&mut random);
	let id = NodeId(random.below(6));

	let _ = match random.below(11) {
		0 | 1 => store.add_node(location, id, random_node(&mut random)),
		2 => store.replace_node(location, id, random_node(&mut random)),
		3 => store.remove_node(location, id),
		4 | 5 => {
			let index = random.index_below(2);
			store.set_input(location, id, index, random_input(&mut random))
		}
		6 => {
			let inputs = (0..random.below(3)).map(|_| random_input(&mut random)).collect();
			store.set_inputs(location, id, inputs)
		}
		7 => {
			let index = random.index_below(2);
			let export = (random.below(4) != 0).then(|| random_input(&mut random));
			store.set_export(location, index, export)
		}
		8 => {
			let injection = (random.below(2) == 0).then(|| ScopeInjection {
				node: id,
				ty: TypeDescription::Concrete("f64".to_string()),
			});
			store.set_scope_injection(location, random_scope_key(&mut random), injection)
		}
		9 => store.add_network(NetworkId(1 + random.below(2))),
		_ => store.remove_network(NetworkId(1 + random.below(2))),
	};
}

fn rehash_everything(store: &mut Store, order: RehashOrder, linked: &impl LinkedTargets) -> Vec<(HashTarget, Option<ContentHash>)> {
	let linked_scope_keys = store.intern_linked_scope_keys(linked);
	let context = HashContext {
		identifiers: &store.identifiers,
		context_names: &store.context_names,
		types: &store.types,
		linked,
		linked_scope_keys: &linked_scope_keys,
	};
	store.graph.rehash_everything(order, &context);
	store.graph.all_hashes()
}

#[test]
fn incremental_refresh_matches_a_full_rehash_in_either_order() {
	for run in 0..RUNS {
		let mut random = Random(0x9E37_79B9_7F4A_7C15 ^ (run * 7919 + 1));
		let mut incremental = Store::default();
		let mut forward = Store::default();
		let mut backward = Store::default();
		let mut linked_target = 1;

		for step in 0..STEPS_PER_RUN {
			let seed = random.next() | 1;
			if random.below(10) == 0 {
				linked_target = random.below(3);
			} else {
				apply_random_operation(&mut incremental, seed);
				apply_random_operation(&mut forward, seed);
				apply_random_operation(&mut backward, seed);
			}
			if random.below(3) == 0 {
				continue;
			}

			let linked = LinkedTarget::new(linked_target);
			incremental.snapshot(&linked);
			let incremental_hashes = incremental.graph.all_hashes();
			let forward_hashes = rehash_everything(&mut forward, RehashOrder::Forward, &linked);
			let backward_hashes = rehash_everything(&mut backward, RehashOrder::Backward, &linked);

			assert_eq!(forward_hashes, backward_hashes, "hashes depend on the refresh order in run {run} at step {step}");
			assert_eq!(incremental_hashes, forward_hashes, "an incremental hash is stale in run {run} at step {step}");
		}
	}
}
