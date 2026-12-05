use super::{FinishCheckpoint, InstanceId, InstanceSource, Lowering, NodeState, Task};
use crate::compile::output::CompileErrorKind;
use crate::compile::slots::{ScopeRead, ScopeReads};
use crate::ids::IdentifierId;
use crate::ir::IrNodeId;

pub(super) struct LoggedRead {
	pub(super) read: ScopeRead,
	pub(super) resolved_in: InstanceId,
}

pub(super) enum ScopeLookup {
	Bound { binding: Option<IrNodeId>, resolved_in: InstanceId },
	Pending(Task),
	Failed(CompileErrorKind),
}

pub(super) enum ReadCheck {
	Unchanged,
	Changed,
	Pending(Vec<Task>),
}

impl<'s> Lowering<'_, 's> {
	pub(super) fn recheck_scope_reads(&mut self, instance: InstanceId, scope_reads: Option<&[ScopeRead]>) -> ReadCheck {
		let Some(scope_reads) = scope_reads else { return ReadCheck::Unchanged };

		let reads_before = self.scope_read_log.len();
		let mut pending = Vec::new();
		for read in scope_reads {
			match self.scope_binding_by_name(instance, &read.key) {
				ScopeLookup::Bound { binding, resolved_in } if binding == read.binding => self.scope_read_log.push(LoggedRead { read: read.clone(), resolved_in }),
				ScopeLookup::Bound { .. } | ScopeLookup::Failed(_) => {
					self.scope_read_log.truncate(reads_before);
					return ReadCheck::Changed;
				}
				ScopeLookup::Pending(dependency) => pending.push(dependency),
			}
		}

		if pending.is_empty() {
			return ReadCheck::Unchanged;
		}
		self.scope_read_log.truncate(reads_before);
		ReadCheck::Pending(pending)
	}

	pub(super) fn scope_binding_by_name(&self, from: InstanceId, key: &str) -> ScopeLookup {
		let injected = self.ancestors_and_self(from).find_map(|instance| {
			let identifier = self.instance(instance).source.snapshot.find_identifier(key)?;
			self.injected_task(instance, identifier)
		});
		let Some(injected) = injected else {
			return ScopeLookup::Failed(CompileErrorKind::UnresolvedScope);
		};

		if !self.states.contains_key(&injected) {
			return ScopeLookup::Pending(injected);
		}
		match self.node_output(injected, 0) {
			Ok(binding) => ScopeLookup::Bound {
				binding,
				resolved_in: injected.instance,
			},
			Err(kind) => ScopeLookup::Failed(kind),
		}
	}

	pub(super) fn scope_binding(&self, instance: InstanceId, key: IdentifierId) -> Result<Option<IrNodeId>, CompileErrorKind> {
		if let Some(injected) = self.injected_task(instance, key) {
			return self.node_output(injected, 0);
		}

		self.instance(instance)
			.scope_bindings
			.iter()
			.find(|&&(bound, _)| bound == key)
			.map(|&(_, binding)| binding)
			.ok_or(CompileErrorKind::UnresolvedScope)
	}

	fn injected_task(&self, instance: InstanceId, key: IdentifierId) -> Option<Task> {
		let source = self.instance(instance).source;
		let node = source.snapshot.scope_injection(source.location, key)?;
		Some(Task { instance, node })
	}

	pub(super) fn child_scope_bindings(&mut self, task: Task, child: InstanceSource<'s>) -> Vec<(IdentifierId, Option<IrNodeId>)> {
		let parent = self.instance(task.instance).source;
		let mut bindings = Vec::new();

		for &key in child.snapshot.free_scope_keys(child.location) {
			let parent_key = if parent.snapshot.store_id() == child.snapshot.store_id() {
				Some(key)
			} else {
				parent.snapshot.find_identifier(child.snapshot.identifier(key))
			};

			match parent_key.map_or(Err(CompileErrorKind::UnresolvedScope), |parent_key| self.scope_binding(task.instance, parent_key)) {
				Ok(binding) => bindings.push((key, binding)),
				Err(CompileErrorKind::UnresolvedScope) => {}
				Err(kind) => self.report_at(task, kind),
			}
		}
		bindings
	}

	#[inline]
	pub(super) fn collected_scope_reads(&self, task: Task, checkpoint: FinishCheckpoint) -> ScopeReads {
		let logged_since_checkpoint = self.scope_read_log.len() > checkpoint.reads_before;
		if !logged_since_checkpoint && !checkpoint.inputs_read_scopes {
			return None;
		}
		self.merge_scope_reads(task, checkpoint.reads_before)
	}

	#[cold]
	fn merge_scope_reads(&self, task: Task, reads_before: usize) -> ScopeReads {
		let own_reads = self.scope_read_log[reads_before..]
			.iter()
			.filter(|logged| self.ancestors_and_self(task.instance).any(|instance| instance == logged.resolved_in))
			.map(|logged| &logged.read);
		let input_reads = self
			.node(task)
			.into_iter()
			.flat_map(|node| self.dependencies(task, node))
			.filter_map(|upstream| match self.states.get(&upstream) {
				Some(NodeState::Lowered { scope_reads: Some(reads), .. }) => Some(reads.iter()),
				_ => None,
			})
			.flatten();

		let mut reads: Vec<ScopeRead> = Vec::new();
		for read in own_reads.chain(input_reads) {
			if !reads.contains(read) {
				reads.push(read.clone());
			}
		}
		(!reads.is_empty()).then(|| reads.into())
	}
}
