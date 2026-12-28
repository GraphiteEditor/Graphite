use crate::application::Environment;
use crate::consts::{DOUBLE_TAP_MILLISECONDS, KEY_EVENT_TIMESTAMP_UNCERTAINTY_MILLISECONDS};
use crate::messages::input_mapper::utility_types::keyboard::{Key, KeyStates, ModifierKeys};
use crate::messages::input_mapper::utility_types::misc::FrameTimeInfo;
use crate::messages::input_mapper::utility_types::pointer::{MouseButton, MouseKeys, PointerState};
use crate::messages::prelude::*;
use std::cell::RefCell;
use std::time::Duration;

#[derive(ExtractField)]
pub struct InputPreprocessorMessageContext<'a> {
	pub environment: Environment,
	pub viewport: &'a ViewportMessageHandler,
}

#[derive(Debug, Default, ExtractField)]
pub struct InputPreprocessorMessageHandler {
	pub frame_time: FrameTimeInfo,
	pub time: u64,
	pub keyboard: KeyStates,
	pub mouse: PointerState,
	/// What the pointer passed through on its way to `mouse`, oldest first, if a pointer move is the latest input.
	passed_pointer_states: RefCell<Vec<PointerState>>,
	/// Whether the latest key press is the keyboard repeating a held key.
	pub key_repeat: bool,
	/// Whether the canvas shows an open hand for a drag that would pan it.
	shows_open_hand: bool,
	pointer_down_time: f64,
	/// Double-tap detection state, timed as one gesture from the first tap's key-down.
	double_tap_state: DoubleTapState,
	/// When each of `TIMED_MODIFIER_KEYS` last had a key event of its own. An input event from before then reports that modifier as it was before it.
	modifier_key_event_times: [Option<f64>; 4],
}

/// The modifier keys with their own key events timed, in the order `modifier_key_event_times` stores them.
const TIMED_MODIFIER_KEYS: [ModifierKeys; 4] = [ModifierKeys::SHIFT, ModifierKeys::ALT, ModifierKeys::CONTROL, ModifierKeys::META_OR_COMMAND];

