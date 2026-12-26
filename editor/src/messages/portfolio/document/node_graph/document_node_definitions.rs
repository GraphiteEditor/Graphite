mod document_node_derive;

use super::node_inspector::choice::enum_choice;
use super::node_inspector::{self, ParameterWidgetsInfo, SliderRange};
use super::utility_types::{FrontendNodeType, InputTypeConstraint};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::utility_types::network_interface::{
	InputMetadata, NodeNetworkInterface, NodeNetworkTemplate, NodeTemplate, NodeTemplateImplementation, NodeTypePersistentMetadata, Vec2InputSettings, WidgetOverride,
};
use crate::messages::portfolio::ingest::utility_types::TypeFilter;
use crate::messages::prelude::{DocumentId, FontsMessage, FontsMessageHandler, Message, ResourceMessageHandler, Responses};
use crate::node_graph_executor::NodeGraphExecutor;
use glam::DVec2;
use graph_craft::ProtoNodeIdentifier;
use graph_craft::document::value::*;
use graph_craft::document::*;
use graph_craft::proto::Promotion;
use graph_craft::{concrete, list};
use graphene_std::raster::{CellularDistanceFunction, CellularReturnType, Color, DomainWarpType, FractalType, NoiseType};
use graphene_std::vector::Vector;
use graphene_std::*;
use std::collections::{HashMap, VecDeque};

pub struct NodeInspectorContext<'a> {
	pub responses: &'a mut VecDeque<Message>,
	pub executor: &'a mut NodeGraphExecutor,
	pub document_id: DocumentId,
	pub network_interface: &'a mut NodeNetworkInterface,
	pub resources: &'a ResourceMessageHandler,
	pub fonts: &'a FontsMessageHandler,
	pub selection_network_path: &'a [NodeId],
	/// The node IDs whose Inspector sections the user has collapsed.
	pub inspector_collapsed_sections: &'a [NodeId],
	/// The input (if any) whose feeding chain a node's section shows, for each node where that differs from the default.
	pub inspector_expanded_input_chains: &'a [(NodeId, Option<usize>)],
}

impl NodeInspectorContext<'_> {
	pub fn call_widget_override(&mut self, node_id: &NodeId, index: usize) -> Option<Vec<LayoutGroup>> {
		let input_inspector_row = self.network_interface.persistent_input_metadata(node_id, index, self.selection_network_path)?;
		let widget_override = input_inspector_row.widget_override.clone()?;

		let Some(widget_override_lambda) = INPUT_OVERRIDES.get(&widget_override) else {
			log::error!("Could not get widget override '{widget_override}' lambda in call_widget_override");
			return None;
		};
		widget_override_lambda(*node_id, index, self)
			.map_err(|error| log::error!("Error in widget override lambda: {error}"))
			.ok()
	}
}

/// Input position of the location parameter on the "Artboard" layer template, which follows the two layer-shaped inputs (stack and content) and maps through to the inner Create Artboard proto node.
pub const ARTBOARD_LOCATION_INPUT_INDEX: usize = 2;
/// Input position of the dimensions parameter on the "Artboard" layer template, which follows the two layer-shaped inputs (stack and content) and maps through to the inner Create Artboard proto node.
pub const ARTBOARD_DIMENSIONS_INPUT_INDEX: usize = 3;
/// Input position of the control path parameter on the "Blend" network node template.
pub const BLEND_PATH_INPUT_INDEX: usize = 4;

/// The key used to access definitions for a network node or proto node.
/// For proto nodes, this is their [`ProtoNodeIdentifier`].
/// For network nodes, it doesn't necessarily have to be the same as the network's display name, but it often is.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, Hash, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", content = "data")]
pub enum DefinitionIdentifier {
	ProtoNode(ProtoNodeIdentifier),
	Network(String),
}

impl DefinitionIdentifier {
	pub fn implementation_name_from_identifier(&self) -> String {
		match self {
			DefinitionIdentifier::Network(name) => name.clone(),
			DefinitionIdentifier::ProtoNode(proto_node_identifier) => registry::NODE_METADATA
				.lock()
				.unwrap()
				.get(proto_node_identifier)
				.map(|metadata| metadata.display_name.to_string())
				.unwrap_or_else(|| {
					let mut last_segment = proto_node_identifier.as_str().split("::").last().unwrap_or_default().to_string();
					last_segment = last_segment.strip_suffix("Node").unwrap_or(&last_segment).to_string();
					last_segment
				}),
		}
	}

	pub fn serialized(&self) -> String {
		match self {
			DefinitionIdentifier::ProtoNode(id) => format!("PROTONODE:{}", id.as_str()),
			DefinitionIdentifier::Network(data) => format!("NETWORK:{}", data),
		}
	}

	pub fn from_serialized(s: &str) -> Self {
		match s.split_once(':') {
			Some(("PROTONODE", data)) => DefinitionIdentifier::ProtoNode(ProtoNodeIdentifier::with_owned_string(data.to_string())),
			Some(("NETWORK", data)) => DefinitionIdentifier::Network(data.to_string()),
			other => panic!("Unknown `DefinitionIdentifier` type. Found `{other:?}`."),
		}
	}
}

/// Acts as a description for a [DocumentNode] before it gets instantiated as one.
#[derive(Debug, Clone)]
pub struct DocumentNodeDefinition {
	/// Used to create the [`DefinitionIdentifier::Network`] identifier.
	pub identifier: &'static str,

	/// The definition's position in its lineage. Bump it, with a `network` migration, when a change would load existing instances wrongly.
	/// Instances store it next to their reference. Proto-node definitions take theirs from the node macro.
	pub version: u32,

	/// The default [`NodeTemplate`] this definition instantiates.
	pub node_template: NodeTemplate,

	/// Definition specific data. In order for the editor to access this data, the reference will be used.
	pub category: &'static str,

	/// The node's group within its category and its position within that group, counting from 1. Proto-node definitions take theirs from the node macro.
	pub catalog_position: Option<(u32, u32)>,

	/// Name of the icon, from the frontend's icon registry, shown for this node in the node graph.
	pub icon: Option<&'static str>,

	/// Other words the node catalog's search also finds this node by, like its names in other apps.
	pub keywords: &'static [&'static str],

	/// User-facing description of the node's functionality.
	pub description: Cow<'static, str>,

	/// Node level overrides are stored based on the reference, not the instance. If the node is modified such that it becomes a local version
	/// (for example an input is added), the reference is no longer to the definition, and the overrides are lost.
	/// Most nodes should not use a node-level Inspector override, since it is less flexible than an input-level override.
	pub inspector: Option<&'static str>,
}

// We use the once_cell to use the document node definitions throughout the editor without passing a reference
// TODO: If dynamic node library is required, use a Mutex as well
// TODO: Replace with `core::cell::LazyCell` (<https://doc.rust-lang.org/core/cell/struct.LazyCell.html>) or similar
static DOCUMENT_NODE_TYPES: once_cell::sync::Lazy<HashMap<DefinitionIdentifier, DocumentNodeDefinition>> = once_cell::sync::Lazy::new(document_node_definitions);

