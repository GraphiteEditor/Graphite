use crate::built_node_pool::{BuildKey, Built, BuiltNodePool, PooledNode, ValueLock};
use crate::errors::{BuildError, ExecutionError};
use crate::registry::RuntimeRegistry;
use core_types::list::NodeIdPath;
use core_types::memo::MemoHash;
use core_types::registry::AnyInput;
use core_types::registry::{Any, NodeConstructor, SharedNode, SharedNodeContainer};
use core_types::{Context, Node, Poll, SourceId, WasmNotSend};
use graph_craft::document::NodeId as DocumentNodeId;
use graph_craft::document::value::{TaggedValue, UpcastNode};
use graphene_compiler::compile::CompiledGraph;
use graphene_compiler::content_hash::{ContentHash, ContentHasher};
use graphene_compiler::description::Reflection;
use graphene_compiler::ids::{DocumentId, Generation, StoreId, ValueCell};
use graphene_compiler::ir::{IrNodeId, IrNodeKind, Parameter, ParameterId};
use graphene_compiler::link::DocumentSnapshots;
use graphene_compiler_adapter::reflected_source_id;
use interpreted_executor::dynamic_executor::{ObservedNode, SharedObservedNode};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::hash::Hash;
use std::sync::{Arc, PoisonError, RwLock};

struct ParameterNode(ValueLock);

impl Node<AnyInput> for ParameterNode {
	type Output = Any;

	fn eval(&self, _: &AnyInput) -> Poll<Any> {
		Poll::Final((**self.0.read().unwrap_or_else(PoisonError::into_inner)).clone().to_dynany())
	}
}

struct Released {
	built: u64,
	key: Option<BuildKey>,
	built_node: SharedObservedNode,
}

#[derive(Clone, Copy)]
struct Rekeyed {
	node: IrNodeId,
	previous_key: BuildKey,
	key: BuildKey,
}

struct Entry {
	built_node: SharedObservedNode,
	key: BuildKey,
	built: u64,
	references: u32,
	consumers: Vec<IrNodeId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SeenValues {
	store: StoreId,
	generation: Generation,
}

impl SeenValues {
	fn of(documents: &impl DocumentSnapshots, document: DocumentId) -> Option<Self> {
		let snapshot = documents.snapshot(document)?;
		Some(Self {
			store: snapshot.store_id(),
			generation: snapshot.generation(),
		})
	}
}

pub(crate) enum RemovedNodes {
	All,
	Nodes(Vec<IrNodeId>),
}

pub struct Executor {
	constructors: Arc<[NodeConstructor]>,
	entries: FxHashMap<IrNodeId, Entry>,
	exports: Vec<IrNodeId>,
	parameters: FxHashMap<(DocumentId, ValueCell), Vec<IrNodeId>>,
	seen_values: FxHashMap<DocumentId, Option<SeenValues>>,
	nodes_by_key: FxHashMap<BuildKey, Vec<IrNodeId>>,
	sources: FxHashMap<IrNodeId, (SourceId, Box<[DocumentNodeId]>)>,
	arena_generation: Option<u64>,
	next_built: u64,
	released: Vec<Released>,
	/// The nodes the previous update released, kept alive through this one so an edit that is undone right away finds them again.
	retired: Vec<Released>,
	removed: RemovedNodes,
}

impl Executor {
	#[must_use]
	pub fn new(registry: &RuntimeRegistry) -> Self {
		Self {
			constructors: Arc::clone(&registry.constructors),
			entries: FxHashMap::default(),
			exports: Vec::new(),
			parameters: FxHashMap::default(),
			seen_values: FxHashMap::default(),
			nodes_by_key: FxHashMap::default(),
			sources: FxHashMap::default(),
			arena_generation: None,
			next_built: 0,
			released: Vec::new(),
			retired: Vec::new(),
			removed: RemovedNodes::Nodes(Vec::new()),
		}
	}

	#[must_use]
	pub fn key(&self, node: IrNodeId) -> Option<BuildKey> {
		self.entries.get(&node).map(|entry| entry.key)
	}

