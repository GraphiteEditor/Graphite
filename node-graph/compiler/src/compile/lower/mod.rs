mod adapters;
mod instances;
mod scopes;

use super::context::ContextUse;
use super::instance_tree::{InstanceTarget, LinkTransparency};
use super::output::{CompileError, CompileErrorKind, LoweredProto};
use super::passes::{Passes, ProtoPlan};
use super::slots::{InstanceKey, InstanceVersions, Outputs, SlotCache, SlotKey};
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, NetworkLocation, NodeId, ValueCell, ValueRole};
use crate::ir::{IrNodeId, ReflectedPath};
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, Input, Network, Node, Snapshot, upstream_nodes};
use adapters::ImplicitSite;
use rustc_hash::{FxBuildHasher, FxHashMap};
use scopes::GlobalState;
use std::cell::Cell;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InstanceId(usize);

const ROOT_INSTANCE: InstanceId = InstanceId(0);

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
	versions: InstanceVersions,
	instantiated_by: Option<Task>,
}

enum NodeState {
	Missing,
	VisitingInputs,
	AwaitingInstance { child: InstanceId, checkpoint: FinishCheckpoint },
	Lowered { outputs: Outputs, clean: bool },
}

#[derive(Clone, Copy)]
struct FinishCheckpoint {
	errors_before: usize,
	warnings_before: usize,
	inputs_clean: bool,
}

enum Step {
	Finished(Outputs),
	Instantiated(InstanceId),
}

pub(crate) struct LoweredGraph {
	pub(crate) exports: Vec<Option<IrNodeId>>,
	pub(crate) errors: Vec<CompileError>,
	pub(crate) warnings: Vec<CompileError>,
	pub(crate) lowered_nodes: usize,
	pub(crate) lowered_protos: Vec<LoweredProto>,
}

pub(crate) struct Lowering<'a, 's> {
	documents: &'s dyn DocumentSnapshots,
	slots: &'a mut SlotCache,
	instances: Vec<NetworkInstance<'s>>,
	host: Option<InstanceId>,
	states: FxHashMap<Task, NodeState>,
	globals: FxHashMap<Box<str>, GlobalState>,
	inputs_clean: Cell<bool>,
	lowered_nodes: usize,
	lowered_protos: Vec<LoweredProto>,
	passes: Passes<'a>,
}

impl<'a, 's> Lowering<'a, 's> {
	pub(crate) fn new(documents: &'s dyn DocumentSnapshots, passes: Passes<'a>, slots: &'a mut SlotCache, expected_visits: usize) -> Self {
		Self {
			documents,
			slots,
			instances: Vec::new(),
			host: None,
			states: FxHashMap::with_capacity_and_hasher(expected_visits, FxBuildHasher),
			globals: FxHashMap::default(),
			inputs_clean: Cell::new(true),
			lowered_nodes: 0,
			lowered_protos: Vec::new(),
			passes,
		}
	}