/// Defines the "signature" or "header file"-like metadata for the document nodes, but not the implementation (which is defined in the node registry).
/// The [`DocumentNode`] is the instance while these [`DocumentNodeDefinition`]s are the "classes" or "blueprints" from which the instances are built.
/// Only the position can be set for protonodes within a definition. The rest of the metadata comes from the node macro in NODE_METADATA
fn document_node_definitions() -> HashMap<DefinitionIdentifier, DocumentNodeDefinition> {
	let custom = vec![
		DocumentNodeDefinition {
			identifier: "Merge",
			version: 1,
			category: "Compositing",
			catalog_position: Some((1, 1)),
			icon: Some("NodeMerge"),
			keywords: &["Layer"],
			node_template: NodeTemplate {
				implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
					exports: vec![NodeInput::node(NodeId(2), 0)],
					nodes: [
						// Primary (bottom) input type coercion
						NodeTemplate {
							inputs: vec![NodeInput::import(generic!(T), 0)],
							implementation: NodeTemplateImplementation::ProtoNode(graphic::as_graphic::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(-7, -2)),
							..Default::default()
						},
						// Secondary (left) input type coercion
						NodeTemplate {
							inputs: vec![NodeInput::import(generic!(T), 1)],
							implementation: NodeTemplateImplementation::ProtoNode(graphic::group::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(-7, -1)),
							..Default::default()
						},
						NodeTemplate {
							call_argument: generic!(T),
							inputs: vec![NodeInput::node(NodeId(0), 0), NodeInput::node(NodeId(1), 0)],
							implementation: NodeTemplateImplementation::ProtoNode(graphic::extend::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, -2)),
							..Default::default()
						},
					]
					.into_iter()
					.enumerate()
					.map(|(id, node)| (NodeId(id as u64), node))
					.collect(),
					..Default::default()
				}),
				inputs: vec![NodeInput::type_default(list!(Graphic), true), NodeInput::type_default(list!(Graphic), true)],
				input_metadata: vec![
					("Base", "The stack of layers below this one, which the content is placed above.").into(),
					("Content", "The artwork this layer adds to the stack as a single item.").into(),
				],
				output_names: vec!["Out".to_string()],
				output_descriptions: vec!["The stack of layers with this layer's content placed on top.".to_string()],
				node_type_metadata: NodeTypePersistentMetadata::layer(IVec2::new(0, 0)),
				..Default::default()
			},
			description: Cow::Borrowed("Merges the provided content as a new item in the layer's compositing stack."),
			inspector: None,
		},
		DocumentNodeDefinition {
			identifier: "Artboard",
			version: 1,
			category: "Compositing",
			catalog_position: Some((1, 2)),
			icon: Some("NodeArtboard"),
			keywords: &["Frame", "Canvas", "Page", "Crop"],
			node_template: NodeTemplate {
				implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
					exports: vec![NodeInput::node(NodeId(1), 0)],
					nodes: [
						NodeTemplate {
							call_argument: generic!(T),
							implementation: NodeTemplateImplementation::ProtoNode(artboard::create_artboard::IDENTIFIER),
							inputs: vec![
								NodeInput::import(Type::Fn(concrete!(Context).into(), generic!(T).into()), 1),
								NodeInput::import(item!(TaggedValue), 2),
								NodeInput::import(item!(TaggedValue), 3),
								NodeInput::import(item!(TaggedValue), 4),
								NodeInput::import(item!(TaggedValue), 5),
							],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(-7, -3)),
							..Default::default()
						},
						NodeTemplate {
							inputs: vec![
								NodeInput::import(graphene_std::Type::Fn(Box::new(concrete!(Context)), Box::new(list!(Artboard))), 0),
								NodeInput::node(NodeId(0), 0),
							],
							implementation: NodeTemplateImplementation::ProtoNode(graphic::extend::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, -4)),
							..Default::default()
						},
					]
					.into_iter()
					.enumerate()
					.map(|(id, node)| (NodeId(id as u64), node))
					.collect(),
					..Default::default()
				}),
				inputs: vec![
					NodeInput::type_default(list!(Artboard), true),
					NodeInput::type_default(list!(Graphic), true),
					NodeInput::value(TaggedValue::DVec2(DVec2::ZERO), false),
					NodeInput::value(TaggedValue::DVec2(DVec2::new(1920., 1080.)), false),
					NodeInput::value(TaggedValue::Color(Color::WHITE), false),
					NodeInput::value(TaggedValue::Bool(true), false),
				],
				input_metadata: vec![
					("Base", "The stack of artboards below this one, which this artboard is placed above.").into(),
					("Content", "Graphics to include within the artboard.").into(),
					InputMetadata::with_name_description_override(
						"Location",
						"Coordinate of the top-left corner of the artboard within the document.",
						WidgetOverride::Vec2(Vec2InputSettings {
							x: "X".to_string(),
							y: "Y".to_string(),
							unit: " px".to_string(),
							is_integer: true,
							..Default::default()
						}),
					),
					InputMetadata::with_name_description_override(
						"Dimensions",
						"Width and height of the artboard within the document.",
						WidgetOverride::Vec2(Vec2InputSettings {
							x: "W".to_string(),
							y: "H".to_string(),
							unit: " px".to_string(),
							is_integer: true,
							..Default::default()
						}),
					),
					InputMetadata::with_name_description_override("Background", "Color of the artboard background.", WidgetOverride::Custom("artboard_background".to_string())),
					("Clip", "Whether to cut off the contained content that extends outside the artboard, or keep it visible.").into(),
				],
				output_names: vec!["Out".to_string()],
				output_descriptions: vec!["The stack of artboards with this artboard placed on top.".to_string()],
				node_type_metadata: NodeTypePersistentMetadata::layer(IVec2::new(0, 0)),
				..Default::default()
			},
			description: Cow::Borrowed("Creates a new Artboard which can be used as a working surface."),
			inspector: None,
		},
		DocumentNodeDefinition {
			identifier: "Blend",
			version: 1,
			category: "Vector: Deform",
			catalog_position: Some((1, 2)),
			icon: Some("NodeBlend"),
			keywords: &["Blend Shapes"],
			node_template: NodeTemplate {
				implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
					exports: vec![NodeInput::node(NodeId(16), 0)],
					nodes: [
						// 0: Separate Paths (split the vector into its individual paths)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::separate_paths::IDENTIFIER),
							inputs: vec![NodeInput::import(generic!(T), 4)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(2, 0)),
							..Default::default()
						},
						// 1: Count (number of subpaths)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::count::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(0), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(2, 2)),
							..Default::default()
						},
						// 2: Max (clamp subpath count to at least 1 for empty path case)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::max::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(1), 0), NodeInput::value(TaggedValue::Number(1.), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(9, 2)),
							..Default::default()
						},
						// 3: As Number (the integer count enters the network's decimal math)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::as_number::IDENTIFIER),
							inputs: vec![NodeInput::import(item!(i64), 1)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(2, 13)),
							..Default::default()
						},
						// 4: Multiply (total_instances = count × subpath_count)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::multiply::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(17), 0), NodeInput::node(NodeId(2), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(16, 1)),
							..Default::default()
						},
						// 5: Subtract (count - 1, open subpath denominator)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::subtract::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(17), 0), NodeInput::value(TaggedValue::Number(1.), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(16, 14)),
							..Default::default()
						},
						// 6: Read Index (current repetition index)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(context::read_index::IDENTIFIER),
							inputs: vec![NodeInput::value(TaggedValue::None, false), NodeInput::value(TaggedValue::Integer(0), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(2, 7)),
							..Default::default()
						},
						// 7: Divide (index / count)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::divide::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(6), 0), NodeInput::node(NodeId(17), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(16, 10)),
							..Default::default()
						},
						// 8: Floor (floor(index / count) = subpath index)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::floor::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(7), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(23, 4)),
							..Default::default()
						},
						// 9: Modulo (index % count = local index within subpath)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::modulo::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(6), 0), NodeInput::node(NodeId(17), 0), NodeInput::value(TaggedValue::Bool(true), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(16, 7)),
							..Default::default()
						},
						// 10: Path Is Closed (check if current subpath is closed)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::path_is_closed::IDENTIFIER),
							inputs: vec![NodeInput::import(generic!(T), 4), NodeInput::node(NodeId(8), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(30, 2)),
							..Default::default()
						},
						// 11: Switch (closed → count, open → max(count - 1, 1) as denominator)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::switch::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(10), 0), NodeInput::node(NodeId(17), 0), NodeInput::node(NodeId(18), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(30, 12)),
							..Default::default()
						},
						// 12: Divide (local_index / denominator = within-subpath fraction)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::divide::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(9), 0), NodeInput::node(NodeId(11), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(23, 7)),
							..Default::default()
						},
						// 13: Multiply (fraction × 0.9999999999 to avoid overflowing to the next subpath)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::multiply::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(12), 0), NodeInput::value(TaggedValue::Number(0.9999999999), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(30, 7)),
							..Default::default()
						},
						// 14: Add (subpath_index + clamped fraction = progression)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::add::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(8), 0), NodeInput::node(NodeId(13), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(37, 4)),
							..Default::default()
						},
						// 15: Morph (content, progression, reverse, distribution, path)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::morph::IDENTIFIER),
							inputs: vec![
								NodeInput::import(generic!(T), 0),
								NodeInput::node(NodeId(14), 0),
								NodeInput::value(TaggedValue::Bool(false), false),
								NodeInput::import(item!(vector::misc::InterpolationDistribution), 3),
								NodeInput::import(item!(Vector), 4),
							],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(44, 3)),
							..Default::default()
						},
						// 16: Repeat
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(repeat_nodes::repeat::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(15), 0), NodeInput::node(NodeId(4), 0), NodeInput::import(generic!(T), 2)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(51, 0)),
							..Default::default()
						},
						// 17: Max (clamp count to at least 1)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::max::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(3), 0), NodeInput::value(TaggedValue::Number(1.), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(9, 13)),
							..Default::default()
						},
						// 18: Max (clamp open-path denominator to at least 1 to avoid division by zero when count = 1)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(math_nodes::max::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(5), 0), NodeInput::value(TaggedValue::Number(1.), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(23, 14)),
							..Default::default()
						},
					]
					.into_iter()
					.enumerate()
					.map(|(id, node)| (NodeId(id as u64), node))
					.collect(),
					..Default::default()
				}),
				inputs: vec![
					NodeInput::type_default(list!(Vector), true),
					NodeInput::value(TaggedValue::Integer(10), false),
					NodeInput::value(TaggedValue::Bool(Default::default()), false),
					NodeInput::value(TaggedValue::InterpolationDistribution(Default::default()), false),
					NodeInput::type_default(item!(Vector), false),
				],
				input_metadata: vec![
					("Content", "The vector objects to create intermediate shapes between.").into(),
					(
						"Count",
						"The number of shapes spanning from the first object to the last, repeated for each subpath of the control path.",
					)
						.into(),
					("Reverse", "Flip the stacking order of the shapes, so the ones nearest the first object are on top.").into(),
					("Distribution", "What changes evenly from one shape to the next, which sets how the intermediate shapes are spaced.").into(),
					(
						"Path",
						"An optional control path with one anchor point per object. Curved segments shape the trajectory of the blend instead of traveling straight.",
					)
						.into(),
				],
				output_names: vec!["Out".to_string()],
				output_descriptions: vec!["The blended shapes, from the first object to the last.".to_string()],
				node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, 0)),
				..Default::default()
			},
			description: Cow::Borrowed("Creates a series of intermediate shapes that gradually transition between vector objects, optionally along a control path."),
			inspector: None,
		},
		DocumentNodeDefinition {
			identifier: "Origins to Polyline",
			version: 1,
			category: "Vector: Path",
			catalog_position: Some((3, 2)),
			icon: Some("NodeOriginsToPolyline"),
			keywords: &["Pivots to Polyline", "Objects to Polyline"],
			node_template: NodeTemplate {
				implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
					exports: vec![NodeInput::node(NodeId(7), 0)],
					nodes: [
						// 0: Read Item
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(context::read_item::IDENTIFIER),
							inputs: vec![NodeInput::value(TaggedValue::None, false), NodeInput::type_default(item!(Vector), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, 1)),
							..Default::default()
						},
						// 1: Extract Transform
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(transform_nodes::extract_transform::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(0), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(7, 1)),
							..Default::default()
						},
						// 2: Decompose Translation
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(transform_nodes::decompose_translation::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(1), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(14, 1)),
							..Default::default()
						},
						// 3: As Vector (auto-converts the decomposed translation into a single-anchor List<Vector>)
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::as_vector::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(2), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(21, 1)),
							..Default::default()
						},
						// 4: Flatten Vector
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(graphic_nodes::graphic::flatten_vector::IDENTIFIER),
							inputs: vec![NodeInput::import(generic!(T), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(21, 0)),
							..Default::default()
						},
						// 5: Map
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(graphic::map::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(4), 0), NodeInput::node(NodeId(3), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(28, 0)),
							..Default::default()
						},
						// 6: Combine Paths
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::combine_paths::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(5), 0)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(35, 0)),
							..Default::default()
						},
						// 7: Points to Polyline
						NodeTemplate {
							implementation: NodeTemplateImplementation::ProtoNode(vector::points_to_polyline::IDENTIFIER),
							inputs: vec![NodeInput::node(NodeId(6), 0), NodeInput::value(TaggedValue::Bool(false), false)],
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(42, 0)),
							..Default::default()
						},
					]
					.into_iter()
					.enumerate()
					.map(|(id, node)| (NodeId(id as u64), node))
					.collect(),
					..Default::default()
				}),
				inputs: vec![NodeInput::type_default(list!(Vector), true)],
				input_metadata: vec![("Vector", "The vector objects to connect in order by their origins.").into()],
				output_names: vec!["Vector".to_string()],
				output_descriptions: vec!["An open polyline with an anchor point at the origin of each object.".to_string()],
				node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, 0)),
				..Default::default()
			},
			description: Cow::Borrowed("Connects the origins of vector objects in order with an open polyline, such as to make a control path for the **Blend** and **Morph** nodes."),
			inspector: None,
		},
		DocumentNodeDefinition {
			identifier: "Load Image",
			version: 1,
			category: "Image",
			catalog_position: Some((3, 1)),
			icon: Some("NodeLoadImage"),
			keywords: &["Import Image", "File", "URL", "URL to Image", "Load File", "Fetch Image", "Request Image"],
			node_template: NodeTemplate {
				implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
					exports: vec![NodeInput::node(NodeId(1), 0)],
					nodes: [
						NodeTemplate {
							inputs: vec![NodeInput::value(TaggedValue::None, false), NodeInput::import(item!(String), 1)],
							implementation: NodeTemplateImplementation::ProtoNode(platform_application_io::load_resource::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, 0)),
							..Default::default()
						},
						NodeTemplate {
							inputs: vec![NodeInput::node(NodeId(0), 0)],
							implementation: NodeTemplateImplementation::ProtoNode(platform_application_io::bytes_to_image::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(7, 0)),
							..Default::default()
						},
					]
					.into_iter()
					.enumerate()
					.map(|(id, node)| (NodeId(id as u64), node))
					.collect(),
					..Default::default()
				}),
				inputs: vec![NodeInput::value(TaggedValue::None, false), NodeInput::value(TaggedValue::String(String::new()), false)],
				input_metadata: vec![
					("Empty", "Has no effect, since the image is loaded from the URL.").into(),
					("URL", "The web address or local asset path of the image to load.").into(),
				],
				output_names: vec!["Image".to_string()],
				output_descriptions: vec!["The loaded image.".to_string()],
				..Default::default()
			},
			description: Cow::Borrowed("Loads an image from a given URL."),
			inspector: None,
		},
		DocumentNodeDefinition {
			identifier: "Regex Find",
			version: 1,
			category: "Text: Regex",
			catalog_position: Some((3, 2)),
			icon: Some("NodeRegexFind"),
			keywords: &["String Find", "Text Find", "Regular Expression Find"],
			node_template: NodeTemplate {
				implementation: NodeTemplateImplementation::Network(NodeNetworkTemplate {
					exports: vec![
						// Primary output: the whole match (String)
						NodeInput::node(NodeId(1), 0),
						// Secondary output: capture groups (List<String>), each item carries `start`/`end`/`name` attributes from `regex_find`
						NodeInput::node(NodeId(2), 0),
					],
					nodes: [
						// Node 0: regex_find proto node — returns List<String> of [whole_match, ...capture_groups]
						NodeTemplate {
							inputs: vec![
								NodeInput::import(item!(String), 0),
								NodeInput::import(item!(String), 1),
								NodeInput::import(item!(i64), 2),
								NodeInput::import(item!(bool), 3),
								NodeInput::import(item!(bool), 4),
							],
							implementation: NodeTemplateImplementation::ProtoNode(text_nodes::regex::regex_find::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(0, 0)),
							..Default::default()
						},
						// Node 1: item_at_index at index 0, extracts the whole match as a bare String (drops the item's start/end/name attributes since the unwrapped String can't carry them)
						NodeTemplate {
							inputs: vec![NodeInput::node(NodeId(0), 0), NodeInput::value(TaggedValue::Integer(0), false)],
							implementation: NodeTemplateImplementation::ProtoNode(graphic::item_at_index::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(8, 0)),
							..Default::default()
						},
						// Node 2: remove_at_index at index 0, returns the capture group items as a List<String>, preserving each item's start/end/name attributes
						NodeTemplate {
							inputs: vec![NodeInput::node(NodeId(0), 0), NodeInput::value(TaggedValue::Integer(0), false)],
							implementation: NodeTemplateImplementation::ProtoNode(graphic::remove_at_index::IDENTIFIER),
							node_type_metadata: NodeTypePersistentMetadata::node(IVec2::new(8, 2)),
							..Default::default()
						},
					]
					.into_iter()
					.enumerate()
					.map(|(id, node)| (NodeId(id as u64), node))
					.collect(),
					..Default::default()
				}),
				inputs: vec![
					NodeInput::value(TaggedValue::String(String::new()), true),
					NodeInput::value(TaggedValue::String(String::new()), false),
					NodeInput::value(TaggedValue::Integer(0), false),
					NodeInput::value(TaggedValue::Bool(false), false),
					NodeInput::value(TaggedValue::Bool(false), false),
				],
				input_metadata: vec![
					("String", "The string to search within.").into(),
					("Pattern", "The regular expression pattern to search for.").into(),
					(
						"Match Index",
						"Which non-overlapping occurrence of the pattern to return, starting from 0 for the first match. Negative indices count backwards from the last match.",
					)
						.into(),
					("Case Insensitive", "Match letters regardless of case.").into(),
					("Multiline", "Make `^` and `$` match the start and end of each line, not just the whole string.").into(),
				],
				output_names: vec!["Match".to_string(), "Captures".to_string()],
				output_descriptions: vec![
					"The whole portion of the string matching the pattern, or empty if there is no match.".to_string(),
					"The text matched by each capture group in the pattern, in order.".to_string(),
				],
				..Default::default()
			},
			description: Cow::Borrowed(
				r#"Finds a portion of the string matching a regular expression pattern. With "Match Index" at its default 0, it selects the first non-overlapping occurrence, but others may be selected. Capture groups, if any, are produced as a list in the "Captures" output."#,
			),
			inspector: None,
		},
	];

	document_node_derive::post_process_nodes(custom)
}

