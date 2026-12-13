use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::{
	Attributes, CrdtError, Delta, ExportSlot, History, HotOp, HotOpId, HotSequence, Implementation, InputSlot, LamportClock, MAX_EXPORT_SLOTS, MAX_INPUT_SLOTS, Network, NetworkId, Node, NodeId,
	NodeInput, PeerId, PeerRegistration, Prior, Registry, RegistryDelta, ResourceEntry, ResourceId, RetiredMarks, Rev, SourceValue, TimeStamp, Tombstone, Touched, UserId, VariableEntry,
	VariablePaletteEntry,
};

#[derive(Clone, Debug)]
pub struct Document {
	/// Working registry: retired state with the current hot ops applied on top. This is what live
	/// reads and `registry()` observe.
	pub(crate) working_registry: Registry,
	/// Live broadcast stream, applied to the `working_registry` on receive, GC'd at retirement.
	/// Persisted for crash recovery so in-flight unretired work survives editor restarts.
	pub(crate) hot_log: Vec<HotOp>,
	/// The stamps of the hot log's ops, so a re-announced op is recognised without a scan.
	pub(crate) hot_timestamps: HashSet<TimeStamp>,
	/// Which hot ops are retired or taken back, so a late copy is dropped.
	pub(crate) retired: RetiredMarks,
	/// The registry as of the last retirement, with no un-retired hot ops applied. Retirement computes
	/// each delta's `reverse` against this (so LWW reverses capture the true pre-op value, not the
	/// hot-polluted working state) and advances it. It equals the working registry whenever the hot log is
	/// empty.
	pub(crate) retired_snapshot: Registry,
	/// User's cursor in their local history chain. `None` on an empty document (no commits yet).
	pub(crate) head: Option<Rev>,
	/// Retired delta DAG in topological (append) order. See [`History`](crate::History).
	pub(crate) history: History,
	/// Revs undone past (most-recent last), so `redo` can re-apply them. Local-view state the DAG can't
	/// recover (a parent may have several children). A new edit while non-empty clears it.
	pub(crate) redo_stack: Vec<Rev>,
	pub(crate) clock: LamportClock,
	pub(crate) peer: PeerId,
	pub(crate) user: UserId,
	/// The latest retired commit a peer holds: commits after it undo silently, commits up to it stay.
	pub(crate) last_broadcast_rev: Option<Rev>,
	/// Shared-monotonic counter feeding `next_node_id`. Bumped on every mint regardless of which
	/// peer is calling; collision avoidance comes from hashing `(self.peer, counter)`, so two peers
	/// reading the same counter still produce distinct IDs.
	pub(crate) next_node_counter: u64,
	/// Counts this peer's own hot ops, so each carries its position in a gap-free run. See [`HotOp::sequence`].
	pub(crate) last_hot_sequence: HotSequence,
}

impl Document {
	pub(crate) fn empty(peer: PeerId, user: UserId) -> Self {
		Self {
			working_registry: Registry::default(),
			retired_snapshot: Registry::default(),
			history: History::new(),
			hot_log: Vec::new(),
			hot_timestamps: HashSet::new(),
			retired: RetiredMarks::default(),
			head: None,
			redo_stack: Vec::new(),
			clock: LamportClock::new(peer),
			peer,
			user,
			last_broadcast_rev: None,
			next_node_counter: 0,
			last_hot_sequence: HotSequence::NONE,
		}
	}

	/// Mint a fresh `NodeId` scoped to this document's peer. The 64-bit ID is `blake3(peer, counter)`
	/// truncated; the counter is shared across peers and persisted with the document.
	pub fn next_node_id(&mut self) -> NodeId {
		self.next_node_counter += 1;
		let mut hasher = blake3::Hasher::new();
		postcard::to_io(&(self.peer, self.next_node_counter), &mut hasher).expect("(PeerId, counter) must serialize");
		let digest = hasher.finalize();
		let mut truncated = [0u8; 8];
		truncated.copy_from_slice(&digest.as_bytes()[..8]);
		NodeId(u64::from_le_bytes(truncated))
	}

	/// Undo `delta` by putting back what it overwrote: in the snapshot, and in the working registry when nothing is hot.
	pub(crate) fn revert_delta(&mut self, delta: &Delta) {
		crate::prior::restore(&mut self.retired_snapshot, &delta.reverse);
		if self.hot_log.is_empty() {
			crate::prior::restore(&mut self.working_registry, &delta.reverse);
		}
	}