	pub(crate) fn lower_root(mut self, document: DocumentId) -> LoweredGraph {
		let Some(snapshot) = self.documents.snapshot(document) else {
			let instance = self.passes.construction.instance_tree.root(InstanceTarget::reporting_own_paths(document, NetworkLocation::Root));
			self.passes.errors.push(CompileError {
				document,
				instance,
				network: NetworkLocation::Root,
				reading_node: None,
				kind: CompileErrorKind::MissingLink,
			});
			return self.finish_lowering(Vec::new());
		};

		let source = InstanceSource {
			document,
			snapshot,
			location: NetworkLocation::Root,
		};
		let root = self.add_root_instance(source);
		let mut stack = Vec::new();
		self.enter(root, &mut stack);
		self.enter_host(document, &mut stack);

		while let Some(&task) = stack.last() {
			match self.states.get(&task) {
				None => self.visit(task, &mut stack),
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
			warnings: self.passes.warnings,
			lowered_nodes: self.lowered_nodes,
			lowered_protos: self.lowered_protos,
		}
	}

	fn enter(&self, instance: InstanceId, stack: &mut Vec<Task>) {
		let exports = self.network(instance).map_or_default(|network| network.exports.as_slice());
		stack.extend(upstream_nodes(exports).map(|node| Task { instance, node }));
		self.enter_injections(instance, stack);
	}

	fn enter_injections(&self, instance: InstanceId, stack: &mut Vec<Task>) {
		let source = self.instance(instance).source;
		stack.extend(source.snapshot.injected_nodes(source.location).map(|node| Task { instance, node }));
	}

	fn enter_host(&mut self, root: DocumentId, stack: &mut Vec<Task>) {
		let Some(document) = self.documents.host().filter(|&host| host != root) else {
			return;
		};
		let Some(snapshot) = self.documents.snapshot(document) else { return };

		let source = InstanceSource {
			document,
			snapshot,
			location: NetworkLocation::Root,
		};
		let host = self.add_root_instance(source);
		self.host = Some(host);
		self.enter_injections(host, stack);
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
		let instance = task.instance;
		for input in &node.inputs {
			match *input {
				Input::Node { node, .. } => self.push_unvisited(Task { instance, node }, stack),
				Input::Scope(key) => self.push_scope_dependencies(instance, self.instance(instance).source.snapshot.identifier(key), stack),
				Input::Value(_) | Input::Import { .. } | Input::Reflection { .. } => {}
			}
		}
	}

	fn push_unvisited(&self, task: Task, stack: &mut Vec<Task>) {
		if !self.states.contains_key(&task) {
			stack.push(task);
		}
	}

	fn reusable_outputs(&self, task: Task, node: &Node) -> Option<Outputs> {
		let versions = self.instance(task.instance).versions;
		self.slots.valid_outputs(self.slot_key(task), versions, |lowered_at| node.rehashed_at <= lowered_at)
	}

	fn finish_task(&mut self, task: Task, stack: &mut Vec<Task>) {
		self.inputs_clean.set(true);
		let errors_before = self.passes.errors.len();
		let warnings_before = self.passes.warnings.len();

		let step = self.finish(task);
		let checkpoint = FinishCheckpoint {
			errors_before,
			warnings_before,
			inputs_clean: self.inputs_clean.get(),
		};

		match step {
			Step::Finished(outputs) => {
				self.complete(task, outputs, checkpoint);
				stack.pop();
			}
			Step::Instantiated(child) => {
				self.states.insert(task, NodeState::AwaitingInstance { child, checkpoint });
				self.enter(child, stack);
			}
		}
	}

	fn finish(&mut self, task: Task) -> Step {
		let Some(node) = self.node(task) else { return Step::Finished(Outputs::Single(None)) };

		if !node.attributes.visible {
			return Step::Finished(Outputs::Single(self.passthrough(task, node)));
		}

		let inputs = self.resolve_node_inputs(task, node);
		self.slots.record_inputs(self.slot_key(task), &inputs);
		self.lower_implementation(task, node, inputs)
	}

	fn complete(&mut self, task: Task, outputs: Outputs, checkpoint: FinishCheckpoint) {
		let reported = self.passes.errors.len() > checkpoint.errors_before || self.passes.warnings.len() > checkpoint.warnings_before;
		let clean = checkpoint.inputs_clean && !reported;

		let slot = self.slot_key(task);
		if clean {
			let NetworkInstance { source, versions, .. } = self.instance(task.instance);
			self.slots.store(slot, outputs.clone(), source.snapshot.generation(), *versions);
		} else {
			self.slots.remove(slot);
		}

		self.lowered_nodes += 1;
		self.states.insert(task, NodeState::Lowered { outputs, clean });
	}

	fn passthrough(&mut self, task: Task, node: &Node) -> Option<IrNodeId> {
		let &first = node.inputs.first()?;
		let cell = self.input_cell(task, 0);
		let role = self.instance(task.instance).source.snapshot.input_role(node, 0);
		self.resolve_input(task.instance, first, cell, role)
	}

	fn resolve_node_inputs(&mut self, task: Task, node: &Node) -> Vec<Option<IrNodeId>> {
		let snapshot = self.instance(task.instance).source.snapshot;
		let mut inputs: Vec<Option<IrNodeId>> = (0..)
			.zip(&node.inputs)
			.map(|(index, &input)| {
				if reflects_context_dependencies(input) {
					return None;
				}
				let cell = self.input_cell(task, index);
				self.resolve_input(task.instance, input, cell, snapshot.input_role(node, index))
			})
			.collect();

		if node.inputs.iter().any(|&input| reflects_context_dependencies(input)) {
			let dependencies = self.output_dependencies(task, node, &inputs);
			for (resolved, _) in inputs.iter_mut().zip(&node.inputs).filter(|&(_, &input)| reflects_context_dependencies(input)) {
				*resolved = dependencies;
			}
		}
		inputs
	}

	fn output_dependencies(&mut self, task: Task, node: &Node, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let snapshot = self.instance(task.instance).source.snapshot;
		let context_use = match node.implementation {
			Implementation::ProtoNode(identifier) => self.passes.context_use(snapshot, identifier),
			Implementation::Network(_) | Implementation::Linked { .. } => ContextUse::default(),
		};

		let resolved: Vec<IrNodeId> = inputs.iter().flatten().copied().collect();
		self.passes.build_output_dependencies(context_use, &resolved).map_err(|kind| self.report_at(task, kind)).ok()
	}

	fn lower_implementation(&mut self, task: Task, node: &Node, inputs: Vec<Option<IrNodeId>>) -> Step {
		let source = self.instance(task.instance).source;
		match node.implementation {
			Implementation::ProtoNode(identifier) => Step::Finished(Outputs::Single(self.lower_proto(task, node, identifier, &inputs))),
			Implementation::Network(definition) => self.instantiate(
				task,
				InstanceSource {
					location: NetworkLocation::Definition(definition),
					..source
				},
				inputs,
				LinkTransparency::Opaque,
			),
			Implementation::Linked { link, transparent } => {
				if let Some(linked) = self.linked_source(link) {
					return self.instantiate(task, linked, inputs, LinkTransparency::of_link(transparent));
				}
				self.report_at(task, CompileErrorKind::MissingLink);
				Step::Finished(Outputs::Single(None))
			}
		}
	}

	#[inline]
	fn lower_proto(&mut self, task: Task, node: &Node, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let source = self.instance(task.instance).source;
		if let Some(index) = self.non_constant_input(source.snapshot, node, inputs) {
			self.report_at(task, CompileErrorKind::NonConstantInput { index });
			return None;
		}

		let plan = match self.passes.plan_proto(source.snapshot, identifier, inputs) {
			Ok(plan) => plan?,
			Err(kind) => {
				self.report_at(task, kind);
				return None;
			}
		};

		let site = ImplicitSite {
			instance: task.instance,
			node: Some(task.node),
		};
		let node = match self.build_plan(site, &plan) {
			Ok(node) => node?,
			Err(kind) => {
				self.report_at(task, kind);
				return None;
			}
		};
		if self.passes.reads_forbidden_context(&plan, node) {
			let warning = self.error_in(task.instance, Some(task.node), CompileErrorKind::ForbiddenContextRead);
			self.passes.warnings.push(warning);
		}
		self.record_lowered_proto(task, &plan, node);

		let arena = self.passes.construction.builder.arena();
		let received: Vec<Option<IrNodeId>> = arena.inputs(arena.node(node)).iter().copied().map(Some).collect();
		self.slots.record_inputs(self.slot_key(task), &received);
		Some(node)
	}

	fn record_lowered_proto(&mut self, task: Task, plan: &ProtoPlan, ir_node: IrNodeId) {
		self.lowered_protos.push(LoweredProto {
			document: self.instance(task.instance).source.document,
			instance: self.instance(task.instance).key.path,
			node: task.node,
			ir_node,
			identifier: plan.identifier(),
			inputs: Arc::clone(plan.input_types()),
			output: plan.output(),
		});
	}

	fn non_constant_input(&self, snapshot: Snapshot, node: &Node, inputs: &[Option<IrNodeId>]) -> Option<u32> {
		(0..)
			.zip(inputs)
			.find(|&(index, input)| snapshot.input_role(node, index) == ValueRole::Constant && input.is_some_and(|input| !self.passes.is_compile_time_constant(input)))
			.map(|(index, _)| index)
	}

	fn instance_outputs(&mut self, instance: InstanceId) -> Vec<Option<IrNodeId>> {
		let source = self.instance(instance).source;
		let Some(network) = self.network(instance) else {
			let error = self.error_in(instance, None, CompileErrorKind::MissingNetwork);
			self.passes.errors.push(error);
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
			let error = self.error_in(instance, cell.node(), kind);
			self.passes.errors.push(error);
			None
		})
	}

