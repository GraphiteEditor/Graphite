use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::portfolio::history::utility_types::HistoryPanelState;

#[derive(Default)]
pub(crate) struct HistoryStore {
	pub state: HistoryPanelState,
}

impl HistoryStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::UpdateHistoryPanel { state } => self.state = state,
			message => return Some(message),
		}
		None
	}
}
