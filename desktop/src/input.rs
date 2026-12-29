use glam::DVec2;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use winit::dpi::PhysicalPosition;
use winit::event::{ButtonSource, ElementState, KeyEvent, MouseButton, MouseScrollDelta, PointerSource, ScrollSource, TabletToolButton, TabletToolData, TabletToolKind, TouchPhase, WindowEvent};
use winit::keyboard::ModifiersState;

use crate::ui::{InputEvent, MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT, PINCH_ZOOM_SPEED, Pen, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, TOUCHPAD_SCROLL_SPEED, WindowArea};
use crate::window::PassedPosition;
use crate::wrapper::messages::{EditorPointerState, InputMessage, ModifierKeys, MouseKeys, ScrollDelta};

mod momentum;
mod press_hold;
use momentum::Momentum;
pub(crate) use press_hold::PressHold;

const MOUSE_BUTTONS: [(MouseButton, MouseKeys); 5] = [
	(MouseButton::Left, MouseKeys::LEFT),
	(MouseButton::Right, MouseKeys::RIGHT),
	(MouseButton::Middle, MouseKeys::MIDDLE),
	(MouseButton::Back, MouseKeys::BACK),
	(MouseButton::Forward, MouseKeys::FORWARD),
];

// Marks input event as observe-only, meaning it should not result in any input messages being send by the frontend.
// And should instead be ignored by frontend input processing and only be used to update the UI state (hover, cursor).
// TODO(Timon): Remove and find a less hacky solution
trait ObserveOnlyExt {
	fn observe_only(self) -> Self;
}
impl ObserveOnlyExt for crate::ui::InputEventBuilder {
	fn observe_only(self) -> Self {
		self.num_lock(true)
	}
}

pub(crate) struct InputState {
	start: Instant,
	viewport_info: Option<ViewportInfo>,
	direct_input: bool,
	kept_areas: Vec<WindowArea>,
	modifiers: ModifiersState,
	pointer_position: PhysicalPosition<f64>,
	pointer_state: PointerState,
	/// The buttons held that a mouse pressed, rather than a pen or finger.
	mouse_keys: MouseKeys,
	/// Whether a pen's eraser end is touching.
	pen_erases: bool,
	/// Whether a pen has reported any pressure, so it's known to be able to.
	pen_has_pressure: bool,
	/// When the editor was last told of the pointer, on the clock of the pointer states sent to it.
	latest_pointer_time: Option<f64>,
	click_tracker: ClickTracker,
	shake_tracker: ShakeTracker,
	pinch_tracker: PinchTracker,
	momentum: Momentum,
	/// Where the latest scroll went, which its momentum keeps going to.
	scroll_route: Route,
	/// Where the latest pinch went and where the pointer was when the fingers lifted, which its momentum keeps zooming toward.
	pinch_lifted: Option<(Route, PhysicalPosition<f64>)>,
}

impl InputState {
	pub(crate) fn new() -> Self {
		Self {
			start: Instant::now(),
			viewport_info: None,
			direct_input: false,
			kept_areas: Vec::new(),
			modifiers: ModifiersState::default(),
			pointer_position: PhysicalPosition::default(),
			pointer_state: PointerState::Hover { route: Route::Ui },
			mouse_keys: MouseKeys::empty(),
			pen_erases: false,
			pen_has_pressure: false,
			latest_pointer_time: None,
			click_tracker: ClickTracker::default(),
			shake_tracker: ShakeTracker::default(),
			pinch_tracker: PinchTracker::default(),
			momentum: Momentum::default(),
			scroll_route: Route::Ui,
			pinch_lifted: None,
		}
	}

	pub(crate) fn set_viewport_info(&mut self, x: f64, y: f64, width: f64, height: f64, scale: f64) {
		self.viewport_info = Some(ViewportInfo { x, y, width, height, scale });
	}

	pub(crate) fn set_direct_input(&mut self, enabled: bool) {
		self.direct_input = enabled;
	}

	/// Sets the parts of the viewport that the UI takes the input of.
	pub(crate) fn set_kept_areas(&mut self, areas: Vec<WindowArea>) {
		self.kept_areas = areas;
	}

	/// Locks the pointer in place until the left button is released. It isn't if the button was already let go by the time the UI's request for it arrives.
	#[must_use]
	pub(crate) fn lock_pointer(&mut self) -> bool {
		let (PointerState::Stroke { route, keys } | PointerState::Locked { route, keys, .. }) = self.pointer_state else {
			return false;
		};
		if !keys.contains(MouseKeys::LEFT) {
			return false;
		}

		self.pointer_state = PointerState::Locked {
			route,
			keys,
			position: self.pointer_position,
		};
		true
	}

	pub(crate) fn unlock_pointer(&mut self) -> Option<PhysicalPosition<f64>> {
		let PointerState::Locked {
			route: resume,
			keys,
			position: restore,
		} = self.pointer_state
		else {
			return None;
		};
		self.pointer_position = restore;
		self.pointer_state = match keys.is_empty() {
			true => PointerState::Hover { route: Route::Ui },
			false => PointerState::Stroke { route: resume, keys },
		};
		Some(restore)
	}

