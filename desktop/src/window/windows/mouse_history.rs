//! Recovers the positions lost when Windows merges the mouse moves that wait for the app into one.

use std::cell::Cell;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::UI::Input::KeyboardAndMouse::{GMMP_USE_DISPLAY_POINTS, GetMouseMovePointsEx, MOUSEMOVEPOINT};
use windows::Win32::UI::WindowsAndMessaging::GetMessageTime;
use winit::dpi::PhysicalPosition;
use winit::event::{ButtonSource, PointerSource, WindowEvent};

use crate::window::PassedPosition;

/// The number of points that Windows remembers.
const HISTORY_LENGTH: usize = 64;

/// A point on the screen in physical pixels, and when the mouse was there in the milliseconds of Windows' tick count, which wraps around every 49.7 days.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MousePoint {
	x: i32,
	y: i32,
	time: u32,
}

#[derive(Default)]
pub(super) struct MouseHistory {
	latest: Cell<Option<MousePoint>>,
}

impl MouseHistory {
	/// Notes a mouse event, giving the positions passed since the one before it if it's a move with a button held, oldest first.
	pub(super) fn passed_positions(&self, window: HWND, event: &WindowEvent, button_held: bool) -> Vec<PassedPosition> {
		let (position, moved) = match event {
			WindowEvent::PointerMoved {
				position,
				source: PointerSource::Mouse,
				..
			} => (position, true),
			WindowEvent::PointerButton {
				position,
				button: ButtonSource::Mouse(_),
				..
			} => (position, false),
			_ => return Vec::new(),
		};

		let mut on_screen = POINT {
			x: position.x as i32,
			y: position.y as i32,
		};
		if !unsafe { ClientToScreen(window, &mut on_screen) }.as_bool() {
			return Vec::new();
		}
		let current = MousePoint {
			x: on_screen.x,
			y: on_screen.y,
			time: unsafe { GetMessageTime() } as u32,
		};

		let previous = self.latest.replace(Some(current));
		let Some(previous) = previous.filter(|_| moved && button_held) else { return Vec::new() };

		let history = history_up_to(current);
		let Some(newest) = history.first() else { return Vec::new() };
		passed_points(&history, previous)
			.into_iter()
			.filter_map(|point| {
				let mut in_window = POINT { x: point.x, y: point.y };
				unsafe { ScreenToClient(window, &mut in_window) }.as_bool().then(|| PassedPosition {
					position: PhysicalPosition::new(in_window.x, in_window.y).cast(),
					age: Duration::from_millis(milliseconds_between(point.time, newest.time).max(0) as u64),
				})
			})
			.collect()
	}
}

/// The points the mouse passed, newest first and starting with the given one, or none if Windows doesn't remember it.
fn history_up_to(point: MousePoint) -> Vec<MousePoint> {
	let find = |time: u32| {
		// Windows only looks for coordinates of 16 bits, which those left of or above the main monitor have to be wrapped into
		let point = MOUSEMOVEPOINT {
			x: point.x & 0xffff,
			y: point.y & 0xffff,
			time,
			dwExtraInfo: 0,
		};
		let mut history = [MOUSEMOVEPOINT::default(); HISTORY_LENGTH];
		let count = unsafe { GetMouseMovePointsEx(size_of::<MOUSEMOVEPOINT>() as u32, &point, &mut history, GMMP_USE_DISPLAY_POINTS) };
		usize::try_from(count).ok().map(|count| history.into_iter().take(count).map(mouse_point).collect::<Vec<_>>())
	};

	// Without a time, Windows gives the latest point with those coordinates
	find(point.time).or_else(|| find(0)).unwrap_or_default()
}

/// Turns the 16-bit coordinates Windows gives back into signed ones.
fn mouse_point(point: MOUSEMOVEPOINT) -> MousePoint {
	let signed = |coordinate: i32| i32::from(coordinate as i16);
	MousePoint {
		x: signed(point.x),
		y: signed(point.y),
		time: point.time,
	}
}

/// The points strictly between the previous event's and the first of the history, oldest first.
fn passed_points(history: &[MousePoint], previous: MousePoint) -> Vec<MousePoint> {
	let since_previous = |point: &&MousePoint| match milliseconds_between(previous.time, point.time) {
		// Several points can share a tick
		0 => (point.x, point.y) != (previous.x, previous.y),
		elapsed => elapsed > 0,
	};

	let mut passed: Vec<_> = history.iter().skip(1).take_while(since_previous).copied().collect();
	passed.reverse();
	passed
}

/// The time from one tick count to another, even if the count wrapped around in between.
fn milliseconds_between(from: u32, to: u32) -> i32 {
	to.wrapping_sub(from) as i32
}

#[cfg(test)]
mod tests {
	use super::*;

	fn point(x: i32, time: u32) -> MousePoint {
		MousePoint { x, y: 0, time }
	}

	#[test]
	fn only_the_points_since_the_previous_event_are_passed_oldest_first() {
		let history = [point(50, 130), point(40, 120), point(30, 110), point(20, 100), point(10, 90)];
		assert_eq!(passed_points(&history, point(20, 100)), [point(30, 110), point(40, 120)]);
		assert!(passed_points(&history, point(40, 120)).is_empty(), "nothing was merged");
		assert_eq!(
			passed_points(&history, point(20, 105)),
			[point(30, 110), point(40, 120)],
			"after a press where the mouse had come to rest"
		);
	}

	#[test]
	fn points_that_share_a_tick_with_the_previous_event_are_told_apart_by_where_they_are() {
		let history = [point(50, 116), point(40, 100), point(30, 100), point(20, 100)];
		assert_eq!(passed_points(&history, point(30, 100)), [point(40, 100)]);
	}

	#[test]
	fn the_tick_count_may_wrap_around_between_points() {
		let history = [point(40, 5), point(30, 1), point(20, u32::MAX - 3), point(10, u32::MAX - 9)];
		assert_eq!(passed_points(&history, point(10, u32::MAX - 9)), [point(20, u32::MAX - 3), point(30, 1)]);
		assert_eq!(milliseconds_between(u32::MAX - 3, 5), 9);
	}

	#[test]
	fn points_left_of_the_main_monitor_come_back_negative() {
		let given = MOUSEMOVEPOINT {
			x: 65_536 - 200,
			y: 300,
			time: 1,
			dwExtraInfo: 0,
		};
		assert_eq!(mouse_point(given), MousePoint { x: -200, y: 300, time: 1 });
	}
}
