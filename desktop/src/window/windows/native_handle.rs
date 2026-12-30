//! Implements a Windows-specific custom window frame (no titlebar, but native boarder, shadows and resize).
//! Look and feel should be similar to a standard window.
//!
//! Implementation notes:
//! - Windows that don't use standard decorations don't get native resize handles or shadows by default.
//! - We implement resize handles (outside the main window) by creating an invisible "helper" window that
//!   is a little larger than the main window and positioned on top of it. The helper window does hit-testing
//!   and triggers native resize operations on the main window when the user clicks and drags a resize area.
//! - The helper window is a invisible window that never activates, so it doesn't steal focus from the main window.
//! - The main window needs to update the helper window's position and size whenever it moves or resizes.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_XBUTTON1, MK_XBUTTON2};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetFocus, IsWindowEnabled, MAPVK_VSC_TO_VK, MapVirtualKeyW, SetFocus, VK_MENU};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR};
use winit::event::WindowEvent;
use winit::window::Window;

use super::touchpad::Touchpad;
use crate::event::{AppEvent, AppEventScheduler};
use crate::window::WindowPlacement;
use crate::window::placement::Bounds;
use crate::wrapper::messages::MouseKeys;

#[derive(Default)]
struct NativeWindowState {
	can_render: bool,
	can_render_since: Option<Instant>,
}

#[derive(Clone)]
pub(super) struct NativeWindowHandle {
	main: HWND,
	helper: HWND,
	prev_window_message_handler: isize,
	state: Arc<Mutex<NativeWindowState>>,
	touchpad: Option<Touchpad>,
	held_mouse_buttons: Rc<Cell<MouseKeys>>,
	app_event_scheduler: AppEventScheduler,
}
impl NativeWindowHandle {
	pub(super) fn new(window: &dyn Window, app_event_scheduler: AppEventScheduler) -> NativeWindowHandle {
		// Extract Win32 HWND from winit.
		let main = match window.window_handle().expect("No window handle").as_raw() {
			RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as *mut std::ffi::c_void),
			_ => panic!("Not a Win32 window"),
		};

		// Register the invisible helper (resize ring) window class.
		unsafe { ensure_helper_class() };

		// Create the helper as a popup tool window that never activates.
		// WS_EX_NOACTIVATE keeps focus on the main window; WS_EX_TOOLWINDOW hides it from Alt+Tab.
		// https://learn.microsoft.com/windows/win32/winmsg/extended-window-styles
		let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
		let style = WS_POPUP;
		let helper = unsafe {
			CreateWindowExW(
				ex,
				PCWSTR(HELPER_CLASS_NAME.encode_utf16().collect::<Vec<_>>().as_ptr()),
				PCWSTR::null(),
				style,
				0,
				0,
				0,
				0,
				Some(main),
				None,
				None,
				// Pass the main window's HWND to WM_NCCREATE so the helper can store it.
				Some(&main as *const _ as _),
			)
		}
		.expect("CreateWindowExW failed");

		// Subclass the main window.
		// https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwindowlongptra
		let prev_window_message_handler = unsafe { SetWindowLongPtrW(main, GWLP_WNDPROC, main_window_handle_message as *const () as isize) };
		if prev_window_message_handler == 0 {
			let _ = unsafe { DestroyWindow(helper) };
			panic!("SetWindowLongPtrW failed");
		}

		// Without this, touchpad gestures still arrive as coarser mouse wheel messages
		let touchpad = Touchpad::new(main).inspect_err(|error| tracing::error!("Failed to set up touchpad gestures: {error}")).ok();

		let native_handle = NativeWindowHandle {
			main,
			helper,
			prev_window_message_handler,
			state: Arc::new(Mutex::new(NativeWindowState::default())),
			touchpad,
			held_mouse_buttons: Default::default(),
			app_event_scheduler,
		};
		registry::insert(&native_handle);

		// Either window can cover the monitor. Tell the shell before showing them so it keeps the taskbar accessible.
		keep_taskbar_accessible(main);
		keep_taskbar_accessible(helper);

		// Place the helper over the main window and show it without activation.
		unsafe { position_helper(main, helper) };
		let _ = unsafe { ShowWindow(helper, SW_SHOWNOACTIVATE) };

