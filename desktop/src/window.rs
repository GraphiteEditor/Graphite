use crate::consts::APP_NAME;
use crate::event::AppEventScheduler;
use crate::ui::{Cursor, WindowArea};
use crate::wrapper::messages::{MenuItem, MouseKeys};
use crate::wrapper::{WgpuInstance, WgpuSurface};
use rfd::AsyncFileDialog;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use winit::cursor::{CustomCursor, CustomCursorSource};
use winit::dpi::PhysicalPosition;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::monitor::{Fullscreen, MonitorHandle};
use winit::window::{ImeCapabilities, ImeEnableRequest, ImeRequest, ImeRequestData, Window as WinitWindow, WindowAttributes};

/// How many custom cursors are kept to show again. There's no end to the angles and paints that those show, but the system only has room for so many.
const MAX_CUSTOM_CURSORS: usize = 64;

/// Somewhere the pointer was between two of its events.
pub(crate) struct PassedPosition {
	pub(crate) position: PhysicalPosition<f64>,
	/// How long before the latter event the pointer was there.
	pub(crate) age: Duration,
}

pub(crate) trait NativeWindow {
	fn init() {}
	fn configure(attributes: WindowAttributes, event_loop: &dyn ActiveEventLoop) -> WindowAttributes;
	fn new(window: &dyn WinitWindow, app_event_scheduler: AppEventScheduler) -> Self;
	fn can_render(&self) -> bool {
		true
	}
	fn paces_redraws(&self) -> bool {
		false
	}
	fn prepare_fullscreen_change(&self, _fullscreen: bool) {}
	/// Touchpad gestures since the last frame that don't arrive through winit.
	fn touchpad_events(&self) -> Vec<WindowEvent> {
		Vec::new()
	}
	/// Puts the window, while it's still hidden, how it was last left, where its attributes couldn't do so.
	fn restore_placement(&self, _window: &dyn WinitWindow, _placement: &WindowPlacement) {}
	/// How the window is placed, where the system keeps track of that itself.
	fn placement(&self) -> Option<WindowPlacement> {
		None
	}
	/// The positions the mouse passed since the event before this one, if the system merged the moves there into it. Has to be told of every event as it arrives.
	fn passed_positions(&self, _event: &WindowEvent, _button_held: bool) -> Vec<PassedPosition> {
		Vec::new()
	}
	/// The mouse buttons held during the latest move of the mouse, where the system doesn't always report their release.
	fn held_mouse_buttons(&self) -> Option<MouseKeys> {
		None
	}
	/// Drops the text being composed with an input method.
	fn cancel_composition(&self) {}
	fn update_menu(&self, _entries: Vec<MenuItem>) {}
	fn hide(&self) {}
	fn hide_others(&self) {}
	fn show_all(&self) {}
}

mod placement;
pub(crate) use placement::WindowPlacement;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as native;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as native;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as native;

pub(crate) struct Window {
	winit_window: Arc<dyn winit::window::Window>,
	#[allow(dead_code)]
	native_handle: native::NativeWindowImpl,
	custom_cursors: HashMap<CustomCursorSource, CustomCursor>,
	/// How the window was placed as of the last time it was saved, or was about to be maximized or go fullscreen.
	last_placement: WindowPlacement,
	saved_placement: WindowPlacement,
}

impl Window {
	pub(crate) fn init() {
		native::NativeWindowImpl::init();
	}

	pub(crate) fn new(event_loop: &dyn ActiveEventLoop, app_event_scheduler: AppEventScheduler) -> Self {
		let mut attributes = WindowAttributes::default()
			.with_title(APP_NAME)
			.with_min_surface_size(winit::dpi::LogicalSize::new(400, 300))
			.with_surface_size(winit::dpi::LogicalSize::new(1200, 800))
			.with_resizable(true)
			.with_visible(false)
			.with_theme(Some(winit::window::Theme::Dark));

		attributes = native::NativeWindowImpl::configure(attributes, event_loop);

		// On Windows, the window's size as Winit would set it has the frame added that our window doesn't have
		let placement = crate::persist::read_window_placement();
		if !cfg!(target_os = "windows") {
			attributes = placement.apply(attributes, event_loop.available_monitors());
		}

		let winit_window = event_loop.create_window(attributes).unwrap();
		let native_handle = native::NativeWindowImpl::new(winit_window.as_ref(), app_event_scheduler);
		native_handle.restore_placement(winit_window.as_ref(), &placement);

		Self {
			winit_window: winit_window.into(),
			native_handle,
			custom_cursors: HashMap::new(),
			last_placement: placement.clone(),
			saved_placement: placement,
		}
	}

