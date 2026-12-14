#![warn(clippy::pedantic)]
#![expect(clippy::missing_errors_doc, reason = "public API docs are written once the crate is complete")]

mod environment;
mod runtime;

pub use environment::add_render_environment;
pub use runtime::{ApplyError, DocumentHandle, Environment, GraphRuntime, HostValues, LocatedError, UpdateError};

use core_types::list::NodeIdPath;
use core_types::memo::MemoHash;
use core_types::registry::AnyInput;
use core_types::registry::{Any, NODE_METADATA, NodeConstructor, SharedNode, SharedNodeContainer};
use core_types::{Context, Node, NodeIOTypes, Poll, ProtoNodeIdentifier, SourceId, WasmNotSend, concrete};
use graph_craft::document::NodeId as DocumentNodeId;
use graph_craft::document::value::{TaggedValue, UpcastNode};
use graphene_compiler::compile::CompiledGraph;
use graphene_compiler::content_hash::{ContentHash, ContentHasher};
use graphene_compiler::description::Reflection;
use graphene_compiler::ids::{DocumentId, Generation, StoreId, ValueCell};
use graphene_compiler::ir::{IrNodeId, IrNodeKind, Parameter, ParameterId};
use graphene_compiler::link::DocumentSnapshots;
use graphene_compiler::registry::RegistryDescription;
use graphene_compiler_adapter::{ImportRules, RuntimeTypes, reflected_source_id, registry_description};
use interpreted_executor::dynamic_executor::{ObservedNode, SharedObservedNode};
use interpreted_executor::node_registry::NODE_REGISTRY;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::hash::Hash;
use std::sync::{Arc, PoisonError, RwLock, Weak};

pub struct RuntimeRegistry {
	pub description: RegistryDescription,
	pub types: RuntimeTypes,
	constructors: Arc<[NodeConstructor]>,
}

impl RuntimeRegistry {
	#[must_use]
	pub fn new() -> Self {
		let rows: Vec<(&ProtoNodeIdentifier, &NodeIOTypes, NodeConstructor)> = NODE_REGISTRY
			.iter()
			.flat_map(|(identifier, implementations)| implementations.iter().map(move |(types, &constructor)| (identifier, types, constructor)))
			.collect();
		let signatures = rows.iter().map(|&(identifier, types, _)| (identifier, types));
		let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

		Self {
			description: registry_description(&concrete!(Context), signatures, node_metadata.iter()),
			types: RuntimeTypes::new(rows.iter().map(|&(_, types, _)| types)),
			constructors: rows.iter().map(|&(_, _, constructor)| constructor).collect(),
		}
	}
}

impl Default for RuntimeRegistry {
	fn default() -> Self {
		Self::new()
	}
}