	/// Tells the UI that the press which began dragging the window has ended, without it counting as a click or toward a double-click.
	pub(crate) fn finish_window_drag(&mut self, position: PhysicalPosition<f64>, button: &ButtonSource, mut ui_callback: impl FnMut(InputEvent)) {
		self.pointer_position = position;
		self.pointer_state = PointerState::Hover { route: Route::Ui };
		self.mouse_keys = MouseKeys::empty();
		self.click_tracker = ClickTracker::default();

		// Releasing far from the press, where there's nothing to hover, rules out a click
		let outside = PhysicalPosition::new(-10_000., -10_000.);
		ui_callback(InputEvent::pointer().position(outside).moved().modifiers(self.modifiers).build());
		ui_callback(InputEvent::pointer().position(outside).released(button.clone(), 1).modifiers(self.modifiers).build());
		ui_callback(InputEvent::pointer().position(position).moved().modifiers(self.modifiers).build());
	}

	pub(crate) fn pointer_locked(&self) -> bool {
		matches!(self.pointer_state, PointerState::Locked { .. })
	}

	pub(crate) fn modifiers(&self) -> ModifiersState {
		self.modifiers
	}

	/// The buttons that a mouse pressed but that aren't held anymore, given those that are.
	pub(crate) fn buttons_let_go(&self, held: MouseKeys) -> Vec<MouseButton> {
		let let_go = self.mouse_keys - held;
		MOUSE_BUTTONS.iter().filter(|(_, keys)| let_go.contains(*keys)).map(|(button, _)| *button).collect()
	}

	/// Whether a pointer button that was pressed on the canvas is held.
	pub(crate) fn dragging_on_canvas(&self) -> bool {
		matches!(self.pointer_state, PointerState::Stroke { route: Route::Editor, .. })
	}