type NodeInspector = HashMap<String, Box<dyn Fn(NodeId, &mut NodeInspectorContext) -> Vec<LayoutGroup> + Send + Sync>>;

// TODO: Replace with `core::cell::LazyCell` (<https://doc.rust-lang.org/core/cell/struct.LazyCell.html>) or similar
pub static NODE_OVERRIDES: once_cell::sync::Lazy<NodeInspector> = once_cell::sync::Lazy::new(static_node_inspector);

/// Defines the logic for inputs to display a custom Inspector widget.
fn static_node_inspector() -> NodeInspector {
	let mut map: NodeInspector = HashMap::new();
	map.insert("brightness_contrast_inspector".to_string(), Box::new(node_inspector::brightness_contrast_inspector));
	map.insert("channel_mixer_inspector".to_string(), Box::new(node_inspector::channel_mixer_inspector));
	map.insert("levels_inspector".to_string(), Box::new(node_inspector::levels_inspector));
	map.insert("transfer_curves_inspector".to_string(), Box::new(node_inspector::transfer_curves_inspector));
	map.insert("hue_saturation_inspector".to_string(), Box::new(node_inspector::hue_saturation_inspector));
	map.insert("black_and_white_inspector".to_string(), Box::new(node_inspector::black_and_white_inspector));
	map.insert("threshold_inspector".to_string(), Box::new(node_inspector::threshold_inspector));
	map.insert("blend_if_inspector".to_string(), Box::new(node_inspector::blend_if_inspector));
	map.insert("vibrance_inspector".to_string(), Box::new(node_inspector::vibrance_inspector));
	map.insert("color_balance_inspector".to_string(), Box::new(node_inspector::color_balance_inspector));
	map.insert("fill_inspector".to_string(), Box::new(node_inspector::fill_inspector));
	map.insert("stroke_inspector".to_string(), Box::new(node_inspector::stroke_inspector));
	map.insert("offset_path_inspector".to_string(), Box::new(node_inspector::offset_path_inspector));
	map.insert("selective_color_inspector".to_string(), Box::new(node_inspector::selective_color_inspector));
	map.insert("exposure_inspector".to_string(), Box::new(node_inspector::exposure_inspector));
	map.insert("format_number_inspector".to_string(), Box::new(node_inspector::format_number_inspector));
	map.insert("string_capitalization_inspector".to_string(), Box::new(node_inspector::string_capitalization_inspector));
	map.insert("gradient_curvature_inspector".to_string(), Box::new(node_inspector::gradient_curvature_inspector));
	map.insert("rectangle_inspector".to_string(), Box::new(node_inspector::rectangle_inspector));
	map.insert("grid_inspector".to_string(), Box::new(node_inspector::grid_inspector));
	map.insert("spiral_inspector".to_string(), Box::new(node_inspector::spiral_inspector));
	map.insert("sample_polyline_inspector".to_string(), Box::new(node_inspector::sample_polyline_inspector));
	map.insert("sharpen_inspector".to_string(), Box::new(node_inspector::sharpen_inspector));
	map.insert("displace_inspector".to_string(), Box::new(node_inspector::displace_inspector));
	map
}

type InputInspector = HashMap<String, Box<dyn Fn(NodeId, usize, &mut NodeInspectorContext) -> Result<Vec<LayoutGroup>, String> + Send + Sync>>;

// TODO: Replace with `core::cell::LazyCell` (<https://doc.rust-lang.org/core/cell/struct.LazyCell.html>) or similar
static INPUT_OVERRIDES: once_cell::sync::Lazy<InputInspector> = once_cell::sync::Lazy::new(static_input_inspector);

