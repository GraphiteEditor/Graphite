use super::*;
use graphene_std::graphic::variadic_extend;
use std::hash::{Hash, Hasher};

/// Index of the Artboard definition's Clip input, which must match the input order authored in document_node_definitions.rs.
pub(crate) const ARTBOARD_CLIP_INPUT_INDEX: usize = 5;

impl NodeNetworkInterface {
	/// Runs a query against a resolved [`NetworkView`], logging any error at this message-boundary wrapper and mapping it to None.
	pub(crate) fn query<'a, 'p, T>(&'a self, network_path: &'p [NodeId], caller: &str, query: impl FnOnce(NetworkView<'a, 'p>) -> Result<T, NetworkError>) -> Option<T> {
		match self.view(network_path).and_then(query) {
			Ok(value) => Some(value),
			Err(error) => {
				log::error!("{error} in {caller}");
				None
			}
		}
	}
}

// Public immutable getters for the network interface
impl NodeNetworkInterface {
	/// Gets the network of the root document
	pub fn document_network(&self) -> &NodeNetwork {
		self.network.network()
	}

	/// The node each network previews in place of its export, paired with that network's path and sorted by it.
	pub fn previewed_nodes(&self) -> Vec<(Vec<NodeId>, RootNode)> {
		let mut previewed = Vec::new();
		self.for_each_network(&mut |network_path, network_metadata| {
			let Some(root_node) = network_metadata.persistent_metadata.previewing.previewed() else { return };
			let replaces_export = self
				.document_network()
				.nested_network(network_path)
				.is_some_and(|network| !network.exports.is_empty() && network.nodes.contains_key(&root_node.node_id));
			if replaces_export {
				previewed.push((network_path.to_vec(), root_node));
			}
		});

		previewed.sort_by(|(left, _), (right, _)| left.cmp(right));
		previewed
	}

	// TODO: Eventually remove this document upgrade code
	/// Each network whose preview was written by a version that rewired the export, paired with what that version would restore.
	pub(crate) fn legacy_rewired_previews(&self) -> Vec<(Vec<NodeId>, Option<RootNode>)> {
		let mut legacy = Vec::new();
		self.for_each_network(&mut |network_path, network_metadata| {
			if let Previewing::LegacyRewired { root_node_to_restore } = network_metadata.persistent_metadata.previewing {
				legacy.push((network_path.to_vec(), root_node_to_restore));
			}
		});

		legacy
	}

	/// The path of every layer in the document's networks.
	pub fn layer_paths(&self) -> Vec<Vec<NodeId>> {
		let mut layer_paths = Vec::new();
		self.for_each_layer(&mut |network_path, layer| layer_paths.push([network_path, &[layer]].concat()));
		layer_paths
	}

	/// The path of every node in the document's networks made from the definition.
	pub fn node_paths_with_reference(&self, reference: &DefinitionIdentifier) -> Vec<Vec<NodeId>> {
		let mut node_paths = Vec::new();
		self.for_each_network(&mut |network_path, network_metadata| {
			for node_id in network_metadata.persistent_metadata.node_metadata.keys() {
				if self.reference(node_id, network_path).as_ref() == Some(reference) {
					node_paths.push([network_path, &[*node_id]].concat());
				}
			}
		});
		node_paths
	}

	fn for_each_layer(&self, visit: &mut impl FnMut(&[NodeId], NodeId)) {
		self.for_each_network(&mut |network_path, network_metadata| {
			for (node_id, node_metadata) in &network_metadata.persistent_metadata.node_metadata {
				if node_metadata.persistent_metadata.is_layer() {
					visit(network_path, *node_id);
				}
			}
		});
	}

	pub(super) fn for_each_network(&self, visit: &mut impl FnMut(&[NodeId], &NodeNetworkMetadata)) {
		let mut stack = vec![(Vec::new(), Vec::new())];
		while let Some((network_path, enclosing_definitions)) = stack.pop() {
			let (Some(network), Some(network_metadata)) = (self.document_network().nested_network(&network_path), self.nested_metadata(&network_path)) else {
				continue;
			};
			visit(&network_path, network_metadata);

			for (node_id, node) in &network.nodes {
				let mut enclosing_definitions = enclosing_definitions.clone();
				match node.implementation {
					DocumentNodeImplementation::Definition(id) if !enclosing_definitions.contains(&id) => enclosing_definitions.push(id),
					_ => continue,
				}
				stack.push(([network_path.as_slice(), &[*node_id]].concat(), enclosing_definitions));
			}
		}
	}

	/// Gets the nested network based on network_path
	pub fn nested_network(&self, network_path: &[NodeId]) -> Option<&NodeNetwork> {
		let Some(network) = self.document_network().nested_network(network_path) else {
			log::error!("Could not get nested network with path {network_path:?} in NodeNetworkInterface::network");
			return None;
		};
		Some(network)
	}

	pub fn locate(&self, network_path: &[NodeId]) -> Option<NetworkLocation> {
		self.document_network().locate(network_path)
	}

	/// The hash of the document network, which is only worked out again once an edit has changed it.
	pub fn document_network_hash(&self) -> u64 {
		self.network.current_hash()
	}

	/// Identifies the graph that would be evaluated, previews included.
	pub fn network_hash(&self) -> u64 {
		// Layers get thumbnails, so they're hashed too, summed since the order isn't stable. O(nodes) on every render, without allocating.
		let mut layers_hash = 0_u64;
		self.for_each_layer(&mut |network_path, layer| {
			let mut hasher = std::hash::DefaultHasher::new();
			(network_path, layer).hash(&mut hasher);
			layers_hash = layers_hash.wrapping_add(hasher.finish());
		});

		let mut hasher = std::hash::DefaultHasher::new();
		(self.network.current_hash(), self.previewed_nodes(), layers_hash).hash(&mut hasher);
		hasher.finish()
	}

