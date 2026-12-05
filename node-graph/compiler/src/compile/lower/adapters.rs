use super::scopes::{LoggedRead, ScopeLookup};
use super::{Lowering, Task};
use crate::compile::passes::ProtoPlan;
use crate::compile::registry::AdapterInput;
use crate::compile::slots::ScopeRead;
use crate::ir::IrNodeId;

impl Lowering<'_, '_> {
	#[inline]
	pub(super) fn adapter_secondary_inputs(&mut self, task: Task, plan: &ProtoPlan) -> Result<Option<Vec<IrNodeId>>, Vec<Task>> {
		if !plan.has_secondary_inputs() {
			return Ok(Some(Vec::new()));
		}

		let registry = self.passes.typing.registry;
		let mut pending = Vec::new();
		let mut lowered = Vec::new();
		let mut complete = true;
		for (input_index, input) in plan.secondary_inputs(registry) {
			match self.adapter_input(task, input_index, input) {
				Ok(Some(node)) => lowered.push(node),
				Ok(None) => complete = false,
				Err(dependency) => pending.push(dependency),
			}
		}

		if !pending.is_empty() {
			return Err(pending);
		}
		Ok(complete.then_some(lowered))
	}

	fn adapter_input(&mut self, task: Task, input_index: u32, input: &AdapterInput) -> Result<Option<IrNodeId>, Task> {
		match input {
			AdapterInput::Scope(key) => match self.scope_binding_by_name(task.instance, key) {
				ScopeLookup::Bound { binding, resolved_in } => {
					let read = ScopeRead { key: key.clone(), binding };
					self.scope_read_log.push(LoggedRead { read, resolved_in });
					Ok(binding)
				}
				ScopeLookup::Pending(dependency) => Err(dependency),
				ScopeLookup::Failed(kind) => {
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
}