	pub(crate) fn process(&mut self, event: &WindowEvent, passed_positions: &[PassedPosition], mut editor_callback: impl FnMut(InputMessage), mut ui_callback: impl FnMut(InputEvent)) {
		self.track_momentum(event);

		match event {
			WindowEvent::PointerMoved { position, source, .. } => {
				self.pointer_position = *position;

				let pen = match source {
					PointerSource::TabletTool { kind, data } => Some(self.pen_state(kind, data)),
					_ => None,
				};
				match self.route_of_move(*position) {
					Route::Ui => ui_callback(InputEvent::pointer().position(*position).moved().pen(pen).modifiers(self.modifiers).build()),
					Route::Editor => {
						if !self.pointer_locked() {
							ui_callback(InputEvent::pointer().position(*position).moved().modifiers(self.modifiers).observe_only().build());
						}
						let editor_mouse_state = self.pointer_state(pen);
						let modifier_keys = self.modifier_keys();
						if self.shake_tracker.detect(*position, self.start.elapsed()) {
							editor_callback(InputMessage::PointerShake { editor_mouse_state, modifier_keys });
						}
						editor_callback(InputMessage::PointerMove {
							editor_mouse_state,
							modifier_keys,
							earlier: self.earlier_states(editor_mouse_state, passed_positions),
						});
						self.latest_pointer_time = editor_mouse_state.time;
					}
				}
			}
			WindowEvent::PointerEntered { position, .. } => {
				self.pointer_position = *position;

				// Pens and fingers enter as they press, which the editor is told of directly, so what the UI makes of the entering would arrive after the press
				let entered = InputEvent::pointer().position(*position).entered().modifiers(self.modifiers);
				match self.route_of_move(*position) {
					Route::Ui => ui_callback(entered.build()),
					Route::Editor => ui_callback(entered.observe_only().build()),
				}
			}
			WindowEvent::PointerLeft { position: Some(position), .. } => {
				self.pointer_position = *position;
				ui_callback(InputEvent::pointer().position(*position).exited().modifiers(self.modifiers).build())
			}
			WindowEvent::PointerLeft { position: None, .. } => ui_callback(InputEvent::pointer().exited().modifiers(self.modifiers).build()),
			WindowEvent::PointerButton { state, button, position, .. } => {
				self.pointer_position = *position;

				let pen = match button {
					ButtonSource::TabletTool { kind, data, .. } => {
						// The release still counts as the end that touched
						if state.is_pressed() {
							self.pen_erases = is_eraser(button);
						}
						let pen = self.pen_state(kind, data);
						self.pen_erases &= state.is_pressed();
						Some(pen)
					}
					_ => None,
				};
				let mouse_button = if is_eraser(button) { None } else { button.clone().mouse_button() };
				let keys = MOUSE_BUTTONS.iter().find(|(button, _)| Some(*button) == mouse_button).map_or(MouseKeys::NONE, |(_, keys)| *keys);
				if matches!(button, ButtonSource::Mouse(_)) {
					self.mouse_keys.set(keys, state.is_pressed());
				}

				let count = mouse_button.map_or(1, |button| self.click_tracker.input(*position, button, *state));
				let input = InputEvent::pointer().position(*position);
				let input = match state {
					ElementState::Pressed => input.pressed(button.clone(), count),
					ElementState::Released => input.released(button.clone(), count),
				}
				.pen(pen)
				.modifiers(self.modifiers);

				// These step through the selection history from anywhere, unless a dialog, menu, or the Text tool's box is open, even during a stroke
				let steps_through_history = matches!(mouse_button, Some(MouseButton::Back | MouseButton::Forward));
				let kept_by_ui = if state.is_pressed() { !self.direct_input } else { !self.pointer_keys().contains(keys) };
				if steps_through_history && kept_by_ui {
					ui_callback(input.build());
					return;
				}

				let (pointer, route) = match self.pointer_state {
					PointerState::Hover { route } => match (state.is_pressed(), keys.is_empty()) {
						(true, false) => {
							let route = self.route(*position);
							(PointerState::Stroke { route, keys }, route)
						}
						(true, true) => (PointerState::Hover { route }, self.route(*position)),
						(false, _) => (PointerState::Hover { route }, route),
					},
					PointerState::Stroke { route, keys: mut held } => {
						match state.is_pressed() {
							true => held.insert(keys),
							false => held.remove(keys),
						}
						match held.is_empty() {
							true => (PointerState::Hover { route }, route),
							false => (PointerState::Stroke { route, keys: held }, route),
						}
					}
					PointerState::Locked { route, keys: mut held, position } => {
						let resume = if state.is_pressed() && held.is_empty() { Route::Ui } else { route };
						match state.is_pressed() {
							true => held.insert(keys),
							false => held.remove(keys),
						}
						(PointerState::Locked { route: resume, keys: held, position }, Route::Ui)
					}
				};
				self.pointer_state = pointer;

				if self.pointer_locked() || keys.is_empty() || !(steps_through_history || route == Route::Editor) {
					ui_callback(input.build());
					return;
				}
				// The UI observes the back and forward buttons wherever they're pressed, since that closes its menus
				ui_callback(input.observe_only().build());

				let editor_mouse_state = self.pointer_state(pen);
				self.latest_pointer_time = editor_mouse_state.time;
				let modifier_keys = self.modifier_keys();
				match state {
					ElementState::Pressed => editor_callback(InputMessage::PointerDown { editor_mouse_state, modifier_keys }),
					ElementState::Released if count % 2 == 0 => {
						editor_callback(InputMessage::PointerUp { editor_mouse_state, modifier_keys });
						editor_callback(InputMessage::DoubleClick {
							editor_mouse_state: EditorPointerState {
								mouse_keys: keys,
								..editor_mouse_state
							},
							modifier_keys,
						});
					}
					ElementState::Released => editor_callback(InputMessage::PointerUp { editor_mouse_state, modifier_keys }),
				}
			}
			WindowEvent::MouseWheel { delta, source, .. } => {
				let coasting = *source == ScrollSource::Momentum;
				if !coasting {
					self.scroll_route = if self.pointer_locked() { Route::Ui } else { self.route(self.pointer_position) };
				}
				if self.scroll_route == Route::Ui {
					let input = match delta {
						MouseScrollDelta::LineDelta(x, y) => InputEvent::pointer().scrolled_lines(f64::from(*x), f64::from(*y)),
						MouseScrollDelta::PixelDelta(position) => InputEvent::pointer().scrolled_pixels(position.x, position.y, coasting),
						_ => return,
					};
					ui_callback(input.modifiers(self.modifiers).build());
					return;
				}

				let (x, y) = match delta {
					MouseScrollDelta::LineDelta(x, y) => (f64::from(*x) * SCROLL_LINE_WIDTH, f64::from(*y) * SCROLL_LINE_HEIGHT),
					MouseScrollDelta::PixelDelta(position) => {
						let scale = self.viewport_info.as_ref().map_or(1., |viewport| viewport.scale);
						(position.x / scale * TOUCHPAD_SCROLL_SPEED, position.y / scale * TOUCHPAD_SCROLL_SPEED)
					}
					_ => return,
				};

				let scroll_delta = ScrollDelta::new(-x, -y, 0.);

				ui_callback(InputEvent::pointer().scrolled_canvas().modifiers(self.modifiers).build());
				editor_callback(InputMessage::WheelScroll {
					editor_mouse_state: EditorPointerState {
						scroll_delta,
						..self.pointer_state(None)
					},
					modifier_keys: self.modifier_keys(),
				});
			}
			WindowEvent::PinchGesture { delta, phase, .. } => {
				let delta = self.pinch_tracker.zoom(*delta, *phase);
				if *phase == TouchPhase::Started {
					self.pinch_lifted = None;
				}
				let under_pointer = if self.pointer_locked() { Route::Ui } else { self.route(self.pointer_position) };
				let (route, position) = self.pinch_lifted.unwrap_or((under_pointer, self.pointer_position));
				let coasting = self.pinch_lifted.is_some();
				if *phase == TouchPhase::Ended {
					self.pinch_lifted = Some((route, position));
				}

				if route == Route::Ui || !delta.is_normal() {
					// The interface has nothing that zooms with momentum
					if !coasting {
						ui_callback(InputEvent::pointer().zoomed(delta).modifiers(self.modifiers).build());
					}
					return;
				}

				// TODO: This is a temporary solution to handle pinch gestures, we should handle pinch gestures editor-side instead.
				let scroll_delta = ScrollDelta::new(0., -delta * PINCH_ZOOM_SPEED, 0.);
				let editor_mouse_state = EditorPointerState {
					editor_position: self.editor_position(position),
					scroll_delta,
					..self.pointer_state(None)
				};
				ui_callback(InputEvent::pointer().scrolled_canvas().modifiers(self.modifiers).build());
				editor_callback(InputMessage::WheelScroll {
					editor_mouse_state,
					modifier_keys: self.modifier_keys() | ModifierKeys::CONTROL,
				});
			}
			WindowEvent::ModifiersChanged(modifiers) => {
				self.modifiers = modifiers.state();
				// On macOS the key event comes first, so it still carries the previous modifiers
				ui_callback(InputEvent::modifiers_changed(self.modifiers));
			}
			WindowEvent::Ime(ime) => ui_callback(InputEvent::ime(ime).modifiers(self.modifiers).build()),
			WindowEvent::Focused(focused) => ui_callback(InputEvent::window_focused(*focused).modifiers(self.modifiers).build()),
			// Winit makes up a press of each key that's already held when the window gains focus, like the Enter that closed a file dialog
			WindowEvent::KeyboardInput {
				event: event @ KeyEvent { state: ElementState::Pressed, .. },
				is_synthetic: true,
				..
			} => ui_callback(InputEvent::held_key(event).modifiers(self.modifiers).build()),
			WindowEvent::KeyboardInput { event, .. } => ui_callback(InputEvent::key(event).modifiers(self.modifiers).build()),
			_ => {}
		}
	}

