//! Reads two-finger scrolls and pinches from touchpads through Direct Manipulation, as browsers do.
//!
//! Without it, Windows turns these gestures into mouse wheel messages, where a pinch is Ctrl plus whole notches of the wheel.
//! Direct Manipulation is meant for moving and zooming content that Windows composites itself. We instead give it a viewport with nothing in it,
//! and follow the transform it would have applied. Mouse wheels aren't affected by this.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{E_POINTER, HWND, RECT, WPARAM};
use windows::Win32::Graphics::DirectManipulation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Input::Pointer::GetPointerType;
use windows::Win32::UI::WindowsAndMessaging::{POINTER_INPUT_TYPE, PT_TOUCHPAD};
use windows::core::{Ref, Result, implement};
use winit::dpi::PhysicalPosition;
use winit::event::{MouseScrollDelta, ScrollSource, TouchPhase, WindowEvent};

const VIEWPORT_SIZE: i32 = 1000;

#[derive(Clone)]
pub(super) struct Touchpad {
	window: HWND,
	manager: IDirectManipulationManager,
	update_manager: IDirectManipulationUpdateManager,
	viewport: IDirectManipulationViewport,
	events: Rc<RefCell<Vec<WindowEvent>>>,
	touched: Rc<Cell<bool>>,
}

impl Touchpad {
	pub(super) fn new(window: HWND) -> Result<Self> {
		let events = Rc::new(RefCell::new(Vec::new()));
		let rect = RECT {
			left: 0,
			top: 0,
			right: VIEWPORT_SIZE,
			bottom: VIEWPORT_SIZE,
		};

		unsafe {
			let manager: IDirectManipulationManager = CoCreateInstance(&DirectManipulationManager, None, CLSCTX_INPROC_SERVER)?;
			let update_manager: IDirectManipulationUpdateManager = manager.GetUpdateManager()?;
			let viewport: IDirectManipulationViewport = manager.CreateViewport(None, window)?;

			viewport.ActivateConfiguration(
				DIRECTMANIPULATION_CONFIGURATION_INTERACTION
					| DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
					| DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y
					| DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_INERTIA
					| DIRECTMANIPULATION_CONFIGURATION_RAILS_X
					| DIRECTMANIPULATION_CONFIGURATION_RAILS_Y
					| DIRECTMANIPULATION_CONFIGURATION_SCALING,
			)?;
			viewport.SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)?;
			viewport.SetViewportRect(&rect)?;

			let handler: IDirectManipulationViewportEventHandler = GestureHandler {
				gesture: Cell::new(Gesture::default()),
				events: events.clone(),
			}
			.into();
			viewport.AddEventHandler(Some(window), &handler)?;

			manager.Activate(window)?;
			viewport.Enable()?;
			update_manager.Update(None)?;

			Ok(Self {
				window,
				manager,
				update_manager,
				viewport,
				events,
				touched: Rc::new(Cell::new(false)),
			})
		}
	}

	/// Hands a new contact over to Direct Manipulation if it's on a touchpad. This is the first message of a touchpad gesture.
	pub(super) fn pointer_hit_test(&self, wparam: WPARAM) {
		let pointer_id = (wparam.0 & 0xffff) as u32;
		let mut pointer_type = POINTER_INPUT_TYPE::default();
		if unsafe { GetPointerType(pointer_id, &mut pointer_type) }.is_err() || pointer_type != PT_TOUCHPAD {
			return;
		}

		self.touched.set(true);
		if let Err(error) = unsafe { self.viewport.SetContact(pointer_id) } {
			tracing::error!("Failed to follow a touchpad gesture: {error}");
		}
	}

	/// Advances the gesture and its momentum by a frame, returning the scrolls and pinches since the last one.
	pub(super) fn frame_events(&self) -> Vec<WindowEvent> {
		if self.touched.get()
			&& let Err(error) = unsafe { self.update_manager.Update(None) }
		{
			tracing::error!("Failed to update touchpad gestures: {error}");
		}
		self.events.take()
	}

	pub(super) fn destroy(&self) {
		unsafe {
			let _ = self.viewport.Stop();
			let _ = self.viewport.Abandon();
			let _ = self.manager.Deactivate(self.window);
		}
	}
}

#[implement(IDirectManipulationViewportEventHandler)]
struct GestureHandler {
	gesture: Cell<Gesture>,
	events: Rc<RefCell<Vec<WindowEvent>>>,
}

