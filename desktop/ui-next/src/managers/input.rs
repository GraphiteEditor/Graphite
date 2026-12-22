use crate::components::editor::FrameState;
use crate::input::{Translated, mouse_key};
use crate::stores::Stores;
use egui::{Event, Pos2, Vec2, vec2};
use graphite_desktop_ui_types::{MULTICLICK_ALLOWED_TRAVEL, MouseButton};
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use graphite_editor::messages::prelude::Message;
use graphite_wasm_wrapper::EditorCommand;
use std::collections::VecDeque;

pub(crate) const PRESS_REPEAT_DELAY: f64 = 0.4;
pub(crate) const PRESS_REPEAT_INTERVAL: f64 = 0.072;
pub(crate) const PRESS_REPEAT_INTERVAL_RAPID: f64 = 0.01;

const NO_KEY_REPEAT_MODIFIER_KEYS: &[&str] = &[
	"ControlLeft",
	"ControlRight",
	"ShiftLeft",
	"ShiftRight",
	"MetaLeft",
	"MetaRight",
	"AltLeft",
	"AltRight",
	"AltGraph",
	"CapsLock",
	"Fn",
	"FnLock",
];

#[derive(Default)]
pub(crate) struct InputManager {
	viewport_pointer_interaction_ongoing: bool,
	latest_press: Option<(MouseButton, Pos2)>,
	direct_input: Option<bool>,
	shake: ShakeDetector,
}