	#[must_use]
	pub fn node_with_key(&self, key: BuildKey) -> Option<IrNodeId> {
		self.nodes_by_key.get(&key)?.first().copied()
	}

	#[must_use]
	pub(crate) fn removed_nodes(&self) -> &RemovedNodes {
		&self.removed
	}

	/// Builds the nodes of `compiled` that changed since the last update and releases the ones it no longer uses.
	///
	/// # Errors
	/// The [`BuildError`] of the first node that can't be built. The executor is then left empty.
	pub fn update(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut BuiltNodePool) -> Result<(), BuildError> {
		self.removed = RemovedNodes::Nodes(Vec::new());
		if self.arena_generation != Some(compiled.arena_generation) {
			self.clear();
			self.arena_generation = Some(compiled.arena_generation);
		}

		let updated = self.apply(compiled, documents, pool);
		if updated.is_err() {
			self.clear();
		}
		std::mem::swap(&mut self.released, &mut self.retired);
		pool.release(drop_released(&mut self.released));
		updated
	}

	pub fn release_built_nodes(&mut self, pool: &mut BuiltNodePool) {
		self.clear();
		pool.release(self.drop_all_released());
	}

	fn apply(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut BuiltNodePool) -> Result<(), BuildError> {
		let changed = self.changed_parameters(documents);
		self.propagate(changed, compiled, documents, pool)?;

		let exports: Vec<IrNodeId> = compiled.exports.iter().flatten().copied().collect();
		for &export in &exports {
			self.build_missing(export, compiled, documents, pool)?;
		}
		for &export in &exports {
			if let Some(entry) = self.entries.get_mut(&export) {
				entry.references += 1;
			}
		}
		for export in std::mem::replace(&mut self.exports, exports) {
			self.release(export, compiled);
		}

		for (&document, seen) in &mut self.seen_values {
			*seen = SeenValues::of(documents, document);
		}
		Ok(())
	}

	fn changed_parameters(&self, documents: &impl DocumentSnapshots) -> Vec<IrNodeId> {
		let mut changed = Vec::new();
		for (&document, &seen) in &self.seen_values {
			let snapshot = documents.snapshot(document);
			let cells: Option<Vec<ValueCell>> = snapshot
				.zip(seen)
				.filter(|(snapshot, seen)| snapshot.store_id() == seen.store)
				.and_then(|(snapshot, seen)| Some(snapshot.values_changed_since(seen.generation)?.collect()));

			match cells {
				Some(cells) => changed.extend(cells.iter().filter_map(|&cell| self.parameters.get(&(document, cell))).flatten()),
				None => changed.extend(self.parameters.iter().filter(|((of, _), _)| *of == document).flat_map(|(_, nodes)| nodes)),
			}
		}
		changed
	}

	fn propagate(&mut self, changed: Vec<IrNodeId>, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut BuiltNodePool) -> Result<(), BuildError> {
		let downstream = self.rekeyed_downstream(changed, compiled, documents)?;
		let mut taken: Vec<Option<PooledNode>> = downstream
			.iter()
			.map(|rekeyed| if pool.users(rekeyed.previous_key) == 1 { pool.take(rekeyed.previous_key) } else { None })
			.collect();

		let mut replaced = FxHashSet::default();
		for (position, &rekeyed) in downstream.iter().enumerate() {
			let Rekeyed { node, previous_key, key } = rekeyed;
			let pooled = taken[position].take();
			let was_taken = pooled.is_some();

			match self.move_to_key(rekeyed, pooled, &replaced, compiled, documents, pool) {
				Ok(true) => {
					replaced.insert(node);
				}
				Ok(false) => {}
				Err(error) => {
					let unmoved = taken[position + 1..].iter().map(Option::is_some);
					self.abandon(&downstream[position..], std::iter::once(was_taken).chain(unmoved));
					return Err(error);
				}
			}

			self.unindex_key(previous_key, node);
			self.nodes_by_key.entry(key).or_default().push(node);
		}
		Ok(())
	}