	fn scale(&self) -> f64 {
		self.viewport_info.as_ref().map_or(1., |info| info.scale)
	}

	/// Follows touchpad scrolls so they can coast once the fingers lift, and stops them when the user does something else.
	fn track_momentum(&mut self, event: &WindowEvent) {
		// The other platforms send the scrolls of their own momentum
		if !cfg!(target_os = "linux") {
			return;
		}

		match event {
			WindowEvent::MouseWheel { source: ScrollSource::Momentum, .. } => {}
			WindowEvent::MouseWheel {
				delta: MouseScrollDelta::PixelDelta(delta),
				phase,
				source,
				..
			} if *phase == TouchPhase::Ended || *source == ScrollSource::Finger => {
				let distance = DVec2::new(delta.x, delta.y) / self.pixels_per_scroll();
				if distance != DVec2::ZERO {
					self.momentum.fingers_moved(distance, Instant::now());
				}
				if *phase == TouchPhase::Ended {
					self.momentum.fingers_lifted(Instant::now());
				}
			}
			WindowEvent::MouseWheel { .. }
			| WindowEvent::PinchGesture { .. }
			| WindowEvent::HoldGesture { phase: TouchPhase::Started, .. }
			| WindowEvent::PointerButton { state: ElementState::Pressed, .. }
			| WindowEvent::ModifiersChanged(_)
			| WindowEvent::Focused(false) => self.momentum.stop(),
			_ => {}
		}
	}

	/// The scroll since the last frame from a touchpad scroll that's coasting.
	pub(crate) fn momentum_event(&mut self) -> Option<WindowEvent> {
		let distance = self.momentum.advance(Instant::now())? * self.pixels_per_scroll();
		Some(WindowEvent::MouseWheel {
			device_id: None,
			delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(distance.x, distance.y)),
			phase: TouchPhase::Moved,
			source: ScrollSource::Momentum,
		})
	}

	/// The physical pixels in winit's scroll events that make up a logical pixel of scrolling.
	fn pixels_per_scroll(&self) -> f64 {
		let scale = self.viewport_info.as_ref().map_or(1., |viewport| viewport.scale);
		scale / TOUCHPAD_SCROLL_SPEED
	}

	fn ui_captures(&self, position: PhysicalPosition<f64>) -> bool {
		let in_viewport = self.viewport_info.as_ref().is_some_and(|info| info.contains(position));
		!self.direct_input || !in_viewport || self.kept_areas.iter().any(|area| area.contains(position))
	}

	fn route(&self, position: PhysicalPosition<f64>) -> Route {
		if self.ui_captures(position) { Route::Ui } else { Route::Editor }
	}

	/// Where a move to this position goes, which hovering then goes on with.
	fn route_of_move(&mut self, position: PhysicalPosition<f64>) -> Route {
		match self.pointer_state {
			PointerState::Hover { .. } => {
				let route = self.route(position);
				self.pointer_state = PointerState::Hover { route };
				route
			}
			PointerState::Stroke { route, .. } => route,
			PointerState::Locked { keys, route: resume, .. } => match keys.is_empty() {
				true => Route::Ui,
				false => resume,
			},
		}
	}

	fn pen_state(&mut self, kind: &TabletToolKind, data: &TabletToolData) -> Pen {
		self.pen_has_pressure |= data.force.is_some();

		Pen {
			// On Windows, winit reports a pressure of zero as there being none, like it does for a pen that can't sense any
			pressure: data.force.map(|force| force.normalized(None)).or(self.pen_has_pressure.then_some(0.)),
			tilt: data.clone().tilt().map(|tilt| (f64::from(tilt.x), f64::from(tilt.y))),
			twist: data.twist.map(f64::from),
			tangential_pressure: data.tangential_force.map(f64::from),
			eraser: self.pen_erases || matches!(kind, TabletToolKind::Eraser),
		}
	}

	fn pointer_keys(&self) -> MouseKeys {
		match self.pointer_state {
			PointerState::Hover { .. } => MouseKeys::empty(),
			PointerState::Stroke { keys, .. } | PointerState::Locked { keys, .. } => keys,
		}
	}

	fn pointer_state(&self, pen: Option<Pen>) -> EditorPointerState {
		let Pen {
			pressure,
			tilt,
			twist,
			tangential_pressure,
			eraser,
		} = pen.unwrap_or_default();

		EditorPointerState {
			editor_position: self.editor_position(self.pointer_position),
			mouse_keys: self.pointer_keys(),
			time: Some(self.start.elapsed().as_secs_f64() * 1000.),
			pressure,
			tilt: tilt.map(Into::into),
			twist,
			wheel: tangential_pressure,
			eraser,
			..Default::default()
		}
	}

	fn editor_position(&self, position: PhysicalPosition<f64>) -> DVec2 {
		DVec2::new(position.x, position.y) / self.scale()
	}

	/// The states the pointer passed through on the way to its present one, timed to follow the latest that was sent.
	fn earlier_states(&self, present: EditorPointerState, passed_positions: &[PassedPosition]) -> Vec<EditorPointerState> {
		let state = |passed: &PassedPosition| EditorPointerState {
			editor_position: self.editor_position(passed.position),
			time: present.time.map(|time| (time - passed.age.as_secs_f64() * 1000.).max(self.latest_pointer_time.unwrap_or_default())),
			..present
		};
		passed_positions.iter().map(state).collect()
	}

	fn modifier_keys(&self) -> ModifierKeys {
		let mut keys = ModifierKeys::empty();
		keys.set(ModifierKeys::SHIFT, self.modifiers.shift_key());
		keys.set(ModifierKeys::CONTROL, self.modifiers.control_key());
		keys.set(ModifierKeys::ALT, self.modifiers.alt_key());
		keys.set(ModifierKeys::META_OR_COMMAND, self.modifiers.meta_key());
		keys
	}
}

