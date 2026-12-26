use crate::components::editor::{self, Editor, FrameState, SelectionRead};
use crate::input::Translated;
use egui::text_selection::LabelSelectionState;
use egui::{Context, Event, OutputCommand};
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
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
					editor.selection_read = Some(SelectionRead { cut, or_layers, fallback: None });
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
		FrontendMessage::TriggerSelectionWrite { content } => events.push(Event::Paste(with_plain_line_breaks(&content))),
		message => return Some(message),
	}
	None
}

/// Cuts or copies a text field's selection by the shortcuts besides those with X and C that browsers have for it on Windows and Linux.
/// Those ask the editor, which would mean the selected layers if the field isn't focused anymore by the time it answers.
pub(crate) fn handle_other_shortcuts(event: &Translated, frame: &FrameState, events: &mut Vec<Event>, selection_read: &mut Option<SelectionRead>) {
	let Translated::Key {
		name: Some(name),
		down: true,
		modifiers,
		..
	} = event
	else {
		return;
	};
	let cut = match name.as_str() {
		"Delete" if *modifiers == ModifierKeys::SHIFT => true,
		"Insert" if *modifiers == ModifierKeys::CONTROL => false,
		_ => return,
	};
	if cfg!(target_os = "macos") || !frame.text_field_focused {
		return;
	}
	let Some(content) = frame.text_field_selection.clone() else { return };

	// The keys just before this one may still change the selection, so the text comes from egui once it has handled them
	events.push(if cut { Event::Cut } else { Event::Copy });
	*selection_read = Some(SelectionRead {
		cut,
		or_layers: false,
		fallback: Some(content),
	});
}

pub(crate) fn answer_selection_read(editor: &mut Editor, commands: &[OutputCommand]) {
	let Some(SelectionRead { cut, or_layers, fallback }) = editor.selection_read.take() else { return };
	let content = commands.iter().find_map(|command| match command {
		OutputCommand::CopyText(text) => Some(text.clone()),
		_ => None,
	});
	let content = content.or(fallback);
	if content.is_none() && !or_layers {
		return;
	}
	editor.commands.push(EditorCommand::ReadSelection { content, cut }.into());
}

/// Turns the line breaks of Windows and old Macs into plain ones, as browsers do when pasting.
fn with_plain_line_breaks(text: &str) -> String {
	text.replace("\r\n", "\n").replace('\r', "\n")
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

	#[cfg(not(target_os = "macos"))]
	#[test]
	fn delete_and_insert_cut_and_copy_only_the_selected_text_of_a_text_field() {
		let sent = |name: &str, modifiers: ModifierKeys, selection: Option<&str>, focused: bool| {
			let pressed = Translated::Key {
				name: Some(name.into()),
				down: true,
				repeat: false,
				modifiers,
			};
			let frame = FrameState {
				text_field_focused: focused,
				text_field_selection: selection.map(str::to_string),
				..Default::default()
			};
			let (mut events, mut selection_read) = (Vec::new(), None);
			handle_other_shortcuts(&pressed, &frame, &mut events, &mut selection_read);
			(events, selection_read.map(|read| (read.cut, read.fallback)))
		};
		let read = |cut: bool| Some((cut, Some("Lake".to_string())));
		let nothing = (Vec::new(), None);
		assert_eq!(sent("Delete", ModifierKeys::SHIFT, Some("Lake"), true), (vec![Event::Cut], read(true)));
		assert_eq!(sent("Insert", ModifierKeys::CONTROL, Some("Lake"), true), (vec![Event::Copy], read(false)));
		assert_eq!(sent("Delete", ModifierKeys::SHIFT, None, true), nothing, "with nothing selected");
		assert_eq!(sent("Delete", ModifierKeys::SHIFT, None, false), nothing, "the selected layers are left alone");
		assert_eq!(sent("Delete", ModifierKeys::empty(), Some("Lake"), true), nothing);

		// What egui cuts wins over what was selected as of the last frame
		let mut editor = Editor {
			selection_read: Some(SelectionRead {
				cut: true,
				or_layers: false,
				fallback: Some("Lake".into()),
			}),
			..Default::default()
		};
		answer_selection_read(&mut editor, &[OutputCommand::CopyText("Lakes".into())]);
		assert_eq!(
			editor.commands,
			[EditorCommand::ReadSelection {
				content: Some("Lakes".into()),
				cut: true
			}
			.into()]
		);
	}

	#[test]
	fn pasted_text_has_no_carriage_returns() {
		assert_eq!(with_plain_line_breaks("one\r\ntwo\rthree\nfour\r\n\r\n"), "one\ntwo\nthree\nfour\n\n");
	}
}
