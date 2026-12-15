mod adapters;
mod instances;
mod scopes;

use super::context::ContextUse;
use super::instance_tree::{InstanceTarget, LinkTransparency};
use super::lowering_cache::{CachedOutputs, InstanceKey, InstanceVersions, LoweringCache, LoweringKey, Outputs};
use super::output::{CompileError, CompileErrorKind, LoweredProto};
use super::passes::{Passes, ProtoPlan};
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, Link, NetworkLocation, NodeId, ValueCell, ValueRole};
use crate::ir::{IrNodeId, ReflectedPath};
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, Input, Network, Node, Snapshot, upstream_nodes};
use adapters::ImplicitSite;
use rustc_hash::{FxBuildHasher, FxHashMap};
use scopes::GlobalState;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InstanceId(usize);

const ROOT_INSTANCE: InstanceId = InstanceId(0);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct NodeTask {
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
	instantiated_by: Option<NodeTask>,
}

enum NodeState {
	Missing,
	AwaitingInputs,
	AwaitingNestedNetwork { child: InstanceId, checkpoint: LoweringCheckpoint },
	ReusedAwaitingInputs { outputs: Outputs },
	Lowered { outputs: Outputs, diagnostics: Diagnostics },
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Diagnostics {
	Clean,
	Upstream,
	Reported,
	Cyclic,
}

impl Diagnostics {
	fn seen_by_readers(self) -> Self {
		match self {
			Diagnostics::Reported => Diagnostics::Upstream,
			Diagnostics::Clean | Diagnostics::Upstream | Diagnostics::Cyclic => self,
		}
	}
}

#[derive(Clone, Copy)]
struct ReportCounts {
	errors: usize,
	warnings: usize,
}

#[derive(Clone, Copy)]
struct LoweringCheckpoint {
	reports_before: ReportCounts,
	diagnostics_read: Diagnostics,
}

enum LoweringStep {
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
	cache: &'a mut LoweringCache,
	instances: Vec<NetworkInstance<'s>>,
	scope_host: Option<InstanceId>,
	states: FxHashMap<NodeTask, NodeState>,
	globals: FxHashMap<Box<str>, GlobalState>,
	diagnostics_read: Diagnostics,
	lowered_nodes: usize,
	lowered_protos: Vec<LoweredProto>,
	passes: Passes<'a>,
}

impl<'a, 's> Lowering<'a, 's> {
	pub(crate) fn new(documents: &'s dyn DocumentSnapshots, passes: Passes<'a>, cache: &'a mut LoweringCache, expected_visits: usize) -> Self {
		Self {
			documents,
			cache,
			instances: Vec::new(),
			scope_host: None,
			states: FxHashMap::with_capacity_and_hasher(expected_visits, FxBuildHasher),
			globals: FxHashMap::default(),
			diagnostics_read: Diagnostics::Clean,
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
		let mut pending_nodes = Vec::new();
		self.push_instance_roots(root, &mut pending_nodes);
		self.push_host_injections(document, &mut pending_nodes);

		while let Some(&task) = pending_nodes.last() {
			match self.states.get(&task) {
				None => self.begin_node(task, &mut pending_nodes),
				Some(NodeState::AwaitingInputs) => self.lower_ready_node(task, &mut pending_nodes),
				Some(&NodeState::AwaitingNestedNetwork { child, checkpoint }) => self.finish_nested_network(task, child, checkpoint, &mut pending_nodes),
				Some(NodeState::ReusedAwaitingInputs { .. }) => self.finish_reused_node(task, &mut pending_nodes),
				Some(NodeState::Missing | NodeState::Lowered { .. }) => {
					pending_nodes.pop();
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

	fn push_instance_roots(&self, instance: InstanceId, pending_nodes: &mut Vec<NodeTask>) {
		let exports = self.network(instance).map_or_default(|network| network.exports.as_slice());
		pending_nodes.extend(upstream_nodes(exports).map(|node| NodeTask { instance, node }));
		self.push_injected_nodes(instance, pending_nodes);
	}

	fn push_injected_nodes(&self, instance: InstanceId, pending_nodes: &mut Vec<NodeTask>) {
		let source = self.instance(instance).source;
		pending_nodes.extend(source.snapshot.injected_nodes(source.location).map(|node| NodeTask { instance, node }));
	}

	fn push_host_injections(&mut self, root: DocumentId, pending_nodes: &mut Vec<NodeTask>) {
		let Some(document) = self.documents.scope_host().filter(|&host| host != root) else {
			return;
		};
		let Some(snapshot) = self.documents.snapshot(document) else { return };

		let source = InstanceSource {
			document,
			snapshot,
			location: NetworkLocation::Root,
		};
		let host = self.add_root_instance(source);
		self.scope_host = Some(host);
		self.push_injected_nodes(host, pending_nodes);
	}

	fn begin_node(&mut self, task: NodeTask, pending_nodes: &mut Vec<NodeTask>) {
		let Some(node) = self.node(task) else {
			self.states.insert(task, NodeState::Missing);
			return;
		};

		let state = match self.cached_outputs(task, node) {
			Some(CachedOutputs { outputs, diagnostics_upstream: false }) => {
				self.states.insert(
					task,
					NodeState::Lowered {
						outputs,
						diagnostics: Diagnostics::Clean,
					},
				);
				return;
			}
			Some(CachedOutputs { outputs, diagnostics_upstream: true }) => NodeState::ReusedAwaitingInputs { outputs },
			None => NodeState::AwaitingInputs,
		};

		self.states.insert(task, state);
		self.push_unvisited_inputs(task, node, pending_nodes);
	}

	fn finish_reused_node(&mut self, task: NodeTask, pending_nodes: &mut Vec<NodeTask>) {
		if !self.read_inputs_reusable(task) {
			self.states.insert(task, NodeState::AwaitingInputs);
			self.lower_ready_node(task, pending_nodes);
			return;
		}

		let Some(NodeState::ReusedAwaitingInputs { outputs }) = self.states.remove(&task) else { return };
		self.states.insert(
			task,
			NodeState::Lowered {
				outputs,
				diagnostics: Diagnostics::Upstream,
			},
		);
		pending_nodes.pop();
	}

	fn read_inputs_reusable(&self, task: NodeTask) -> bool {
		let Some(node) = self.node(task) else { return false };
		let read_inputs = if node.attributes.visible { &node.inputs[..] } else { node.inputs.get(..1).unwrap_or_default() };
		let snapshot = self.instance(task.instance).source.snapshot;

		read_inputs.iter().all(|&input| {
			let read_node = match input {
				Input::Node { node, .. } => Some(NodeTask { instance: task.instance, node }),
				Input::Scope(key) => self.injected_node(task.instance, snapshot.identifier(key)),
				Input::Value(_) | Input::Import { .. } | Input::Reflection { .. } => None,
			};
			read_node.is_none_or(|read_node| self.is_reusable_input(read_node))
		})
	}

	fn is_reusable_input(&self, task: NodeTask) -> bool {
		matches!(self.states.get(&task), Some(NodeState::Lowered { diagnostics, .. }) if *diagnostics != Diagnostics::Cyclic)
	}

	fn cached_outputs(&self, task: NodeTask, node: &Node) -> Option<CachedOutputs> {
		let versions = self.instance(task.instance).versions;
		self.cache.fresh_outputs(self.lowering_key(task), versions, |lowered_at| node.rehashed_at <= lowered_at)
	}

	fn push_unvisited_inputs(&self, task: NodeTask, node: &Node, pending_nodes: &mut Vec<NodeTask>) {
		let instance = task.instance;
		for input in &node.inputs {
			match *input {
				Input::Node { node, .. } => self.push_unvisited(NodeTask { instance, node }, pending_nodes),
				Input::Scope(key) => self.push_scope_dependencies(instance, self.instance(instance).source.snapshot.identifier(key), pending_nodes),
				Input::Value(_) | Input::Import { .. } | Input::Reflection { .. } => {}
			}
		}
	}

	fn push_unvisited(&self, task: NodeTask, pending_nodes: &mut Vec<NodeTask>) {
		if !self.states.contains_key(&task) {
			pending_nodes.push(task);
		}
	}

	fn lower_ready_node(&mut self, task: NodeTask, pending_nodes: &mut Vec<NodeTask>) {
		let reports_before = self.begin_checkpoint();
		let step = self.lower_node(task);
		let checkpoint = self.end_checkpoint(reports_before);

		match step {
			LoweringStep::Finished(outputs) => {
				self.finish_node(task, outputs, checkpoint);
				pending_nodes.pop();
			}
			LoweringStep::Instantiated(child) => {
				self.states.insert(task, NodeState::AwaitingNestedNetwork { child, checkpoint });
				self.push_instance_roots(child, pending_nodes);
			}
		}
	}

	fn finish_nested_network(&mut self, task: NodeTask, child: InstanceId, checkpoint: LoweringCheckpoint, pending_nodes: &mut Vec<NodeTask>) {
		self.diagnostics_read = checkpoint.diagnostics_read;
		let exports = self.instance_outputs(child);
		let checkpoint = self.end_checkpoint(checkpoint.reports_before);

		self.finish_node(task, Outputs::Network(exports.into()), checkpoint);
		pending_nodes.pop();
	}

	fn begin_checkpoint(&mut self) -> ReportCounts {
		self.diagnostics_read = Diagnostics::Clean;
		self.report_counts()
	}

	fn end_checkpoint(&self, reports_before: ReportCounts) -> LoweringCheckpoint {
		LoweringCheckpoint {
			reports_before,
			diagnostics_read: self.diagnostics_read,
		}
	}

	fn report_counts(&self) -> ReportCounts {
		ReportCounts {
			errors: self.passes.errors.len(),
			warnings: self.passes.warnings.len(),
		}
	}

	fn diagnostics(&self, checkpoint: LoweringCheckpoint) -> Diagnostics {
		let ReportCounts { errors, warnings } = checkpoint.reports_before;
		let reported_errors = &self.passes.errors[errors..];

		let reported = if reported_errors.iter().any(|error| error.kind == CompileErrorKind::Cycle) {
			Diagnostics::Cyclic
		} else if !reported_errors.is_empty() || self.passes.warnings.len() > warnings {
			Diagnostics::Reported
		} else {
			Diagnostics::Clean
		};
		checkpoint.diagnostics_read.max(reported)
	}

	fn lower_node(&mut self, task: NodeTask) -> LoweringStep {
		let Some(node) = self.node(task) else { return LoweringStep::Finished(Outputs::Single(None)) };

		if !node.attributes.visible {
			return LoweringStep::Finished(Outputs::Single(self.hidden_node_passthrough(task, node)));
		}

		let inputs = self.resolve_node_inputs(task, node);
		self.cache.record_inputs(self.lowering_key(task), &inputs);
		self.lower_implementation(task, node, inputs)
	}

	fn finish_node(&mut self, task: NodeTask, outputs: Outputs, checkpoint: LoweringCheckpoint) {
		let diagnostics = self.diagnostics(checkpoint);

		let lowering_key = self.lowering_key(task);
		match diagnostics {
			Diagnostics::Clean | Diagnostics::Upstream => {
				let NetworkInstance { source, versions, .. } = self.instance(task.instance);
				let diagnostics_upstream = diagnostics == Diagnostics::Upstream;
				self.cache.record(lowering_key, outputs.clone(), source.snapshot.generation(), *versions, diagnostics_upstream);
			}
			Diagnostics::Reported | Diagnostics::Cyclic => self.cache.remove(lowering_key),
		}

		self.lowered_nodes += 1;
		self.states.insert(task, NodeState::Lowered { outputs, diagnostics });
	}

	fn hidden_node_passthrough(&mut self, task: NodeTask, node: &Node) -> Option<IrNodeId> {
		let &first = node.inputs.first()?;
		let cell = self.input_cell(task, 0);
		let role = self.instance(task.instance).source.snapshot.input_role(node, 0);
		self.resolve_input(task.instance, first, cell, role)
	}

	fn resolve_node_inputs(&mut self, task: NodeTask, node: &Node) -> Vec<Option<IrNodeId>> {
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
			let dependencies = self.context_dependencies(task, node, &inputs);
			for (resolved, _) in inputs.iter_mut().zip(&node.inputs).filter(|&(_, &input)| reflects_context_dependencies(input)) {
				*resolved = dependencies;
			}
		}
		inputs
	}

	fn context_dependencies(&mut self, task: NodeTask, node: &Node, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let snapshot = self.instance(task.instance).source.snapshot;
		let context_use = match node.implementation {
			Implementation::ProtoNode(identifier) => self.passes.context_use(snapshot, identifier),
			Implementation::Network(_) | Implementation::Linked { .. } => ContextUse::default(),
		};

		let resolved: Vec<IrNodeId> = inputs.iter().flatten().copied().collect();
		self.passes.build_output_dependencies(context_use, &resolved).map_err(|kind| self.report_at(task, kind)).ok()
	}

	fn lower_implementation(&mut self, task: NodeTask, node: &Node, inputs: Vec<Option<IrNodeId>>) -> LoweringStep {
		let source = self.instance(task.instance).source;
		match node.implementation {
			Implementation::ProtoNode(identifier) => LoweringStep::Finished(Outputs::Single(self.lower_proto(task, node, identifier, &inputs))),
			Implementation::Network(definition) => self.instantiate(
				task,
				InstanceSource {
					location: NetworkLocation::Definition(definition),
					..source
				},
				inputs,
				LinkTransparency::Opaque,
			),
			Implementation::Linked { link, transparent } => self.lower_linked(task, link, transparent, inputs),
		}
	}

	fn lower_linked(&mut self, task: NodeTask, link: Link, transparent: bool, inputs: Vec<Option<IrNodeId>>) -> LoweringStep {
		let Some(linked) = self.linked_source(link) else {
			self.report_at(task, CompileErrorKind::MissingLink);
			return LoweringStep::Finished(Outputs::Single(None));
		};

		self.instantiate(task, linked, inputs, LinkTransparency::of_link(transparent))
	}

	#[inline]
	fn lower_proto(&mut self, task: NodeTask, node: &Node, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		let source = self.instance(task.instance).source;
		if let Some(index) = self.non_constant_input(source.snapshot, node, inputs) {
			self.report_at(task, CompileErrorKind::NonConstantInput { index });
			return None;
		}

		let plan = match self.passes.plan_document_proto(source.snapshot, identifier, inputs) {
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
		self.cache.record_inputs(self.lowering_key(task), &received);
		Some(node)
	}

	fn record_lowered_proto(&mut self, task: NodeTask, plan: &ProtoPlan, ir_node: IrNodeId) {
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
			Input::Node { node, output } => self.node_output(NodeTask { instance, node }, output),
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

	fn node_output(&mut self, task: NodeTask, output: u32) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let state = self.states.get(&task);
		debug_assert!(state.is_some(), "dependencies are visited before they are read");

		match state {
			Some(NodeState::Lowered { outputs, diagnostics }) => {
				self.diagnostics_read = self.diagnostics_read.max(diagnostics.seen_by_readers());
				outputs.get(output)
			}
			Some(NodeState::Missing) => Err(CompileErrorKind::MissingNode { node: task.node }),
			Some(NodeState::AwaitingInputs | NodeState::AwaitingNestedNetwork { .. } | NodeState::ReusedAwaitingInputs { .. }) => Err(CompileErrorKind::Cycle),
			None => Ok(None),
		}
	}

	fn lowering_key(&self, task: NodeTask) -> LoweringKey {
		LoweringKey {
			instance: self.instance(task.instance).key,
			node: task.node,
		}
	}

	fn input_cell(&self, task: NodeTask, index: u32) -> ValueCell {
		ValueCell::Input {
			network: self.instance(task.instance).source.location,
			node: task.node,
			index,
		}
	}

	fn node(&self, task: NodeTask) -> Option<&'s Node> {
		let source = self.instance(task.instance).source;
		source.snapshot.node(source.location, task.node)
	}

	fn network(&self, instance: InstanceId) -> Option<&'s Network> {
		let source = self.instance(instance).source;
		source.snapshot.network(source.location)
	}

	fn report_at(&mut self, task: NodeTask, kind: CompileErrorKind) {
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