	/// Get the specified document node in the nested network based on node_id and network_path
	pub fn document_node(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<&DocumentNode> {
		self.query(network_path, "document_node", |view| view.node(node_id))
	}

	pub fn node_metadata(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<&DocumentNodeMetadata> {
		self.query(network_path, "node_metadata", |view| view.node_metadata(node_id))
	}

	pub fn document_network_metadata(&self) -> &NodeNetworkMetadata {
		&self.network_metadata
	}

	pub(crate) fn nested_metadata(&self, network_path: &[NodeId]) -> Option<&NodeNetworkMetadata> {
		self.network_metadata.nested_metadata(self.locate(network_path)?)
	}

	/// The network metadata should always exist for the current network
	pub fn network_metadata(&self, network_path: &[NodeId]) -> Option<&NodeNetworkMetadata> {
		let Some(network_metadata) = self.nested_metadata(network_path) else {
			log::error!("Could not get nested network_metadata with path {network_path:?}");
			return None;
		};
		Some(network_metadata)
	}

	pub fn document_metadata(&self) -> &DocumentMetadata {
		&self.document_metadata
	}

	pub fn transaction_status(&self) -> TransactionStatus {
		self.transaction_status
	}

	/// Whether a step of history is under way for a change made in the interface around the canvas, which takes in the other changes made there meanwhile.
	pub fn has_widget_step(&self) -> bool {
		self.transaction_status != TransactionStatus::Finished && self.transaction_is_of_widget
	}

	/// Whether a step of history is under way that a gesture is to finish.
	pub fn has_gesture_step(&self) -> bool {
		self.transaction_status != TransactionStatus::Finished && !self.transaction_is_of_widget
	}

	/// The document network nodes the open transaction has written to, as of the last [`Self::update_transaction_edited_nodes`].
	pub fn transaction_edited_nodes(&self) -> &HashSet<NodeId> {
		&self.transaction_edited_nodes
	}

	pub fn selected_nodes(&self) -> SelectedNodes {
		self.selected_nodes_in_nested_network(&[]).unwrap_or_default()
	}

	/// Get the selected nodes for the network at the network_path
	pub fn selected_nodes_in_nested_network(&self, network_path: &[NodeId]) -> Option<SelectedNodes> {
		self.query(network_path, "selected_nodes_in_nested_network", |view| Ok(view.selected_nodes()))
	}

	pub fn drawn_nodes(&self, network_path: &[NodeId]) -> Vec<NodeId> {
		self.query(network_path, "drawn_nodes", |view| Ok(view.drawn_nodes())).unwrap_or_default()
	}

	pub fn is_drawn(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_drawn", |view| Ok(view.is_drawn(node_id))).unwrap_or_default()
	}

	/// Runs an encapsulating-node query, staying silent for the document network which has no encapsulating node.
	fn query_encapsulating<'a, 'p, T>(&'a self, network_path: &'p [NodeId], caller: &str, query: impl FnOnce(NetworkView<'a, 'p>) -> Result<T, NetworkError>) -> Option<T> {
		self.query(network_path, caller, |view| match query(view) {
			Err(NetworkError::NoEncapsulatingNode) => Ok(None),
			result => result.map(Some),
		})
		.flatten()
	}

	/// Get the network which the encapsulating node of the currently viewed network is part of. Will always be None in the document network.
	pub fn encapsulating_network_metadata(&self, network_path: &[NodeId]) -> Option<&NodeNetworkMetadata> {
		self.query_encapsulating(network_path, "encapsulating_network_metadata", |view| view.encapsulating().map(|parent| parent.network_metadata()))
	}

	/// Get the node which encapsulates the currently viewed network. Will always be None in the document network.
	pub fn encapsulating_node(&self, network_path: &[NodeId]) -> Option<&DocumentNode> {
		self.query_encapsulating(network_path, "encapsulating_node", |view| view.encapsulating_node())
	}

	/// Get the node metadata for the node which encapsulates the currently viewed network. Will always be None in the document network.
	pub fn encapsulating_node_metadata(&self, network_path: &[NodeId]) -> Option<&DocumentNodeMetadata> {
		self.query_encapsulating(network_path, "encapsulating_node_metadata", |view| view.encapsulating_node_metadata())
	}

	pub fn encapsulating_nodes(&self, network_path: &[NodeId]) -> Vec<(Vec<NodeId>, NodeId)> {
		let Some((&node_id, parent_path)) = network_path.split_last() else { return Vec::new() };
		let Some(Some(instantiated)) = self.locate(network_path) else {
			return vec![(parent_path.to_vec(), node_id)];
		};

		let mut seen = HashSet::new();
		let mut instances = Vec::new();
		self.for_each_network(&mut |path, _| {
			let (Some(network), Some(location)) = (self.document_network().nested_network(path), self.locate(path)) else {
				return;
			};
			for (id, node) in &network.nodes {
				let is_instance = node.implementation == DocumentNodeImplementation::Definition(instantiated);
				if is_instance && seen.insert((location, *id)) {
					instances.push((path.to_vec(), *id));
				}
			}
		});
		instances
	}

	/// Returns the first downstream layer(inclusive) from a node. If the node is a layer, it will return itself.
	pub fn downstream_layer_for_chain_node(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<NodeId> {
		let mut id = *node_id;
		while !self.is_layer(&id, network_path) {
			id = self.with_outward_wires(network_path, |outward_wires| {
				outward_wires
					.get(&OutputConnector::primary_output(id))
					.and_then(|connections| connections.first())
					.and_then(|connector| connector.node_id())
			})??;
		}
		Some(id)
	}

	/// Returns all downstream layers (inclusive) from a node. If the node is a layer, it will return itself.
	pub fn downstream_layers(&self, node_id: &NodeId, network_path: &[NodeId]) -> Vec<NodeId> {
		let mut stack = vec![*node_id];
		let mut layers = Vec::new();
		while let Some(current_node) = stack.pop() {
			if self.is_layer(&current_node, network_path) {
				layers.push(current_node);
			} else {
				let downstream_found = self.with_outward_wires(network_path, |outward_wires| {
					let Some(connections) = outward_wires.get(&OutputConnector::primary_output(current_node)) else {
						return false;
					};
					stack.extend(connections.iter().filter_map(|input_connector| input_connector.node_id()));
					true
				});
				if downstream_found != Some(true) {
					log::error!("Could not get outward wires in downstream_layer");
					return Vec::new();
				}
			}
		}
		layers
	}

	/// Check if the specified node id is connected to the output
	pub fn connected_to_output(&self, target_node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "connected_to_output", |view| Ok(view.connected_to_output(target_node_id))).unwrap_or_default()
	}

	pub fn number_of_imports(&self, network_path: &[NodeId]) -> usize {
		self.query(network_path, "number_of_imports", |view| Ok(view.number_of_imports())).unwrap_or_default()
	}

	pub fn number_of_exports(&self, network_path: &[NodeId]) -> usize {
		self.query(network_path, "number_of_exports", |view| Ok(view.number_of_exports())).unwrap_or_default()
	}

	pub(crate) fn number_of_displayed_inputs(&self, node_id: &NodeId, network_path: &[NodeId]) -> usize {
		self.query(network_path, "number_of_displayed_inputs", |view| view.number_of_displayed_inputs(node_id))
			.unwrap_or_default()
	}

	pub fn number_of_inputs(&self, node_id: &NodeId, network_path: &[NodeId]) -> usize {
		self.query(network_path, "number_of_inputs", |view| view.number_of_inputs(node_id)).unwrap_or_default()
	}

	/// Whether the node has an exposed input at index 0 to accept the horizontal flow from upstream.
	/// A node without one (e.g. a generator) can only be the most-upstream node in a chain.
	pub fn has_primary_input(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "has_primary_input", |view| view.has_primary_input(node_id)).unwrap_or_default()
	}

	/// The input a node is spliced into a wire by, which is its first exposed input. That's its primary input unless the primary input is hidden.
	pub fn first_exposed_input(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<InputConnector> {
		let input_index = self.document_node(node_id, network_path)?.inputs.iter().position(|input| input.is_exposed())?;
		Some(InputConnector::node_at_index(*node_id, input_index))
	}

	/// Grid rows the node body spans, which is the greater of its input rows and its output count.
	pub fn displayed_row_count(&self, node_id: &NodeId, network_path: &[NodeId]) -> usize {
		self.query(network_path, "displayed_row_count", |view| view.displayed_row_count(node_id)).unwrap_or(1)
	}

	pub fn number_of_outputs(&self, node_id: &NodeId, network_path: &[NodeId]) -> usize {
		self.query(network_path, "number_of_outputs", |view| view.number_of_outputs(node_id)).unwrap_or_default()
	}

	/// The output a wire is really drawn from when picked up at the end of a run of dots that nothing else uses.
	/// Picking it up removes those dots, so the wire in hand continues from where the run began.
	pub fn output_past_sole_dots(&self, mut output: OutputConnector, network_path: &[NodeId]) -> OutputConnector {
		let mut visited = HashSet::new();
		while let OutputConnector::Node { node_id, .. } = output
			&& self.is_redirect_dot(&node_id, network_path)
			&& visited.insert(node_id)
		{
			let sole_consumer = self
				.with_outward_wires(network_path, |outward_wires| outward_wires.get(&output).is_some_and(|consumers| consumers.len() == 1))
				.unwrap_or_default();
			if !sole_consumer {
				break;
			}

			let Some(upstream) = self.upstream_output_connector(&InputConnector::primary_input(node_id), network_path) else {
				break;
			};
			output = upstream;
		}
		output
	}

	/// Whether a redirect dot can bend the wire feeding the input. The export's wire to a previewed node can't be, since ending the preview takes it away.
	pub fn can_bend_wire_into(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> bool {
		let has_wire = self.upstream_output_connector(input_connector, network_path).is_some();
		let preview_wire = *input_connector == InputConnector::Export(0) && matches!(self.previewing(network_path), Previewing::Yes { .. });

		has_wire && !preview_wire
	}

	/// The inputs fed by the output through wires a redirect dot can bend.
	pub fn inputs_fed_through_bendable_wires(&self, output_connector: &OutputConnector, network_path: &[NodeId]) -> Vec<InputConnector> {
		let fed_inputs = self.with_outward_wires(network_path, |outward_wires| outward_wires.get(output_connector).cloned()).flatten();
		fed_inputs.unwrap_or_default().into_iter().filter(|input| self.can_bend_wire_into(input, network_path)).collect()
	}

	/// The nodes to copy or duplicate for a selection. A dot is part of a wire and can't exist on its own, so the selected dots are dropped,
	/// and every dot on a wire between two of the kept nodes is added, selected or not, so the copies stay wired together.
	pub fn selection_with_bridging_dots(&self, selected: Vec<NodeId>, network_path: &[NodeId]) -> Vec<NodeId> {
		let mut kept = selected.into_iter().filter(|node_id| !self.is_wire_part(node_id, network_path)).collect::<Vec<_>>();
		let inputs_of = |node_id: NodeId| (0..self.number_of_inputs(&node_id, network_path)).map(move |index| InputConnector::node_at_index(node_id, index));
		let wires = kept.iter().copied().flat_map(inputs_of).flat_map(|input| self.input_wires(&input, network_path));
		let carried = wires.filter_map(|wire| wire.node_id()).filter(|node_id| !kept.contains(node_id)).collect::<HashSet<_>>();
		kept.extend(carried);
		let Some(network) = self.nested_network(network_path) else { return kept };
		let kept_set = kept.iter().copied().collect::<HashSet<_>>();

		let dots = network.nodes.keys().copied().filter(|node_id| self.is_redirect_dot(node_id, network_path)).collect::<Vec<_>>();
		for dot in dots {
			// Follow the wire upstream through any dots to the node feeding it
			let mut source = self.upstream_output_connector(&InputConnector::primary_input(dot), network_path).and_then(|output| output.node_id());
			let mut visited = HashSet::new();
			while let Some(source_id) = source
				&& self.is_redirect_dot(&source_id, network_path)
				&& visited.insert(source_id)
			{
				source = self
					.upstream_output_connector(&InputConnector::primary_input(source_id), network_path)
					.and_then(|output| output.node_id());
			}
			if !source.is_some_and(|source_id| kept_set.contains(&source_id)) {
				continue;
			}

			// Walk on through any dots that follow to the nodes the wire finally reaches
			let mut pending = vec![dot];
			let mut visited = HashSet::from([dot]);
			let mut reaches_copied_node = false;
			while let Some(current) = pending.pop() {
				let consumers = self
					.with_outward_wires(network_path, |outward_wires| outward_wires.get(&OutputConnector::primary_output(current)).cloned())
					.flatten()
					.unwrap_or_default();
				for consumer in consumers.into_iter().filter_map(|consumer| consumer.node_id()) {
					if self.is_redirect_dot(&consumer, network_path) {
						if visited.insert(consumer) {
							pending.push(consumer);
						}
					} else if kept_set.contains(&consumer) {
						reaches_copied_node = true;
					}
				}
			}
			if reaches_copied_node {
				kept.push(dot);
			}
		}
		kept
	}

	/// Creates a copy for each node by disconnecting nodes which are not connected to other copied nodes.
	/// Returns an iterator of all persistent metadata for a node and their ids
	pub fn copy_nodes<'a>(&'a self, new_ids: &'a HashMap<NodeId, NodeId>, network_path: &'a [NodeId]) -> impl Iterator<Item = (NodeId, NodeTemplate)> + 'a {
		new_ids.iter().filter_map(move |(node_id, &new)| {
			self.create_node_template(node_id, network_path).and_then(|mut node_template| {
				if !self.is_drawn(node_id, network_path) {
					return Some((new, self.map_ids(node_template, node_id, new_ids, network_path)));
				}
				let Some(position) = self.position(node_id, network_path) else {
					log::error!("Could not get position in copy_nodes");
					return None;
				};

				// A copy sits where its original is drawn relative to the copies of the nodes reading it, measured from the left of them level with the highest,
				// or else it starts a tree of its own 2 cells right of and below its original
				let copied_reader_positions: Vec<IVec2> = self
					.reading_nodes(node_id, network_path)
					.into_iter()
					.filter(|reader| new_ids.contains_key(reader))
					.filter_map(|reader| self.position(&reader, network_path))
					.collect();
				let highest_reader = copied_reader_positions.iter().min_by_key(|reader_position| (reader_position.y, reader_position.x));
				let leftmost_reader = copied_reader_positions.iter().map(|reader_position| reader_position.x).min();
				let anchor = highest_reader.zip(leftmost_reader).map(|(highest, left)| IVec2::new(left, highest.y));
				let beside_the_original = position + IVec2::new(2, 2);
				match (&mut node_template.node_type_metadata, anchor) {
					(NodeTypePersistentMetadata::Layer(layer_metadata), Some(anchor)) => layer_metadata.position = LayerPosition::Relative(position - anchor),
					(NodeTypePersistentMetadata::Layer(layer_metadata), None) => layer_metadata.position = LayerPosition::Absolute(beside_the_original),
					(NodeTypePersistentMetadata::Node(node_metadata), Some(anchor)) => node_metadata.position = NodePosition::Relative(position - anchor),
					(NodeTypePersistentMetadata::Node(node_metadata), None) => node_metadata.position = NodePosition::Absolute(beside_the_original),
				}

				Some((new, self.map_ids(node_template, node_id, new_ids, network_path)))
			})
		})
	}

	/// The table entries `templates` name, directly or through other entries, each listed after the entries it names.
	pub fn copied_definitions<'a>(&self, templates: impl IntoIterator<Item = &'a NodeTemplate>) -> Vec<CopiedDefinition> {
		let mut named = Vec::new();
		for template in templates {
			template.named_definitions(&mut named);
		}

		let mut ordered = Vec::new();
		let mut visited = HashSet::new();
		for id in named {
			self.order_definitions_named_by(id, &mut visited, &mut ordered);
		}

		// A catalog entry is the shipped network, which the paste takes from the catalog
		ordered
			.into_iter()
			.filter(|id| !catalog::is_protected(*id))
			.filter_map(|id| {
				Some(CopiedDefinition {
					id,
					network: self.document_network().definitions.get(&id)?.clone(),
					metadata: self.network_metadata.persistent_metadata.definitions.get(&id)?.clone(),
				})
			})
			.collect()
	}

