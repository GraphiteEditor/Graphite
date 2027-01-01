use crate::consts::KEY_TAP_DRIFT_TOLERANCE;
use glam::DVec2;

/// Tells a tap of a key apart from holding it while the pointer moves, for a key that does one thing when tapped and another while held.
/// The hold only takes effect once the pointer moves, so a tap never shows the hold's effect.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TapOrHold {
	#[default]
	Released,
	/// Down with the pointer still where the key was pressed, so releasing it now is a tap.
	Pressed { pointer_at_press: DVec2 },
	/// Down while the pointer moved, or since before the drag began.
	Held,
	/// Down since before the drag, which already acted on it, so it neither taps nor holds until let go.
	Spent,
}

impl TapOrHold {
	/// Starts following the key for a new drag. A key already down counts as held, since a press from before the drag isn't a tap made during it.
	pub fn begin_drag(&mut self, key_down: bool) {
		*self = if key_down { Self::Held } else { Self::Released };
	}

	/// Sets aside a key held since before the drag, for a drag that already acted on it when it began.
	pub fn spend(&mut self) {
		if *self != Self::Released {
			*self = Self::Spent;
		}
	}

	/// Follows the key and pointer as of the latest input, returning true if the key was just released as a tap.
	pub fn update(&mut self, key_down: bool, pointer: DVec2) -> bool {
		match (*self, key_down) {
			(Self::Released, true) => *self = Self::Pressed { pointer_at_press: pointer },
			(Self::Pressed { pointer_at_press }, true) => {
				if pointer.distance(pointer_at_press) > KEY_TAP_DRIFT_TOLERANCE {
					*self = Self::Held;
				}
			}
			// The release is checked against the press too, in case the pointer moved away without an update while the key was down
			(Self::Pressed { pointer_at_press }, false) => {
				*self = Self::Released;
				return pointer.distance(pointer_at_press) <= KEY_TAP_DRIFT_TOLERANCE;
			}
			(Self::Held | Self::Spent, false) => *self = Self::Released,
			(Self::Released, false) | (Self::Held | Self::Spent, true) => {}
		}

		false
	}

	/// Whether the key is down and letting it go now would be a tap.
	pub fn may_be_tap(self) -> bool {
		matches!(self, Self::Pressed { .. })
	}

	/// Whether the hold is in effect, which is once the pointer moves after the key is pressed, unless the key is spent.
	pub fn held(self) -> bool {
		self == Self::Held
	}
}

#[cfg(test)]
mod test {
	use super::TapOrHold;
	use crate::consts::KEY_TAP_DRIFT_TOLERANCE;
	use glam::DVec2;

	#[test]
	fn releasing_without_moving_is_a_tap() {
		let mut key = TapOrHold::default();

		assert!(!key.update(true, DVec2::ZERO));
		assert!(!key.held(), "the hold should wait for the pointer to move");
		assert!(key.update(false, DVec2::ZERO));
	}

	#[test]
	fn drifting_within_the_tolerance_is_still_a_tap() {
		let mut key = TapOrHold::default();

		key.update(true, DVec2::ZERO);
		key.update(true, DVec2::new(KEY_TAP_DRIFT_TOLERANCE, 0.));
		assert!(!key.held());
		assert!(key.update(false, DVec2::new(KEY_TAP_DRIFT_TOLERANCE, 0.)));
	}

	#[test]
	fn moving_while_down_is_a_hold() {
		let mut key = TapOrHold::default();

		key.update(true, DVec2::ZERO);
		key.update(true, DVec2::new(KEY_TAP_DRIFT_TOLERANCE + 1., 0.));
		assert!(key.held());

		// Returning to where the key was pressed keeps the hold
		key.update(true, DVec2::ZERO);
		assert!(key.held());

		assert!(!key.update(false, DVec2::ZERO), "releasing a hold should not count as a tap");
		assert!(!key.held());
	}

	#[test]
	fn releasing_away_from_the_press_is_not_a_tap() {
		let mut key = TapOrHold::default();

		key.update(true, DVec2::ZERO);
		assert!(
			!key.update(false, DVec2::new(KEY_TAP_DRIFT_TOLERANCE + 1., 0.)),
			"a release away from the press should not count as a tap"
		);
	}

	#[test]
	fn a_key_down_before_the_drag_is_held_rather_than_tapped() {
		let mut key = TapOrHold::default();
		key.begin_drag(true);
		assert!(key.held());
		assert!(!key.update(false, DVec2::ZERO));

		// The next press during the same drag can still be a tap
		key.update(true, DVec2::ZERO);
		assert!(key.update(false, DVec2::ZERO));
	}

	#[test]
	fn a_spent_key_neither_holds_nor_taps_until_pressed_again() {
		let mut key = TapOrHold::default();
		key.begin_drag(true);
		key.spend();
		key.update(true, DVec2::new(KEY_TAP_DRIFT_TOLERANCE + 1., 0.));
		assert!(!key.held(), "a spent key should not hold");
		assert!(!key.update(false, DVec2::ZERO), "letting go of a spent key should not count as a tap");

		// Pressed again, it holds as usual
		key.update(true, DVec2::ZERO);
		key.update(true, DVec2::new(KEY_TAP_DRIFT_TOLERANCE + 1., 0.));
		assert!(key.held());
	}
}
