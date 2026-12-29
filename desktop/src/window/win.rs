use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::UI::Input::Ime::{CPS_CANCEL, ImmGetContext, ImmNotifyIME, ImmReleaseContext, NI_COMPOSITIONSTR};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::core::HSTRING;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

use crate::consts::APP_ID;
use crate::event::AppEventScheduler;
use crate::window::{PassedPosition, WindowPlacement};
use crate::wrapper::messages::MouseKeys;

pub(super) struct NativeWindowImpl {
	native_handle: native_handle::NativeWindowHandle,
	mouse_history: mouse_history::MouseHistory,
}

impl super::NativeWindow for NativeWindowImpl {
	fn init() {
		// Attach to parent console if launched from a terminal (no-op otherwise)
		unsafe {
			let _ = AttachConsole(ATTACH_PARENT_PROCESS);
		}

		// Set stable app ID
		let app_id = HSTRING::from(APP_ID);
		unsafe {
			let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok();
			SetCurrentProcessExplicitAppUserModelID(&app_id).ok();
		}
	}

	fn configure(attributes: WindowAttributes, _event_loop: &dyn ActiveEventLoop) -> WindowAttributes {
		attributes
	}

	fn new(window: &dyn Window, app_event_scheduler: AppEventScheduler) -> Self {
		let native_handle = native_handle::NativeWindowHandle::new(window, app_event_scheduler);
		NativeWindowImpl {
			native_handle,
			mouse_history: Default::default(),
		}
	}

	fn can_render(&self) -> bool {
		self.native_handle.can_render()
	}

	fn prepare_fullscreen_change(&self, fullscreen: bool) {
		self.native_handle.prepare_fullscreen_change(fullscreen);
	}

	fn restore_placement(&self, window: &dyn Window, placement: &WindowPlacement) {
		self.native_handle.restore_placement(placement);
		if placement.maximized {
			// Maximizing a hidden window shows it for a moment
			self.native_handle.set_cloaked(true);
			window.set_maximized(true);
			self.native_handle.set_cloaked(false);
		}
	}

	fn placement(&self) -> Option<WindowPlacement> {
		self.native_handle.placement()
	}

	fn touchpad_events(&self) -> Vec<WindowEvent> {
		self.native_handle.touchpad_events()
	}

	fn held_mouse_buttons(&self) -> Option<MouseKeys> {
		Some(self.native_handle.held_mouse_buttons())
	}

	fn cancel_composition(&self) {
		let window = self.native_handle.window();
		unsafe {
			let context = ImmGetContext(window);
			if !context.is_invalid() {
				let _ = ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
				let _ = ImmReleaseContext(window, context);
			}
		}
	}

	fn passed_positions(&self, event: &WindowEvent, button_held: bool) -> Vec<PassedPosition> {
		self.mouse_history.passed_positions(self.native_handle.window(), event, button_held)
	}
}

impl Drop for NativeWindowImpl {
	fn drop(&mut self) {
		self.native_handle.destroy();
	}
}

mod mouse_history;
mod native_handle;
mod touchpad;