	fn rekeyed_downstream(&mut self, changed: Vec<IrNodeId>, compiled: &CompiledGraph, documents: &impl DocumentSnapshots) -> Result<Vec<Rekeyed>, BuildError> {
		let mut pending: BinaryHeap<Reverse<IrNodeId>> = changed.into_iter().map(Reverse).collect();
		let mut previous_pop = None;
		let mut downstream = Vec::new();

		while let Some(Reverse(node)) = pending.pop() {
			if previous_pop.replace(node) == Some(node) {
				continue;
			}
			let Some(previous_key) = self.key(node) else { continue };
			let key = match build_key(compiled, documents, node, |input| self.key(input)) {
				Ok(key) => key,
				Err(BuildError::MissingValue(_)) => continue,
				Err(error) => {
					self.restore_keys(&downstream);
					return Err(error);
				}
			};
			if key == previous_key {
				continue;
			}

			downstream.push(Rekeyed { node, previous_key, key });
			if let Some(entry) = self.entries.get_mut(&node) {
				entry.key = key;
				pending.extend(entry.consumers.iter().copied().map(Reverse));
			}
		}
		Ok(downstream)
	}

	fn restore_keys(&mut self, downstream: &[Rekeyed]) {
		for rekeyed in downstream {
			if let Some(entry) = self.entries.get_mut(&rekeyed.node) {
				entry.key = rekeyed.previous_key;
			}
		}
	}

	fn abandon(&mut self, unmoved: &[Rekeyed], taken: impl Iterator<Item = bool>) {
		for (&rekeyed, was_taken) in unmoved.iter().zip(taken) {
			if was_taken {
				self.detach(rekeyed.node, rekeyed.previous_key);
			} else {
				self.restore_keys(&[rekeyed]);
			}
		}
	}

	fn move_to_key(
		&mut self,
		rekeyed: Rekeyed,
		taken: Option<PooledNode>,
		replaced: &FxHashSet<IrNodeId>,
		compiled: &CompiledGraph,
		documents: &impl DocumentSnapshots,
		pool: &mut BuiltNodePool,
	) -> Result<bool, BuildError> {
		let Rekeyed { node, previous_key, key } = rekeyed;
		let released_key = taken.is_none().then_some(previous_key);

		if let Some(built_node) = pool.acquire(key) {
			self.replace_built_node(node, built_node, released_key);
			return Ok(true);
		}

		let inputs_kept = compiled.inputs(node).iter().all(|input| !replaced.contains(input));
		if inputs_kept && let Some(pooled) = taken {
			self.update_in_place(compiled, documents, node, key, pooled, pool)?;
			return Ok(false);
		}

		let built_node = pool.insert(key, self.build(compiled, documents, node)?);
		self.replace_built_node(node, built_node, released_key);
		Ok(true)
	}

	fn replace_built_node(&mut self, node: IrNodeId, built_node: SharedObservedNode, released_key: Option<BuildKey>) {
		let built = self.next_built();
		let Some(entry) = self.entries.get_mut(&node) else { return };

		let previous = std::mem::replace(&mut entry.built_node, built_node);
		self.released.push(Released {
			built: entry.built,
			key: released_key,
			built_node: previous,
		});
		entry.built = built;
	}

	fn detach(&mut self, node: IrNodeId, indexed_key: BuildKey) {
		let Some(entry) = self.entries.remove(&node) else { return };
		self.record_removed(node);

		self.unindex_key(indexed_key, node);
		self.released.push(Released {
			built: entry.built,
			key: None,
			built_node: entry.built_node,
		});
	}

	fn record_removed(&mut self, node: IrNodeId) {
		if let RemovedNodes::Nodes(removed) = &mut self.removed {
			removed.push(node);
		}
	}

