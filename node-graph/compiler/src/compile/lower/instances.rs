use super::{InstanceId, InstanceSource, Lowering, NetworkInstance, Step, Task};
use crate::compile::instance_tree::{InstancePathId, InstanceTarget, LinkTransparency};
use crate::compile::output::CompileErrorKind;
use crate::compile::slots::{InstanceKey, Outputs};
use crate::ids::Link;
use crate::ir::IrNodeId;

impl<'s> Lowering<'_, 's> {
	pub(super) fn linked_source(&self, link: Link) -> Option<InstanceSource<'s>> {
		let snapshot = self.documents.snapshot(link.document)?;
		snapshot.network(link.network)?;
		Some(InstanceSource {
			document: link.document,
			snapshot,
			location: link.network,
		})
	}

	pub(super) fn instantiate(&mut self, task: Task, source: InstanceSource<'s>, imports: Vec<Option<IrNodeId>>, transparency: LinkTransparency) -> Step {
		if self.is_on_instance_path(task.instance, source) {
			self.report_at(task, CompileErrorKind::Cycle);
			return Step::Finished(Outputs::Single(None));
		}

		let parent_path = self.instance(task.instance).key.path;
		let path = self.passes.construction.instance_tree.child(parent_path, task.node, source.target(), transparency);
		Step::Instantiated(self.add_instance(source, path, imports, Some(task)))
	}

	pub(super) fn add_root_instance(&mut self, source: InstanceSource<'s>) -> InstanceId {
		let path = self.passes.construction.instance_tree.root(source.target());
		self.add_instance(source, path, Vec::new(), None)
	}

	fn add_instance(&mut self, source: InstanceSource<'s>, path: InstancePathId, imports: Vec<Option<IrNodeId>>, instantiated_by: Option<Task>) -> InstanceId {
		let key = InstanceKey {
			store: source.snapshot.store_id(),
			path,
			location: source.location,
		};
		let parent_bindings = instantiated_by.map(|task| self.instance(task.instance).versions.bindings);
		let injects_nodes = source.snapshot.injected_nodes(source.location).next().is_some();
		let versions = self.slots.enter_instance(key, source.document, &imports, source.snapshot.generation(), parent_bindings, injects_nodes);

		self.instances.push(NetworkInstance {
			source,
			key,
			imports,
			versions,
			instantiated_by,
		});
		InstanceId(self.instances.len() - 1)
	}

	pub(super) fn ancestors_and_self(&self, from: InstanceId) -> impl Iterator<Item = InstanceId> + '_ {
		std::iter::successors(Some(from), |&instance| self.instance(instance).instantiated_by.map(|task| task.instance))
	}

	fn is_on_instance_path(&self, from: InstanceId, source: InstanceSource<'s>) -> bool {
		self.ancestors_and_self(from).any(|instance| {
			let key = self.instance(instance).key;
			key.store == source.snapshot.store_id() && key.location == source.location
		})
	}

	pub(super) fn instance(&self, id: InstanceId) -> &NetworkInstance<'s> {
		&self.instances[id.0]
	}
}

impl InstanceSource<'_> {
	fn target(self) -> InstanceTarget {
		InstanceTarget::of(self.document, self.snapshot, self.location)
	}
}