/// Whether this is the eraser end of a pen, which winit numbers like the mouse's Forward button on Windows.
fn is_eraser(button: &ButtonSource) -> bool {
	let numbered_as_eraser = matches!(
		button,
		ButtonSource::TabletTool {
			button: TabletToolButton::Other(4),
			..
		}
	);
	cfg!(target_os = "windows") && numbered_as_eraser
}

#[derive(Clone, Copy)]
enum PointerState {
	Hover { route: Route },
	Stroke { route: Route, keys: MouseKeys },
	Locked { route: Route, keys: MouseKeys, position: PhysicalPosition<f64> },
}

#[derive(Clone, Copy, PartialEq)]
enum Route {
	Ui,
	Editor,
}

/// Turns winit's pinch deltas into changes in the natural logarithm of the scale, which add up over a gesture.
struct PinchTracker {
	scale: f64,
}

impl Default for PinchTracker {
	fn default() -> Self {
		Self { scale: 1. }
	}
}

impl PinchTracker {
	fn zoom(&mut self, delta: f64, phase: TouchPhase) -> f64 {
		// On Linux, the deltas are differences in the scale since the gesture began. Elsewhere, each is relative to the scale just before it.
		if !cfg!(target_os = "linux") || phase == TouchPhase::Started {
			self.scale = 1.;
		}

		let previous = self.scale;
		self.scale += delta;
		if self.scale > 0. { (self.scale / previous).ln() } else { 0. }
	}
}

struct ViewportInfo {
	x: f64,
	y: f64,
	width: f64,
	height: f64,
	scale: f64,
}

impl ViewportInfo {
	fn contains(&self, position: PhysicalPosition<f64>) -> bool {
		position.x >= self.x && position.y >= self.y && position.x <= self.x + self.width && position.y <= self.y + self.height
	}
}

#[derive(Default)]
struct ClickTracker {
	latest_press: Option<Press>,
}

struct Press {
	button: MouseButton,
	time: Instant,
	position: (i32, i32),
	count: u32,
	dragged: bool,
}

impl ClickTracker {
	fn input(&mut self, position: PhysicalPosition<f64>, button: MouseButton, state: ElementState) -> u32 {
		let now = Instant::now();
		let position = (position.x as i32, position.y as i32);
		let within_travel = |from: (i32, i32)| from.0.abs_diff(position.0) as usize <= MULTICLICK_ALLOWED_TRAVEL && from.1.abs_diff(position.1) as usize <= MULTICLICK_ALLOWED_TRAVEL;

		match state {
			ElementState::Pressed => {
				let count = match &self.latest_press {
					Some(previous) if previous.button == button && !previous.dragged && now.saturating_duration_since(previous.time) <= MULTICLICK_TIMEOUT && within_travel(previous.position) => {
						previous.count.saturating_add(1)
					}
					_ => 1,
				};
				self.latest_press = Some(Press {
					button,
					time: now,
					position,
					count,
					dragged: false,
				});
				count
			}
			ElementState::Released => {
				let Some(press) = self.latest_press.as_mut().filter(|press| press.button == button) else {
					return 1;
				};
				press.dragged |= !within_travel(press.position);
				if press.dragged { 1 } else { press.count }
			}
		}
	}
}

