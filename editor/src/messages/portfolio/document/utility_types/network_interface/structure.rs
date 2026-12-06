use super::*;
use crate::messages::portfolio::document::overlays::utility_types::LayerVectorSource;
use graphene_std::list::Item;
use graphene_std::vector::VectorGeometry;

impl NodeNetworkInterface {
	pub fn compute_modified_vector(&self, layer: LayerNodeIdentifier) -> Option<VectorGeometry> {
		if let Some((path_node, modification)) = self.layer_path_node(layer)
			&& let Some(geometry) = self.document_metadata.vector_modify.get(&path_node)
		{
			let mut modified = geometry.clone();
			if let Some(modification) = modification {
				modification.apply(&mut modified.vector, &mut modified.paths);
			}
			return Some(modified);
		}

		self.document_metadata.layer_vector_data.get(&layer).map(|item| VectorGeometry::from_item(item))
	}

	/// The visible Path node in a layer's chain, which the Pen and Path tools edit, and the changes to its incoming geometry it stores.
	pub fn layer_path_node(&self, layer: LayerNodeIdentifier) -> Option<(NodeId, Option<&graphene_std::vector::VectorModification>)> {
		let graph_layer = graph_modification_utils::NodeGraphLayer::new(layer, self);
		let path_node = graph_layer.upstream_visible_node_id_from_name_in_layer(&DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER))?;

		let input = self.document_network().nodes.get(&path_node).and_then(|node: &DocumentNode| node.inputs.get(1));
		let modification = input.and_then(|input| input.as_value()).and_then(|value| match value {
			TaggedValue::VectorModification(modification) => Some(&**modification),
			_ => None,
		});