	/// Stage a local op onto the working registry and the hot log, skipping the retired check so local work is never dropped.
	pub(crate) fn stage_hot_op(&mut self, hot_op: HotOp, mode: ApplyMode) -> Result<(), CrdtError> {
		self.apply_op_with(RegistryTarget::Working, hot_op.op.clone(), hot_op.timestamp, mode)?;
		self.hot_timestamps.insert(hot_op.timestamp);
		self.hot_log.push(hot_op);
		Ok(())
	}

	/// Replay a persisted or received hot op. One already retired or held changes nothing.
	pub fn replay_hot_op(&mut self, hot_op: HotOp) -> Result<(), CrdtError> {
		// Seeing an op is enough to know what it implies, whether or not it applies: its stamp, and for one of our own a
		// spent sequence, should the persisted counter lag.
		self.clock.observe(hot_op.timestamp);
		if hot_op.timestamp.peer == self.peer {
			self.last_hot_sequence = self.last_hot_sequence.max(hot_op.sequence);
		}
		if self.retired.covers(hot_op.id()) {
			return Ok(());
		}
		if self.hot_timestamps.contains(&hot_op.timestamp) {
			return Ok(());
		}

		self.apply_op_idempotent(hot_op.op.clone(), hot_op.timestamp)?;
		self.hot_timestamps.insert(hot_op.timestamp);
		self.hot_log.push(hot_op);
		Ok(())
	}

	/// Mark hot ops retired, dropping any the hot log holds. Returns what the dropped ops named.
	pub(crate) fn mark_retired(&mut self, retired: impl IntoIterator<Item = HotOpId>) -> Touched {
		self.retired.extend(retired);
		self.drop_retired_hot_ops()
	}

	/// Take on a peer's marks as well as this peer's. Returns what the dropped ops named.
	pub(crate) fn absorb_retired_marks(&mut self, remote: &RetiredMarks) -> Touched {
		self.retired.absorb(remote);
		self.drop_retired_hot_ops()
	}

	/// Take back hot ops for good, re-deriving the working registry without them. Returns what they named and the ops.
	pub(crate) fn retract_hot_ops(&mut self, ids: &[HotOpId]) -> (Touched, Vec<HotOp>) {
		self.retired.take_back(ids);
		self.forget_hot_ops(ids)
	}

	/// Drop hot ops from this copy alone, as though they had yet to arrive. Returns what they named and the ops.
	pub(crate) fn forget_hot_ops(&mut self, ids: &[HotOpId]) -> (Touched, Vec<HotOp>) {
		let wanted: HashSet<HotOpId> = ids.iter().copied().collect();
		let taken: Vec<HotOp> = self.hot_log.extract_if(.., |hot_op| wanted.contains(&hot_op.id())).collect();

		let mut touched = Touched::default();
		for hot_op in &taken {
			touched.record(&hot_op.op);
			self.hot_timestamps.remove(&hot_op.timestamp);
		}
		if !taken.is_empty() {
			self.rebuild_working();
		}
		(touched, taken)
	}

	/// Bring the stamp index back in line after the hot log was filtered as a whole.
	pub(crate) fn resync_hot_timestamps(&mut self) {
		self.hot_timestamps = self.hot_log.iter().map(|hot_op| hot_op.timestamp).collect();
	}

	/// Re-derive working as the snapshot plus every hot op, for a change that cannot apply in place. O(registry), so rare.
	pub(crate) fn rebuild_working(&mut self) {
		self.working_registry = self.retired_snapshot.clone();
		for hot_op in std::mem::take(&mut self.hot_log) {
			// No op fails on a referent, and one failing otherwise must not be lost.
			let _ = self.apply_op_idempotent(hot_op.op.clone(), hot_op.timestamp);
			self.hot_log.push(hot_op);
		}
	}

	/// Drop retired hot ops and re-derive working without them: their effect returns with their deltas.
	fn drop_retired_hot_ops(&mut self) -> Touched {
		let retired = &self.retired;
		let mut touched = Touched::default();
		let mut dropped = false;
		for hot_op in self.hot_log.extract_if(.., |hot_op| retired.covers(hot_op.id())) {
			touched.record(&hot_op.op);
			dropped = true;
		}
		if dropped {
			self.resync_hot_timestamps();
			self.rebuild_working();
		}
		touched
	}