#[derive(Default)]
struct ShakeTracker {
	samples: VecDeque<(PhysicalPosition<f64>, Duration)>,
	last: Option<Duration>,
}

// Keep heuristic and constants in sync with `detectShake` in `frontend/src/utility-functions/input.ts`.
impl ShakeTracker {
	const SENSITIVITY_DIRECTION_CHANGES: usize = 3;
	const SENSITIVITY_DISTANCE_TO_DISPLACEMENT_RATIO: f64 = 0.1;
	const DETECTION_WINDOW: Duration = Duration::from_millis(500);
	const DEBOUNCE: Duration = Duration::from_millis(1000);
	const MIN_SAMPLE_SPACING: Duration = Duration::from_millis(12);

	fn detect(&mut self, position: PhysicalPosition<f64>, now: Duration) -> bool {
		// The squared distances below depend on how far apart the samples are, so a fast mouse is thinned to about the rate of a 60 Hz display
		if self.samples.back().is_some_and(|&(_, time)| now.saturating_sub(time) < Self::MIN_SAMPLE_SPACING) {
			return false;
		}
		self.samples.push_back((position, now));

		while self.samples.front().is_some_and(|&(_, time)| now.saturating_sub(time) > Self::DETECTION_WINDOW) {
			self.samples.pop_front();
		}

		if self.samples.len() <= 3 || self.last.is_some_and(|time| now.saturating_sub(time) <= Self::DEBOUNCE) {
			return false;
		}

		let mut total_distance_squared = 0.;
		for i in 1..self.samples.len() {
			let (p1, _) = self.samples[i - 1];
			let (p2, _) = self.samples[i];
			total_distance_squared += (p2.x - p1.x).powi(2) + (p2.y - p1.y).powi(2);
		}

		let mut direction_changes = 0;
		let mut average = PhysicalPosition::new(0., 0.);
		let interior_count = self.samples.len() - 2;
		for i in 0..interior_count {
			let (p1, _) = self.samples[i];
			let (p2, _) = self.samples[i + 1];
			let (p3, _) = self.samples[i + 2];

			let vector1 = (p2.x - p1.x, p2.y - p1.y);
			let vector2 = (p3.x - p2.x, p3.y - p2.y);
			if vector1.0 * vector2.0 + vector1.1 * vector2.1 < 0. {
				direction_changes += 1;
			}

			average.x += p2.x;
			average.y += p2.y;
		}
		average.x /= interior_count as f64;
		average.y /= interior_count as f64;

		let (last, _) = self.samples[self.samples.len() - 1];
		let displacement_squared = (last.x - average.x).powi(2) + (last.y - average.y).powi(2);

		if Self::SENSITIVITY_DISTANCE_TO_DISPLACEMENT_RATIO * total_distance_squared >= displacement_squared && direction_changes >= Self::SENSITIVITY_DIRECTION_CHANGES {
			self.last = Some(now);
			self.samples.clear();
			return true;
		}

		false
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphite_desktop_ui_types::{InputEventKind, PointerAction};
	use winit::dpi::PhysicalSize;
	use winit::event::{FingerId, Force, PointerKind};
	use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey};

	#[derive(Default)]
	struct Received {
		editor: Vec<InputMessage>,
		ui: Vec<InputEvent>,
	}

	/// An input state with a viewport over all but the top 100 pixels of the window.
	fn over_the_canvas() -> InputState {
		let mut state = InputState::new();
		state.set_viewport_info(0., 100., 1000., 900., 1.);
		state.set_direct_input(true);
		state
	}

	fn process(state: &mut InputState, event: WindowEvent) -> Received {
		let mut received = Received::default();
		state.process(&event, &[], |message| received.editor.push(message), |input| received.ui.push(input));
		received
	}

	fn button(x: f64, y: f64, state: ElementState, button: ButtonSource) -> WindowEvent {
		WindowEvent::PointerButton {
			device_id: None,
			state,
			position: PhysicalPosition::new(x, y),
			primary: true,
			button,
			is_macos_activation_click: false,
		}
	}

	#[test]
	fn positions_passed_during_a_drag_reach_the_editor_ahead_of_the_present_one() {
		let mut state = over_the_canvas();
		state.set_viewport_info(0., 100., 1000., 900., 2.);
		let left = ButtonSource::Mouse(MouseButton::Left);
		let pressed = process(&mut state, button(500., 200., ElementState::Pressed, left));
		let [InputMessage::PointerDown { editor_mouse_state: press, .. }] = pressed.editor[..] else {
			panic!("{:?}", pressed.editor)
		};

		let passed = |x: f64, age: u64| PassedPosition {
			position: PhysicalPosition::new(x, 200.),
			age: Duration::from_millis(age),
		};
		let moved = WindowEvent::PointerMoved {
			device_id: None,
			position: PhysicalPosition::new(560., 200.),
			primary: true,
			source: PointerSource::Mouse,
		};
		let mut messages = Vec::new();
		state.process(&moved, &[passed(520., 60_000), passed(540., 0)], |message| messages.push(message), |_| {});

		let [InputMessage::PointerMove { editor_mouse_state, earlier, .. }] = &messages[..] else {
			panic!("{messages:?}")
		};
		let earlier: Vec<_> = earlier.iter().map(|state| (state.editor_position.x, state.mouse_keys, state.time)).collect();
		let held = MouseKeys::LEFT;
		assert_eq!(earlier, [(260., held, press.time), (270., held, editor_mouse_state.time)], "none is from before the press");
	}