	/// Appends `id` to `ordered` after every entry it names, skipping entries already visited.
	fn order_definitions_named_by(&self, id: NetworkId, visited: &mut HashSet<NetworkId>, ordered: &mut Vec<NetworkId>) {
		if !visited.insert(id) {
			return;
		}
		let Some(network) = self.document_network().definitions.get(&id) else { return };

		let mut named: Vec<NetworkId> = network
			.nodes
			.values()
			.filter_map(|node| match node.implementation {
				DocumentNodeImplementation::Definition(named) => Some(named),
				_ => None,
			})
			.collect();
		named.sort();
		for named in named {
			self.order_definitions_named_by(named, visited, ordered);
		}
		ordered.push(id);
	}

	/// Whether the node names a table entry that another node names too.
	pub fn is_shared(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		let Some(location) = self.locate(network_path) else { return false };
		let network = self.document_network();
		let Some(DocumentNodeImplementation::Definition(id)) = network.located_network(location).and_then(|located| located.nodes.get(node_id)).map(|node| &node.implementation) else {
			return false;
		};

		let naming = std::iter::once(network)
			.chain(network.definitions.values())
			.flat_map(|network| network.nodes.values())
			.filter(|node| node.implementation == DocumentNodeImplementation::Definition(*id))
			.count();
		naming > 1
	}

