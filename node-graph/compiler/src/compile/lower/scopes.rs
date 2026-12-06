use super::adapters::ImplicitSite;
use super::{InstanceId, Lowering, ROOT_INSTANCE, Task};
use crate::compile::output::CompileErrorKind;
use crate::compile::registry::{GlobalInjection, ImplicitInput};
use crate::ir::IrNodeId;

#[derive(Clone, Copy)]
pub(super) enum GlobalState {
	Lowering,
	Lowered(Result<Option<IrNodeId>, CompileErrorKind>),
}

impl Lowering<'_, '_> {
	pub(super) fn scope_binding(&mut self, from: InstanceId, key: &str) -> Result<Option<IrNodeId>, CompileErrorKind> {
		match self.injected_task(from, key) {
			Some(injected) => self.node_output(injected, 0),
			None => self.global_output(key),
		}
	}

	pub(super) fn injected_task(&self, from: InstanceId, key: &str) -> Option<Task> {
		self.ancestors_and_self(from).find_map(|instance| {
			let source = self.instance(instance).source;
			let identifier = source.snapshot.find_identifier(key)?;
			let node = source.snapshot.scope_injection(source.location, identifier)?;
			Some(Task { instance, node })
		})
	}

	pub(super) fn push_scope_dependencies(&self, from: InstanceId, key: &str, stack: &mut Vec<Task>) {
		if let Some(injected) = self.injected_task(from, key) {
			self.push_unvisited(injected, stack);
			return;
		}

		let registry = self.passes.typing.registry;
		let mut pending = vec![key];
		let mut seen_globals = Vec::new();
		while let Some(key) = pending.pop() {
			if let Some(injected) = self.injected_task(ROOT_INSTANCE, key) {
				self.push_unvisited(injected, stack);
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

		let plan = self.passes.plan_ir(global.identifier, global.call_argument, inputs)?;
		self.build_plan(site, &plan)
	}
}
