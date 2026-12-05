use super::{InstanceId, Lowering, Task};
use crate::compile::output::CompileErrorKind;
use crate::ir::IrNodeId;

impl Lowering<'_, '_> {
	pub(super) fn scope_binding(&self, from: InstanceId, key: &str) -> Result<Option<IrNodeId>, CompileErrorKind> {
		let injected = self.injected_task(from, key).ok_or(CompileErrorKind::UnresolvedScope)?;
		self.node_output(injected, 0)
	}

	pub(super) fn injected_task(&self, from: InstanceId, key: &str) -> Option<Task> {
		self.ancestors_and_self(from).find_map(|instance| {
			let source = self.instance(instance).source;
			let identifier = source.snapshot.find_identifier(key)?;
			let node = source.snapshot.scope_injection(source.location, identifier)?;
			Some(Task { instance, node })
		})
	}
}
