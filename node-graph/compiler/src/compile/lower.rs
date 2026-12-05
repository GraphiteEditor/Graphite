use super::output::{CompileError, CompileErrorKind};
use super::passes::{Passes, ProtoPlan};
use super::registry::AdapterInput;
use super::slots::{InstanceKey, InstancePathId, Outputs, ScopeRead, ScopeReads, SlotCache, SlotKey};
use crate::ids::{DocumentId, Generation, IdentifierId, Link, NetworkLocation, NodeId, ValueCell, ValueRole};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, Input, Network, Node, Snapshot, upstream_nodes};
use rustc_hash::{FxBuildHasher, FxHashMap};
use std::cell::Cell;
use std::sync::Arc;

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
	CheckingScopeReads,
	VisitingInputs,
	AwaitingInstance { child: InstanceId, start: FinishStart },
	Lowered { outputs: Outputs, clean: bool },
}

#[derive(Clone, Copy)]
struct FinishStart {
	errors_before: usize,
	reads_before: usize,
	inputs_clean: bool,
}

enum Step {
	Finished(Outputs),
	Instantiated(InstanceId),
	Waiting(Vec<Task>),
}

struct LoggedRead {
	read: ScopeRead,
	resolved_in: InstanceId,
}

enum AmbientFailure {
	Pending(Task),
	Failed(CompileErrorKind),
}

