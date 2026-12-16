use super::adapters::ImplicitSite;
use super::{InstanceId, Lowering, NodeTask, ROOT_INSTANCE};
use crate::compile::output::CompileErrorKind;
use crate::compile::registry::{GlobalInjection, ImplicitInput};
use crate::ids::ValueSlot;
use crate::ir::IrNodeId;
use crate::store::Injection;

#[derive(Clone, Copy)]
pub(super) enum GlobalState {
	Lowering,
	Lowered(Result<Option<IrNodeId>, CompileErrorKind>),
}

#[derive(Clone, Copy)]
enum Injected {
	Node(NodeTask),
	Value { instance: InstanceId, slot: ValueSlot },
}

impl Lowering<'_, '_> {
	pub(super) fn scope_binding(&mut self, from: InstanceId, key: &str) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match self.injection(from, key) {
			Some(Injected::Node(injected)) => self.node_output(injected, 0),
			Some(Injected::Value { instance, slot }) => {
				let snapshot = self.instance(instance).source.snapshot;
				self.passes.build_injected_value(snapshot, slot).map(Some)
			}
			None => self.global_output(key),
		}
	}

	pub(super) fn injected_node(&self, from: InstanceId, key: &str) -> Option<NodeTask> {
		match self.injection(from, key)? {
			Injected::Node(injected) => Some(injected),
			Injected::Value { .. } => None,
		}
	}

	fn injection(&self, from: InstanceId, key: &str) -> Option<Injected> {
		self.ancestors_and_self(from)
			.find_map(|instance| self.injection_in(instance, key))
			.or_else(|| self.injection_in(self.scope_host?, key))
	}

	fn injection_in(&self, instance: InstanceId, key: &str) -> Option<Injected> {
		let source = self.instance(instance).source;
		let identifier = source.snapshot.find_identifier(key)?;
		Some(match source.snapshot.scope_injection(source.location, identifier)? {
			Injection::Node { node, .. } => Injected::Node(NodeTask { instance, node }),
			Injection::Value(slot) => Injected::Value { instance, slot },
		})
	}

	pub(super) fn push_scope_dependencies(&self, from: InstanceId, key: &str, pending_nodes: &mut Vec<NodeTask>) {
		if let Some(injected) = self.injection(from, key) {
			self.push_injected(injected, pending_nodes);
			return;
		}

		let registry = self.passes.typing.registry;
		let mut pending = vec![key];
		let mut seen_globals = Vec::new();
		while let Some(key) = pending.pop() {
			if let Some(injected) = self.injection(ROOT_INSTANCE, key) {
				self.push_injected(injected, pending_nodes);
				continue;
			}
			if seen_globals.contains(&key) {
				continue;
			}
			let Some(global) = registry.global_injection(key) else { continue };
			seen_globals.push(key);
			pending.extend(global.inputs.iter().filter_map(|input| match input {
				ImplicitInput::Scope(key) => Some(&**key),
				ImplicitInput::Value { .. } | ImplicitInput::Reflection { .. } => None,
			}));
		}
	}

	fn push_injected(&self, injected: Injected, pending_nodes: &mut Vec<NodeTask>) {
		match injected {
			Injected::Node(injected) => self.push_unvisited(injected, pending_nodes),
			Injected::Value { .. } => {}
		}
	}

	fn global_output(&mut self, key: &str) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match self.globals.get(key) {
			Some(GlobalState::Lowered(lowered)) => return *lowered,
			Some(GlobalState::Lowering) => return Err(CompileErrorKind::Cycle),
			None => {}
		}

		let registry = self.passes.typing.registry;
		let global = registry.global_injection(key).ok_or(CompileErrorKind::UnresolvedScope)?;
		self.globals.insert(key.into(), GlobalState::Lowering);
		let lowered = self.lower_global(global);
		self.globals.insert(key.into(), GlobalState::Lowered(lowered));
		lowered
	}

	fn lower_global(&mut self, global: &GlobalInjection) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let site = ImplicitSite { instance: ROOT_INSTANCE, node: None };

		let mut inputs = Vec::with_capacity(global.inputs.len());
		for input in &global.inputs {
			let Some(lowered) = self.implicit_input(site, None, input)? else { return Ok(None) };
			inputs.push(lowered);
		}

		let plan = self.passes.plan_proto(global.identifier, inputs)?;
		self.build_plan(site, &plan)
	}
}
