use super::{InstanceId, InstanceSource, Lowering, NetworkInstance, Step, Task};
use crate::compile::output::CompileErrorKind;
use crate::compile::slots::{InstanceKey, InstancePathId, Outputs};
use crate::ids::{Link, NodeId};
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

	pub(super) fn instantiate(&mut self, task: Task, source: InstanceSource<'s>, imports: Vec<Option<IrNodeId>>, transparent: bool) -> Step {
		if self.is_on_instance_path(task.instance, source) {
			self.report_at(task, CompileErrorKind::Cycle);
			return Step::Finished(Outputs::Single(None));
		}

		let parent = self.instance(task.instance);
		let parent_path = parent.key.path;

		// A network that collapses paths reports everything in it at the path of the node holding it, the networks its own nodes hold included
		let shown = !parent.source.snapshot.collapses_paths(parent.source.location);
		let (path, path_segment) = if transparent {
			(parent_path, None)
		} else {
			(self.slots.child_path(parent_path, task.node, shown), shown.then_some(task.node))
		};
		Step::Instantiated(self.add_instance(source, path, imports, Some(task), path_segment))
	}

	pub(super) fn add_instance(&mut self, source: InstanceSource<'s>, path: InstancePathId, imports: Vec<Option<IrNodeId>>, instantiated_by: Option<Task>, path_segment: Option<NodeId>) -> InstanceId {
		let key = InstanceKey {
			store: source.snapshot.store_id(),
			path,
			location: source.location,
		};
		let imports_changed_at = self.slots.enter_instance(key, source.document, &imports, source.snapshot.generation());

		self.instances.push(NetworkInstance {
			source,
			key,
			imports,
			imports_changed_at,
			instantiated_by,
			path_segment,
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
		let mut path: Vec<NodeId> = self.ancestors_and_self(instance).filter_map(|id| self.instance(id).path_segment).collect();
		path.reverse();

		let source = self.instance(instance).source;
		if !source.snapshot.collapses_paths(source.location) {
			path.extend(node);
		}
		path.into_boxed_slice()
	}

	pub(super) fn instance(&self, id: InstanceId) -> &NetworkInstance<'s> {
		&self.instances[id.0]
	}
}
