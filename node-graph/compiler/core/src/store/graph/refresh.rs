use super::Graph;
use crate::content_hash::{ContentHash, ContentHasher};
use crate::ids::{ContextNameId, HashTarget, IdentifierId, Link, NetworkLocation, NodeId, ValueRole};
use crate::interner::Interner;
use crate::link::LinkedTargets;
use crate::store::network::{Implementation, Injection, Input, Network, upstream_nodes};
use rustc_hash::FxHashSet;
use std::hash::Hash;

pub(crate) struct HashContext<'a> {
	pub(crate) identifiers: &'a Interner<Box<str>, IdentifierId>,
	pub(crate) context_names: &'a Interner<Box<str>, ContextNameId>,
	pub(crate) linked: &'a dyn LinkedTargets,
}

impl HashContext<'_> {
	fn linked_network(&self, link: Link) -> ContentHash {
		self.linked.linked_network(link).map_or_else(missing, |target| target.hash)
	}

	fn identifier(&self, id: IdentifierId) -> ContentHash {
		self.identifiers.content_hash(id)
	}

	fn context_names(&self, names: &[ContextNameId]) -> Vec<ContentHash> {
		let mut hashes: Vec<_> = names.iter().map(|&name| self.context_names.content_hash(name)).collect();
		hashes.sort_unstable_by_key(|hash| hash.0);
		hashes.dedup();
		hashes
	}
}

impl Graph {
	pub(crate) fn refresh(&mut self, context: &HashContext) {
		self.generation = self.generation.next();
		self.observe_link_targets(context);

		let mut pending = std::mem::take(&mut self.dirty);
		pending.push(HashTarget::Network(NetworkLocation::Root));

		let mut in_progress = FxHashSet::default();
		for target in pending {
			self.refresh_from(target, context, &mut in_progress);
		}
	}

	fn refresh_from(&mut self, target: HashTarget, context: &HashContext, in_progress: &mut FxHashSet<HashTarget>) {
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
				stack.extend(unresolved);
				continue;
			}

