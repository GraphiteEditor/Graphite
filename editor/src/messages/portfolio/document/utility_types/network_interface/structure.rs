use super::*;
use crate::messages::portfolio::document::graph_operation::transform_utils::get_current_transform;
use crate::messages::portfolio::document::graph_operation::utility_types::ModifyInputsContext;
use crate::messages::portfolio::document::overlays::utility_types::LayerVectorSource;
use crate::messages::portfolio::document::utility_types::document_metadata::{PlacedLayer, PlacementCorrection};
use graphene_std::list::Item;
use graphene_std::renderer::RenderMetadata;
use graphene_std::vector::VectorGeometry;

impl NodeNetworkInterface {
	/// The layer's geometry with the changes its Path node makes, worked out only once until either changes.
	pub fn compute_modified_vector(&self, layer: LayerNodeIdentifier) -> Option<Arc<VectorGeometry>> {
		self.known_once(layer, |known| &known.geometry, || self.make_modified_vector(layer).map(Arc::new))
	}

	/// Whether the layer's local transform applies to the vector edited by its upstream Path node.
	/// It doesn't if a render found the layer's first element to come from a node that isn't upstream of the Path node.
	pub fn local_transform_feeds(&self, layer: LayerNodeIdentifier) -> bool {
		let find = || {
			let metadata = &self.document_metadata;
			let edited_by = self.layer_path_node(layer).filter(|(path_node, _)| metadata.vector_modify.contains_key(path_node));
			let Some(((path_node, _), &source)) = edited_by.zip(metadata.first_element_source_ids.get(&layer.to_node())) else {
				return true;
			};
			let mut upstream = self.upstream_flow_back_from_nodes(vec![path_node], &[], FlowType::HorizontalFlow);
			upstream.any(|upstream| Some(upstream) == source)
		};
		self.known_once(layer, |known| &known.local_transform_feeds, find)
	}