		// DwmExtendFrameIntoClientArea is needed to keep native window frame (but no titlebar).
		// https://learn.microsoft.com/windows/win32/api/dwmapi/nf-dwmapi-dwmextendframeintoclientarea
		// https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute
		let mut boarder_size: u32 = 1;
		let _ = unsafe { DwmGetWindowAttribute(main, DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, &mut boarder_size as *mut _ as *mut _, size_of::<u32>() as u32) };
		let margins = MARGINS {
			cxLeftWidth: 0,
			cxRightWidth: 0,
			cyBottomHeight: 0,
			cyTopHeight: boarder_size as i32,
		};
		let _ = unsafe { DwmExtendFrameIntoClientArea(main, &margins) };

		let hinst: HINSTANCE = unsafe { GetModuleHandleW(None) }.unwrap().into();

		// Set taskbar icon
		if let Ok(big) = unsafe {
			LoadImageW(
				Some(hinst),
				PCWSTR(1usize as *const u16),
				IMAGE_ICON,
				GetSystemMetrics(SM_CXICON),
				GetSystemMetrics(SM_CYICON),
				LR_SHARED,
			)
		} {
			unsafe { SetClassLongPtrW(main, GCLP_HICON, big.0 as isize) };
			unsafe { SendMessageW(main, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(big.0 as isize))) };
		}

		// Set window icon
		if let Ok(small) = unsafe {
			LoadImageW(
				Some(hinst),
				PCWSTR(1usize as *const u16),
				IMAGE_ICON,
				GetSystemMetrics(SM_CXSMICON),
				GetSystemMetrics(SM_CYSMICON),
				LR_SHARED,
			)
		} {
			unsafe { SetClassLongPtrW(main, GCLP_HICONSM, small.0 as isize) };
			unsafe { SendMessageW(main, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(small.0 as isize))) };
		}

		// Force window update
		let _ = unsafe { SetWindowPos(main, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE) };

		unsafe { center_in_work_area(main) };

		native_handle
	}

	pub(super) fn destroy(&self) {
		registry::remove_by_main(self.main);
		let _ = unsafe { RemovePropW(self.main, NON_RUDE_HWND) };
		if let Some(touchpad) = &self.touchpad {
			touchpad.destroy();
		}

		// Undo subclassing and destroy the helper window.
		let _ = unsafe { SetWindowLongPtrW(self.main, GWLP_WNDPROC, self.prev_window_message_handler) };
		if !self.helper.is_invalid() {
			let _ = unsafe { DestroyWindow(self.helper) };
		}
	}

	pub(super) fn prepare_fullscreen_change(&self, fullscreen: bool) {
		// Winit explicitly marks the window fullscreen when entering and returns to the shell's automatic detection when leaving
		if fullscreen {
			let _ = unsafe { RemovePropW(self.main, NON_RUDE_HWND) };
		} else {
			keep_taskbar_accessible(self.main);
		}
	}

	pub(super) fn restore_placement(&self, placement: &WindowPlacement) {
		unsafe { restore_placement(self.main, placement) };
	}

	pub(super) fn placement(&self) -> Option<WindowPlacement> {
		unsafe { placement(self.main) }
	}

	/// Keeps the window from being drawn on the screen even while it's shown.
	pub(super) fn set_cloaked(&self, cloaked: bool) {
		let cloaked = BOOL::from(cloaked);
		let _ = unsafe { DwmSetWindowAttribute(self.main, DWMWA_CLOAK, &cloaked as *const _ as *const _, size_of::<BOOL>() as u32) };
	}

	pub(super) fn window(&self) -> HWND {
		self.main
	}

	/// The mouse buttons held during the latest move of the mouse.
	pub(super) fn held_mouse_buttons(&self) -> MouseKeys {
		self.held_mouse_buttons.get()
	}

	pub(super) fn touchpad_events(&self) -> Vec<WindowEvent> {
		self.touchpad.as_ref().map(Touchpad::frame_events).unwrap_or_default()
	}

	// Rendering should be disabled when window is minimized
	// Rendering also needs to be disabled during minimize and restore animations
	// Reenabling rendering is done after a small delay to account for restore animation
	// TODO: Find a cleaner solution that doesn't depend on a timeout
	pub(super) fn can_render(&self) -> bool {
		let can_render = !unsafe { IsIconic(self.main).into() } && unsafe { IsWindowVisible(self.main).into() };
		let Ok(mut state) = self.state.lock() else {
			tracing::error!("Failed to lock NativeWindowState");
			return true;
		};
		match (can_render, state.can_render, state.can_render_since) {
			(true, false, None) => {
				state.can_render_since = Some(Instant::now());
			}
			(true, false, Some(can_render_since)) if can_render_since.elapsed().as_millis() > 50 => {
				state.can_render = true;
				state.can_render_since = None;
			}
			(false, true, _) => {
				state.can_render = false;
			}
			_ => {}
		}
		state.can_render
	}
}