/// The metadata of the proto node's field at `index`, cloned so the lock is released before the row is built, which locks the node metadata again.
fn proto_node_field(node_id: NodeId, index: usize, context: &mut NodeInspectorContext) -> Option<registry::FieldMetadata> {
	context
		.network_interface
		.implementation(&node_id, context.selection_network_path)
		.and_then(|implementation| if let DocumentNodeImplementation::ProtoNode(id) = implementation { Some(id) } else { None })
		.and_then(|proto_node_identifier| registry::NODE_METADATA.lock().ok()?.get(proto_node_identifier)?.fields.get(index).cloned())
}

/// Defines the logic for inputs to display a custom Inspector widget.
fn static_input_inspector() -> InputInspector {
	let mut map: InputInspector = HashMap::new();
	map.insert(
		"hidden".to_string(),
		Box::new(|node_id, index, context| {
			Ok(node_inspector::exposed_parameter_row(&ParameterWidgetsInfo::at_index(node_id, index, true, context))
				.into_iter()
				.collect())
		}),
	);
	map.insert(
		"string".to_string(),
		Box::new(|node_id, index, context| {
			// Falls back to the legacy key
			let network_interface = &context.network_interface;
			let Some(value) = network_interface
				.input_data(&node_id, index, "string_inspector", context.selection_network_path)
				.or_else(|| network_interface.input_data(&node_id, index, "string_properties", context.selection_network_path))
			else {
				return Err(format!("Could not get string Inspector input data for node {node_id}"));
			};
			let Some(string) = value.as_str() else {
				return Err(format!("Could not downcast string Inspector input data for node {node_id}"));
			};
			Ok(node_inspector::string_inspector(string))
		}),
	);
	map.insert(
		"number".to_string(),
		Box::new(|node_id, index, context| {
			let mut number_input = NumberInput::default();
			if let Some(unit) = context
				.network_interface
				.input_data(&node_id, index, "unit", context.selection_network_path)
				.and_then(|value| value.as_str())
			{
				number_input = number_input.unit(unit);
			}
			if let Some(min) = context
				.network_interface
				.input_data(&node_id, index, "min", context.selection_network_path)
				.and_then(|value| value.as_f64())
			{
				number_input = number_input.min(min);
			}
			if let Some(max) = context
				.network_interface
				.input_data(&node_id, index, "max", context.selection_network_path)
				.and_then(|value| value.as_f64())
			{
				number_input = number_input.max(max);
			}
			if let Some(step) = context
				.network_interface
				.input_data(&node_id, index, "step", context.selection_network_path)
				.and_then(|value| value.as_f64())
			{
				number_input = number_input.step(step);
			}
			if let Some(mode) = context.network_interface.input_data(&node_id, index, "mode", context.selection_network_path).map(|value| {
				let mode: NumberInputMode = serde_json::from_value(value.clone()).unwrap();
				mode
			}) {
				number_input = number_input.mode(mode);
			}
			if let Some(range_min) = context
				.network_interface
				.input_data(&node_id, index, "range_min", context.selection_network_path)
				.and_then(|value| value.as_f64())
			{
				number_input = number_input.range_min(Some(range_min));
			}
			if let Some(range_max) = context
				.network_interface
				.input_data(&node_id, index, "range_max", context.selection_network_path)
				.and_then(|value| value.as_f64())
			{
				number_input = number_input.range_max(Some(range_max));
			}
			if let Some(is_integer) = context
				.network_interface
				.input_data(&node_id, index, "is_integer", context.selection_network_path)
				.and_then(|value| value.as_bool())
			{
				number_input = number_input.is_integer(is_integer);
			}
			let blank_assist = context
				.network_interface
				.input_data(&node_id, index, "blank_assist", context.selection_network_path)
				.and_then(|value| value.as_bool())
				.unwrap_or_else(|| {
					log::error!("Could not get blank assist when displaying number input for node {node_id}, index {index}");
					true
				});

			Ok(vec![LayoutGroup::row(node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, blank_assist, context),
				number_input,
			))])
		}),
	);
	map.insert(
		// The custom number input settings are only available on proto nodes
		"optional_f64".to_string(),
		Box::new(|node_id, index, context| {
			let mut number_input = NumberInput::default();
			// The field is cloned so the lock is released before building the row below, which locks the node metadata again
			if let Some(field) = context
				.network_interface
				.implementation(&node_id, context.selection_network_path)
				.and_then(|implementation| if let DocumentNodeImplementation::ProtoNode(id) = implementation { Some(id) } else { None })
				.and_then(|proto_node_identifier| registry::NODE_METADATA.lock().unwrap().get(proto_node_identifier)?.fields.get(index).cloned())
			{
				if let Some(unit) = field.unit {
					number_input = number_input.unit(unit);
				}
				// Typing is clamped only by the hard bounds; the slider extent prefers the soft bounds (see `inspector_row_from_type`)
				if let Some(hard_min) = field.number_hard_min {
					number_input = number_input.min(hard_min);
				}
				if let Some(hard_max) = field.number_hard_max {
					number_input = number_input.max(hard_max);
				}
				if field.number_mode_range {
					number_input = number_input
						.mode_range()
						.range_min(field.number_soft_min.or(field.number_hard_min))
						.range_max(field.number_soft_max.or(field.number_hard_max));
				}
				number_input = number_input.is_integer(false);
				if let Some(number_step) = field.number_step {
					number_input = number_input.step(number_step);
				}
			};
			// NOTE: The bool input MUST be at the input index directly before the f64 input!
			Ok(vec![LayoutGroup::row(node_inspector::optional_f64_widget(
				ParameterWidgetsInfo::at_index(node_id, index, false, context),
				index - 1,
				number_input,
				None,
			))])
		}),
	);
	map.insert(
		// Like `optional_f64`, but with a 0-100% range slider beside the number input, double-click restoring the full 100%.
		// As with `optional_f64`, the bool input must be at the input index directly before the f64 input.
		"optional_percentage".to_string(),
		Box::new(|node_id, index, context| {
			let number_input = NumberInput::default().mode_increment().unit("%").min(0.).max(100.);
			let slider = SliderRange {
				min: 0.,
				max: 100.,
				default: Some(100.),
			};
			Ok(vec![LayoutGroup::row(node_inspector::optional_f64_widget(
				ParameterWidgetsInfo::at_index(node_id, index, false, context),
				index - 1,
				number_input,
				Some(slider),
			))])
		}),
	);
	map.insert(
		// A slider for a periodic number like an angle, whose soft bounds span one period, wrapping a typed number past either end back into them
		"wrapping_slider".to_string(),
		Box::new(|node_id, index, context| {
			let field = proto_node_field(node_id, index, context);

			let mut number_input = NumberInput::default().mode_increment();
			let mut period = None;
			if let Some(field) = field {
				if let Some(unit) = field.unit {
					number_input = number_input.unit(unit);
				}
				if let Some(display_decimal_places) = field.number_display_decimal_places {
					number_input = number_input.display_decimal_places(display_decimal_places);
				}
				if let Some(number_step) = field.number_step {
					number_input = number_input.step(number_step);
				}
				period = field.number_soft_min.zip(field.number_soft_max);
			}

			let parameter_widgets_info = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			let row = match period {
				Some((min, max)) if min.is_finite() && max.is_finite() && min < max => {
					let default = node_inspector::definition_default_number(&parameter_widgets_info);
					node_inspector::wrapping_slider_widget(parameter_widgets_info, number_input, SliderRange { min, max, default })
				}
				_ => {
					log::error!("A wrapping slider needs finite soft bounds at both ends");
					node_inspector::number_widget(parameter_widgets_info, number_input)
				}
			};
			Ok(vec![LayoutGroup::row(row)])
		}),
	);
	map.insert(
		// A slider across the soft bounds (or the hard ones where a soft one is absent), beside a number input that types past them up to the hard bounds
		"slider".to_string(),
		Box::new(|node_id, index, context| {
			let field = proto_node_field(node_id, index, context);

			let mut number_input = NumberInput::default().mode_increment();
			let mut extent = None;
			if let Some(field) = field {
				if let Some(unit) = field.unit {
					number_input = number_input.unit(unit);
				}
				if let Some(display_decimal_places) = field.number_display_decimal_places {
					number_input = number_input.display_decimal_places(display_decimal_places);
				}
				if let Some(number_step) = field.number_step {
					number_input = number_input.step(number_step);
				}
				if let Some(min) = field.number_hard_min {
					number_input = number_input.min(min);
				}
				if let Some(max) = field.number_hard_max {
					number_input = number_input.max(max);
				}
				extent = field.number_soft_min.or(field.number_hard_min).zip(field.number_soft_max.or(field.number_hard_max));
			}

			let parameter_widgets_info = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			let row = match extent {
				Some((min, max)) if min.is_finite() && max.is_finite() && min < max => {
					let default = node_inspector::definition_default_number(&parameter_widgets_info);
					node_inspector::slider_widget(parameter_widgets_info, number_input, SliderRange { min, max, default })
				}
				_ => {
					log::error!("A slider needs finite bounds at both ends");
					node_inspector::number_widget(parameter_widgets_info, number_input)
				}
			};
			Ok(vec![LayoutGroup::row(row)])
		}),
	);
	map.insert(
		// A type-witness input, whose stored value's type selects the node's row: the dropdown lists the types the rows accept there
		"type_choice".to_string(),
		Box::new(|node_id, index, context| Ok(vec![node_inspector::type_choice_widget(ParameterWidgetsInfo::at_index(node_id, index, true, context))])),
	);
	map.insert(
		"vec2".to_string(),
		Box::new(|node_id, index, context| {
			let x = context
				.network_interface
				.input_data(&node_id, index, "x", context.selection_network_path)
				.and_then(|value| value.as_str())
				.unwrap_or_else(|| {
					log::error!("Could not get x for vec2 input");
					""
				})
				.to_string();
			let y = context
				.network_interface
				.input_data(&node_id, index, "y", context.selection_network_path)
				.and_then(|value| value.as_str())
				.unwrap_or_else(|| {
					log::error!("Could not get y for vec2 input");
					""
				})
				.to_string();
			let unit = context
				.network_interface
				.input_data(&node_id, index, "unit", context.selection_network_path)
				.and_then(|value| value.as_str())
				.unwrap_or_else(|| {
					log::error!("Could not get unit for vec2 input");
					""
				})
				.to_string();
			let min = context
				.network_interface
				.input_data(&node_id, index, "min", context.selection_network_path)
				.and_then(|value| value.as_f64());
			let is_integer = context
				.network_interface
				.input_data(&node_id, index, "is_integer", context.selection_network_path)
				.and_then(|value| value.as_bool())
				.unwrap_or_default();

			Ok(vec![node_inspector::vec2_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				&x,
				&y,
				&unit,
				min,
				is_integer,
				false,
			)])
		}),
	);
	map.insert(
		"noise_inspector_scale".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, _, _, _, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let scale = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default().min(0.).disabled(!coherent_noise_active),
			);
			Ok(vec![scale.into()])
		}),
	);
	map.insert(
		"noise_inspector_noise_type".to_string(),
		Box::new(|node_id, index, context| {
			let noise_type_row = enum_choice::<NoiseType>().for_socket(ParameterWidgetsInfo::at_index(node_id, index, true, context)).inspector_row();
			Ok(vec![noise_type_row, LayoutGroup::row(Vec::new())])
		}),
	);
	map.insert(
		"noise_inspector_domain_warp_type".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, _, _, _, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let domain_warp_type = enum_choice::<DomainWarpType>()
				.for_socket(ParameterWidgetsInfo::at_index(node_id, index, true, context))
				.disabled(!coherent_noise_active)
				.inspector_row();
			Ok(vec![domain_warp_type])
		}),
	);
	map.insert(
		"noise_inspector_domain_warp_amplitude".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, _, _, domain_warp_active, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let domain_warp_amplitude = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default().min(0.).disabled(!coherent_noise_active || !domain_warp_active),
			);
			Ok(vec![domain_warp_amplitude.into(), LayoutGroup::row(Vec::new())])
		}),
	);
	map.insert(
		"noise_inspector_fractal_type".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, _, _, _, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let fractal_type_row = enum_choice::<FractalType>()
				.for_socket(ParameterWidgetsInfo::at_index(node_id, index, true, context))
				.disabled(!coherent_noise_active)
				.inspector_row();
			Ok(vec![fractal_type_row])
		}),
	);
	map.insert(
		"noise_inspector_fractal_octaves".to_string(),
		Box::new(|node_id, index, context| {
			let (fractal_active, coherent_noise_active, _, _, _, domain_warp_only_fractal_type_wrongly_active) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let fractal_octaves = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default()
					.mode_range()
					.min(1.)
					.max(10.)
					.range_max(Some(4.))
					.is_integer(true)
					.disabled(!coherent_noise_active || !fractal_active || domain_warp_only_fractal_type_wrongly_active),
			);
			Ok(vec![fractal_octaves.into()])
		}),
	);
	map.insert(
		"noise_inspector_fractal_lacunarity".to_string(),
		Box::new(|node_id, index, context| {
			let (fractal_active, coherent_noise_active, _, _, _, domain_warp_only_fractal_type_wrongly_active) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let fractal_lacunarity = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default()
					.mode_range()
					.min(0.)
					.range_max(Some(10.))
					.disabled(!coherent_noise_active || !fractal_active || domain_warp_only_fractal_type_wrongly_active),
			);
			Ok(vec![fractal_lacunarity.into()])
		}),
	);
	map.insert(
		"noise_inspector_fractal_gain".to_string(),
		Box::new(|node_id, index, context| {
			let (fractal_active, coherent_noise_active, _, _, _, domain_warp_only_fractal_type_wrongly_active) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let fractal_gain = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default()
					.mode_range()
					.min(0.)
					.range_max(Some(10.))
					.disabled(!coherent_noise_active || !fractal_active || domain_warp_only_fractal_type_wrongly_active),
			);
			Ok(vec![fractal_gain.into()])
		}),
	);
	map.insert(
		"noise_inspector_fractal_weighted_strength".to_string(),
		Box::new(|node_id, index, context| {
			let (fractal_active, coherent_noise_active, _, _, _, domain_warp_only_fractal_type_wrongly_active) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let fractal_weighted_strength = node_inspector::slider_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default()
					.min(0.)
					.max(1.)
					.disabled(!coherent_noise_active || !fractal_active || domain_warp_only_fractal_type_wrongly_active),
				SliderRange { min: 0., max: 1., default: Some(0.) },
			);
			Ok(vec![fractal_weighted_strength.into()])
		}),
	);
	map.insert(
		"noise_inspector_ping_pong_strength".to_string(),
		Box::new(|node_id, index, context| {
			let (fractal_active, coherent_noise_active, _, ping_pong_active, _, domain_warp_only_fractal_type_wrongly_active) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let fractal_ping_pong_strength = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default()
					.mode_range()
					.min(0.)
					.range_max(Some(10.))
					.disabled(!ping_pong_active || !coherent_noise_active || !fractal_active || domain_warp_only_fractal_type_wrongly_active),
			);
			Ok(vec![fractal_ping_pong_strength.into(), LayoutGroup::row(Vec::new())])
		}),
	);
	map.insert(
		"noise_inspector_cellular_distance_function".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, cellular_noise_active, _, _, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let cellular_distance_function_row = enum_choice::<CellularDistanceFunction>()
				.for_socket(ParameterWidgetsInfo::at_index(node_id, index, true, context))
				.disabled(!coherent_noise_active || !cellular_noise_active)
				.inspector_row();
			Ok(vec![cellular_distance_function_row])
		}),
	);
	map.insert(
		"noise_inspector_cellular_return_type".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, cellular_noise_active, _, _, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let cellular_return_type = enum_choice::<CellularReturnType>()
				.for_socket(ParameterWidgetsInfo::at_index(node_id, index, true, context))
				.disabled(!coherent_noise_active || !cellular_noise_active)
				.inspector_row();
			Ok(vec![cellular_return_type])
		}),
	);
	map.insert(
		"mandelbrot_inspector_frequency".to_string(),
		Box::new(|node_id, index, context| {
			let tendrils_or_rays = node_inspector::query_mandelbrot_tendrils_or_rays(node_id, context)?;
			let frequency = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default().min(1.).max(64.).is_integer(true).disabled(!tendrils_or_rays),
			);
			Ok(vec![frequency.into()])
		}),
	);
	map.insert(
		"mandelbrot_inspector_mandelbrot_slice".to_string(),
		Box::new(|node_id, index, context| {
			let mandelbrot_to_julia = node_inspector::query_mandelbrot_to_julia(node_id, context)?;
			let mandelbrot_slice = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			Ok(vec![node_inspector::vec2_widget(
				mandelbrot_slice,
				"X",
				"Y",
				"",
				None,
				false,
				mandelbrot_to_julia.is_some_and(|percent| percent >= 100.),
			)])
		}),
	);
	map.insert(
		"mandelbrot_inspector_julia_slice".to_string(),
		Box::new(|node_id, index, context| {
			let mandelbrot_to_julia = node_inspector::query_mandelbrot_to_julia(node_id, context)?;
			let julia_slice = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			Ok(vec![node_inspector::vec2_widget(
				julia_slice,
				"X",
				"Y",
				"",
				None,
				false,
				mandelbrot_to_julia.is_some_and(|percent| percent <= 0.),
			)])
		}),
	);
	map.insert(
		"noise_inspector_cellular_jitter".to_string(),
		Box::new(|node_id, index, context| {
			let (_, coherent_noise_active, cellular_noise_active, _, _, _) = node_inspector::query_noise_pattern_state(node_id, context)?;
			let cellular_jitter = node_inspector::number_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				NumberInput::default()
					.mode_range()
					.range_min(Some(0.))
					.range_max(Some(1.))
					.disabled(!coherent_noise_active || !cellular_noise_active),
			);
			Ok(vec![cellular_jitter.into()])
		}),
	);
	map.insert(
		"vary_fill_colors_gradient".to_string(),
		Box::new(|node_id, index, context| {
			let gradient_row = node_inspector::color_widget(ParameterWidgetsInfo::at_index(node_id, index, true, context), ColorInput::default().allow_none(false));
			Ok(vec![gradient_row])
		}),
	);
	map.insert(
		"vary_fill_colors_seed".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_seed_widget(node_id, index, context, vector::vary_fill_colors::RandomizeInput)),
	);
	map.insert(
		"vary_fill_colors_repeat_every".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_repeat_every_widget(node_id, index, context, vector::vary_fill_colors::RandomizeInput)),
	);
	map.insert(
		"vary_stroke_colors_gradient".to_string(),
		Box::new(|node_id, index, context| {
			let gradient_row = node_inspector::color_widget(ParameterWidgetsInfo::at_index(node_id, index, true, context), ColorInput::default().allow_none(false));
			Ok(vec![gradient_row])
		}),
	);
	map.insert(
		"vary_stroke_colors_seed".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_seed_widget(node_id, index, context, vector::vary_stroke_colors::RandomizeInput)),
	);
	map.insert(
		"vary_stroke_colors_repeat_every".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_repeat_every_widget(node_id, index, context, vector::vary_stroke_colors::RandomizeInput)),
	);
	map.insert(
		"vary_rotations_seed".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_seed_widget(node_id, index, context, transform_nodes::vary_rotations::RandomizeInput)),
	);
	map.insert(
		"vary_rotations_repeat_every".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_repeat_every_widget(node_id, index, context, transform_nodes::vary_rotations::RandomizeInput)),
	);
	map.insert(
		"vary_scales_seed".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_seed_widget(node_id, index, context, transform_nodes::vary_scales::RandomizeInput)),
	);
	map.insert(
		"vary_scales_repeat_every".to_string(),
		Box::new(|node_id, index, context| node_inspector::vary_repeat_every_widget(node_id, index, context, transform_nodes::vary_scales::RandomizeInput)),
	);
	map.insert("fallback_suppress_error".to_string(), Box::new(node_inspector::fallback_suppress_error_widget));
	map.insert(
		"transform_rotation".to_string(),
		Box::new(|node_id, index, context| {
			let mut widgets = node_inspector::start_widgets(&ParameterWidgetsInfo::at_index(node_id, index, true, context));

			let document_node = node_inspector::get_document_node(node_id, context)?;
			let Some(input) = document_node.inputs.get(index) else {
				return Err("Input not found in transform rotation input override".to_string());
			};
			if let Some(&TaggedValue::Number(val)) = input.as_non_exposed_value() {
				widgets.extend_from_slice(&[
					Separator::new(SeparatorStyle::Unrelated).widget_instance(),
					NumberInput::new(Some(val))
						.unit("°")
						.mode(NumberInputMode::Range)
						.range_min(Some(-180.))
						.range_max(Some(180.))
						.on_update(node_inspector::update_value_at_index(
							|number_input: &NumberInput| TaggedValue::Number(number_input.value.unwrap()),
							node_id,
							index,
						))
						.on_commit(node_inspector::commit_value)
						.widget_instance(),
				]);
			}

			Ok(vec![LayoutGroup::row(widgets)])
		}),
	);
	// Translation uses a Vec2 widget with X/Y labels and a "px" unit suffix
	map.insert(
		"transform_translation".to_string(),
		Box::new(|node_id, index, context| {
			Ok(vec![node_inspector::vec2_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				"X",
				"Y",
				" px",
				None,
				false,
				false,
			)])
		}),
	);
	// Scale uses a Vec2 widget with W/H labels and an "x" unit suffix
	map.insert(
		"transform_scale".to_string(),
		Box::new(|node_id, index, context| {
			Ok(vec![node_inspector::vec2_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				"W",
				"H",
				"x",
				None,
				false,
				false,
			)])
		}),
	);
	// Skew has a custom override that maps to degrees
	map.insert(
		"transform_skew".to_string(),
		Box::new(|node_id, index, context| {
			let mut widgets = node_inspector::start_widgets(&ParameterWidgetsInfo::at_index(node_id, index, true, context));

			let document_node = node_inspector::get_document_node(node_id, context)?;
			let Some(input) = document_node.inputs.get(index) else {
				return Err("Input not found in transform skew input override".to_string());
			};
			if let Some(&TaggedValue::DVec2(val)) = input.as_non_exposed_value() {
				widgets.extend_from_slice(&[
					Separator::new(SeparatorStyle::Unrelated).widget_instance(),
					NumberInput::new(Some(val.x))
						.label("X")
						.unit("°")
						.min(-89.9)
						.max(89.9)
						.on_update(node_inspector::update_value_at_index(
							move |input: &NumberInput| TaggedValue::DVec2(DVec2::new(input.value.unwrap(), val.y)),
							node_id,
							index,
						))
						.on_commit(node_inspector::commit_value)
						.widget_instance(),
					Separator::new(SeparatorStyle::Related).widget_instance(),
					NumberInput::new(Some(val.y))
						.label("Y")
						.unit("°")
						.min(-89.9)
						.max(89.9)
						.on_update(node_inspector::update_value_at_index(
							move |input: &NumberInput| TaggedValue::DVec2(DVec2::new(val.x, input.value.unwrap())),
							node_id,
							index,
						))
						.on_commit(node_inspector::commit_value)
						.widget_instance(),
				]);
			}

			Ok(vec![LayoutGroup::row(widgets)])
		}),
	);
	map.insert(
		"text_area".to_string(),
		Box::new(|node_id, index, context| Ok(vec![LayoutGroup::row(node_inspector::text_area_widget(ParameterWidgetsInfo::at_index(node_id, index, true, context)))])),
	);
	map.insert(
		// A math expression, flagged with a warning icon while it fails to parse
		"math_expression".to_string(),
		Box::new(|node_id, index, context| {
			let info = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			Ok(vec![LayoutGroup::row(node_inspector::math_expression_widget(info, false))])
		}),
	);
	map.insert(
		// Like `math_expression`, but taking only a lone operator or function name like `+` or `min` to apply across the node's items
		"math_operator".to_string(),
		Box::new(|node_id, index, context| {
			let info = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			Ok(vec![LayoutGroup::row(node_inspector::math_expression_widget(info, true))])
		}),
	);
	map.insert(
		"text_font".to_string(),
		Box::new(|node_id, index, context| {
			// Lazily load the font catalog (like the Text tool) so the dropdown has entries
			if context.fonts.font_catalog.is_empty() {
				context.responses.add(FontsMessage::LoadCatalog);
			}
			let (font, style) = node_inspector::font_inputs(ParameterWidgetsInfo::at_index(node_id, index, true, context));
			let mut result = vec![LayoutGroup::row(font)];
			if let Some(style) = style {
				result.push(LayoutGroup::row(style));
			}
			Ok(result)
		}),
	);
	map.insert(
		"image_file".to_string(),
		Box::new(|node_id, index, context| {
			let widgets = node_inspector::resource_widget(ParameterWidgetsInfo::at_index(node_id, index, true, context), vec![TypeFilter::raster()]);
			Ok(vec![LayoutGroup::row(widgets)])
		}),
	);
	map.insert(
		"lut_file".to_string(),
		Box::new(|node_id, index, context| {
			let widgets = node_inspector::resource_widget(ParameterWidgetsInfo::at_index(node_id, index, true, context), vec![TypeFilter::lut()]);
			Ok(vec![LayoutGroup::row(widgets)])
		}),
	);
	map.insert(
		"artboard_background".to_string(),
		Box::new(|node_id, index, context| {
			Ok(vec![node_inspector::color_widget(
				ParameterWidgetsInfo::at_index(node_id, index, true, context),
				ColorInput::default().allow_none(false),
			)])
		}),
	);
	map.insert(
		"text_align".to_string(),
		Box::new(|node_id, index, context| {
			let choices = enum_choice::<text::TextAlign>()
				.for_socket(ParameterWidgetsInfo::at_index(node_id, index, true, context))
				.inspector_row();
			Ok(vec![choices])
		}),
	);
	map.insert(
		"vec2_uv".to_string(),
		Box::new(|node_id, index, context| {
			let parameter_widgets_info = ParameterWidgetsInfo::at_index(node_id, index, true, context);
			Ok(vec![node_inspector::vec2_widget(parameter_widgets_info, "U", "V", "", None, false, false)])
		}),
	);
	map
}

