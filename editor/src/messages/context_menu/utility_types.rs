use crate::messages::portfolio::document::utility_types::misc::DocumentId;
use graph_craft::document::NodeId;

/// An area of the UI, outside the viewport and the node graph, whose context menu this handler builds.
/// The frontend marks each area's element with the variant it stands for, and a right-click in it asks for that menu.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(PartialEq, Eq, Clone, Copy, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum ContextMenuArea {
	/// A layer's row in the Layers panel. Right-clicking a layer that isn't selected selects it first, so the menu acts on what it shows.
	Layer { id: NodeId },
	/// A node in a layer's chain in the Layers panel, shown beside the layer or in a row of its expanded chain. Right-clicking one that isn't selected selects it first.
	ChainNode { layer: NodeId, node: NodeId },
	/// The empty space below the layers in the Layers panel.
	LayersPanel,
	/// A document's tab above the viewport.
	DocumentTab { id: DocumentId },
	/// The primary and secondary color swatches below the tool shelf.
	WorkingColors,
}
