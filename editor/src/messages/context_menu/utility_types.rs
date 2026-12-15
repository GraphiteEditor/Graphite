use crate::messages::portfolio::document::utility_types::misc::DocumentId;
use graph_craft::document::NodeId;

/// An area of the UI, outside the viewport and the node graph, whose context menu this handler builds.
/// The frontend marks each area's element with the variant it stands for, and a right-click in it asks for that menu.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(PartialEq, Eq, Clone, Copy, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum ContextMenuArea {
	/// A layer's row in the Layers panel. Right-clicking a layer that isn't selected selects it first, so the menu acts on what it shows.
	Layer { id: NodeId },
	/// The selected layers, which a right-click on a layer outside the selection asks for once it has selected that layer.
	#[serde(skip)]
	LayersPanelSelection,
	/// The empty space below the layers in the Layers panel.
	LayersPanel,
	/// A document's tab above the viewport.
	DocumentTab { id: DocumentId },
	/// The primary and secondary color swatches below the tool shelf.
	WorkingColors,
}
