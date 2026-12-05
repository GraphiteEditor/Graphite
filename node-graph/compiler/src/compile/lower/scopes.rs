use super::{InstanceId, Lowering, Task};
use crate::compile::output::CompileErrorKind;
use crate::ir::IrNodeId;
use crate::store::{Input, Node};

impl<'s> Lowering<'_, 's> {
	pub(super) fn scope_binding(&self, from: InstanceId, key: &str) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let injected = self.injected_task(from, key).ok_or(CompileErrorKind::UnresolvedScope)?;
		self.node_output(injected, 0)
	}

	pub(super) fn scope_dependencies(&self, task: Task, node: &'s Node) -> impl Iterator<Item = Task> + '_ {
		let snapshot = self.instance(task.instance).source.snapshot;
		node.inputs.iter().filter_map(move |input| match *input {
			Input::Scope(key) => self.injected_task(task.instance, snapshot.identifier(key)),
			_ => None,
		})
	}

	fn injected_task(&self, from: InstanceId, key: &str) -> Option<Task> {
		self.ancestors_and_self(from).find_map(|instance| {
			let source = self.instance(instance).source;
			let identifier = source.snapshot.find_identifier(key)?;
			let node = source.snapshot.scope_injection(source.location, identifier)?;
			Some(Task { instance, node })
		})
	}
}
