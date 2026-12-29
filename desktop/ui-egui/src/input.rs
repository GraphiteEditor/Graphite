use crate::managers::file_drop::IncomingDrag;
use crate::utility_functions::keyboard_entry::{localized_scan_code, modifier_keys};
use egui::{Event, ImeEvent, InputState, Key as EguiKey, Modifiers as EguiModifiers, MouseWheelUnit, PointerButton, Pos2, pos2, vec2};
use graphite_desktop_ui_types::{
	DragAction, InputEvent, InputEventKind, KeyAction, Modifiers, MouseButton, PINCH_ZOOM_SPEED, Pen, PointerAction, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, TOUCHPAD_SCROLL_SPEED,
};
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;
use std::ops::Range;
use winit::event::Ime;
use winit::keyboard::{Key, KeyLocation, NamedKey, PhysicalKey};

#[derive(Default)]
pub(crate) struct InputTranslator {
	pub(crate) events: Vec<Event>,
	/// The host's click count for each of the presses and releases in the events.
	pub(crate) click_counts: Vec<u32>,
	pub(crate) incoming_drag: Option<IncomingDrag>,
	pub(crate) window_unfocused: bool,
	/// The pen that made the latest pointer event, if it was one.
	pub(crate) pen: Option<Pen>,
	modifiers: EguiModifiers,
	pointer: Option<Pos2>,
	buttons: MouseKeys,
	/// The modifier keys held down, with each of a left and right pair on its own.
	held_modifier_keys: Vec<(PhysicalKey, ModifierKeys)>,
	/// Held keys being used to compose text, including Windows Alt codes.
	ime_keys: Vec<PhysicalKey>,
}

pub(crate) enum Translated {
	PointerMoved {
		position: Pos2,
		buttons: MouseKeys,
		modifiers: ModifierKeys,
		observe_only: bool,
	},
	PointerPressed {
		position: Pos2,
		button: MouseButton,
		buttons: MouseKeys,
		modifiers: ModifierKeys,
		observe_only: bool,
	},
	PointerReleased {
		position: Pos2,
		button: MouseButton,
		buttons: MouseKeys,
		count: u32,
		modifiers: ModifierKeys,
		observe_only: bool,
	},
	PointerLeft,
	Scrolled {
		position: Pos2,
		x: f64,
		y: f64,
		/// Whether this is the momentum of a scroll after the fingers lifted.
		coasting: bool,
		buttons: MouseKeys,
		modifiers: ModifierKeys,
	},
	/// A scroll or pinch over the canvas that the editor was told of directly.
	CanvasScrolled,
	Key {
		name: Option<String>,
		down: bool,
		repeat: bool,
		modifiers: ModifierKeys,
	},
}

