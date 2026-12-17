//! Every route to a mutable reference inside the two trees, gathered here so the whole mutable
//! surface can be read in one place.
//!
//! Two tiers of visibility carry the rule. `pub(super)` reaches only the rest of `store` and hands
//! out the raw trees, so an unrecorded write to the document cannot be spelled outside this module.
//! `pub(in super::super)` reaches the rest of the network interface, and hands out only state the
//! registry never holds: transient caches, and this peer's view state.

use super::*;

impl NodeNetworkInterface {
	// ===== Raw trees, reachable only from the store =====

	/// The root of the graph tree.
	fn document_network_mut(&mut self) -> &mut NodeNetwork {
		self.network.get_mut().network_mut()
	}

	/// The graph of the network at `location`, written only by the store's primitives.
	pub(super) fn network_graph_mut(&mut self, location: NetworkLocation) -> Option<&mut NodeNetwork> {
		self.document_network_mut().located_network_mut(location)
	}

	/// The persistent metadata of the network at `location`, or `None` for the document network, which no node implements.
	pub(super) fn subnetwork_metadata_mut(&mut self, location: NetworkLocation) -> Option<&mut NodeNetworkPersistentMetadata> {
		location?;
		Some(&mut self.network_metadata.get_mut().nested_metadata_mut(location)?.persistent_metadata)
	}

	/// The metadata tree at `network_path`.
	fn network_metadata_mut(&mut self, network_path: &[NodeId]) -> Option<&mut NodeNetworkMetadata> {
		let location = self.locate(network_path)?;
		self.network_metadata.get_mut().nested_metadata_mut(location)
	}

	// TODO: Eventually remove this document upgrade code, along with the migrations that call it
	/// Rewrites the whole graph in place, for a document arriving in an older shape than the current one.
	///
	/// Nothing is recorded: a migration produces the document the peer should have had rather than
	/// changing the one they have.
	pub(in super::super) fn migrate_graph(&mut self, migrate: impl FnOnce(&mut NodeNetwork)) {
		migrate(self.document_network_mut());
	}

	// TODO: Eventually remove this document upgrade code
	/// Rewrites the whole metadata tree in place against the graph, for a document arriving in an older shape. Unrecorded, like [`Self::migrate_graph`].
	pub(in super::super) fn migrate_metadata(&mut self, migrate: impl FnOnce(&mut NodeNetworkMetadata, &NodeNetwork)) {
		migrate(self.network_metadata.get_mut(), self.network.network());
	}

	/// Drops the definitions table entries no node reaches any more after a transaction, recording each removal.
	pub(crate) fn settle_definitions(&mut self) {
		let dropped = self.document_network_mut().retain_reachable_definitions();
		for id in dropped {
			self.network_metadata.get_mut().persistent_metadata.definitions.remove(&id);
			self.deltas.push(EditorDelta::Graph(RuntimeDelta::RemoveNetwork { id }));
		}
	}

	// ===== Recorded writes =====

	/// The persistent metadata of a network, or `None` if the network is missing.
	pub(crate) fn network_mut<'a>(&'a mut self, network_path: &'a [NodeId]) -> Option<NetworkMut<'a>> {
		let location = self.locate_for_write(network_path)?;
		self.network_mut_at(location)
	}

	/// Like [`Self::network_mut`] without forking, for the view state that catalog instances share.
	pub(crate) fn network_view_mut<'a>(&'a mut self, network_path: &'a [NodeId]) -> Option<NetworkMut<'a>> {
		let location = self.locate(network_path)?;
		self.network_mut_at(location)
	}