enum ReadCheck {
	Unchanged,
	Changed,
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
	scope_read_log: Vec<LoggedRead>,
	scope_reads_by_task: FxHashMap<Task, Arc<[ScopeRead]>>,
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
			scope_read_log: Vec::new(),
			scope_reads_by_task: FxHashMap::default(),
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
				Some(NodeState::CheckingScopeReads) => {
					self.states.remove(&task);
					self.visit(task, &mut stack);
				}
				Some(NodeState::VisitingInputs) => {
					self.inputs_clean.set(true);
					let errors_before = self.passes.errors.len();
					let reads_before = self.scope_read_log.len();
					let step = self.finish(task);
					let start = FinishStart {
						errors_before,
						reads_before,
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
						Step::Waiting(dependencies) => {
							self.passes.errors.truncate(errors_before);
							self.scope_read_log.truncate(reads_before);
							stack.extend(dependencies);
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

		if let Some((outputs, scope_reads)) = self.reusable_outputs(task, node) {
			match self.recheck_scope_reads(task.instance, scope_reads.as_deref()) {
				ReadCheck::Unchanged => {
					if let Some(scope_reads) = scope_reads {
						self.scope_reads_by_task.insert(task, scope_reads);
					}
					self.states.insert(task, NodeState::Lowered { outputs, clean: true });
					return;
				}
				ReadCheck::Pending(dependencies) => {
					self.states.insert(task, NodeState::CheckingScopeReads);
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

	#[inline]
	fn recheck_scope_reads(&mut self, instance: InstanceId, scope_reads: Option<&[ScopeRead]>) -> ReadCheck {
		let Some(scope_reads) = scope_reads else { return ReadCheck::Unchanged };

		let mut pending = Vec::new();
		let mut confirmed = Vec::new();
		for read in scope_reads {
			match self.ambient_binding(instance, &read.key) {
				Ok((binding, resolved_in)) if binding == read.binding => confirmed.push(LoggedRead { read: read.clone(), resolved_in }),
				Ok(_) | Err(AmbientFailure::Failed(_)) => return ReadCheck::Changed,
				Err(AmbientFailure::Pending(dependency)) => pending.push(dependency),
			}
		}

		if !pending.is_empty() {
			return ReadCheck::Pending(pending);
		}
		self.scope_read_log.extend(confirmed);
		ReadCheck::Unchanged
	}

	fn ambient_binding(&self, from: InstanceId, key: &str) -> Result<(Option<IrNodeId>, InstanceId), AmbientFailure> {
		let mut current = Some(from);
		while let Some(instance) = current {
			let source = self.instance(instance).source;
			if let Some(identifier) = source.snapshot.find_identifier(key)
				&& let Some(injected) = source.snapshot.scope_injection(source.location, identifier)
			{
				let task = Task { instance, node: injected };
				if !self.states.contains_key(&task) {
					return Err(AmbientFailure::Pending(task));
				}
				return self.node_output(task, 0).map(|binding| (binding, instance)).map_err(AmbientFailure::Failed);
			}
			current = self.instance(instance).instantiated_by.map(|task| task.instance);
		}
		Err(AmbientFailure::Failed(CompileErrorKind::UnresolvedScope))
	}

	fn reusable_outputs(&self, task: Task, node: &Node) -> Option<(Outputs, ScopeReads)> {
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
		let scope_reads = self.collected_scope_reads(task, start.reads_before);
		if let Some(scope_reads) = &scope_reads {
			self.scope_reads_by_task.insert(task, scope_reads.clone());
		}

		let slot = self.slot_key(task);
		if clean {
			let generation = self.instance(task.instance).source.snapshot.generation();
			self.slots.store(slot, outputs.clone(), scope_reads, generation);
		} else {
			self.slots.remove(slot);
		}

		self.lowered_nodes += 1;
		self.states.insert(task, NodeState::Lowered { outputs, clean });
	}

	#[inline]
	fn collected_scope_reads(&self, task: Task, reads_before: usize) -> ScopeReads {
		let logged_since_start = self.scope_read_log.len() > reads_before;
		if !logged_since_start && self.scope_reads_by_task.is_empty() {
			return None;
		}
		self.merge_scope_reads(task, reads_before)
	}

	#[cold]
	fn merge_scope_reads(&self, task: Task, reads_before: usize) -> ScopeReads {
		let own_reads = self.scope_read_log[reads_before..]
			.iter()
			.filter(|logged| self.is_ancestor_or_self(logged.resolved_in, task.instance))
			.map(|logged| &logged.read);
		let input_reads = self
			.node(task)
			.into_iter()
			.flat_map(|node| self.dependencies(task, node))
			.filter_map(|upstream| self.scope_reads_by_task.get(&upstream))
			.flat_map(|reads| reads.iter());

		let mut reads: Vec<ScopeRead> = Vec::new();
		for read in own_reads.chain(input_reads) {
			if !reads.contains(read) {
				reads.push(read.clone());
			}
		}
		(!reads.is_empty()).then(|| reads.into())
	}

	fn is_ancestor_or_self(&self, candidate: InstanceId, instance: InstanceId) -> bool {
		let mut current = Some(instance);
		while let Some(id) = current {
			if id == candidate {
				return true;
			}
			current = self.instance(id).instantiated_by.map(|task| task.instance);
		}
		false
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
			Err(dependencies) => Step::Waiting(dependencies),
		}
	}

	#[inline]
	fn adapter_secondary_inputs(&mut self, task: Task, plan: &ProtoPlan) -> Result<Option<Vec<Vec<IrNodeId>>>, Vec<Task>> {
		if !plan.needs_adapter_inputs() {
			return Ok(Some(Vec::new()));
		}

		let requests = self.passes.planned_adapter_inputs(plan);
		if requests.is_empty() {
			return Ok(Some(Vec::new()));
		}

		let mut pending = Vec::new();
		let mut complete = true;
		let mut resolved = Vec::with_capacity(requests.len());
		for (input_index, inputs) in requests {
			let mut adapter_inputs = Vec::with_capacity(inputs.len());
			for input in inputs {
				match self.adapter_input(task, input_index, input) {
					Ok(Some(lowered)) => adapter_inputs.push(lowered),
					Ok(None) => complete = false,
					Err(dependency) => pending.push(dependency),
				}
			}
			resolved.push(adapter_inputs);
		}

		if !pending.is_empty() {
			return Err(pending);
		}
		Ok(complete.then_some(resolved))
	}

	fn adapter_input(&mut self, task: Task, input_index: u32, input: &AdapterInput) -> Result<Option<IrNodeId>, Task> {
		match input {
			AdapterInput::Scope(key) => match self.ambient_binding(task.instance, key) {
				Ok((binding, resolved_in)) => {
					let read = ScopeRead { key: key.clone(), binding };
					self.scope_read_log.push(LoggedRead { read, resolved_in });
					Ok(binding)
				}
				Err(AmbientFailure::Pending(dependency)) => Err(dependency),
				Err(AmbientFailure::Failed(kind)) => {
					self.report_at(task, kind);
					Ok(None)
				}
			},
			AdapterInput::Value { ty, hash, payload } => Ok(Some(self.passes.build_adapter_constant(*ty, *hash, payload.clone()))),
			AdapterInput::Reflection { reflection, ty } => {
				let path = self.document_path(task.instance, Some(task.node));
				Ok(Some(self.passes.build_adapter_reflection(*reflection, *ty, path, Some(input_index))))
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
			Some(NodeState::CheckingScopeReads | NodeState::VisitingInputs | NodeState::AwaitingInstance { .. }) => Err(CompileErrorKind::Cycle),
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