			if let HashTarget::Network(location) = target {
				self.refresh_constant_imports(location);
			}
			let hash = if self.depends_on_a_cycle(target, context) { cycle() } else { self.compute_hash(target, context) };
			self.store_hash(target, hash);
			in_progress.remove(&target);
			stack.pop();
		}
	}

	fn depends_on_a_cycle(&self, target: HashTarget, context: &HashContext) -> bool {
		let links_to_a_cycle = match target {
			HashTarget::Node(location, id) => self.node(location, id).is_ok_and(|node| match node.implementation {
				Implementation::Linked { link, .. } => context.linked_network(link) == cycle(),
				Implementation::ProtoNode(_) | Implementation::Network(_) => false,
			}),
			HashTarget::Network(_) => false,
		};

		links_to_a_cycle || self.dependencies(target).into_iter().any(|dependency| self.settled_hash(dependency).is_none_or(|hash| hash == cycle()))
	}

	fn is_settled(&self, target: HashTarget) -> bool {
		self.settled_hash(target).is_some()
	}

	fn settled_hash(&self, target: HashTarget) -> Option<ContentHash> {
		match target {
			HashTarget::Node(location, id) => self.node(location, id).map_or_else(|_| Some(missing()), |node| node.cone_hash),
			HashTarget::Network(location) => self.network(location).map_or_else(|_| Some(missing()), |network| network.hash),
		}
	}

	fn dependencies(&self, target: HashTarget) -> Vec<HashTarget> {
		match target {
			HashTarget::Node(location, id) => {
				let Ok(network) = self.network(location) else { return Vec::new() };
				let Some(node) = network.nodes.get(&id) else { return Vec::new() };
				let implementation = match node.implementation {
					Implementation::Network(network) => Some(HashTarget::Network(NetworkLocation::Definition(network))),
					Implementation::ProtoNode(_) | Implementation::Linked { .. } => None,
				};
				implementation.into_iter().chain(upstream_targets(location, node.read_inputs())).collect()
			}
			HashTarget::Network(location) => {
				let Ok(network) = self.network(location) else { return Vec::new() };
				let injected = network.injected_nodes().map(|node| HashTarget::Node(location, node));
				upstream_targets(location, &network.exports).chain(injected).collect()
			}
		}
	}

	fn compute_hash(&self, target: HashTarget, context: &HashContext) -> ContentHash {
		let mut hasher = ContentHasher::default();

		match target {
			HashTarget::Node(location, id) => {
				let Ok(node) = self.node(location, id) else { return missing() };
				match node.implementation {
					Implementation::ProtoNode(identifier) => ("ProtoNode", context.identifier(identifier)).hash(&mut hasher),
					Implementation::Network(network) => ("Network", self.network_hash(NetworkLocation::Definition(network))).hash(&mut hasher),
					Implementation::Linked { link, transparent } => ("Linked", context.linked_network(link), transparent).hash(&mut hasher),
				}
				(node.attributes.call_argument.content_hash(), node.attributes.visible).hash(&mut hasher);

				let metadata = &node.compile_metadata;
				(
					context.context_names(&metadata.reads),
					context.context_names(&metadata.binds),
					context.context_names(&metadata.forbidden_reads),
					metadata.forwards_input,
					metadata.constant_inputs,
				)
					.hash(&mut hasher);
				for (index, input) in (0..).zip(node.read_inputs()) {
					let role = self.input_role(node, index);
					self.input_hash(location, input, role, context).hash(&mut hasher);
				}
			}
			HashTarget::Network(location) => {
				let Ok(network) = self.network(location) else { return missing() };
				"Exports".hash(&mut hasher);
				for export in &network.exports {
					self.input_hash(location, export, ValueRole::Parameter, context).hash(&mut hasher);
				}

				let mut injections: Vec<_> = network
					.scope_injections
					.iter()
					.map(|(&key, &injection)| (context.identifier(key), self.injection_hash(location, injection)))
					.collect();
				injections.sort_unstable_by_key(|&(key, ..)| key.0);
				("ScopeInjections", injections).hash(&mut hasher);
				("ConstantImports", network.constant_imports).hash(&mut hasher);
				("PathReporting", network.path_reporting).hash(&mut hasher);
			}
		}

		hasher.finish_content()
	}

	fn refresh_constant_imports(&mut self, location: NetworkLocation) {
		let Ok(network) = self.network(location) else { return };
		let constant_imports = self.constant_imports(network);
		if let Ok(network) = self.network_mut(location) {
			network.constant_imports = constant_imports;
		}
	}

	fn constant_imports(&self, network: &Network) -> u64 {
		let mut pending: Vec<Input> = reachable_nodes(network)
			.into_iter()
			.filter_map(|id| network.nodes.get(&id))
			.flat_map(|node| {
				(0..)
					.zip(node.read_inputs())
					.filter(|&(index, _)| self.input_role(node, index) == ValueRole::Constant)
					.map(|(_, &input)| input)
			})
			.collect();
		let mut followed = FxHashSet::default();
		let mut constant_imports = 0;

		while let Some(input) = pending.pop() {
			match input {
				Input::Import { index } => constant_imports |= 1_u64.checked_shl(index).unwrap_or(0),
				Input::Node { node, .. } => {
					let Some(source) = network.nodes.get(&node) else { continue };
					let forwards = source.compile_metadata.forwards_input || !source.attributes.visible;
					if forwards && followed.insert(node) {
						pending.extend(source.inputs.first().copied());
					}
				}
				Input::Value(_) | Input::Scope(_) | Input::Reflection { .. } => {}
			}
		}
		constant_imports
	}

	fn input_hash(&self, location: NetworkLocation, input: &Input, role: ValueRole, context: &HashContext) -> ContentHash {
		match *input {
			Input::Node { node, output } => ContentHash::of(&("Node", self.node_hash(location, node), output)),
			Input::Value(slot) => match (self.value(slot), role) {
				(Some(value), ValueRole::Parameter) => ContentHash::of(&("Parameter", value.ty.content_hash())),
				(Some(value), ValueRole::Constant) => ContentHash::of(&("Constant", value.ty.content_hash(), value.hash)),
				(None, _) => missing(),
			},
			Input::Import { index } => ContentHash::of(&("Import", index)),
			Input::Scope(key) => ContentHash::of(&("Scope", context.identifier(key))),
			Input::Reflection { reflection, ty } => ContentHash::of(&("Reflection", reflection, ty.content_hash())),
		}
	}

	fn injection_hash(&self, location: NetworkLocation, injection: Injection) -> ContentHash {
		match injection {
			Injection::Node { node, ty } => ContentHash::of(&("Node", self.node_hash(location, node), ty.content_hash())),
			Injection::Value(slot) => match self.value(slot) {
				Some(value) => ContentHash::of(&("Value", value.ty.content_hash(), value.hash)),
				None => missing(),
			},
		}
	}

	fn node_hash(&self, location: NetworkLocation, id: NodeId) -> ContentHash {
		self.settled_hash(HashTarget::Node(location, id)).unwrap_or_else(cycle)
	}

	fn network_hash(&self, location: NetworkLocation) -> ContentHash {
		self.settled_hash(HashTarget::Network(location)).unwrap_or_else(cycle)
	}

	fn store_hash(&mut self, target: HashTarget, hash: ContentHash) {
		let generation = self.generation;

		match target {
			HashTarget::Node(location, id) => {
				let Ok(network) = self.network_mut(location) else { return };
				let injected = network.injects(id);
				if let Some(node) = network.nodes.get_mut(&id) {
					node.cone_hash = Some(hash);
					node.rehashed_at = generation;
				}
				if injected {
					self.injections_changed_at = generation;
				}
			}
			HashTarget::Network(location) => {
				if let Ok(network) = self.network_mut(location) {
					network.hash = Some(hash);
					network.rehashed_at = generation;
				}
			}
		}
	}
}

fn upstream_targets(location: NetworkLocation, inputs: &[Input]) -> impl Iterator<Item = HashTarget> + '_ {
	upstream_nodes(inputs).map(move |node| HashTarget::Node(location, node))
}

fn reachable_nodes(network: &Network) -> FxHashSet<NodeId> {
	let mut reachable = FxHashSet::default();
	let mut pending: Vec<NodeId> = upstream_nodes(&network.exports).chain(network.injected_nodes()).collect();

	while let Some(id) = pending.pop() {
		if reachable.insert(id)
			&& let Some(node) = network.nodes.get(&id)
		{
			pending.extend(upstream_nodes(node.read_inputs()));
		}
	}
	reachable
}

fn missing() -> ContentHash {
	ContentHash::of(&"Missing")
}

fn cycle() -> ContentHash {
	ContentHash::of(&"Cycle")
}
