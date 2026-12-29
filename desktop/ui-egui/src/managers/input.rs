use crate::components::editor::{self, FrameState};
use crate::input::{Translated, mouse_key};
use crate::stores::Stores;
use crate::utility_functions::drag_out::{DRAG_DISTANCE, DragOutButton};
use egui::{Event, Pos2, Vec2, vec2};
use graphite_desktop_ui_types::{MULTICLICK_ALLOWED_TRAVEL, MouseButton, Pen};
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;
use graphite_editor::messages::prelude::{ClipboardMessage, Message};
use graphite_wasm_wrapper::EditorCommand;
use std::collections::VecDeque;

pub(crate) const PRESS_REPEAT_DELAY: f64 = 0.4;
pub(crate) const PRESS_REPEAT_INTERVAL: f64 = 0.072;
pub(crate) const PRESS_REPEAT_INTERVAL_RAPID: f64 = 0.01;

const ACCEL: ModifierKeys = if cfg!(target_os = "macos") { ModifierKeys::META_OR_COMMAND } else { ModifierKeys::CONTROL };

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
	drag_out_press: Option<DragOutPress>,
	following_drag_out: bool,
	/// The pen that made the pointer event being handled, if it was one.
	pub(crate) pen: Option<Pen>,
}

struct DragOutPress {
	button: Option<DragOutButton>,
	position: Pos2,
	modifiers: ModifierKeys,
}