impl IDirectManipulationViewportEventHandler_Impl for GestureHandler_Impl {
	fn OnViewportStatusChanged(&self, viewport: Ref<IDirectManipulationViewport>, current: DIRECTMANIPULATION_STATUS, previous: DIRECTMANIPULATION_STATUS) -> Result<()> {
		let mut gesture = self.gesture.get();
		gesture.coasting = current == DIRECTMANIPULATION_INERTIA;
		// The fingers landed again while the last gesture still had momentum
		if current == DIRECTMANIPULATION_RUNNING && previous == DIRECTMANIPULATION_INERTIA {
			gesture.pinching = false;
		}
		self.gesture.set(gesture);

		if current != DIRECTMANIPULATION_READY || current == previous {
			return Ok(());
		}

		// Resetting the viewport reports that it's ready once more, with nothing left to reset
		let ended = self.gesture.replace(Gesture::default());
		if ended != Gesture::default() {
			let size = VIEWPORT_SIZE as f32;
			unsafe { viewport.ok()?.ZoomToRect(0., 0., size, size, false)? };
		}
		Ok(())
	}

	fn OnViewportUpdated(&self, _viewport: Ref<IDirectManipulationViewport>) -> Result<()> {
		Ok(())
	}

	fn OnContentUpdated(&self, _viewport: Ref<IDirectManipulationViewport>, content: Ref<IDirectManipulationContent>) -> Result<()> {
		let mut transform = [0.; 6];
		unsafe { content.as_ref().ok_or(E_POINTER)?.GetContentTransform(&mut transform)? };

		let mut gesture = self.gesture.get();
		let event = gesture.follow(transform[0], [transform[4], transform[5]]);
		self.gesture.set(gesture);

		self.events.borrow_mut().extend(event);
		Ok(())
	}
}

/// How far the gesture in progress has moved and scaled the viewport's content.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Gesture {
	scale: f32,
	offset: [f32; 2],
	pinching: bool,
	/// Whether the fingers have lifted and only momentum is left.
	coasting: bool,
}

impl Default for Gesture {
	fn default() -> Self {
		Self {
			scale: 1.,
			offset: [0., 0.],
			pinching: false,
			coasting: false,
		}
	}
}

impl Gesture {
	/// Moves on to the content's new scale and offset, returning the scroll or pinch that led to it.
	fn follow(&mut self, scale: f32, offset: [f32; 2]) -> Option<WindowEvent> {
		if scale <= 0. {
			return None;
		}

		// A pinch may be mistaken for a scroll at first. Once it's a pinch, its movement is only noise.
		self.pinching |= (scale - 1.).abs() > 1e-5;

		let magnification = f64::from(scale / self.scale) - 1.;
		let [x, y] = [0, 1].map(|axis| f64::from(offset[axis] - self.offset[axis]));
		(self.scale, self.offset) = (scale, offset);

		if self.pinching {
			(magnification != 0.).then_some(WindowEvent::PinchGesture {
				device_id: None,
				delta: magnification,
				phase: TouchPhase::Moved,
			})
		} else {
			(x != 0. || y != 0.).then_some(WindowEvent::MouseWheel {
				device_id: None,
				delta: MouseScrollDelta::PixelDelta(PhysicalPosition::new(x, y)),
				phase: TouchPhase::Moved,
				source: if self.coasting { ScrollSource::Momentum } else { ScrollSource::Finger },
			})
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn scrolled(event: Option<WindowEvent>) -> (f64, f64) {
		match event {
			Some(WindowEvent::MouseWheel {
				delta: MouseScrollDelta::PixelDelta(delta),
				..
			}) => (delta.x, delta.y),
			other => panic!("not a scroll: {other:?}"),
		}
	}

	fn pinched(event: Option<WindowEvent>) -> f64 {
		match event {
			Some(WindowEvent::PinchGesture { delta, .. }) => 1. + delta,
			other => panic!("not a pinch: {other:?}"),
		}
	}

	#[test]
	fn a_scroll_reports_the_distance_since_the_last_update() {
		let mut gesture = Gesture::default();
		assert_eq!(scrolled(gesture.follow(1., [0., 0.5])), (0., 0.5));
		assert_eq!(scrolled(gesture.follow(1., [3., 10.5])), (3., 10.));
		assert!(gesture.follow(1., [3., 10.5]).is_none());
	}

	#[test]
	fn a_pinch_reports_magnification_that_multiplies_up_and_ignores_movement() {
		let mut gesture = Gesture::default();
		scrolled(gesture.follow(1., [2., 0.]));

		let zoom = pinched(gesture.follow(1.5, [40., 40.])) * pinched(gesture.follow(2., [90., 90.]));
		assert!((zoom - 2.).abs() < 1e-6);
		assert!(gesture.follow(2., [95., 95.]).is_none());

		let back = pinched(gesture.follow(1., [0., 0.]));
		assert!((back - 0.5).abs() < 1e-6, "still a pinch as it passes its original scale");
	}
}