/// The modifier flag that a key's own events set or clear, which is empty for keys other than modifier keys.
fn modifier_of_key(key: Key) -> ModifierKeys {
	match key {
		Key::Shift => ModifierKeys::SHIFT,
		Key::Alt => ModifierKeys::ALT,
		Key::Control => ModifierKeys::CONTROL,
		Key::Meta | Key::Command => ModifierKeys::META_OR_COMMAND,
		_ => ModifierKeys::empty(),
	}
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum DoubleTapState {
	#[default]
	Idle,
	/// The first press of the key, timed from its key-down.
	FirstTap { key: Key, start_time: u64 },
	/// The second press of the key is down, still timed from the first tap's key-down.
	SecondTap { key: Key, start_time: u64 },
}

#[message_handler_data]
impl<'a> MessageHandler<InputPreprocessorMessage, InputPreprocessorMessageContext<'a>> for InputPreprocessorMessageHandler {
	fn process_message(&mut self, message: InputPreprocessorMessage, responses: &mut VecDeque<Message>, context: InputPreprocessorMessageContext<'a>) {
		let InputPreprocessorMessageContext { environment, viewport } = context;
		self.passed_pointer_states.get_mut().clear();

		match message {
			InputPreprocessorMessage::DoubleClick { editor_mouse_state, modifier_keys } => {
				self.double_tap_state = DoubleTapState::Idle;
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				let pointer_state = editor_mouse_state.to_pointer_state(viewport);
				self.mouse.position = pointer_state.position;

				for key in pointer_state.mouse_keys {
					responses.add(InputMapperMessage::DoubleClick(match key {
						MouseKeys::LEFT => MouseButton::Left,
						MouseKeys::RIGHT => MouseButton::Right,
						MouseKeys::MIDDLE => MouseButton::Middle,
						MouseKeys::BACK => MouseButton::Back,
						MouseKeys::FORWARD => MouseButton::Forward,
						_ => unimplemented!(),
					}));
				}
			}
			InputPreprocessorMessage::KeyDown { key, key_repeat, modifier_keys, time } => {
				self.update_states_of_modifier_keys_from_event(time, modifier_keys, modifier_of_key(key), environment, responses);
				self.note_modifier_key_event_time(key, time);
				self.keyboard.set(key as usize);
				self.key_repeat = key_repeat;

				if !key_repeat {
					// A press that arrives with a mouse button or modifier held can neither open nor close a double tap,
					// and it breaks a first tap already waiting
					let interrupted = !self.mouse.mouse_keys.is_empty() || !modifier_keys.is_empty();

					self.double_tap_state = match (interrupted, self.double_tap_state) {
						(true, _) => DoubleTapState::Idle,
						(false, DoubleTapState::FirstTap { key: first_key, start_time }) if first_key == key && self.time.saturating_sub(start_time) < DOUBLE_TAP_MILLISECONDS => {
							DoubleTapState::SecondTap { key, start_time }
						}
						// A late second press starts a new first tap instead of carrying a pair that can't succeed,
						// so a slow tap followed by a quick double tap still works
						(false, _) => DoubleTapState::FirstTap { key, start_time: self.time },
					};

					responses.add(InputMapperMessage::KeyDownNoRepeat(key));
				}
				responses.add(InputMapperMessage::KeyDown(key));

				if !key_repeat {
					responses.add(EventMessage::InputChanged);
				}
			}
			InputPreprocessorMessage::KeyUp { key, key_repeat, modifier_keys, time } => {
				let own_modifier_key = modifier_of_key(key);
				self.update_states_of_modifier_keys_from_event(time, modifier_keys, own_modifier_key, environment, responses);
				self.note_modifier_key_event_time(key, time);

				// Releasing one of a pair of modifier keys, like Left Ctrl and Right Ctrl, isn't a release while its other key is still down
				if !own_modifier_key.is_empty() && modifier_keys.contains(own_modifier_key) {
					return;
				}

				self.keyboard.unset(key as usize);
				self.key_repeat = false;
				if !key_repeat {
					responses.add(InputMapperMessage::KeyUpNoRepeat(key));
				}
				if let DoubleTapState::SecondTap { key: tapped_key, start_time } = self.double_tap_state
					&& tapped_key == key
					&& self.mouse.mouse_keys.is_empty()
				{
					self.double_tap_state = DoubleTapState::Idle;

					// `self.time` only advances on animation-frame ticks, so while the editor is stalled both taps can
					// share a stale timestamp. That makes a double tap easier to trigger, not harder, so no correction is applied.
					if self.time.saturating_sub(start_time) < DOUBLE_TAP_MILLISECONDS {
						responses.add(InputMapperMessage::DoubleTap(key));
					}
				}
				responses.add(InputMapperMessage::KeyUp(key));

				if !key_repeat {
					responses.add(EventMessage::InputChanged);
				}
			}
			InputPreprocessorMessage::PointerDown { editor_mouse_state, modifier_keys } => {
				self.double_tap_state = DoubleTapState::Idle;
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				let pointer_state = editor_mouse_state.to_pointer_state(viewport);
				self.mouse.position = pointer_state.position;

				// Ahead of the press, so what it would land on is found where it lands, even with no move there first
				responses.add(EventMessage::InputChanged);
				self.translate_mouse_event(pointer_state, true, responses);
			}
			InputPreprocessorMessage::PointerMove {
				editor_mouse_state,
				modifier_keys,
				earlier,
			} => {
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				let pointer_state = editor_mouse_state.to_pointer_state(viewport);
				self.mouse.position = pointer_state.position;

				responses.add(InputMapperMessage::PointerMove);
				responses.add(EventMessage::InputChanged);

				// While any pointer button is already down, additional button down events are not reported, but they are sent as `pointermove` events
				self.translate_mouse_event(pointer_state, false, responses);

				let interacting = self.mouse.time.is_some();
				self.passed_pointer_states.get_mut().extend(earlier.iter().map(|state| {
					let state = state.to_pointer_state(viewport);
					let time = state.time.filter(|_| interacting).map(|time| time - self.pointer_down_time);
					PointerState { time, ..state }
				}));
			}
			InputPreprocessorMessage::PointerHeld { editor_mouse_state, modifier_keys } => {
				self.double_tap_state = DoubleTapState::Idle;
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				// Nothing in the canvas was pressed or released, so nothing is told of it
				self.translate_mouse_event(editor_mouse_state.to_pointer_state(viewport), true, &mut VecDeque::new());
			}
			InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys } => {
				self.double_tap_state = DoubleTapState::Idle;
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				let pointer_state = editor_mouse_state.to_pointer_state(viewport);
				self.mouse.position = pointer_state.position;

				self.translate_mouse_event(pointer_state, false, responses);
			}
			InputPreprocessorMessage::PointerShake { editor_mouse_state, modifier_keys } => {
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				let pointer_state = editor_mouse_state.to_pointer_state(viewport);
				self.mouse.position = pointer_state.position;

				responses.add(InputMapperMessage::PointerShake);
			}
			InputPreprocessorMessage::CurrentTime { timestamp } => {
				responses.add(AnimationMessage::SetTime { time: timestamp as f64 });
				self.time = timestamp;
				self.frame_time.advance_timestamp(Duration::from_millis(timestamp));
			}
			InputPreprocessorMessage::WheelScroll { editor_mouse_state, modifier_keys } => {
				self.double_tap_state = DoubleTapState::Idle;
				self.update_states_of_modifier_keys_from_pointer(editor_mouse_state.time, modifier_keys, environment, responses);

				let pointer_state = editor_mouse_state.to_pointer_state(viewport);
				self.mouse.position = pointer_state.position;
				self.mouse.scroll_delta = pointer_state.scroll_delta;

				responses.add(InputMapperMessage::WheelScroll);
			}
		};

		let drag_would_pan = self.drag_would_pan();
		if self.shows_open_hand != drag_would_pan {
			self.shows_open_hand = drag_would_pan;
			responses.add(FrontendMessage::UpdateOpenHandCursor { shown: drag_would_pan });
		}
	}

	// Clean user input and if possible reconstruct it.
	// Store the changes in the keyboard if it is a key event.
	// Transform canvas coordinates to document coordinates.
	advertise_actions!();
}