	/// Create a node template from an existing node.
	pub fn create_node_template(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<NodeTemplate> {
		self.query(network_path, "create_node_template", |view| view.create_node_template(node_id))
	}

	/// Converts all node id inputs to a new id based on a HashMap.
	///
	/// If the node is not in the hashmap then a default input is found based on the compiled network, using the node_id passed as a parameter
	pub fn map_ids(&self, mut node_template: NodeTemplate, node_id: &NodeId, new_ids: &HashMap<NodeId, NodeId>, network_path: &[NodeId]) -> NodeTemplate {
		for (input_index, input) in node_template.inputs.iter_mut().enumerate() {
			if let &mut NodeInput::Node { node_id: id, output_index } = input {
				if let Some(&new_id) = new_ids.get(&id) {
					*input = NodeInput::Node { node_id: new_id, output_index };
				} else {
					// Disconnect node input if it is not connected to another node in new_ids
					let tagged_value = self.tagged_value_from_input(&InputConnector::node_at_index(*node_id, input_index), network_path);
					*input = NodeInput::value(tagged_value, true);
				}
			} else if let &mut NodeInput::Import { .. } = input {
				// Always disconnect network node input
				let tagged_value = self.tagged_value_from_input(&InputConnector::node_at_index(*node_id, input_index), network_path);
				*input = NodeInput::value(tagged_value, true);
			}
		}
		node_template
	}

	pub fn input_from_connector(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> Option<&NodeInput> {
		match self.view(network_path).and_then(|view| view.input(input_connector)) {
			Ok(input) => Some(input),
			// An out-of-range input index is an expected lookup miss, not an error worth logging
			Err(NetworkError::InputNotFound { .. }) => None,
			Err(error) => {
				log::error!("{error} in input_from_connector");
				None
			}
		}
	}

	pub fn collect_used_resources(&self, target: &mut HashSet<ResourceId>) {
		visit_network_resources(self.document_network(), &mut |id| {
			target.insert(id);
		});
	}

	pub fn collect_resources_use_counts(&self) -> HashMap<ResourceId, usize> {
		let mut counts = HashMap::new();
		visit_network_resources(self.document_network(), &mut |id| *counts.entry(id).or_insert(0) += 1);
		counts
	}

	/// Returns whether every downstream path from the node's outputs stays within the dependent set defined by `classify`, meaning nothing else in the graph depends on this node.
	/// Reaching an export or a dead end (a walked node with no outward wires) always escapes. O(nodes + wires) per call.
	pub(crate) fn is_sole_dependent(&self, node_id: NodeId, network_path: &[NodeId], classify: impl Fn(NodeId, usize) -> SoleDependentStep) -> bool {
		let mut visited = HashSet::new();
		let mut stack = vec![node_id];

		while let Some(current_node) = stack.pop() {
			if !visited.insert(current_node) {
				continue;
			}

			// Classify every downstream connection of this node, collecting the ones to keep walking through
			let number_of_outputs = self.number_of_outputs(&current_node, network_path);
			let keeps_within_set = self.with_outward_wires(network_path, |outward_wires| {
				let mut has_downstream_connections = false;
				let mut nodes_to_walk_through = Vec::new();
				for output_index in 0..number_of_outputs {
					let Some(downstream_connections) = outward_wires.get(&OutputConnector::node(current_node, output_index)) else {
						continue;
					};
					for downstream_connection in downstream_connections {
						has_downstream_connections = true;
						let InputConnector::Node {
							node_id: downstream_node,
							input_index,
						} = downstream_connection
						else {
							return false;
						};
						match classify(*downstream_node, *input_index) {
							SoleDependentStep::Terminate => {}
							SoleDependentStep::Continue => nodes_to_walk_through.push(*downstream_node),
							SoleDependentStep::Escape => return false,
						}
					}
				}

				if !has_downstream_connections {
					return false;
				}
				stack.extend(nodes_to_walk_through);
				true
			});

			match keeps_within_set {
				Some(true) => {}
				Some(false) => return false,
				None => {
					log::error!("Could not get outward wires in is_sole_dependent");
					return false;
				}
			}
		}

		true
	}

	/// The input connector into which a layer should be inserted for the given parent and stack index.
	pub(crate) fn post_node_with_index(&self, parent: LayerNodeIdentifier, insert_index: usize, network_path: &[NodeId]) -> InputConnector {
		let mut post_node_input_connector = if parent == LayerNodeIdentifier::ROOT_PARENT {
			InputConnector::Export(0)
		} else {
			InputConnector::layer_secondary_input(parent.to_node())
		};
		// Skip layers based on skip_layer_nodes, which inserts the new layer at a certain index of the layer stack.
		let mut current_index = 0;

		// Set the post node to the layer node at insert_index
		loop {
			if current_index == insert_index {
				break;
			}
			let next_node_in_stack_id = self
				.input_from_connector(&post_node_input_connector, network_path)
				.and_then(|input_from_connector| if let NodeInput::Node { node_id, .. } = input_from_connector { Some(node_id) } else { None });

			if let Some(next_node_in_stack_id) = next_node_in_stack_id {
				// Only increment index for layer nodes
				if self.is_layer(next_node_in_stack_id, network_path) {
					current_index += 1;
				}
				// Input as a sibling to the Layer node above
				post_node_input_connector = InputConnector::primary_input(*next_node_in_stack_id);
			} else {
				log::error!("Error getting post node: insert_index out of bounds");
				break;
			};
		}

		let layer_input_connector = post_node_input_connector;

		// Sink post_node down to the end of the non layer chain that feeds into post_node, such that pre_node is the layer node at insert_index + 1, or None if insert_index is the last layer
		loop {
			let pre_node_output_connector = self.upstream_output_connector(&post_node_input_connector, network_path);

			match pre_node_output_connector {
				Some(OutputConnector::Node { node_id: pre_node_id, .. }) if !self.is_layer(&pre_node_id, network_path) => {
					// Update post_node_input_connector for the next iteration
					post_node_input_connector = InputConnector::primary_input(pre_node_id);
					// Insert directly under layer if moving to the end of a layer stack that ends with a non layer node that does not have an exposed primary input
					let primary_is_exposed = self.input_from_connector(&post_node_input_connector, network_path).is_some_and(|input| input.is_exposed());
					if !primary_is_exposed {
						return layer_input_connector;
					}
				}
				_ => break, // Break if pre_node_output_connector is None or if pre_node_id is a layer
			}
		}

		post_node_input_connector
	}

	// All chain nodes and branches from the chain which are sole dependents of the layer
	pub fn upstream_nodes_below_layer(&self, node_id: &NodeId, network_path: &[NodeId]) -> HashSet<NodeId> {
		// Every upstream node below layer must be a sole dependent
		let mut upstream_nodes_below_layer = HashSet::new();

		let mut potential_upstream_nodes = HashSet::new();
		for chain_node in self
			.upstream_flow_back_from_nodes(vec![*node_id], network_path, FlowType::HorizontalFlow)
			.skip(1)
			.take_while(|node_id| self.is_chain(node_id, network_path))
			.collect::<Vec<_>>()
		{
			upstream_nodes_below_layer.insert(chain_node);
			let Some(chain_node) = self.document_node(&chain_node, network_path) else {
				log::error!("Could not get node {node_id} in upstream_nodes_below_layer");
				continue;
			};
			potential_upstream_nodes.extend(chain_node.inputs.iter().filter(|input| input.is_exposed()).skip(1).filter_map(|node_input| node_input.as_node()))
		}

		// Get the node feeding into the left input of the chain
		let mut current_node_id = *node_id;
		loop {
			let Some(current_node) = self.document_node(&current_node_id, network_path) else {
				log::error!("Could not get node {node_id} in upstream_nodes_below_layer");
				break;
			};
			if let Some(primary_node_id) = current_node
				.inputs
				.iter()
				.filter(|input| input.is_exposed())
				.nth(if self.is_layer(&current_node_id, network_path) { 1 } else { 0 })
				.and_then(|left_input| left_input.as_node())
			{
				if self.is_chain(&primary_node_id, network_path) {
					current_node_id = primary_node_id;
				} else {
					potential_upstream_nodes.insert(primary_node_id);
					break;
				}
			} else {
				break;
			}
		}

		for potential_upstream_node in potential_upstream_nodes {
			// The upstream chain cannot be added if there is some node upstream from an input that is not a sole dependent
			let mut upstream_chain_can_be_added = true;
			// Collect a vec of nodes that are sole dependents while iterating
			let mut sole_dependents = HashSet::new();

			for upstream_node_from_input in self
				.upstream_flow_back_from_nodes(vec![potential_upstream_node], network_path, FlowType::UpstreamFlow)
				.collect::<Vec<_>>()
			{
				// A path terminates at an already-verified sole dependent or at the left input to the chain
				let is_sole_dependent = self.is_sole_dependent(upstream_node_from_input, network_path, |downstream_node, input_index| {
					if sole_dependents.contains(&downstream_node) || downstream_node == *node_id && input_index == 1 {
						SoleDependentStep::Terminate
					} else {
						SoleDependentStep::Continue
					}
				});

				if is_sole_dependent {
					sole_dependents.insert(upstream_node_from_input);
				} else {
					upstream_chain_can_be_added = false;
					break;
				}
			}

			if upstream_chain_can_be_added {
				upstream_nodes_below_layer.extend(sole_dependents)
			}
		}
		upstream_nodes_below_layer
	}

	pub fn previewing(&self, network_path: &[NodeId]) -> Previewing {
		self.query(network_path, "previewing", |view| Ok(view.previewing())).unwrap_or(Previewing::No)
	}

	/// Returns the root node (the node that the solid line is connect to), or None if no nodes are connected to the output
	pub fn root_node(&self, network_path: &[NodeId]) -> Option<RootNode> {
		self.query(network_path, "root_node", |view| Ok(view.root_node())).flatten()
	}

	pub fn reference(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<DefinitionIdentifier> {
		self.query(network_path, "reference", |view| view.reference(node_id)).flatten()
	}

	/// The icon of the node's definition, or the fallback icon when its definition has none or can't be found, as for a subgraph.
	pub fn node_icon(&self, node_id: &NodeId, network_path: &[NodeId]) -> &'static str {
		self.reference(node_id, network_path)
			.and_then(|reference| resolve_document_node_type(&reference)?.icon)
			.unwrap_or("NodeIconFallback")
	}

	/// The description of the node's definition, which is empty when it has none or can't be found, as for a subgraph.
	pub fn node_description(&self, node_id: &NodeId, network_path: &[NodeId]) -> &'static str {
		self.reference(node_id, network_path)
			.and_then(|reference| resolve_document_node_type(&reference))
			.map(|definition| definition.description.trim())
			.unwrap_or_default()
	}

	pub fn implementation(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<&DocumentNodeImplementation> {
		self.query(network_path, "implementation", |view| view.implementation(node_id))
	}

	pub fn input_data(&self, node_id: &NodeId, index: usize, key: &str, network_path: &[NodeId]) -> Option<&Value> {
		match self.view(network_path).and_then(|view| view.input_data(node_id, index, key)) {
			Ok(value) => value,
			// A missing input slot is the caller probing optional data, but any other failure is a corrupt network worth logging
			Err(NetworkError::InputNotFound { .. }) => None,
			Err(error) => {
				log::error!("{error} in input_data");
				None
			}
		}
	}

	pub fn persistent_input_metadata(&self, node_id: &NodeId, index: usize, network_path: &[NodeId]) -> Option<&InputPersistentMetadata> {
		self.view(network_path).ok().and_then(|view| view.persistent_input_metadata(node_id, index).ok())
	}

	/// Whether the input is internal state of its proto node (named with a leading `_`), which is never exposed to the graph.
	pub fn is_internal_input(&self, node_id: &NodeId, index: usize, network_path: &[NodeId]) -> bool {
		let Some(DocumentNodeImplementation::ProtoNode(proto_node_identifier)) = self.implementation(node_id, network_path) else {
			return false;
		};
		let Ok(node_metadata) = graphene_std::registry::NODE_METADATA.lock() else { return false };

		node_metadata
			.get(proto_node_identifier)
			.and_then(|metadata| metadata.fields.get(index))
			.is_some_and(|field| field.internal)
	}

	/// The description stored for a node's output, or else for a proto node, the doc comment on its field in the struct a multi-output node returns.
	pub fn output_description(&self, node_id: &NodeId, output_index: usize, network_path: &[NodeId]) -> String {
		let stored_description = self
			.view(network_path)
			.ok()
			.and_then(|view| view.output_descriptions(node_id).ok())
			.and_then(|output_descriptions| output_descriptions.get(output_index))
			.filter(|description| !description.is_empty());
		if let Some(stored_description) = stored_description {
			return stored_description.clone();
		}

		let Some(DocumentNodeImplementation::ProtoNode(proto_node_identifier)) = self.implementation(node_id, network_path) else {
			return String::new();
		};
		let Ok(node_metadata) = graphene_std::registry::NODE_METADATA.lock() else { return String::new() };

		node_metadata
			.get(proto_node_identifier)
			.and_then(|metadata| metadata.output_fields.as_ref())
			.and_then(|output_fields| output_fields.fields.get(output_fields.field_index_for_output(output_index)?))
			.map(|field| field.description.to_string())
			.unwrap_or_default()
	}

	pub fn set_input_override(&mut self, node_id: &NodeId, index: usize, widget_override: Option<String>, network_path: &[NodeId]) {
		let Some(mut node) = self.node_interface_mut(NodeLocator::new(*node_id, network_path)) else {
			log::error!("Could not get node {node_id} in set_input_override");
			return;
		};
		node.set_widget_override(index, widget_override);
	}

	/// The display name of the node, falling back to "Untitled Layer" or the implementation name when unnamed.
	pub fn display_name(&self, node_id: &NodeId, network_path: &[NodeId]) -> String {
		self.query(network_path, "display_name", |view| Ok(view.display_name(node_id)))
			.unwrap_or_else(|| "Subgraph".to_string())
	}

	/// The uneditable name in the Inspector which represents the function name of the node implementation.
	pub fn implementation_name(&self, node_id: &NodeId, network_path: &[NodeId]) -> String {
		self.query(network_path, "implementation_name", |view| Ok(view.implementation_name(node_id)))
			.unwrap_or_else(|| "Subgraph".to_string())
	}

	pub fn is_locked(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_locked", |view| view.is_locked(node_id)).unwrap_or_default()
	}

	pub fn is_pinned(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_pinned", |view| view.is_pinned(node_id)).unwrap_or_default()
	}

	/// The given network's pinned nodes in display order: pinning appends, dragging rearranges, and any not yet recorded go last.
	pub fn ordered_pinned_nodes(&self, network_path: &[NodeId]) -> Vec<NodeId> {
		self.query(network_path, "ordered_pinned_nodes", |view| Ok(view.ordered_pinned_nodes())).unwrap_or_default()
	}

	pub fn is_visible(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_visible", |view| view.is_visible(node_id)).unwrap_or_default()
	}

	/// A number that's new after every edit to a document's network, such as one that hides or locks a layer.
	/// What's kept by it also has to go by the metadata's generation, which is what changes when a document loads or shows another point in its history.
	pub fn revision(&self) -> u64 {
		store::revision()
	}

	/// Whether a layer in the document network is visible, which also requires every ancestor to be visible.
	pub fn is_layer_visible(&self, layer: LayerNodeIdentifier) -> bool {
		layer
			.ancestors(self.document_metadata())
			.all(|ancestor| ancestor == LayerNodeIdentifier::ROOT_PARENT || self.is_visible(&ancestor.to_node(), &[]))
	}

	/// Whether a layer in the document network is locked, as it also is inside of any that's locked.
	pub fn is_layer_locked(&self, layer: LayerNodeIdentifier) -> bool {
		layer
			.ancestors(self.document_metadata())
			.any(|ancestor| ancestor != LayerNodeIdentifier::ROOT_PARENT && self.is_locked(&ancestor.to_node(), &[]))
	}

	pub fn is_layer(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_layer", |view| view.is_layer(node_id)).unwrap_or_default()
	}

	pub fn primary_output_connected_to_layer(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		let Some(downstream_connectors) = self.with_outward_wires(network_path, |outward_wires| outward_wires.get(&OutputConnector::primary_output(*node_id)).cloned()) else {
			log::error!("Could not get outward_wires in primary_output_connected_to_layer");
			return false;
		};
		let Some(downstream_connectors) = downstream_connectors else {
			log::error!("Could not get downstream_connectors in primary_output_connected_to_layer");
			return false;
		};

		let downstream_nodes = downstream_connectors
			.iter()
			.filter_map(|connector| connector.node_id().filter(|_| connector.input_index() == 0))
			.collect::<Vec<_>>();
		downstream_nodes.iter().any(|node_id| self.is_layer(node_id, network_path))
	}

	pub fn primary_input_connected_to_layer(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "primary_input_connected_to_layer", |view| Ok(view.primary_input_connected_to_layer(node_id)))
			.unwrap_or_default()
	}

	pub fn hidden_primary_export(&self, network_path: &[NodeId]) -> bool {
		self.query(network_path, "hidden_primary_export", |view| Ok(view.hidden_primary_export())).unwrap_or_default()
	}

	pub fn hidden_primary_output(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "hidden_primary_output", |view| view.hidden_primary_output(node_id)).unwrap_or_default()
	}

