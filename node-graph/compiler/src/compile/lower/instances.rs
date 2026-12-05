use super::{InstanceId, InstanceSource, Lowering, NetworkInstance, Step, Task};
use crate::compile::output::CompileErrorKind;
use crate::compile::slots::{InstanceKey, InstancePathId, Outputs};
use crate::ids::{IdentifierId, Link, NodeId};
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

	pub(super) fn instantiate(&mut self, task: Task, source: InstanceSource<'s>, imports: Vec<Option<IrNodeId>>) -> Step {
		if self.is_on_instance_path(task.instance, source) {
			self.report_at(task, CompileErrorKind::Cycle);
			return Step::Finished(Outputs::Single(None));
		}

		let parent_path = self.instance(task.instance).key.path;
		let path = self.slots.child_path(parent_path, task.node);
		let scope_bindings = self.child_scope_bindings(task, source);
		Step::Instantiated(self.add_instance(source, path, imports, scope_bindings, Some(task)))
	}

	pub(super) fn add_instance(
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
		let bindings_changed_at = self.slots.enter_instance(key, &bound_inputs, source.snapshot.generation());

		self.instances.push(NetworkInstance {
			source,
			key,
			imports,
			scope_bindings,
			bindings_changed_at,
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

	pub(super) fn document_path(&self, instance: InstanceId, node: Option<NodeId>) -> Box<[NodeId]> {
		let mut path: Vec<NodeId> = self.ancestors_and_self(instance).filter_map(|id| self.instance(id).instantiated_by.map(|task| task.node)).collect();
		path.reverse();
		path.extend(node);
		path.into_boxed_slice()
	}

	pub(super) fn instance(&self, id: InstanceId) -> &NetworkInstance<'s> {
		&self.instances[id.0]
	}
}
