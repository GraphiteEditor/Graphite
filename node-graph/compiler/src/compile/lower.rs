use super::output::{CompileError, CompileErrorKind};
use super::slots::{InstanceKey, InstancePathId, Outputs, SlotCache, SlotKey};
use super::translation::IdTranslation;
use crate::ids::{Generation, IdentifierId, NetworkLocation, NodeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::{IrBuilder, IrNodeId};
use crate::store::{Implementation, Input, Network, Node, Snapshot, upstream_nodes};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InstanceId(usize);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Task {
	instance: InstanceId,
	node: NodeId,
}

struct NetworkInstance {
	key: InstanceKey,
	imports: Vec<Option<IrNodeId>>,
	imports_changed_at: Generation,
	parent: Option<InstanceId>,
}

enum NodeState {
	Missing,
	VisitingInputs,
	AwaitingInstance { child: InstanceId, errors_before: usize },
	Lowered { outputs: Outputs, clean: bool },
}

enum Step {
	Finished(Outputs),
	Instantiated(InstanceId),
}

pub(crate) struct LoweredGraph {
	pub(crate) exports: Vec<Option<IrNodeId>>,
	pub(crate) errors: Vec<CompileError>,
	pub(crate) lowered_nodes: usize,
}

struct LoweringOutput<'a> {
	builder: &'a mut IrBuilder,
	translation: &'a mut IdTranslation,
	errors: Vec<CompileError>,
}

pub(crate) struct Lowering<'a, 'store> {
	snapshot: &'a Snapshot<'store>,
	generation: Generation,
	slots: &'a mut SlotCache,
	instances: Vec<NetworkInstance>,
	states: FxHashMap<Task, NodeState>,
	lowered_nodes: usize,
	output: LoweringOutput<'a>,
}

impl<'a, 'store> Lowering<'a, 'store> {
	pub(crate) fn new(snapshot: &'a Snapshot<'store>, builder: &'a mut IrBuilder, translation: &'a mut IdTranslation, slots: &'a mut SlotCache) -> Self {
		Self {
			snapshot,
			generation: snapshot.generation(),
			slots,
			instances: Vec::new(),
			states: FxHashMap::default(),
			lowered_nodes: 0,
			output: LoweringOutput {
				builder,
				translation,
				errors: Vec::new(),
			},
		}
	}

	pub(crate) fn lower_root(mut self) -> LoweredGraph {
		let root_key = InstanceKey {
			path: InstancePathId::ROOT,
			location: NetworkLocation::Root,
		};
		let root = self.add_instance(root_key, Vec::new(), None);
		let mut stack = self.exported_tasks(root);

		while let Some(&task) = stack.last() {
			match self.states.get(&task) {
				None => {
					let upstream = self.visit(task);
					stack.extend(upstream);
				}
				Some(NodeState::VisitingInputs) => {
					let errors_before = self.output.errors.len();
					match self.finish(task) {
						Step::Finished(outputs) => {
							self.complete(task, outputs, errors_before);
							stack.pop();
						}
						Step::Instantiated(child) => {
							self.states.insert(task, NodeState::AwaitingInstance { child, errors_before });
							stack.extend(self.exported_tasks(child));
						}
					}
				}
				Some(&NodeState::AwaitingInstance { child, errors_before }) => {
					let exports = self.instance_outputs(child);
					self.complete(task, Outputs::Network(exports), errors_before);
					stack.pop();
				}
				Some(NodeState::Missing | NodeState::Lowered { .. }) => {
					stack.pop();
				}
			}
		}

		LoweredGraph {
			exports: self.instance_outputs(root),
			errors: self.output.errors,
			lowered_nodes: self.lowered_nodes,
		}
	}

	fn visit(&mut self, task: Task) -> Vec<Task> {
		let Some(node) = self.node(task) else {
			self.states.insert(task, NodeState::Missing);
			return Vec::new();
		};

		if let Some(outputs) = self.reusable_outputs(task, node) {
			self.states.insert(task, NodeState::Lowered { outputs, clean: true });
			return Vec::new();
		}

		self.states.insert(task, NodeState::VisitingInputs);
		upstream_nodes(&node.inputs)
			.map(|upstream| Task {
				instance: task.instance,
				node: upstream,
			})
			.filter(|upstream| !self.states.contains_key(upstream))
			.collect()
	}

