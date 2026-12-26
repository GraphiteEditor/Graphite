use crate::components::editor::{self, Editor, SelectionRead};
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
					// A dialog covers the layers, so the shortcut isn't meant for them
					let or_layers = !editor.stores.dialog.visible;
					editor.selection_read = Some(SelectionRead { cut, or_layers });
				} else if !editor.stores.dialog.visible {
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
	let Some(SelectionRead { cut, or_layers }) = editor.selection_read.take() else { return };
	let content = commands.iter().find_map(|command| match command {
		OutputCommand::CopyText(text) => Some(text.clone()),
		_ => None,
	});
	if content.is_none() && !or_layers {
		return;
	}
	editor.commands.push(EditorCommand::ReadSelection { content, cut }.into());
}

#[cfg(test)]
mod tests {
	use super::*;

	fn copied(selection: Option<&str>, focused: bool, dialog_visible: bool) -> Vec<graphite_editor::messages::prelude::Message> {
		let ctx = Context::default();
		editor::frame(&ctx, |frame| {
			frame.text_field_selection = selection.map(str::to_string);
			frame.text_field_focused = focused;
		});

		let mut editor = Editor::default();
		editor.stores.dialog.visible = dialog_visible;
		handle_message(FrontendMessage::TriggerSelectionRead { cut: false }, &ctx, &mut editor, &mut Vec::new());
		editor.commands
	}

	#[test]
	fn copying_in_a_dialog_takes_its_selected_text_and_leaves_the_layers() {
		let read = |content: Option<&str>| {
			vec![
				EditorCommand::ReadSelection {
					content: content.map(str::to_string),
					cut: false,
				}
				.into(),
			]
		};

		assert_eq!(copied(Some("text"), true, true), read(Some("text")));
		assert!(copied(None, true, true).is_empty(), "nothing is selected in the text field");
		assert!(copied(None, false, true).is_empty(), "the layers are behind the dialog");
		assert_eq!(copied(None, false, false), read(None), "the layers are copied without a dialog");
	}
}