	/// Apply a retired commit and record it in history.
	pub fn apply_delta(&mut self, delta: Delta) -> Result<(), CrdtError> {
		for parent in delta.all_parents() {
			if !self.history.contains(parent) {
				return Err(CrdtError::NotFoundInHistory(parent));
			}
		}
		self.apply_op_idempotent(delta.kind.clone(), delta.timestamp)?;
		self.history.push(delta);
		Ok(())
	}

	/// The registry an apply reads and writes, resolved from the explicit [`RegistryTarget`].
	fn registry_mut(&mut self, target: RegistryTarget) -> &mut Registry {
		match target {
			RegistryTarget::Working => &mut self.working_registry,
			RegistryTarget::Retired => &mut self.retired_snapshot,
		}
	}

	pub(crate) fn registry_ref(&self, target: RegistryTarget) -> &Registry {
		match target {
			RegistryTarget::Working => &self.working_registry,
			RegistryTarget::Retired => &self.retired_snapshot,
		}
	}

	/// A fresh local edit against the working registry; see [`ApplyMode::Strict`].
	#[cfg(test)]
	pub(crate) fn apply_op(&mut self, op: RegistryDelta, timestamp: TimeStamp) -> Result<(), CrdtError> {
		self.apply_op_with(RegistryTarget::Working, op, timestamp, ApplyMode::Strict)
	}

	/// An op from a peer or from persisted state, against the working registry.
	pub(crate) fn apply_op_idempotent(&mut self, op: RegistryDelta, timestamp: TimeStamp) -> Result<(), CrdtError> {
		self.apply_op_with(RegistryTarget::Working, op, timestamp, ApplyMode::Idempotent)
	}

	/// A retired op from a peer, against both the retired and the working registry.
	pub(crate) fn apply_retired_op_idempotent(&mut self, op: RegistryDelta, timestamp: TimeStamp) -> Result<(), CrdtError> {
		self.apply_op_with(RegistryTarget::Retired, op.clone(), timestamp, ApplyMode::Idempotent)?;
		self.apply_op_idempotent(op, timestamp)
	}