impl InputTranslator {
	pub(crate) fn translate(&mut self, input: InputEvent, scale: f32) -> Option<Translated> {
		let InputEvent { kind, modifiers } = input;
		let observe_only = modifiers.num_lock;
		let keys = modifier_keys(&modifiers);
		let new_modifiers = egui_modifiers(&modifiers);

		// Windows doesn't always report the release of both keys of a pair. Keys held as the window gains focus come ahead of their modifiers.
		if !matches!(kind, InputEventKind::HeldKey { .. }) {
			self.held_modifier_keys.retain(|(_, modifier)| keys.contains(*modifier));
		}

		if new_modifiers != self.modifiers {
			self.modifiers = new_modifiers;
			self.events.push(Event::ModifiersChanged(new_modifiers));
		}

		match kind {
			InputEventKind::ModifiersChanged => None,
			InputEventKind::Pointer { position, action, pen } => {
				self.pen = pen;
				let position = position.map(|position| pos2(position.x as f32 / scale, position.y as f32 / scale));
				if let Some(position) = position {
					self.pointer = Some(position);
				}
				let at = position.or(self.pointer).unwrap_or(Pos2::ZERO);
				match action {
					PointerAction::Move | PointerAction::Enter => {
						self.events.push(Event::PointerMoved(at));
						Some(Translated::PointerMoved {
							position: at,
							buttons: self.buttons,
							modifiers: keys,
							observe_only,
						})
					}
					PointerAction::Exit => {
						self.pointer = None;
						self.events.push(Event::PointerGone);
						Some(Translated::PointerLeft)
					}
					PointerAction::Press { button, count } => {
						self.buttons.insert(mouse_key(button));
						if let Some(button) = egui_button(button) {
							self.events.push(Event::PointerButton {
								pos: at,
								button,
								pressed: true,
								modifiers: egui_button_modifiers(&modifiers),
							});
							self.click_counts.push(count);
						}
						Some(Translated::PointerPressed {
							position: at,
							button,
							buttons: self.buttons,
							modifiers: keys,
							observe_only,
						})
					}
					PointerAction::Release { button, count } => {
						self.buttons.remove(mouse_key(button));
						if let Some(button) = egui_button(button) {
							self.events.push(Event::PointerButton {
								pos: at,
								button,
								pressed: false,
								modifiers: egui_button_modifiers(&modifiers),
							});
							self.click_counts.push(count);
						}
						Some(Translated::PointerReleased {
							position: at,
							button,
							buttons: self.buttons,
							count,
							modifiers: keys,
							observe_only,
						})
					}
					PointerAction::ScrollLines { x, y } => {
						let (x, y) = self.wheel(x * SCROLL_LINE_WIDTH, y * SCROLL_LINE_HEIGHT, new_modifiers);
						Some(Translated::Scrolled {
							position: at,
							x: -x,
							y: -y,
							coasting: false,
							buttons: self.buttons,
							modifiers: keys,
						})
					}
					PointerAction::ScrollPixels { x, y, coasting } => {
						let speed = TOUCHPAD_SCROLL_SPEED / f64::from(scale);
						let (x, y) = self.wheel(x * speed, y * speed, new_modifiers);
						Some(Translated::Scrolled {
							position: at,
							x: -x,
							y: -y,
							coasting,
							buttons: self.buttons,
							modifiers: keys,
						})
					}
					PointerAction::ScrollCanvas => Some(Translated::CanvasScrolled),
					PointerAction::Zoom(delta) => {
						if !delta.is_normal() {
							return None;
						}
						self.events.push(Event::Zoom((delta as f32).exp()));
						Some(Translated::Scrolled {
							position: at,
							x: 0.,
							y: -delta * PINCH_ZOOM_SPEED,
							coasting: false,
							buttons: self.buttons,
							modifiers: keys | ModifierKeys::CONTROL,
						})
					}
				}
			}
			InputEventKind::Key {
				key,
				key_without_modifiers,
				physical_key,
				location,
				text,
				action,
			} => {
				let down = action != KeyAction::Release;

				// Windows reports the individual digits of an Alt code even though it sends the character on releasing Alt.
				// Like keys taken by an input method, they mustn't also act as shortcuts or move the caret.
				let alt_code_digit = cfg!(target_os = "windows") && keys == ModifierKeys::ALT && is_numpad_digit(physical_key);
				let was_ime_key = self.ime_keys.contains(&physical_key);
				self.ime_keys.retain(|held| *held != physical_key);
				if key == Key::Named(NamedKey::Process) || (down && alt_code_digit) {
					if down {
						self.ime_keys.push(physical_key);
					}
					return None;
				}
				if was_ime_key && !down {
					return None;
				}

				let repeat = action == KeyAction::Repeat;
				// On Windows the key without modifiers ignores Num Lock, so even typing a 7 would also press Home
				let egui_key = if cfg!(target_os = "windows") && location == KeyLocation::Numpad {
					egui_key(&key)
				} else {
					egui_key(&key_without_modifiers).or_else(|| egui_key(&key))
				};
				// This is a shortcut for cutting, but egui would delete the text ahead of that on Linux
				let cuts = cfg!(not(target_os = "macos")) && egui_key == Some(EguiKey::Delete) && new_modifiers == EguiModifiers::SHIFT;
				if let Some(egui_key) = egui_key.filter(|_| !cuts) {
					self.events.push(Event::Key {
						key: egui_key,
						physical_key: None,
						pressed: down,
						repeat,
						modifiers: new_modifiers,
					});
				}
				// Option types characters on macOS, while elsewhere Alt only does as AltGr, which isn't reported as Alt
				let types_text = !modifiers.control && !modifiers.meta && (!modifiers.alt || cfg!(target_os = "macos"));
				if down
					&& types_text
					&& let Some(text) = text
					&& text.chars().all(is_printable)
				{
					self.events.push(Event::Text(text.to_string()));
				}

				let modifier = modifier_of_key(&key);
				self.held_modifier_keys.retain(|(held, _)| *held != physical_key);
				if down {
					self.hold_modifier_key(physical_key, modifier);
				}
				let twin_held = self.held_modifier_keys.iter().any(|(_, held)| *held == modifier);

				Some(Translated::Key {
					name: match physical_key {
						PhysicalKey::Code(code) => Some(localized_scan_code(code, &key)),
						PhysicalKey::Unidentified(_) => None,
					},
					down,
					repeat,
					modifiers: if down || twin_held { keys | modifier } else { keys - modifier },
				})
			}
			InputEventKind::HeldKey { key, physical_key } => {
				self.hold_modifier_key(physical_key, modifier_of_key(&key));
				None
			}
			InputEventKind::Ime(event) => {
				self.events.extend(ime_event(event).map(Event::Ime));
				None
			}
			InputEventKind::WindowFocused(focused) => {
				self.window_unfocused = !focused;
				self.events.push(Event::WindowFocused(focused));
				if !focused {
					// Egui lets go of its modifiers too
					self.modifiers = EguiModifiers::default();
				}
				None
			}
			InputEventKind::Drag(action) => {
				self.incoming_drag = match action {
					DragAction::Over { position, has_files } => Some(IncomingDrag {
						position: pos2(position.x as f32 / scale, position.y as f32 / scale),
						has_files,
					}),
					DragAction::End => None,
				};
				None
			}
		}
	}