	/// The persistent metadata of the network at `location`.
	pub(crate) fn network_mut_at<'a>(&'a mut self, location: NetworkLocation) -> Option<NetworkMut<'a>> {
		let metadata = &mut self.network_metadata.get_mut().nested_metadata_mut(location)?.persistent_metadata;
		Some(NetworkMut::new(metadata, &mut self.deltas, location))
	}

	/// Both halves of a node, or `None` if either is missing or its network is read-only.
	pub(crate) fn node_mut<'a>(&'a mut self, locator: NodeLocator<'a>) -> Option<NodeMut<'a>> {
		self.document_node(&locator.node_id, locator.network_path)?;
		let location = self.locate_for_write(locator.network_path)?;
		self.node_mut_at(location, locator.node_id)
	}

	/// Like [`Self::node_mut`], but also forks the catalog entry the node names, which holds its interface.
	pub(crate) fn node_interface_mut<'a>(&'a mut self, locator: NodeLocator<'a>) -> Option<NodeMut<'a>> {
		let implementation = &self.document_node(&locator.node_id, locator.network_path)?.implementation;
		let names_catalog_entry = matches!(implementation, DocumentNodeImplementation::Definition(id) if catalog::is_protected(*id));
		let location = self.locate_for_write(locator.network_path)?;
		if names_catalog_entry {
			self.fork_definition(locator)?;
		}
		self.node_mut_at(location, locator.node_id)
	}

	/// Like [`Self::node_mut`] without forking, for load-time repairs only.
	pub(crate) fn node_mut_unforked<'a>(&'a mut self, locator: NodeLocator<'a>) -> Option<NodeMut<'a>> {
		let location = self.locate(locator.network_path)?;
		self.node_mut_at(location, locator.node_id)
	}

	/// Both halves of the node `node_id` in the network at `location`, or `None` if either is missing.
	pub(crate) fn node_mut_at<'a>(&'a mut self, location: NetworkLocation, node_id: NodeId) -> Option<NodeMut<'a>> {
		let node = self.network.get_mut().network_mut().located_network_mut(location)?.nodes.get_mut(&node_id)?;
		let instantiated = match node.implementation {
			DocumentNodeImplementation::Definition(id) => Some(id),
			_ => None,
		};
		let (metadata, definition_metadata) = self.network_metadata.get_mut().node_metadata_with_definition_mut(location, &node_id, instantiated)?;

		Some(NodeMut::new(node, &mut metadata.persistent_metadata, definition_metadata, &mut self.deltas, location, node_id))
	}

	pub(crate) fn variable_mut<'a>(&'a mut self, id: VariableId) -> Option<VariableMut<'a>> {
		self.transaction_modified();
		Some(VariableMut::new(id, self.variables.variables.get_mut(&id)?, &mut self.deltas))
	}

	pub(crate) fn variable_palette_mut<'a>(&'a mut self, id: PaletteId) -> Option<VariablePaletteMut<'a>> {
		self.transaction_modified();
		Some(VariablePaletteMut::new(id, self.variables.palettes.get_mut(&id)?, &mut self.deltas))
	}

	// ===== Unrecorded state, reachable from the whole network interface =====

	/// The transient caches of a network, which are not part of the document and so record nothing.
	pub(in super::super) fn network_transient_mut(&mut self, network_path: &[NodeId]) -> Option<&mut NodeNetworkTransientMetadata> {
		Some(&mut self.network_metadata_mut(network_path)?.transient_metadata)
	}

	/// The transient caches of one node.
	pub(in super::super) fn node_transient_mut(&mut self, node_id: &NodeId, network_path: &[NodeId]) -> Option<&mut DocumentNodeTransientMetadata> {
		let network_metadata = self.network_metadata_mut(network_path)?;
		Some(&mut network_metadata.persistent_metadata.node_metadata.get_mut(node_id)?.transient_metadata)
	}

	/// The selection undo and redo stacks. Per-peer state that is not recorded and does not reach storage.
	pub(in super::super) fn selection_history_mut(&mut self, network_path: &[NodeId]) -> Option<SelectionHistoryMut<'_>> {
		let persistent = &mut self.network_metadata_mut(network_path)?.persistent_metadata;
		Some(SelectionHistoryMut {
			undo: &mut persistent.selection_undo_history,
			redo: &mut persistent.selection_redo_history,
		})
	}

	/// Where the node graph is panned and zoomed to. This write is not recorded.
	pub(in super::super) fn navigation_mut(&mut self, network_path: &[NodeId]) -> Option<&mut NavigationMetadata> {
		Some(&mut self.network_metadata_mut(network_path)?.persistent_metadata.navigation_metadata)
	}

	/// Visits every network at every nesting level with its view state, for restoring what the peer was
	/// looking at onto an interface rebuilt from storage.
	pub(in super::super) fn for_each_network_view_state_mut(&mut self, mut visit: impl FnMut(&[NodeId], NetworkViewStateMut)) {
		let mut network_paths = Vec::new();
		self.for_each_network(&mut |network_path, _| network_paths.push(network_path.to_vec()));

		for network_path in network_paths {
			let Some(network_metadata) = self.network_metadata_mut(&network_path) else { continue };
			visit(&network_path, NetworkViewStateMut::of(&mut network_metadata.persistent_metadata));
		}
	}

	/// The view state of the network at `location`, which every instance of the network shares.
	pub(in super::super) fn located_view_state_mut(&mut self, location: NetworkLocation) -> Option<NetworkViewStateMut<'_>> {
		let network_metadata = self.network_metadata.get_mut().nested_metadata_mut(location)?;
		Some(NetworkViewStateMut::of(&mut network_metadata.persistent_metadata))
	}
}

impl<'a> NetworkViewStateMut<'a> {
	fn of(persistent: &'a mut NodeNetworkPersistentMetadata) -> Self {
		Self {
			navigation: &mut persistent.navigation_metadata,
			previewing: &mut persistent.previewing,
			selection: SelectionHistoryMut {
				undo: &mut persistent.selection_undo_history,
				redo: &mut persistent.selection_redo_history,
			},
			nodes: &persistent.node_metadata,
		}
	}
}

/// One network's per-peer view state: what a rebuild restores, and what the registry never records.
pub(crate) struct NetworkViewStateMut<'a> {
	pub(crate) navigation: &'a mut NavigationMetadata,
	pub(crate) previewing: &'a mut Previewing,
	pub(crate) selection: SelectionHistoryMut<'a>,
	/// The network's nodes, for a view field that may only name one that still exists.
	pub(crate) nodes: &'a HashMap<NodeId, DocumentNodeMetadata>,
}