	pub fn hidden_primary_import(&self, network_path: &[NodeId]) -> bool {
		self.query(network_path, "hidden_primary_import", |view| Ok(view.hidden_primary_import())).unwrap_or_default()
	}

	/// Whether the node is a redirect dot, which is a Passthrough node that the node graph draws as a small dot bending the wire running through it.
	pub fn is_redirect_dot(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_redirect_dot", |view| view.is_redirect_dot(node_id)).unwrap_or_default()
	}

	pub fn is_absolute(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_absolute", |view| view.is_absolute(node_id)).unwrap_or_default()
	}

	pub fn is_chain(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.with_layout(network_path, |layout| layout.chain_layer(node_id).is_some()).unwrap_or_default()
	}

	pub fn is_relative(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_relative", |view| view.is_relative(node_id)).unwrap_or_default()
	}

	/// Whether the layer sits straight below the one layer reading it through its stack input.
	pub fn is_stack(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.stack_offset(node_id, network_path).is_some()
	}

	/// The rows a stacked layer sits below the gap under the layer reading it.
	pub fn stack_offset(&self, node_id: &NodeId, network_path: &[NodeId]) -> Option<i32> {
		let stack_offset = self.query(network_path, "stack_offset", |view| view.stack_offset(node_id)).flatten()?;

		let read_by_one_stack_input = self
			.with_outward_wires(network_path, |outward_wires| match outward_wires.get(&OutputConnector::primary_output(*node_id)).map(Vec::as_slice) {
				Some([InputConnector::Node { node_id: reader, input_index: 0 }]) => self.is_layer(reader, network_path),
				_ => false,
			})
			.unwrap_or_default();

		read_by_one_stack_input.then_some(stack_offset)
	}