	fn hold_modifier_key(&mut self, physical_key: PhysicalKey, modifier: ModifierKeys) {
		let held = (physical_key, modifier);
		if !modifier.is_empty() && !self.held_modifier_keys.contains(&held) {
			self.held_modifier_keys.push(held);
		}
	}

	fn wheel(&mut self, x: f64, y: f64, modifiers: EguiModifiers) -> (f64, f64) {
		self.events.push(Event::MouseWheel {
			unit: MouseWheelUnit::Point,
			delta: vec2(x as f32, y as f32),
			phase: egui::TouchPhase::Move,
			modifiers,
			source: egui::MouseWheelSource::Unknown,
		});
		(x, y)
	}
}

pub(crate) fn window_lost_focus(input: &InputState) -> bool {
	input.events.contains(&Event::WindowFocused(false))
}

fn ime_event(event: Ime) -> Option<ImeEvent> {
	match event {
		Ime::Preedit(text, active_range) => {
			// On Windows, winit has the caret at the start of Korean text while it's being composed
			let misplaced = cfg!(target_os = "windows") && active_range == Some((0, 0));

			let characters = |bytes: Range<usize>| text.get(bytes).map(|text| text.chars().count());
			let active_range_chars = active_range.filter(|_| !misplaced).and_then(|(start, end)| {
				let first = characters(0..start)?;
				Some(first..first + characters(start..end)?)
			});
			Some(ImeEvent::Preedit { text, active_range_chars })
		}
		Ime::Commit(text) => Some(ImeEvent::Commit(text)),
		Ime::Enabled | Ime::Disabled | Ime::DeleteSurrounding { .. } => None,
	}
}