pub fn resolve_network_node_type(identifier: &str) -> Option<&'static DocumentNodeDefinition> {
	resolve_document_node_type(&DefinitionIdentifier::Network(identifier.into()))
}

pub fn resolve_proto_node_type(identifier: ProtoNodeIdentifier) -> Option<&'static DocumentNodeDefinition> {
	resolve_proto_node_definition(&identifier)
}

/// The proto node definitions keyed by their identifier, so a lookup can borrow it.
static PROTO_NODE_DEFINITIONS: once_cell::sync::Lazy<HashMap<ProtoNodeIdentifier, &'static DocumentNodeDefinition>> = once_cell::sync::Lazy::new(|| {
	DOCUMENT_NODE_TYPES
		.iter()
		.filter_map(|(identifier, definition)| match identifier {
			DefinitionIdentifier::ProtoNode(identifier) => Some((identifier.clone(), definition)),
			_ => None,
		})
		.collect()
});

/// Looks up a proto node's definition without taking its identifier, for reads frequent enough that a clone per call would show.
pub fn resolve_proto_node_definition(identifier: &ProtoNodeIdentifier) -> Option<&'static DocumentNodeDefinition> {
	PROTO_NODE_DEFINITIONS.get(identifier).copied()
}

pub fn resolve_document_node_type(identifier: &DefinitionIdentifier) -> Option<&'static DocumentNodeDefinition> {
	DOCUMENT_NODE_TYPES.get(identifier)
}

