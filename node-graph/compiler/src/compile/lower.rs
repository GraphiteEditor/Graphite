use super::output::{CompileError, CompileErrorKind};
use super::passes::Passes;
use super::slots::{InstanceKey, InstancePathId, Outputs, SlotCache, SlotKey};
use crate::ids::{DocumentId, Generation, IdentifierId, Link, NetworkLocation, NodeId, ValueCell, ValueRole};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, Input, Network, Node, Snapshot, upstream_nodes};
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InstanceId(usize);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Task {
	instance: InstanceId,
	node: NodeId,
}

#[derive(Clone, Copy)]
struct InstanceSource<'s> {
	document: DocumentId,
	snapshot: Snapshot<'s>,
	location: NetworkLocation,
}

struct NetworkInstance<'s> {
	source: InstanceSource<'s>,
	key: InstanceKey,
	imports: Vec<Option<IrNodeId>>,
	scope_bindings: Vec<(IdentifierId, Option<IrNodeId>)>,
	imports_changed_at: Generation,
	instantiated_by: Option<Task>,
}

enum NodeState {
	Missing,
	VisitingInputs,
	AwaitingInstance { child: InstanceId, start: FinishStart },
	Lowered { outputs: Outputs, clean: bool },
}

#[derive(Clone, Copy)]
struct FinishStart {
	errors_before: usize,
	inputs_clean: bool,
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

pub(crate) struct Lowering<'a, 's> {
	documents: &'s dyn DocumentSnapshots,
	slots: &'a mut SlotCache,
	instances: Vec<NetworkInstance<'s>>,
	states: FxHashMap<Task, NodeState>,
	inputs_clean: Cell<bool>,
	lowered_nodes: usize,
	passes: Passes<'a>,
}

impl<'a, 's> Lowering<'a, 's> {
	pub(crate) fn new(documents: &'s dyn DocumentSnapshots, passes: Passes<'a>, slots: &'a mut SlotCache, expected_visits: usize) -> Self {
		Self {
			documents,
			slots,
			instances: Vec::new(),
			states: FxHashMap::with_capacity_and_hasher(expected_visits, FxBuildHasher),
			inputs_clean: Cell::new(true),
			lowered_nodes: 0,
			passes,
		}
	}

	pub(crate) fn lower_root(mut self, document: DocumentId) -> LoweredGraph {
		let Some(snapshot) = self.documents.snapshot(document) else {
			self.passes.report(document, NetworkLocation::Root, None, CompileErrorKind::MissingLink);
			return self.finish_lowering(Vec::new());
		};

		let source = InstanceSource {
			document,
			snapshot,
			location: NetworkLocation::Root,
		};
		let root = self.add_instance(source, InstancePathId::ROOT, Vec::new(), Vec::new(), None);
		let mut stack = self.exported_tasks(root);

		while let Some(&task) = stack.last() {
			match self.states.get(&task) {
				None => {
					self.visit(task, &mut stack);
				}
				Some(NodeState::VisitingInputs) => {
					self.inputs_clean.set(true);
					let errors_before = self.passes.errors.len();
					let step = self.finish(task);
					let start = FinishStart {
						errors_before,
						inputs_clean: self.inputs_clean.get(),
					};

					match step {
						Step::Finished(outputs) => {
							self.complete(task, outputs, start);
							stack.pop();
						}
						Step::Instantiated(child) => {
							self.states.insert(task, NodeState::AwaitingInstance { child, start });
							stack.extend(self.exported_tasks(child));
						}
					}
				}
				Some(&NodeState::AwaitingInstance { child, start }) => {
					let exports = self.instance_outputs(child);
					self.complete(task, Outputs::Network(exports), start);
					stack.pop();
				}
				Some(NodeState::Missing | NodeState::Lowered { .. }) => {
					stack.pop();
				}
			}
		}

		let exports = self.instance_outputs(root);
		self.finish_lowering(exports)
	}

	fn finish_lowering(self, exports: Vec<Option<IrNodeId>>) -> LoweredGraph {
		LoweredGraph {
			exports,
			errors: self.passes.errors,
			lowered_nodes: self.lowered_nodes,
		}
	}

	fn visit(&mut self, task: Task, stack: &mut Vec<Task>) {
		let Some(node) = self.node(task) else {
			self.states.insert(task, NodeState::Missing);
			return;
		};

		if let Some(outputs) = self.reusable_outputs(task, node) {
			self.states.insert(task, NodeState::Lowered { outputs, clean: true });
			return;
		}

		self.states.insert(task, NodeState::VisitingInputs);
		stack.extend(self.dependencies(task, node).filter(|upstream| !self.states.contains_key(upstream)));
	}

