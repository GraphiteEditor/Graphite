use crate::messages::prelude::*;
use crate::node_graph_executor::InspectResult;
use graph_craft::document::NodeId;

/// The Data panel UI allows the user to visualize the output data of the selected node.
#[impl_message(Message, DocumentMessage, DataPanel)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DataPanelMessage {
	UpdateLayout {
		#[serde(skip)]
		inspect_result: Box<InspectResult>,
	},
	ClearLayout,
	/// Re-render the existing layout against the latest network interface state. Use this when node metadata
	/// (display name, visibility, locked, etc.) changes but the introspected output value hasn't.
	Refresh,

	PushToElementPath {
		step: PathStep,
	},
	TruncateElementPath {
		len: usize,
	},
	/// Selects a node referred to by the data in view, which stays in view until the selected node's own data is ready to show from its root.
	SelectReferencedNode {
		node_id: NodeId,
	},
	SetContextOverrides {
		overrides: graphene_std::ContextOverrides,
	},
	/// Sets which rows of a long table to send, being those the frontend has in or near view.
	SetRowsInView {
		rows: std::ops::Range<usize>,
	},
}

/// One hop in the breadcrumb path through nested data the Data panel is displaying.
/// Drilling into an item's element produces an `Element` step; drilling into one of an item's attributes produces an `Attribute` step.
#[derive(PartialEq, Eq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PathStep {
	Element(usize),
	Attribute { row: usize, key: String },
}