/// The current version of the network definition `identifier`, or 1 for a reference that names no definition.
pub fn network_definition_version(identifier: &str) -> u32 {
	resolve_network_node_type(identifier).map_or(1, |definition| definition.version)
}

impl InputTypeConstraint {
	#[must_use]
	fn type_name(ty: &Type) -> String {
		ty.nested_type().to_string()
	}

	/// Find types that satisfy both constraints
	#[must_use]
	fn intersection(self, other: Self) -> Self {
		match (self, other) {
			(Self::Limited(a), Self::Limited(b)) => Self::Limited(a.intersection(&b).cloned().collect()),
			(Self::Limited(a), Self::All) | (Self::All, Self::Limited(a)) => Self::Limited(a),
			(Self::All, Self::All) => Self::All,
		}
	}

	/// Construct a constraint that no types satisfy
	#[must_use]
	fn empty() -> Self {
		Self::Limited(Default::default())
	}

	/// Check if type satisfies the constraint
	#[must_use]
	pub(super) fn satisfies(&self, ty: &Type) -> bool {
		match self {
			Self::Limited(types) => types.contains(&Self::type_name(ty)),
			Self::All => true,
		}
	}

	/// Add a new type that the constraint satisfied. Returns true if the type is not previously added.
	fn insert(&mut self, ty: &Type) -> bool {
		match self {
			Self::Limited(types) => types.insert(Self::type_name(ty)),
			Self::All => false,
		}
	}

	fn insert_with_promotions(&mut self, ty: &Type) {
		static PROMOTION_SOURCES: once_cell::sync::Lazy<HashMap<Type, Vec<Type>>> = once_cell::sync::Lazy::new(|| {
			let mut sources: HashMap<Type, Vec<Type>> = HashMap::new();
			for node_io in interpreted_executor::node_registry::NODE_REGISTRY.values().flat_map(|implementations| implementations.keys()) {
				let [source] = node_io.inputs.as_slice() else { continue };
				let (source, target) = (source.nested_type(), node_io.return_value.nested_type());
				if Promotion::exists_between(source, target) {
					sources.entry(target.clone()).or_default().push(source.clone());
				}
			}
			sources
		});

		self.insert(ty);
		if let Some(sources) = PROMOTION_SOURCES.get(ty.nested_type()) {
			for source in sources {
				self.insert(source);
			}
		}
	}