impl InputManager {
	pub(crate) fn handle(&mut self, event: Translated, time: f64, stores: &Stores, frame: &mut FrameState, commands: &mut Vec<Message>) {
		self.follow_drag_out(&event, frame, commands);
		let Pen {
			pressure,
			tilt,
			twist,
			tangential_pressure,
			eraser,
		} = self.pen.unwrap_or_default();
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
					pressure,
					tilt_x: tilt.map(|(x, _)| x),
					tilt_y: tilt.map(|(_, y)| y),
					twist,
					tangential: tangential_pressure,
					eraser,
					earlier_samples: Vec::new(),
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
				if button == MouseButton::Unknown {
					frame.other_button_press = Some(position);
				}
				if frame.kept_presses.iter().any(|kept| kept.contains(position)) {
					self.latest_press = None;
					return;
				}
				let in_floating_menu = frame.in_floating_menu(position);
				let toggles_visibility = button == MouseButton::Middle && frame.middle_press_targets.iter().any(|target| target.contains(position));
				let pressed_panel = frame.panels.iter().find(|panel| panel.body.contains(position));
				if !in_floating_menu
					&& !toggles_visibility
					&& let Some(panel) = pressed_panel.and_then(|panel| panel.active_after_press(position, button))
				{
					send(EditorCommand::SetActivePanel { panel: format!("{panel:?}") });
				}
				if observe_only {
					return;
				}

				let ruler = frame.ruler_at(position).filter(|_| button == MouseButton::Left);
				let targeting_canvas = frame.targets_canvas(position) || ruler.is_some();
				let in_window_frame = frame.window_frame.is_some_and(|window_frame| editor::covers(window_frame, position));
				if stores.dialog.visible && !in_floating_menu && !in_window_frame {
					send(EditorCommand::OnDialogDismiss {});
				}

				let in_text_input = frame.targets_canvas(position) && frame.text_tool_input.as_ref().is_some_and(|input| input.contains(position));
				if !in_text_input {
					if let Some(input) = &frame.text_tool_input {
						send(EditorCommand::OnChangeText {
							new_text: input.text.clone(),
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
						pressure,
						tilt_x: tilt.map(|(x, _)| x),
						tilt_y: tilt.map(|(_, y)| y),
						twist,
						tangential: tangential_pressure,
						eraser,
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
				// Dragging across text opens its editor before the release, which still belongs to the press on the canvas
				let ends_canvas_press = self.viewport_pointer_interaction_ongoing;
				if buttons.is_empty() {
					self.viewport_pointer_interaction_ongoing = false;
				}
				let editing_text = frame.text_tool_input.is_some();
				if observe_only || (editing_text && !ends_canvas_press) {
					return;
				}
				let (x, y) = (f64::from(position.x), f64::from(position.y));
				send(EditorCommand::OnMouseUp {
					x,
					y,
					mouse_keys: buttons.bits(),
					modifiers: modifiers.bits(),
					time: None,
					pressure,
					tilt_x: tilt.map(|(x, _)| x),
					tilt_y: tilt.map(|(_, y)| y),
					twist,
					tangential: tangential_pressure,
					eraser,
				});

				if editing_text || count == 0 || count % 2 == 1 {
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
			Translated::PointerLeft | Translated::CanvasScrolled => {}
			Translated::Scrolled {
				position,
				x,
				y,
				coasting,
				buttons,
				modifiers,
			} => {
				let over_canvas = frame.targets_canvas(position) && !frame.kept_wheel.iter().any(|kept| kept.contains(position));
				if frame.scroll_latch.scrolled(coasting, over_canvas) {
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
				if down && frame.text_field_focused && !cfg!(target_os = "macos") && name == "Insert" && modifiers == ModifierKeys::SHIFT {
					commands.push(ClipboardMessage::PasteText.into());
					return;
				}
				if repeat && NO_KEY_REPEAT_MODIFIER_KEYS.contains(&name.as_str()) {
					return;
				}
				if down && name == "Escape" && frame.pointer_locked {
					return;
				}
				let redirected = should_redirect_keyboard_event(&name, modifiers, stores, frame);
				if down && name == "F2" {
					frame.text_field_focused |= frame.renames_on_f2;
				}
				if !redirected {
					if down && stores.dialog.visible && name == "Escape" && frame.open_floating_menus <= 1 && !frame.text_field_focused && !frame.escape_cancels_press {
						send(EditorCommand::OnDialogDismiss {});
					}
					return;
				}
				if down && pastes_text(&name, modifiers, frame) {
					commands.push(ClipboardMessage::PasteText.into());
				} else if down {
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

	fn follow_drag_out(&mut self, event: &Translated, frame: &mut FrameState, commands: &mut Vec<Message>) {
		let (position, buttons, modifiers, all_released) = match *event {
			Translated::PointerPressed {
				position,
				button,
				buttons,
				modifiers,
				observe_only,
			} if buttons == mouse_key(button) => {
				let left = button == MouseButton::Left && !observe_only;
				self.drag_out_press = left.then(|| DragOutPress {
					button: frame.drag_out.take_if(|drag_out| drag_out.rect.contains(position)),
					position,
					modifiers,
				});
				return;
			}
			Translated::PointerMoved { position, buttons, modifiers, .. } => (position, buttons, modifiers, false),
			Translated::PointerReleased { position, buttons, modifiers, .. } => (position, buttons, modifiers, buttons.is_empty()),
			_ => return,
		};

		if !buttons.contains(MouseKeys::LEFT) {
			self.drag_out_press = None;
			if std::mem::take(&mut self.following_drag_out) && !all_released {
				self.viewport_pointer_interaction_ongoing = false;
				commands.push(EditorCommand::LeaveCanvas {}.into());
				commands.push(mouse_held(position, MouseKeys::empty(), modifiers, self.pen));
			}
			return;
		}

		if let Some(press) = &mut self.drag_out_press
			&& press.button.is_none()
		{
			press.button = frame.drag_out.take_if(|drag_out| drag_out.rect.contains(press.position));
		}
		let dragged = |press: &mut DragOutPress| press.button.is_some() && press.position.distance(position) >= DRAG_DISTANCE;
		let Some(DragOutPress {
			button: Some(button),
			position: pressed,
			modifiers,
		}) = self.drag_out_press.take_if(dragged)
		else {
			return;
		};
		self.viewport_pointer_interaction_ongoing = true;
		self.following_drag_out = true;
		commands.push(mouse_held(pressed, MouseKeys::LEFT, modifiers, self.pen));
		commands.push(button.start.into());
		frame.dragged_out = Some(button.id);
	}

	pub(crate) fn update_direct_input(&mut self, frame: &FrameState, commands: &mut Vec<Message>) {
		let enabled = frame.open_floating_menus == 0 && frame.text_tool_input.is_none() && !frame.viewport_covered;
		if self.direct_input != Some(enabled) {
			self.direct_input = Some(enabled);
			commands.push(EditorCommand::AppWindowDirectInput { enabled }.into());
		}
	}
}

pub(crate) fn capture_press(event: &Translated, frame: &FrameState, commands: &mut Vec<Message>) {
	if let Translated::PointerPressed {
		position,
		button,
		buttons,
		observe_only: false,
		..
	} = *event
		&& buttons == mouse_key(button)
		&& !frame.targets_canvas(position)
	{
		commands.push(EditorCommand::LeaveCanvas {}.into());
	}
}

fn mouse_held(position: Pos2, buttons: MouseKeys, modifiers: ModifierKeys, pen: Option<Pen>) -> Message {
	let Pen {
		pressure,
		tilt,
		twist,
		tangential_pressure,
		eraser,
	} = pen.unwrap_or_default();

	EditorCommand::OnMouseHeld {
		x: f64::from(position.x),
		y: f64::from(position.y),
		mouse_keys: buttons.bits(),
		modifiers: modifiers.bits(),
		time: None,
		pressure,
		tilt_x: tilt.map(|(x, _)| x),
		tilt_y: tilt.map(|(_, y)| y),
		twist,
		tangential: tangential_pressure,
		eraser,
	}
	.into()
}

/// Shift is allowed too, since that's how to paste without formatting, which is the only way a text field pastes.
fn pastes_text(name: &str, modifiers: ModifierKeys, frame: &FrameState) -> bool {
	name == "KeyV" && modifiers.contains(ACCEL) && !modifiers.contains(ModifierKeys::ALT) && frame.text_field_focused
}

fn should_redirect_keyboard_event(name: &str, modifiers: ModifierKeys, stores: &Stores, frame: &FrameState) -> bool {
	// Full screen can be toggled whatever is in use
	if name == "F11" {
		return true;
	}

	let accel = modifiers.contains(ACCEL);

	// The clipboard is only reachable through the editor, so a dialog's text is copied and pasted by way of it
	if stores.dialog.visible {
		let other_modifiers = modifiers.intersects(ModifierKeys::SHIFT | ModifierKeys::ALT);
		return (accel && !other_modifiers && matches!(name, "KeyX" | "KeyC")) || pastes_text(name, modifiers, frame);
	}

	// With a menu or popover open, there's only text to cut or copy
	if accel && (name == "KeyV" || (frame.text_field_focused && matches!(name, "KeyX" | "KeyC"))) {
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
		const MIN_SAMPLE_SPACING: f64 = 0.012;

		// The squared distances below depend on how far apart the samples are, so a fast mouse is thinned to about the rate of a 60 Hz display
		if self.samples.back().is_some_and(|(_, sampled)| time - *sampled < MIN_SAMPLE_SPACING) {
			return false;
		}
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
	use crate::components::editor::TextToolInput;
	use crate::stores::panel_drag::PanelBounds;
	use egui::{Id, Rect, pos2};
	use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;
	use graphite_editor::messages::layout::utility_types::layout_widget::LayoutTarget;
	use graphite_editor::messages::portfolio::document::rulers::RulerPart;
	use graphite_editor::messages::portfolio::utility_types::PanelType;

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
		InputManager::default().handle(pressed, 0., &Stores::default(), &mut frame_with_rulers(), &mut commands);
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
	fn a_dialog_is_dismissed_by_presses_outside_it_except_on_the_window_frame() {
		let dismissed = |position| {
			let mut stores = Stores::default();
			stores.dialog.visible = true;
			let mut frame = FrameState {
				window_frame: Some(Rect::from_min_max(pos2(300., 0.), pos2(800., 28.))),
				..Default::default()
			};
			let pressed = Translated::PointerPressed {
				position,
				button: MouseButton::Left,
				buttons: MouseKeys::LEFT,
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			};

			let mut commands = Vec::new();
			InputManager::default().handle(pressed, 0., &stores, &mut frame, &mut commands);
			commands.contains(&EditorCommand::OnDialogDismiss {}.into())
		};

		assert!(!dismissed(pos2(500., 10.)), "dragging the window or clicking its buttons");
		assert!(dismissed(pos2(100., 10.)), "the menu bar");
		assert!(dismissed(pos2(500., 300.)), "behind the dialog");
	}

	#[test]
	fn a_left_press_on_a_ruler_tells_the_editor_which_part_ahead_of_the_press() {
		for (position, part) in [(pos2(8., 8.), RulerPart::Corner), (pos2(100., 8.), RulerPart::Top), (pos2(8., 100.), RulerPart::Left)] {
			assert_eq!(press(position, MouseButton::Left), [EditorCommand::PressRuler { part }.into(), mouse_down(position)]);
		}
	}

	#[test]
	fn a_double_click_on_an_area_that_keeps_its_presses_does_not_reach_the_editor() {
		let mut frame = frame_with_rulers();
		frame.kept_presses = vec![Rect::from_min_size(pos2(300., 25.), vec2(200., 30.))];
		let mut pointer = Pointer::on(frame);
		assert!(pointer.press(400., 40.).is_empty());

		let released = pointer.send(Translated::PointerReleased {
			position: pos2(400., 40.),
			button: MouseButton::Left,
			buttons: MouseKeys::empty(),
			count: 2,
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		});
		assert_eq!(released.len(), 1, "only the release: {released:?}");
	}

	#[test]
	fn the_editor_hears_the_release_of_a_canvas_press_that_opened_the_text_editor() {
		let release = || Translated::PointerReleased {
			position: pos2(450., 400.),
			button: MouseButton::Left,
			buttons: MouseKeys::empty(),
			count: 2,
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		};
		let mut pointer = Pointer::on(frame_with_rulers());
		assert!(!pointer.press(400., 400.).is_empty());

		pointer.frame.text_tool_input = Some(TextToolInput {
			from_screen: kurbo::Affine::IDENTITY,
			size: vec2(800., 600.),
			text: "Lake".into(),
		});
		assert_eq!(pointer.send(release()).len(), 1, "only the release, without a double-click");

		assert!(pointer.press(400., 400.).is_empty(), "a press on the text is only for the text editor");
		assert!(pointer.send(release()).is_empty());
	}

	#[test]
	fn full_screen_can_be_toggled_from_a_dialog_menu_or_text_field() {
		let mut stores = Stores::default();
		stores.dialog.visible = true;
		let frame = FrameState {
			open_floating_menus: 1,
			text_field_focused: true,
			..Default::default()
		};
		assert!(should_redirect_keyboard_event("F11", ModifierKeys::empty(), &stores, &frame));
		assert!(!should_redirect_keyboard_event("F10", ModifierKeys::empty(), &stores, &frame));
	}

	#[test]
	fn cutting_and_copying_with_a_menu_open_only_reach_the_editor_from_a_text_field() {
		let accel = if cfg!(target_os = "macos") { ModifierKeys::META_OR_COMMAND } else { ModifierKeys::CONTROL };
		let redirected = |name: &str, open_floating_menus: usize, text_field_focused: bool| {
			let frame = FrameState {
				open_floating_menus,
				text_field_focused,
				..Default::default()
			};
			should_redirect_keyboard_event(name, accel, &Stores::default(), &frame)
		};
		for name in ["KeyX", "KeyC"] {
			assert!(redirected(name, 0, false), "{name} with nothing open");
			assert!(!redirected(name, 1, false), "{name} with a menu open");
			assert!(redirected(name, 1, true), "{name} in a popover's text field");
		}
		assert!(redirected("KeyV", 1, false));
	}

	#[test]
	fn a_pen_press_that_comes_through_the_ui_keeps_how_the_pen_is_held() {
		let mut pointer = Pointer::on(frame_with_rulers());
		pointer.manager.pen = Some(Pen {
			pressure: Some(0.25),
			tilt: Some((10., -20.)),
			twist: Some(90.),
			tangential_pressure: None,
			eraser: true,
		});
		let expected = EditorCommand::OnMouseDown {
			x: 100.,
			y: 100.,
			mouse_keys: MouseKeys::LEFT.bits(),
			modifiers: ModifierKeys::empty().bits(),
			time: None,
			pressure: Some(0.25),
			tilt_x: Some(10.),
			tilt_y: Some(-20.),
			twist: Some(90.),
			tangential: None,
			eraser: true,
		};
		assert_eq!(pointer.press(100., 100.), [expected.into()]);
	}

	#[test]
	fn a_press_on_a_ruler_with_another_button_does_not_reach_the_editor() {
		assert!(press(pos2(100., 8.), MouseButton::Right).is_empty());
		assert!(press(pos2(8., 8.), MouseButton::Middle).is_empty());
	}

	#[test]
	fn a_middle_press_that_toggles_visibility_leaves_the_active_panel_alone() {
		let activated = |button| {
			let body = Rect::from_min_size(Pos2::ZERO, vec2(200., 200.));
			let mut frame = FrameState {
				panels: vec![PanelBounds {
					panel_id: 0,
					body,
					tab_bar: None,
					active: Some(PanelType::Layers),
					tab_types: Vec::new(),
				}],
				middle_press_targets: vec![Rect::from_min_size(Pos2::ZERO, vec2(24., 24.))],
				..Default::default()
			};
			let pressed = Translated::PointerPressed {
				position: pos2(8., 8.),
				button,
				buttons: mouse_key(button),
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			};
			let mut commands = Vec::new();
			InputManager::default().handle(pressed, 0., &Stores::default(), &mut frame, &mut commands);
			!commands.is_empty()
		};
		assert!(activated(MouseButton::Left));
		assert!(!activated(MouseButton::Middle));
	}

	fn press_escape(mut frame: FrameState, dialog_visible: bool) -> Vec<Message> {
		let mut stores = Stores::default();
		stores.dialog.visible = dialog_visible;
		let escape = Translated::Key {
			name: Some("Escape".into()),
			down: true,
			repeat: false,
			modifiers: ModifierKeys::empty(),
		};
		let mut commands = Vec::new();
		InputManager::default().handle(escape, 0., &stores, &mut frame, &mut commands);
		commands
	}

	#[test]
	fn escape_while_dragging_a_number_reaches_neither_the_editor_nor_a_dialog() {
		for dialog_visible in [false, true] {
			assert_eq!(press_escape(FrameState::default(), dialog_visible).len(), 1);
			let dragging = FrameState {
				pointer_locked: true,
				..Default::default()
			};
			assert!(press_escape(dragging, dialog_visible).is_empty());
		}
	}

	#[test]
	fn escape_while_sliding_a_number_or_holding_its_arrow_leaves_a_dialog_open() {
		let pressing = || FrameState {
			escape_cancels_press: true,
			..Default::default()
		};
		assert!(press_escape(pressing(), true).is_empty());
		assert_eq!(press_escape(pressing(), false).len(), 1, "the editor still hears of it without a dialog");
	}

	fn keys_reaching_the_editor_from_a_dialog(modifiers: ModifierKeys, text_field_focused: bool) -> Vec<&'static str> {
		let mut stores = Stores::default();
		stores.dialog.visible = true;
		let frame = FrameState {
			text_field_focused,
			..Default::default()
		};

		let keys = ["KeyA", "KeyC", "KeyV", "KeyX", "KeyZ", "Delete", "Enter"];
		keys.into_iter().filter(|key| should_redirect_keyboard_event(key, modifiers, &stores, &frame)).collect()
	}

	#[test]
	fn a_dialog_only_passes_on_the_clipboard_shortcuts() {
		assert_eq!(keys_reaching_the_editor_from_a_dialog(ACCEL, true), ["KeyC", "KeyV", "KeyX"]);
		assert_eq!(keys_reaching_the_editor_from_a_dialog(ACCEL, false), ["KeyC", "KeyX"], "there is no text field to paste into");
		assert!(keys_reaching_the_editor_from_a_dialog(ModifierKeys::empty(), true).is_empty());
		assert_eq!(
			keys_reaching_the_editor_from_a_dialog(ACCEL | ModifierKeys::SHIFT, true),
			["KeyV"],
			"to paste without formatting, unlike other shortcuts that use the same keys"
		);
	}

	#[test]
	fn a_paste_only_asks_for_text_while_a_text_field_is_focused() {
		let pasted = |text_field_focused, modifiers| {
			let mut commands = Vec::new();
			let pressed = Translated::Key {
				name: Some("KeyV".to_string()),
				down: true,
				repeat: false,
				modifiers,
			};
			let mut frame = FrameState {
				text_field_focused,
				..Default::default()
			};
			InputManager::default().handle(pressed, 0., &Stores::default(), &mut frame, &mut commands);
			commands.contains(&ClipboardMessage::PasteText.into())
		};
		for modifiers in [ACCEL, ACCEL | ModifierKeys::SHIFT] {
			assert!(pasted(true, modifiers));
			assert!(!pasted(false, modifiers));
		}
	}

	#[test]
	fn a_key_pressed_after_f2_goes_to_the_rename_it_begins_rather_than_the_editor() {
		let reaches_editor = |renames_on_f2| {
			let mut frame = FrameState { renames_on_f2, ..Default::default() };
			["F2", "Delete"].map(|name| {
				let key = Translated::Key {
					name: Some(name.into()),
					down: true,
					repeat: false,
					modifiers: ModifierKeys::empty(),
				};
				let mut commands = Vec::new();
				InputManager::default().handle(key, 0., &Stores::default(), &mut frame, &mut commands);
				!commands.is_empty()
			})
		};
		assert_eq!(reaches_editor(true), [true, false]);
		assert_eq!(reaches_editor(false), [true, true], "with no layer to rename");
	}

	#[cfg(not(target_os = "macos"))]
	#[test]
	fn shift_and_insert_only_pastes_in_a_text_field() {
		let sent = |name: &str, modifiers: ModifierKeys, text_field_focused: bool| {
			let pressed = Translated::Key {
				name: Some(name.into()),
				down: true,
				repeat: false,
				modifiers,
			};
			let mut frame = FrameState {
				text_field_focused,
				..Default::default()
			};
			let mut commands = Vec::new();
			InputManager::default().handle(pressed, 0., &Stores::default(), &mut frame, &mut commands);
			commands
		};
		let shift = ModifierKeys::SHIFT;
		assert_eq!(sent("Insert", shift, true), [ClipboardMessage::PasteText.into()]);
		assert!(sent("Insert", ModifierKeys::empty(), true).is_empty());
		assert!(!sent("Insert", shift, false).contains(&ClipboardMessage::PasteText.into()));
	}

	#[test]
	fn a_press_makes_active_the_panel_that_the_pressed_tab_brings_to_the_front() {
		let activated_by = |position: Pos2, button: MouseButton| {
			let mut frame = FrameState {
				panels: vec![PanelBounds {
					panel_id: 1,
					body: Rect::from_min_size(pos2(0., 0.), vec2(200., 300.)),
					tab_bar: Some((
						Rect::from_min_size(pos2(0., 0.), vec2(200., 28.)),
						vec![Rect::from_min_size(pos2(0., 0.), vec2(60., 28.)), Rect::from_min_size(pos2(61., 0.), vec2(60., 28.))],
					)),
					active: Some(PanelType::Layers),
					tab_types: vec![PanelType::Layers, PanelType::History],
				}],
				..Default::default()
			};
			let mut commands = Vec::new();
			let pressed = Translated::PointerPressed {
				position,
				button,
				buttons: mouse_key(button),
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			};
			InputManager::default().handle(pressed, 0., &Stores::default(), &mut frame, &mut commands);
			commands
		};
		let active = |panel: &str| -> Vec<Message> { vec![EditorCommand::SetActivePanel { panel: panel.to_string() }.into()] };

		assert_eq!(activated_by(pos2(90., 14.), MouseButton::Left), active("History"), "on the other tab");
		assert_eq!(activated_by(pos2(30., 14.), MouseButton::Left), active("Layers"), "on the front tab");
		assert_eq!(activated_by(pos2(90., 14.), MouseButton::Right), active("Layers"), "a right press leaves the front tab in place");
		assert_eq!(activated_by(pos2(160., 14.), MouseButton::Left), active("Layers"), "beside the tabs");
		assert_eq!(activated_by(pos2(90., 100.), MouseButton::Left), active("Layers"), "in the panel");
	}

	#[test]
	fn only_a_press_of_a_button_egui_is_not_told_of_is_noted_for_menus_to_close() {
		let noted = |button: MouseButton| {
			let mut frame = FrameState::default();
			let pressed = Translated::PointerPressed {
				position: pos2(10., 10.),
				button,
				buttons: mouse_key(button),
				modifiers: ModifierKeys::empty(),
				observe_only: true,
			};
			InputManager::default().handle(pressed, 0., &Stores::default(), &mut frame, &mut Vec::new());
			frame.other_button_press
		};
		assert_eq!(noted(MouseButton::Unknown), Some(pos2(10., 10.)));
		assert_eq!(noted(MouseButton::Left), None);
	}

	const BUTTON: Rect = Rect::from_min_max(pos2(0., 0.), pos2(32., 32.));

	fn start() -> EditorCommand {
		EditorCommand::WidgetValueCommitAndUpdate {
			layout_target: LayoutTarget::NodeGraphControlBar,
			widget_id: 1,
			value: serde_json::from_value(serde_json::Value::Null).unwrap(),
			resend_widget: true,
		}
	}

	fn with_button(frame: FrameState) -> FrameState {
		FrameState {
			drag_out: Some(DragOutButton {
				id: Id::unique("button"),
				rect: BUTTON,
				start: start(),
			}),
			..frame
		}
	}

	struct Pointer {
		manager: InputManager,
		frame: FrameState,
	}

	impl Pointer {
		fn on(frame: FrameState) -> Self {
			Self {
				manager: InputManager::default(),
				frame,
			}
		}

		fn send(&mut self, event: Translated) -> Vec<Message> {
			let mut commands = Vec::new();
			self.manager.handle(event, 0., &Stores::default(), &mut self.frame, &mut commands);
			commands
		}

		fn press(&mut self, x: f32, y: f32) -> Vec<Message> {
			self.send(Translated::PointerPressed {
				position: pos2(x, y),
				button: MouseButton::Left,
				buttons: MouseKeys::LEFT,
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			})
		}

		fn move_to(&mut self, x: f32, y: f32, buttons: MouseKeys) -> Vec<Message> {
			self.send(Translated::PointerMoved {
				position: pos2(x, y),
				buttons,
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			})
		}

		fn release(&mut self, x: f32, y: f32) -> Vec<Message> {
			self.send(Translated::PointerReleased {
				position: pos2(x, y),
				button: MouseButton::Left,
				buttons: MouseKeys::empty(),
				count: 1,
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			})
		}

		fn dragged_out(&mut self) {
			self.press(10., 10.);
			self.move_to(14., 10., MouseKeys::LEFT);
		}
	}

	fn left_canvas() -> Message {
		EditorCommand::LeaveCanvas {}.into()
	}

	fn held(x: f32, y: f32, buttons: MouseKeys) -> Message {
		EditorCommand::OnMouseHeld {
			x: f64::from(x),
			y: f64::from(y),
			mouse_keys: buttons.bits(),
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

	fn moved(x: f32, y: f32, buttons: MouseKeys) -> Message {
		EditorCommand::OnMouseMove {
			x: f64::from(x),
			y: f64::from(y),
			mouse_keys: buttons.bits(),
			modifiers: ModifierKeys::empty().bits(),
			time: None,
			pressure: None,
			tilt_x: None,
			tilt_y: None,
			twist: None,
			tangential: None,
			eraser: false,
			earlier_samples: Vec::new(),
		}
		.into()
	}

	#[test]
	fn a_press_dragged_out_of_a_button_is_held_in_the_canvas_ahead_of_the_buttons_action_and_the_move() {
		let mut pointer = Pointer::on(with_button(FrameState::default()));
		assert!(pointer.press(10., 10.).is_empty());
		assert_eq!(pointer.move_to(13., 10., MouseKeys::LEFT), [moved(13., 10., MouseKeys::LEFT)], "short of the drag distance");
		assert_eq!(
			pointer.move_to(14., 10., MouseKeys::LEFT),
			[held(10., 10., MouseKeys::LEFT), start().into(), moved(14., 10., MouseKeys::LEFT)]
		);
		assert_eq!(pointer.frame.dragged_out, Some(Id::unique("button")), "the button learns it was dragged out");
		assert_eq!(pointer.move_to(20., 10., MouseKeys::LEFT), [moved(20., 10., MouseKeys::LEFT)], "only once");
	}

	#[test]
	fn moves_over_a_floating_menu_reach_the_editor_once_dragged_out_of_it() {
		let menu = FrameState {
			floating_menus: vec![Rect::from_min_max(pos2(0., 0.), pos2(100., 100.))],
			..Default::default()
		};
		let mut pointer = Pointer::on(with_button(menu));
		pointer.dragged_out();
		assert_eq!(pointer.move_to(50., 10., MouseKeys::LEFT), [moved(50., 10., MouseKeys::LEFT)]);
	}

	#[test]
	fn a_press_beside_a_button_does_not_drag_it_out_once_moved_onto_it() {
		let mut pointer = Pointer::on(FrameState::default());
		pointer.press(34., 10.);
		pointer.frame = with_button(FrameState::default());
		assert_eq!(pointer.move_to(29., 10., MouseKeys::LEFT), [moved(29., 10., MouseKeys::LEFT)]);
	}

	#[test]
	fn a_press_dragged_away_before_its_button_is_offered_drags_out_once_it_is() {
		let mut pointer = Pointer::on(FrameState::default());
		pointer.press(10., 10.);
		assert_eq!(pointer.move_to(15., 10., MouseKeys::LEFT), [moved(15., 10., MouseKeys::LEFT)]);
		pointer.frame = with_button(FrameState::default());
		assert_eq!(
			pointer.move_to(16., 10., MouseKeys::LEFT),
			[held(10., 10., MouseKeys::LEFT), start().into(), moved(16., 10., MouseKeys::LEFT)]
		);
	}

	#[test]
	fn only_a_left_press_on_the_button_that_is_not_observe_only_drags_out() {
		let presses = [
			(pos2(10., 10.), MouseButton::Right, false),
			(pos2(10., 10.), MouseButton::Left, true),
			(pos2(40., 10.), MouseButton::Left, false),
		];
		for (position, button, observe_only) in presses {
			let mut pointer = Pointer::on(with_button(FrameState::default()));
			pointer.send(Translated::PointerPressed {
				position,
				button,
				buttons: mouse_key(button),
				modifiers: ModifierKeys::empty(),
				observe_only,
			});
			let commands = pointer.move_to(position.x + 10., position.y, mouse_key(button));
			assert!(
				!commands.contains(&held(position.x, position.y, mouse_key(button))),
				"{button:?} at {position:?}, observe only: {observe_only}"
			);
			assert_eq!(pointer.frame.dragged_out, None);
		}
	}

	#[test]
	fn a_drag_out_whose_release_was_missed_is_abandoned() {
		let mut pointer = Pointer::on(with_button(FrameState::default()));
		pointer.dragged_out();
		assert_eq!(
			pointer.move_to(40., 10., MouseKeys::empty()),
			[left_canvas(), held(40., 10., MouseKeys::empty()), moved(40., 10., MouseKeys::empty())]
		);
	}

	#[test]
	fn a_drag_out_released_ends_like_a_press_in_the_canvas() {
		let mut pointer = Pointer::on(with_button(FrameState::default()));
		pointer.dragged_out();
		let released = EditorCommand::OnMouseUp {
			x: 40.,
			y: 10.,
			mouse_keys: MouseKeys::empty().bits(),
			modifiers: ModifierKeys::empty().bits(),
			time: None,
			pressure: None,
			tilt_x: None,
			tilt_y: None,
			twist: None,
			tangential: None,
			eraser: false,
		};
		assert_eq!(pointer.release(40., 10.), [released.into()]);
		assert_eq!(pointer.move_to(41., 10., MouseKeys::empty()), [moved(41., 10., MouseKeys::empty())]);
	}

	#[test]
	fn a_press_off_the_canvas_or_over_a_menu_on_it_leaves_the_canvas() {
		let frame = FrameState {
			viewport: Some(Rect::from_min_size(pos2(17., 17.), vec2(800., 600.))),
			floating_menus: vec![Rect::from_min_size(pos2(100., 100.), vec2(100., 100.))],
			..Default::default()
		};
		let captured = |position: Pos2, button: MouseButton, buttons: MouseKeys, observe_only: bool| {
			let mut commands = Vec::new();
			let pressed = Translated::PointerPressed {
				position,
				button,
				buttons,
				modifiers: ModifierKeys::empty(),
				observe_only,
			};
			capture_press(&pressed, &frame, &mut commands);
			commands
		};
		assert_eq!(captured(pos2(8., 100.), MouseButton::Left, MouseKeys::LEFT, false), [left_canvas()], "on a ruler");
		assert_eq!(captured(pos2(150., 150.), MouseButton::Right, MouseKeys::RIGHT, false), [left_canvas()], "on a menu over the canvas");
		assert!(captured(pos2(400., 300.), MouseButton::Left, MouseKeys::LEFT, false).is_empty(), "on the canvas");
		assert!(captured(pos2(8., 100.), MouseButton::Left, MouseKeys::LEFT, true).is_empty(), "observe only");
		assert!(
			captured(pos2(8., 100.), MouseButton::Right, MouseKeys::LEFT | MouseKeys::RIGHT, false).is_empty(),
			"while another button is held"
		);
	}
}
