use crate::data_transfer;
use editor::messages::prelude::FrontendMessage;

pub(crate) fn intercept_frontend_message(message: FrontendMessage) -> Option<FrontendMessage> {
	match message {
		FrontendMessage::TriggerClipboardRead { .. } => {
			data_transfer::read_clipboard();
		}
		FrontendMessage::TriggerClipboardWrite { content } => {
			data_transfer::write_clipboard(content);
		}
		m => return Some(m),
	}
	None
}
