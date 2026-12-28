/// More sizes than the viewport passes through while a frame is drawn, to bound the list if no frames are coming.
const MAX_AWAITED_BOUNDS: usize = 64;

/// The viewport's place in the window, in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ViewportBounds {
	pub(crate) x: f64,
	pub(crate) y: f64,
	pub(crate) width: f64,
	pub(crate) height: f64,
}

impl ViewportBounds {
	/// The size of the frames drawn for these bounds.
	fn frame_size(&self) -> (u32, u32) {
		(self.width.round().max(1.) as u32, self.height.round().max(1.) as u32)
	}
}

/// Places the viewport's latest frame in the window at the bounds it was drawn for.
/// The bounds change at once, like when the rulers come and go, but the first frame drawn for them takes a moment to arrive.
/// Until then, the artwork would jump and stretch if the previous frame were shown at the new bounds.
#[derive(Debug, Default)]
pub(super) struct ViewportPlacement {
	shown: ViewportBounds,
	/// The bounds that arriving frames may be drawn for, from oldest to newest, with one entry per frame size.
	awaited: Vec<ViewportBounds>,
	frame_size: Option<(u32, u32)>,
}

impl ViewportPlacement {
	/// Where in the window to show the latest frame.
	pub(super) fn shown(&self) -> ViewportBounds {
		self.shown
	}

	/// Takes in the viewport's new bounds, returning whether the latest frame moved to them.
	pub(super) fn set_bounds(&mut self, bounds: ViewportBounds) -> bool {
		let size = bounds.frame_size();
		self.awaited.retain(|awaited| awaited.frame_size() != size);
		if self.awaited.len() >= MAX_AWAITED_BOUNDS {
			self.awaited.remove(0);
		}
		self.awaited.push(bounds);

		// A frame that still fits moves along with the viewport
		let fits = self.frame_size.is_none_or(|frame_size| frame_size == size);
		if !fits || self.shown == bounds {
			return false;
		}
		self.shown = bounds;
		true
	}

	pub(super) fn frame_arrived(&mut self, width: u32, height: u32) {
		self.frame_size = Some((width, height));

		if let Some(index) = self.awaited.iter().position(|bounds| bounds.frame_size() == (width, height)) {
			self.awaited.drain(..index);
			self.shown = self.awaited[0];
		} else if let Some(&latest) = self.awaited.last() {
			self.shown = latest;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const WITH_RULERS: ViewportBounds = ViewportBounds {
		x: 49.,
		y: 81.,
		width: 783.,
		height: 583.,
	};
	const WITHOUT_RULERS: ViewportBounds = ViewportBounds {
		x: 32.,
		y: 64.,
		width: 800.,
		height: 600.,
	};

	fn showing_a_frame_with_rulers() -> ViewportPlacement {
		let mut placement = ViewportPlacement::default();
		placement.set_bounds(WITH_RULERS);
		placement.frame_arrived(783, 583);
		placement
	}

	#[test]
	fn a_frame_stays_in_place_until_one_is_drawn_for_the_new_bounds() {
		let mut placement = showing_a_frame_with_rulers();

		assert!(!placement.set_bounds(WITHOUT_RULERS));
		assert_eq!(placement.shown(), WITH_RULERS);

		placement.frame_arrived(783, 583);
		assert_eq!(placement.shown(), WITH_RULERS, "this frame was already being drawn for the previous bounds");

		placement.frame_arrived(800, 600);
		assert_eq!(placement.shown(), WITHOUT_RULERS);
	}

	#[test]
	fn a_frame_moves_along_with_a_viewport_that_keeps_its_size() {
		let mut placement = showing_a_frame_with_rulers();
		let moved = ViewportBounds { x: 149., ..WITH_RULERS };

		assert!(placement.set_bounds(moved));
		assert_eq!(placement.shown(), moved);
	}

	#[test]
	fn each_frame_is_shown_at_its_own_bounds_when_they_change_back_before_it_arrives() {
		let mut placement = showing_a_frame_with_rulers();
		placement.set_bounds(WITHOUT_RULERS);
		placement.set_bounds(WITH_RULERS);

		placement.frame_arrived(800, 600);
		assert_eq!(placement.shown(), WITHOUT_RULERS);
		placement.frame_arrived(783, 583);
		assert_eq!(placement.shown(), WITH_RULERS);
	}

	#[test]
	fn bounds_without_a_frame_yet_apply_at_once() {
		let mut placement = ViewportPlacement::default();
		assert!(placement.set_bounds(WITH_RULERS));
		assert_eq!(placement.shown(), WITH_RULERS);
	}
}