	/// Applies one op. Every field, existence included, is last-writer-wins on a timestamp, so ops fold alike in any order:
	/// an addition writes every field, a removal keeps the content as a tombstone, a newer write or reference revives an
	/// older removal, and a write to an entity never seen lands on a placeholder until its addition arrives.
	pub(crate) fn apply_op_with(&mut self, target: RegistryTarget, op: RegistryDelta, timestamp: TimeStamp, mode: ApplyMode) -> Result<(), CrdtError> {
		// Advance the local clock past every observed op, including ones that subsequently no-op or
		// error. Observation is about causality knowledge, not about whether the op took effect.
		self.clock.observe(timestamp);

		let strict = mode == ApplyMode::Strict;

		let registry = self.registry_mut(target);
		match op {
			RegistryDelta::AddNode { id, node } => {
				if strict && registry.node_instances.contains_key(&id) {
					return Err(CrdtError::NodeAlreadyExists(id));
				}
				write_network(registry, node.network, timestamp, mode, |_| Ok(()))?;
				add_entity(&mut registry.node_instances, &mut registry.removed_nodes, id, node, timestamp);
			}
			RegistryDelta::RemoveNode { id, snapshot } => {
				remove_entity(&mut registry.node_instances, &mut registry.removed_nodes, id, snapshot, timestamp);
			}
			RegistryDelta::SetNodeInputs { id, mut inputs } => {
				inputs.iter_mut().for_each(|slot| stamp_listed_slot(slot, timestamp));
				let referenced: Vec<NodeId> = inputs
					.iter()
					.filter_map(|slot| match slot.input {
						NodeInput::Node { id, .. } => Some(id),
						_ => None,
					})
					.collect();
				ensure_seen(registry, &referenced, mode)?;
				write_node(registry, id, timestamp, mode, |node| {
					merge_inputs(node, inputs, timestamp);
					Ok(())
				})?;
				for referenced in referenced {
					write_node(registry, referenced, timestamp, mode, |_| Ok(()))?;
				}
			}
			RegistryDelta::ChangeNodeInput { id, index, new_input } => {
				let referenced = match new_input {
					NodeInput::Node { id, .. } => Some(id),
					_ => None,
				};
				ensure_seen(registry, referenced.as_slice(), mode)?;
				write_node(registry, id, timestamp, mode, |node| {
					let Some(input) = slot_for_write(node, index as usize, timestamp, mode)? else { return Ok(()) };
					if timestamp > input.timestamp {
						input.input = new_input;
						input.timestamp = timestamp;
					}
					Ok(())
				})?;
				if let Some(referenced) = referenced {
					write_node(registry, referenced, timestamp, mode, |_| Ok(()))?;
				}
			}
			RegistryDelta::SetNodeImplementation { id, implementation } => {
				ensure_seen(registry, &[id], mode)?;
				if let Implementation::Network(network) = implementation {
					write_network(registry, network, timestamp, mode, |_| Ok(()))?;
				}
				write_node(registry, id, timestamp, mode, |node| {
					if timestamp > node.implementation_timestamp {
						node.implementation = implementation;
						node.implementation_timestamp = timestamp;
					}
					Ok(())
				})?;
			}
			RegistryDelta::ChangeNodeAttribute { id, delta } => {
				write_node(registry, id, timestamp, mode, |node| {
					node.attributes.apply_delta(delta, timestamp);
					Ok(())
				})?;
			}
			RegistryDelta::ChangeNodeInputAttribute { id, index, delta } => {
				write_node(registry, id, timestamp, mode, |node| {
					let Some(input) = slot_for_write(node, index as usize, timestamp, mode)? else { return Ok(()) };
					input.attributes.apply_delta(delta, timestamp);
					Ok(())
				})?;
			}
			RegistryDelta::SetNetworkExport { id, index, export } => {
				let referenced = match export {
					Some(NodeInput::Node { id, .. }) => Some(id),
					_ => None,
				};
				ensure_seen(registry, referenced.as_slice(), mode)?;
				write_network(registry, id, timestamp, mode, |net| {
					let slot_idx = index as usize;
					if slot_idx >= net.exports.len() {
						if slot_idx >= MAX_EXPORT_SLOTS {
							return Err(CrdtError::ExportSlotOutOfBounds(index));
						}
						// Past the end of a newer list the slot is gone, as with input slots.
						if timestamp <= net.exports_timestamp {
							return Ok(());
						}
						let shape = net.exports_timestamp;
						net.exports.resize_with(slot_idx + 1, || ExportSlot { target: None, timestamp: shape });
					}

					let existing = &mut net.exports[slot_idx];
					if timestamp > existing.timestamp {
						existing.target = export;
						existing.timestamp = timestamp;
					}
					Ok(())
				})?;
				if let Some(referenced) = referenced {
					write_node(registry, referenced, timestamp, mode, |_| Ok(()))?;
				}
			}
			RegistryDelta::AddNetwork { id, network } => {
				if strict && registry.networks.contains_key(&id) {
					return Err(CrdtError::NetworkAlreadyExists(id));
				}
				add_entity(&mut registry.networks, &mut registry.removed_networks, id, network, timestamp);
			}
			RegistryDelta::RemoveNetwork { id, snapshot } => {
				remove_entity(&mut registry.networks, &mut registry.removed_networks, id, snapshot, timestamp);
			}
			RegistryDelta::ChangeNetworkAttribute { id, delta } => {
				write_network(registry, id, timestamp, mode, |net| {
					net.attributes.apply_delta(delta, timestamp);
					Ok(())
				})?;
			}
			RegistryDelta::SetResourceHash { id, hash } => {
				upsert_resource(registry, id, timestamp, |entry| {
					if timestamp > entry.hash_timestamp {
						entry.hash = hash;
						entry.hash_timestamp = timestamp;
					}
				});
			}
			RegistryDelta::AddSource { id, key, source } => {
				upsert_resource(registry, id, timestamp, |entry| {
					let value = SourceValue { source, timestamp, deleted: false };
					entry.set_source(key, value);
				});
			}
			RegistryDelta::RemoveSource { id, key } => {
				// An upsert, so a removal for an entry never seen leaves a tombstone its addition loses to.
				upsert_resource(registry, id, timestamp, |entry| {
					entry.remove_source(&key, timestamp);
				});
			}
			RegistryDelta::AddResource { id, entry } => {
				add_entity(&mut registry.resources, &mut registry.removed_resources, id, entry, timestamp);
			}
			RegistryDelta::RemoveResource { id, snapshot } => {
				remove_entity(&mut registry.resources, &mut registry.removed_resources, id, snapshot, timestamp);
			}
			RegistryDelta::AddVariable { id, entry } => add_entity(&mut registry.variables, &mut registry.removed_variables, id, entry, timestamp),
			RegistryDelta::SetVariableValue { id, value } => {
				let f = |entry: &mut VariableEntry| {
					if timestamp > entry.value_timestamp {
						entry.value = value;
						entry.value_timestamp = timestamp;
					}
					Ok(())
				};
				let missing = || CrdtError::VariableDoesNotExist(id);
				write_entity(&mut registry.variables, &mut registry.removed_variables, id, timestamp, mode, missing, f)?
			}
			RegistryDelta::ChangeVariableAttribute { id, delta } => {
				let f = |entry: &mut VariableEntry| {
					entry.attributes.apply_delta(delta, timestamp);
					Ok(())
				};
				let missing = || CrdtError::VariableDoesNotExist(id);
				write_entity(&mut registry.variables, &mut registry.removed_variables, id, timestamp, mode, missing, f)?
			}
			RegistryDelta::RemoveVariable { id, snapshot } => remove_entity(&mut registry.variables, &mut registry.removed_variables, id, snapshot, timestamp),
			RegistryDelta::AddVariablePalette { id, entry } => add_entity(&mut registry.variable_palettes, &mut registry.removed_variable_palettes, id, entry, timestamp),
			RegistryDelta::ChangeVariablePaletteAttribute { id, delta } => {
				let f = |entry: &mut VariablePaletteEntry| {
					entry.attributes.apply_delta(delta, timestamp);
					Ok(())
				};
				let missing = || CrdtError::VariablePaletteDoesNotExist(id);
				write_entity(&mut registry.variable_palettes, &mut registry.removed_variable_palettes, id, timestamp, mode, missing, f)?
			}
			RegistryDelta::RemoveVariablePalette { id, snapshot } => remove_entity(&mut registry.variable_palettes, &mut registry.removed_variable_palettes, id, snapshot, timestamp),
			RegistryDelta::RegisterPeer { peer, user } => {
				// The newest registration of a device wins, whatever order they land in.
				if registry.peer_users.get(&peer).is_none_or(|existing| timestamp > existing.timestamp) {
					registry.peer_users.insert(peer, PeerRegistration { user, timestamp });
				}
			}
			RegistryDelta::ChangeDocumentAttribute { delta } => {
				registry.attributes.apply_delta(delta, timestamp);
			}
			// Merge is a structural sync point only; it mutates no registry state.
			RegistryDelta::Merge { .. } | RegistryDelta::Meta | RegistryDelta::Other(_) => {}
		}
		Ok(())
	}
}