	pub(crate) fn show(&self) {
		self.winit_window.set_visible(true);
		// X11 ignores a window asking to be maximized before it's shown
		if cfg!(target_os = "linux") && self.saved_placement.maximized && !self.is_maximized() {
			self.winit_window.set_maximized(true);
		}
		self.winit_window.focus_window();
	}

	pub(crate) fn request_redraw(&self) {
		self.winit_window.request_redraw();
	}

	pub(crate) fn create_surface(&self, instance: &WgpuInstance) -> WgpuSurface {
		instance.create_surface(self.winit_window.clone()).expect("Failed to create surface")
	}

	pub(crate) fn pre_present_notify(&self) {
		self.winit_window.pre_present_notify();
	}

	pub(crate) fn can_render(&self) -> bool {
		self.native_handle.can_render()
	}

	pub(crate) fn paces_redraws(&self) -> bool {
		self.native_handle.paces_redraws()
	}

	pub(crate) fn surface_size(&self) -> winit::dpi::PhysicalSize<u32> {
		self.winit_window.surface_size()
	}

	pub(crate) fn scale_factor(&self) -> f64 {
		self.winit_window.scale_factor()
	}

	pub(crate) fn minimize(&self) {
		self.winit_window.set_minimized(true);
	}

	pub(crate) fn is_minimized(&self) -> bool {
		self.winit_window.is_minimized().unwrap_or_default()
	}

	pub(crate) fn toggle_maximize(&mut self) {
		if self.is_fullscreen() {
			return;
		}
		self.last_placement = self.placement();
		self.winit_window.set_maximized(!self.winit_window.is_maximized());
	}

	pub(crate) fn is_maximized(&self) -> bool {
		self.winit_window.is_maximized()
	}

	pub(crate) fn toggle_fullscreen(&mut self) {
		let fullscreen = (!self.is_fullscreen()).then_some(Fullscreen::Borderless(None));
		if fullscreen.is_some() {
			self.last_placement = self.placement();
		}
		self.native_handle.prepare_fullscreen_change(fullscreen.is_some());
		self.winit_window.set_fullscreen(fullscreen);
	}

	pub(crate) fn is_fullscreen(&self) -> bool {
		self.winit_window.fullscreen().is_some()
	}

	pub(crate) fn save_placement(&mut self) {
		self.last_placement = self.placement();
		if self.last_placement != self.saved_placement && crate::persist::write_window_placement(&self.last_placement) {
			self.saved_placement = self.last_placement.clone();
		}
	}

	fn placement(&self) -> WindowPlacement {
		if self.is_fullscreen() {
			return self.last_placement.clone();
		}
		if let Some(placement) = self.native_handle.placement() {
			return placement;
		}

		// The size and position it has now aren't those it goes back to
		let maximized = self.is_maximized();
		if maximized || self.is_minimized() {
			return WindowPlacement {
				maximized,
				..self.last_placement.clone()
			};
		}

		let scale = self.scale_factor();
		WindowPlacement {
			position: self.winit_window.outer_position().ok().map(|position| position.to_logical::<i32>(scale).into()),
			size: Some(self.surface_size().to_logical::<u32>(scale).into()),
			maximized,
		}
	}

	pub(crate) fn start_drag(&self) {
		if self.is_fullscreen() {
			return;
		}
		let _ = self.winit_window.drag_window();
	}

	pub(crate) fn focus(&self) {
		self.winit_window.set_minimized(false);
		self.winit_window.focus_window();
	}

	pub(crate) fn hide(&self) {
		self.native_handle.hide();
	}

	pub(crate) fn hide_others(&self) {
		self.native_handle.hide_others();
	}