impl InputPreprocessorMessageHandler {
	/// Whether pressing the left mouse button would begin panning the canvas, which Space does except along with the modifiers that make it zoom or tilt,
	/// or while a button is down already for another drag.
	fn drag_would_pan(&self) -> bool {
		let held = |key: Key| self.keyboard.get(key as usize);
		held(Key::Space) && !held(Key::Control) && !held(Key::Alt) && self.mouse.mouse_keys.is_empty()
	}

	/// When the first of the pointer buttons now held was pressed, in milliseconds, timed by its pointer event or else, lacking a timestamp, the latest animation frame.
	pub fn pointer_down_time(&self) -> f64 {
		self.pointer_down_time
	}

	/// Every state the pointer has gone through since the last input, oldest first and ending with the present one, or only that once these have been taken.
	/// A tool that traces the pointer's path reads this instead of `mouse`, so slow frames don't cut corners off what it draws.
	pub fn take_pointer_path(&self) -> Vec<PointerState> {
		let mut path = self.passed_pointer_states.take();
		path.push(self.mouse);
		path
	}

	fn translate_mouse_event(&mut self, mut new_state: PointerState, allow_first_button_down: bool, responses: &mut VecDeque<Message>) {
		let click_mappings = [
			(MouseKeys::LEFT, Key::MouseLeft),
			(MouseKeys::RIGHT, Key::MouseRight),
			(MouseKeys::MIDDLE, Key::MouseMiddle),
			(MouseKeys::BACK, Key::MouseBack),
			(MouseKeys::FORWARD, Key::MouseForward),
		];

		for (bit_flag, key) in click_mappings {
			// Calculate the intersection between the two key states
			let old_down = self.mouse.mouse_keys & bit_flag == bit_flag;
			let new_down = new_state.mouse_keys & bit_flag == bit_flag;
			if !old_down && new_down {
				if allow_first_button_down || self.mouse.mouse_keys != MouseKeys::empty() {
					self.keyboard.set(key as usize);
					responses.add(InputMapperMessage::KeyDown(key));
				} else {
					// Required to stop a keyup being emitted for a keydown outside canvas
					new_state.mouse_keys ^= bit_flag;
				}
			}
			if old_down && !new_down {
				self.keyboard.unset(key as usize);
				responses.add(InputMapperMessage::KeyUp(key));
			}
		}

		let raw_time = new_state.time.unwrap_or(self.time as f64);
		if self.mouse.mouse_keys == MouseKeys::empty() {
			self.pointer_down_time = raw_time;
		}
		let interacting = (self.mouse.mouse_keys | new_state.mouse_keys) != MouseKeys::empty();
		new_state.time = interacting.then_some(raw_time - self.pointer_down_time);

		self.mouse = new_state;
	}

	/// Notes when a modifier key's own event happened, keeping the latest since key events can arrive out of order.
	fn note_modifier_key_event_time(&mut self, key: Key, time: Option<f64>) {
		let Some(time) = time else { return };

		let modifier = modifier_of_key(key);
		for (timed_modifier, latest_time) in TIMED_MODIFIER_KEYS.into_iter().zip(&mut self.modifier_key_event_times) {
			if timed_modifier == modifier {
				*latest_time = Some(latest_time.map_or(time, |latest_time| latest_time.max(time)));
			}
		}
	}

	fn update_states_of_modifier_keys_from_pointer(&mut self, pointer_event_time: Option<f64>, pressed_modifier_keys: ModifierKeys, environment: Environment, responses: &mut VecDeque<Message>) {
		self.update_states_of_modifier_keys_from_event(pointer_event_time, pressed_modifier_keys, ModifierKeys::empty(), environment, responses);
	}

	/// Updates the modifier keys from an input event, skipping its flags that may be stale because a modifier key's own event happened just before or after it.
	/// The `own_modifier_key`, if this is a modifier key's own event, is always reported correctly.
	fn update_states_of_modifier_keys_from_event(
		&mut self,
		event_time: Option<f64>,
		pressed_modifier_keys: ModifierKeys,
		own_modifier_key: ModifierKeys,
		environment: Environment,
		responses: &mut VecDeque<Message>,
	) {
		let mut modifier_keys = pressed_modifier_keys;

		if let Some(event_time) = event_time {
			let held_modifier_keys = self.held_modifier_keys(environment);

			for (modifier, latest_key_event_time) in TIMED_MODIFIER_KEYS.into_iter().zip(self.modifier_key_event_times) {
				let may_predate = latest_key_event_time.is_some_and(|key_event_time| event_time < key_event_time + KEY_EVENT_TIMESTAMP_UNCERTAINTY_MILLISECONDS);
				if may_predate && modifier != own_modifier_key {
					modifier_keys.set(modifier, held_modifier_keys.contains(modifier));
				}
			}
		}

		self.update_states_of_modifier_keys(modifier_keys, environment, responses);
	}