/// Apply `op` at `timestamp` the way replaying a retired delta does, returning what it overwrote for the delta's `reverse`.
/// For building history outside a [`Session`](crate::Session), such as a migration's history rewrite.
pub fn apply_retired_op(registry: &mut Registry, op: RegistryDelta, timestamp: TimeStamp) -> Result<Vec<Prior>, CrdtError> {
	let reverse = crate::prior::capture(registry, &op);

	let mut scratch = Document::empty(timestamp.peer, UserId::default());
	scratch.working_registry = std::mem::take(registry);
	let result = scratch.apply_op_with(RegistryTarget::Working, op, timestamp, ApplyMode::Idempotent);
	*registry = scratch.working_registry;

	result.map(|()| reverse)
}

/// An entity whose existence and every field are last-writer-wins on a timestamp.
pub(crate) trait Entity: Sized {
	/// The newest stamp of an addition or a write: the latest evidence the entity exists.
	fn presence(&self) -> TimeStamp;
	fn set_presence(&mut self, timestamp: TimeStamp);
	/// Stamps every field at `timestamp`, the way an addition writes all of them.
	fn stamp_all(&mut self, timestamp: TimeStamp);
	/// Folds `other` in, keeping whichever value of each field is newer.
	fn merge(&mut self, other: Self);
	/// Content for writes to land on before the addition, every field at the origin so the addition's win.
	fn placeholder() -> Self;
}

impl Entity for Node {
	fn presence(&self) -> TimeStamp {
		self.presence
	}
	fn set_presence(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
	}
	fn placeholder() -> Self {
		Node::new(crate::ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(0)), 0)
	}
	fn stamp_all(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
		self.network_timestamp = timestamp;
		self.inputs_timestamp = timestamp;
		self.implementation_timestamp = timestamp;
		self.inputs.iter_mut().for_each(|slot| stamp_slot(slot, timestamp));
		self.attributes.stamp(timestamp);
	}
	fn merge(&mut self, other: Self) {
		if other.network_timestamp > self.network_timestamp {
			self.network = other.network;
			self.network_timestamp = other.network_timestamp;
		}
		if other.implementation_timestamp > self.implementation_timestamp {
			self.implementation = other.implementation;
			self.implementation_timestamp = other.implementation_timestamp;
		}
		merge_inputs(self, other.inputs, other.inputs_timestamp);
		self.attributes.merge(other.attributes);
		self.presence = self.presence.max(other.presence);
	}
}

