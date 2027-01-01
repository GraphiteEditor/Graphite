//! Keeps a coasting touchpad scroll in what it began in, wherever the pointer goes in the meantime.

use crate::components::editor;
use egui::{Context, Id, Vec2};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
	Canvas,
	Area(Id),
	/// Nothing there could scroll.
	Nowhere,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScrollLatch {
	/// Whether the latest scroll came from momentum, after the fingers lifted.
	coasting: bool,
	target: Option<Target>,
	claimed_this_pass: bool,
	/// Whether the areas have had a pass to take the scroll in since it began coasting.
	offered: bool,
}

impl ScrollLatch {
	/// The latch to begin the next pass with.
	pub(crate) fn next_pass(self) -> Self {
		Self {
			coasting: self.coasting,
			target: self.target.or((self.coasting && self.offered).then_some(Target::Nowhere)),
			claimed_this_pass: false,
			offered: self.coasting,
		}
	}

	/// Takes in a scroll, returning whether it goes to the canvas.
	pub(crate) fn scrolled(&mut self, coasting: bool, over_canvas: bool) -> bool {
		if !coasting {
			self.target = over_canvas.then_some(Target::Canvas);
			self.offered = false;
		}
		self.coasting = coasting;
		self.target == Some(Target::Canvas)
	}

	/// Whether the scroll is locked to the area or to something else, or `None` if it's free to go to what's under the pointer.
	fn locked_to(&self, area: Id) -> Option<bool> {
		self.target.filter(|_| self.coasting).map(|target| target == Target::Area(area))
	}

	fn stop_coasting(&mut self, area: Id) {
		if self.locked_to(area) == Some(true) {
			self.target = Some(Target::Nowhere);
		}
	}

	fn claim(&mut self, area: Id) {
		self.target = Some(Target::Area(area));
		self.claimed_this_pass = true;
	}
}

/// Whether the scroll is locked to the area or to something else, or `None` if it's free to go to what's under the pointer.
pub(crate) fn locked_to(ctx: &Context, area: Id) -> Option<bool> {
	editor::frame(ctx, |frame| frame.scroll_latch.locked_to(area))
}

/// Drops what's left of a coasting scroll in the area, for something else that moves it.
pub(crate) fn stop_coasting(ctx: &Context, area: Id) {
	editor::frame(ctx, |frame| frame.scroll_latch.stop_coasting(area));
}

/// Notes that the area took the scroll, unless one nested in it already has.
pub(crate) fn claim(ctx: &Context, area: Id) {
	editor::frame(ctx, |frame| {
		if !frame.scroll_latch.claimed_this_pass {
			frame.scroll_latch.claim(area);
		}
	});
}

/// The distance to scroll the area by this frame.
pub(crate) fn scroll_delta(ctx: &Context, area: Id, hovered: bool) -> Vec2 {
	let delta = ctx.input(|input| input.smooth_scroll_delta());
	if delta == Vec2::ZERO || !locked_to(ctx, area).unwrap_or(hovered) {
		return Vec2::ZERO;
	}
	claim(ctx, area);
	delta
}

#[cfg(test)]
mod tests {
	use super::*;

	fn area(name: &str) -> Id {
		Id::unique(name)
	}

	#[test]
	fn a_coasting_scroll_stays_in_the_area_it_began_in() {
		let mut latch = ScrollLatch::default();
		latch.scrolled(false, false);
		assert_eq!(latch.locked_to(area("layers")), None, "fingers scroll what's under the pointer");
		latch.claim(area("layers"));

		let mut latch = latch.next_pass();
		assert!(!latch.scrolled(true, true), "the pointer moving over the canvas shouldn't redirect it");
		assert_eq!(latch.locked_to(area("layers")), Some(true));
		assert_eq!(latch.locked_to(area("inspector")), Some(false));

		latch.scrolled(false, false);
		assert_eq!(latch.locked_to(area("inspector")), None, "a new scroll goes to what's under the pointer again");
	}

	#[test]
	fn a_scroll_that_began_in_the_canvas_coasts_there() {
		let mut latch = ScrollLatch::default();
		assert!(latch.scrolled(false, true));
		assert!(latch.next_pass().scrolled(true, false));
	}

	#[test]
	fn a_scroll_that_nothing_took_is_not_picked_up_later() {
		let mut latch = ScrollLatch::default();
		latch.scrolled(false, false);
		latch.scrolled(true, false);

		let latch = latch.next_pass();
		assert_eq!(latch.locked_to(area("layers")), None, "both arrived before any area could take the first");
		assert_eq!(latch.next_pass().locked_to(area("layers")), Some(false));
	}
}
