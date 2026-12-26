#[derive(Clone, Copy)]
pub(crate) struct Member<G> {
	pub group: G,
	pub state: bool,
}

#[derive(Clone)]
pub(crate) struct DragToggle<T, G> {
	pressed: Option<Pressed<T, G>>,
	suppress_next_click_from_source: Option<T>,
}

#[derive(Clone)]
struct Pressed<T, G> {
	group: G,
	source: T,
	starting_state: bool,
	visited: Vec<T>,
	engaged: bool,
}

impl<T, G> Default for DragToggle<T, G> {
	fn default() -> Self {
		Self {
			pressed: None,
			suppress_next_click_from_source: None,
		}
	}
}

impl<T: Copy + PartialEq, G: Copy + PartialEq> DragToggle<T, G> {
	pub(crate) fn active_group(&self) -> Option<G> {
		self.pressed.as_ref().map(|pressed| pressed.group)
	}

	pub(crate) fn press(&mut self, target: T, member: Option<Member<G>>) -> bool {
		self.suppress_next_click_from_source = None;
		let Some(member) = member else { return false };
		self.pressed = Some(Pressed {
			group: member.group,
			source: target,
			starting_state: member.state,
			visited: Vec::new(),
			engaged: false,
		});
		true
	}

	/// Engages on the press itself, rather than once the pointer reaches another member. The caller toggles the source.
	pub(crate) fn press_engaged(&mut self, target: T, member: Member<G>) {
		self.press(target, Some(member));
		if let Some(pressed) = &mut self.pressed {
			pressed.engaged = true;
			pressed.visited.push(target);
		}
	}

	pub(crate) fn engaged(&self) -> bool {
		self.pressed.as_ref().is_some_and(|pressed| pressed.engaged)
	}

	pub(crate) fn enter(&mut self, target: T, member: impl Fn(T) -> Option<Member<G>>) -> Vec<T> {
		let mut clicks = Vec::new();
		let Some(pressed) = &mut self.pressed else { return clicks };
		let Some(entered) = member(target).filter(|entered| entered.group == pressed.group) else {
			return clicks;
		};

		if target == pressed.source || pressed.visited.contains(&target) {
			return clicks;
		}

		if !pressed.engaged {
			pressed.engaged = true;
			pressed.visited.push(pressed.source);
			if member(pressed.source).is_some_and(|source| source.state == pressed.starting_state) {
				clicks.push(pressed.source);
			}
		}

		if entered.state == pressed.starting_state {
			pressed.visited.push(target);
			clicks.push(target);
		}
		clicks
	}

	pub(crate) fn release(&mut self) -> bool {
		let Some(pressed) = self.pressed.take() else { return false };
		if pressed.engaged {
			self.suppress_next_click_from_source = Some(pressed.source);
		}
		pressed.engaged
	}

	pub(crate) fn cancel(&mut self) -> bool {
		self.pressed.take().is_some_and(|pressed| pressed.engaged)
	}

	pub(crate) fn take_suppressed(&mut self, target: T) -> bool {
		self.suppress_next_click_from_source.take() == Some(target)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_press_that_engages_at_once_toggles_each_matching_member_the_pointer_enters_once() {
		let mut toggle = DragToggle::default();
		let buttons = states([true, false, true]);

		toggle.press_engaged(0, buttons(0).unwrap());
		assert!(toggle.engaged());
		assert!(toggle.enter(0, &buttons).is_empty(), "the press already toggled the source");
		assert!(toggle.enter(1, &buttons).is_empty(), "it was already hidden");
		assert_eq!(toggle.enter(2, &buttons), [2]);
		assert!(toggle.enter(2, &buttons).is_empty());
		assert!(toggle.release());
	}

	const GROUP: u8 = 0;

	fn states(visible: [bool; 3]) -> impl Fn(usize) -> Option<Member<u8>> {
		move |button| visible.get(button).map(|&state| Member { group: GROUP, state })
	}

	#[test]
	fn a_press_without_crossing_to_a_sibling_stays_a_plain_click() {
		let mut toggle = DragToggle::default();
		let member = states([true, true, true]);
		assert!(toggle.press(0, member(0)));
		assert_eq!(toggle.enter(0, &member), Vec::<usize>::new());
		assert!(!toggle.engaged());
		assert!(!toggle.release());
		assert!(!toggle.take_suppressed(0));
	}

	#[test]
	fn a_canceled_press_ends_the_engaged_gesture_without_suppressing_a_click() {
		let mut toggle = DragToggle::default();
		let member = states([true, true, true]);
		assert!(toggle.press(0, member(0)));
		assert_eq!(toggle.enter(1, &member), vec![0, 1]);
		assert!(toggle.engaged());
		assert!(toggle.cancel());
		assert!(!toggle.engaged());
		assert!(!toggle.take_suppressed(0));
	}

	#[test]
	fn crossing_flips_the_source_and_the_siblings_still_in_its_starting_state() {
		let mut toggle = DragToggle::default();
		let member = states([true, false, true]);
		assert!(toggle.press(0, member(0)));
		assert_eq!(toggle.active_group(), Some(GROUP));
		assert_eq!(toggle.enter(1, &member), vec![0]);
		assert!(toggle.engaged());
		assert_eq!(toggle.enter(2, &member), vec![2]);
		assert_eq!(toggle.enter(2, &member), Vec::<usize>::new());
		assert!(toggle.release());
		assert_eq!(toggle.active_group(), None);
		assert!(toggle.take_suppressed(0));
		assert!(!toggle.take_suppressed(0));
	}
}