impl Entity for Network {
	fn presence(&self) -> TimeStamp {
		self.presence
	}
	fn set_presence(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
	}
	fn placeholder() -> Self {
		Network::default()
	}
	fn stamp_all(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
		self.exports_timestamp = timestamp;
		self.exports.iter_mut().for_each(|slot| slot.timestamp = timestamp);
		self.attributes.stamp(timestamp);
	}
	fn merge(&mut self, other: Self) {
		// As `merge_inputs`: the newer list decides the slot count, and a slot written after that shape survives past it.
		let (mut newer, shape, older) = if other.exports_timestamp > self.exports_timestamp {
			(other.exports, other.exports_timestamp, std::mem::take(&mut self.exports))
		} else {
			(std::mem::take(&mut self.exports), self.exports_timestamp, other.exports)
		};
		for (index, incoming) in older.into_iter().enumerate() {
			if index >= newer.len() {
				if incoming.timestamp <= shape {
					continue;
				}
				newer.resize_with(index + 1, || ExportSlot { target: None, timestamp: shape });
			}
			if incoming.timestamp > newer[index].timestamp {
				newer[index] = incoming;
			}
		}
		self.exports = newer;
		self.exports_timestamp = shape;
		self.attributes.merge(other.attributes);
		self.presence = self.presence.max(other.presence);
	}
}

impl Entity for ResourceEntry {
	fn presence(&self) -> TimeStamp {
		self.presence
	}
	fn set_presence(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
	}
	fn placeholder() -> Self {
		ResourceEntry::default()
	}
	fn stamp_all(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
		self.hash_timestamp = timestamp;
		self.stamp_sources(timestamp);
	}
	fn merge(&mut self, other: Self) {
		if other.hash_timestamp > self.hash_timestamp {
			self.hash = other.hash;
			self.hash_timestamp = other.hash_timestamp;
		}
		self.merge_sources(other.sources, other.sources_timestamp);
		self.presence = self.presence.max(other.presence);
	}
}

impl Entity for VariableEntry {
	fn presence(&self) -> TimeStamp {
		self.presence
	}
	fn set_presence(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
	}
	fn placeholder() -> Self {
		Self::default()
	}
	fn stamp_all(&mut self, timestamp: TimeStamp) {
		self.presence = timestamp;
		self.value_timestamp = timestamp;
		self.attributes.stamp(timestamp);
	}
	fn merge(&mut self, other: Self) {
		if other.value_timestamp > self.value_timestamp {
			self.value = other.value;
			self.value_timestamp = other.value_timestamp;
		}
		self.attributes.merge(other.attributes);
		self.presence = self.presence.max(other.presence);
	}
}

impl Entity for VariablePaletteEntry {
	fn presence(&self) -> TimeStamp {
		self.attributes.floor
	}
	fn set_presence(&mut self, timestamp: TimeStamp) {
		self.attributes.floor = timestamp;
	}
	fn placeholder() -> Self {
		Self::default()
	}
	fn stamp_all(&mut self, timestamp: TimeStamp) {
		self.attributes.stamp(timestamp);
	}
	fn merge(&mut self, other: Self) {
		self.attributes.merge(other.attributes);
	}
}

fn stamp_slot(slot: &mut InputSlot, timestamp: TimeStamp) {
	slot.timestamp = timestamp;
	slot.attributes.stamp(timestamp);
}

/// Stamps a slot of a written input list. Attributes carried over with their own stamps keep them, and a floor carried
/// with them, so they only win where they already did; what arrives unstamped is written at `timestamp`.
fn stamp_listed_slot(slot: &mut InputSlot, timestamp: TimeStamp) {
	slot.timestamp = timestamp;
	slot.attributes.stamp_unstamped(timestamp);
}