#[must_use]
pub fn registry_import_rules() -> ImportRules {
	let signatures = NODE_REGISTRY
		.iter()
		.flat_map(|(identifier, implementations)| implementations.keys().map(move |types| (identifier, types)));
	let node_metadata = NODE_METADATA.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
	ImportRules::new(signatures, node_metadata.iter())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildError {
	MissingConstructor(IrNodeId),
	MissingInput(IrNodeId),
	MissingValue(IrNodeId),
	UnsupportedValue(IrNodeId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionError {
	Uncompiled,
	NotBuilt(IrNodeId),
	UntaggedOutput(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceKey(pub u64);

type ValueLock = Arc<RwLock<MemoHash<TaggedValue>>>;

struct ParameterNode(ValueLock);

impl Node<AnyInput> for ParameterNode {
	type Output = Any;

	fn eval(&self, _: &AnyInput) -> Poll<Any> {
		Poll::Final((**self.0.read().unwrap_or_else(PoisonError::into_inner)).clone().to_dynany())
	}
}

struct Built {
	instance: SharedObservedNode,
	value: Option<ValueLock>,
}

struct PooledInstance {
	instance: Weak<ObservedNode>,
	value: Option<ValueLock>,
	users: u32,
}

#[derive(Default)]
pub struct InstancePool {
	instances: FxHashMap<InstanceKey, PooledInstance>,
}

impl InstancePool {
	fn acquire(&mut self, key: InstanceKey) -> Option<SharedObservedNode> {
		let pooled = self.instances.get_mut(&key)?;
		let instance = pooled.instance.upgrade()?;
		pooled.users += 1;
		Some(instance)
	}

	fn insert(&mut self, key: InstanceKey, built: Built) -> SharedObservedNode {
		let pooled = PooledInstance {
			instance: Arc::downgrade(&built.instance),
			value: built.value,
			users: 1,
		};
		self.instances.insert(key, pooled);
		built.instance
	}

	fn take(&mut self, key: InstanceKey) -> Option<PooledInstance> {
		self.instances.remove(&key)
	}

	fn put(&mut self, key: InstanceKey, pooled: PooledInstance) -> &PooledInstance {
		self.instances.entry(key).insert_entry(pooled).into_mut()
	}

	fn release(&mut self, keys: impl IntoIterator<Item = InstanceKey>) {
		for key in keys {
			let Some(pooled) = self.instances.get_mut(&key) else { continue };
			pooled.users = pooled.users.saturating_sub(1);
			if pooled.users == 0 {
				self.instances.remove(&key);
			}
		}
	}

	#[must_use]
	pub fn users(&self, key: InstanceKey) -> u32 {
		self.instances.get(&key).map_or(0, |pooled| pooled.users)
	}
}

struct Released {
	built: u64,
	key: Option<InstanceKey>,
	instance: SharedObservedNode,
}

#[derive(Clone, Copy)]
struct Rekeyed {
	node: IrNodeId,
	previous_key: InstanceKey,
	key: InstanceKey,
}

struct Entry {
	instance: SharedObservedNode,
	key: InstanceKey,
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
	nodes_by_key: FxHashMap<InstanceKey, Vec<IrNodeId>>,
	sources: FxHashMap<IrNodeId, SourceId>,
	arena_generation: Option<u64>,
	next_built: u64,
	released: Vec<Released>,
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
			removed: RemovedNodes::Nodes(Vec::new()),
		}
	}

	#[must_use]
	pub fn key(&self, node: IrNodeId) -> Option<InstanceKey> {
		self.entries.get(&node).map(|entry| entry.key)
	}

	#[must_use]
	pub fn node_with_key(&self, key: InstanceKey) -> Option<IrNodeId> {
		self.nodes_by_key.get(&key)?.first().copied()
	}

	#[must_use]
	pub(crate) fn removed_nodes(&self) -> &RemovedNodes {
		&self.removed
	}

	pub fn update(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut InstancePool) -> Result<(), BuildError> {
		self.removed = RemovedNodes::Nodes(Vec::new());
		if self.arena_generation != Some(compiled.arena_generation) {
			self.clear();
			self.arena_generation = Some(compiled.arena_generation);
		}

		let updated = self.apply(compiled, documents, pool);
		if updated.is_err() {
			self.clear();
		}
		pool.release(self.drop_released());
		updated
	}

	pub fn release_instances(&mut self, pool: &mut InstancePool) {
		self.clear();
		pool.release(self.drop_released());
	}

	fn apply(&mut self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut InstancePool) -> Result<(), BuildError> {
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

	fn changed_parameters(&self, documents: &impl DocumentSnapshots) -> BTreeSet<IrNodeId> {
		let mut changed = BTreeSet::new();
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

	fn propagate(&mut self, changed: BTreeSet<IrNodeId>, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut InstancePool) -> Result<(), BuildError> {
		let cone = self.rekeyed_cone(changed, compiled, documents)?;

		let exclusive: Vec<Rekeyed> = cone.iter().copied().filter(|rekeyed| pool.users(rekeyed.previous_key) == 1).collect();
		let mut taken: FxHashMap<IrNodeId, PooledInstance> = exclusive.into_iter().filter_map(|rekeyed| Some((rekeyed.node, pool.take(rekeyed.previous_key)?))).collect();

		let mut replaced = FxHashSet::default();
		for rekeyed in cone {
			let Rekeyed { node, previous_key, key } = rekeyed;

			match self.move_to_key(rekeyed, taken.remove(&node), &replaced, compiled, documents, pool) {
				Ok(true) => {
					replaced.insert(node);
				}
				Ok(false) => {}
				Err(error) => {
					self.detach(taken.into_keys().chain([node]));
					return Err(error);
				}
			}

			self.unindex_key(previous_key, node);
			self.nodes_by_key.entry(key).or_default().push(node);
			if let Some(entry) = self.entries.get_mut(&node) {
				entry.key = key;
			}
		}
		Ok(())
	}

	fn rekeyed_cone(&self, mut pending: BTreeSet<IrNodeId>, compiled: &CompiledGraph, documents: &impl DocumentSnapshots) -> Result<Vec<Rekeyed>, BuildError> {
		let mut new_keys = FxHashMap::default();
		let mut cone = Vec::new();

		while let Some(node) = pending.pop_first() {
			let Some(previous_key) = self.key(node) else { continue };
			let key_of = |input| new_keys.get(&input).copied().or_else(|| self.key(input));
			let key = match instance_key(compiled, documents, node, key_of) {
				Ok(key) => key,
				Err(BuildError::MissingValue(_)) => continue,
				Err(error) => return Err(error),
			};
			if key == previous_key {
				continue;
			}

			new_keys.insert(node, key);
			cone.push(Rekeyed { node, previous_key, key });
			if let Some(entry) = self.entries.get(&node) {
				pending.extend(entry.consumers.iter().copied());
			}
		}
		Ok(cone)
	}

	fn move_to_key(
		&mut self,
		rekeyed: Rekeyed,
		taken: Option<PooledInstance>,
		replaced: &FxHashSet<IrNodeId>,
		compiled: &CompiledGraph,
		documents: &impl DocumentSnapshots,
		pool: &mut InstancePool,
	) -> Result<bool, BuildError> {
		let Rekeyed { node, previous_key, key } = rekeyed;
		let released_key = taken.is_none().then_some(previous_key);

		if let Some(instance) = pool.acquire(key) {
			self.replace_instance(node, instance, released_key);
			return Ok(true);
		}

		let inputs_kept = compiled.inputs(node).iter().all(|input| !replaced.contains(input));
		if inputs_kept && let Some(pooled) = taken {
			self.update_in_place(compiled, documents, node, key, pooled, pool)?;
			return Ok(false);
		}

		let instance = pool.insert(key, self.instance(compiled, documents, node)?);
		self.replace_instance(node, instance, released_key);
		Ok(true)
	}

	fn replace_instance(&mut self, node: IrNodeId, instance: SharedObservedNode, released_key: Option<InstanceKey>) {
		let built = self.next_built();
		let Some(entry) = self.entries.get_mut(&node) else { return };

		let previous = std::mem::replace(&mut entry.instance, instance);
		self.released.push(Released {
			built: entry.built,
			key: released_key,
			instance: previous,
		});
		entry.built = built;
	}

	fn detach(&mut self, nodes: impl IntoIterator<Item = IrNodeId>) {
		for node in nodes {
			let Some(entry) = self.entries.remove(&node) else { continue };
			self.record_removed(node);

			self.unindex_key(entry.key, node);
			self.released.push(Released {
				built: entry.built,
				key: None,
				instance: entry.instance,
			});
		}
	}

	fn record_removed(&mut self, node: IrNodeId) {
		if let RemovedNodes::Nodes(removed) = &mut self.removed {
			removed.push(node);
		}
	}

	fn build_missing(&mut self, root: IrNodeId, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, pool: &mut InstancePool) -> Result<(), BuildError> {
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

			let key = instance_key(compiled, documents, node, |input| self.key(input))?;
			let instance = self.pooled_instance(key, compiled, documents, node, pool)?;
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
					instance,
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
				instance: entry.instance,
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

	fn pooled_instance(&self, key: InstanceKey, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId, pool: &mut InstancePool) -> Result<SharedObservedNode, BuildError> {
		if let Some(instance) = pool.acquire(key) {
			return Ok(instance);
		}
		Ok(pool.insert(key, self.instance(compiled, documents, node)?))
	}

	fn update_in_place(
		&self,
		compiled: &CompiledGraph,
		documents: &impl DocumentSnapshots,
		node: IrNodeId,
		key: InstanceKey,
		pooled: PooledInstance,
		pool: &mut InstancePool,
	) -> Result<(), BuildError> {
		let value = match compiled.node(node).kind {
			IrNodeKind::Parameter(parameter) => Some(parameter_value(compiled, documents, node, parameter)?.clone()),
			_ => None,
		};
		let pooled = pool.put(key, pooled);

		match (value, &pooled.value) {
			(Some(value), Some(lock)) => *lock.write().unwrap_or_else(PoisonError::into_inner) = value,
			_ => {
				if let Some(entry) = self.entries.get(&node) {
					entry.instance.node().reset();
				}
			}
		}
		Ok(())
	}

	fn unindex_key(&mut self, key: InstanceKey, node: IrNodeId) {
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

	fn drop_released(&mut self) -> Vec<InstanceKey> {
		self.released.sort_unstable_by_key(|released| released.built);
		let mut keys = Vec::with_capacity(self.released.len());
		while let Some(Released { key, instance, .. }) = self.released.pop() {
			drop(instance);
			keys.extend(key);
		}
		keys
	}

	pub fn evaluate<Input: 'static + WasmNotSend>(&self, output: IrNodeId, input: &Input) -> Result<Poll<Any>, ExecutionError> {
		Ok(self.built(output)?.eval(input))
	}

	pub fn evaluate_unrecorded(&self, node: IrNodeId, context: &Context<'static>) -> Result<Poll<Any>, ExecutionError> {
		Ok(self.built(node)?.eval_unrecorded(context))
	}

	pub fn last_context(&self, node: IrNodeId) -> Result<Option<Context<'static>>, ExecutionError> {
		Ok(self.built(node)?.last_context())
	}

	fn built(&self, node: IrNodeId) -> Result<&ObservedNode, ExecutionError> {
		self.entries.get(&node).map(|entry| &*entry.instance).ok_or(ExecutionError::NotBuilt(node))
	}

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
		self.sources.values()
	}

	fn instance(&self, compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId) -> Result<Built, BuildError> {
		let instance = match compiled.node(node).kind {
			IrNodeKind::Proto { implementation, .. } => {
				let constructor = self.constructors.get(implementation.0 as usize).ok_or(BuildError::MissingConstructor(node))?;
				let inputs = compiled
					.inputs(node)
					.iter()
					.map(|input| Ok(Arc::clone(&self.entries.get(input).ok_or(BuildError::MissingInput(*input))?.instance) as SharedNodeContainer))
					.collect::<Result<_, BuildError>>()?;
				ObservedNode::new(constructor(inputs))
			}
			IrNodeKind::Parameter(parameter) => {
				let value = Arc::new(RwLock::new(parameter_value(compiled, documents, node, parameter)?.clone()));
				let instance = ObservedNode::new(Box::new(ParameterNode(Arc::clone(&value))));
				return Ok(Built { instance, value: Some(value) });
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
		Ok(Built { instance, value: None })
	}

	fn clear(&mut self) {
		self.released.extend(self.entries.drain().map(|(_, entry)| Released {
			built: entry.built,
			key: Some(entry.key),
			instance: entry.instance,
		}));
		self.exports.clear();
		self.parameters.clear();
		self.seen_values.clear();
		self.nodes_by_key.clear();
		self.sources.clear();
		self.removed = RemovedNodes::All;
	}
}

fn instance_key(compiled: &CompiledGraph, documents: &impl DocumentSnapshots, node: IrNodeId, key_of: impl Fn(IrNodeId) -> Option<InstanceKey>) -> Result<InstanceKey, BuildError> {
	let ir_node = compiled.node(node);
	if let IrNodeKind::Parameter(parameter) = ir_node.kind {
		let value = parameter_value(compiled, documents, node, parameter)?;
		return Ok(InstanceKey(ContentHash::of(&("Parameter", ir_node.ty, value.hash_code())).0[0]));
	}
	key_from_inputs(compiled, node, key_of)
}

fn key_from_inputs(compiled: &CompiledGraph, node: IrNodeId, key_of: impl Fn(IrNodeId) -> Option<InstanceKey>) -> Result<InstanceKey, BuildError> {
	let mut hasher = ContentHasher::default();
	let ir_node = compiled.node(node);
	match ir_node.kind {
		IrNodeKind::Proto { implementation, .. } => ("Proto", implementation, ir_node.ty).hash(&mut hasher),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => compiled.content_hash(node).hash(&mut hasher),
	}
	for &input in compiled.inputs(node) {
		key_of(input).ok_or(BuildError::MissingInput(input))?.hash(&mut hasher);
	}
	Ok(InstanceKey(hasher.finish_content().0[0]))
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

fn reflected_source(compiled: &CompiledGraph, node: IrNodeId) -> Option<SourceId> {
	let IrNodeKind::Reflection(reflection) = compiled.node(node).kind else { return None };
	let reflected = compiled.reflection(reflection);
	if reflected.reflection != Reflection::SourceId {
		return None;
	}

	let path = compiled.visible_path(reflected.instance, reflected.node)?;
	Some(reflected_source_id(&path, reflected.adapted_input))
}

impl Drop for Executor {
	fn drop(&mut self) {
		self.clear();
		self.drop_released();
	}
}

fn memo_value(payload: &Arc<dyn std::any::Any + Send + Sync>, node: IrNodeId) -> Result<&MemoHash<TaggedValue>, BuildError> {
	payload.downcast_ref::<MemoHash<TaggedValue>>().ok_or(BuildError::UnsupportedValue(node))
}

fn upcast(value: MemoHash<TaggedValue>) -> SharedObservedNode {
	ObservedNode::new(Box::new(UpcastNode::new(value)))
}
