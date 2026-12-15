//! Geometry of the node graph: where a node's body, ports and handles sit in node graph space.
//!
//! Derived from the grid model in `layout`, never the other way round. These are pure computations;
//! the caller decides whether to cache the result.

use super::*;
use graph_ui::label_width;
use graph_ui::metrics::{LAYER_GRIP_WIDTH, LAYER_NAME_LEFT};
use graph_ui::network_connector::{NetworkConnectorKind, network_connector_name_box, network_connector_row_offset};

impl NodeNetworkInterface {
	/// The areas covered by the names beside each import and export port of a subgraph, which can be dragged to reorder them.
	pub fn import_export_name_bounds(&self, network_path: &[NodeId]) -> Vec<(NetworkConnectorKey, [DVec2; 2])> {
		if network_path.is_empty() {
			return Vec::new();
		}

		self.import_export_label_bounds(network_path)
	}

	/// The bounds of each import's and export's name as drawn, which also covers the document graph's own export, labeled "Canvas" but not renamed or reordered.
	pub fn import_export_label_bounds(&self, network_path: &[NodeId]) -> Vec<(NetworkConnectorKey, [DVec2; 2])> {
		let Some((import_centers, export_centers)) = self.with_import_export_ports(network_path, |import_exports| {
			let import_centers: Vec<_> = import_exports
				.output_ports()
				.filter_map(|(index, _)| Some((*index, import_exports.output_port_position(*index)?)))
				.collect();
			let export_centers: Vec<_> = import_exports
				.input_ports()
				.filter_map(|(index, _)| Some((*index, import_exports.input_port_position(*index)?)))
				.collect();
			(import_centers, export_centers)
		}) else {
			return Vec::new();
		};

		let imports = import_centers.into_iter().map(|(import_index, center)| {
			let name_width = label_width(&self.displayed_import_name(import_index, network_path));
			(NetworkConnectorKey::Import(import_index), network_connector_name_box(NetworkConnectorKind::Import, center, name_width))
		});
		let exports = export_centers.into_iter().map(|(export_index, center)| {
			let name_width = label_width(&self.displayed_export_name(export_index, network_path));
			(NetworkConnectorKey::Export(export_index), network_connector_name_box(NetworkConnectorKind::Export, center, name_width))
		});
		imports.chain(exports).collect()
	}

	/// A port for each import and export of the network, placed down the left and right edges.
	pub(super) fn compute_import_export_ports(&self, network_path: &[NodeId]) -> Option<Ports> {
		let Some(import_export_position) = self.import_export_position(network_path) else {
			log::error!("Could not get import_export_position");
			return None;
		};
		let network = self.nested_network(network_path)?;
		let mut import_export_ports = Ports::new();

		if !network_path.is_empty() {
			let import_start_index = if self.hidden_primary_import(network_path) { 1 } else { 0 };
			for import_index in import_start_index..self.number_of_imports(network_path) {
				import_export_ports.insert_output_port_at_center(import_index, import_export_position.0.as_dvec2() + DVec2::new(0., network_connector_row_offset(import_index)));
			}
		}

		let export_start_index = if self.hidden_primary_export(network_path) { 1 } else { 0 };
		for export_index in export_start_index..network.exports.len() {
			import_export_ports.insert_input_port_at_center(export_index, import_export_position.1.as_dvec2() + DVec2::new(0., network_connector_row_offset(export_index)));
		}

		Some(import_export_ports)
	}

	/// The dimmed connectors a subgraph shows for adding an import (or else export), as the index each one adds with its center. One fills the primary's place
	/// while it's empty, and one sits an extra grid cell below the last row so it isn't mistaken for an unnamed one.
	pub fn empty_import_export_connectors(&self, is_import: bool, network_path: &[NodeId]) -> Vec<(usize, DVec2)> {
		if network_path.is_empty() || self.is_read_only(network_path) {
			return Vec::new();
		}
		let Some((import_position, export_position)) = self.import_export_position(network_path) else {
			return Vec::new();
		};
		let first_row_center = if is_import { import_position } else { export_position }.as_dvec2();

		let count = if is_import { self.number_of_imports(network_path) } else { self.number_of_exports(network_path) };
		let primary_hidden = if is_import {
			self.hidden_primary_import(network_path)
		} else {
			self.hidden_primary_export(network_path)
		};

		let mut connectors = Vec::new();
		if count == 0 || primary_hidden {
			connectors.push((0, first_row_center));
		}
		let next_index = count.max(1);
		connectors.push((next_index, first_row_center + DVec2::new(0., network_connector_row_offset(next_index) + GRID_SIZE as f64)));
		connectors
	}

	/// Where an import (or else an export) dragged to height `y` in node graph space would be dropped, as the index it's moved before.
	/// Index 0 takes the primary's place.
	pub fn import_export_drop_position(&self, y: f64, is_import: bool, network_path: &[NodeId]) -> Option<usize> {
		let (import_position, export_position) = self.import_export_position(network_path)?;
		let first_row_center = if is_import { import_position.y } else { export_position.y } as f64;
		let row_count = if is_import { self.number_of_imports(network_path) } else { self.number_of_exports(network_path) };

		// Above the separator, centered in the gap under the first row, it takes the primary's place.
		// Below it, it goes before the first secondary row below the pointer, or after the last.
		if y < first_row_center + GRID_SIZE as f64 {
			return Some(0);
		}
		Some((1..row_count).find(|&row| first_row_center + network_connector_row_offset(row) > y).unwrap_or(row_count))
	}

