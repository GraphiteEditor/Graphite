use super::output::{CompileError, CompileErrorKind};
use super::translation::IdTranslation;
use crate::content_hash::ContentHash;
use crate::ids::{IdentifierId, NetworkLocation, NodeId, ValueCell, ValueSlot};
use crate::ir::{IrArena, IrInterner, IrNodeId, IrNodeKind};
use crate::store::{Implementation, Input, Snapshot};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InstanceId(u32);

struct Instance {
	location: NetworkLocation,
	arguments: Vec<Option<IrNodeId>>,
	parent: Option<InstanceId>,
}

enum Lowered {
	InProgress,
	AwaitingInstance(InstanceId),
	Single(Option<IrNodeId>),
	Exports(Vec<Option<IrNodeId>>),
}

#[derive(Clone, Copy)]
enum ValueRole {
	Parameter,
	Constant,
}

pub(crate) struct Lowering<'a, 'store> {
	snapshot: &'a Snapshot<'store>,
	interner: &'a mut IrInterner,
	translation: &'a mut IdTranslation,
	arena: &'a mut IrArena,
	instances: Vec<Instance>,
	lowered: FxHashMap<(InstanceId, NodeId), Lowered>,
	errors: Vec<CompileError>,
}

impl<'a, 'store> Lowering<'a, 'store> {
	pub(crate) fn new(snapshot: &'a Snapshot<'store>, interner: &'a mut IrInterner, translation: &'a mut IdTranslation, arena: &'a mut IrArena) -> Self {
		Self {
			snapshot,
			interner,
			translation,
			arena,
			instances: Vec::new(),
			lowered: FxHashMap::default(),
			errors: Vec::new(),
		}
	}

	pub(crate) fn lower_root(mut self) -> (Vec<Option<IrNodeId>>, Vec<CompileError>) {
		let root = self.add_instance(NetworkLocation::Root, Vec::new(), None);
		let Some(network) = self.snapshot.network(NetworkLocation::Root) else {
			self.error(NetworkLocation::Root, None, CompileErrorKind::MissingNetwork);
			return (Vec::new(), self.errors);
		};

		for export in &network.exports {
			if let Input::Node { node, .. } = *export {
				self.lower_node(root, node);
			}
		}
		let exports = self.resolve_exports(root);
		(exports, self.errors)
	}

	fn add_instance(&mut self, location: NetworkLocation, arguments: Vec<Option<IrNodeId>>, parent: Option<InstanceId>) -> InstanceId {
		let id = InstanceId(u32::try_from(self.instances.len()).expect("fewer than 2^32 network instances"));
		self.instances.push(Instance { location, arguments, parent });
		id
	}

	fn is_on_instance_path(&self, instance: InstanceId, location: NetworkLocation) -> bool {
		let mut current = Some(instance);
		while let Some(id) = current {
			let instance = &self.instances[id.0 as usize];
			if instance.location == location {
				return true;
			}
			current = instance.parent;
		}
		false
	}

	fn lower_node(&mut self, instance: InstanceId, node: NodeId) {
		let mut stack = vec![(instance, node)];

		while let Some(&(instance, node)) = stack.last() {
			match self.lowered.get(&(instance, node)) {
				None => self.begin_node(instance, node, &mut stack),
				Some(Lowered::InProgress) => self.lower_after_inputs(instance, node, &mut stack),
				Some(&Lowered::AwaitingInstance(child)) => {
					let exports = self.resolve_exports(child);
					self.lowered.insert((instance, node), Lowered::Exports(exports));
					stack.pop();
				}
				Some(Lowered::Single(_) | Lowered::Exports(_)) => {
					stack.pop();
				}
			}
		}
	}

	fn begin_node(&mut self, instance: InstanceId, id: NodeId, stack: &mut Vec<(InstanceId, NodeId)>) {
		let snapshot = self.snapshot;
		let location = self.location(instance);
		let Some(node) = snapshot.node(location, id) else {
			self.error(location, Some(id), CompileErrorKind::MissingNode);
			self.lowered.insert((instance, id), Lowered::Single(None));
			return;
		};

		self.lowered.insert((instance, id), Lowered::InProgress);
		for input in &node.inputs {
			if let Input::Node { node: upstream, .. } = *input
				&& !self.lowered.contains_key(&(instance, upstream))
			{
				stack.push((instance, upstream));
			}
		}
	}

