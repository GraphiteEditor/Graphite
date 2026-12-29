use crate::components::editor::{self, Cx};
use crate::components::widgets::inputs::field_input::{self, text_editing};
use crate::theme::FONT;
use egui::os::OperatingSystem;
use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::text_edit::TextEditState;
use egui::{Color32, Event, EventFilter, Frame, Id, ImeEvent, Key, Modifiers, Rect, SurrenderFocusOn, TextBuffer, TextEdit, Ui, UiBuilder, vec2};
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use graphite_editor::messages::tool::common_functionality::text_editing::CaretKey;
use graphite_wasm_wrapper::EditorCommand;
use std::collections::VecDeque;
use std::ops::Range;

#[derive(Clone, Default)]
struct TextInputState {
	generation: u64,
	text: String,
	/// Keyboard events that egui's widget is yet to be given.
	waiting: VecDeque<Event>,
	/// Whether the editor is yet to say where a key moved the caret to, which what's typed after it waits for.
	awaits_caret: bool,
	/// Set while the widget's selection is text being composed with an input method, which it keeps selected.
	/// These are the characters in it that are being converted, or where the caret is if none are.
	composing: Option<Range<usize>>,
	/// Whether the editor was last told that the text has the focus.
	unfocused: bool,
}

/// What the editor is told of the text, with positions counted in UTF-16 code units.
#[derive(PartialEq)]
struct Contents {
	text: String,
	selection: [u32; 2],
	composition: Option<[u32; 2]>,
}