	fn build_missing(&mut self, root: IrNodeId, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut BuiltNodePool) -> Result<(), BuildError> {
		let mut pending = vec![(root, false)];
		while let Some((node, inputs_built)) = pending.pop() {
			if self.entries.contains_key(&node) {
				continue;
			}
			if !inputs_built {
				pending.push((node, true));
				pending.extend(compiled.inputs(node).iter().filter(|input| !self.entries.contains_key(input)).map(|&input| (input, false)));
				continue;
			}

			let key = build_key(compiled, documents, node, |input| self.key(input))?;
			let built_node = self.acquire_or_build(key, compiled, documents, node, pool)?;
			for input in compiled.inputs(node) {
				if let Some(entry) = self.entries.get_mut(input) {
					entry.references += 1;
					entry.consumers.push(node);
				}
			}
			if let IrNodeKind::Parameter(parameter) = compiled.node(node).kind {
				let Parameter { document, cell } = compiled.parameter(parameter);
				self.parameters.entry((document, cell)).or_default().push(node);
				self.seen_values.entry(document).or_insert_with(|| SeenValues::of(documents, document));
			}
			if let Some(source) = reflected_source(compiled, node) {
				self.sources.insert(node, source);
			}

			self.nodes_by_key.entry(key).or_default().push(node);
			let built = self.next_built();
			self.entries.insert(
				node,
				Entry {
					built_node,
					key,
					built,
					references: 0,
					consumers: Vec::new(),
				},
			);
		}
		Ok(())
	}

	fn release(&mut self, node: IrNodeId, compiled: &CompiledGraph) {
		let mut pending = vec![node];
		while let Some(node) = pending.pop() {
			let Some(entry) = self.entries.get_mut(&node) else { continue };
			entry.references = entry.references.saturating_sub(1);
			if entry.references > 0 {
				continue;
			}
			let Some(entry) = self.entries.remove(&node) else { continue };
			self.record_removed(node);

			self.unindex_key(entry.key, node);
			self.released.push(Released {
				built: entry.built,
				key: Some(entry.key),
				built_node: entry.built_node,
			});
			self.sources.remove(&node);
			if let IrNodeKind::Parameter(parameter) = compiled.node(node).kind {
				let Parameter { document, cell } = compiled.parameter(parameter);
				if let Some(nodes) = self.parameters.get_mut(&(document, cell)) {
					nodes.retain(|&parameter_node| parameter_node != node);
				}
			}
			for &input in compiled.inputs(node) {
				if let Some(input_entry) = self.entries.get_mut(&input)
					&& let Some(position) = input_entry.consumers.iter().position(|&consumer| consumer == node)
				{
					input_entry.consumers.swap_remove(position);
				}
				pending.push(input);
			}
		}
	}

	fn acquire_or_build(&self, key: BuildKey, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId, pool: &mut BuiltNodePool) -> Result<SharedObservedNode, BuildError> {
		if let Some(built_node) = pool.acquire(key) {
			return Ok(built_node);
		}
		Ok(pool.insert(key, self.build(compiled, documents, node)?))
	}

	fn update_in_place(&self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId, key: BuildKey, pooled: PooledNode, pool: &mut BuiltNodePool) -> Result<(), BuildError> {
		let value = match compiled.node(node).kind {
			IrNodeKind::Parameter(parameter) => Some(parameter_value(compiled, documents, node, parameter)?.clone()),
			_ => None,
		};
		let pooled = pool.put(key, pooled);

		match (value, &pooled.value) {
			(Some(value), Some(lock)) => *lock.write().unwrap_or_else(PoisonError::into_inner) = value,
			_ => {
				if let Some(entry) = self.entries.get(&node) {
					entry.built_node.node().reset();
				}
			}
		}
		Ok(())
	}

	fn unindex_key(&mut self, key: BuildKey, node: IrNodeId) {
		if let Some(nodes) = self.nodes_by_key.get_mut(&key) {
			nodes.retain(|&indexed| indexed != node);
			if nodes.is_empty() {
				self.nodes_by_key.remove(&key);
			}
		}
	}

	fn next_built(&mut self) -> u64 {
		self.next_built += 1;
		self.next_built
	}

	fn drop_all_released(&mut self) -> Vec<BuildKey> {
		self.released.append(&mut self.retired);
		drop_released(&mut self.released)
	}