impl InputManager {
	pub(crate) fn handle(&mut self, event: Translated, time: f64, stores: &Stores, frame: &FrameState, commands: &mut Vec<Message>) {
		let mut send = |command: EditorCommand| commands.push(command.into());

		match event {
			Translated::PointerMoved {
				position,
				buttons,
				modifiers,
				observe_only,
			} => {
				if buttons.is_empty() {
					self.viewport_pointer_interaction_ongoing = false;
				}
				if observe_only {
					return;
				}
				let in_floating_menu = frame.in_floating_menu(position);
				if !self.viewport_pointer_interaction_ongoing && in_floating_menu {
					return;
				}
				let (x, y) = (f64::from(position.x), f64::from(position.y));
				if self.shake.detect(position, time) {
					send(EditorCommand::OnMouseShake {
						x,
						y,
						mouse_keys: buttons.bits(),
						modifiers: modifiers.bits(),
						time: time * 1000.,
					});
				}
				send(EditorCommand::OnMouseMove {
					x,
					y,
					mouse_keys: buttons.bits(),
					modifiers: modifiers.bits(),
					time: None,
					pressure: None,
					tilt_x: None,
					tilt_y: None,
					twist: None,
					tangential: None,
					eraser: false,
				});
			}
			Translated::PointerPressed {
				position,
				button,
				buttons,
				modifiers,
				observe_only,
			} => {
				self.latest_press = Some((button, position));
				if buttons != mouse_key(button) {
					return self.handle(
						Translated::PointerMoved {
							position,
							buttons,
							modifiers,
							observe_only,
						},
						time,
						stores,
						frame,
						commands,
					);
				}
				if frame.kept_presses.iter().any(|kept| kept.contains(position)) {
					return;
				}
				let in_floating_menu = frame.in_floating_menu(position);
				if !in_floating_menu && let Some(panel) = frame.panels.iter().find(|panel| panel.body.contains(position)).and_then(|panel| panel.active) {
					send(EditorCommand::SetActivePanel { panel: format!("{panel:?}") });
				}
				if observe_only {
					return;
				}

				let ruler = frame.ruler_at(position).filter(|_| button == MouseButton::Left);
				let targeting_canvas = frame.targets_canvas(position) || ruler.is_some();
				if stores.dialog.visible && !in_floating_menu {
					send(EditorCommand::OnDialogDismiss {});
				}

				let in_text_input = frame.text_tool_input.as_ref().is_some_and(|(rect, _)| rect.contains(position));
				if !in_text_input {
					if let Some((_, text)) = &frame.text_tool_input {
						send(EditorCommand::OnChangeText {
							new_text: text.clone(),
							is_left_or_right_click: matches!(button, MouseButton::Left | MouseButton::Right),
						});
					} else {
						self.viewport_pointer_interaction_ongoing = targeting_canvas;
					}
				}

				if self.viewport_pointer_interaction_ongoing && targeting_canvas {
					if let Some(part) = ruler {
						send(EditorCommand::PressRuler { part });
					}
					send(EditorCommand::OnMouseDown {
						x: f64::from(position.x),
						y: f64::from(position.y),
						mouse_keys: buttons.bits(),
						modifiers: modifiers.bits(),
						time: None,
						pressure: None,
						tilt_x: None,
						tilt_y: None,
						twist: None,
						tangential: None,
						eraser: false,
					});
				}
			}
			Translated::PointerReleased {
				position,
				button,
				buttons,
				count,
				modifiers,
				observe_only,
			} => {
				if buttons.is_empty() {
					self.viewport_pointer_interaction_ongoing = false;
				}
				if observe_only || frame.text_tool_input.is_some() {
					return;
				}
				let (x, y) = (f64::from(position.x), f64::from(position.y));
				send(EditorCommand::OnMouseUp {
					x,
					y,
					mouse_keys: buttons.bits(),
					modifiers: modifiers.bits(),
					time: None,
					pressure: None,
					tilt_x: None,
					tilt_y: None,
					twist: None,
					tangential: None,
					eraser: false,
				});

				if count == 0 || count % 2 == 1 {
					return;
				}
				let Some((pressed, press_position)) = self.latest_press else { return };
				if pressed != button || (press_position - position).abs().max_elem() > MULTICLICK_ALLOWED_TRAVEL as f32 {
					return;
				}
				if frame.targets_canvas(position) && !frame.in_text_field(position) {
					send(EditorCommand::OnDoubleClick {
						x,
						y,
						mouse_keys: mouse_key(button).bits(),
						modifiers: modifiers.bits(),
						time: time * 1000.,
					});
				}
			}
			Translated::PointerLeft => {}
			Translated::Scrolled { position, x, y, buttons, modifiers } => {
				if frame.targets_canvas(position) && !frame.kept_wheel.iter().any(|kept| kept.contains(position)) {
					send(EditorCommand::OnWheelScroll {
						x: f64::from(position.x),
						y: f64::from(position.y),
						mouse_keys: buttons.bits(),
						wheel_delta_x: x,
						wheel_delta_y: y,
						wheel_delta_z: 0.,
						modifiers: modifiers.bits(),
						time: time * 1000.,
					});
				}
			}
			Translated::Key { name, down, repeat, modifiers } => {
				let Some(name) = name else { return };
				if repeat && NO_KEY_REPEAT_MODIFIER_KEYS.contains(&name.as_str()) {
					return;
				}
				if !should_redirect_keyboard_event(&name, modifiers, stores, frame) {
					if down && stores.dialog.visible && name == "Escape" && frame.open_floating_menus <= 1 && !frame.text_field_focused {
						send(EditorCommand::OnDialogDismiss {});
					}
					return;
				}
				if down {
					send(EditorCommand::OnKeyDown {
						name,
						modifiers: modifiers.bits(),
						key_repeat: repeat,
						time: None,
					});
				} else {
					send(EditorCommand::OnKeyUp {
						name,
						modifiers: modifiers.bits(),
						key_repeat: repeat,
						time: None,
					});
				}
			}
		}
	}

	pub(crate) fn update_direct_input(&mut self, frame: &FrameState, commands: &mut Vec<Message>) {
		let enabled = frame.open_floating_menus == 0 && frame.text_tool_input.is_none();
		if self.direct_input != Some(enabled) {
			self.direct_input = Some(enabled);
			commands.push(EditorCommand::AppWindowDirectInput { enabled }.into());
		}
	}
}

fn should_redirect_keyboard_event(name: &str, modifiers: ModifierKeys, stores: &Stores, frame: &FrameState) -> bool {
	if stores.dialog.visible {
		return false;
	}

	let accel = modifiers.contains(if cfg!(target_os = "macos") { ModifierKeys::META_OR_COMMAND } else { ModifierKeys::CONTROL });

	if accel && matches!(name, "KeyX" | "KeyC" | "KeyV") {
		return true;
	}

	let ends_text_tool_editing = frame.text_tool_input.is_some() && (name == "Escape" || (accel && matches!(name, "Enter" | "NumpadEnter")));
	if frame.text_field_focused && !ends_text_tool_editing {
		return false;
	}

	if frame.open_floating_menus > 0 {
		return false;
	}

	true
}