fn is_printable(character: char) -> bool {
	!character.is_control() && !matches!(character, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

fn egui_modifiers(modifiers: &Modifiers) -> EguiModifiers {
	EguiModifiers {
		alt: modifiers.alt,
		ctrl: modifiers.control,
		shift: modifiers.shift,
		mac_cmd: cfg!(target_os = "macos") && modifiers.meta,
		command: if cfg!(target_os = "macos") { modifiers.meta } else { modifiers.control },
	}
}

/// The Windows or Super key is only told along with a button, as Command, because in general egui expects that only on a Mac.
fn egui_button_modifiers(modifiers: &Modifiers) -> EguiModifiers {
	EguiModifiers {
		mac_cmd: modifiers.meta,
		..egui_modifiers(modifiers)
	}
}

fn modifier_of_key(key: &Key) -> ModifierKeys {
	match key {
		Key::Named(NamedKey::Shift) => ModifierKeys::SHIFT,
		Key::Named(NamedKey::Control) => ModifierKeys::CONTROL,
		Key::Named(NamedKey::Alt) => ModifierKeys::ALT,
		Key::Named(NamedKey::Meta) => ModifierKeys::META_OR_COMMAND,
		_ => ModifierKeys::empty(),
	}
}

pub(crate) fn egui_button(button: MouseButton) -> Option<PointerButton> {
	match button {
		MouseButton::Left => Some(PointerButton::Primary),
		MouseButton::Right => Some(PointerButton::Secondary),
		MouseButton::Middle => Some(PointerButton::Middle),
		MouseButton::Unknown => None,
	}
}

pub(crate) fn mouse_key(button: MouseButton) -> MouseKeys {
	match button {
		MouseButton::Left => MouseKeys::LEFT,
		MouseButton::Right => MouseKeys::RIGHT,
		MouseButton::Middle => MouseKeys::MIDDLE,
		MouseButton::Unknown => MouseKeys::empty(),
	}
}

fn is_numpad_digit(key: PhysicalKey) -> bool {
	use winit::keyboard::KeyCode::*;
	matches!(
		key,
		PhysicalKey::Code(Numpad0 | Numpad1 | Numpad2 | Numpad3 | Numpad4 | Numpad5 | Numpad6 | Numpad7 | Numpad8 | Numpad9)
	)
}

fn egui_key(key: &Key) -> Option<EguiKey> {
	match key {
		Key::Named(named) => match named {
			NamedKey::ArrowDown => Some(EguiKey::ArrowDown),
			NamedKey::ArrowLeft => Some(EguiKey::ArrowLeft),
			NamedKey::ArrowRight => Some(EguiKey::ArrowRight),
			NamedKey::ArrowUp => Some(EguiKey::ArrowUp),
			NamedKey::Escape => Some(EguiKey::Escape),
			NamedKey::Tab => Some(EguiKey::Tab),
			NamedKey::Backspace => Some(EguiKey::Backspace),
			NamedKey::Enter => Some(EguiKey::Enter),
			NamedKey::Insert => Some(EguiKey::Insert),
			NamedKey::Delete => Some(EguiKey::Delete),
			NamedKey::Home => Some(EguiKey::Home),
			NamedKey::End => Some(EguiKey::End),
			NamedKey::PageUp => Some(EguiKey::PageUp),
			NamedKey::PageDown => Some(EguiKey::PageDown),
			NamedKey::F1 => Some(EguiKey::F1),
			NamedKey::F2 => Some(EguiKey::F2),
			NamedKey::F3 => Some(EguiKey::F3),
			NamedKey::F4 => Some(EguiKey::F4),
			NamedKey::F5 => Some(EguiKey::F5),
			NamedKey::F6 => Some(EguiKey::F6),
			NamedKey::F7 => Some(EguiKey::F7),
			NamedKey::F8 => Some(EguiKey::F8),
			NamedKey::F9 => Some(EguiKey::F9),
			NamedKey::F10 => Some(EguiKey::F10),
			NamedKey::F11 => Some(EguiKey::F11),
			NamedKey::F12 => Some(EguiKey::F12),
			_ => None,
		},
		Key::Character(text) => EguiKey::from_name(text),
		_ => None,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use winit::keyboard::{KeyCode, ModifiersState};

	fn shift(translator: &mut InputTranslator, code: KeyCode, action: KeyAction, reported: bool) -> ModifierKeys {
		let kind = InputEventKind::Key {
			key: Key::Named(NamedKey::Shift),
			key_without_modifiers: Key::Named(NamedKey::Shift),
			physical_key: PhysicalKey::Code(code),
			location: KeyLocation::Standard,
			text: None,
			action,
		};
		let modifiers = Modifiers {
			shift: reported,
			..Default::default()
		};
		match translator.translate(InputEvent { kind, modifiers }, 1.) {
			Some(Translated::Key { modifiers, .. }) => modifiers,
			_ => panic!("a key event is translated to one"),
		}
	}

	#[test]
	fn egui_gets_each_modifier_change_once_in_either_event_order() {
		for key_first in [true, false] {
			let mut translator = InputTranslator::default();
			for action in [KeyAction::Press, KeyAction::Release] {
				let down = action == KeyAction::Press;
				let modifiers = if down { ModifiersState::SHIFT } else { ModifiersState::empty() };
				if key_first {
					shift(&mut translator, KeyCode::ShiftLeft, action, !down);
				}
				assert!(translator.translate(InputEvent::modifiers_changed(modifiers), 1.).is_none());
				if !key_first {
					shift(&mut translator, KeyCode::ShiftLeft, action, down);
				}
			}
			assert_eq!(translator.events, [Event::ModifiersChanged(EguiModifiers::SHIFT), Event::ModifiersChanged(EguiModifiers::NONE)]);
		}
	}

	#[test]
	fn a_modifier_is_released_with_the_last_of_its_two_keys() {
		let mut translator = InputTranslator::default();
		assert_eq!(shift(&mut translator, KeyCode::ShiftLeft, KeyAction::Press, true), ModifierKeys::SHIFT);
		assert_eq!(shift(&mut translator, KeyCode::ShiftRight, KeyAction::Press, true), ModifierKeys::SHIFT);
		assert_eq!(shift(&mut translator, KeyCode::ShiftLeft, KeyAction::Release, true), ModifierKeys::SHIFT);
		assert_eq!(shift(&mut translator, KeyCode::ShiftRight, KeyAction::Release, true), ModifierKeys::empty());
	}

	#[test]
	fn keys_held_as_the_window_gains_focus_count_toward_the_last_of_the_two() {
		let mut translator = InputTranslator::default();
		for code in [KeyCode::ShiftLeft, KeyCode::ShiftRight] {
			let kind = InputEventKind::HeldKey {
				key: Key::Named(NamedKey::Shift),
				physical_key: PhysicalKey::Code(code),
			};
			let modifiers = Modifiers::default();
			assert!(translator.translate(InputEvent { kind, modifiers }, 1.).is_none());
		}
		assert_eq!(shift(&mut translator, KeyCode::ShiftLeft, KeyAction::Release, true), ModifierKeys::SHIFT);
		assert_eq!(shift(&mut translator, KeyCode::ShiftRight, KeyAction::Release, true), ModifierKeys::empty());
	}

	#[test]
	fn a_modifier_is_released_even_if_the_release_of_its_other_key_was_missed() {
		let mut translator = InputTranslator::default();
		shift(&mut translator, KeyCode::ShiftLeft, KeyAction::Press, true);
		shift(&mut translator, KeyCode::ShiftRight, KeyAction::Press, true);
		assert_eq!(shift(&mut translator, KeyCode::ShiftRight, KeyAction::Release, false), ModifierKeys::empty());
	}

	fn typed(character: &str, modifiers: Modifiers) -> Vec<String> {
		let mut translator = InputTranslator::default();
		let kind = InputEventKind::Key {
			key: Key::Character(character.into()),
			key_without_modifiers: Key::Character(character.into()),
			physical_key: PhysicalKey::Code(KeyCode::KeyS),
			location: KeyLocation::Standard,
			text: Some(character.into()),
			action: KeyAction::Press,
		};
		translator.translate(InputEvent { kind, modifiers }, 1.);
		let text = |event| match event {
			Event::Text(text) => Some(text),
			_ => None,
		};
		translator.events.into_iter().filter_map(text).collect()
	}

	#[cfg(target_os = "windows")]
	#[test]
	fn alt_code_digits_dont_move_the_caret() {
		let mut translator = InputTranslator::default();
		let alt = Modifiers { alt: true, ..Default::default() };
		let mut send = |code, key, action, modifiers| {
			let kind = InputEventKind::Key {
				key,
				key_without_modifiers: Key::Named(NamedKey::Home),
				physical_key: PhysicalKey::Code(code),
				location: if code == KeyCode::Home { KeyLocation::Standard } else { KeyLocation::Numpad },
				text: None,
				action,
			};
			translator.translate(InputEvent { kind, modifiers }, 1.).is_some()
		};

		let home = Key::Named(NamedKey::Home);
		// With Alt held, winit reports the keypad key as Home or unidentified depending on Num Lock
		for key in [home.clone(), Key::Unidentified(winit::keyboard::NativeKey::Unidentified)] {
			assert!(!send(KeyCode::Numpad7, key.clone(), KeyAction::Press, alt));
			assert!(!send(KeyCode::Numpad7, key.clone(), KeyAction::Repeat, alt));
			assert!(!send(KeyCode::Numpad7, key, KeyAction::Release, Modifiers::default()));
		}
		assert!(send(KeyCode::Home, home.clone(), KeyAction::Press, alt));
		assert!(send(KeyCode::Numpad7, home, KeyAction::Press, Modifiers::default()));
		assert!(send(KeyCode::Numpad7, Key::Character("7".into()), KeyAction::Press, Modifiers::default()));
		let keys = translator.events.iter().filter_map(|event| match event {
			Event::Key { key, .. } => Some(*key),
			_ => None,
		});
		assert_eq!(keys.collect::<Vec<_>>(), [EguiKey::Home, EguiKey::Home, EguiKey::Num7]);
	}

	#[test]
	fn a_key_that_an_input_method_takes_does_nothing_else() {
		let mut translator = InputTranslator::default();
		let mut escape = |key: Key, action: KeyAction| {
			let kind = InputEventKind::Key {
				key,
				key_without_modifiers: Key::Named(NamedKey::Escape),
				physical_key: PhysicalKey::Code(KeyCode::Escape),
				location: KeyLocation::Standard,
				text: None,
				action,
			};
			let modifiers = Modifiers::default();
			translator.translate(InputEvent { kind, modifiers }, 1.).is_some()
		};
		assert!(!escape(Key::Named(NamedKey::Process), KeyAction::Press));
		assert!(!escape(Key::Named(NamedKey::Escape), KeyAction::Release), "winit reports the release as the key's own");
		assert!(escape(Key::Named(NamedKey::Escape), KeyAction::Press));
		assert!(escape(Key::Named(NamedKey::Escape), KeyAction::Release));
		assert_eq!(translator.events.len(), 2);
	}

	#[test]
	fn the_part_of_composed_text_being_changed_is_counted_in_characters() {
		let composed = |active_range| ime_event(Ime::Preedit("にほんご".into(), active_range));
		let expected = |active_range_chars| {
			let text = "にほんご".into();
			Some(ImeEvent::Preedit { text, active_range_chars })
		};
		assert_eq!(composed(Some((3, 9))), expected(Some(1..3)));
		assert_eq!(composed(Some((12, 12))), expected(Some(4..4)));
		assert_eq!(composed(Some((1, 3))), expected(None), "not between characters");
		assert_eq!(composed(None), expected(None));
	}

	#[test]
	fn alt_with_a_letter_types_it_only_on_macos() {
		let alt = Modifiers { alt: true, ..Default::default() };
		assert_eq!(typed("s", Modifiers::default()), ["s"]);
		assert_eq!(typed("s", alt).is_empty(), !cfg!(target_os = "macos"));
	}

	#[test]
	fn alt_graph_types_its_characters() {
		let alt_graph = Modifiers {
			alt_graph: true,
			..Default::default()
		};
		assert_eq!(typed("€", alt_graph), ["€"]);
	}
}