	/// Evaluates the built node `output` with `input`.
	///
	/// # Errors
	/// [`ExecutionError::NotBuilt`] if `output` isn't built.
	pub fn evaluate<Input: 'static + WasmNotSend>(&self, output: IrNodeId, input: &Input) -> Result<Poll<Any>, ExecutionError> {
		Ok(self.built(output)?.eval(input))
	}

	/// Evaluates the built `node` without recording `context` as its last context.
	///
	/// # Errors
	/// [`ExecutionError::NotBuilt`] if `node` isn't built.
	pub fn evaluate_unrecorded(&self, node: IrNodeId, context: &Context<'static>) -> Result<Poll<Any>, ExecutionError> {
		Ok(self.built(node)?.eval_unrecorded(context))
	}

	/// The context the built `node` was last evaluated with.
	///
	/// # Errors
	/// [`ExecutionError::NotBuilt`] if `node` isn't built.
	pub fn last_context(&self, node: IrNodeId) -> Result<Option<Context<'static>>, ExecutionError> {
		Ok(self.built(node)?.last_context())
	}

	fn built(&self, node: IrNodeId) -> Result<&ObservedNode, ExecutionError> {
		self.entries.get(&node).map(|entry| &*entry.built_node).ok_or(ExecutionError::NotBuilt(node))
	}

	/// Evaluates the built node `output` with `input` and converts its value to a [`TaggedValue`].
	///
	/// # Errors
	/// [`ExecutionError::NotBuilt`] if `output` isn't built, or [`ExecutionError::UntaggedOutput`] if its value has no tagged form.
	pub fn execute<Input: 'static + WasmNotSend>(&self, output: IrNodeId, input: &Input) -> Result<Poll<TaggedValue>, ExecutionError> {
		let tagged = |value| TaggedValue::try_from_any(value).map_err(ExecutionError::UntaggedOutput);

		Ok(match self.evaluate(output, input)? {
			Poll::Pending => Poll::Pending,
			Poll::Final(value) => Poll::Final(tagged(value)?),
			Poll::Partial(value) => Poll::Partial(tagged(value)?),
			Poll::Fallback(fallback) => {
				let (value, error) = *fallback;
				Poll::Fallback(Box::new((tagged(value)?, error)))
			}
			Poll::Error(error) => Poll::Error(error),
		})
	}

	pub fn sources(&self) -> impl Iterator<Item = &SourceId> {
		self.sources.values().map(|(source, _)| source)
	}

	/// Each source with the path of the node that owns it.
	pub fn source_paths(&self) -> impl Iterator<Item = (SourceId, &[DocumentNodeId])> {
		self.sources.values().map(|(source, path)| (*source, &**path))
	}

	fn build(&self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId) -> Result<Built, BuildError> {
		let built_node = match compiled.node(node).kind {
			IrNodeKind::Proto { implementation, .. } => {
				let constructor = self.constructors.get(implementation.0 as usize).ok_or(BuildError::MissingConstructor(node))?;
				let inputs = compiled
					.inputs(node)
					.iter()
					.map(|input| Ok(Arc::clone(&self.entries.get(input).ok_or(BuildError::MissingInput(*input))?.built_node) as SharedNodeContainer))
					.collect::<Result<_, BuildError>>()?;
				ObservedNode::new(constructor(inputs))
			}
			IrNodeKind::Parameter(parameter) => {
				let value = Arc::new(RwLock::new(parameter_value(compiled, documents, node, parameter)?.clone()));
				let built_node = ObservedNode::new(Box::new(ParameterNode(Arc::clone(&value))));
				return Ok(Built { node: built_node, value: Some(value) });
			}
			IrNodeKind::Constant(constant) => upcast(memo_value(compiled.constant(constant), node)?.clone()),
			IrNodeKind::Reflection(reflection) => {
				let reflected = compiled.reflection(reflection);
				let path = compiled.visible_path(reflected.instance, reflected.node).ok_or(BuildError::MissingValue(node))?;
				let value = match reflected.reflection {
					Reflection::NodePath => TaggedValue::NodeIdPath(NodeIdPath::from(path.iter().map(|id| DocumentNodeId(id.0)).collect::<Vec<_>>())),
					Reflection::SourceId => TaggedValue::SourceId(reflected_source_id(&path, reflected.adapted_input)),
					Reflection::ContextDependencies => return Err(BuildError::UnsupportedValue(node)),
				};
				upcast(MemoHash::new(value))
			}
		};
		Ok(Built { node: built_node, value: None })
	}

	fn clear(&mut self) {
		self.released.extend(self.entries.drain().map(|(_, entry)| Released {
			built: entry.built,
			key: Some(entry.key),
			built_node: entry.built_node,
		}));
		self.exports.clear();
		self.parameters.clear();
		self.seen_values.clear();
		self.nodes_by_key.clear();
		self.sources.clear();
		self.removed = RemovedNodes::All;
	}
}

