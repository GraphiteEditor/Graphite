use crate::utility_functions::time::localize_timestamp;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::prelude::Message;
use graphite_wasm_wrapper::EditorCommand;

pub(crate) fn handle_message(message: FrontendMessage, commands: &mut Vec<Message>) -> Option<FrontendMessage> {
	let FrontendMessage::TriggerAboutGraphiteLocalizedCommitDate { commit_date } = message else {
		return Some(message);
	};
	let (localized_commit_date, localized_commit_year) = localize_timestamp(&commit_date);
	commands.push(
		EditorCommand::RequestAboutGraphiteDialogWithLocalizedCommitDate {
			localized_commit_date,
			localized_commit_year,
		}
		.into(),
	);
	None
}
