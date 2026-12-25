use super::graph_ui::GraphName;
use super::utility_types::{Direction, NodeEvaluationError};
use crate::messages::input_mapper::utility_types::keyboard::Key;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{ChainInsertionPoint, ChainNodeCopy, InputConnector, NetworkConnectorKey, NodeTemplate, OutputConnector};
use crate::messages::prelude::*;
use glam::IVec2;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graph_craft::proto::GraphErrors;
use interpreted_executor::dynamic_executor::ResolvedDocumentNodeTypesDelta;

#[impl_message(Message, DocumentMessage, NodeGraph)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum NodeGraphMessage {
	AddNodes {
		nodes: Vec<(NodeId, NodeTemplate)>,
		new_ids: HashMap<NodeId, NodeId>,
	},
	AddPathNode,
	AddImport,
	/// Adds the import at `import_index` wired to `input_connector`, from a wire dragged out of a dimmed connector for adding one.
	/// Index 0 fills the empty primary, and any other is the next secondary import.
	AddImportAndConnect {
		import_index: usize,
		input_connector: InputConnector,
	},
	AddExport,
	AddPrimaryExport,
	AddSecondaryExport,
	Init,
	SelectedNodesUpdated,
	Copy,
	CreateNodeInLayerNoTransaction {
		node_type: DefinitionIdentifier,
		layer: LayerNodeIdentifier,
	},
	CreateNodeInLayerWithTransaction {
		node_type: DefinitionIdentifier,
		layer: LayerNodeIdentifier,
	},
	/// The node graph's context menu was dismissed or one of its entries picked.
	ContextMenuClosed,
	CreateNodeFromContextMenu {
		node_id: Option<NodeId>,
		node_type: DefinitionIdentifier,
		xy: Option<(i32, i32)>,
		add_transaction: bool,
	},
	/// Has a new node follow the pointer until it's placed or canceled. Without a type, it's a subgraph with nothing in it.
	StartPlacingNode {
		node_type: Option<DefinitionIdentifier>,
	},
	/// Clicked with a layer selected, adds an empty layer by it like the Layers panel does. Otherwise, or if dragged out of its button, has one follow the pointer.
	NewLayer,
	/// Brings the node following the pointer back to it as the graph changes beneath.
	UpdatePlacingNode,
	/// Places the node following the pointer, if there is one, where it is.
	FinishPlacingNode,
	/// Adds the node following the pointer to the document, within the transaction that `FinishPlacingNode` starts.
	InsertPlacedNode,
	/// Drops the node following the pointer, if there is one, as is done on turning to anything outside the graph.
	CancelPlacingNode,
	CreateWire {
		output_connector: OutputConnector,
		input_connector: InputConnector,
	},
	/// Wires an output into several inputs together, so the exports among them share one redirect dot if the output is an import.
	CreateWires {
		output_connector: OutputConnector,
		input_connectors: Vec<InputConnector>,
	},
	AppendWire {
		output_connector: OutputConnector,
		input_connector: InputConnector,
	},
	RemoveWire {
		input_connector: InputConnector,
		item: usize,
	},
	ConnectUpstreamOutputToInput {
		downstream_input: InputConnector,
		input_connector: InputConnector,
	},
	Cut,
	DeleteNodes {
		node_ids: Vec<NodeId>,
		delete_children: bool,
	},
	DeleteSelectedNodes {
		delete_children: bool,
	},
	/// Removes each redirect dot that the preceding operation left without a wire.
	RemoveOrphanedDots,
	DisconnectInput {
		input_connector: InputConnector,
	},
	/// Disconnects every wire an import feeds, or the wire feeding an export.
	DisconnectImportExport {
		index: NetworkConnectorKey,
	},
	EnterNestedNetwork,
	DuplicateSelectedNodes,
	ExposeInput {
		input_connector: InputConnector,
		set_to_exposed: bool,
		start_transaction: bool,
	},
	/// Whether the subgraph node shows its input for an import as a connector rather than as a parameter in the Inspector.
	/// A hidden primary import also disappears from the subgraph.
	ExposeEncapsulatingInput {
		input_index: usize,
		exposed: bool,
	},
	ExposePrimaryExport {
		exposed: bool,
	},
	InsertNode {
		node_id: NodeId,
		// Boxed to reduce size of enum (1120 bytes to 8 bytes)
		node_template: Box<NodeTemplate>,
	},
	InsertNodeBetween {
		node_id: NodeId,
		input_connector: InputConnector,
		insert_node_input_index: usize,
	},
	/// Splits the wire feeding an input with a new redirect dot centered on a grid point.
	InsertDotOnWire {
		node_id: NodeId,
		input_connector: InputConnector,
		x: i32,
		y: i32,
	},
	/// Runs the wires leaving an output through a new redirect dot centered on a grid point, so they fan out from the dot instead.
	InsertDotOnOutput {
		node_id: NodeId,
		output_connector: OutputConnector,
		x: i32,
		y: i32,
	},
	MergeSelectedNodes,
	MoveLayerToStack {
		layer: LayerNodeIdentifier,
		parent: LayerNodeIdentifier,
		insert_index: usize,
	},
	MoveLayersToStack {
		layers: Vec<LayerNodeIdentifier>,
		parent: LayerNodeIdentifier,
		insert_index: usize,
	},
	MoveNodeToChainStart {
		node_id: NodeId,
		parent: LayerNodeIdentifier,
	},
	MoveChainNodes {
		node_ids: Vec<NodeId>,
		layer: NodeId,
		insert_index: usize,
	},
	DuplicateChainNodes {
		node_ids: Vec<NodeId>,
		destination: Option<(NodeId, usize)>,
		select_copies: bool,
	},
	DuplicateNodesInFlow {
		node_ids: Vec<NodeId>,
	},
	PasteIntoChain {
		target: ChainInsertionPoint,
		copies: Vec<ChainNodeCopy>,
	},
	ReorderPinnedNode {
		node_id: NodeId,
		insert_index: usize,
	},
	SetChainPosition {
		node_id: NodeId,
	},
	InsertNodes {
		nodes: Vec<(NodeId, NodeTemplate)>,
	},
	PointerDown {
		shift_click: bool,
		control_click: bool,
		alt_click: bool,
		right_click: bool,
	},
	PointerMove {
		shift: Key,
	},
	PointerUp,
	PointerOutsideViewport {
		shift: Key,
	},
	/// Sent when the middle button is released where it was pressed in the graph, rather than having panned it.
	MiddleClick,
	/// Sent every frame while a dragged wire hovers a node, to expand it once the hover delay passes.
	WireHoverTick,
	AnimationTick,
	/// Sent once the first frame of the graph opening or closing has been drawn, to start its fade.
	StartReveal {
		waiting_since: f64,
	},
	ShakeNode,
	UpdateNodeGraphWidth,
	RemoveImport {
		import_index: usize,
	},
	RemoveExport {
		export_index: usize,
	},
	/// Removes an import or export, or hides it if it's the primary, since the primary slot always remains.
	RemoveImportExport {
		index: NetworkConnectorKey,
	},
	ReorderImport {
		start_index: usize,
		end_index: usize,
	},
	ReorderExport {
		start_index: usize,
		end_index: usize,
	},
	RunDocumentGraph,
	ForceRunDocumentGraph,
	SelectedNodesAdd {
		nodes: Vec<NodeId>,
	},
	SelectedNodesRemove {
		nodes: Vec<NodeId>,
	},
	SelectedNodesSet {
		nodes: Vec<NodeId>,
	},
	UpdateLayersInView,
	SendGraph,
	SetInputValue {
		node_id: NodeId,
		input_index: usize,
		value: Box<TaggedValue>,
	},
	SetInput {
		input_connector: InputConnector,
		input: NodeInput,
	},
	BeginEditName {
		name: GraphName,
	},
	EndEditName {
		name: Option<String>,
	},
	SetDisplayName {
		node_id: NodeId,
		/// The path to the network containing `node_id`. Empty for nodes at the root document network.
		/// Lets the rename target a node at any nesting depth, independent of the current selection network.
		network_path: Vec<NodeId>,
		alias: String,
		skip_adding_history_step: bool,
	},
	SetDisplayNameImpl {
		node_id: NodeId,
		network_path: Vec<NodeId>,
		alias: String,
	},
	/// Gives the node its own copy of the network it shares with other nodes.
	MakeUnique {
		node_id: NodeId,
	},
	SetToNodeOrLayer {
		node_id: NodeId,
		is_layer: bool,
	},
	ShiftNodePosition {
		node_id: NodeId,
		x: i32,
		y: i32,
	},
	/// Moves the selected nodes one grid cell with the arrow keys, as an undo step of its own.
	NudgeSelectedNodes {
		direction: Direction,
	},
	ShiftSelectedNodes {
		direction: Direction,
	},
	ShiftSelectedNodesByAmount {
		graph_delta: IVec2,
	},
	/// Draws the dragged nodes `offset` grid cells from where the drag started, stored once the drag finishes.
	DragSelectedNodes {
		offset: IVec2,
	},
	TogglePreview {
		node_id: NodeId,
	},
	TogglePreviewImpl {
		node_id: NodeId,
	},
	SetImportExportName {
		name: String,
		index: NetworkConnectorKey,
	},
	SetImportExportNameImpl {
		name: String,
		index: NetworkConnectorKey,
	},
	SetImportExportDescription {
		description: String,
		index: NetworkConnectorKey,
	},
	SetImportExportDescriptionImpl {
		description: String,
		index: NetworkConnectorKey,
	},
	ToggleSelectedAsLayersOrNodes,
	ToggleSelectedLocked,
	ToggleLocked {
		node_id: NodeId,
		/// The path to the network containing `node_id`. Empty for nodes at the root document network.
		/// Lets the toggle target a node at any nesting depth, independent of the current selection network.
		network_path: Vec<NodeId>,
	},
	SetLocked {
		node_id: NodeId,
		network_path: Vec<NodeId>,
		locked: bool,
	},
	ToggleSelectedIsPinned,
	ToggleSelectedVisibility,
	ToggleVisibility {
		node_id: NodeId,
		/// The path to the network containing `node_id`. Empty for nodes at the root document network.
		/// Lets the toggle target a node at any nesting depth, independent of the current selection network.
		network_path: Vec<NodeId>,
	},
	SetPinned {
		node_id: NodeId,
		pinned: bool,
	},
	SetVisibility {
		node_id: NodeId,
		network_path: Vec<NodeId>,
		visible: bool,
	},
	SetLockedOrVisibilitySideEffects {
		node_ids: Vec<NodeId>,
		network_path: Vec<NodeId>,
	},
	UpdateBoxSelection,
	UpdateHoveredConnector,
	/// Highlights the wire a dragged node would be inserted onto if dropped where it is, or stops highlighting one.
	UpdateWireInsertionPreview,
	UpdateImportsExports,
	/// Sends the Layers panel the details of every layer it has a row in view for.
	UpdateLayerPanel,
	/// Sends the Layers panel the details of the given layers.
	SendLayerPanelDetails {
		layers: Vec<NodeId>,
	},
	UpdateNewNodeGraph,
	UpdateTypes {
		#[serde(skip)]
		resolved_types: ResolvedDocumentNodeTypesDelta,
		#[serde(skip)]
		node_graph_errors: GraphErrors,
		#[serde(skip)]
		node_graph_warnings: GraphErrors,
	},
	UpdateEvaluationErrors {
		errors: Vec<NodeEvaluationError>,
	},
	UpdateActionButtons,
	UpdateGraphBarRight,
	UpdateHints,
	SendSelectedNodes,
}