	#[test]
	fn a_pen_stroke_sent_through_the_ui_keeps_how_the_pen_is_held() {
		let mut state = over_the_canvas();
		state.set_direct_input(false);

		let data = TabletToolData {
			force: Some(Force::Normalized(0.25)),
			twist: Some(90),
			..Default::default()
		};
		let pen_tip = ButtonSource::TabletTool {
			kind: TabletToolKind::Pen,
			button: TabletToolButton::Contact,
			data,
		};
		let received = process(&mut state, button(500., 200., ElementState::Pressed, pen_tip));
		let [
			InputEvent {
				kind: InputEventKind::Pointer { pen, .. },
				..
			},
		] = received.ui[..]
		else {
			panic!("{:?}", received.ui)
		};
		assert_eq!(pen.and_then(|pen| pen.pressure.zip(pen.twist)), Some((0.25, 90.)));
	}

	#[test]
	fn a_pen_known_to_sense_pressure_is_barely_touching_while_it_reports_none() {
		let pen_tip = ButtonSource::TabletTool {
			kind: TabletToolKind::Pen,
			button: TabletToolButton::Contact,
			data: TabletToolData::default(),
		};
		let pressure = |pen_has_pressure| {
			let mut state = over_the_canvas();
			state.pen_has_pressure = pen_has_pressure;
			let received = process(&mut state, button(500., 200., ElementState::Pressed, pen_tip.clone()));
			let [InputMessage::PointerDown { editor_mouse_state, .. }] = received.editor[..] else {
				panic!("{:?}", received.editor)
			};
			editor_mouse_state.pressure
		};
		assert_eq!(pressure(true), Some(0.));
		assert_eq!(pressure(false), None, "a pen that can't sense it");
	}

	#[test]
	#[cfg(target_os = "windows")]
	fn the_eraser_end_of_a_pen_presses_no_button_in_the_editor() {
		let eraser = ButtonSource::TabletTool {
			kind: TabletToolKind::Pen,
			button: TabletToolButton::Other(4),
			data: TabletToolData::default(),
		};
		let erases = |received: &Received| match received.ui[..] {
			[
				InputEvent {
					kind: InputEventKind::Pointer { pen: Some(pen), .. },
					..
				},
			] => pen.eraser,
			_ => panic!("{:?}", received.ui),
		};
		let mut state = over_the_canvas();
		for change in [ElementState::Pressed, ElementState::Released] {
			let received = process(&mut state, button(500., 200., change, eraser.clone()));
			assert!(received.editor.is_empty(), "{:?}", received.editor);
			assert!(erases(&received));
		}
		assert!(!state.pen_erases);
	}

	#[test]
	fn the_pointer_is_only_locked_while_the_left_button_is_held() {
		let mut state = over_the_canvas();
		assert!(!state.lock_pointer());

		let left = ButtonSource::Mouse(MouseButton::Left);
		process(&mut state, button(500., 50., ElementState::Pressed, left.clone()));
		assert!(state.lock_pointer() && state.pointer_locked());

		state.unlock_pointer();
		process(&mut state, button(500., 50., ElementState::Released, left));
		assert!(!state.lock_pointer() && !state.pointer_locked());
	}

	#[test]
	fn only_buttons_that_a_mouse_pressed_are_found_to_be_let_go() {
		let mut state = over_the_canvas();
		process(&mut state, button(500., 200., ElementState::Pressed, ButtonSource::Mouse(MouseButton::Left)));
		process(&mut state, button(500., 200., ElementState::Pressed, ButtonSource::Mouse(MouseButton::Right)));
		assert_eq!(state.buttons_let_go(MouseKeys::LEFT), [MouseButton::Right]);
		process(&mut state, button(500., 200., ElementState::Released, ButtonSource::Mouse(MouseButton::Right)));
		assert_eq!(state.buttons_let_go(MouseKeys::empty()), [MouseButton::Left]);

		let mut state = over_the_canvas();
		let finger = ButtonSource::Touch {
			finger_id: FingerId::from_raw(1),
			force: None,
		};
		process(&mut state, button(500., 200., ElementState::Pressed, finger));
		assert!(state.buttons_let_go(MouseKeys::empty()).is_empty());
	}

	#[test]
	fn pressing_and_releasing_alt_updates_the_ui_without_moving_the_pointer() {
		let mut state = InputState::new();
		for alt in [true, false, true, false] {
			let modifiers = if alt { ModifiersState::ALT } else { ModifiersState::empty() };
			let received = process(&mut state, WindowEvent::ModifiersChanged(modifiers.into()));
			assert!(received.editor.is_empty());
			let [event] = &received.ui[..] else { panic!("{:?}", received.ui) };
			assert!(matches!(event.kind, InputEventKind::ModifiersChanged));
			assert_eq!(event.modifiers.alt, alt);
		}
	}

