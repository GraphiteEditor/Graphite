use super::*;
use graph_ui::geometry::WireEnd;
use graphene_std::vector::misc::dvec2_to_point;
use kurbo::{DEFAULT_ACCURACY, ParamCurve, ParamCurveArclen, ParamCurveNearest};

// Helper functions for mutable getters
impl NodeNetworkInterface {
	pub fn upstream_chain_nodes(&self, network_path: &[NodeId]) -> Vec<NodeId> {
		let Some(selected_nodes) = self.selected_nodes_in_nested_network(network_path) else {
			log::error!("Could not get selected nodes in upstream_chain_nodes");
			return Vec::new();
		};
		let mut all_selected_nodes = selected_nodes.selected_nodes().cloned().collect::<Vec<_>>();
		for selected_node_id in selected_nodes.selected_nodes() {
			if self.is_layer(selected_node_id, network_path) {
				let unique_upstream_chain = self
					.upstream_flow_back_from_nodes(vec![*selected_node_id], network_path, FlowType::HorizontalFlow)
					.skip(1)
					.take_while(|node_id| self.is_chain(node_id, network_path))
					.filter(|upstream_node| all_selected_nodes.iter().all(|new_selected_node| new_selected_node != upstream_node))
					.collect::<Vec<_>>();
				all_selected_nodes.extend(unique_upstream_chain);
			}
		}
		all_selected_nodes
	}

	pub fn set_document_to_viewport_transform(&mut self, transform: DAffine2) {
		self.document_metadata.document_to_viewport = transform;
	}

	pub fn set_animation_state(&mut self, animation_time: f64, autokey: bool) {
		self.document_metadata.animation_time = animation_time;
		self.document_metadata.autokey = autokey;
	}

	pub fn is_eligible_to_be_layer(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		self.query(network_path, "is_eligible_to_be_layer", |view| view.is_eligible_to_be_layer(node_id)).unwrap_or_default()
	}