/// Takes what's typed into the text being edited on the canvas, which the editor draws and handles the pointer for.
pub(super) fn show_text_input(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let id = id.with("text-tool-input");
	let edit_id = id.with("edit");
	let Some(field) = &mut cx.stores.document.canvas_text_field else { return };

	let mut state: TextInputState = ui.data(|data| data.get_temp(id)).unwrap_or_default();
	let begins = state.generation != field.generation;
	if begins {
		state = TextInputState {
			generation: field.generation,
			text: field.text.clone(),
			..Default::default()
		};
		// Without this, undoing would go back to the text that was edited before
		TextEdit::store_state(ui.ctx(), edit_id, TextEditState::default());
		ui.memory_mut(|memory| memory.request_focus(edit_id));
	}
	if let Some(selection) = field.selection.take() {
		let [anchor, focus] = selection.map(|position| CCursor::new(character_index(&state.text, position)));
		let mut edit_state = TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
		edit_state.cursor.set_char_range(Some(CCursorRange::two(anchor, focus)));
		edit_state.store(ui.ctx(), edit_id);
		state.awaits_caret = false;
		state.composing = None;
	}
	let caret = field.caret;

	let behind_dialog = cx.stores.dialog.visible;
	let menu_open = editor::last_frame(ui.ctx(), |last| last.open_floating_menus > 0);
	if !behind_dialog {
		take_focus(ui, edit_id);
	}
	let focused = ui.memory(|memory| memory.has_focus(edit_id));
	if focused {
		field_input::consume_tab(ui);
	}
	let events = ui.input(|input| input.events.clone());
	if focused {
		// The Enter that began the editing may only get here now, and isn't meant for the text
		let mut typed = events.iter().filter(|event| is_keyboard_event(event)).peekable();
		typed.next_if(|event| begins && matches!(event, Event::Key { key: Key::Enter, .. }));
		state.waiting.extend(typed.cloned());
	}

	let is_mac = ui.ctx().os() == OperatingSystem::Mac;
	loop {
		// Up to what only the editor can do, such as moving the caret, since the lines wrap as they do in the artwork
		let mut edits = Vec::new();
		let mut step = None;
		while !state.awaits_caret
			&& step.is_none()
			&& let Some(event) = state.waiting.pop_front()
		{
			step = keyboard_step(&event, is_mac);
			if step.is_none() {
				edits.push(event);
			}
		}

		let before = contents(ui, edit_id, &state);
		if let Some(composing) = edits.iter().rev().find_map(composes) {
			state.composing = composing;
		}
		// What waited still belongs to this text, even if something else has taken the focus meanwhile
		let focused_elsewhere = ui.memory(|memory| memory.focused()).filter(|focused| *focused != edit_id && !edits.is_empty());
		if focused_elsewhere.is_some() {
			ui.memory_mut(|memory| memory.request_focus(edit_id));
		}
		ui.input_mut(|input| input.events = edits);
		// A press on the canvas is on this text, and losing the focus to it would also change the selection
		let surrender_focus_on = ui.options(|options| options.input_options.surrender_focus_on);
		if !behind_dialog {
			ui.options_mut(|options| options.input_options.surrender_focus_on = SurrenderFocusOn::Never);
		}
		edit_text(ui, id, edit_id, &mut state.text);
		ui.options_mut(|options| options.input_options.surrender_focus_on = surrender_focus_on);
		if let Some(focused) = focused_elsewhere {
			ui.memory_mut(|memory| memory.request_focus(focused));
		} else if !behind_dialog {
			// egui moves the focus on by a Tab in the widget's first moments
			take_focus(ui, edit_id);
		}

		text_editing::keep_caret_moves_out_of_undo(ui, edit_id, &state.text);

		let after = contents(ui, edit_id, &state);
		let has_caret = after.selection[0] == after.selection[1];
		if after != before {
			cx.send(EditorCommand::EditCanvasText {
				text: after.text,
				anchor: after.selection[0],
				focus: after.selection[1],
				composition: after.composition.map(Vec::from),
			});
		}

		let (key, modifiers) = match step {
			Some(KeyboardStep::Move(key, modifiers)) => (key, modifiers),
			// From the start of a line, this deletes the character before it
			Some(KeyboardStep::DeleteToLineStart(backspace)) => {
				state.waiting.push_front(backspace);
				if !has_caret {
					continue;
				}
				(CaretKey::Home, ModifierKeys::SHIFT)
			}
			// A menu or dialog that's open has these keys instead
			Some(KeyboardStep::Press(..)) if menu_open || behind_dialog => continue,
			Some(KeyboardStep::Press(name, modifiers)) => {
				let (name, modifiers, key_repeat, time) = (name.to_string(), modifiers.bits(), false, None);
				cx.send(EditorCommand::OnKeyDown {
					name: name.clone(),
					modifiers,
					key_repeat,
					time,
				});
				cx.send(EditorCommand::OnKeyUp { name, modifiers, key_repeat, time });
				continue;
			}
			None => break,
		};
		cx.send(EditorCommand::MoveCanvasTextCaret { key, modifiers: modifiers.bits() });
		state.awaits_caret = true;
		break;
	}
	ui.input_mut(|input| input.events = events);

	let has_focus = ui.memory(|memory| memory.has_focus(edit_id));
	let unfocused = !has_focus || !ui.input(|input| input.focused);
	if unfocused != state.unfocused {
		state.unfocused = unfocused;
		cx.send(EditorCommand::FocusCanvasText { focused: !unfocused });
	}

	if !unfocused && let Some((position, height)) = caret {
		let cursor_rect = Rect::from_min_size(ui.max_rect().min + vec2(position[0] as f32, position[1] as f32), vec2(0., height as f32));
		ui.output_mut(|output| {
			output.ime = Some(egui::output::IMEOutput {
				purpose: egui::IMEPurpose::Normal,
				rect: cursor_rect,
				cursor_rect,
				should_interrupt_composition: false,
			});
		});
	}

	let selection = selection(ui, edit_id).filter(|_| has_focus);
	field_input::report_selection(ui.ctx(), selection, &state.text);
	editor::frame(ui.ctx(), |frame| {
		frame.edits_canvas_text = true;
		frame.canvas_text_waits = state.awaits_caret;
		frame.text_field_focused |= has_focus;
	});
	ui.data_mut(|data| data.insert_temp(id, state));
}

/// Takes the focus unless something else has it.
fn take_focus(ui: &Ui, edit_id: Id) {
	ui.memory_mut(|memory| {
		if memory.focused().is_none() {
			memory.request_focus(edit_id);
		}
	});
}

fn selection(ui: &Ui, edit_id: Id) -> Option<CCursorRange> {
	TextEdit::load_state(ui.ctx(), edit_id)?.cursor.char_range()
}

