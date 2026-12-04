use super::{Dirty, Graph};
use crate::content_hash::{ContentHash, ContentHasher};
use crate::ids::{ContextNameId, IdentifierId, Link, NetworkLocation, NodeId, TypeId};
use crate::interner::Interner;
use crate::link::LinkedHashes;
use crate::store::network::{Implementation, Input};
use crate::store::types::TypeInterner;
use rustc_hash::FxHashSet;
use std::hash::Hash;

#[derive(Clone, Copy)]
enum ValueRole {
	Parameter,
	Structural,
}

pub(crate) struct HashInputs<'a> {
	pub(crate) identifiers: &'a Interner<Box<str>, IdentifierId>,
	pub(crate) context_names: &'a Interner<Box<str>, ContextNameId>,
	pub(crate) types: &'a TypeInterner,
	pub(crate) linked: &'a dyn LinkedHashes,
}

impl HashInputs<'_> {
	fn linked_network(&self, link: Link) -> ContentHash {
		self.linked.network_hash(link).unwrap_or_else(missing)
	}

	fn identifier(&self, id: IdentifierId) -> ContentHash {
		self.identifiers.content_hash(id)
	}

	fn context_names(&self, names: &[ContextNameId]) -> Vec<ContentHash> {
		let mut hashes: Vec<_> = names.iter().map(|&name| self.context_names.content_hash(name)).collect();
		hashes.sort_unstable_by_key(|hash| hash.0);
		hashes
	}

	fn ty(&self, id: TypeId) -> ContentHash {
		self.types.content_hash(id)
	}
}

impl Graph {
	pub(crate) fn refresh(&mut self, inputs: &HashInputs) {
		self.observe_link_targets(inputs.linked);

		let mut pending = std::mem::take(&mut self.dirty);
		pending.push(Dirty::Network(NetworkLocation::Root));

		let mut in_progress = FxHashSet::default();
		for target in pending {
			self.refresh_from(target, inputs, &mut in_progress);
		}
	}

	fn refresh_from(&mut self, target: Dirty, inputs: &HashInputs, in_progress: &mut FxHashSet<Dirty>) {
		let mut stack = vec![target];

		while let Some(&target) = stack.last() {
			if self.is_settled(target) {
				stack.pop();
				continue;
			}

			if in_progress.insert(target) {
				let unresolved = self
					.dependencies(target)
					.into_iter()
					.filter(|&dependency| !self.is_settled(dependency) && !in_progress.contains(&dependency));
				stack.extend(unresolved.collect::<Vec<_>>());
				continue;
			}

			let hash = if self.depends_on_a_cycle(target) { cycle() } else { self.compute_hash(target, inputs) };
			self.store_hash(target, hash);
			in_progress.remove(&target);
			stack.pop();
		}
	}

	fn depends_on_a_cycle(&self, target: Dirty) -> bool {
		self.dependencies(target).into_iter().any(|dependency| self.settled_hash(dependency).is_none_or(|hash| hash == cycle()))
	}

	fn is_settled(&self, target: Dirty) -> bool {
		self.settled_hash(target).is_some()
	}

	fn settled_hash(&self, target: Dirty) -> Option<ContentHash> {
		match target {
			Dirty::Node(location, id) => self.node(location, id).map_or_else(|_| Some(missing()), |node| node.cone_hash),
			Dirty::Network(location) => self.network(location).map_or_else(|_| Some(missing()), |network| network.hash),
		}
	}

	fn dependencies(&self, target: Dirty) -> Vec<Dirty> {
		match target {
			Dirty::Node(location, id) => {
				let Ok(node) = self.node(location, id) else { return Vec::new() };
				let implementation = match node.implementation {
					Implementation::Network(network) => Some(Dirty::Network(NetworkLocation::Definition(network))),
					Implementation::ProtoNode(_) | Implementation::Linked(_) => None,
				};
				implementation.into_iter().chain(upstream_targets(location, &node.inputs)).collect()
			}
			Dirty::Network(location) => {
				let Ok(network) = self.network(location) else { return Vec::new() };
				let injected = network.scope_injections.values().map(|&(node, _)| Dirty::Node(location, node));
				upstream_targets(location, &network.exports).chain(injected).collect()
			}
		}
	}