	fn try_resolve_input(&mut self, instance: InstanceId, input: Input, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let source = self.instance(instance).source;
		match input {
			Input::Node { node, output } => self.node_output(Task { instance, node }, output),
			Input::Value(slot) => self.passes.build_value(source.snapshot, source.document, slot, cell, role),
			Input::Import { index } => self.instance(instance).imports.get(index as usize).copied().ok_or(CompileErrorKind::MissingImport { index }),
			Input::Scope(key) => self.scope_binding(instance, source.snapshot.identifier(key)),
			Input::Reflection { reflection, ty } => {
				let reflected = ReflectedPath {
					reflection,
					instance: self.instance(instance).key.path,
					node: cell.node(),
					adapted_input: None,
				};
				self.passes.build_reflection(reflected, ty).map(Some)
			}
		}
	}

	fn node_output(&self, task: Task, output: u32) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let state = self.states.get(&task);
		debug_assert!(state.is_some(), "dependencies are visited before they are read");

		match state {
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
		let error = self.error_in(task.instance, Some(task.node), kind);
		self.passes.errors.push(error);
	}

	fn error_in(&self, instance: InstanceId, reading_node: Option<NodeId>, kind: CompileErrorKind) -> CompileError {
		let NetworkInstance { source, key, .. } = self.instance(instance);
		CompileError {
			document: source.document,
			instance: key.path,
			network: source.location,
			reading_node,
			kind,
		}
	}
}

fn reflects_context_dependencies(input: Input) -> bool {
	matches!(
		input,
		Input::Reflection {
			reflection: Reflection::ContextDependencies,
			..
		}
	)
}
