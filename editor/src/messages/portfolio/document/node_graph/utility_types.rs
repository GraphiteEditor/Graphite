use glam::IVec2;
use graph_craft::document::NodeId;
use graphene_std::{Type, simplify_identifier_name};

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FrontendGraphDataType {
	#[default]
	General,
	Number,
	Artboard,
	Graphic,
	Vector,
	/// Color, Gradient, and Image: a color sampled over zero, one, or two dimensions.
	Sampler,
	Typography,
	Invalid,
}

impl FrontendGraphDataType {
	pub fn from_type(input: &Type) -> Self {
		// Color a wire by its element type, peeling a rank-0 `Item` or rank-1 `List` wrapper (and a whole-list `Bundle` cell) so all ranks share the element's color
		let nested_type = input.nested_type();
		let element = match nested_type.bundle_element_name() {
			Some(bundle_element) => simplify_identifier_name(bundle_element),
			None => nested_type.list_element().unwrap_or(nested_type).identifier_name(),
		};

		match element.as_str() {
			"Vector" => Self::Vector,
			// A generator is placed content, like any graphic
			"Graphic" | "Generator" => Self::Graphic,
			"Artboard" => Self::Artboard,
			"Color" | "Gradient" | "Image" => Self::Sampler,
			"String" => Self::Typography,
			"f64" | "i64" | "bool" | "DVec2" | "DAffine2" => Self::Number,
			_ => Self::General,
		}
	}
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InputTooltip {
	pub name: String,
	pub description: String,
	pub resolved_type: String,
	pub valid_types: Vec<String>,
	/// Whether a wire feeds this input.
	pub connected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputTooltip {
	pub name: String,
	pub description: String,
	pub resolved_type: String,
	/// Every type this output could produce given its node's current inputs, or empty where that isn't known.
	pub possible_types: Vec<String>,
	/// Whether this output feeds at least one wire.
	pub connected: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputTypeConstraint {
	Limited(std::collections::BTreeSet<String>),
	All,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrontendNodeType {
	pub identifier: String,
	pub name: String,
	pub category: String,
	/// The node's group within its category and its position within that group.
	pub catalog_position: (u32, u32),
	pub input_types: Vec<InputTypeConstraint>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DragStart {
	pub start_x: f64,
	pub start_y: f64,
	/// How many grid cells the drag had come when the nodes were last stored where it put them.
	#[cfg_attr(feature = "wasm", tsify(type = "[number, number]"))]
	pub stored: IVec2,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ContextMenuData {
	ModifyNode {
		node_id: NodeId,
		previewed: bool,
		/// Whether it can be previewed, which would change nothing for the node already feeding the graph's output, or can stop being previewed.
		can_toggle_preview: bool,
		can_be_layer: bool,
		currently_is_node: bool,
		has_selected_layers: bool,
		all_selected_layers_locked: bool,
		/// Whether the node names a table entry other nodes name too, which "Make Unique" gives it its own copy of.
		is_shared: bool,
	},
	CreateNode {
		compatible_type: Option<String>,
	},
	/// An import or export of the viewed network, by its index among the imports or the exports.
	ModifyImportExport {
		is_import: bool,
		index: usize,
		/// For an import, whether the subgraph node shows its input as a connector rather than as a parameter in the Inspector.
		exposed: bool,
		/// Whether any wire is attached to it within the subgraph.
		connected: bool,
		description: String,
		/// Where the description popover points, in node graph coordinates.
		description_anchor: (f64, f64),
		/// Whether it can be changed, unlike one in a read-only network or the document graph's own export, whose menu is grayed out.
		editable: bool,
	},
}

/// The node graph's open context menu, which the frontend shows at the pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextMenuInformation {
	/// The click point in graph coordinates, where a node created from the menu is placed.
	pub node_creation_coordinates: (i32, i32),
	pub context_menu_data: ContextMenuData,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeEvaluationError {
	pub node_path: Vec<NodeId>,
	pub message: String,
	pub cause: IncompleteCause,
}

/// Why a node has no complete result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IncompleteCause {
	Failed,
	/// The user stopped its work.
	Stopped,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Direction {
	Up,
	Down,
	Left,
	Right,
}

impl Direction {
	/// The one grid cell step in this direction.
	pub fn offset(self) -> IVec2 {
		match self {
			Direction::Up => IVec2::NEG_Y,
			Direction::Down => IVec2::Y,
			Direction::Left => IVec2::NEG_X,
			Direction::Right => IVec2::X,
		}
	}
}

/// Another peer's pointer over the node graph, in viewport pixels.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrontendRemoteCursor {
	pub x: f64,
	pub y: f64,
	pub name: String,
	/// A stand-in name, shown in italics.
	pub anonymous: bool,
	pub color: String,
	pub tool: Option<String>,
}
