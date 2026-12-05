use super::{Lowering, Task};
use crate::compile::passes::ProtoPlan;
use crate::compile::registry::AdapterInput;
use crate::ir::IrNodeId;

impl Lowering<'_, '_> {
	#[inline]
	pub(super) fn adapter_secondary_inputs(&mut self, task: Task, plan: &ProtoPlan) -> Option<Vec<IrNodeId>> {
		if !plan.has_secondary_inputs() {
			return Some(Vec::new());
		}

		let registry = self.passes.typing.registry;
		let lowered: Vec<Option<IrNodeId>> = plan.secondary_inputs(registry).map(|(input_index, input)| self.adapter_input(task, input_index, input)).collect();
		lowered.into_iter().collect()
	}

	fn adapter_input(&mut self, task: Task, input_index: u32, input: &AdapterInput) -> Option<IrNodeId> {
		match input {
			AdapterInput::Scope(key) => self.scope_binding(task.instance, key).unwrap_or_else(|kind| {
				self.report_at(task, kind);
				None
			}),
			AdapterInput::Value { ty, hash, payload } => Some(self.passes.build_adapter_constant(*ty, *hash, payload.clone())),
			AdapterInput::Reflection { reflection, ty } => {
				let path = self.document_path(task.instance, Some(task.node));
				Some(self.passes.build_adapter_reflection(*reflection, *ty, path, Some(input_index)))
			}
		}
	}
}