	/// The modifier keys currently held, as the flags an input event would report them with.
	fn held_modifier_keys(&self, environment: Environment) -> ModifierKeys {
		let meta_or_command = if environment.is_mac() { Key::Command } else { Key::Meta };
		let modifier_key_states = [
			(ModifierKeys::SHIFT, Key::Shift),
			(ModifierKeys::ALT, Key::Alt),
			(ModifierKeys::CONTROL, Key::Control),
			(ModifierKeys::META_OR_COMMAND, meta_or_command),
		];

		modifier_key_states
			.into_iter()
			.filter(|(_, key)| self.keyboard.get(*key as usize))
			.fold(ModifierKeys::empty(), |held, (modifier, _)| held | modifier)
	}

	fn update_states_of_modifier_keys(&mut self, pressed_modifier_keys: ModifierKeys, environment: Environment, responses: &mut VecDeque<Message>) {
		let is_key_pressed = |key_to_check: ModifierKeys| pressed_modifier_keys.contains(key_to_check);

		// Update the state of the concrete modifier keys based on the source state
		self.update_modifier_key(Key::Shift, is_key_pressed(ModifierKeys::SHIFT), responses);
		self.update_modifier_key(Key::Alt, is_key_pressed(ModifierKeys::ALT), responses);
		self.update_modifier_key(Key::Control, is_key_pressed(ModifierKeys::CONTROL), responses);

		// Update the state of either the concrete Meta or the Command keys based on which one is applicable for this platform
		let meta_or_command = match environment.is_mac() {
			true => Key::Command,
			false => Key::Meta,
		};
		self.update_modifier_key(meta_or_command, is_key_pressed(ModifierKeys::META_OR_COMMAND), responses);

		// Update the state of the virtual Accel key (the primary accelerator key) based on the source state of the Control or Command key, whichever is relevant on this platform
		let accel_virtual_key_state = match environment.is_mac() {
			true => is_key_pressed(ModifierKeys::META_OR_COMMAND),
			false => is_key_pressed(ModifierKeys::CONTROL),
		};
		self.update_modifier_key(Key::Accel, accel_virtual_key_state, responses);
	}

	fn update_modifier_key(&mut self, key: Key, key_is_down: bool, responses: &mut VecDeque<Message>) {
		let key_was_down = self.keyboard.get(key as usize);

		if key_was_down && !key_is_down {
			self.keyboard.unset(key as usize);
			responses.add(InputMapperMessage::KeyUp(key));
		} else if !key_was_down && key_is_down {
			self.keyboard.set(key as usize);
			responses.add(InputMapperMessage::KeyDown(key));
		}
	}
}