fn contents(ui: &Ui, edit_id: Id, state: &TextInputState) -> Contents {
	let range = selection(ui, edit_id).unwrap_or_default();
	let selection = [range.secondary, range.primary].map(|cursor| utf16_position(&state.text, cursor.index.0));

	let composing = state.composing.as_ref().filter(|_| selection[0] != selection[1]);
	let converting = composing.map(|converting| [converting.start, converting.end].map(|index| utf16_position(&state.text, range.secondary.index.0 + index)));
	Contents {
		text: state.text.clone(),
		selection: converting.unwrap_or(selection),
		composition: composing.map(|_| selection),
	}
}

/// Lets egui's text editing widget apply what is typed, pasted, deleted, and undone.
fn edit_text(ui: &mut Ui, id: Id, edit_id: Id, text: &mut String) {
	// The widget only needs a character for each of the text's, since it's never seen and the editor moves the caret
	let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _wrap_width: f32| {
		let stand_in = text.as_str().chars().map(|character| if character == '\n' { '\n' } else { 'x' }).collect();
		let job = LayoutJob::simple(stand_in, FONT, Color32::BLACK, f32::INFINITY);
		ui.fonts_mut(|fonts| fonts.layout_job(job))
	};

	// Nothing is within its clip, which leaves the pointer to the canvas
	let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(id));
	edit_ui.set_clip_rect(Rect::NOTHING);
	TextEdit::multiline(text)
		.id(edit_id)
		.frame(Frame::NONE)
		.desired_rows(1)
		.layouter(&mut layouter)
		.event_filter(EventFilter {
			horizontal_arrows: true,
			vertical_arrows: true,
			tab: true,
			escape: false,
		})
		.show(&mut edit_ui);
}

fn utf16_position(text: &str, character_index: usize) -> u32 {
	text.chars().take(character_index).map(|character| character.len_utf16() as u32).sum()
}

/// The index of the character at a position counted in UTF-16 code units, or of the one that it's within.
fn character_index(text: &str, position: u32) -> usize {
	let mut passed = 0;
	let is_passed = |character: &char| {
		passed += character.len_utf16() as u32;
		passed <= position
	};
	text.chars().take_while(is_passed).count()
}

fn is_keyboard_event(event: &Event) -> bool {
	matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Copy | Event::Ime(_))
}

/// What an event leaves being converted in text being composed with an input method, if it's about that.
fn composes(event: &Event) -> Option<Option<Range<usize>>> {
	match event {
		Event::Ime(ImeEvent::Preedit { text, active_range_chars }) => {
			let end = text.chars().count();
			Some((end > 0).then(|| active_range_chars.clone().unwrap_or(end..end)))
		}
		Event::Ime(ImeEvent::Commit(_)) => Some(None),
		_ => None,
	}
}