	/// Whether the node is an Artboard node by identity, regardless of whether it currently participates in the scene.
	/// Callers that care about scene membership should source their layers from the document structure or check connectivity separately.
	pub fn is_artboard(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_artboard", |view| Ok(view.is_artboard(node_id))).unwrap_or_default()
	}

	/// Whether the node is a Merge node by identity, meaning it is the generic layer wrapper rather than a specialized node displayed as a layer.
	pub fn is_merge(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_merge", |view| Ok(view.is_merge(node_id))).unwrap_or_default()
	}

	pub fn is_variadic_extend(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_variadic_extend", |view| view.is_variadic_extend(node_id)).unwrap_or_default()
	}

	pub fn is_wire_part(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.is_redirect_dot(node_id, network_path) || self.is_variadic_extend(node_id, network_path)
	}

	/// All artboard layers that participate in the scene, excluding disconnected Artboard nodes.
	pub fn all_artboards(&self) -> HashSet<LayerNodeIdentifier> {
		// O(n * (nodes + wires)) since connected_to_output performs a graph walk per artboard candidate
		self.document_network()
			.nodes
			.keys()
			.filter(|node_id| self.is_artboard(node_id, &[]) && self.connected_to_output(node_id, &[]) && self.is_layer(node_id, &[]))
			.map(|node_id| LayerNodeIdentifier::new(*node_id, self))
			.collect()
	}

	/// Folders sorted from most nested to least nested
	pub fn folders_sorted_by_most_nested(&self, network_path: &[NodeId]) -> Vec<LayerNodeIdentifier> {
		if !network_path.is_empty() {
			log::error!("Currently can only get deepest common ancestor in the document network");
			return Vec::new();
		}
		let Some(selected_nodes) = self.selected_nodes_in_nested_network(network_path) else {
			log::error!("Could not get selected nodes in deepest_common_ancestor");
			return Vec::new();
		};
		let mut folders: Vec<_> = selected_nodes
			.selected_layers(self.document_metadata())
			.filter(|layer| layer.has_children(self.document_metadata()))
			.collect();
		folders.sort_by_cached_key(|a| std::cmp::Reverse(a.ancestors(self.document_metadata()).count()));
		folders
	}

	/// Calculates the document bounds in document space
	pub fn document_bounds_document_space(&self, include_artboards: bool) -> Option<[DVec2; 2]> {
		self.document_metadata.document_bounds(include_artboards, false, || {
			self.combined_document_bounds(include_artboards, |metadata, layer| metadata.bounding_box_document(layer))
		})
	}

	/// The bounds of the document's content without its artboards, which stay correct after the view changes and before the next render reports back.
	pub fn content_bounds_as_rendered(&self) -> Option<[DVec2; 2]> {
		self.combined_document_bounds(false, |metadata, layer| metadata.bounding_box_with_transform(layer, metadata.transform_to_document_as_rendered(layer)))
	}