fn build_key(compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId, key_of: impl Fn(IrNodeId) -> Option<BuildKey>) -> Result<BuildKey, BuildError> {
	let ir_node = compiled.node(node);
	if let IrNodeKind::Parameter(parameter) = ir_node.kind {
		let value = parameter_value(compiled, documents, node, parameter)?;
		return Ok(BuildKey(ContentHash::of(&("Parameter", ir_node.ty, value.hash_code())).0[0]));
	}
	key_from_inputs(compiled, node, key_of)
}

fn key_from_inputs(compiled: &CompiledGraph, node: IrNodeId, key_of: impl Fn(IrNodeId) -> Option<BuildKey>) -> Result<BuildKey, BuildError> {
	let mut hasher = ContentHasher::default();
	let ir_node = compiled.node(node);
	match ir_node.kind {
		IrNodeKind::Proto { implementation, .. } => ("Proto", implementation, ir_node.ty).hash(&mut hasher),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => compiled.content_hash(node).hash(&mut hasher),
	}
	for &input in compiled.inputs(node) {
		key_of(input).ok_or(BuildError::MissingInput(input))?.hash(&mut hasher);
	}
	Ok(BuildKey(hasher.finish_content().0[0]))
}

fn parameter_value<'documents>(
	compiled: &CompiledGraph,
	documents: &'documents impl DocumentSnapshots,
	node: IrNodeId,
	parameter: ParameterId,
) -> Result<&'documents MemoHash<TaggedValue>, BuildError> {
	let Parameter { document, cell } = compiled.parameter(parameter);
	let payload = documents.snapshot(document).and_then(|snapshot| snapshot.cell_value(cell)).ok_or(BuildError::MissingValue(node))?;
	memo_value(payload, node)
}

fn reflected_source(compiled: &CompiledGraph, node: IrNodeId) -> Option<(SourceId, Box<[DocumentNodeId]>)> {
	let IrNodeKind::Reflection(reflection) = compiled.node(node).kind else { return None };
	let reflected = compiled.reflection(reflection);
	if reflected.reflection != Reflection::SourceId {
		return None;
	}

	let path = compiled.visible_path(reflected.instance, reflected.node)?;
	let source = reflected_source_id(&path, reflected.adapted_input);
	Some((source, path.iter().map(|id| DocumentNodeId(id.0)).collect()))
}

impl Drop for Executor {
	fn drop(&mut self) {
		self.clear();
		self.drop_all_released();
	}
}

fn drop_released(released: &mut Vec<Released>) -> Vec<BuildKey> {
	released.sort_unstable_by_key(|released| released.built);
	let mut keys = Vec::with_capacity(released.len());
	while let Some(Released { key, built_node, .. }) = released.pop() {
		drop(built_node);
		keys.extend(key);
	}
	keys
}

fn memo_value(payload: &Arc<dyn std::any::Any + Send + Sync>, node: IrNodeId) -> Result<&MemoHash<TaggedValue>, BuildError> {
	payload.downcast_ref::<MemoHash<TaggedValue>>().ok_or(BuildError::UnsupportedValue(node))
}

fn upcast(value: MemoHash<TaggedValue>) -> SharedObservedNode {
	ObservedNode::new(Box::new(UpcastNode::new(value)))
}