	fn lower_after_inputs(&mut self, instance: InstanceId, id: NodeId, stack: &mut Vec<(InstanceId, NodeId)>) {
		let snapshot = self.snapshot;
		let location = self.location(instance);
		let Some(node) = snapshot.node(location, id) else { return };

		let inputs: Vec<Option<IrNodeId>> = (0..)
			.zip(&node.inputs)
			.map(|(index, &input)| {
				let role = if node.compile_metadata.requires_constant_input(index) {
					ValueRole::Constant
				} else {
					ValueRole::Parameter
				};
				let cell = ValueCell::Input { network: location, node: id, index };
				self.resolve_input(instance, input, cell, role)
			})
			.collect();

		if !node.attributes.visible {
			self.lowered.insert((instance, id), Lowered::Single(inputs.first().copied().flatten()));
			stack.pop();
			return;
		}

		match node.implementation {
			Implementation::ProtoNode(identifier) => {
				let lowered = self.proto_node(identifier, &inputs);
				self.lowered.insert((instance, id), Lowered::Single(lowered));
				stack.pop();
			}
			Implementation::Network(definition) => {
				let child_location = NetworkLocation::Definition(definition);
				if self.is_on_instance_path(instance, child_location) {
					self.error(location, Some(id), CompileErrorKind::Cycle);
					self.lowered.insert((instance, id), Lowered::Single(None));
					stack.pop();
					return;
				}

				let child = self.add_instance(child_location, inputs, Some(instance));
				self.lowered.insert((instance, id), Lowered::AwaitingInstance(child));

				let exported_nodes = snapshot.network(child_location).map(|network| network.exports.as_slice()).unwrap_or_default();
				for export in exported_nodes {
					if let Input::Node { node: exported, .. } = *export {
						stack.push((child, exported));
					}
				}
			}
			Implementation::Linked(_) => {
				self.error(location, Some(id), CompileErrorKind::Unsupported);
				self.lowered.insert((instance, id), Lowered::Single(None));
				stack.pop();
			}
		}
	}

	fn resolve_exports(&mut self, instance: InstanceId) -> Vec<Option<IrNodeId>> {
		let snapshot = self.snapshot;
		let location = self.location(instance);
		let Some(network) = snapshot.network(location) else {
			self.error(location, None, CompileErrorKind::MissingNetwork);
			return Vec::new();
		};

		(0..)
			.zip(&network.exports)
			.map(|(index, &export)| self.resolve_input(instance, export, ValueCell::Export { network: location, index }, ValueRole::Parameter))
			.collect()
	}

	fn resolve_input(&mut self, instance: InstanceId, input: Input, cell: ValueCell, role: ValueRole) -> Option<IrNodeId> {
		let (location, owner) = match cell {
			ValueCell::Input { network, node, .. } => (network, Some(node)),
			ValueCell::Export { network, .. } => (network, None),
		};

		match input {
			Input::Node { node, output } => match self.lowered.get(&(instance, node)) {
				Some(&Lowered::Single(lowered)) if output == 0 => lowered,
				Some(Lowered::Exports(exports)) if (output as usize) < exports.len() => exports[output as usize],
				Some(Lowered::InProgress | Lowered::AwaitingInstance(_)) => {
					self.error(location, owner, CompileErrorKind::Cycle);
					None
				}
				Some(Lowered::Single(_) | Lowered::Exports(_)) => {
					self.error(location, owner, CompileErrorKind::MissingOutput { output });
					None
				}
				None => None,
			},
			Input::Value(slot) => self.value_node(slot, cell, role, location, owner),
			Input::Import { index } => {
				let Some(&argument) = self.instances[instance.0 as usize].arguments.get(index as usize) else {
					self.error(location, owner, CompileErrorKind::MissingImport { index });
					return None;
				};
				argument
			}
			Input::Scope(_) | Input::Reflection(_) => {
				self.error(location, owner, CompileErrorKind::Unsupported);
				None
			}
		}
	}

	fn value_node(&mut self, slot: ValueSlot, cell: ValueCell, role: ValueRole, location: NetworkLocation, owner: Option<NodeId>) -> Option<IrNodeId> {
		let snapshot = self.snapshot;
		let Some(value) = snapshot.value(slot) else {
			self.error(location, owner, CompileErrorKind::MissingValue);
			return None;
		};

		let ty = self.translation.ty(value.ty, snapshot, self.interner);
		let type_hash = self.interner.type_hash(ty);
		let (kind, content_hash) = match role {
			ValueRole::Parameter => (IrNodeKind::Parameter { ty, cell }, ContentHash::of(&("Parameter", type_hash, cell))),
			ValueRole::Constant => (IrNodeKind::Constant { ty, payload: value.payload.clone() }, ContentHash::of(&("Constant", type_hash, value.hash))),
		};
		Some(self.arena.intern(kind, &[], content_hash))
	}

	fn proto_node(&mut self, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let inputs: Vec<IrNodeId> = inputs.iter().copied().collect::<Option<_>>()?;
		let identifier = self.translation.identifier(identifier, self.snapshot, self.interner);

		let input_hashes: Vec<ContentHash> = inputs.iter().map(|&input| self.arena.node(input).content_hash).collect();
		let content_hash = ContentHash::of(&("Proto", self.interner.identifier_hash(identifier), input_hashes));
		Some(self.arena.intern(IrNodeKind::Proto { identifier }, &inputs, content_hash))
	}

	fn location(&self, instance: InstanceId) -> NetworkLocation {
		self.instances[instance.0 as usize].location
	}

	fn error(&mut self, network: NetworkLocation, node: Option<NodeId>, kind: CompileErrorKind) {
		self.errors.push(CompileError { network, node, kind });
	}
}