	/// Check if a type reaches the constraint through any `input_adapter`, which converts or embeds a convertible element (such as a color literal feeding a
	/// `Graphic` paint wire) ahead of an input registered with one ranked type. Whether this input is one that gets an adapter isn't checked.
	#[must_use]
	fn satisfies_through_input_adapter(&self, ty: &Type) -> bool {
		let provided = Self::type_name(ty);

		interpreted_executor::node_registry::NODE_REGISTRY
			.iter()
			.filter(|(identifier, _)| identifier.as_str().starts_with("input_adapter<"))
			.flat_map(|(_, implementations)| implementations.keys())
			.any(|node_io| node_io.inputs.first().is_some_and(|from| Self::type_name(from) == provided) && self.satisfies(&node_io.return_value))
	}

	/// Check if a default value of this type is valid for the constraint.
	#[must_use]
	fn accepts_default_value(&self, ty: &Type) -> bool {
		// Empty types are used when the input must come from the graph so they can be skipped
		ty.nested_type() == &concrete!(()) || self.satisfies(ty) || self.satisfies_through_input_adapter(ty)
	}

	/// Compute the type constraint for one input. Note that this cannot use the infrastructure in the node network interface as the node is not placed in a network.
	#[must_use]
	fn compute_constraint_for_input(template_document_node: &NodeTemplate, name: &str, input_index: usize) -> Self {
		// Add input type from node implementation
		match &template_document_node.implementation {
			// TODO: This does not consider the constrains by nodes not directly connected to the import
			NodeTemplateImplementation::Network(nested_network) => {
				// Find all inputs connected to the relevant import
				fn valid_types_from_node(child_node: &NodeTemplate, name: &str, input_index: usize) -> impl Iterator<Item = InputTypeConstraint> {
					let all_inputs = child_node.inputs.iter().enumerate();
					let input_for_import = all_inputs.filter(move |(_, child_input)| matches!(child_input, NodeInput::Import { import_index, .. }  if *import_index == input_index));
					input_for_import.map(move |(index, _)| InputTypeConstraint::compute_constraint_for_input(child_node, name, index))
				}
				let all_type_constraints = nested_network.nodes.values().flat_map(|node| valid_types_from_node(node, name, input_index));
				// The type fed to the network must satisfy all protonodes it is connected to
				let intersection_of_constraints = all_type_constraints.reduce(|a, b| a.intersection(b));
				// If no constraints, then all types are accepted
				intersection_of_constraints.unwrap_or(Self::All)
			}
			NodeTemplateImplementation::ProtoNode(proto_node_identifier) => {
				// The passthrough node has no implementations but accepts all types (it is filtered from the compiled network)
				if proto_node_identifier == &graphene_std::ops::passthrough::IDENTIFIER {
					return Self::All;
				}

				let Some(implementations) = interpreted_executor::node_registry::NODE_REGISTRY.get(proto_node_identifier) else {
					warn!("No implementations found for protonode {proto_node_identifier} in {name}");
					return Self::All;
				};

				// Find the union of all the possible types from the dynamic executor implementations
				let mut result_accepted = Self::empty();
				for node_io in implementations.keys() {
					if let Some(input_type) = node_io.inputs.get(input_index) {
						result_accepted.insert_with_promotions(input_type);
					}
				}
				let input_types = implementations.keys().filter_map(|node_io| node_io.inputs.get(input_index).cloned()).collect();
				if let Some(adapter) = preprocessor::input_adapter_identifier(&input_types, &interpreted_executor::node_registry::NODE_REGISTRY)
					&& let Some(adapters) = interpreted_executor::node_registry::NODE_REGISTRY.get(&adapter)
				{
					for node_io in adapters.keys() {
						let target = node_io.return_value.nested_type();
						if input_types.iter().any(|input| input.nested_type() == target || Promotion::exists_between(target, input.nested_type()))
							&& let Some(source) = node_io.inputs.first()
						{
							result_accepted.insert(source);
						}
					}
				}
				result_accepted
			}
			NodeTemplateImplementation::Definition(_) => {
				warn!("Input types for definition node {name} not supported");
				Self::All
			}
		}
	}

	/// Compute the type constraints for each input, validating that the current input satisfies the value.
	#[must_use]
	pub(super) fn constraints_for_all_inputs(template_document_node: &NodeTemplate, name: &str) -> Vec<Self> {
		let input_indices = 0..template_document_node.inputs.len();
		let all_input_constraints: Vec<_> = input_indices.map(|input_index| Self::compute_constraint_for_input(template_document_node, name, input_index)).collect();

		// Validate that the current inputs are valid
		for (index, (constraint, input)) in all_input_constraints.iter().zip(&template_document_node.inputs).enumerate() {
			if let Some(value) = input.as_value() {
				let input_ty = value.ty();
				if !constraint.accepts_default_value(&input_ty) {
					warn!("The default value for input index {index} node {name} is {input_ty}, but does not satisfy {constraint:?}");
				}
			}
		}

		all_input_constraints
	}
}

/// The node catalog's entries, ordered by category and then by their positions within it.
pub fn collect_node_types() -> Vec<FrontendNodeType> {
	let mut node_types: Vec<FrontendNodeType> = DOCUMENT_NODE_TYPES
		.iter()
		.filter(|(_, definition)| !registry::is_hidden_category(definition.category))
		.filter(|(_, definition)| cfg!(debug_assertions) || !registry::is_development_category(definition.category))
		.map(|(identifier, definition)| {
			let mut name = definition.node_template.display_name.clone();
			if name.is_empty() {
				name = identifier.implementation_name_from_identifier()
			}
			FrontendNodeType {
				identifier: identifier.serialized(),
				input_types: InputTypeConstraint::constraints_for_all_inputs(&definition.node_template, &name),
				name,
				category: definition.category.to_string(),
				catalog_position: definition.catalog_position.unwrap_or_default(),
			}
		})
		.collect();

	node_types.sort_by(|a, b| {
		registry::category_sort_key(&a.category)
			.cmp(&registry::category_sort_key(&b.category))
			.then_with(|| a.catalog_position.cmp(&b.catalog_position))
	});
	node_types
}

pub fn collect_node_descriptions() -> Vec<(String, String)> {
	DOCUMENT_NODE_TYPES
		.iter()
		.map(|(identifier, definition)| (identifier.serialized(), definition.description.to_string()))
		.collect()
}

/// The identifiers of the catalog's network nodes.
pub fn network_node_identifiers() -> impl Iterator<Item = &'static str> {
	DOCUMENT_NODE_TYPES.keys().filter_map(|identifier| match identifier {
		DefinitionIdentifier::Network(name) => Some(name.as_str()),
		DefinitionIdentifier::ProtoNode(_) => None,
	})
}

impl DocumentNodeDefinition {
	/// Converts the [DocumentNodeDefinition] type to a [NodeTemplate], using the provided `input_override` and falling back to the default inputs.
	/// `input_override` does not have to be the correct length.
	pub fn node_template_input_override(&self, input_override: impl IntoIterator<Item = Option<NodeInput>>) -> NodeTemplate {
		let mut template = self.node_template.clone();
		// TODO: Replace the .enumerate() with changing the iterator to take a tuple of (index, input) so the user is forced to provide the correct index
		input_override.into_iter().enumerate().for_each(|(index, input_override)| {
			if let Some(input_override) = input_override {
				// Only value inputs should be overridden, since node inputs change graph structure and must be handled by the network interface.
				// However, this would require changing some tooling which creates multiple nodes at once, before they are inserted into the network.
				// debug_assert!(input_override.as_node().is_none(), "Node inputs are not supported in input overrides");
				template.inputs[index] = input_override;
			}
		});

		// Ensure that the input metadata is initialized for every input of every node
		template.normalize_input_metadata();

		template
	}

	/// Converts the [DocumentNodeDefinition] type to a [NodeTemplate], completely default.
	pub fn default_node_template(&self) -> NodeTemplate {
		self.node_template_input_override(self.node_template.inputs.clone().into_iter().map(Some))
	}
}

#[cfg(test)]
mod test {
	use super::{DOCUMENT_NODE_TYPES, DefinitionIdentifier, resolve_network_node_type};
	use crate::test_utils::test_prelude::*;
	use graph_craft::document::NodeId;

	#[test]
	fn rasterize_defaults_to_a_1000_px_square_at_full_resolution() {
		use glam::DAffine2;
		use graph_craft::document::value::TaggedValue;
		use graphene_std::platform_application_io::rasterize;

		let definition = super::resolve_proto_node_definition(&rasterize::IDENTIFIER).expect("Rasterize should have a definition");
		let extent = definition.node_template.input(rasterize::ExtentInput).and_then(|input| input.as_value());
		let resolution = definition.node_template.input(rasterize::ResolutionInput).and_then(|input| input.as_value());

		// The square from (0, 0) to (1000, 1000)
		let expected_extent = DAffine2::from_scale_angle_translation(DVec2::splat(1000.), 0., DVec2::splat(500.));
		assert_eq!(extent, Some(&TaggedValue::DAffine2(expected_extent)));
		assert_eq!(resolution, Some(&TaggedValue::DVec2(DVec2::splat(1000.))));
	}

	// The executor input the compiler fills in has no type yet, which mustn't rule out every implementation
	#[tokio::test]
	async fn a_new_rasterize_node_offers_types_for_its_artwork() {
		use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
		use graphene_std::platform_application_io::rasterize;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(rasterize::IDENTIFIER)).await;

