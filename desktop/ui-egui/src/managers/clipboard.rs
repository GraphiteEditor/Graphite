use crate::components::editor::{self, Editor};
use egui::text_selection::LabelSelectionState;
use egui::{Context, Event, OutputCommand};
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_wasm_wrapper::EditorCommand;

pub(crate) fn handle_message(message: FrontendMessage, ctx: &Context, editor: &mut Editor, events: &mut Vec<Event>) -> Option<FrontendMessage> {
	match message {
		FrontendMessage::TriggerSelectionRead { cut } => {
			let (selection, focused) = editor::frame(ctx, |frame| (frame.text_field_selection.clone(), frame.text_field_focused));
			let Some(content) = selection else {
				if focused {
					return None;
				}
				if ctx.plugin::<LabelSelectionState>().lock().has_selection() {
					events.push(Event::Copy);
					editor.selection_read = Some(cut);
				} else {
					editor.commands.push(EditorCommand::ReadSelection { content: None, cut }.into());
				}
				return None;
			};
			if cut {
				events.push(Event::Cut);
			}
			editor.commands.push(EditorCommand::ReadSelection { content: Some(content), cut }.into());
		}
		FrontendMessage::TriggerSelectionWrite { content } => events.push(Event::Paste(content)),
		message => return Some(message),
	}
	None
}

pub(crate) fn answer_selection_read(editor: &mut Editor, commands: &[OutputCommand]) {
	let Some(cut) = editor.selection_read.take() else { return };
	let content = commands.iter().find_map(|command| match command {
		OutputCommand::CopyText(text) => Some(text.clone()),
		_ => None,
	});
	editor.commands.push(EditorCommand::ReadSelection { content, cut }.into());
}