impl NodeGraphMessage {
	/// The network this message writes, or `None` for one that only reads it or changes view state.
	pub fn edited_network<'a>(&'a self, selection_network_path: &'a [NodeId], breadcrumb_network_path: &'a [NodeId]) -> Option<&'a [NodeId]> {
		match self {
			Self::SetDisplayName { network_path, .. }
			| Self::SetDisplayNameImpl { network_path, .. }
			| Self::ToggleLocked { network_path, .. }
			| Self::SetLocked { network_path, .. }
			| Self::ToggleVisibility { network_path, .. }
			| Self::SetVisibility { network_path, .. }
			| Self::SetLockedOrVisibilitySideEffects { network_path, .. } => Some(network_path),
			Self::AddPathNode | Self::CreateNodeInLayerNoTransaction { .. } | Self::CreateNodeInLayerWithTransaction { .. } => Some(&[]),
			Self::AddImport
			| Self::AddImportAndConnect { .. }
			| Self::AddExport
			| Self::AddPrimaryExport
			| Self::AddSecondaryExport
			| Self::DisconnectImportExport { .. }
			| Self::ExposeEncapsulatingInput { .. }
			| Self::ExposePrimaryExport { .. }
			| Self::MergeSelectedNodes
			| Self::ReorderImport { .. }
			| Self::ReorderExport { .. }
			| Self::BeginEditName { .. }
			| Self::SetImportExportName { .. }
			| Self::SetImportExportNameImpl { .. }
			| Self::SetImportExportDescription { .. }
			| Self::SetImportExportDescriptionImpl { .. } => Some(breadcrumb_network_path),
			Self::AddNodes { .. }
			| Self::CreateNodeFromContextMenu { .. }
			| Self::CreateWire { .. }
			| Self::CreateWires { .. }
			| Self::AppendWire { .. }
			| Self::RemoveWire { .. }
			| Self::ConnectUpstreamOutputToInput { .. }
			| Self::Cut
			| Self::DeleteNodes { .. }
			| Self::DeleteSelectedNodes { .. }
			| Self::RemoveOrphanedDots
			| Self::DisconnectInput { .. }
			| Self::DuplicateSelectedNodes
			| Self::ExposeInput { .. }
			| Self::InsertNode { .. }
			| Self::InsertNodeBetween { .. }
			| Self::InsertDotOnWire { .. }
			| Self::InsertDotOnOutput { .. }
			| Self::MoveLayerToStack { .. }
			| Self::MoveLayersToStack { .. }
			| Self::MoveNodeToChainStart { .. }
			| Self::MoveChainNodes { .. }
			| Self::DuplicateChainNodes { .. }
			| Self::DuplicateNodesInFlow { .. }
			| Self::PasteIntoChain { .. }
			| Self::ReorderPinnedNode { .. }
			| Self::SetChainPosition { .. }
			| Self::InsertNodes { .. }
			| Self::ShakeNode
			| Self::RemoveImport { .. }
			| Self::RemoveExport { .. }
			| Self::RemoveImportExport { .. }
			| Self::SetInputValue { .. }
			| Self::SetInput { .. }
			| Self::MakeUnique { .. }
			| Self::SetToNodeOrLayer { .. }
			| Self::ShiftNodePosition { .. }
			| Self::NudgeSelectedNodes { .. }
			| Self::ShiftSelectedNodes { .. }
			| Self::ShiftSelectedNodesByAmount { .. }
			| Self::DragSelectedNodes { .. }
			| Self::ToggleSelectedAsLayersOrNodes
			| Self::ToggleSelectedLocked
			| Self::ToggleSelectedIsPinned
			| Self::ToggleSelectedVisibility
			| Self::SetPinned { .. } => Some(selection_network_path),
			Self::Init
			| Self::ContextMenuClosed
			| Self::SelectedNodesUpdated
			| Self::Copy
			| Self::EnterNestedNetwork
			| Self::PointerDown { .. }
			| Self::PointerMove { .. }
			| Self::PointerUp
			| Self::PointerOutsideViewport { .. }
			| Self::MiddleClick
			| Self::WireHoverTick
			| Self::AnimationTick
			| Self::StartReveal { .. }
			| Self::UpdateNodeGraphWidth
			| Self::RunDocumentGraph
			| Self::ForceRunDocumentGraph
			| Self::SelectedNodesAdd { .. }
			| Self::SelectedNodesRemove { .. }
			| Self::SelectedNodesSet { .. }
			| Self::UpdateLayersInView
			| Self::SendGraph
			| Self::EndEditName { .. }
			| Self::TogglePreview { .. }
			| Self::TogglePreviewImpl { .. }
			| Self::UpdateBoxSelection
			| Self::UpdateHoveredConnector
			| Self::UpdateWireInsertionPreview
			| Self::UpdateImportsExports
			| Self::UpdateLayerPanel
			| Self::SendLayerPanelDetails { .. }
			| Self::UpdateNewNodeGraph
			| Self::UpdateTypes { .. }
			| Self::UpdateEvaluationErrors { .. }
			| Self::UpdateActionButtons
			| Self::UpdateGraphBarRight
			| Self::UpdateHints
			| Self::SendSelectedNodes => None,
			// The node goes in the network it was made for, which is checked as it's placed
			Self::StartPlacingNode { .. } | Self::NewLayer | Self::UpdatePlacingNode | Self::FinishPlacingNode | Self::InsertPlacedNode | Self::CancelPlacingNode => None,
		}
	}
}