	fn reusable_outputs(&self, task: Task, node: &Node) -> Option<Outputs> {
		let imports_changed_at = self.instance(task.instance).imports_changed_at;
		self.slots
			.valid_outputs(self.slot_key(task), |lowered_at| node.rehashed_at <= lowered_at && imports_changed_at <= lowered_at)
	}

	fn finish(&mut self, task: Task) -> Step {
		let Some(node) = self.node(task) else { return Step::Finished(Outputs::Single(None)) };

		if !node.attributes.visible {
			return Step::Finished(Outputs::Single(self.passthrough(task, node)));
		}

		let inputs = self.resolve_node_inputs(task, node);
		self.lower_implementation(task, node.implementation, inputs)
	}

	fn complete(&mut self, task: Task, outputs: Outputs, errors_before: usize) {
		let clean = self.output.errors.len() == errors_before && self.inputs_are_clean(task);
		let slot = self.slot_key(task);
		if clean {
			self.slots.store(slot, outputs.clone(), self.generation);
		} else {
			self.slots.remove(slot);
		}

		self.lowered_nodes += 1;
		self.states.insert(task, NodeState::Lowered { outputs, clean });
	}

	fn inputs_are_clean(&self, task: Task) -> bool {
		self.node(task).is_some_and(|node| {
			upstream_nodes(&node.inputs).all(|upstream| {
				let upstream = Task {
					instance: task.instance,
					node: upstream,
				};
				matches!(self.states.get(&upstream), Some(NodeState::Lowered { clean: true, .. }))
			})
		})
	}

	fn passthrough(&mut self, task: Task, node: &Node) -> Option<IrNodeId> {
		let &first = node.inputs.first()?;
		let cell = self.input_cell(task, 0);
		self.resolve_input(task.instance, first, cell, node.compile_metadata.input_role(0))
	}

	fn resolve_node_inputs(&mut self, task: Task, node: &Node) -> Vec<Option<IrNodeId>> {
		(0..)
			.zip(&node.inputs)
			.map(|(index, &input)| {
				let cell = self.input_cell(task, index);
				self.resolve_input(task.instance, input, cell, node.compile_metadata.input_role(index))
			})
			.collect()
	}

	fn lower_implementation(&mut self, task: Task, implementation: Implementation, inputs: Vec<Option<IrNodeId>>) -> Step {
		match implementation {
			Implementation::ProtoNode(identifier) => Step::Finished(Outputs::Single(self.output.lower_proto(self.snapshot, identifier, &inputs))),
			Implementation::Network(definition) => self.instantiate(task, NetworkLocation::Definition(definition), inputs),
			Implementation::Linked(_) => {
				self.report_at(task, CompileErrorKind::UnsupportedImplementation);
				Step::Finished(Outputs::Single(None))
			}
		}
	}

	fn instantiate(&mut self, task: Task, location: NetworkLocation, imports: Vec<Option<IrNodeId>>) -> Step {
		if self.is_on_instance_path(task.instance, location) {
			self.report_at(task, CompileErrorKind::Cycle);
			return Step::Finished(Outputs::Single(None));
		}

		let parent_path = self.instance(task.instance).key.path;
		let key = InstanceKey {
			path: self.slots.child_path(parent_path, task.node),
			location,
		};
		Step::Instantiated(self.add_instance(key, imports, Some(task.instance)))
	}

	fn exported_tasks(&self, instance: InstanceId) -> Vec<Task> {
		let exports = self.network(self.instance(instance).key.location).map(|network| network.exports.as_slice()).unwrap_or_default();
		upstream_nodes(exports).map(|node| Task { instance, node }).collect()
	}

	fn instance_outputs(&mut self, instance: InstanceId) -> Vec<Option<IrNodeId>> {
		let location = self.instance(instance).key.location;
		let Some(network) = self.network(location) else {
			self.output.report(location, None, CompileErrorKind::MissingNetwork);
			return Vec::new();
		};

		(0..)
			.zip(&network.exports)
			.map(|(index, &export)| self.resolve_input(instance, export, ValueCell::Export { network: location, index }, ValueRole::Parameter))
			.collect()
	}

