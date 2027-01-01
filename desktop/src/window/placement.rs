use winit::dpi::{LogicalPosition, LogicalSize};
use winit::monitor::MonitorHandle;
use winit::window::WindowAttributes;

/// How the window was last left, which it opens with the next time.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct WindowPlacement {
	/// Where the window goes when it isn't maximized, in physical pixels on Windows or logical pixels elsewhere.
	/// Wayland doesn't tell windows where they are.
	pub(crate) position: Option<(i32, i32)>,
	pub(crate) size: Option<(u32, u32)>,
	pub(crate) maximized: bool,
}

impl WindowPlacement {
	/// Without a size no window could have, which some systems crash on.
	pub(crate) fn validated(mut self) -> Self {
		const POSSIBLE_LENGTHS: std::ops::RangeInclusive<u32> = 1..=16_384;

		self.size = self.size.filter(|(width, height)| POSSIBLE_LENGTHS.contains(width) && POSSIBLE_LENGTHS.contains(height));
		self
	}

	/// Leaves the position up to the system if the window would be out of reach there, like on a monitor that's gone.
	pub(crate) fn apply(&self, mut attributes: WindowAttributes, monitors: impl Iterator<Item = MonitorHandle>) -> WindowAttributes {
		attributes = attributes.with_maximized(self.maximized);
		let Some((width, height)) = self.size else { return attributes };
		attributes = attributes.with_surface_size(LogicalSize::new(width, height));

		let Some((x, y)) = self.position else { return attributes };
		let window = Bounds::new(x, y, width as i32, height as i32);
		if monitors.filter_map(monitor_bounds).any(|monitor| window.title_bar_is_reachable(monitor, 1.)) {
			attributes = attributes.with_position(LogicalPosition::new(x, y));
		}
		attributes
	}
}

fn monitor_bounds(monitor: MonitorHandle) -> Option<Bounds> {
	let scale = monitor.scale_factor();
	let position = monitor.position()?.to_logical(scale);
	let size = monitor.current_video_mode()?.size().to_logical(scale);
	Some(Bounds::new(position.x, position.y, size.width, size.height))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Bounds {
	pub(super) x: i32,
	pub(super) y: i32,
	pub(super) width: i32,
	pub(super) height: i32,
}

impl Bounds {
	pub(super) fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
		Self { x, y, width, height }
	}

	/// The part of the title bar that drags the window, which leaves out the window buttons.
	pub(super) fn draggable_strip(self, scale: f64) -> Self {
		const TITLE_BAR_HEIGHT: f64 = 28.;
		const WINDOW_BUTTONS_WIDTH: f64 = 138.;

		Self {
			width: self.width.saturating_sub((WINDOW_BUTTONS_WIDTH * scale) as i32),
			height: (TITLE_BAR_HEIGHT * scale) as i32,
			..self
		}
	}

	/// Whether enough of a window's title bar is on the screen to drag it by.
	pub(super) fn title_bar_is_reachable(self, screen: Self, scale: f64) -> bool {
		const GRABBABLE_WIDTH: f64 = 60.;

		let strip = self.draggable_strip(scale);
		let overlap = |start: i32, length: i32, screen_start: i32, screen_length: i32| {
			let end = start.saturating_add(length).min(screen_start.saturating_add(screen_length));
			end.saturating_sub(start.max(screen_start))
		};
		overlap(strip.x, strip.width, screen.x, screen.width) >= (GRABBABLE_WIDTH * scale) as i32 && overlap(strip.y, strip.height, screen.y, screen.height) >= strip.height / 2
	}

	/// Moves a window from one screen to the same place on another, shrinking it if it doesn't fit there.
	#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
	pub(super) fn moved_between_screens(self, from: Self, to: Self) -> Self {
		let (width, height) = (self.width.min(to.width), self.height.min(to.height));
		Self {
			x: to.x + (self.x - from.x).clamp(0, to.width - width),
			y: to.y + (self.y - from.y).clamp(0, to.height - height),
			width,
			height,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_window_is_reachable_while_its_title_bar_can_be_dragged() {
		let screen = Bounds::new(0, 0, 1920, 1080);
		let reachable = |x, y| Bounds::new(x, y, 1200, 800).title_bar_is_reachable(screen, 1.);

		assert!(reachable(300, 100));
		assert!(reachable(-900, 100), "mostly past the left edge");
		assert!(reachable(300, 1000), "only its top showing");
		assert!(!reachable(-1100, 100), "only its window buttons showing");
		assert!(!reachable(300, -200), "title bar above the top edge");
		assert!(!reachable(300, 1075), "title bar below the bottom edge");
		assert!(!reachable(2000, 100), "on a monitor that's gone");
	}

	#[test]
	fn a_window_moved_to_another_screen_ends_up_wholly_on_it() {
		let (large, small) = (Bounds::new(0, 0, 3840, 2160), Bounds::new(-1920, 0, 1920, 1080));
		assert_eq!(Bounds::new(200, 100, 1200, 800).moved_between_screens(large, small), Bounds::new(-1720, 100, 1200, 800));
		assert_eq!(Bounds::new(2500, 1500, 1200, 800).moved_between_screens(large, small), Bounds::new(-1200, 280, 1200, 800));
		assert_eq!(Bounds::new(0, 0, 3000, 2000).moved_between_screens(large, small), small);
	}

	#[test]
	fn a_size_no_window_could_have_is_forgotten() {
		let sized = |size| WindowPlacement { size, ..Default::default() }.validated().size;
		assert_eq!(sized(Some((1200, 800))), Some((1200, 800)));
		assert_eq!(sized(Some((70_000, 800))), None);
		assert_eq!(sized(Some((1200, 0))), None);
	}
}