/// Folds an input list stamped `timestamp` into the node's: the newer list decides the slot count, a slot written after that
/// shape survives past it, and a slot both hold keeps its newer value, so list and slot writes land alike in any order.
fn merge_inputs(node: &mut Node, other: Vec<InputSlot>, timestamp: TimeStamp) {
	let (mut newer, shape, older) = if timestamp > node.inputs_timestamp {
		(other, timestamp, std::mem::take(&mut node.inputs))
	} else {
		(std::mem::take(&mut node.inputs), node.inputs_timestamp, other)
	};
	// A slot the older list lacks was absent as of that list's shape, as a write past its end would find it.
	let older_shape = if shape == timestamp { node.inputs_timestamp } else { timestamp };
	for slot in newer.iter_mut().skip(older.len()) {
		slot.attributes.merge(Attributes::empty_at(older_shape));
	}
	for (index, incoming) in older.into_iter().enumerate() {
		if index >= newer.len() {
			if slot_newest(&incoming) <= shape {
				continue;
			}
			newer.resize_with(index + 1, || InputSlot::unset(shape));
		}
		let slot = &mut newer[index];
		if incoming.timestamp > slot.timestamp {
			slot.input = incoming.input;
			slot.timestamp = incoming.timestamp;
		}
		slot.attributes.merge(incoming.attributes);
	}
	node.inputs = newer;
	node.inputs_timestamp = shape;
}

/// The newest write the slot carries, its attributes included.
fn slot_newest(slot: &InputSlot) -> TimeStamp {
	slot.timestamp.max(slot.attributes.newest())
}

/// The slot at `index` for a write at `timestamp`; past the end it exists only if the write is newer than the list's shape.
fn slot_for_write(node: &mut Node, index: usize, timestamp: TimeStamp, mode: ApplyMode) -> Result<Option<&mut InputSlot>, CrdtError> {
	if index >= node.inputs.len() {
		if index >= MAX_INPUT_SLOTS || mode == ApplyMode::Strict {
			return Err(CrdtError::InputIndexOutOfBounds(index));
		}
		if timestamp <= node.inputs_timestamp {
			return Ok(None);
		}
		let shape = node.inputs_timestamp;
		node.inputs.resize_with(index + 1, || InputSlot::unset(shape));
	}
	Ok(node.inputs.get_mut(index))
}

/// The entity's content wherever it sits: live, or held by its tombstone.
fn content_mut<'a, K: Hash + Eq + Copy, T>(live: &'a mut HashMap<K, T>, dead: &'a mut HashMap<K, Tombstone<T>>, id: K) -> Option<&'a mut T> {
	live.get_mut(&id).or_else(|| dead.get_mut(&id).map(|mark| &mut mark.content))
}

/// Revives a removed entity whose presence has grown past its removal. A placeholder stays dead.
fn revive_if_newer<K: Hash + Eq + Copy, T: Entity>(live: &mut HashMap<K, T>, dead: &mut HashMap<K, Tombstone<T>>, id: K) {
	if dead.get(&id).is_some_and(|mark| !mark.placeholder && mark.content.presence() > mark.timestamp) {
		let mark = dead.remove(&id).expect("checked above");
		live.insert(id, mark.content);
	}
}

/// Folds an addition's or removal's content into what is held under `id`. It proves the entity was added, so a placeholder
/// holding it stops being one.
fn merge_entity<K: Hash + Eq + Copy, T: Entity>(live: &mut HashMap<K, T>, dead: &mut HashMap<K, Tombstone<T>>, id: K, content: T) {
	if let Some(mark) = dead.get_mut(&id).filter(|mark| mark.placeholder) {
		// The placeholder holds only early writes: they land on the real content as if the addition came first.
		let early = std::mem::replace(&mut mark.content, content);
		mark.content.merge(early);
		mark.placeholder = false;
	} else if let Some(existing) = content_mut(live, dead, id) {
		existing.merge(content);
	} else {
		live.insert(id, content);
	}
	revive_if_newer(live, dead, id);
}

/// An addition at `timestamp`: every field written at `timestamp`, live unless a newer removal holds it dead.
fn add_entity<K: Hash + Eq + Copy, T: Entity>(live: &mut HashMap<K, T>, dead: &mut HashMap<K, Tombstone<T>>, id: K, mut content: T, timestamp: TimeStamp) {
	content.stamp_all(timestamp);
	merge_entity(live, dead, id, content);
}

/// A removal at `timestamp`: dead unless a newer addition or write holds it live. The snapshot folds in first, so a removal of an
/// entity never seen still lands.
fn remove_entity<K: Hash + Eq + Copy, T: Entity>(live: &mut HashMap<K, T>, dead: &mut HashMap<K, Tombstone<T>>, id: K, snapshot: T, timestamp: TimeStamp) {
	merge_entity(live, dead, id, snapshot);
	if let Some(mark) = dead.get_mut(&id) {
		mark.timestamp = mark.timestamp.max(timestamp);
	} else if live.get(&id).is_some_and(|content| timestamp > content.presence()) {
		let content = live.remove(&id).expect("checked above");
		dead.insert(
			id,
			Tombstone {
				content,
				timestamp,
				placeholder: false,
			},
		);
	}
}

