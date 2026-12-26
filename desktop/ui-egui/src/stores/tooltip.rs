use crate::input::Translated;
use egui::Id;
use epaint::Pos2;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
const SHOW_TOOLTIP_DELAY: f64 = 0.5;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TooltipContent {
	pub label: String,
	pub description: String,
	pub code: String,
	pub shortcut: Option<ActionShortcut>,
	/// Tells apart elements that may have identical tooltips and be scrolled to beneath a pointer at rest.
	pub source: Option<Id>,
}

impl TooltipContent {
	pub(crate) fn new(label: &str, description: &str, shortcut: &Option<ActionShortcut>) -> Self {
		Self {
			label: label.to_string(),
			description: description.to_string(),
			code: String::new(),
			shortcut: shortcut.clone(),
			source: None,
		}
	}

	pub(crate) fn is_empty(&self) -> bool {
		self.label.is_empty() && self.description.is_empty() && self.code.is_empty() && self.shortcut.is_none()
	}
}

#[derive(Default)]
pub(crate) struct TooltipStore {
	pub shift_click_shortcut: Option<ActionShortcut>,
	pub alt_click_shortcut: Option<ActionShortcut>,
	pub click_shortcut: Option<ActionShortcut>,
	pub fullscreen_shortcut: Option<ActionShortcut>,

	pub element: Option<TooltipContent>,
	pub visible_at: Option<Pos2>,
	pub deadline: Option<(f64, Pos2)>,
	dismissed: bool,
	latest_move: Option<Pos2>,
	latest_mouse_move: Option<(Pos2, bool)>,
}