	/// The union of every layer's bounds, with a layer inside a clipping artboard contributing only its part within the artboard.
	/// A layer's bounds hold its descendants', so only the outermost layers below the root and each artboard are bounded, in O(layers).
	fn combined_document_bounds(&self, include_artboards: bool, layer_bounds: impl Fn(&DocumentMetadata, LayerNodeIdentifier) -> Option<[DVec2; 2]>) -> Option<[DVec2; 2]> {
		let metadata = &self.document_metadata;
		let is_finite = |[min, max]: &[DVec2; 2]| min.is_finite() && max.is_finite();

		let mut combined: Option<[DVec2; 2]> = None;
		let mut add = |bounds: [DVec2; 2]| combined = Some(combined.map_or(bounds, |combined| Quad::combine_bounds(combined, bounds)));

		// Each layer with the bounds of the nearest artboard above it, if that one clips its content
		let mut pending: Vec<(LayerNodeIdentifier, Option<[DVec2; 2]>)> = LayerNodeIdentifier::ROOT_PARENT.children(metadata).map(|layer| (layer, None)).collect();
		while let Some((layer, clip)) = pending.pop() {
			if self.is_artboard(&layer.to_node(), &[]) {
				let clips_content = self.artboard_clips_content(layer);

				if include_artboards && let Some(bounds) = layer_bounds(metadata, layer).filter(is_finite) {
					add(bounds);

					// Content clipped to the artboard lies within the bounds just added
					if clips_content {
						continue;
					}
				}

				let child_clip = clips_content.then(|| metadata.bounding_box_document(layer).unwrap_or_default());
				pending.extend(layer.children(metadata).map(|child| (child, child_clip)));
				continue;
			}

			// Bounds containing NaN would poison the combined result, so the layer's descendants are bounded instead
			match layer_bounds(metadata, layer).filter(is_finite) {
				Some(bounds) => {
					let clipped = clip.map_or(bounds, |clip| Quad::clip(bounds, clip));
					if is_finite(&clipped) {
						add(clipped);
					}
				}
				None => pending.extend(layer.children(metadata).map(|child| (child, clip))),
			}
		}

		combined
	}

	/// Whether the artboard layer clips the content inside it to its bounds.
	fn artboard_clips_content(&self, artboard: LayerNodeIdentifier) -> bool {
		self.document_node(&artboard.to_node(), &[])
			.and_then(|artboard| artboard.inputs.get(ARTBOARD_CLIP_INPUT_INDEX))
			.is_some_and(|clip_input| matches!(clip_input, NodeInput::Value { tagged_value, .. } if tagged_value.clone().deref() == &TaggedValue::Bool(true)))
	}

	pub fn document_bounds_viewport_space(&self, include_artboards: bool) -> Option<[DVec2; 2]> {
		let [min, max] = self.document_bounds_document_space(include_artboards)?;
		let quad = Quad::from_box([min, max]);
		let transformed = self.document_metadata.document_to_viewport * quad;
		Some(transformed.bounding_box())
	}

	/// Calculates the document bounds in document space, expanding layer bounds to include the rendered stroke width and
	/// effects. Used for export so the output canvas captures strokes and shadows that overflow the path geometry.
	pub fn document_bounds_document_space_with_stroke_and_effects(&self, include_artboards: bool) -> Option<[DVec2; 2]> {
		self.document_metadata.document_bounds(include_artboards, true, || {
			self.combined_document_bounds(include_artboards, |metadata, layer| metadata.bounding_box_document_with_stroke_and_effects(layer))
		})
	}

	/// Calculates the selected layer bounds in document space
	pub fn selected_bounds_document_space(&self, include_artboards: bool, network_path: &[NodeId]) -> Option<[DVec2; 2]> {
		let Some(selected_nodes) = self.selected_nodes_in_nested_network(network_path) else {
			log::error!("Could not get selected nodes in shallowest_unique_layers");
			return None;
		};
		selected_nodes
			.selected_layers(&self.document_metadata)
			.filter(|&layer| include_artboards || !self.is_artboard(&layer.to_node(), &[]))
			.filter_map(|layer| self.document_metadata.bounding_box_document(layer))
			.reduce(Quad::combine_bounds)
	}

	/// Calculates the selected layer bounds in document space, expanding layer bounds to include the rendered stroke width
	/// and effects. Used for export so the output canvas captures strokes and shadows that overflow the path geometry.
	pub fn selected_bounds_document_space_with_stroke_and_effects(&self, include_artboards: bool, network_path: &[NodeId]) -> Option<[DVec2; 2]> {
		let Some(selected_nodes) = self.selected_nodes_in_nested_network(network_path) else {
			log::error!("Could not get selected nodes in selected_bounds_document_space_with_stroke_and_effects");
			return None;
		};
		selected_nodes
			.selected_layers(&self.document_metadata)
			.filter(|&layer| include_artboards || !self.is_artboard(&layer.to_node(), &[]))
			.filter_map(|layer| self.document_metadata.bounding_box_document_with_stroke_and_effects(layer))
			.reduce(Quad::combine_bounds)
	}

	/// Layers excluding ones that are children of other layers in the list.
	// TODO: Cache this
	pub fn shallowest_unique_layers(&self, network_path: &[NodeId]) -> impl Iterator<Item = LayerNodeIdentifier> + use<> {
		let mut sorted_layers = if let Some(selected_nodes) = self.selected_nodes_in_nested_network(network_path) {
			selected_nodes
				.selected_layers(self.document_metadata())
				.map(|layer| {
					let mut layer_path = layer.ancestors(&self.document_metadata).collect::<Vec<_>>();
					layer_path.reverse();
					layer_path
				})
				.collect::<Vec<_>>()
		} else {
			log::error!("Could not get selected nodes in shallowest_unique_layers");
			Vec::new()
		};

		// Sorting here creates groups of similar UUID paths
		sorted_layers.sort();
		sorted_layers.dedup_by(|a, b| a.starts_with(b));
		sorted_layers.into_iter().map(|mut path| {
			let layer = path.pop().expect("Path should not be empty");
			assert!(
				layer != LayerNodeIdentifier::ROOT_PARENT,
				"The root parent cannot be selected, so it cannot be a shallowest selected layer"
			);
			layer
		})
	}

	/// The selected layers that can be edited, for a drag to let go of any it holds that no longer are, by being deselected, hidden, or locked partway through it.
	pub fn selected_editable_layers(&self) -> HashSet<LayerNodeIdentifier> {
		self.selected_nodes().selected_visible_and_unlocked_layers(self).collect()
	}

	/// The layers that moving the selection moves: those selected that are visible, unlocked, and not inside another one that's selected.
	pub fn shallowest_movable_layers(&self) -> Vec<LayerNodeIdentifier> {
		let selected = self.selected_nodes();
		let can_move = |&layer: &LayerNodeIdentifier| selected.layer_visible(layer, self) && !selected.layer_locked(layer, self);
		self.shallowest_unique_layers(&[]).filter(can_move).collect()
	}

	pub fn shallowest_unique_layers_sorted(&self, network_path: &[NodeId]) -> Vec<LayerNodeIdentifier> {
		let all_layers_to_group = self.shallowest_unique_layers(network_path).collect::<Vec<_>>();
		// Ensure nodes are grouped in the correct order
		let mut all_layers_to_group_sorted = Vec::new();
		for descendant in LayerNodeIdentifier::ROOT_PARENT.descendants(self.document_metadata()) {
			if all_layers_to_group.contains(&descendant) {
				all_layers_to_group_sorted.push(descendant);
			};
		}
		all_layers_to_group_sorted
	}