	pub(crate) fn show_all(&self) {
		self.native_handle.show_all();
	}

	pub(crate) fn set_cursor(&mut self, event_loop: &dyn ActiveEventLoop, cursor: Cursor) {
		let cursor = match cursor {
			Cursor::Icon(cursor_icon) => cursor_icon.into(),
			Cursor::Custom {
				rgba,
				width,
				height,
				hotspot_x,
				hotspot_y,
			} => {
				let Ok(custom_cursor_source) = CustomCursorSource::from_rgba(rgba, width, height, hotspot_x, hotspot_y) else {
					tracing::error!("Invalid custom cursor image");
					return;
				};
				let custom_cursor = match self.custom_cursors.get(&custom_cursor_source).cloned() {
					Some(cursor) => cursor,
					None => {
						if self.custom_cursors.len() >= MAX_CUSTOM_CURSORS {
							self.custom_cursors.clear();
						}
						let Ok(custom_cursor) = event_loop.create_custom_cursor(custom_cursor_source.clone()) else {
							tracing::error!("Failed to create custom cursor");
							return;
						};
						self.custom_cursors.insert(custom_cursor_source, custom_cursor.clone());
						custom_cursor
					}
				};
				custom_cursor.into()
			}
			Cursor::None => {
				self.winit_window.set_cursor_visible(false);
				return;
			}
		};
		self.winit_window.set_cursor_visible(true);
		self.winit_window.set_cursor(cursor);
	}

	pub(crate) fn start_pointer_lock(&self) {
		let _ = self.winit_window.set_cursor_grab(winit::window::CursorGrabMode::Locked);
		self.winit_window.set_cursor_visible(false);
	}

	pub(crate) fn end_pointer_lock(&self) {
		let _ = self.winit_window.set_cursor_grab(winit::window::CursorGrabMode::None);
		self.winit_window.set_cursor_visible(true);
	}

	pub(crate) fn touchpad_events(&self) -> Vec<WindowEvent> {
		self.native_handle.touchpad_events()
	}

	pub(crate) fn passed_positions(&self, event: &WindowEvent, button_held: bool) -> Vec<PassedPosition> {
		self.native_handle.passed_positions(event, button_held)
	}

	/// A file dialog that stays in front of the window and blocks it, except on macOS, where that would attach the dialog to the window as a sheet.
	/// The dialog only has raw handles to the window, so it comes with a share of the window that keeps them valid.
	pub(crate) fn file_dialog(&self) -> (AsyncFileDialog, Arc<dyn WinitWindow>) {
		let dialog = AsyncFileDialog::new();
		let dialog = if cfg!(target_os = "macos") { dialog } else { dialog.set_parent(&*self.winit_window) };
		(dialog, self.winit_window.clone())
	}

	pub(crate) fn held_mouse_buttons(&self) -> Option<MouseKeys> {
		self.native_handle.held_mouse_buttons()
	}

	/// Has input methods compose text at the caret, or keeps them off while there isn't one.
	pub(crate) fn set_text_caret(&self, area: Option<WindowArea>, interrupted: bool) {
		if self.winit_window.ime_capabilities().is_some() && (interrupted || area.is_none()) {
			// Disabling the input method while it composes could deadlock on Windows, as winit then holds a lock that it takes again when the composition ends
			self.native_handle.cancel_composition();
			let _ = self.winit_window.request_ime_update(ImeRequest::Disable);
		}

		let Some(area) = area else { return };
		let data = ImeRequestData::default().with_cursor_area(area.position.into(), area.size.into());
		let request = if self.winit_window.ime_capabilities().is_some() {
			ImeRequest::Update(data)
		} else {
			let Some(enable) = ImeEnableRequest::new(ImeCapabilities::new().with_cursor_area(), data) else {
				return;
			};
			ImeRequest::Enable(enable)
		};
		let _ = self.winit_window.request_ime_update(request);
	}

	pub(crate) fn update_menu(&self, entries: Vec<MenuItem>) {
		self.native_handle.update_menu(entries);
	}

	pub(crate) fn current_monitor(&self) -> Option<MonitorHandle> {
		self.winit_window.current_monitor()
	}
}