impl TooltipStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::SendShortcutShiftClick { shortcut } => self.shift_click_shortcut = shortcut,
			FrontendMessage::SendShortcutAltClick { shortcut } => self.alt_click_shortcut = shortcut,
			FrontendMessage::SendShortcutClick { shortcut } => self.click_shortcut = shortcut,
			FrontendMessage::SendShortcutFullscreen { shortcut, shortcut_mac } => self.fullscreen_shortcut = if cfg!(target_os = "macos") { shortcut_mac } else { shortcut },
			message => return Some(message),
		}
		None
	}

	pub(crate) fn handle(&mut self, event: &Translated, time: f64) {
		match event {
			Translated::PointerMoved { position, buttons, .. } => self.pointer_moved(*position, !buttons.is_empty(), time),
			Translated::PointerPressed { .. } | Translated::PointerLeft | Translated::Key { down: true, .. } | Translated::Scrolled { .. } | Translated::CanvasScrolled => self.close(),
			Translated::PointerReleased { .. } | Translated::Key { down: false, .. } => {}
		}
	}

	pub(crate) fn pointer_moved(&mut self, position: Pos2, buttons_held: bool, time: f64) {
		self.visible_at = None;
		self.latest_move = (!buttons_held).then_some(position);
		self.latest_mouse_move = Some((position, buttons_held));
		self.deadline = (!buttons_held && !self.dismissed).then_some((time + SHOW_TOOLTIP_DELAY, position));
	}

	pub(crate) fn retarget(&mut self, time: f64) {
		self.visible_at = None;
		self.deadline = match self.latest_mouse_move {
			Some((position, false)) => Some((time + SHOW_TOOLTIP_DELAY, position)),
			_ => None,
		};
	}

	pub(crate) fn close(&mut self) {
		self.visible_at = None;
		self.deadline = None;
		self.latest_move = None;
		self.latest_mouse_move = None;
		self.dismissed = true;
	}

	pub(crate) fn update(&mut self, element: Option<TooltipContent>, time: f64) -> Option<f64> {
		if element != self.element {
			self.element = element;
			self.dismissed = false;
			self.visible_at = None;
			if self.deadline.is_none()
				&& let Some(position) = self.latest_move
			{
				self.deadline = Some((time + SHOW_TOOLTIP_DELAY, position));
			}
		}
		self.latest_move = None;
		self.tick(time);
		self.deadline.map(|(deadline, _)| deadline)
	}

	pub(crate) fn tick(&mut self, time: f64) {
		if let Some((deadline, position)) = self.deadline
			&& time >= deadline
		{
			self.deadline = None;
			if self.element.is_some() {
				self.visible_at = Some(position);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use epaint::pos2;
	use graphite_desktop_ui_types::MouseButton;
	use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
	use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;

	fn moved(x: f32, buttons: MouseKeys) -> Translated {
		Translated::PointerMoved {
			position: pos2(x, 10.),
			buttons,
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		}
	}

	#[test]
	fn the_tooltip_shows_once_the_pointer_has_rested_for_the_delay() {
		let mut store = TooltipStore::default();
		store.handle(&moved(10., MouseKeys::empty()), 1.);
		let element = || Some(TooltipContent::new("Label", "", &None));
		assert_eq!(store.update(element(), 1.), Some(1. + SHOW_TOOLTIP_DELAY));
		assert_eq!(store.update(element(), 1.4), Some(1. + SHOW_TOOLTIP_DELAY));
		assert_eq!(store.visible_at, None);
		assert_eq!(store.update(element(), 1.5), None);
		assert_eq!(store.visible_at, Some(pos2(10., 10.)));
	}

	#[test]
	fn after_scrolling_a_tooltip_shows_again_only_for_another_element_though_it_reads_the_same() {
		let shows_after_scrolling_to = |row: u64| {
			let element = |row: u64| {
				Some(TooltipContent {
					source: Some(Id::unique(row)),
					..TooltipContent::new("Hide", "", &None)
				})
			};
			let mut store = TooltipStore::default();
			store.handle(&moved(10., MouseKeys::empty()), 0.);
			store.update(element(1), 0.);
			store.update(element(1), SHOW_TOOLTIP_DELAY);
			assert!(store.visible_at.is_some());

			store.handle(
				&Translated::Scrolled {
					position: pos2(10., 10.),
					x: 0.,
					y: 33.,
					coasting: false,
					buttons: MouseKeys::empty(),
					modifiers: ModifierKeys::empty(),
				},
				1.,
			);
			assert_eq!(store.update(element(row), 1.), None, "the pointer hasn't moved");
			store.handle(&moved(11., MouseKeys::empty()), 1.);
			store.update(element(row), 1.);
			store.update(element(row), 1. + SHOW_TOOLTIP_DELAY);
			store.visible_at.is_some()
		};
		assert!(shows_after_scrolling_to(2));
		assert!(!shows_after_scrolling_to(1));
	}

	#[test]

	fn scrolling_the_canvas_hides_the_tooltip_until_the_pointer_moves() {
		let mut store = TooltipStore::default();
		let element = |label: &str| Some(TooltipContent::new(label, "", &None));
		store.handle(&moved(10., MouseKeys::empty()), 0.);
		store.update(element("Node"), 0.);
		store.update(element("Node"), SHOW_TOOLTIP_DELAY);
		assert!(store.visible_at.is_some());

		store.handle(&Translated::CanvasScrolled, 1.);
		assert_eq!(store.visible_at, None);
		store.retarget(1.);
		assert_eq!(store.update(element("Other node"), 1.), None, "scrolled under the pointer");
		store.handle(&moved(11., MouseKeys::empty()), 2.);
		assert!(store.update(element("Other node"), 2.).is_some());
	}

	#[test]
	fn the_click_shortcut_is_kept_as_the_editor_sends_it() {
		let mut store = TooltipStore::default();
		let shortcut = Some(ActionShortcut::Keys(Default::default()));
		assert!(store.apply(FrontendMessage::SendShortcutClick { shortcut: shortcut.clone() }).is_none());
		assert_eq!(store.click_shortcut, shortcut);
	}

	#[test]
	fn a_drag_released_over_another_element_shows_its_tooltip_only_once_the_pointer_moves_again() {
		let element = |label: &str| Some(TooltipContent::new(label, "", &None));
		let mut store = TooltipStore::default();
		store.handle(&moved(10., MouseKeys::empty()), 0.);
		store.update(element("Dragged"), 0.);
		store.handle(
			&Translated::PointerPressed {
				position: pos2(10., 10.),
				button: MouseButton::Left,
				buttons: MouseKeys::LEFT,
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			},
			0.,
		);
		store.handle(&moved(100., MouseKeys::LEFT), 0.);
		store.update(element("Dragged"), 0.);
		store.handle(
			&Translated::PointerReleased {
				position: pos2(100., 10.),
				button: MouseButton::Left,
				buttons: MouseKeys::empty(),
				count: 1,
				modifiers: ModifierKeys::empty(),
				observe_only: false,
			},
			0.,
		);
		assert_eq!(store.update(element("Other"), 0.), None);
		store.handle(&moved(101., MouseKeys::empty()), 0.);
		assert!(store.update(element("Other"), 0.).is_some());
	}
}