	fn dependencies(&self, task: Task, node: &'s Node) -> impl Iterator<Item = Task> + 's {
		let source = self.instance(task.instance).source;
		let instance = task.instance;
		upstream_nodes(&node.inputs)
			.chain(source.snapshot.injected_nodes_read_by(source.location, node))
			.map(move |node| Task { instance, node })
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
		self.lower_implementation(task, node, inputs)
	}

	fn complete(&mut self, task: Task, outputs: Outputs, start: FinishStart) {
		let clean = start.inputs_clean && self.passes.errors.len() == start.errors_before;
		let slot = self.slot_key(task);
		if clean {
			let generation = self.instance(task.instance).source.snapshot.generation();
			self.slots.store(slot, outputs.clone(), generation);
		} else {
			self.slots.remove(slot);
		}

		self.lowered_nodes += 1;
		self.states.insert(task, NodeState::Lowered { outputs, clean });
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

	fn lower_implementation(&mut self, task: Task, node: &Node, inputs: Vec<Option<IrNodeId>>) -> Step {
		let source = self.instance(task.instance).source;
		match node.implementation {
			Implementation::ProtoNode(identifier) => {
				let lowered = self.passes.build_proto(source.snapshot, identifier, node.attributes.call_argument, &inputs);
				Step::Finished(Outputs::Single(lowered.unwrap_or_else(|kind| {
					self.report_at(task, kind);
					None
				})))
			}
			Implementation::Network(definition) => self.instantiate(
				task,
				InstanceSource {
					location: NetworkLocation::Definition(definition),
					..source
				},
				inputs,
			),
			Implementation::Linked(link) => {
				if let Some(linked) = self.linked_source(link) {
					return self.instantiate(task, linked, inputs);
				}
				self.report_at(task, CompileErrorKind::MissingLink);
				Step::Finished(Outputs::Single(None))
			}
		}
	}

	fn linked_source(&self, link: Link) -> Option<InstanceSource<'s>> {
		let snapshot = self.documents.snapshot(link.document)?;
		snapshot.network(link.network)?;
		Some(InstanceSource {
			document: link.document,
			snapshot,
			location: link.network,
		})
	}

	fn instantiate(&mut self, task: Task, source: InstanceSource<'s>, imports: Vec<Option<IrNodeId>>) -> Step {
		if self.is_on_instance_path(task.instance, source) {
			self.report_at(task, CompileErrorKind::Cycle);
			return Step::Finished(Outputs::Single(None));
		}

		let parent_path = self.instance(task.instance).key.path;
		let path = self.slots.child_path(parent_path, task.node);
		let scope_bindings = self.child_scope_bindings(task, source);
		Step::Instantiated(self.add_instance(source, path, imports, scope_bindings, Some(task)))
	}

	fn child_scope_bindings(&mut self, task: Task, child: InstanceSource<'s>) -> Vec<(IdentifierId, Option<IrNodeId>)> {
		let parent = self.instance(task.instance).source;
		let mut bindings = Vec::new();

		for &key in child.snapshot.free_scope_keys(child.location) {
			let parent_key = if parent.snapshot.store_id() == child.snapshot.store_id() {
				Some(key)
			} else {
				parent.snapshot.find_identifier(child.snapshot.identifier(key))
			};

			match parent_key.map_or(Err(CompileErrorKind::UnresolvedScope), |parent_key| self.scope_binding(task.instance, parent_key)) {
				Ok(binding) => bindings.push((key, binding)),
				Err(CompileErrorKind::UnresolvedScope) => {}
				Err(kind) => self.report_at(task, kind),
			}
		}
		bindings
	}

	fn scope_binding(&self, instance: InstanceId, key: IdentifierId) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let network_instance = self.instance(instance);
		let source = network_instance.source;
		if let Some(injected) = source.snapshot.scope_injection(source.location, key) {
			return self.node_output(Task { instance, node: injected }, 0);
		}

		network_instance
			.scope_bindings
			.iter()
			.find(|&&(bound, _)| bound == key)
			.map(|&(_, binding)| binding)
			.ok_or(CompileErrorKind::UnresolvedScope)
	}

	fn exported_tasks(&self, instance: InstanceId) -> Vec<Task> {
		let exports = self.network(instance).map(|network| network.exports.as_slice()).unwrap_or_default();
		upstream_nodes(exports).map(|node| Task { instance, node }).collect()
	}

