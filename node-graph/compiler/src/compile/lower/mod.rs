mod adapters;
mod instances;
mod scopes;

use super::output::{CompileError, CompileErrorKind};
use super::passes::Passes;
use super::slots::{InstanceKey, InstancePathId, Outputs, ScopeReads, SlotCache, SlotKey};
use crate::ids::{DocumentId, Generation, IdentifierId, NetworkLocation, NodeId, ValueCell, ValueRole};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, Input, Network, Node, Snapshot, upstream_nodes};
use rustc_hash::{FxBuildHasher, FxHashMap};
use scopes::{LoggedRead, ReadCheck};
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
	bindings_changed_at: Generation,
	instantiated_by: Option<Task>,
}

struct Reused {
	outputs: Outputs,
	scope_reads: ScopeReads,
}

enum NodeState {
	Missing,
	CheckingScopeReads { reused: Reused },
	VisitingInputs,
	AwaitingInstance { child: InstanceId, checkpoint: FinishCheckpoint },
	Lowered { outputs: Outputs, clean: bool, scope_reads: ScopeReads },
}

#[derive(Clone, Copy)]
struct FinishCheckpoint {
	errors_before: usize,
	reads_before: usize,
	inputs_clean: bool,
	inputs_read_scopes: bool,
}

enum Step {
	Finished(Outputs),
	Instantiated(InstanceId),
	Pending(Vec<Task>),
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
	inputs_read_scopes: Cell<bool>,
	scope_read_log: Vec<LoggedRead>,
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
			inputs_read_scopes: Cell::new(false),
			scope_read_log: Vec::new(),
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
				None => self.visit(task, &mut stack),
				Some(NodeState::CheckingScopeReads { .. }) => self.revisit_reused(task, &mut stack),
				Some(NodeState::VisitingInputs) => self.finish_task(task, &mut stack),
				Some(&NodeState::AwaitingInstance { child, checkpoint }) => {
					let exports = self.instance_outputs(child);
					self.complete(task, Outputs::Network(exports.into()), checkpoint);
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

		let reused = self.reusable_outputs(task, node);
		self.reuse_or_visit_inputs(task, node, reused, stack);
	}

	fn revisit_reused(&mut self, task: Task, stack: &mut Vec<Task>) {
		if let Some(NodeState::CheckingScopeReads { reused }) = self.states.remove(&task)
			&& let Some(node) = self.node(task)
		{
			self.reuse_or_visit_inputs(task, node, Some(reused), stack);
		}
	}

	fn reuse_or_visit_inputs(&mut self, task: Task, node: &'s Node, reused: Option<Reused>, stack: &mut Vec<Task>) {
		if let Some(reused) = reused {
			match self.recheck_scope_reads(task.instance, reused.scope_reads.as_deref()) {
				ReadCheck::Unchanged => {
					let Reused { outputs, scope_reads } = reused;
					self.states.insert(task, NodeState::Lowered { outputs, clean: true, scope_reads });
					return;
				}
				ReadCheck::Pending(dependencies) => {
					self.states.insert(task, NodeState::CheckingScopeReads { reused });
					stack.extend(dependencies);
					return;
				}
				ReadCheck::Changed => {}
			}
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

	fn reusable_outputs(&self, task: Task, node: &Node) -> Option<Reused> {
		let bindings_changed_at = self.instance(task.instance).bindings_changed_at;
		let (outputs, scope_reads) = self
			.slots
			.valid_outputs(self.slot_key(task), |lowered_at| node.rehashed_at <= lowered_at && bindings_changed_at <= lowered_at)?;
		Some(Reused { outputs, scope_reads })
	}

	fn finish_task(&mut self, task: Task, stack: &mut Vec<Task>) {
		self.inputs_clean.set(true);
		self.inputs_read_scopes.set(false);
		let errors_before = self.passes.errors.len();
		let reads_before = self.scope_read_log.len();

		let step = self.finish(task);
		let checkpoint = FinishCheckpoint {
			errors_before,
			reads_before,
			inputs_clean: self.inputs_clean.get(),
			inputs_read_scopes: self.inputs_read_scopes.get(),
		};

		match step {
			Step::Finished(outputs) => {
				self.complete(task, outputs, checkpoint);
				stack.pop();
			}
			Step::Instantiated(child) => {
				self.states.insert(task, NodeState::AwaitingInstance { child, checkpoint });
				stack.extend(self.exported_tasks(child));
			}
			Step::Pending(dependencies) => {
				self.passes.errors.truncate(errors_before);
				self.scope_read_log.truncate(reads_before);
				stack.extend(dependencies);
			}
		}
	}

	fn finish(&mut self, task: Task) -> Step {
		let Some(node) = self.node(task) else { return Step::Finished(Outputs::Single(None)) };

		if !node.attributes.visible {
			return Step::Finished(Outputs::Single(self.passthrough(task, node)));
		}

		let inputs = self.resolve_node_inputs(task, node);
		self.lower_implementation(task, node, inputs)
	}

	fn complete(&mut self, task: Task, outputs: Outputs, checkpoint: FinishCheckpoint) {
		let clean = checkpoint.inputs_clean && self.passes.errors.len() == checkpoint.errors_before;
		let scope_reads = self.collected_scope_reads(task, checkpoint);

		let slot = self.slot_key(task);
		if clean {
			let generation = self.instance(task.instance).source.snapshot.generation();
			self.slots.store(slot, outputs.clone(), scope_reads.clone(), generation);
		} else {
			self.slots.remove(slot);
		}

		self.lowered_nodes += 1;
		self.states.insert(task, NodeState::Lowered { outputs, clean, scope_reads });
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
			Implementation::ProtoNode(identifier) => self.lower_proto(task, node, identifier, &inputs),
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

	#[inline]
	fn lower_proto(&mut self, task: Task, node: &Node, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Step {
		let source = self.instance(task.instance).source;
		let plan = match self.passes.plan_proto(source.snapshot, identifier, node.attributes.call_argument, inputs) {
			Ok(Some(plan)) => plan,
			Ok(None) => return Step::Finished(Outputs::Single(None)),
			Err(kind) => {
				self.report_at(task, kind);
				return Step::Finished(Outputs::Single(None));
			}
		};

		match self.adapter_secondary_inputs(task, &plan) {
			Ok(Some(secondary_inputs)) => Step::Finished(Outputs::Single(Some(self.passes.build_planned(&plan, &secondary_inputs)))),
			Ok(None) => Step::Finished(Outputs::Single(None)),
			Err(dependencies) => Step::Pending(dependencies),
		}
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
		let state = self.states.get(&task);
		debug_assert!(state.is_some(), "dependencies are visited before they are read");

		match state {
			Some(NodeState::Lowered { outputs, clean, scope_reads }) => {
				if !clean {
					self.inputs_clean.set(false);
				}
				if scope_reads.is_some() {
					self.inputs_read_scopes.set(true);
				}
				outputs.get(output)
			}
			Some(NodeState::Missing) => Err(CompileErrorKind::MissingNode { node: task.node }),
			Some(NodeState::CheckingScopeReads { .. } | NodeState::VisitingInputs | NodeState::AwaitingInstance { .. }) => Err(CompileErrorKind::Cycle),
			None => Ok(None),
		}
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