	pub fn node_graph_ptz(&self, network_path: &[NodeId]) -> Option<&PTZ> {
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in node_graph_ptz_mut");
			return None;
		};
		Some(&network_metadata.persistent_metadata.navigation_metadata.node_graph_ptz)
	}

	pub fn node_graph_ptz_mut(&mut self, network_path: &[NodeId]) -> Option<&mut PTZ> {
		let Some(navigation) = self.navigation_mut(network_path) else {
			log::error!("Could not get nested network_metadata in node_graph_ptz_mut");
			return None;
		};
		Some(&mut navigation.node_graph_ptz)
	}

	/// The first of the node's parts, its body last, that `find` picks something from. Each part is given in node graph space where the node sits in its
	/// grid cell, and an input by its index rather than the row a node draws it in.
	pub(crate) fn find_node_part<R>(&self, node_id: &NodeId, network_path: &[NodeId], mut find: impl FnMut(Part, &PartTarget) -> Option<R>) -> Option<R> {
		self.with_layout(network_path, |layout| {
			layout.find_part(node_id, |geometry, target| {
				let part = match target.part {
					Part::Input(place) => Part::Input(geometry.input_at(place)? as u32),
					part => part,
				};
				find(part, target)
			})
		})
		.flatten()
	}

	/// The node drawn topmost at `click`, in viewport space. Only the nodes whose reach covers it build their exact click targets.
	pub fn node_from_click(&self, click: DVec2, network_path: &[NodeId]) -> Option<NodeId> {
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in node_from_click");
			return None;
		};

		let point = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport.inverse().transform_point2(click);
		let reaching = self.nodes_reaching(point, network_path);
		let clicked_nodes = self.with_layout(network_path, |layout| {
			reaching
				.into_iter()
				.filter(|node_id| layout.geometry(node_id).is_some_and(|geometry| geometry.body().contains(point)))
				.collect::<Vec<_>>()
		})?;
		// Redirect dots are drawn above nodes, which are drawn above layer chains, so the topmost clicked one is found in that order
		let drawing_layer = |node_id: &NodeId| {
			if self.is_redirect_dot(node_id, network_path) {
				0
			} else if self.is_layer(node_id, network_path) {
				2
			} else {
				1
			}
		};
		clicked_nodes.into_iter().min_by_key(drawing_layer)
	}

	pub fn layer_click_target_from_click(&self, click: DVec2, click_target_type: LayerClickTargetTypes, network_path: &[NodeId]) -> Option<NodeId> {
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in visibility_from_click");
			return None;
		};

		let point = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport.inverse().transform_point2(click);

		let wanted = match click_target_type {
			LayerClickTargetTypes::Visibility => Part::Visibility,
			LayerClickTargetTypes::Lock => Part::Lock,
			LayerClickTargetTypes::Grip => Part::Grip,
			LayerClickTargetTypes::Name => Part::Name,
		};

		self.nodes_reaching(point, network_path).into_iter().find(|node_id| {
			self.find_node_part(node_id, network_path, |part, target| (part == wanted && target.contains(point)).then_some(()))
				.is_some()
		})
	}

	/// The dimmed connector for adding an import (or else export) under `point`, given in node graph space, as the index it adds with its center.
	pub fn empty_import_export_connector_at(&self, point: DVec2, is_import: bool, network_path: &[NodeId]) -> Option<(usize, DVec2)> {
		// The same reach as an import (output) or export (input) port's click target
		self.empty_import_export_connectors(is_import, network_path).into_iter().find(|(index, center)| match is_import {
			true => PartTarget::output_port(*center, *index as u32).contains(point),
			false => PartTarget::input_port(*center, *index as u32).contains(point),
		})
	}

	/// The import or export with its name under `point`, given in node graph space.
	pub fn import_export_name_from_point(&self, point: DVec2, network_path: &[NodeId]) -> Option<NetworkConnectorKey> {
		self.import_export_name_bounds(network_path)
			.into_iter()
			.find(|(_, [name_min, name_max])| name_min.cmple(point).all() && point.cmple(*name_max).all())
			.map(|(import_or_export, _)| import_or_export)
	}

	/// The import or export with its drawn label under `point`, given in node graph space, which includes the document graph's own export.
	pub fn import_export_label_from_point(&self, point: DVec2, network_path: &[NodeId]) -> Option<NetworkConnectorKey> {
		self.import_export_label_bounds(network_path)
			.into_iter()
			.find(|(_, [label_min, label_max])| label_min.cmple(point).all() && point.cmple(*label_max).all())
			.map(|(import_or_export, _)| import_or_export)
	}

	/// The input connector for a wire to attach to at this point, which also counts the body of a redirect dot, as its wires attach at its center.
	pub fn input_connector_from_click(&self, click: DVec2, network_path: &[NodeId]) -> Option<InputConnector> {
		self.input_port_from_click(click, network_path)
			.or_else(|| self.redirect_dot_from_click(click, network_path).map(InputConnector::primary_input))
			.filter(|input_connector| !self.is_wired_dot_input(input_connector, network_path))
	}

	/// The output connector for a wire to attach to at this point, which also counts the body of a redirect dot, as its wires attach at its center.
	pub fn output_connector_from_click(&self, click: DVec2, network_path: &[NodeId]) -> Option<OutputConnector> {
		self.output_port_from_click(click, network_path)
			.or_else(|| self.redirect_dot_from_click(click, network_path).map(OutputConnector::primary_output))
	}

	fn redirect_dot_from_click(&self, click: DVec2, network_path: &[NodeId]) -> Option<NodeId> {
		self.node_from_click(click, network_path).filter(|node_id| self.is_redirect_dot(node_id, network_path))
	}

	/// Whether this is the input of a redirect dot that a wire already feeds. A dot is part of its wire rather than a node to rewire,
	/// so that wire is neither picked up from the dot nor replaced by dropping another onto it. Only its output can start or take a wire.
	fn is_wired_dot_input(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> bool {
		input_connector.node_id().is_some_and(|node_id| self.is_redirect_dot(&node_id, network_path)) && self.upstream_output_connector(input_connector, network_path).is_some()
	}

	/// The input fed by a wire passing within `tolerance` of the point (in node graph space), for placing a dot on it. Only wires a dot can bend are found.
	pub fn wire_input_from_point(&self, point: DVec2, tolerance: f64, wire_style: WireStyle, network_path: &[NodeId]) -> Option<InputConnector> {
		let target = dvec2_to_point(point);
		self.node_graph_input_connectors(network_path)
			.into_iter()
			.filter(|input| self.can_bend_wire_into(input, network_path))
			.flat_map(|input| self.input_wires(&input, network_path))
			.filter_map(|input| {
				let (wire, _) = self.vector_wire_from_input(&input, wire_style, network_path)?;
				let distance = wire
					.segments()
					.map(|segment| segment.nearest(target, DEFAULT_ACCURACY).distance_sq.sqrt())
					.fold(f64::INFINITY, f64::min);
				(distance <= tolerance).then_some((input, distance))
			})
			.min_by(|(_, a), (_, b)| a.total_cmp(b))
			.map(|(input, _)| input)
	}

	pub fn can_pick_up_wire_at(&self, wire: &InputConnector, point: DVec2, wire_style: WireStyle, network_path: &[NodeId]) -> bool {
		let Some((path, _)) = self.vector_wire_from_input(wire, wire_style, network_path) else {
			return false;
		};
		let target = dvec2_to_point(point);
		let (mut length, mut pressed) = (0., (f64::INFINITY, 0.));
		for segment in path.segments() {
			let nearest = segment.nearest(target, DEFAULT_ACCURACY);
			if nearest.distance_sq < pressed.0 {
				pressed = (nearest.distance_sq, length + segment.subsegment(0.0..nearest.t).arclen(DEFAULT_ACCURACY));
			}
			length += segment.arclen(DEFAULT_ACCURACY);
		}

		!self.is_wired_dot_input(&self.fed_input(wire, network_path), network_path) && pressed.1 > length / 2.
	}

	/// The input connector with its own click target at this point, which is where a wire is picked up from.
	pub fn input_port_from_click(&self, click: DVec2, network_path: &[NodeId]) -> Option<InputConnector> {
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in input_port_from_click");
			return None;
		};

		let point = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport.inverse().transform_point2(click);
		let covering_dot = self.redirect_dot_from_click(click, network_path);
		self.nodes_reaching(point, network_path)
			.iter()
			.filter(|node_id| covering_dot.is_none_or(|dot| dot == **node_id))
			.filter_map(|node_id| {
				self.find_node_part(node_id, network_path, |part, target| match part {
					Part::Input(index) if target.contains(point) => Some(InputConnector::node_at_index(*node_id, index as usize)),
					_ => None,
				})
			})
			.find(|input_connector| !self.is_wired_dot_input(input_connector, network_path))
			.or_else(|| {
				self.with_import_export_ports(network_path, |import_export_ports| import_export_ports.clicked_input_port_from_point(point).map(InputConnector::Export))
					.flatten()
					.filter(|_| covering_dot.is_none())
			})
	}

	/// The output connector with its own click target at this point, which is where a new wire is dragged out from.
	pub fn output_port_from_click(&self, click: DVec2, network_path: &[NodeId]) -> Option<OutputConnector> {
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in output_port_from_click");
			return None;
		};

		let point = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport.inverse().transform_point2(click);
		// A redirect dot is drawn above everything else, so where it covers other ports, only its own can be pressed
		let covering_dot = self.redirect_dot_from_click(click, network_path);
		self.nodes_reaching(point, network_path)
			.iter()
			.filter(|node_id| covering_dot.is_none_or(|dot| dot == **node_id))
			.filter_map(|node_id| {
				self.find_node_part(node_id, network_path, |part, target| match part {
					Part::Output(index) if target.contains(point) => Some(OutputConnector::node(*node_id, index as usize)),
					_ => None,
				})
			})
			.next()
			.or_else(|| {
				self.with_import_export_ports(network_path, |import_export_ports| {
					import_export_ports.clicked_output_port_from_point(point).map(OutputConnector::Import)
				})
				.flatten()
				.filter(|_| covering_dot.is_none())
			})
	}

	pub fn input_position(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> Option<DVec2> {
		Some(self.input_end(input_connector, network_path)?.position)
	}

	pub fn output_position(&self, output_connector: &OutputConnector, network_path: &[NodeId]) -> Option<DVec2> {
		Some(self.output_end(output_connector, network_path)?.position)
	}

	pub fn input_end(&self, input_connector: &InputConnector, network_path: &[NodeId]) -> Option<WireEnd> {
		match input_connector {
			InputConnector::Node { node_id, input_index } => self.with_layout(network_path, |layout| layout.geometry(node_id)?.input_end(*input_index)).flatten(),
			InputConnector::Export(export_index) => self
				.with_import_export_ports(network_path, |import_export_ports| import_export_ports.input_port_position(*export_index))
				.flatten()
				.map(|position| WireEnd { position, vertical: false }),
		}
	}

	pub fn output_end(&self, output_connector: &OutputConnector, network_path: &[NodeId]) -> Option<WireEnd> {
		match output_connector {
			OutputConnector::Node { node_id, output_index } => self.with_layout(network_path, |layout| layout.geometry(node_id)?.output_end(*output_index)).flatten(),
			OutputConnector::Import(import_index) => self
				.with_import_export_ports(network_path, |import_export_ports| import_export_ports.output_port_position(*import_index))
				.flatten()
				.map(|position| WireEnd { position, vertical: false }),
		}
	}

	/// Get the combined bounding box of the click targets of the selected nodes in the node graph in viewport space
	pub fn selected_nodes_bounding_box_viewport(&self, network_path: &[NodeId]) -> Option<[DVec2; 2]> {
		// Always get the bounding box for nodes in the currently viewed network
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in selected_nodes_bounding_box_viewport");
			return None;
		};
		let node_graph_to_viewport = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport;
		self.selected_nodes_bounding_box(network_path)
			.map(|[a, b]| [node_graph_to_viewport.transform_point2(a), node_graph_to_viewport.transform_point2(b)])
	}

	pub fn selected_layers_artwork_bounding_box_viewport(&self) -> Option<[DVec2; 2]> {
		self.selected_nodes()
			.0
			.iter()
			.filter(|node| self.is_layer(node, &[]))
			.filter_map(|layer| self.document_metadata.bounding_box_viewport(LayerNodeIdentifier::new(*layer, self)))
			.reduce(Quad::combine_bounds)
	}

	pub fn selected_visible_and_unlocked_layers_bounding_box_viewport(&self) -> Option<[DVec2; 2]> {
		let selected_nodes = self.selected_nodes();
		selected_nodes
			.selected_visible_and_unlocked_layers(self)
			.filter_map(|layer| self.document_metadata.bounding_box_viewport(layer))
			.reduce(Quad::combine_bounds)
	}

	/// Get the combined bounding box of the click targets of the selected nodes in the node graph in layer space
	pub fn selected_nodes_bounding_box(&self, network_path: &[NodeId]) -> Option<[DVec2; 2]> {
		let Some(selected_nodes) = self.selected_nodes_in_nested_network(network_path) else {
			log::error!("Could not get selected nodes in selected_nodes_bounding_box_viewport");
			return None;
		};
		selected_nodes
			.selected_nodes()
			.cloned()
			.collect::<Vec<_>>()
			.iter()
			.filter_map(|node_id| self.node_bounding_box(node_id, network_path))
			.reduce(graphene_std::renderer::Quad::combine_bounds)
	}

	/// Gets the bounding box in viewport coordinates for each node in the node graph
	pub fn graph_bounds_viewport_space(&self, network_path: &[NodeId]) -> Option<[DVec2; 2]> {
		let bounds = self.all_nodes_bounding_box(network_path)?;
		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in graph_bounds_viewport_space");
			return None;
		};

		let node_graph_to_viewport = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport;
		Some((node_graph_to_viewport * Quad::from_box(bounds)).bounding_box())
	}

	pub fn has_left_input_wire(&self, node_id: &NodeId, network_path: &[NodeId]) -> bool {
		!self
			.upstream_flow_back_from_nodes(vec![*node_id], network_path, FlowType::HorizontalFlow)
			.skip(1)
			.all(|node_id| self.is_chain(&node_id, network_path))
	}
}