mod registry {
	use std::cell::RefCell;
	use windows::Win32::Foundation::HWND;

	use super::NativeWindowHandle;

	thread_local! {
		static STORE: RefCell<Vec<NativeWindowHandle>> = RefCell::new(Vec::new());
	}

	pub(super) fn find_by_main(main: HWND) -> Option<NativeWindowHandle> {
		STORE.with_borrow(|vec| vec.iter().find(|h| h.main == main).cloned())
	}
	pub(super) fn remove_by_main(main: HWND) {
		STORE.with_borrow_mut(|vec| {
			vec.retain(|h| h.main != main);
		});
	}
	pub(super) fn insert(handle: &NativeWindowHandle) {
		STORE.with_borrow_mut(|vec| {
			vec.push(handle.clone());
		});
	}
}

const HELPER_CLASS_NAME: &str = "Helper\0";

static HELPER_CLASS_LOCK: OnceLock<u16> = OnceLock::new();
unsafe fn ensure_helper_class() {
	// Register a window class for the invisible resize helper.
	let _ = *HELPER_CLASS_LOCK.get_or_init(|| {
		let class_name: Vec<u16> = HELPER_CLASS_NAME.encode_utf16().collect();
		let wc = WNDCLASSW {
			style: CS_HREDRAW | CS_VREDRAW,
			lpfnWndProc: Some(helper_window_handle_message),
			hInstance: unsafe { GetModuleHandleW(None).unwrap().into() },
			hIcon: HICON::default(),
			hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap() },
			// No painting; the ring is invisible.
			hbrBackground: HBRUSH::default(),
			lpszClassName: PCWSTR(class_name.as_ptr()),
			..Default::default()
		};
		unsafe { RegisterClassW(&wc) }
	});
}

/// Windows sends the character from Alt+numpad on releasing Alt. Winit only associates WM_CHAR with key presses.
fn alt_code_character(wparam: WPARAM, lparam: LPARAM) -> Option<char> {
	let flags = (lparam.0 as u32) >> 16;
	let scan_code = flags & 0xff;
	if flags & KF_UP == 0 || unsafe { MapVirtualKeyW(scan_code, MAPVK_VSC_TO_VK) } != u32::from(VK_MENU.0) {
		return None;
	}

	char::from_u32(wparam.0 as u32).filter(|character| !character.is_control())
}

const WM_CHECK_KEYBOARD_FOCUS: u32 = WM_APP + 1;

