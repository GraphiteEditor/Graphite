use epaint::{Pos2, Vec2, vec2};
use graph_craft::document::NodeId;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::portfolio::document::node_graph::graph_ui::GraphNameField;
use graphite_editor::messages::portfolio::document::node_graph::utility_types::{ContextMenuInformation, FrontendNodeType};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct NodeGraphTransform {
	pub scale: f32,
	pub translation: Vec2,
}

impl Default for NodeGraphTransform {
	fn default() -> Self {
		Self { scale: 1., translation: Vec2::ZERO }
	}
}

impl NodeGraphTransform {
	pub(crate) fn to_viewport(self, point: Pos2) -> Pos2 {
		(point.to_vec2() * self.scale + self.translation).to_pos2()
	}
}

pub(crate) struct LayerThumbnail {
	pub generation: u64,
	pub width: u32,
	pub height: u32,
	pub rgba: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct NodeGraphStore {
	pub context_menu_information: Option<ContextMenuInformation>,
	pub node_descriptions: HashMap<String, String>,
	pub node_types: Vec<FrontendNodeType>,
	pub selected: HashSet<NodeId>,
	pub read_only: bool,
	pub transform: NodeGraphTransform,
	pub layer_thumbnails: HashMap<NodeId, LayerThumbnail>,
	layer_thumbnails_generation: u64,

	pub tooltip: (String, String),
	pub tooltip_arrived: bool,
	pub name_field: Option<GraphNameField>,
	pub name_field_opens: bool,
}

impl NodeGraphStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::SendUIMetadata { node_descriptions, node_types } => {
				self.node_types = node_types;
				self.node_descriptions = node_descriptions.into_iter().collect();
			}
			FrontendMessage::UpdateContextMenuInformation { context_menu_information } => self.context_menu_information = context_menu_information,
			FrontendMessage::UpdateNetworkReadOnly { read_only } => self.read_only = read_only,
			FrontendMessage::UpdateNodeGraphSelection { selected } => self.selected = selected.into_iter().collect(),
			FrontendMessage::UpdateNodeGraphTransform { translation, scale } => {
				self.transform = NodeGraphTransform {
					scale: scale as f32,
					translation: vec2(translation.0 as f32, translation.1 as f32),
				};
			}
			FrontendMessage::UpdateGraphTooltip { label, description } => {
				self.tooltip = (label, description);
				self.tooltip_arrived = true;
			}
			FrontendMessage::UpdateGraphNameField { field, opens } => {
				self.name_field_opens = field.is_some() && (opens || self.name_field_opens);
				self.name_field = field;
			}
			FrontendMessage::UpdateNodeThumbnailPixels { id, width, height, pixels } => {
				self.layer_thumbnails_generation += 1;
				self.layer_thumbnails.insert(
					id,
					LayerThumbnail {
						generation: self.layer_thumbnails_generation,
						width,
						height,
						rgba: decode_transparent_runs(&pixels, width, height),
					},
				);
			}
			FrontendMessage::ClearNodeThumbnails { ids } => {
				for id in &ids {
					self.layer_thumbnails.remove(id);
				}
			}
			message => return Some(message),
		}
		None
	}

	pub(crate) fn close_context_menu(&mut self) {
		self.context_menu_information = None;
	}
}

fn decode_transparent_runs(encoded: &[u8], width: u32, height: u32) -> Vec<u8> {
	let mut pixels = vec![0; width as usize * height as usize * 4];

	let mut read = 0;
	let mut pixel = 0;
	while read + 8 <= encoded.len() {
		pixel += u32::from_le_bytes([encoded[read], encoded[read + 1], encoded[read + 2], encoded[read + 3]]) as usize;
		let kept = u32::from_le_bytes([encoded[read + 4], encoded[read + 5], encoded[read + 6], encoded[read + 7]]) as usize;
		read += 8;

		let Some(source) = encoded.get(read..read + kept * 4) else { break };
		let Some(target) = pixels.get_mut(pixel * 4..(pixel + kept) * 4) else { break };
		target.copy_from_slice(source);
		read += kept * 4;
		pixel += kept;
	}

	pixels
}

#[cfg(test)]
mod tests {
	use super::{NodeGraphTransform, decode_transparent_runs};
	use epaint::{pos2, vec2};

	#[test]
	fn graph_points_are_scaled_then_translated_into_the_viewport() {
		let transform = NodeGraphTransform {
			scale: 2.,
			translation: vec2(10., -5.),
		};
		assert_eq!(transform.to_viewport(pos2(3., 4.)), pos2(16., 3.));
	}

	#[test]
	fn skipped_runs_are_transparent_and_kept_pixels_copied() {
		let red = [255, 0, 0, 255];
		let pair = |skipped: u32, kept: u32| [skipped.to_le_bytes(), kept.to_le_bytes()].concat();
		let encoded = [pair(2, 2), red.to_vec(), red.to_vec(), pair(1, 1), red.to_vec()].concat();
		let none = [0; 4];
		assert_eq!(decode_transparent_runs(&encoded, 3, 2), [none, none, red, red, none, red].concat());
	}

	#[test]
	fn a_run_past_the_image_is_dropped() {
		let encoded = [5_u32.to_le_bytes(), 1_u32.to_le_bytes(), [1, 2, 3, 4]].concat();
		assert_eq!(decode_transparent_runs(&encoded, 2, 2), vec![0; 16]);
	}
}