		let interface = &editor.active_document().network_interface;
		let artwork_types = interface.potential_valid_input_types(&InputConnector::node_at_index(node_id, 0), &[]);
		assert!(!artwork_types.is_empty(), "the artwork input should accept the types Rasterize is implemented for");
	}

	// Guards the embedded Map body chain (Read Item -> Extract Transform -> Decompose Translation -> As Vector) against registry drift
	#[tokio::test]
	async fn origins_to_polyline_resolves_and_evaluates() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 10., 10.).await;

		let layer = editor.active_document().metadata().all_layers().next().expect("drawing a rectangle should create a layer");
		let node_id = NodeId::new();
		let node_template = resolve_network_node_type("Origins to Polyline")
			.expect("the Origins to Polyline definition should exist")
			.default_node_template();
		editor
			.handle_message(NodeGraphMessage::InsertNode {
				node_id,
				node_template: Box::new(node_template),
			})
			.await;
		editor.handle_message(NodeGraphMessage::MoveNodeToChainStart { node_id, parent: layer }).await;
	}

	// Guards the unconnected Path input, whose default must match the rank of the Morph connector it feeds
	#[tokio::test]
	async fn blend_resolves_and_evaluates_with_default_inputs() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 10., 10.).await;

		let layer = editor.active_document().metadata().all_layers().next().expect("drawing a rectangle should create a layer");
		let node_id = NodeId::new();
		let node_template = resolve_network_node_type("Blend").expect("the Blend definition should exist").default_node_template();
		editor
			.handle_message(NodeGraphMessage::InsertNode {
				node_id,
				node_template: Box::new(node_template),
			})
			.await;
		editor.handle_message(NodeGraphMessage::MoveNodeToChainStart { node_id, parent: layer }).await;
	}

	// Guards the `optional_f64` widget override against holding the node metadata lock while building rows that lock it again
	#[tokio::test]
	async fn optional_f64_inspector_row_builds() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let node_id = editor
			.create_node_by_name(DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::qr_code::IDENTIFIER))
			.await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node_id] }).await;
		editor.handle_message(InspectorMessage::Refresh).await;
	}

	// Every category the catalog lists has a place in its order, and every place in the order still holds nodes
	#[test]
	fn catalog_categories_match_the_category_order() {
		use super::DOCUMENT_NODE_TYPES;
		use graphene_std::registry::{CATEGORY_ORDER, is_development_category, is_hidden_category};
		use std::collections::HashSet;

		let categories: HashSet<&str> = DOCUMENT_NODE_TYPES
			.values()
			.map(|definition| definition.category)
			.filter(|category| !is_hidden_category(category) && !is_development_category(category))
			.collect();

		let unordered: Vec<_> = categories.iter().filter(|category| !CATEGORY_ORDER.contains(category)).collect();
		assert!(unordered.is_empty(), "categories missing from `CATEGORY_ORDER`: {unordered:?}");

		let empty: Vec<_> = CATEGORY_ORDER.iter().filter(|category| !categories.contains(*category)).collect();
		assert!(empty.is_empty(), "`CATEGORY_ORDER` lists categories with no nodes: {empty:?}");
	}

	#[test]
	fn catalog_positions_are_unique_and_without_gaps() {
		use std::collections::BTreeMap;

		let mut categories: BTreeMap<String, Vec<((u32, u32), String)>> = BTreeMap::new();
		for node_type in super::collect_node_types() {
			categories.entry(node_type.category).or_default().push((node_type.catalog_position, node_type.name));
		}

		for (category, nodes) in categories {
			let mut previous = (0, 0);
			for ((group, position), name) in nodes {
				let continues_group = (group, position) == (previous.0, previous.1 + 1) && previous.0 > 0;
				let starts_group = (group, position) == (previous.0 + 1, 1);
				assert!(continues_group || starts_group, "'{name}' is at {group}, {position} in '{category}', which can't follow {previous:?}");
				previous = (group, position);
			}
		}
	}

	#[test]
	fn every_bumped_network_definition_has_a_migration_leading_to_it() {
		let targets: Vec<_> = migration_core::registered_migrations().iter().map(|migration| migration.target()).collect();

		for (identifier, definition) in DOCUMENT_NODE_TYPES.iter() {
			if !matches!(identifier, DefinitionIdentifier::Network(_)) || definition.version == 1 {
				continue;
			}

			let declaration = migration_core::Declaration::network(definition.identifier, definition.version);
			assert!(targets.contains(&declaration), "{declaration} has no migration leading to it");
		}
	}
}

#[cfg(test)]
mod test_type_constraints {
	use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
	use crate::messages::portfolio::document::node_graph::utility_types::InputTypeConstraint;
	use crate::messages::portfolio::document::utility_types::network_interface::{NodeNetworkTemplate, NodeTemplate, NodeTemplateImplementation};
	use crate::test_utils::test_prelude::*;
	use core_types::{Ctx, list::Item};
	use graph_craft::document::{NodeId, NodeInput};
	use graphene_std::{Type, concrete, generic};
	use node_macro;

	#[track_caller]
	fn all_satisifed(constraint: &InputTypeConstraint, values: impl IntoIterator<Item = Type>) {
		for ty in values {
			assert!(constraint.satisfies(&ty), "{ty} not satisfied by {:#?}", constraint);
		}
	}

	#[test]
	fn every_definition_default_value_satisfies_its_constraint() {
		let mut violations = Vec::new();
		for definition in super::DOCUMENT_NODE_TYPES.values() {
			let name = &definition.node_template.display_name;
			let constraints = InputTypeConstraint::constraints_for_all_inputs(&definition.node_template, name);

			for (index, (constraint, input)) in constraints.iter().zip(&definition.node_template.inputs).enumerate() {
				if let Some(value) = input.as_value()
					&& !constraint.accepts_default_value(&value.ty())
				{
					violations.push(format!("{name} input {index}: {} does not satisfy {constraint:?}", value.ty()));
				}
			}
		}

		assert!(violations.is_empty(), "Default values rejected by their input constraints:\n{}", violations.join("\n"));
	}

	#[node_macro::node(category(""))]
	fn test_wire_ranks(_: impl Ctx, content: core_types::list::List<f64>, item: Item<f64>, bundle: Item<core_types::list::Bundle<f64>>) -> core_types::list::List<f64> {
		let _ = (item, bundle);
		content
	}

	#[test]
	fn template_constraints_respect_wire_ranks() {
		use core_types::list::Bundle;

		let node_type = resolve_proto_node_type(test_wire_ranks::IDENTIFIER).unwrap();
		let constraints = InputTypeConstraint::constraints_for_all_inputs(&node_type.node_template, "rank test");
		for (input_index, expected) in [[true, true, true], [true, false, false], [false, true, true]].into_iter().enumerate() {
			for (source, expected) in [core_types::item!(f64), core_types::list!(f64), core_types::item!(Bundle<f64>)].into_iter().zip(expected) {
				assert_eq!(constraints[input_index].satisfies(&source), expected, "input {input_index} accepting {source}");
			}
		}
	}

	#[test]
	fn passthrough() {
		let node_type = resolve_proto_node_type(graphene_std::ops::passthrough::IDENTIFIER).expect("passthrough node");
		let constraint = InputTypeConstraint::constraints_for_all_inputs(&node_type.node_template, "name");
		assert_eq!(constraint, vec![InputTypeConstraint::All]);
	}

	#[node_macro::node(category(""))]
	fn test_node_accept_f32_f64_dvec2<T: std::any::Any>(_: impl Ctx, #[implementations(f32, f64, DVec2)] a: Item<T>, _b: Item<bool>) -> Item<T> {
		a
	}

	#[test]
	fn single_protonode() {
		let node_type = resolve_proto_node_type(test_node_accept_f_32_f_64_dvec_2::IDENTIFIER).expect("test node to exist");
		let constraint = InputTypeConstraint::constraints_for_all_inputs(&node_type.node_template, "name");
		all_satisifed(&constraint[0], [concrete!(f32), concrete!(f64), concrete!(glam::DVec2)]);
		assert!(!constraint[0].satisfies(&concrete!(String)));
		all_satisifed(&constraint[1], [concrete!(bool)]);
	}

	#[node_macro::node(category(""))]
	fn test_node_accept_f32_f64_string<T: std::any::Any>(_: impl Ctx, #[implementations(f32, f64, String)] a: Item<T>, _b: Item<bool>) -> Item<T> {
		a
	}

	#[test]
	fn single_protonode2() {
		let node_type = resolve_proto_node_type(test_node_accept_f_32_f_64_string::IDENTIFIER).expect("test node to exist");
		let constraint = InputTypeConstraint::constraints_for_all_inputs(&node_type.node_template, "name");
		all_satisifed(&constraint[0], [concrete!(f32), concrete!(f64), concrete!(String)]);
		assert!(!constraint[0].satisfies(&concrete!(glam::DVec2)));
		all_satisifed(&constraint[1], [concrete!(bool)]);
	}

	#[test]
	fn network() {
		let atan_definition = resolve_proto_node_type(test_node_accept_f_32_f_64_dvec_2::IDENTIFIER).expect("test node to exist");
		let min_definition = resolve_proto_node_type(test_node_accept_f_32_f_64_string::IDENTIFIER).expect("test node to exist");
		let atan_node = atan_definition.node_template_input_override([Some(NodeInput::import(generic!(X), 0))]);
		let min_node = min_definition.node_template_input_override([Some(NodeInput::import(generic!(X), 0))]);
		let inner_network = NodeNetworkTemplate {
			exports: vec![NodeInput::node(NodeId(10), 0)],
			nodes: [(NodeId(10), atan_node), (NodeId(11), min_node)].into_iter().collect(),
			..Default::default()
		};

		let node = NodeTemplate {
			inputs: vec![NodeInput::import(generic!(X), 0)],
			implementation: NodeTemplateImplementation::Network(inner_network),
			..Default::default()
		};
		let constraint = InputTypeConstraint::compute_constraint_for_input(&node, "name", 0);
		all_satisifed(&constraint, [concrete!(f32), concrete!(f64)]);
		assert!(!constraint.satisfies(&concrete!(String)));
		assert!(!constraint.satisfies(&concrete!(glam::DVec2)));
	}
}