/// What a key does that's up to the editor, which has to come after what was typed before it.
enum KeyboardStep {
	/// Presses a key that finishes the editing, unless it has something else to end first, like panning.
	Press(&'static str, ModifierKeys),
	Move(CaretKey, ModifierKeys),
	/// Deletes to the start of the line, by the event for a Backspace once that's selected.
	DeleteToLineStart(Event),
}

/// The step that an event is, if it's one for the editor, where macOS has its own caret keys for letters pressed with Control.
fn keyboard_step(event: &Event, is_mac: bool) -> Option<KeyboardStep> {
	let Event::Key { key, pressed: true, modifiers, .. } = event else { return None };

	let mut modifier_keys = ModifierKeys::empty();
	modifier_keys.set(ModifierKeys::SHIFT, modifiers.shift);
	modifier_keys.set(ModifierKeys::ALT, modifiers.alt);
	modifier_keys.set(ModifierKeys::CONTROL, modifiers.ctrl);
	modifier_keys.set(ModifierKeys::META_OR_COMMAND, modifiers.mac_cmd);

	let caret_key = match key {
		Key::Escape => return Some(KeyboardStep::Press("Escape", modifier_keys)),
		Key::Enter if modifiers.command => return Some(KeyboardStep::Press("Enter", modifier_keys)),
		Key::ArrowLeft => CaretKey::Left,
		Key::ArrowRight => CaretKey::Right,
		Key::ArrowUp => CaretKey::Up,
		Key::ArrowDown => CaretKey::Down,
		Key::Home => CaretKey::Home,
		Key::End => CaretKey::End,
		Key::Backspace if is_mac && modifiers.mac_cmd => {
			let mut backspace = event.clone();
			if let Event::Key { modifiers, .. } = &mut backspace {
				*modifiers = Modifiers::NONE;
			}
			return Some(KeyboardStep::DeleteToLineStart(backspace));
		}
		_ if !is_mac || !modifiers.ctrl || modifiers.shift => return None,
		Key::B => return Some(KeyboardStep::Move(CaretKey::Left, ModifierKeys::empty())),
		Key::F => return Some(KeyboardStep::Move(CaretKey::Right, ModifierKeys::empty())),
		Key::P => return Some(KeyboardStep::Move(CaretKey::Up, ModifierKeys::empty())),
		Key::N => return Some(KeyboardStep::Move(CaretKey::Down, ModifierKeys::empty())),
		Key::A => return Some(KeyboardStep::Move(CaretKey::Home, ModifierKeys::empty())),
		Key::E => return Some(KeyboardStep::Move(CaretKey::End, ModifierKeys::empty())),
		_ => return None,
	};
	Some(KeyboardStep::Move(caret_key, modifier_keys))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use crate::theme;
	use egui::{Context, pos2};
	use graphite_editor::messages::frontend::FrontendMessage;
	use graphite_editor::messages::prelude::Message;

	const VIEWPORT: Rect = Rect::from_min_max(pos2(40., 30.), pos2(840., 630.));

	fn key_with(key: Key, modifiers: Modifiers) -> Event {
		Event::Key {
			key,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers,
		}
	}

	fn key(key: Key) -> Event {
		key_with(key, Modifiers::NONE)
	}

	fn typed(text: &str) -> Event {
		Event::Text(text.into())
	}

	fn composing(text: &str) -> Event {
		let active_range_chars = None;
		Event::Ime(ImeEvent::Preedit {
			text: text.into(),
			active_range_chars,
		})
	}

	fn edit(text: &str, anchor: u32, focus: u32, composition: Option<[u32; 2]>) -> Message {
		EditorCommand::EditCanvasText {
			text: text.into(),
			anchor,
			focus,
			composition: composition.map(Vec::from),
		}
		.into()
	}

	fn move_caret(key: CaretKey, modifiers: ModifierKeys) -> Message {
		EditorCommand::MoveCanvasTextCaret { key, modifiers: modifiers.bits() }.into()
	}

	struct Editing {
		ctx: Context,
		stores: Stores,
		/// Where input methods open their window.
		ime_rect: Option<Rect>,
	}

	impl Editing {
		/// Begins editing with all of the text selected.
		fn new(text: &str) -> Self {
			let ctx = Context::default();
			ctx.set_fonts(theme::font_definitions());
			theme::register(&ctx);
			ctx.options_mut(|options| options.input_options.surrender_focus_on = SurrenderFocusOn::Presses);

			let mut editing = Self {
				ctx,
				stores: Stores::default(),
				ime_rect: None,
			};
			editing.hear(FrontendMessage::DisplayCanvasTextField { text: text.into() });
			editing.select(0, utf16_position(text, usize::MAX));
			assert!(editing.pass(Vec::new()).is_empty(), "the editor knows what it sent");
			editing
		}

		fn hear(&mut self, message: FrontendMessage) {
			assert!(self.stores.document.apply(message).is_none());
		}

		/// Answers as the editor does once it has moved the caret.
		fn select(&mut self, anchor: u32, focus: u32) {
			self.hear(FrontendMessage::UpdateCanvasTextFieldSelection { anchor, focus });
		}

		/// Returns what the editor is told.
		fn pass(&mut self, events: Vec<Event>) -> Vec<Message> {
			let mut commands = Vec::new();
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = self.ctx.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut self.stores,
					commands: &mut commands,
				};
				show_text_input(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), &mut cx, Id::unique("document"));
			});
			output.textures_delta.clear();
			self.ime_rect = output.platform_output.ime.map(|ime| ime.cursor_rect);
			commands
		}
	}

	#[test]
	fn typing_replaces_the_selected_text() {
		let mut editing = Editing::new("Lake");
		assert_eq!(editing.pass(vec![typed("©")]), [edit("©", 1, 1, None)]);

		let mut editing = Editing::new("Lake");
		assert_eq!(editing.pass(vec![Event::Ime(ImeEvent::Commit("©".into()))]), [edit("©", 1, 1, None)]);
	}

	#[test]
	fn what_is_typed_after_a_caret_key_waits_for_where_the_caret_went() {
		let mut editing = Editing::new("Lake");
		let told = editing.pass(vec![key(Key::End), typed("s"), key(Key::ArrowLeft), typed("!")]);
		assert_eq!(told, [move_caret(CaretKey::End, ModifierKeys::empty())]);
		assert!(editing.pass(vec![typed("?")]).is_empty(), "still waiting");

		editing.select(4, 4);
		assert_eq!(editing.pass(Vec::new()), [edit("Lakes", 5, 5, None), move_caret(CaretKey::Left, ModifierKeys::empty())]);
		editing.select(4, 4);
		assert_eq!(editing.pass(Vec::new()), [edit("Lake!?s", 6, 6, None)]);
	}

	#[test]
	fn selections_are_counted_in_utf16_code_units() {
		let mut editing = Editing::new("a😀b");
		editing.select(3, 1);
		assert_eq!(editing.pass(vec![typed("é")]), [edit("aéb", 2, 2, None)]);
		assert_eq!(editing.pass(vec![typed("😀")]), [edit("aé😀b", 4, 4, None)]);
	}

	#[test]
	fn text_being_composed_is_told_apart_from_a_selection() {
		let mut editing = Editing::new("Lake ");
		editing.select(5, 5);
		assert_eq!(editing.pass(vec![composing("h")]), [edit("Lake h", 6, 6, Some([5, 6]))]);
		assert_eq!(editing.pass(vec![composing("hut")]), [edit("Lake hut", 8, 8, Some([5, 8]))]);
		let converting = Event::Ime(ImeEvent::Preedit {
			text: "😀hut".into(),
			active_range_chars: Some(1..3),
		});
		assert_eq!(editing.pass(vec![converting]), [edit("Lake 😀hut", 7, 9, Some([5, 10]))]);
		assert_eq!(editing.pass(vec![Event::Ime(ImeEvent::Commit("Hut".into()))]), [edit("Lake Hut", 8, 8, None)]);
	}

	#[test]
	fn input_methods_open_at_the_caret_on_the_canvas() {
		let mut editing = Editing::new("Lake");
		assert_eq!(editing.ime_rect, None);
		editing.hear(FrontendMessage::UpdateCanvasTextFieldPosition { position: [100., 50.], height: 24. });
		editing.pass(Vec::new());
		assert_eq!(editing.ime_rect, Some(Rect::from_min_size(pos2(140., 80.), vec2(0., 24.))));
	}

	#[test]
	fn command_backspace_deletes_what_the_editor_selects_to_the_start_of_the_line() {
		let command_backspace = || key_with(Key::Backspace, Modifiers::MAC_CMD | Modifiers::COMMAND);
		for (start, left, caret) in [(5, "Lake ", 5), (8, "Lake Hu", 7)] {
			let mut editing = Editing::new("Lake Hut");
			editing.ctx.set_os(OperatingSystem::Mac);
			editing.select(8, 8);
			assert_eq!(editing.pass(vec![command_backspace()]), [move_caret(CaretKey::Home, ModifierKeys::SHIFT)]);
			editing.select(8, start);
			assert_eq!(editing.pass(Vec::new()), [edit(left, caret, caret, None)]);
		}

		let mut editing = Editing::new("Lake Hut");
		editing.ctx.set_os(OperatingSystem::Mac);
		assert_eq!(editing.pass(vec![command_backspace()]), [edit("", 0, 0, None)], "just the selection");
	}

	#[test]
	fn undoing_does_not_go_back_to_the_text_edited_before() {
		let undo = || key_with(Key::Z, Modifiers::CTRL | Modifiers::COMMAND);
		let mut editing = Editing::new("Lake");
		assert_eq!(editing.pass(vec![typed("Cabin")]), [edit("Cabin", 5, 5, None)]);
		editing.hear(FrontendMessage::DisplayRemoveCanvasTextField);
		assert!(editing.pass(Vec::new()).is_empty());

		editing.hear(FrontendMessage::DisplayCanvasTextField { text: "Hut".into() });
		editing.select(0, 3);
		assert!(editing.pass(Vec::new()).is_empty());
		assert!(editing.pass(vec![undo()]).is_empty());
	}

	#[test]
	fn finishing_comes_after_what_was_typed_before_it() {
		let press = |name: &str, modifiers: ModifierKeys| {
			let (modifiers, key_repeat, time) = (modifiers.bits(), false, None);
			let down = EditorCommand::OnKeyDown {
				name: name.into(),
				modifiers,
				key_repeat,
				time,
			};
			let up = EditorCommand::OnKeyUp {
				name: name.into(),
				modifiers,
				key_repeat,
				time,
			};
			[down.into(), up.into()]
		};
		let mut editing = Editing::new("Lake");
		let [down, up] = press("Escape", ModifierKeys::empty());
		assert_eq!(editing.pass(vec![typed("Hut"), key(Key::Escape)]), [edit("Hut", 3, 3, None), down, up]);

		let mut editing = Editing::new("Lake");
		let control_enter = key_with(Key::Enter, Modifiers::CTRL | Modifiers::COMMAND);
		assert_eq!(editing.pass(vec![key(Key::End), typed("s"), control_enter]), [move_caret(CaretKey::End, ModifierKeys::empty())]);
		assert!(editor::frame(&editing.ctx, |frame| frame.canvas_text_waits), "presses wait along with it");
		editing.select(4, 4);
		let [down, up] = press("Enter", ModifierKeys::CONTROL);
		assert_eq!(editing.pass(Vec::new()), [edit("Lakes", 5, 5, None), down, up]);
	}

	#[test]
	fn undoing_skips_moves_of_the_caret() {
		let mut editing = Editing::new("Lake");
		assert_eq!(editing.pass(vec![typed("Cabin")]), [edit("Cabin", 5, 5, None)]);
		// Long enough for what was typed to become an undo step
		for _ in 0..100 {
			assert!(editing.pass(Vec::new()).is_empty());
		}

		editing.select(0, 0);
		assert!(editing.pass(Vec::new()).is_empty());
		let undo = key_with(Key::Z, Modifiers::CTRL | Modifiers::COMMAND);
		assert_eq!(editing.pass(vec![undo]), [edit("Lake", 0, 4, None)]);
	}

	#[test]
	fn the_enter_that_begins_editing_is_not_typed() {
		let mut editing = Editing::new("Lake");
		editing.hear(FrontendMessage::DisplayCanvasTextField { text: "Hut".into() });
		editing.select(0, 3);
		assert_eq!(editing.pass(vec![key(Key::Enter), typed("s")]), [edit("s", 1, 1, None)]);
	}

	#[test]
	fn what_waited_is_typed_even_once_something_else_has_the_focus() {
		let mut editing = Editing::new("Lake");
		assert_eq!(editing.pass(vec![key(Key::End), typed("s")]), [move_caret(CaretKey::End, ModifierKeys::empty())]);

		let elsewhere = Id::unique("elsewhere");
		editing.ctx.memory_mut(|memory| memory.request_focus(elsewhere));
		editing.select(4, 4);
		assert!(editing.pass(Vec::new()).contains(&edit("Lakes", 5, 5, None)));
	}

	#[test]
	fn tab_leaves_the_text_alone() {
		let mut editing = Editing::new("Lake");
		assert!(editing.pass(vec![key(Key::Tab)]).is_empty());
		assert!(editing.pass(vec![key_with(Key::Tab, Modifiers::SHIFT)]).is_empty());
	}

	#[test]
	fn a_press_on_the_canvas_leaves_the_text_with_the_focus() {
		let mut editing = Editing::new("Lake");
		let button = |pressed| Event::PointerButton {
			pos: VIEWPORT.center(),
			button: egui::PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		};
		assert_eq!(editing.pass(vec![button(true)]), []);
		editing.select(4, 4);
		assert_eq!(editing.pass(vec![button(false), typed("s")]), [edit("Lakes", 5, 5, None)]);
	}
}