pub(crate) fn handle_message(message: FrontendMessage, events: &mut Vec<Event>) -> Option<FrontendMessage> {
	let FrontendMessage::WindowPointerLockMove { position: (x, y) } = message else {
		return Some(message);
	};
	events.push(Event::MouseMoved(vec2(x as f32, y as f32)));
	None
}

#[derive(Default)]
struct ShakeDetector {
	samples: VecDeque<(Pos2, f64)>,
	last_shake: Option<f64>,
}

impl ShakeDetector {
	fn detect(&mut self, position: Pos2, time: f64) -> bool {
		const SENSITIVITY_DIRECTION_CHANGES: usize = 3;
		const SENSITIVITY_DISTANCE_TO_DISPLACEMENT_RATIO: f32 = 0.1;
		const DETECTION_WINDOW: f64 = 0.5;
		const DEBOUNCE: f64 = 1.;

		self.samples.push_back((position, time));

		while self.samples.front().is_some_and(|(_, sampled)| time - *sampled > DETECTION_WINDOW) {
			self.samples.pop_front();
		}

		if self.samples.len() <= 3 || self.last_shake.is_some_and(|last| time - last <= DEBOUNCE) {
			return false;
		}

		let points: Vec<Pos2> = self.samples.iter().map(|(point, _)| *point).collect();

		let total_distance_squared: f32 = points.windows(2).map(|pair| (pair[1] - pair[0]).length_sq()).sum();

		let mut direction_changes = 0;
		let mut average = Vec2::ZERO;
		for triple in points.windows(3) {
			if (triple[1] - triple[0]).dot(triple[2] - triple[1]) < 0. {
				direction_changes += 1;
			}
			average += triple[1].to_vec2();
		}
		average /= (points.len() - 2) as f32;

		let displacement_squared = (position.to_vec2() - average).length_sq();

		if SENSITIVITY_DISTANCE_TO_DISPLACEMENT_RATIO * total_distance_squared >= displacement_squared && direction_changes >= SENSITIVITY_DIRECTION_CHANGES {
			self.last_shake = Some(time);
			self.samples.clear();
			return true;
		}
		false
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Rect, pos2};
	use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;
	use graphite_editor::messages::portfolio::document::rulers::RulerPart;

	fn frame_with_rulers() -> FrameState {
		FrameState {
			viewport: Some(Rect::from_min_size(pos2(17., 17.), vec2(800., 600.))),
			rulers: vec![
				(Rect::from_min_size(pos2(0., 0.), vec2(17., 17.)), RulerPart::Corner),
				(Rect::from_min_size(pos2(17., 0.), vec2(800., 17.)), RulerPart::Top),
				(Rect::from_min_size(pos2(0., 17.), vec2(17., 600.)), RulerPart::Left),
			],
			..Default::default()
		}
	}

	fn press(position: Pos2, button: MouseButton) -> Vec<Message> {
		let mut commands = Vec::new();
		let pressed = Translated::PointerPressed {
			position,
			button,
			buttons: mouse_key(button),
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		};
		InputManager::default().handle(pressed, 0., &Stores::default(), &frame_with_rulers(), &mut commands);
		commands
	}

	fn mouse_down(position: Pos2) -> Message {
		EditorCommand::OnMouseDown {
			x: f64::from(position.x),
			y: f64::from(position.y),
			mouse_keys: MouseKeys::LEFT.bits(),
			modifiers: ModifierKeys::empty().bits(),
			time: None,
			pressure: None,
			tilt_x: None,
			tilt_y: None,
			twist: None,
			tangential: None,
			eraser: false,
		}
		.into()
	}

	#[test]
	fn a_left_press_on_a_ruler_tells_the_editor_which_part_ahead_of_the_press() {
		for (position, part) in [(pos2(8., 8.), RulerPart::Corner), (pos2(100., 8.), RulerPart::Top), (pos2(8., 100.), RulerPart::Left)] {
			assert_eq!(press(position, MouseButton::Left), [EditorCommand::PressRuler { part }.into(), mouse_down(position)]);
		}
	}

	#[test]
	fn a_press_on_a_ruler_with_another_button_does_not_reach_the_editor() {
		assert!(press(pos2(100., 8.), MouseButton::Right).is_empty());
		assert!(press(pos2(8., 8.), MouseButton::Middle).is_empty());
	}
}