	/// The visible Path node in the layer's chain.
	fn visible_path_node(&self, layer: LayerNodeIdentifier) -> Option<NodeId> {
		let path = DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER);
		let find = || graph_modification_utils::NodeGraphLayer::new(layer, self).upstream_visible_node_id_from_name_in_layer(&path);
		self.known_once(layer, |known| &known.path_node, find)
	}

	/// Gives one of the things known of the layer's geometry, which `find` works out the first time since the network or the metadata changed.
	fn known_once<T: Clone>(&self, layer: LayerNodeIdentifier, which: impl Fn(&ModifiedVector) -> &OnceCell<T>, find: impl FnOnce() -> T) -> T {
		let made_at = (self.revision(), self.document_metadata.generation);
		{
			let mut kept = self.modified_vectors.borrow_mut();
			if kept.made_at != made_at {
				*kept = ModifiedVectors { made_at, ..Default::default() };
			}
			if let Some(known) = kept.by_layer.get(&layer).and_then(|known| which(known).get()) {
				return known.clone();
			}
		}

		// Nothing is borrowed here, since finding one can take asking for another
		let found = find();
		let mut kept = self.modified_vectors.borrow_mut();
		which(kept.by_layer.entry(layer).or_default()).get_or_init(|| found).clone()
	}

	fn make_modified_vector(&self, layer: LayerNodeIdentifier) -> Option<VectorGeometry> {
		if let Some((path_node, modification)) = self.layer_path_node(layer)
			&& let Some(geometry) = self.document_metadata.vector_modify.get(&path_node)
		{
			let mut modified = geometry.clone();
			if let Some(modification) = modification {
				modification.apply(&mut modified.vector, &mut modified.paths);
			}
			return Some(modified);
		}

		if let Some(item) = self.document_metadata.layer_vector_data.get(&layer) {
			return Some(VectorGeometry::from_item(item));
		}

		// A new path that the graph has yet to evaluate where it was placed is only what its Path node adds, as long as nothing feeds into that
		let is_new = self.document_metadata.placed_layers.contains_key(&layer) && !self.document_metadata.is_evaluated(layer);
		let (path_node, modification) = self.layer_path_node(layer).filter(|_| is_new)?;
		let is_fed = self.document_network().nodes.get(&path_node)?.inputs.first().is_some_and(|input| input.as_node().is_some());
		let modification = modification.filter(|_| !is_fed)?;
		let mut added = VectorGeometry::default();
		modification.apply(&mut added.vector, &mut added.paths);
		Some(added)
	}

	/// Whether the point in document space is on a click target of the layer or, for a group, any descendant.
	/// Tools ask what's under the pointer several times in a row, so the answers for one point are kept.
	pub fn is_point_on(&self, layer: LayerNodeIdentifier, point: DVec2) -> bool {
		let metadata = &self.document_metadata;
		if metadata.hit_through(layer).next().is_none() {
			return self.is_point_on_own_targets(layer, point);
		}

		let find = || self.is_point_on_own_targets(layer, point) || metadata.hit_through(layer).any(|child| self.is_point_on(child, point));
		self.point_hit_once(layer, point, |hits| &mut hits.groups, find)
	}

	/// Whether the point in document space is on a click target of the layer or of anything inside it. That counts what the layer isn't hit by itself,
	/// such as the operands of a Boolean operation, so a search can pass over all of it if not.
	pub fn is_point_within(&self, layer: LayerNodeIdentifier, point: DVec2) -> bool {
		let metadata = &self.document_metadata;
		if !layer.has_children(metadata) {
			return self.is_point_on_own_targets(layer, point);
		}

		let find = || self.is_point_on_own_targets(layer, point) || layer.children(metadata).any(|child| self.is_point_within(child, point));
		self.point_hit_once(layer, point, |hits| &mut hits.within, find)
	}

	fn is_point_on_own_targets(&self, layer: LayerNodeIdentifier, point: DVec2) -> bool {
		let Some(targets) = self.document_metadata.click_targets.get(&layer) else { return false };

		// Most layers are nowhere near the point, which is as quick to tell again as to look up
		let to_document = self.document_metadata.transform_to_document(layer);
		if !targets.iter().any(|target| target.may_intersect_point(point, to_document)) {
			return false;
		}

		let find = || targets.iter().any(|target| target.intersect_point(point, to_document));
		self.point_hit_once(layer, point, |hits| &mut hits.own, find)
	}

	/// Gives one of the things known of the point and the layer, which `find` works out the first time since the point, the layers, or the view changed.
	fn point_hit_once(&self, layer: LayerNodeIdentifier, point: DVec2, which: impl Fn(&mut PointHits) -> &mut HashMap<LayerNodeIdentifier, bool>, find: impl FnOnce() -> bool) -> bool {
		let asked_with = (point, self.document_metadata.generation, self.document_metadata.document_to_viewport);
		{
			let mut kept = self.point_hits.borrow_mut();
			if kept.asked_with != asked_with {
				*kept = PointHits { asked_with, ..Default::default() };
			}
			if let Some(&hit) = which(&mut kept).get(&layer) {
				return hit;
			}
		}

		// Nothing is borrowed here, since a group asks about the layers inside it
		let hit = find();
		which(&mut self.point_hits.borrow_mut()).insert(layer, hit);
		hit
	}

	/// The visible Path node in a layer's chain, which the Pen and Path tools edit, and the changes to its incoming geometry it stores.
	pub fn layer_path_node(&self, layer: LayerNodeIdentifier) -> Option<(NodeId, Option<&graphene_std::vector::VectorModification>)> {
		let path_node = self.visible_path_node(layer)?;

		let input = self.document_network().nodes.get(&path_node).and_then(|node: &DocumentNode| node.inputs.get(1));
		let modification = input.and_then(|input| input.as_value()).and_then(|value| match value {
			TaggedValue::VectorModification(modification) => Some(&**modification),
			_ => None,
		});

		Some((path_node, modification))
	}

	/// The source of [`Self::compute_modified_vector`] and the layer's transform, so overlays can look them up in the render.
	pub fn layer_vector_source(&self, layer: LayerNodeIdentifier) -> LayerVectorSource {
		let local_transform_feeds = self.local_transform_feeds(layer);

		LayerVectorSource {
			layer,
			path_node: self.visible_path_node(layer),
			local_transform_feeds,
			layer_to_viewport: self.document_metadata.transform_to_viewport_given_feeds(layer, local_transform_feeds, self),
		}
	}

	/// The vector geometry an upstream Path node would surface for editing.
	/// This is the result of `compute_modified_vector`, but only if a visible 'Path' node is actually upstream.
	/// Useful for tool overlays and snap target collection usages that want to match the Path tool's view
	/// (e.g. the pre-solidified centerline for a Solidify Stroke layer) and otherwise do nothing.
	pub fn upstream_path_node_vector(&self, layer: LayerNodeIdentifier) -> Option<Arc<VectorGeometry>> {
		self.visible_path_node(layer)?;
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

		// A placed layer can be out of the structure for a moment as another is put on top of it, so only its deletion ends that
		let mut placed_layers = std::mem::take(&mut self.document_metadata.placed_layers);
		placed_layers.retain(|layer, _| self.document_network().nodes.contains_key(&layer.to_node()));
		self.document_metadata.placed_layers = placed_layers;

		// Only load structure if there is a root node
		let Some(root_node) = self.root_node(&[]) else { return };

		let mut awaiting_stacks = vec![(root_node.node_id, LayerNodeIdentifier::ROOT_PARENT)];
		while let Some((stack_node_id, parent_layer_node)) = awaiting_stacks.pop() {
			let mut children = Vec::new();
			for current_node_id in self.upstream_flow_back_from_nodes(vec![stack_node_id], &[], FlowType::PrimaryFlow) {
				if !self.is_layer(&current_node_id, &[]) {
					continue;
				}
				let current_layer_node = LayerNodeIdentifier::new(current_node_id, self);
				if self.document_metadata.structure.contains_key(&current_layer_node) || children.contains(&current_layer_node) {
					continue;
				}
				children.push(current_layer_node);
				let content = InputConnector::node_at_index(current_node_id, LAYER_SECONDARY_INPUT_INDEX);
				if let Some(content_node_id) = self.upstream_output_connector(&content, &[]).and_then(|output| output.node_id()) {
					awaiting_stacks.push((content_node_id, current_layer_node));
				}
			}
			for child in children {
				parent_layer_node.push_child(&mut self.document_metadata, child);
			}
		}

		let nodes: HashSet<NodeId> = self.document_network().nodes.keys().cloned().collect::<HashSet<_>>();

		self.document_metadata.upstream_footprints.retain(|node, _| nodes.contains(node));
		self.document_metadata.local_transforms.retain(|node, _| nodes.contains(node));
		self.document_metadata.vector_modify.retain(|node, _| nodes.contains(node));
		self.document_metadata.click_targets.retain(|layer, _| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.outlines.retain(|layer, _| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.text_frames.retain(|layer, _| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.group_layers.retain(|layer| self.document_metadata.structure.contains_key(layer));
		self.document_metadata.reset_composed_targets();
		self.refresh_placed_layers();
	}

	/// Update the cached transforms of the layers, which a render made with the given view reported
	pub fn update_transforms(&mut self, upstream_footprints: HashMap<NodeId, Footprint>, local_transforms: HashMap<NodeId, DAffine2>, document_to_viewport: DAffine2) {
		self.document_metadata.mark_changed();
		self.document_metadata.upstream_footprints = upstream_footprints;
		self.document_metadata.local_transforms = local_transforms;
		self.document_metadata.rendered_document_to_viewport = document_to_viewport;
	}

	/// Notes that a layer was put where its Transform node now has it, which its transforms are read from until [`Self::forget_placed_layer`].
	pub fn place_layer(&mut self, layer: LayerNodeIdentifier, parent_to_document: DAffine2, correction: PlacementCorrection) {
		let to_document = parent_to_document;
		self.document_metadata.placed_layers.insert(
			layer,
			PlacedLayer {
				parent_to_document,
				to_document,
				correction,
			},
		);
		self.refresh_placed_layers();
	}

	/// Reads where the placed layers are from their Transform nodes again, after an edit that may have changed those.
	pub fn refresh_placed_layers(&mut self) {
		if self.document_metadata.placed_layers.is_empty() {
			return;
		}

		let identifier = DefinitionIdentifier::ProtoNode(graphene_std::transform_nodes::transform::IDENTIFIER);
		let mut placed_layers = std::mem::take(&mut self.document_metadata.placed_layers);
		for (&layer, placed) in &mut placed_layers {
			let transform_node = ModifyInputsContext::locate_node_in_layer_chain(&identifier, layer, self).and_then(|node| self.document_node(&node, &[]));
			let local_transform = transform_node.map_or(DAffine2::IDENTITY, |node| get_current_transform(&node.inputs));
			placed.to_document = placed.parent_to_document * local_transform;
		}
		self.document_metadata.placed_layers = placed_layers;
		self.document_metadata.mark_changed();
	}

	/// The placed layers that a render has now reported the transforms of.
	pub fn evaluated_placed_layers(&self) -> Vec<LayerNodeIdentifier> {
		let placed_layers = self.document_metadata.placed_layers.keys().copied();
		placed_layers.filter(|&layer| self.document_metadata.is_evaluated(layer)).collect()
	}

	/// Goes back to reading the layer's transforms from what renders report, now that one has evaluated it where it was placed.
	pub fn forget_placed_layer(&mut self, layer: LayerNodeIdentifier) {
		if self.document_metadata.placed_layers.remove(&layer).is_some() {
			self.document_metadata.mark_changed();
		}
	}

	/// Forgets every placed layer, for a snapshot from history, which was taken before the renders since.
	pub fn forget_placed_layers(&mut self) {
		self.document_metadata.placed_layers.clear();
		self.document_metadata.mark_changed();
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

	/// Gives a copied document, which starts without any layer metadata, the bounds of its layers from a render made in document space.
	pub fn load_bounds_from_document_render(&mut self, render: RenderMetadata) {
		self.load_structure();

		let click_targets = self.keyed_by_layer(render.click_targets);
		let group_layers = self.keyed_by_layer(render.group_layers.into_iter().map(|layer| (layer, ())).collect()).into_keys().collect();
		let outlines = self.keyed_by_layer(render.outlines);
		let vector_data = self.keyed_by_layer(render.vector_data);
		let appearance_attributes = self.keyed_by_layer(render.appearance_attributes);
		let effects_reach = self.keyed_by_layer(render.effects_reach);
		let effects_frames = self.keyed_by_layer(render.effects_frames);

		self.document_metadata.document_to_viewport = DAffine2::IDENTITY;
		self.update_transforms(render.upstream_footprints, render.local_transforms, DAffine2::IDENTITY);
		self.update_click_targets(click_targets, group_layers);
		self.update_outlines(outlines);
		self.update_vector_data(vector_data);
		self.update_appearance_attributes(appearance_attributes);
		self.update_effects_reach(effects_reach, effects_frames);
	}

	/// Keeps only the entries for the document's layers.
	fn keyed_by_layer<T>(&self, entries: HashMap<NodeId, T>) -> HashMap<LayerNodeIdentifier, T> {
		entries
			.into_iter()
			.filter(|(node_id, _)| self.document_network().nodes.contains_key(node_id) && self.is_layer(node_id, &[]))
			.map(|(node_id, entry)| (LayerNodeIdentifier::new(node_id, self), entry))
			.collect()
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
