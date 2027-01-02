use crate::messages::prelude::*;

#[impl_message(Message, Defer)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum DeferMessage {
	SetGraphSubmissionIndex {
		execution_id: u64,
	},
	TriggerGraphRun {
		execution_id: u64,
		document_id: DocumentId,
	},
	AfterGraphRun {
		messages: Vec<Message>,
	},
	/// Like `AfterGraphRun`, with any input that comes meanwhile held until the messages have been handled, so everything happens in the order it was given.
	/// Input is only held until the render answers, so the messages are dropped if it fails, never starts, or has nothing to show yet.
	AfterGraphRunHoldingInput {
		messages: Vec<Message>,
	},
	/// Holds input until the frontend has answered which text is selected, for a cut or copy to come before what's done after it.
	HoldInputForSelection,
	SelectionRead,
	TriggerNavigationReady,
	AfterNavigationReady {
		messages: Vec<Message>,
	},
}