// Main window message handler, called on the UI thread for every message the main window receives.
unsafe extern "system" fn main_window_handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
	if msg == WM_NCCALCSIZE && wparam.0 != 0 {
		let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };

		// When maximized, shrink to visible frame so content doesn't extend beyond it.
		if unsafe { IsZoomed(hwnd).as_bool() } && !is_effectively_fullscreen(params.rgrc[0]) {
			let dpi = unsafe { GetDpiForWindow(hwnd) };
			let size = unsafe { GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) };
			let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
			let inset = (size + pad) as i32;

			params.rgrc[0].left += inset;
			params.rgrc[0].top += inset;
			params.rgrc[0].right -= inset;
			params.rgrc[0].bottom -= inset;
		}

		// Return 0 to to tell Windows to skip the default non-client area calculation and drawing.
		return LRESULT(0);
	}

	let Some(handle) = registry::find_by_main(hwnd) else {
		return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
	};

	match msg {
		// Keep the invisible resize helper in sync with moves/resizes/visibility.
		WM_MOVE | WM_MOVING | WM_SIZE | WM_SIZING | WM_WINDOWPOSCHANGED | WM_SHOWWINDOW => {
			if msg == WM_SHOWWINDOW {
				if wparam.0 == 0 {
					let _ = unsafe { ShowWindow(handle.helper, SW_HIDE) };
				} else {
					let _ = unsafe { ShowWindow(handle.helper, SW_SHOWNOACTIVATE) };
				}
			}
			unsafe { position_helper(hwnd, handle.helper) };
		}

		// Clicking elsewhere during launch can leave the window active without keyboard focus.
		// Windows then sends ordinary keystrokes as system keys and beeps. Let activation finish before checking.
		WM_ACTIVATE if wparam.0 as u16 != WA_INACTIVE as u16 => {
			let _ = unsafe { PostMessageW(Some(hwnd), WM_CHECK_KEYBOARD_FOCUS, WPARAM(0), LPARAM(0)) };
		}
		WM_CHECK_KEYBOARD_FOCUS => {
			unsafe {
				if GetForegroundWindow() == hwnd && GetActiveWindow() == hwnd && GetFocus().is_invalid() && IsWindowEnabled(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
					let _ = SetFocus(Some(hwnd));
				}
			}
			return LRESULT(0);
		}

		WM_CHAR => {
			if let Some(character) = alt_code_character(wparam, lparam) {
				handle.app_event_scheduler.schedule(AppEvent::AltCode(character));
				return LRESULT(0);
			}
		}

		WM_MOUSEMOVE => {
			let buttons = [
				(MK_LBUTTON, MouseKeys::LEFT),
				(MK_RBUTTON, MouseKeys::RIGHT),
				(MK_MBUTTON, MouseKeys::MIDDLE),
				(MK_XBUTTON1, MouseKeys::BACK),
				(MK_XBUTTON2, MouseKeys::FORWARD),
			];
			let held = buttons.into_iter().filter(|(flag, _)| wparam.0 as u32 & flag.0 != 0).map(|(_, button)| button);
			handle.held_mouse_buttons.set(held.collect());
		}

		DM_POINTERHITTEST => {
			if let Some(touchpad) = &handle.touchpad {
				touchpad.pointer_hit_test(wparam);
			}
		}

		// If the main window is destroyed, destroy the helper too.
		// Should only be needed if windows forcefully destroys the main window.
		WM_DESTROY => {
			let _ = unsafe { RemovePropW(hwnd, NON_RUDE_HWND) };
			let _ = unsafe { DestroyWindow(handle.helper) };
		}

		_ => {}
	}

	// Ensure the previous window message handler is not null.
	assert_ne!(handle.prev_window_message_handler, 0);

	// Call the previous window message handler, this is a standard subclassing pattern.
	let prev_window_message_handler_fn_ptr: *const () = std::ptr::without_provenance(handle.prev_window_message_handler as usize);
	let prev_window_message_handler_fn = unsafe { std::mem::transmute::<_, _>(prev_window_message_handler_fn_ptr) };
	unsafe { CallWindowProcW(Some(prev_window_message_handler_fn), hwnd, msg, wparam, lparam) }
}