	/// The width of a layer in grid units, which covers its thumbnail, its name and its icons, and the width of its name. Cached
	/// because measuring the name's text is slow.
	pub(super) fn compute_layer_width(&self, node_id: &NodeId, network_path: &[NodeId]) -> (u32, f64) {
		let layer_text = self.display_name(node_id, network_path);

		let text_width = label_width(&layer_text);

		let grip_padding = 4.;
		let lock_icon_width = if self.is_locked(node_id, network_path) { GRID_SIZE as f64 } else { 0. };
		let icon_overhang_width = GRID_SIZE as f64 / 2.;

		let layer_width_pixels = LAYER_NAME_LEFT + text_width + grip_padding + LAYER_GRIP_WIDTH + lock_icon_width + icon_overhang_width;
		(((layer_width_pixels / 24.).ceil() as u32).max(8), text_width)
	}
	pub fn import_export_position(&self, network_path: &[NodeId]) -> Option<(IVec2, IVec2)> {
		let Some(all_nodes_bounding_box) = self.all_nodes_bounding_box(network_path) else {
			log::error!("Could not get all nodes bounding box in import_export_position");
			return None;
		};
		// Horizontally, the imports and exports keep their distance from the sides of the nodes, but only a grid cell from a redirect dot
		let Some(clearance) = self.import_export_clearance(network_path) else {
			log::error!("Could not get the import and export clearance in import_export_position");
			return None;
		};
		let Some(network) = self.nested_network(network_path) else {
			log::error!("Could not get current network in import_export_position");
			return None;
		};

		let Some(network_metadata) = self.network_metadata(network_path) else {
			log::error!("Could not get nested network_metadata in import_export_position");
			return None;
		};
		let node_graph_to_viewport = network_metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport;
		let target_viewport_top_left = DVec2::new(IMPORTS_TO_LEFT_EDGE_PIXEL_GAP as f64, IMPORTS_TO_TOP_EDGE_PIXEL_GAP as f64);

		let node_graph_pixel_offset_top_left = node_graph_to_viewport.inverse().transform_point2(target_viewport_top_left);

		// A 5x5 grid offset from the top left corner
		let node_graph_grid_space_offset_top_left = node_graph_to_viewport.inverse().transform_point2(DVec2::ZERO) + DVec2::new(5. * GRID_SIZE as f64, 4. * GRID_SIZE as f64);

		// The inner bound of the import is the highest/furthest left of the two offsets
		let top_left_inner_bound = DVec2::new(
			node_graph_pixel_offset_top_left.x.min(node_graph_grid_space_offset_top_left.x),
			node_graph_pixel_offset_top_left.y.min(node_graph_grid_space_offset_top_left.y),
		);

		let offset_from_top_left = if network
			.exports
			.first()
			.is_some_and(|export| export.as_node().is_some_and(|export_node| self.is_layer(&export_node, network_path)))
		{
			DVec2::new(-4. * GRID_SIZE as f64, -2. * GRID_SIZE as f64)
		} else {
			DVec2::new(-4. * GRID_SIZE as f64, 0.)
		};

		let bounding_box_top_left = DVec2::new(
			clearance.import_limit(offset_from_top_left.x),
			(all_nodes_bounding_box[0].y / 24. + 0.5).floor() * 24. + offset_from_top_left.y,
		);
		let import_top_left = DVec2::new(top_left_inner_bound.x.min(bounding_box_top_left.x), top_left_inner_bound.y.min(bounding_box_top_left.y));
		let rounded_import_top_left = DVec2::new((import_top_left.x / 24.).round() * 24., (import_top_left.y / 24.).round() * 24.);

		let viewport_width = network_metadata.persistent_metadata.navigation_metadata.node_graph_width;

		let target_viewport_top_right = DVec2::new(viewport_width - EXPORTS_TO_RIGHT_EDGE_PIXEL_GAP as f64, EXPORTS_TO_TOP_EDGE_PIXEL_GAP as f64);

		// An offset from the right edge in viewport pixels
		let node_graph_pixel_offset_top_right = node_graph_to_viewport.inverse().transform_point2(target_viewport_top_right);

		// A 5x5 grid offset from the right corner
		let node_graph_grid_space_offset_top_right = node_graph_to_viewport.inverse().transform_point2(DVec2::new(viewport_width, 0.)) + DVec2::new(-5. * GRID_SIZE as f64, 4. * GRID_SIZE as f64);

		// The inner bound of the export is the highest/furthest right of the two offsets.
		// When zoomed out this keeps it a constant grid space away from the edge, but when zoomed in it prevents the exports from getting too far in
		let top_right_inner_bound = DVec2::new(
			node_graph_pixel_offset_top_right.x.max(node_graph_grid_space_offset_top_right.x),
			node_graph_pixel_offset_top_right.y.min(node_graph_grid_space_offset_top_right.y),
		);

		let offset_from_top_right = if network
			.exports
			.first()
			.is_some_and(|export| export.as_node().is_some_and(|export_node| self.is_layer(&export_node, network_path)))
		{
			DVec2::new(2. * GRID_SIZE as f64, -2. * GRID_SIZE as f64)
		} else {
			DVec2::new(4. * GRID_SIZE as f64, 0.)
		};

		let bounding_box_top_right = DVec2::new(
			clearance.export_limit(offset_from_top_right.x),
			(all_nodes_bounding_box[0].y / 24. + 0.5).floor() * 24. + offset_from_top_right.y,
		);
		let export_top_right = DVec2::new(top_right_inner_bound.x.max(bounding_box_top_right.x), top_right_inner_bound.y.min(bounding_box_top_right.y));
		let rounded_export_top_right = DVec2::new((export_top_right.x / 24.).round() * 24., (export_top_right.y / 24.).round() * 24.);

		Some((rounded_import_top_left.as_ivec2(), rounded_export_top_right.as_ivec2()))
	}
}