	fn compute_hash(&self, target: Dirty, inputs: &HashInputs) -> ContentHash {
		let mut hasher = ContentHasher::default();

		match target {
			Dirty::Node(location, id) => {
				let Ok(node) = self.node(location, id) else { return missing() };
				match node.implementation {
					Implementation::ProtoNode(identifier) => ("ProtoNode", inputs.identifier(identifier)).hash(&mut hasher),
					Implementation::Network(network) => ("Network", self.network_hash(NetworkLocation::Definition(network))).hash(&mut hasher),
					Implementation::Linked(link) => ("Linked", inputs.linked_network(link)).hash(&mut hasher),
				}
				(inputs.ty(node.attributes.call_argument), node.attributes.visible).hash(&mut hasher);

				let metadata = &node.compile_metadata;
				(
					inputs.context_names(&metadata.reads),
					inputs.context_names(&metadata.binds),
					inputs.context_names(&metadata.forbidden_reads),
					metadata.forwards_input,
					metadata.constant_inputs,
				)
					.hash(&mut hasher);
				for (index, input) in node.inputs.iter().enumerate() {
					let role = if metadata.requires_constant_input(index) { ValueRole::Structural } else { ValueRole::Parameter };
					self.input_hash(location, input, role, inputs).hash(&mut hasher);
				}
			}
			Dirty::Network(location) => {
				let Ok(network) = self.network(location) else { return missing() };
				"Exports".hash(&mut hasher);
				for export in &network.exports {
					self.input_hash(location, export, ValueRole::Parameter, inputs).hash(&mut hasher);
				}

				let mut injections: Vec<_> = network
					.scope_injections
					.iter()
					.map(|(&key, &(node, ty))| (inputs.identifier(key), self.node_hash(location, node), inputs.ty(ty)))
					.collect();
				injections.sort_unstable_by_key(|&(key, ..)| key.0);
				("ScopeInjections", injections).hash(&mut hasher);
			}
		}

		hasher.finish_content()
	}

	fn input_hash(&self, location: NetworkLocation, input: &Input, role: ValueRole, inputs: &HashInputs) -> ContentHash {
		match *input {
			Input::Node { node, output } => ContentHash::of(&("Node", self.node_hash(location, node), output)),
			Input::Value(slot) => match (self.value(slot), role) {
				(Some(value), ValueRole::Parameter) => ContentHash::of(&("Parameter", inputs.ty(value.ty))),
				(Some(value), ValueRole::Structural) => ContentHash::of(&("Value", inputs.ty(value.ty), value.hash)),
				(None, _) => missing(),
			},
			Input::Import { index } => ContentHash::of(&("Import", index)),
			Input::Scope(key) => ContentHash::of(&("Scope", inputs.identifier(key))),
			Input::Reflection(reflection) => ContentHash::of(&("Reflection", reflection)),
		}
	}

	fn node_hash(&self, location: NetworkLocation, id: NodeId) -> ContentHash {
		self.settled_hash(Dirty::Node(location, id)).unwrap_or_else(cycle)
	}

	fn network_hash(&self, location: NetworkLocation) -> ContentHash {
		self.settled_hash(Dirty::Network(location)).unwrap_or_else(cycle)
	}

	fn store_hash(&mut self, target: Dirty, hash: ContentHash) {
		match target {
			Dirty::Node(location, id) => {
				if let Ok(network) = self.network_mut(location)
					&& let Some(node) = network.nodes.get_mut(&id)
				{
					node.cone_hash = Some(hash);
				}
			}
			Dirty::Network(location) => {
				if let Ok(network) = self.network_mut(location) {
					network.hash = Some(hash);
				}
			}
		}
	}
}

fn upstream_targets(location: NetworkLocation, inputs: &[Input]) -> impl Iterator<Item = Dirty> + '_ {
	inputs.iter().filter_map(move |input| match *input {
		Input::Node { node, .. } => Some(Dirty::Node(location, node)),
		_ => None,
	})
}

fn missing() -> ContentHash {
	ContentHash::of(&"Missing")
}

fn cycle() -> ContentHash {
	ContentHash::of(&"Cycle")
}