// Helper window message handler, called on the UI thread for every message the helper window receives.
unsafe extern "system" fn helper_window_handle_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
	match msg {
		// Helper window creation, should be the first message that the helper window receives.
		WM_NCCREATE => {
			// Main window HWND is provided when creating the helper window with `CreateWindowExW`
			// Save main window HWND in GWLP_USERDATA so we can extract it later
			let crate_struct = lparam.0 as *const CREATESTRUCTW;
			let create_param = unsafe { (*crate_struct).lpCreateParams as *const HWND };
			unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*create_param).0 as isize) };
			return LRESULT(1);
		}

		// Invisible; no background erase.
		WM_ERASEBKGND => return LRESULT(1),
		WM_NCDESTROY => {
			let _ = unsafe { RemovePropW(hwnd, NON_RUDE_HWND) };
		}

		// Tell windows what resize areas we are hitting, this is used to decide what cursor to show.
		WM_NCHITTEST => {
			let ht = unsafe { calculate_hit(hwnd, lparam) };
			return LRESULT(ht as isize);
		}

		// This starts the system's resize loop for the main window if a resize area is hit.
		// Helper window button down translates to SC_SIZE | WMSZ_* on the main window.
		WM_NCLBUTTONDOWN | WM_NCRBUTTONDOWN | WM_NCMBUTTONDOWN => {
			// Extract the main window's HWND from GWLP_USERDATA that we saved earlier.
			let main_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut std::ffi::c_void;
			let main = HWND(main_ptr);
			if unsafe { IsWindow(Some(main)).as_bool() } {
				let Some(wmsz) = (unsafe { calculate_resize_direction(hwnd, lparam) }) else {
					return LRESULT(0);
				};

				// Ensure that the main window can receive WM_SYSCOMMAND.
				let _ = unsafe { SetForegroundWindow(main) };

				// Start sizing on the main window in the calculated direction. (SC_SIZE + WMSZ_*)
				let _ = unsafe { PostMessageW(Some(main), WM_SYSCOMMAND, WPARAM((SC_SIZE + wmsz) as usize), lparam) };
			}
			return LRESULT(0);
		}

		// Never activate the helper window, allows all inputs that don't hit the resize areas to pass through.
		WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
		_ => {}
	}
	unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// Opt out of the shell's fullscreen detection for windows with a custom frame
// https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-itaskbarlist2-markfullscreenwindow
const NON_RUDE_HWND: PCWSTR = windows::core::w!("NonRudeHWND");

fn keep_taskbar_accessible(hwnd: HWND) {
	let enabled = HANDLE(std::ptr::without_provenance_mut(1));
	if let Err(error) = unsafe { SetPropW(hwnd, NON_RUDE_HWND, Some(enabled)) } {
		tracing::warn!("Failed to keep the taskbar accessible: {error}");
	}
}

// Center the window in the part of the monitor the taskbar leaves free, shrinking it if it doesn't fit there.
unsafe fn center_in_work_area(main: HWND) {
	let mut rect = RECT::default();
	if unsafe { GetWindowRect(main, &mut rect) }.is_err() {
		return;
	}
	let Some(monitor_info) = monitor_info(unsafe { MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST) }) else {
		return;
	};
	let work_area = monitor_info.rcWork;

	let (work_width, work_height) = (work_area.right - work_area.left, work_area.bottom - work_area.top);
	// Leaves room for the resize band, without which a window filling the monitor would also count as fullscreen
	let width = (rect.right - rect.left).min(work_width - RESIZE_BAND_THICKNESS * 2);
	let height = (rect.bottom - rect.top).min(work_height - RESIZE_BAND_THICKNESS * 2);
	let x = work_area.left + (work_width - width) / 2;
	let y = work_area.top + (work_height - height) / 2;

	let _ = unsafe { SetWindowPos(main, None, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE) };
}

// Places the still hidden window where it goes when it isn't maximized.
unsafe fn restore_placement(main: HWND, placement: &WindowPlacement) {
	let (Some((x, y)), Some((width, height))) = (placement.position, placement.size) else { return };
	let window = Bounds::new(x, y, width as i32, height as i32);

	// Moving to a monitor of another scale resizes the window, which the second time undoes
	for _ in 0..2 {
		if let Err(error) = unsafe { SetWindowPos(main, None, window.x, window.y, window.width, window.height, SWP_NOZORDER | SWP_NOACTIVATE) } {
			tracing::error!("Failed to restore the window placement: {error}");
		}
	}

	// The monitor it was on may be gone, or have changed its resolution
	let scale = f64::from(unsafe { GetDpiForWindow(main) }) / f64::from(USER_DEFAULT_SCREEN_DPI);
	let title_bar = rect(window.draggable_strip(scale));
	let monitor = monitor_info(unsafe { MonitorFromRect(&title_bar, MONITOR_DEFAULTTONEAREST) });
	if !monitor.is_some_and(|monitor| window.title_bar_is_reachable(bounds(monitor.rcWork), scale)) {
		unsafe { center_in_work_area(main) };
	}
}