	#[test]
	fn only_the_releases_that_winit_makes_up_are_passed_on() {
		let escape = |state: ElementState, is_synthetic: bool| WindowEvent::KeyboardInput {
			device_id: None,
			event: KeyEvent {
				physical_key: PhysicalKey::Code(KeyCode::Escape),
				logical_key: Key::Named(NamedKey::Escape),
				text: None,
				location: KeyLocation::Standard,
				state,
				repeat: false,
				text_with_all_modifiers: None,
				key_without_modifiers: Key::Named(NamedKey::Escape),
			},
			is_synthetic,
		};
		let passed_on = |state, is_synthetic| {
			let received = process(&mut over_the_canvas(), escape(state, is_synthetic));
			received.ui.iter().any(|input| matches!(input.kind, InputEventKind::Key { .. }))
		};
		assert!(!passed_on(ElementState::Pressed, true));
		assert!(passed_on(ElementState::Released, true));
		assert!(passed_on(ElementState::Pressed, false));
	}

	#[test]
	fn the_back_button_reaches_the_editor_from_anywhere_unless_a_dialog_is_open() {
		let back = || button(500., 50., ElementState::Pressed, ButtonSource::Mouse(MouseButton::Back));
		assert_eq!(process(&mut over_the_canvas(), back()).editor.len(), 1);

		let mut behind_a_dialog = over_the_canvas();
		behind_a_dialog.set_direct_input(false);
		let received = process(&mut behind_a_dialog, back());
		assert!(received.editor.is_empty(), "{:?}", received.editor);
		assert_eq!(received.ui.len(), 1);

		let mut opened_during_a_stroke = over_the_canvas();
		process(&mut opened_during_a_stroke, button(500., 200., ElementState::Pressed, ButtonSource::Mouse(MouseButton::Middle)));
		opened_during_a_stroke.set_direct_input(false);
		for state in [ElementState::Pressed, ElementState::Released] {
			let received = process(&mut opened_during_a_stroke, button(500., 200., state, ButtonSource::Mouse(MouseButton::Back)));
			assert!(received.editor.is_empty(), "{:?}", received.editor);
		}
		assert_eq!(opened_during_a_stroke.pointer_keys(), MouseKeys::MIDDLE);
	}

	#[test]
	fn the_ui_only_learns_that_the_canvas_was_scrolled() {
		let mut state = over_the_canvas();
		let moved = WindowEvent::PointerMoved {
			device_id: None,
			position: PhysicalPosition::new(500., 200.),
			primary: true,
			source: PointerSource::Mouse,
		};
		process(&mut state, moved);
		let scrolled = WindowEvent::MouseWheel {
			device_id: None,
			delta: MouseScrollDelta::LineDelta(0., 1.),
			phase: TouchPhase::Moved,
			source: ScrollSource::Wheel,
		};
		let received = process(&mut state, scrolled);
		assert!(matches!(received.editor[..], [InputMessage::WheelScroll { .. }]));
		let action = |input: &InputEvent| match input.kind {
			InputEventKind::Pointer { action, .. } => Some(action),
			_ => None,
		};
		assert!(
			matches!(received.ui.iter().map(action).collect::<Vec<_>>()[..], [Some(PointerAction::ScrollCanvas)]),
			"{:?}",
			received.ui
		);
	}

	#[test]
	fn a_finger_touching_the_canvas_enters_it_without_the_ui_moving_the_editors_pointer() {
		let entered = |x: f64, y: f64| WindowEvent::PointerEntered {
			device_id: None,
			position: PhysicalPosition::new(x, y),
			primary: true,
			kind: PointerKind::Touch(FingerId::from_raw(1)),
		};
		let observe_only = |received: Received| received.ui.iter().map(|input| input.modifiers.num_lock).collect::<Vec<_>>();
		assert_eq!(observe_only(process(&mut over_the_canvas(), entered(500., 200.))), [true]);
		assert_eq!(observe_only(process(&mut over_the_canvas(), entered(500., 50.))), [false], "above the canvas");
	}

	#[test]
	fn a_press_or_scroll_on_an_area_the_ui_keeps_does_not_reach_the_editor() {
		let mut state = over_the_canvas();
		state.set_kept_areas(vec![WindowArea {
			position: PhysicalPosition::new(400., 110.),
			size: PhysicalSize::new(200., 30.),
		}]);

		let left = ButtonSource::Mouse(MouseButton::Left);
		let pressed = process(&mut state, button(500., 120., ElementState::Pressed, left.clone()));
		let released = process(&mut state, button(500., 120., ElementState::Released, left.clone()));
		let scrolled = process(
			&mut state,
			WindowEvent::MouseWheel {
				device_id: None,
				delta: MouseScrollDelta::LineDelta(0., 1.),
				phase: TouchPhase::Moved,
				source: ScrollSource::Wheel,
			},
		);
		for received in [pressed, released, scrolled] {
			assert!(received.editor.is_empty(), "{:?}", received.editor);
			assert_eq!(received.ui.len(), 1);
		}

		let beside = process(&mut state, button(500., 200., ElementState::Pressed, left));
		assert!(matches!(beside.editor[..], [InputMessage::PointerDown { .. }]));
	}
}
