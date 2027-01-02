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
			let (selection, focused, on_canvas, waits) = editor::frame(ctx, |frame| {
				(frame.text_field_selection.clone(), frame.text_field_focused, frame.edits_canvas_text, frame.canvas_text_waits)
			});
			// Keys that the text on the canvas is yet to get to may still change its selection
			if focused && on_canvas {
				events.push(if cut { Event::Cut } else { Event::Copy });
				editor.selection_read = Some(SelectionRead {
					cut,
					or_layers: false,
					fallback: selection.filter(|_| !waits),
				});
				return None;
			}
			let Some(content) = selection else {
				// A dialog covers the layers, so the shortcut isn't meant for them
				let or_layers = !focused && !editor.stores.dialog.visible;
				if !focused && ctx.plugin::<LabelSelectionState>().lock().has_selection() {
					events.push(Event::Copy);
					editor.selection_read = Some(SelectionRead { cut, or_layers, fallback: None });
				} else {
					let content = nothing_selected(or_layers);
					editor.commands.push(EditorCommand::ReadSelection { content, cut }.into());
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
	let fallback = frame.text_field_selection.clone().filter(|_| !frame.canvas_text_waits);
	if fallback.is_none() && !frame.edits_canvas_text {
		return;
	}

	// The keys just before this one may still change the selection, so the text comes from egui once it has handled them
	events.push(if cut { Event::Cut } else { Event::Copy });
	*selection_read = Some(SelectionRead { cut, or_layers: false, fallback });
}

pub(crate) fn answer_selection_read(ctx: &Context, editor: &mut Editor, commands: &[OutputCommand]) {
	let content = commands.iter().find_map(|command| match command {
		OutputCommand::CopyText(text) => Some(text.clone()),
		_ => None,
	});
	// The text being edited on the canvas may be yet to get to it
	if content.is_none() && editor::frame(ctx, |frame| frame.canvas_text_waits) {
		return;
	}
	let Some(SelectionRead { cut, or_layers, fallback }) = editor.selection_read.take() else { return };
	let content = content.or(fallback).or_else(|| nothing_selected(or_layers));
	editor.commands.push(EditorCommand::ReadSelection { content, cut }.into());
}

/// Turns the line breaks of Windows and old Macs into plain ones, as browsers do when pasting.
fn with_plain_line_breaks(text: &str) -> String {
	text.replace("\r\n", "\n").replace('\r', "\n")
}

/// The answer without any selected text. The editor holds input until it's given one, so it's told even that there's nothing to copy, as an empty string.
fn nothing_selected(or_layers: bool) -> Option<String> {
	if or_layers { None } else { Some(String::new()) }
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
		assert_eq!(copied(None, true, true), read(Some("")), "nothing is selected in the text field");
		assert_eq!(copied(None, true, false), read(Some("")), "nothing is selected in a text field outside a dialog");
		assert_eq!(copied(None, false, true), read(Some("")), "the layers are behind the dialog");
		assert_eq!(copied(None, false, false), read(None), "the layers are copied without a dialog");
	}

	#[test]
	fn copying_waits_for_the_keys_before_it_that_move_the_caret() {
		let ctx = Context::default();
		let wait = |waits: bool| {
			editor::frame(&ctx, |frame| {
				frame.text_field_selection = Some("Lake".into());
				frame.text_field_focused = true;
				frame.edits_canvas_text = true;
				frame.canvas_text_waits = waits;
			})
		};
		let mut editor = Editor::default();
		let mut events = Vec::new();

		wait(true);
		handle_message(FrontendMessage::TriggerSelectionRead { cut: true }, &ctx, &mut editor, &mut events);
		assert_eq!(events, [Event::Cut]);
		answer_selection_read(&ctx, &mut editor, &[]);
		assert!(editor.commands.is_empty());

		wait(false);
		answer_selection_read(&ctx, &mut editor, &[OutputCommand::CopyText("L".into())]);
		let read = EditorCommand::ReadSelection { content: Some("L".into()), cut: true };
		assert_eq!(editor.commands, [read.into()]);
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
		answer_selection_read(&Context::default(), &mut editor, &[OutputCommand::CopyText("Lakes".into())]);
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

	#[test]
	fn a_label_with_nothing_to_copy_is_still_answered_for() {
		for (or_layers, content) in [(true, None), (false, Some(String::new()))] {
			let mut editor = Editor::default();
			editor.selection_read = Some(SelectionRead { cut: true, or_layers, fallback: None });
			answer_selection_read(&Context::default(), &mut editor, &[]);
			assert_eq!(editor.commands, [EditorCommand::ReadSelection { content, cut: true }.into()]);
		}
	}
}