unsafe fn placement(main: HWND) -> Option<WindowPlacement> {
	let mut window_placement = WINDOWPLACEMENT {
		length: size_of::<WINDOWPLACEMENT>() as u32,
		..Default::default()
	};
	unsafe { GetWindowPlacement(main, &mut window_placement) }.ok()?;

	let minimized = window_placement.showCmd == SW_SHOWMINIMIZED.0 as u32;
	let maximized = window_placement.showCmd == SW_SHOWMAXIMIZED.0 as u32 || (minimized && window_placement.flags.contains(WPF_RESTORETOMAXIMIZED));

	let window = if minimized || maximized {
		unsafe { normal_bounds(main, window_placement.rcNormalPosition, maximized) }?
	} else {
		// A snapped window's normal position is where it was before being snapped
		let mut window = RECT::default();
		unsafe { GetWindowRect(main, &mut window) }.ok()?;
		bounds(window)
	};

	Some(WindowPlacement {
		position: Some((window.x, window.y)),
		size: Some((window.width.try_into().ok()?, window.height.try_into().ok()?)),
		maximized,
	})
}

// Where a minimized or maximized window goes back to, on the monitor it's maximized on.
unsafe fn normal_bounds(main: HWND, normal_position: RECT, maximized: bool) -> Option<Bounds> {
	// This position is given relative to the part of the monitor that the taskbar leaves free
	let from = monitor_info(unsafe { MonitorFromRect(&normal_position, MONITOR_DEFAULTTONEAREST) })?;
	let mut window = bounds(normal_position);
	window.x += from.rcWork.left - from.rcMonitor.left;
	window.y += from.rcWork.top - from.rcMonitor.top;

	// Dragging the window to the top of another monitor maximizes it there, but leaves this position on the monitor it came from
	let to = monitor_info(unsafe { MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST) })?;
	if maximized && to.rcMonitor != from.rcMonitor {
		window = window.moved_between_screens(bounds(from.rcWork), bounds(to.rcWork));
	}
	Some(window)
}

fn bounds(rect: RECT) -> Bounds {
	Bounds::new(rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top)
}

fn rect(bounds: Bounds) -> RECT {
	RECT {
		left: bounds.x,
		top: bounds.y,
		right: bounds.x.saturating_add(bounds.width),
		bottom: bounds.y.saturating_add(bounds.height),
	}
}

const RESIZE_BAND_THICKNESS: i32 = 8;

// Position the helper window to match the main window's location and size (plus the resize band size).
unsafe fn position_helper(main: HWND, helper: HWND) {
	let mut r = RECT::default();
	let _ = unsafe { GetWindowRect(main, &mut r) };

	// A maximized or fullscreen window has no edges to drag, and without a band the helper's region is empty and takes no input
	let resizable = !unsafe { IsZoomed(main) }.as_bool() && !is_effectively_fullscreen(r);
	let band = if resizable { RESIZE_BAND_THICKNESS } else { 0 };

	let x = r.left - band;
	let y = r.top - band;
	let w = (r.right - r.left) + band * 2;
	let h = (r.bottom - r.top) + band * 2;

	let _ = unsafe { SetWindowPos(helper, Some(main), x, y, w, h, SWP_NOACTIVATE | SWP_NOSENDCHANGING) };

	let outer = unsafe { CreateRectRgn(0, 0, w, h) };
	let inner = unsafe { CreateRectRgn(band, band, w - band, h - band) };
	let _ = unsafe { CombineRgn(Some(outer), Some(outer), Some(inner), RGN_DIFF) };
	let _ = unsafe { DeleteObject(inner.into()) };
	if unsafe { SetWindowRgn(helper, Some(outer), false) } == 0 {
		let _ = unsafe { DeleteObject(outer.into()) };
	}
}

unsafe fn calculate_hit(helper: HWND, lparam: LPARAM) -> u32 {
	let x = (lparam.0 & 0xFFFF) as i16 as i32;
	let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;

	let mut r = RECT::default();
	let _ = unsafe { GetWindowRect(helper, &mut r) };

	let on_top = y < (r.top + RESIZE_BAND_THICKNESS) as i32;
	let on_right = x >= (r.right - RESIZE_BAND_THICKNESS) as i32;
	let on_bottom = y >= (r.bottom - RESIZE_BAND_THICKNESS) as i32;
	let on_left = x < (r.left + RESIZE_BAND_THICKNESS) as i32;

	match (on_top, on_right, on_bottom, on_left) {
		(true, _, _, true) => HTTOPLEFT,
		(true, true, _, _) => HTTOPRIGHT,
		(_, true, true, _) => HTBOTTOMRIGHT,
		(_, _, true, true) => HTBOTTOMLEFT,
		(true, _, _, _) => HTTOP,
		(_, true, _, _) => HTRIGHT,
		(_, _, true, _) => HTBOTTOM,
		(_, _, _, true) => HTLEFT,
		_ => HTTRANSPARENT as u32,
	}
}