	fn resolve_input(&mut self, instance: InstanceId, input: Input, cell: ValueCell, role: ValueRole) -> Option<IrNodeId> {
		self.try_resolve_input(instance, input, cell, role).unwrap_or_else(|kind| {
			self.output.report(cell.network(), cell.node(), kind);
			None
		})
	}

	fn try_resolve_input(&mut self, instance: InstanceId, input: Input, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match input {
			Input::Node { node, output } => self.node_output(Task { instance, node }, output),
			Input::Value(slot) => self.output.lower_value(self.snapshot, slot, cell, role),
			Input::Import { index } => self.instance(instance).imports.get(index as usize).copied().ok_or(CompileErrorKind::MissingImport { index }),
			Input::Scope(_) | Input::Reflection(_) => Err(CompileErrorKind::UnsupportedInput),
		}
	}

	fn node_output(&self, task: Task, output: u32) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match self.states.get(&task) {
			Some(NodeState::Lowered { outputs, .. }) => outputs.get(output),
			Some(NodeState::Missing) => Err(CompileErrorKind::MissingNode { node: task.node }),
			Some(NodeState::VisitingInputs | NodeState::AwaitingInstance { .. }) => Err(CompileErrorKind::Cycle),
			None => Ok(None),
		}
	}

	fn add_instance(&mut self, key: InstanceKey, imports: Vec<Option<IrNodeId>>, parent: Option<InstanceId>) -> InstanceId {
		let imports_changed_at = self.slots.enter_instance(key, &imports, self.generation);
		self.instances.push(NetworkInstance {
			key,
			imports,
			imports_changed_at,
			parent,
		});
		InstanceId(self.instances.len() - 1)
	}

	fn is_on_instance_path(&self, instance: InstanceId, location: NetworkLocation) -> bool {
		let mut current = Some(instance);
		while let Some(id) = current {
			let instance = self.instance(id);
			if instance.key.location == location {
				return true;
			}
			current = instance.parent;
		}
		false
	}

	fn instance(&self, id: InstanceId) -> &NetworkInstance {
		&self.instances[id.0]
	}

	fn slot_key(&self, task: Task) -> SlotKey {
		SlotKey {
			instance: self.instance(task.instance).key,
			node: task.node,
		}
	}

	fn input_cell(&self, task: Task, index: u32) -> ValueCell {
		ValueCell::Input {
			network: self.instance(task.instance).key.location,
			node: task.node,
			index,
		}
	}

	fn node(&self, task: Task) -> Option<&'a Node> {
		let snapshot: &'a Snapshot<'store> = self.snapshot;
		snapshot.node(self.instance(task.instance).key.location, task.node)
	}

	fn network(&self, location: NetworkLocation) -> Option<&'a Network> {
		let snapshot: &'a Snapshot<'store> = self.snapshot;
		snapshot.network(location)
	}

	fn report_at(&mut self, task: Task, kind: CompileErrorKind) {
		let location = self.instance(task.instance).key.location;
		self.output.report(location, Some(task.node), kind);
	}
}

impl LoweringOutput<'_> {
	fn report(&mut self, network: NetworkLocation, reading_node: Option<NodeId>, kind: CompileErrorKind) {
		self.errors.push(CompileError { network, reading_node, kind });
	}

	fn lower_value(&mut self, snapshot: &Snapshot, slot: ValueSlot, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let value = snapshot.value(slot).ok_or(CompileErrorKind::MissingValue)?;
		let ty = self.translation.ty(value.ty, snapshot, self.builder.interner_mut());

		Ok(Some(match role {
			ValueRole::Parameter => self.builder.parameter(ty, cell),
			ValueRole::Constant => self.builder.constant(ty, value.payload.clone(), value.hash),
		}))
	}

	fn lower_proto(&mut self, snapshot: &Snapshot, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let inputs: Vec<IrNodeId> = inputs.iter().copied().collect::<Option<_>>()?;
		let identifier = self.translation.identifier(identifier, snapshot, self.builder.interner_mut());
		Some(self.builder.proto(identifier, &inputs))
	}
}