		Some((path_node, modification))
	}

	/// The source of [`Self::compute_modified_vector`] and the layer's transform, so overlays can look them up in the render.
	pub fn layer_vector_source(&self, layer: LayerNodeIdentifier) -> LayerVectorSource {
		let graph_layer = graph_modification_utils::NodeGraphLayer::new(layer, self);
		let local_transform_feeds = self.document_metadata.local_transform_feeds(layer, self);

		LayerVectorSource {
			layer,
			path_node: graph_layer.upstream_visible_node_id_from_name_in_layer(&DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER)),
			local_transform_feeds,
			layer_to_viewport: self.document_metadata.transform_to_viewport_including_local(layer, local_transform_feeds),
		}
	}

	/// The vector geometry an upstream Path node would surface for editing.
	/// This is the result of `compute_modified_vector`, but only if a visible 'Path' node is actually upstream.
	/// Useful for tool overlays and snap target collection usages that want to match the Path tool's view
	/// (e.g. the pre-solidified centerline for a Solidify Stroke layer) and otherwise do nothing.
	pub fn upstream_path_node_vector(&self, layer: LayerNodeIdentifier) -> Option<VectorGeometry> {
		let graph_layer = graph_modification_utils::NodeGraphLayer::new(layer, self);
		graph_layer.upstream_visible_node_id_from_name_in_layer(&DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER))?;
		self.compute_modified_vector(layer)
	}

	/// Outline targets for the Select tool's hover/selection overlay, mirroring the Path tool's view.
	/// Returns `Some` when an upstream Path node exists so the outline matches what the Path tool edits
	/// (e.g. the pre-solidified centerline for a Solidify Stroke layer); returns `None` otherwise so the
	/// caller can fall back to the layer's recorded `outlines`/`click_targets`.
	pub fn path_aware_outline_targets(&self, layer: LayerNodeIdentifier) -> Option<Vec<ClickTargetType>> {
		self.upstream_path_node_vector(layer).map(|vector| vector_outline_targets(&vector))
	}

	/// Loads the structure of layer nodes from a node graph.
	pub fn load_structure(&mut self) {
		self.document_metadata.mark_changed();
		self.document_metadata.structure = HashMap::from_iter([(LayerNodeIdentifier::ROOT_PARENT, NodeRelations::default())]);

		// Only load structure if there is a root node
		let Some(root_node) = self.root_node(&[]) else { return };

		let Some(first_root_layer) = self
			.upstream_flow_back_from_nodes(vec![root_node.node_id], &[], FlowType::PrimaryFlow)
			.find_map(|node_id| if self.is_layer(&node_id, &[]) { Some(LayerNodeIdentifier::new(node_id, self)) } else { None })
		else {
			return;
		};
		// Should refer to output node
		let mut awaiting_horizontal_flow = vec![(first_root_layer.to_node(), first_root_layer)];
		let mut awaiting_primary_flow = vec![];

		while let Some((horizontal_root_node_id, mut parent_layer_node)) = awaiting_horizontal_flow.pop() {
			let horizontal_flow_iter = self.upstream_flow_back_from_nodes(vec![horizontal_root_node_id], &[], FlowType::HorizontalFlow);
			let mut children = Vec::new();

			// Special handling for the root layer, since it should not be skipped
			if horizontal_root_node_id == first_root_layer.to_node() {
				for current_node_id in horizontal_flow_iter {
					if self.is_layer(&current_node_id, &[]) {
						let current_layer_node = LayerNodeIdentifier::new(current_node_id, self);
						if !self.document_metadata.structure.contains_key(&current_layer_node) {
							if current_node_id == first_root_layer.to_node() {
								awaiting_primary_flow.push((current_node_id, LayerNodeIdentifier::ROOT_PARENT));
								children.push((LayerNodeIdentifier::ROOT_PARENT, current_layer_node));
							} else {
								awaiting_primary_flow.push((current_node_id, parent_layer_node));
								children.push((parent_layer_node, current_layer_node));
							}
							parent_layer_node = current_layer_node;
						}
					}
				}
			} else {
				// Skip the horizontal_root_node_id node
				for current_node_id in horizontal_flow_iter.skip(1) {
					if self.is_layer(&current_node_id, &[]) {
						let current_layer_node = LayerNodeIdentifier::new(current_node_id, self);
						if !self.document_metadata.structure.contains_key(&current_layer_node) {
							awaiting_primary_flow.push((current_node_id, parent_layer_node));
							children.push((parent_layer_node, current_layer_node));
							parent_layer_node = current_layer_node;
						}
					}
				}
			}

			for (parent, child) in children {
				parent.push_child(&mut self.document_metadata, child);
			}

			while let Some((primary_root_node_id, parent_layer_node)) = awaiting_primary_flow.pop() {
				let primary_flow_iter = self.upstream_flow_back_from_nodes(vec![primary_root_node_id], &[], FlowType::PrimaryFlow);
				// Skip the primary_root_node_id node
				let mut children = Vec::new();
				for current_node_id in primary_flow_iter.skip(1) {
					if self.is_layer(&current_node_id, &[]) {
						// Create a new layer for the top of each stack, and add it as a child to the previous parent
						let current_layer_node = LayerNodeIdentifier::new(current_node_id, self);
						if !self.document_metadata.structure.contains_key(&current_layer_node) {
							children.push(current_layer_node);

							// The layer nodes for the horizontal flow is itself
							awaiting_horizontal_flow.push((current_node_id, current_layer_node));
						}
					}
				}
				for child in children {
					parent_layer_node.push_child(&mut self.document_metadata, child);
				}
			}
		}

		let nodes: HashSet<NodeId> = self.document_network().nodes.keys().cloned().collect::<HashSet<_>>();

		self.document_metadata.upstream_footprints.retain(|node, _| nodes.contains(node));
		self.document_metadata.local_transforms.retain(|node, _| nodes.contains(node));
		self.document_metadata.vector_modify.retain(|node, _| nodes.contains(node));
		self.document_metadata.footprint_areas.retain(|node, _| nodes.contains(node));
		self.document_metadata.click_targets.retain(|layer, _| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.outlines.retain(|layer, _| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.text_frames.retain(|layer, _| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.group_layers.retain(|layer| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.reset_composed_targets();
	}

	/// Update the cached transforms of the layers, which a render made with the given view reported
	pub fn update_transforms(&mut self, upstream_footprints: HashMap<NodeId, Footprint>, local_transforms: HashMap<NodeId, DAffine2>, document_to_viewport: DAffine2) {
		self.document_metadata.mark_changed();
		self.document_metadata.upstream_footprints = upstream_footprints;
		self.document_metadata.local_transforms = local_transforms;
		self.document_metadata.rendered_document_to_viewport = document_to_viewport;
	}

	/// Update the cached first item's source id of the layers
	pub fn update_first_element_source_id(&mut self, new: HashMap<NodeId, Option<NodeId>>) {
		self.document_metadata.mark_changed();
		self.document_metadata.first_element_source_ids = new;
	}

	/// Update the cached click targets of the layers and the set of group layers
	pub fn update_click_targets(&mut self, new_click_targets: HashMap<LayerNodeIdentifier, Vec<Arc<ClickTarget>>>, new_group_layers: HashSet<LayerNodeIdentifier>) {
		self.document_metadata.click_targets = new_click_targets;
		self.document_metadata.group_layers = new_group_layers;
		self.document_metadata.mark_changed();
	}

	/// Update the cached source-geometry outline targets of the layers
	pub fn update_outlines(&mut self, new_outlines: HashMap<LayerNodeIdentifier, Vec<Arc<ClickTarget>>>) {
		self.document_metadata.mark_changed();
		self.document_metadata.outlines = new_outlines;
	}

	/// Update the cached per-layer 'Text' node text frames in row-local space (as `DAffine2`
	/// mapping the unit square onto the frame).
	pub fn update_text_frames(&mut self, new_text_frames: HashMap<LayerNodeIdentifier, DAffine2>) {
		self.document_metadata.text_frames = new_text_frames;
	}

	/// Update the cached clip targets of the layers
	pub fn update_clip_targets(&mut self, new_clip_targets: HashSet<NodeId>) {
		self.document_metadata.clip_targets = new_clip_targets;
	}

	/// Update the vector modify of the layers
	pub fn update_vector_modify(&mut self, new_vector_modify: HashMap<NodeId, VectorGeometry>) {
		self.document_metadata.mark_changed();
		self.document_metadata.vector_modify = new_vector_modify;
	}

	/// Update the cached document space areas of the nodes with a footprint input
	pub fn update_footprint_areas(&mut self, new_footprint_areas: HashMap<NodeId, DAffine2>) {
		self.document_metadata.footprint_areas = new_footprint_areas;
	}

	/// Update the layer vector data (for layers without Path nodes)
	pub fn update_vector_data(&mut self, new_layer_vector_data: HashMap<LayerNodeIdentifier, Arc<Item<Vector>>>) {
		self.document_metadata.mark_changed();
		self.document_metadata.layer_vector_data = new_layer_vector_data;
	}

	/// Update the per-layer `ATTR_APPEARANCE` snapshot.
	pub fn update_appearance_attributes(&mut self, new_layer_appearance_attributes: HashMap<LayerNodeIdentifier, Arc<Appearance>>) {
		self.document_metadata.layer_appearance_attributes = new_layer_appearance_attributes;
	}

	/// Update how far each layer's effects paint past its content, and the frames they paint anywhere in.
	pub fn update_effects_reach(&mut self, new_layer_effects_reach: HashMap<LayerNodeIdentifier, f64>, new_layer_effects_frames: HashMap<LayerNodeIdentifier, [DVec2; 2]>) {
		self.document_metadata.mark_changed();
		self.document_metadata.layer_effects_reach = new_layer_effects_reach;
		self.document_metadata.layer_effects_frames = new_layer_effects_frames;
	}
}

/// The vector's paths combined into one outline target, followed by a target for each free point.
pub fn vector_outline_targets(vector: &VectorGeometry) -> Vec<ClickTargetType> {
	let mut targets = Vec::new();
	let mut combined = BezPath::new();
	for bezpath in vector.stroke_bezpath_iter() {
		combined.extend(bezpath.elements().iter().copied());
	}
	if !combined.is_empty() {
		targets.push(ClickTargetType::Path(combined));
	}

	for (point_id, position) in vector.free_points() {
		targets.push(ClickTargetType::FreePoint(FreePoint::new(point_id, position)));
	}

	targets
}