	/// Ancestor that is shared by all layers and that is deepest (more nested). Default may be the root. Skips selected non-folder, non-artboard layers
	pub fn deepest_common_ancestor(&self, selected_nodes: &SelectedNodes, network_path: &[NodeId], include_self: bool) -> Option<LayerNodeIdentifier> {
		if !network_path.is_empty() {
			log::error!("Currently can only get deepest common ancestor in the document network");
			return None;
		}
		selected_nodes
			.selected_layers(&self.document_metadata)
			.map(|layer| {
				let mut layer_path = layer.ancestors(&self.document_metadata).collect::<Vec<_>>();
				layer_path.reverse();
				if !include_self || !self.is_artboard(&layer.to_node(), network_path) {
					layer_path.pop();
				}

				layer_path
			})
			.reduce(|mut a, b| {
				a.truncate(a.iter().zip(b.iter()).position(|(&a, &b)| a != b).unwrap_or_else(|| a.len().min(b.len())));
				a
			})
			.and_then(|layer| layer.last().copied())
	}

	/// Gives an iterator to all nodes connected to the given nodes by all inputs (primary or primary + secondary depending on `only_follow_primary` choice), traversing backwards upstream starting from the given node's inputs.
	pub fn upstream_flow_back_from_nodes<'a>(&'a self, node_ids: Vec<NodeId>, network_path: &'a [NodeId], flow_type: FlowType) -> impl Iterator<Item = NodeId> + 'a {
		match self.view(network_path) {
			Ok(view) => view.upstream_flow(node_ids, flow_type),
			Err(error) => {
				log::error!("{error} in upstream_flow_back_from_nodes");
				FlowIter {
					stack: Vec::new(),
					network: self.document_network(),
					network_metadata: &self.network_metadata,
					flow_type: FlowType::UpstreamFlow,
				}
			}
		}
	}

	pub fn upstream_output_connector(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> Option<OutputConnector> {
		let input = self.input_from_connector(input_connector, network_path);
		input.and_then(|input| match input {
			NodeInput::Node { node_id, output_index, .. } => Some(OutputConnector::node(*node_id, *output_index)),
			NodeInput::Import { import_index, .. } => Some(OutputConnector::Import(*import_index)),
			_ => None,
		})
	}

	pub fn input_wires(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> Vec<InputConnector> {
		let mut wires = Vec::new();
		let mut last = *input_connector;
		while let Some(OutputConnector::Node { node_id, .. }) = self.upstream_output_connector(&last, network_path)
			&& self.is_variadic_extend(&node_id, network_path)
		{
			wires.push(InputConnector::node(node_id, variadic_extend::BaseInput));
			last = InputConnector::node(node_id, variadic_extend::NewInput);
		}
		wires.push(last);
		wires.retain(|wire| self.upstream_output_connector(wire, network_path).is_some());
		wires
	}

	pub fn fed_input(&self, wire: &InputConnector, network_path: &[NodeId]) -> InputConnector {
		let reader = |node_id| self.with_outward_wires(network_path, |outward_wires| outward_wires.get(&OutputConnector::primary_output(node_id))?.first().copied())?;
		let hidden = wire.node_id().filter(|node_id| self.is_variadic_extend(node_id, network_path));
		hidden.and_then(reader).map_or(*wire, |reader| self.fed_input(&reader, network_path))
	}

	pub fn drawn_sources(&self, node_id: NodeId, network_path: &[NodeId]) -> Vec<NodeId> {
		if self.is_drawn(&node_id, network_path) {
			return vec![node_id];
		}
		let inputs = self.document_node(&node_id, network_path).into_iter().flat_map(|node| &node.inputs);
		inputs.filter_map(NodeInput::as_node).flat_map(|source| self.drawn_sources(source, network_path)).collect()
	}

	/// In the network `X -> Y -> Z`, `is_node_upstream_of_another_by_primary_flow(Z, X)` returns true.
	pub fn is_node_upstream_of_another_by_horizontal_flow(&self, node: NodeId, network_path: &[NodeId], potentially_upstream_node: NodeId) -> bool {
		self.upstream_flow_back_from_nodes(vec![node], network_path, FlowType::HorizontalFlow)
			.any(|id| id == potentially_upstream_node)
	}

	pub fn from_old_network(old_network: OldNodeNetwork) -> Self {
		let mut node_network = NodeNetwork::default();
		let mut network_metadata = NodeNetworkMetadata::default();
		let mut stack = vec![(Vec::new(), old_network)];
		while let Some((network_path, old_network)) = stack.pop() {
			let Some(location) = node_network.locate(&network_path) else {
				log::error!("Could not locate nested network in from_old_network");
				continue;
			};
			let Some(nested_network) = node_network.located_network_mut(location) else {
				log::error!("Could not get nested network in from_old_network");
				continue;
			};
			nested_network.exports = old_network.exports;
			nested_network.scope_injections = old_network.scope_injections.into_iter().collect();
			let Some(nested_network_metadata) = network_metadata.nested_metadata_mut(location) else {
				log::error!("Could not get nested network in from_old_network");
				continue;
			};
			nested_network_metadata.persistent_metadata.previewing = Previewing::No;
			for (node_id, old_node) in old_network.nodes {
				let mut node = DocumentNode::default();
				let mut node_metadata = DocumentNodeMetadata::default();

				node.inputs = old_node.inputs;
				node.call_argument = old_node.manual_composition.unwrap_or_default();
				node.visible = old_node.visible;
				node.original_location = old_node.original_location;
				node_metadata.persistent_metadata.display_name = old_node.alias;
				node_metadata.persistent_metadata.locked = old_node.locked;
				node_metadata.persistent_metadata.node_type_metadata = if old_node.is_layer {
					NodeTypePersistentMetadata::Layer(LayerPersistentMetadata {
						position: LayerPosition::Absolute(old_node.metadata.position),
					})
				} else {
					NodeTypePersistentMetadata::Node(NodePersistentMetadata {
						position: NodePosition::Absolute(old_node.metadata.position),
					})
				};

				match old_node.implementation {
					OldDocumentNodeImplementation::ProtoNode(protonode) => {
						node.implementation = DocumentNodeImplementation::ProtoNode(protonode);
					}
					OldDocumentNodeImplementation::Network(old_network) => {
						node.implementation = DocumentNodeImplementation::Network(NodeNetwork::default());
						node_metadata.persistent_metadata.network_metadata = Some(NodeNetworkMetadata::default());
						let mut nested_path = network_path.clone();
						nested_path.push(node_id);
						stack.push((nested_path, old_network));
					}
				}

				nested_network.nodes.insert(node_id, node);
				nested_network_metadata.persistent_metadata.node_metadata.insert(node_id, node_metadata);
			}
		}
		Self::from_trees(node_network, network_metadata)
	}
}

#[cfg(test)]
mod tests {
	use crate::messages::portfolio::document::utility_types::misc::GroupFolderType;
	use crate::test_utils::test_prelude::*;
	use graphene_std::vector::style::Stroke;

	#[tokio::test]
	async fn a_group_is_exported_with_its_shapes_strokes() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;

		let layer = editor
			.active_document()
			.metadata()
			.all_layers()
			.find(|layer| !editor.active_document().network_interface.is_artboard(&layer.to_node(), &[]))
			.unwrap();
		editor
			.handle_message(GraphOperationMessage::StrokeSet {
				layer,
				color: Some(Color::BLACK),
				stroke: Stroke::new(20.),
			})
			.await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		let ungrouped = editor.active_document().network_interface.selected_bounds_document_space_with_stroke_and_effects(false, &[]).unwrap();
		let size = ungrouped[1] - ungrouped[0];
		assert!(size.abs_diff_eq(DVec2::splat(120.), 1e-6), "the stroke should add 10 on each side, giving {size}");

		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;
		let grouped = editor.active_document().network_interface.selected_bounds_document_space_with_stroke_and_effects(false, &[]).unwrap();

		assert!(
			ungrouped[0].abs_diff_eq(grouped[0], 1e-6) && ungrouped[1].abs_diff_eq(grouped[1], 1e-6),
			"the group spans {grouped:?} rather than {ungrouped:?}"
		);
	}
}