#[cfg(test)]
mod test {
	use super::DoubleTapState;
	use crate::application::DEFAULT_ENVIRONMENT;
	use crate::consts::DOUBLE_TAP_MILLISECONDS;
	use crate::messages::input_mapper::utility_types::keyboard::{Key, ModifierKeys};
	use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys};
	use crate::messages::prelude::*;

	#[test]
	fn process_action_mouse_move_handle_modifier_keys() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();

		let editor_mouse_state = EditorPointerState {
			editor_position: (4., 809.).into(),
			..Default::default()
		};
		let modifier_keys = ModifierKeys::ALT;
		let message = InputPreprocessorMessage::PointerMove {
			editor_mouse_state,
			modifier_keys,
			earlier: Vec::new(),
		};

		let mut responses = VecDeque::new();

		let context = InputPreprocessorMessageContext {
			environment: DEFAULT_ENVIRONMENT,
			viewport: &ViewportMessageHandler::default(),
		};
		input_preprocessor.process_message(message, &mut responses, context);

		assert!(input_preprocessor.keyboard.get(Key::Alt as usize));
		assert_eq!(responses.pop_front(), Some(InputMapperMessage::KeyDown(Key::Alt).into()));
	}

	fn timed_pointer_move(time: f64, modifier_keys: ModifierKeys) -> InputPreprocessorMessage {
		let editor_mouse_state = EditorPointerState {
			time: Some(time),
			..Default::default()
		};
		InputPreprocessorMessage::PointerMove {
			editor_mouse_state,
			modifier_keys,
			earlier: Vec::new(),
		}
	}

	#[test]
	fn a_pointer_move_offers_every_state_it_passed_through_once_and_until_the_next_input() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();
		let modifier_keys = ModifierKeys::empty();
		let state = |x: f64, time: f64| EditorPointerState {
			editor_position: (x, 0.).into(),
			mouse_keys: MouseKeys::LEFT,
			time: Some(time),
			..Default::default()
		};
		let path = |input_preprocessor: &InputPreprocessorMessageHandler| input_preprocessor.take_pointer_path().iter().map(|state| (state.position.x, state.time)).collect::<Vec<_>>();

		let press = InputPreprocessorMessage::PointerDown {
			editor_mouse_state: state(10., 100.),
			modifier_keys,
		};
		process_input(&mut input_preprocessor, press, &mut responses);
		assert_eq!(path(&input_preprocessor), [(10., Some(0.))]);

		let pointer_move = InputPreprocessorMessage::PointerMove {
			editor_mouse_state: state(40., 130.),
			modifier_keys,
			earlier: vec![state(20., 110.), state(30., 120.)],
		};
		process_input(&mut input_preprocessor, pointer_move.clone(), &mut responses);
		assert_eq!(path(&input_preprocessor), [(20., Some(10.)), (30., Some(20.)), (40., Some(30.))]);

		// A modifier key or animation frame can have a tool handle the latest move again, which mustn't retrace the path
		assert_eq!(path(&input_preprocessor), [(40., Some(30.))]);
		process_input(&mut input_preprocessor, pointer_move, &mut responses);
		process_input(&mut input_preprocessor, InputPreprocessorMessage::CurrentTime { timestamp: 140 }, &mut responses);
		assert_eq!(path(&input_preprocessor), [(40., Some(30.))]);
	}

	fn timed_wheel_scroll(time: f64, modifier_keys: ModifierKeys) -> InputPreprocessorMessage {
		let editor_mouse_state = EditorPointerState {
			time: Some(time),
			..Default::default()
		};
		InputPreprocessorMessage::WheelScroll { editor_mouse_state, modifier_keys }
	}

	fn timed_key_event(key: Key, down: bool, modifier_keys: ModifierKeys, time: f64) -> InputPreprocessorMessage {
		let (key_repeat, time) = (false, Some(time));
		if down {
			InputPreprocessorMessage::KeyDown { key, key_repeat, modifier_keys, time }
		} else {
			InputPreprocessorMessage::KeyUp { key, key_repeat, modifier_keys, time }
		}
	}

	#[test]
	fn an_input_event_stamped_before_or_just_after_a_modifier_keys_event_leaves_that_modifier_as_the_key_event_set_it() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		// Alt goes down at 50 ms, then a pointer move from just before it arrives, still without Alt
		process_input(&mut input_preprocessor, timed_key_event(Key::Alt, true, ModifierKeys::ALT, 50.), &mut responses);
		process_input(&mut input_preprocessor, timed_pointer_move(49., ModifierKeys::empty()), &mut responses);
		assert!(input_preprocessor.keyboard.get(Key::Alt as usize), "the earlier pointer move shouldn't have let Alt up");

		// Alt goes up at 100 ms, then pointer moves stamped before, at, and just after it arrive, still with Alt, as a coarse event clock can stamp them
		process_input(&mut input_preprocessor, timed_key_event(Key::Alt, false, ModifierKeys::empty(), 100.), &mut responses);
		for time in [99., 100., 110.] {
			process_input(&mut input_preprocessor, timed_pointer_move(time, ModifierKeys::ALT), &mut responses);
			assert!(!input_preprocessor.keyboard.get(Key::Alt as usize), "the pointer move at {time} ms shouldn't have put Alt back down");
		}

		// A pointer move clearly from after the key event is believed, as when the key's own event never arrived
		process_input(&mut input_preprocessor, timed_pointer_move(120., ModifierKeys::ALT), &mut responses);
		assert!(input_preprocessor.keyboard.get(Key::Alt as usize), "the later pointer move should have put Alt down");
	}

	#[test]
	fn only_a_modifier_keys_own_event_holds_off_input_events_reporting_that_modifier() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		// Pinching on a trackpad reports Control on wheel events, which Alt's key event just before doesn't hold off
		process_input(&mut input_preprocessor, timed_key_event(Key::Alt, true, ModifierKeys::ALT, 50.), &mut responses);
		process_input(&mut input_preprocessor, timed_wheel_scroll(55., ModifierKeys::ALT | ModifierKeys::CONTROL), &mut responses);
		assert!(input_preprocessor.keyboard.get(Key::Control as usize), "the pinch should have put Control down");

		// A key event that isn't for a modifier key reports Control up, but the pinch's next wheel event just after it is still believed
		process_input(&mut input_preprocessor, timed_key_event(Key::Space, true, ModifierKeys::ALT, 60.), &mut responses);
		process_input(&mut input_preprocessor, timed_wheel_scroll(61., ModifierKeys::ALT | ModifierKeys::CONTROL), &mut responses);
		assert!(input_preprocessor.keyboard.get(Key::Control as usize), "the pinch should have put Control back down");
	}

	#[test]
	fn a_key_event_arriving_after_a_newer_modifier_keys_event_leaves_that_modifier_as_the_newer_event_set_it() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		// Shift goes down at 100 ms, then a key release from 90 ms arrives late, still without Shift
		process_input(&mut input_preprocessor, timed_key_event(Key::Shift, true, ModifierKeys::SHIFT, 100.), &mut responses);
		process_input(&mut input_preprocessor, timed_key_event(Key::KeyA, false, ModifierKeys::empty(), 90.), &mut responses);
		assert!(input_preprocessor.keyboard.get(Key::Shift as usize), "the late key release shouldn't have let Shift up");

		// A quick tap of a modifier key is believed by its own release, including for the Accel key that follows it
		process_input(
			&mut input_preprocessor,
			timed_key_event(Key::Control, true, ModifierKeys::SHIFT | ModifierKeys::CONTROL, 200.),
			&mut responses,
		);
		process_input(&mut input_preprocessor, timed_key_event(Key::Control, false, ModifierKeys::SHIFT, 205.), &mut responses);
		assert!(!input_preprocessor.keyboard.get(Key::Control as usize), "the tap's release should have let Control up");
		assert!(!input_preprocessor.keyboard.get(Key::Accel as usize), "the tap's release should have let Accel up");
	}

	#[test]
	fn releasing_one_of_two_held_control_keys_leaves_control_down() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		// Left Ctrl and Right Ctrl both go down, then one goes up while the other still holds Control, followed shortly by another key press
		process_input(&mut input_preprocessor, timed_key_event(Key::Control, true, ModifierKeys::CONTROL, 0.), &mut responses);
		process_input(&mut input_preprocessor, timed_key_event(Key::Control, true, ModifierKeys::CONTROL, 100.), &mut responses);
		responses.clear();
		process_input(&mut input_preprocessor, timed_key_event(Key::Control, false, ModifierKeys::CONTROL, 200.), &mut responses);
		process_input(&mut input_preprocessor, timed_key_event(Key::KeyZ, true, ModifierKeys::CONTROL, 205.), &mut responses);

		let control_released = responses.iter().any(|message| *message == InputMapperMessage::KeyUp(Key::Control).into());
		assert!(!control_released, "releasing one Ctrl key while the other is down shouldn't have sent a Control release");
		assert!(input_preprocessor.keyboard.get(Key::Control as usize), "the other Ctrl key should have kept Control down");
		assert!(input_preprocessor.keyboard.get(Key::Accel as usize), "the other Ctrl key should have kept Accel down");
	}

	#[test]
	fn process_action_mouse_down_handle_modifier_keys() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();

		let editor_mouse_state = EditorPointerState::default();
		let modifier_keys = ModifierKeys::CONTROL;
		let message = InputPreprocessorMessage::PointerDown { editor_mouse_state, modifier_keys };

		let mut responses = VecDeque::new();

		let context = InputPreprocessorMessageContext {
			environment: DEFAULT_ENVIRONMENT,
			viewport: &ViewportMessageHandler::default(),
		};
		input_preprocessor.process_message(message, &mut responses, context);

		assert!(input_preprocessor.keyboard.get(Key::Control as usize));
		assert_eq!(responses.pop_front(), Some(InputMapperMessage::KeyDown(Key::Control).into()));
	}

	#[test]
	fn process_action_mouse_up_handle_modifier_keys() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();

		let editor_mouse_state = EditorPointerState::default();
		let modifier_keys = ModifierKeys::SHIFT;
		let message = InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys };

		let mut responses = VecDeque::new();

		let context = InputPreprocessorMessageContext {
			environment: DEFAULT_ENVIRONMENT,
			viewport: &ViewportMessageHandler::default(),
		};
		input_preprocessor.process_message(message, &mut responses, context);

		assert!(input_preprocessor.keyboard.get(Key::Shift as usize));
		assert_eq!(responses.pop_front(), Some(InputMapperMessage::KeyDown(Key::Shift).into()));
	}

	#[test]
	fn process_action_key_down_handle_modifier_keys() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		input_preprocessor.keyboard.set(Key::Control as usize);

		let key = Key::KeyA;
		let key_repeat = false;
		let modifier_keys = ModifierKeys::empty();
		let message = InputPreprocessorMessage::KeyDown {
			key,
			key_repeat,
			modifier_keys,
			time: None,
		};

		let mut responses = VecDeque::new();

		let context = InputPreprocessorMessageContext {
			environment: DEFAULT_ENVIRONMENT,
			viewport: &ViewportMessageHandler::default(),
		};
		input_preprocessor.process_message(message, &mut responses, context);

		assert!(!input_preprocessor.keyboard.get(Key::Control as usize));
		assert_eq!(responses.pop_front(), Some(InputMapperMessage::KeyUp(Key::Control).into()));
	}

	#[test]
	fn process_action_key_up_handle_modifier_keys() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();

		let key = Key::KeyS;
		let key_repeat = false;
		let modifier_keys = ModifierKeys::CONTROL | ModifierKeys::SHIFT;
		let message = InputPreprocessorMessage::KeyUp {
			key,
			key_repeat,
			modifier_keys,
			time: None,
		};

		let mut responses = VecDeque::new();

		let context = InputPreprocessorMessageContext {
			environment: DEFAULT_ENVIRONMENT,
			viewport: &ViewportMessageHandler::default(),
		};
		input_preprocessor.process_message(message, &mut responses, context);

		assert!(input_preprocessor.keyboard.get(Key::Control as usize));
		assert!(input_preprocessor.keyboard.get(Key::Shift as usize));
		assert!(responses.contains(&InputMapperMessage::KeyDown(Key::Control).into()));
		assert!(responses.contains(&InputMapperMessage::KeyDown(Key::Control).into()));
	}

	fn key_down(input_preprocessor: &mut InputPreprocessorMessageHandler, key: Key, responses: &mut VecDeque<Message>) {
		process_input(
			input_preprocessor,
			InputPreprocessorMessage::KeyDown {
				key,
				key_repeat: false,
				modifier_keys: ModifierKeys::empty(),
				time: None,
			},
			responses,
		);
	}

	fn key_up(input_preprocessor: &mut InputPreprocessorMessageHandler, key: Key, responses: &mut VecDeque<Message>) {
		process_input(
			input_preprocessor,
			InputPreprocessorMessage::KeyUp {
				key,
				key_repeat: false,
				modifier_keys: ModifierKeys::empty(),
				time: None,
			},
			responses,
		);
	}

	fn tap(input_preprocessor: &mut InputPreprocessorMessageHandler, key: Key, time: u64, responses: &mut VecDeque<Message>) {
		input_preprocessor.time = time;
		key_down(input_preprocessor, key, responses);
		key_up(input_preprocessor, key, responses);
	}

	fn process_input(input_preprocessor: &mut InputPreprocessorMessageHandler, message: InputPreprocessorMessage, responses: &mut VecDeque<Message>) {
		input_preprocessor.process_message(
			message,
			responses,
			InputPreprocessorMessageContext {
				environment: DEFAULT_ENVIRONMENT,
				viewport: &ViewportMessageHandler::default(),
			},
		);
	}

	#[test]
	fn process_double_tap_within_threshold() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		input_preprocessor.time = 50;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
		// The stored time stays at the first tap's key-down, since the whole gesture is timed from there
		assert_eq!(input_preprocessor.double_tap_state, DoubleTapState::SecondTap { key: Key::Space, start_time: 0 });

		responses.clear();
		key_up(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
		assert_eq!(input_preprocessor.double_tap_state, DoubleTapState::Idle);
	}

	#[test]
	fn process_double_tap_outside_threshold() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		// A second press that already arrives too late starts a new first tap instead of completing the pair
		input_preprocessor.time = DOUBLE_TAP_MILLISECONDS + 1;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
		assert_eq!(
			input_preprocessor.double_tap_state,
			DoubleTapState::FirstTap {
				key: Key::Space,
				start_time: DOUBLE_TAP_MILLISECONDS + 1
			}
		);

		responses.clear();
		key_up(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_exceeding_total_duration_fails() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		input_preprocessor.time = 50;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);
		responses.clear();

		// The second press alone is short, but the whole gesture from the first key-down to the second key-up exceeds the limit
		input_preprocessor.time = DOUBLE_TAP_MILLISECONDS;
		key_up(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_slow_tap_then_quick_double_tap_still_works() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		// Too slow to pair with the first tap, so this becomes a new first tap of its own
		tap(&mut input_preprocessor, Key::Space, DOUBLE_TAP_MILLISECONDS + 1, &mut responses);
		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
		responses.clear();

		// A quick pair after that still registers
		tap(&mut input_preprocessor, Key::Space, DOUBLE_TAP_MILLISECONDS + 51, &mut responses);
		assert!(responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_interrupted_by_pointer_down() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		input_preprocessor.time = 50;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);
		responses.clear();

		process_input(
			&mut input_preprocessor,
			InputPreprocessorMessage::PointerDown {
				editor_mouse_state: EditorPointerState::default(),
				modifier_keys: ModifierKeys::empty(),
			},
			&mut responses,
		);
		responses.clear();

		key_up(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_not_interrupted_by_mouse_movement() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		input_preprocessor.time = 50;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);
		responses.clear();

		process_input(
			&mut input_preprocessor,
			InputPreprocessorMessage::PointerMove {
				editor_mouse_state: EditorPointerState::default(),
				modifier_keys: ModifierKeys::empty(),
				earlier: Vec::new(),
			},
			&mut responses,
		);
		responses.clear();

		key_up(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_blocked_by_mouse_button_held() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		input_preprocessor.mouse.mouse_keys = MouseKeys::LEFT;

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		input_preprocessor.time = 50;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);

		assert_eq!(input_preprocessor.double_tap_state, DoubleTapState::Idle);

		responses.clear();
		key_up(&mut input_preprocessor, Key::Space, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_modified_first_press_never_arms() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		// Press Shift+Space first, as for live preview, then a plain Space within the threshold
		process_input(
			&mut input_preprocessor,
			InputPreprocessorMessage::KeyDown {
				key: Key::Space,
				key_repeat: false,
				modifier_keys: ModifierKeys::SHIFT,
				time: None,
			},
			&mut responses,
		);
		assert_eq!(
			input_preprocessor.double_tap_state,
			DoubleTapState::Idle,
			"A modified first press should leave no double-tap state at all"
		);

		tap(&mut input_preprocessor, Key::Space, 50, &mut responses);

		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_reset_by_a_different_key() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		// A different key between the taps makes the next Space press start a fresh pair
		tap(&mut input_preprocessor, Key::KeyA, 50, &mut responses);
		responses.clear();

		input_preprocessor.time = 100;
		key_down(&mut input_preprocessor, Key::Space, &mut responses);
		assert_eq!(
			input_preprocessor.double_tap_state,
			DoubleTapState::FirstTap { key: Key::Space, start_time: 100 },
			"The intervening key should have reset the detector"
		);

		responses.clear();
		key_up(&mut input_preprocessor, Key::Space, &mut responses);
		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_blocked_by_a_modifier_key() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		// Shift+Space is its own shortcut, so a modifier held on the second tap suppresses the double tap
		input_preprocessor.time = 50;
		process_input(
			&mut input_preprocessor,
			InputPreprocessorMessage::KeyDown {
				key: Key::Space,
				key_repeat: false,
				modifier_keys: ModifierKeys::SHIFT,
				time: None,
			},
			&mut responses,
		);

		assert_eq!(input_preprocessor.double_tap_state, DoubleTapState::Idle);

		responses.clear();
		key_up(&mut input_preprocessor, Key::Space, &mut responses);
		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn process_double_tap_ignores_key_repeat() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let mut responses = VecDeque::new();

		tap(&mut input_preprocessor, Key::Space, 0, &mut responses);
		responses.clear();

		// A held key's auto-repeat must not read as a second tap
		input_preprocessor.time = 50;
		process_input(
			&mut input_preprocessor,
			InputPreprocessorMessage::KeyDown {
				key: Key::Space,
				key_repeat: true,
				modifier_keys: ModifierKeys::empty(),
				time: None,
			},
			&mut responses,
		);

		assert_eq!(input_preprocessor.double_tap_state, DoubleTapState::FirstTap { key: Key::Space, start_time: 0 });

		responses.clear();
		key_up(&mut input_preprocessor, Key::Space, &mut responses);
		assert!(!responses.contains(&InputMapperMessage::DoubleTap(Key::Space).into()));
	}

	#[test]
	fn an_open_hand_shows_while_space_is_held_whenever_a_drag_would_pan() {
		let mut input_preprocessor = InputPreprocessorMessageHandler::default();
		let shown = |input_preprocessor: &mut InputPreprocessorMessageHandler, message: InputPreprocessorMessage| {
			let mut responses = VecDeque::new();
			process_input(input_preprocessor, message, &mut responses);
			responses.into_iter().rev().find_map(|message| match message {
				Message::Frontend(FrontendMessage::UpdateOpenHandCursor { shown }) => Some(shown),
				_ => None,
			})
		};
		let pointer = |mouse_keys: MouseKeys| EditorPointerState { mouse_keys, ..Default::default() };
		let pointer_down = InputPreprocessorMessage::PointerDown {
			editor_mouse_state: pointer(MouseKeys::LEFT),
			modifier_keys: ModifierKeys::empty(),
		};
		let pointer_up = InputPreprocessorMessage::PointerUp {
			editor_mouse_state: pointer(MouseKeys::empty()),
			modifier_keys: ModifierKeys::empty(),
		};

		assert_eq!(shown(&mut input_preprocessor, timed_key_event(Key::Space, true, ModifierKeys::empty(), 0.)), Some(true));
		assert_eq!(shown(&mut input_preprocessor, pointer_down.clone()), Some(false), "the pan shows its own cursor");
		assert_eq!(shown(&mut input_preprocessor, pointer_up.clone()), Some(true));
		assert_eq!(shown(&mut input_preprocessor, timed_key_event(Key::Space, false, ModifierKeys::empty(), 1.)), Some(false));

		// Pressed during another drag, it does what it does for that one
		assert_eq!(shown(&mut input_preprocessor, pointer_down), None);
		assert_eq!(shown(&mut input_preprocessor, timed_key_event(Key::Space, true, ModifierKeys::empty(), 2.)), None);
		assert_eq!(shown(&mut input_preprocessor, pointer_up), Some(true));
	}
}