/// A write at `timestamp` to the entity under `id`, wherever its content sits: it revives an older removal, and lands on a
/// placeholder for an entity never seen. A fresh local edit on one gets `missing()` instead.
fn write_entity<K: Hash + Eq + Copy, T: Entity>(
	live: &mut HashMap<K, T>,
	dead: &mut HashMap<K, Tombstone<T>>,
	id: K,
	timestamp: TimeStamp,
	mode: ApplyMode,
	missing: impl FnOnce() -> CrdtError,
	f: impl FnOnce(&mut T) -> Result<(), CrdtError>,
) -> Result<(), CrdtError> {
	let unseen = !live.contains_key(&id) && !dead.contains_key(&id);
	if unseen {
		if mode == ApplyMode::Strict {
			return Err(missing());
		}
		dead.insert(
			id,
			Tombstone {
				content: T::placeholder(),
				timestamp: TimeStamp::ORIGIN,
				placeholder: true,
			},
		);
	}
	let content = content_mut(live, dead, id).expect("held above");
	if let Err(error) = f(content) {
		// A rejected op changes nothing, so the placeholder made for it goes too.
		if unseen {
			dead.remove(&id);
		}
		return Err(error);
	}
	content.set_presence(content.presence().max(timestamp));
	revive_if_newer(live, dead, id);
	Ok(())
}

/// A fresh local edit cannot name a node never seen. Checked before an op's first write, so a refused op changes nothing.
fn ensure_seen(registry: &Registry, ids: &[NodeId], mode: ApplyMode) -> Result<(), CrdtError> {
	let unseen = |id: &&NodeId| !registry.node_instances.contains_key(id) && !registry.removed_nodes.contains_key(id);
	match ids.iter().find(unseen) {
		Some(&id) if mode == ApplyMode::Strict => Err(CrdtError::TargetNodeDoesNotExist(id)),
		_ => Ok(()),
	}
}

/// [`write_entity()`] to a node; with a no-op `f`, records a reference to it.
fn write_node(registry: &mut Registry, id: NodeId, timestamp: TimeStamp, mode: ApplyMode, f: impl FnOnce(&mut Node) -> Result<(), CrdtError>) -> Result<(), CrdtError> {
	write_entity(
		&mut registry.node_instances,
		&mut registry.removed_nodes,
		id,
		timestamp,
		mode,
		|| CrdtError::TargetNodeDoesNotExist(id),
		f,
	)
}

fn write_network(registry: &mut Registry, id: NetworkId, timestamp: TimeStamp, mode: ApplyMode, f: impl FnOnce(&mut Network) -> Result<(), CrdtError>) -> Result<(), CrdtError> {
	write_entity(&mut registry.networks, &mut registry.removed_networks, id, timestamp, mode, || CrdtError::NetworkDoesNotExist(id), f)
}

/// [`write_entity()`] for a resource, creating an entry never seen first, since single-field resource ops are upserts.
fn upsert_resource(registry: &mut Registry, id: ResourceId, timestamp: TimeStamp, f: impl FnOnce(&mut ResourceEntry)) {
	if !registry.resources.contains_key(&id) && !registry.removed_resources.contains_key(&id) {
		registry.resources.insert(
			id,
			ResourceEntry {
				presence: timestamp,
				..ResourceEntry::default()
			},
		);
	}
	let entry = content_mut(&mut registry.resources, &mut registry.removed_resources, id).expect("held above");
	f(entry);
	entry.set_presence(entry.presence().max(timestamp));
	revive_if_newer(&mut registry.resources, &mut registry.removed_resources, id);
}

/// Which of a [`Document`]'s two registries an apply targets: the working copy (retired state plus
/// live hot ops) or the retired snapshot (retired deltas only). Retirement targets the snapshot so
/// reverses capture pre-op values; the hot path and undo/redo target the working copy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegistryTarget {
	Working,
	Retired,
}

/// How [`Document::apply_op_with`] treats what it finds.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApplyMode {
	/// A fresh local edit: adding what exists or writing to what was never seen is an error.
	Strict,
	/// An op from a peer or from persisted state: every arm is a timestamp comparison.
	Idempotent,
}