unsafe fn calculate_resize_direction(helper: HWND, lparam: LPARAM) -> Option<u32> {
	match unsafe { calculate_hit(helper, lparam) } {
		HTLEFT => Some(WMSZ_LEFT),
		HTRIGHT => Some(WMSZ_RIGHT),
		HTTOP => Some(WMSZ_TOP),
		HTBOTTOM => Some(WMSZ_BOTTOM),
		HTTOPLEFT => Some(WMSZ_TOPLEFT),
		HTTOPRIGHT => Some(WMSZ_TOPRIGHT),
		HTBOTTOMLEFT => Some(WMSZ_BOTTOMLEFT),
		HTBOTTOMRIGHT => Some(WMSZ_BOTTOMRIGHT),
		_ => None,
	}
}

// Check if the rect is effectively fullscreen, meaning it would cover the entire monitor.
// We need to use this heuristic because Windows doesn't provide a way to check for fullscreen state.
fn is_effectively_fullscreen(rect: RECT) -> bool {
	let Some(monitor_info) = monitor_info(unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) }) else {
		return false;
	};

	// Allow a tiny tolerance for DPI / rounding issues
	const EPS: i32 = 1;
	(rect.left - monitor_info.rcMonitor.left).abs() <= EPS
		&& (rect.top - monitor_info.rcMonitor.top).abs() <= EPS
		&& (rect.right - monitor_info.rcMonitor.right).abs() <= EPS
		&& (rect.bottom - monitor_info.rcMonitor.bottom).abs() <= EPS
}

fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
	let mut monitor_info = MONITORINFO {
		cbSize: std::mem::size_of::<MONITORINFO>() as u32,
		..Default::default()
	};
	unsafe { GetMonitorInfoW(monitor, &mut monitor_info) }.as_bool().then_some(monitor_info)
}

#[cfg(test)]
mod tests {
	use super::*;
	use windows::core::w;

	#[test]
	fn only_characters_sent_on_releasing_alt_are_alt_codes() {
		// WM_CHAR from Alt+0169, with Alt's scan code and the previous and released key state bits.
		let alt_up = LPARAM(0xc038_0001_u32 as i32 as isize);
		assert_eq!(alt_code_character(WPARAM('©' as usize), alt_up), Some('©'));
		assert_eq!(alt_code_character(WPARAM('a' as usize), LPARAM(0x001e_0001)), None);
		assert_eq!(alt_code_character(WPARAM(0), alt_up), None);
	}

	#[test]
	fn a_window_is_restored_hidden_to_where_it_was_unless_that_is_out_of_reach() {
		let (x, y, width, height) = (120, 90, 700, 500);
		let main = unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), w!("STATIC"), None, WS_OVERLAPPEDWINDOW, 0, 0, 300, 200, None, None, None, None) }.unwrap();
		let at = |position: (i32, i32)| WindowPlacement {
			position: Some(position),
			size: Some((width, height)),
			maximized: false,
		};

		unsafe { restore_placement(main, &at((x, y))) };
		assert_eq!(unsafe { placement(main) }, Some(at((x, y))));
		assert!(!unsafe { IsWindowVisible(main) }.as_bool());

		// Where nothing is remembered, it stays where it is
		unsafe { restore_placement(main, &WindowPlacement::default()) };
		assert_eq!(unsafe { placement(main) }, Some(at((x, y))));

		// Windows only moves a window by itself when none of it would show, while this one's title bar alone is out of reach
		unsafe { restore_placement(main, &at((x, -300))) };
		let moved = unsafe { placement(main) }.unwrap().position.unwrap();
		let work_area = monitor_info(unsafe { MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST) }).unwrap().rcWork;
		assert!(moved.1 >= work_area.top, "{moved:?}");

		let _ = unsafe { DestroyWindow(main) };
	}
}