	fn instance_outputs(&mut self, instance: InstanceId) -> Vec<Option<IrNodeId>> {
		let source = self.instance(instance).source;
		let Some(network) = self.network(instance) else {
			self.passes.report(source.document, source.location, None, CompileErrorKind::MissingNetwork);
			return Vec::new();
		};

		(0..)
			.zip(&network.exports)
			.map(|(index, &export)| {
				let cell = ValueCell::Export { network: source.location, index };
				self.resolve_input(instance, export, cell, ValueRole::Parameter)
			})
			.collect()
	}

	fn resolve_input(&mut self, instance: InstanceId, input: Input, cell: ValueCell, role: ValueRole) -> Option<IrNodeId> {
		self.try_resolve_input(instance, input, cell, role).unwrap_or_else(|kind| {
			let document = self.instance(instance).source.document;
			self.passes.report(document, cell.network(), cell.node(), kind);
			None
		})
	}

	fn try_resolve_input(&mut self, instance: InstanceId, input: Input, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let source = self.instance(instance).source;
		match input {
			Input::Node { node, output } => self.node_output(Task { instance, node }, output),
			Input::Value(slot) => self.passes.build_value(source.snapshot, source.document, slot, cell, role),
			Input::Import { index } => self.instance(instance).imports.get(index as usize).copied().ok_or(CompileErrorKind::MissingImport { index }),
			Input::Scope(key) => self.scope_binding(instance, key),
			Input::Reflection { reflection, ty } => {
				let path = self.document_path(instance, cell.node());
				Ok(Some(self.passes.build_reflection(source.snapshot, reflection, ty, path)))
			}
		}
	}

	fn node_output(&self, task: Task, output: u32) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match self.states.get(&task) {
			Some(NodeState::Lowered { outputs, clean }) => {
				if !clean {
					self.inputs_clean.set(false);
				}
				outputs.get(output)
			}
			Some(NodeState::Missing) => Err(CompileErrorKind::MissingNode { node: task.node }),
			Some(NodeState::VisitingInputs | NodeState::AwaitingInstance { .. }) => Err(CompileErrorKind::Cycle),
			None => Ok(None),
		}
	}

	fn add_instance(
		&mut self,
		source: InstanceSource<'s>,
		path: InstancePathId,
		imports: Vec<Option<IrNodeId>>,
		scope_bindings: Vec<(IdentifierId, Option<IrNodeId>)>,
		instantiated_by: Option<Task>,
	) -> InstanceId {
		let key = InstanceKey {
			store: source.snapshot.store_id(),
			path,
			location: source.location,
		};
		let bound_inputs: Vec<Option<IrNodeId>> = imports.iter().copied().chain(scope_bindings.iter().map(|&(_, binding)| binding)).collect();
		let imports_changed_at = self.slots.enter_instance(key, &bound_inputs, source.snapshot.generation());

		self.instances.push(NetworkInstance {
			source,
			key,
			imports,
			scope_bindings,
			imports_changed_at,
			instantiated_by,
		});
		InstanceId(self.instances.len() - 1)
	}

	fn is_on_instance_path(&self, instance: InstanceId, source: InstanceSource<'s>) -> bool {
		let mut current = Some(instance);
		while let Some(id) = current {
			let instance = self.instance(id);
			if instance.key.store == source.snapshot.store_id() && instance.key.location == source.location {
				return true;
			}
			current = instance.instantiated_by.map(|task| task.instance);
		}
		false
	}

	fn document_path(&self, instance: InstanceId, node: Option<NodeId>) -> Box<[NodeId]> {
		let mut path: Vec<NodeId> = node.into_iter().collect();
		let mut current = self.instance(instance).instantiated_by;
		while let Some(task) = current {
			path.push(task.node);
			current = self.instance(task.instance).instantiated_by;
		}
		path.reverse();
		path.into_boxed_slice()
	}

	fn instance(&self, id: InstanceId) -> &NetworkInstance<'s> {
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
			network: self.instance(task.instance).source.location,
			node: task.node,
			index,
		}
	}

	fn node(&self, task: Task) -> Option<&'s Node> {
		let source = self.instance(task.instance).source;
		source.snapshot.node(source.location, task.node)
	}

	fn network(&self, instance: InstanceId) -> Option<&'s Network> {
		let source = self.instance(instance).source;
		source.snapshot.network(source.location)
	}

	fn report_at(&mut self, task: Task, kind: CompileErrorKind) {
		let source = self.instance(task.instance).source;
		self.passes.report(source.document, source.location, Some(task.node), kind);
	}
}
