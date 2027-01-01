use crate::input::{Translated, mouse_key};
use crate::stores::dropdown_menus::{self, Spawner};
use crate::utility_functions::widgets::patch_layout;
use egui::{Id, LayerId, Pos2, Rect};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, Widget, WidgetDiff, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{MenuDirection, TextButton};
use graphite_editor::messages::prelude::Message;
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Anchor {
	pub id: Id,
	pub direction: MenuDirection,
}

impl Anchor {
	pub(crate) fn point(&self, button: Rect) -> Pos2 {
		match self.direction {
			MenuDirection::Top => button.center_top(),
			MenuDirection::Left => button.left_center(),
			MenuDirection::Right => button.right_center(),
			MenuDirection::Bottom | MenuDirection::TopLeft | MenuDirection::TopRight | MenuDirection::BottomLeft | MenuDirection::BottomRight | MenuDirection::Center => button.center_bottom(),
		}
	}
}

#[derive(Default)]
pub(crate) struct ContextMenuStore {
	pub layout: Layout,
	pub open: bool,
	pub generation: u64,
	pub position: Pos2,
	pub anchor: Option<Anchor>,
	pointer: Pos2,
	requested: Option<Anchor>,
	answers_kept_closed: usize,
}

impl ContextMenuStore {
	pub(crate) fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) -> Result<(), Vec<WidgetDiff>> {
		if target != LayoutTarget::ContextMenu {
			return Err(diff);
		}
		patch_layout(&mut self.layout, diff);
		let shows = menu_button(&self.layout).is_some();
		let kept_closed = shows && self.answers_kept_closed > 0;
		if kept_closed {
			self.answers_kept_closed -= 1;
		}
		self.open = shows && !kept_closed;
		if self.open {
			self.generation += 1;
			self.anchor = self.requested.take();
			self.position = self.pointer;
		} else {
			self.anchor = None;
		}
		Ok(())
	}

	pub(crate) fn handle(&mut self, event: &Translated, shown: &[Rect], spawners: &[Spawner], top_layer: LayerId, commands: &mut Vec<Message>) -> bool {
		match event {
			Translated::PointerPressed { position, button, buttons, .. } if *buttons == mouse_key(*button) => {
				self.pointer = *position;
				if !shown.iter().any(|menu| menu.contains(*position)) {
					let on_button = self
						.requested
						.iter()
						.chain(&self.anchor)
						.any(|anchor| dropdown_menus::uncovered_at(spawners, anchor.id, *position, top_layer));
					self.close(commands);
					return on_button;
				}
			}
			Translated::PointerReleased { position, buttons, .. } if buttons.is_empty() => self.pointer = *position,
			Translated::Key { name: Some(name), down: true, .. } if name == "Escape" && self.requested.is_some() => self.close(commands),
			Translated::PointerMoved { .. }
			| Translated::PointerPressed { .. }
			| Translated::PointerReleased { .. }
			| Translated::PointerLeft
			| Translated::Scrolled { .. }
			| Translated::CanvasScrolled
			| Translated::Key { .. } => {}
		}
		false
	}

	pub(crate) fn close(&mut self, commands: &mut Vec<Message>) {
		let cancelled = self.requested.take().is_some();
		if cancelled {
			self.answers_kept_closed += 1;
		}
		if self.open || cancelled {
			self.open = false;
			self.anchor = None;
			commands.push(EditorCommand::CloseContextMenu {}.into());
		}
	}

	pub(crate) fn request(&mut self, anchor: Anchor) {
		self.requested = Some(anchor);
	}

	pub(crate) fn shown_for(&self, id: Id) -> bool {
		self.anchor.as_ref().is_some_and(|anchor| anchor.id == id)
	}
}

pub(crate) fn menu_button(layout: &Layout) -> Option<(&WidgetInstance, &TextButton)> {
	let Some(LayoutGroup::Row(row)) = layout.0.first() else { return None };
	let instance = row.widgets.first()?;
	let Widget::TextButton(button) = &*instance.widget else { return None };
	Some((instance, button))
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{pos2, vec2};
	use graphite_desktop_ui_types::MouseButton;
	use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
	use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;
	use graphite_editor::messages::layout::utility_types::layout_widget::DiffUpdate;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;

	fn entry(value: &str) -> MenuListEntry {
		MenuListEntry::new(value).label(value)
	}

	fn menu(entries: Vec<MenuListEntry>) -> WidgetInstance {
		TextButton::new("").menu_list_children(vec![entries]).widget_instance()
	}

	fn edit_menu() -> WidgetInstance {
		menu(vec![entry("Edit").children(vec![vec![entry("Copy"), entry("Paste")]]), entry("Delete")])
	}

	fn send_layout(store: &mut ContextMenuStore, layout: Layout) {
		let diff = vec![WidgetDiff {
			widget_path: Vec::new(),
			new_value: DiffUpdate::Layout(layout),
		}];
		assert!(store.apply_layout(LayoutTarget::ContextMenu, diff).is_ok());
	}

	fn show_menu(store: &mut ContextMenuStore, menu: &WidgetInstance) {
		send_layout(store, Layout(vec![LayoutGroup::row(vec![menu.clone()])]));
	}

	fn pressed(position: Pos2, button: MouseButton, buttons: MouseKeys) -> Translated {
		Translated::PointerPressed {
			position,
			button,
			buttons,
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		}
	}

	fn released(position: Pos2, button: MouseButton, buttons: MouseKeys) -> Translated {
		Translated::PointerReleased {
			position,
			button,
			buttons,
			count: 1,
			modifiers: ModifierKeys::empty(),
			observe_only: false,
		}
	}

	fn close() -> Message {
		EditorCommand::CloseContextMenu {}.into()
	}

	const BUTTON: Rect = Rect::from_min_max(pos2(100., 50.), pos2(136., 74.));

	fn anchor(direction: MenuDirection) -> Anchor {
		Anchor { id: Id::unique("button"), direction }
	}

	fn drawn_at(rect: Rect) -> Vec<Spawner> {
		let mut spawners = Vec::new();
		egui::Context::default()
			.run_ui(egui::RawInput::default(), |ui| spawners = vec![Spawner::new(ui, Id::unique("button"), rect)])
			.textures_delta
			.clear();
		spawners
	}

	#[test]
	fn a_shown_menu_opens_at_the_last_press() {
		let mut store = ContextMenuStore::default();
		store.handle(&pressed(pos2(10., 20.), MouseButton::Right, MouseKeys::RIGHT), &[], &[], LayerId::background(), &mut Vec::new());
		show_menu(&mut store, &edit_menu());
		assert!(store.open);
		assert_eq!(store.position, pos2(10., 20.));
	}

	#[test]
	fn a_shown_menu_opens_at_the_last_release() {
		let mut store = ContextMenuStore::default();
		store.handle(&pressed(pos2(10., 20.), MouseButton::Right, MouseKeys::RIGHT), &[], &[], LayerId::background(), &mut Vec::new());
		store.handle(&released(pos2(30., 40.), MouseButton::Right, MouseKeys::empty()), &[], &[], LayerId::background(), &mut Vec::new());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.position, pos2(30., 40.));
	}

	#[test]
	fn an_observe_only_press_also_places_the_menu() {
		let mut store = ContextMenuStore::default();
		let observed = Translated::PointerPressed {
			position: pos2(50., 60.),
			button: MouseButton::Right,
			buttons: MouseKeys::RIGHT,
			modifiers: ModifierKeys::empty(),
			observe_only: true,
		};
		store.handle(&observed, &[], &[], LayerId::background(), &mut Vec::new());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.position, pos2(50., 60.));
	}

	#[test]
	fn a_press_or_release_while_another_button_is_held_neither_closes_nor_moves_the_menu() {
		let mut store = ContextMenuStore::default();
		store.handle(&pressed(pos2(10., 20.), MouseButton::Right, MouseKeys::RIGHT), &[], &[], LayerId::background(), &mut Vec::new());
		show_menu(&mut store, &edit_menu());
		let mut commands = Vec::new();
		store.handle(
			&pressed(pos2(400., 300.), MouseButton::Left, MouseKeys::RIGHT | MouseKeys::LEFT),
			&[],
			&[],
			LayerId::background(),
			&mut commands,
		);
		store.handle(&released(pos2(400., 300.), MouseButton::Left, MouseKeys::RIGHT), &[], &[], LayerId::background(), &mut commands);
		assert!(store.open);
		assert!(commands.is_empty());
		send_layout(&mut store, Layout::default());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.position, pos2(10., 20.));
	}

	#[test]
	fn an_empty_layout_closes_the_menu() {
		let mut store = ContextMenuStore::default();
		show_menu(&mut store, &edit_menu());
		send_layout(&mut store, Layout::default());
		assert!(!store.open);
	}

	#[test]
	fn a_press_outside_closes_the_menu_and_tells_the_editor_once() {
		let mut store = ContextMenuStore::default();
		show_menu(&mut store, &edit_menu());
		let shown = [Rect::from_min_size(pos2(100., 100.), vec2(200., 100.))];
		let mut commands = Vec::new();
		store.handle(&pressed(pos2(10., 10.), MouseButton::Right, MouseKeys::RIGHT), &shown, &[], LayerId::background(), &mut commands);
		store.handle(&pressed(pos2(20., 10.), MouseButton::Right, MouseKeys::RIGHT), &shown, &[], LayerId::background(), &mut commands);
		assert!(!store.open);
		assert_eq!(commands, [close()]);
	}

	#[test]
	fn a_press_inside_a_shown_rect_keeps_the_menu_open() {
		let mut store = ContextMenuStore::default();
		show_menu(&mut store, &edit_menu());
		let shown = [Rect::from_min_size(pos2(300., 120.), vec2(150., 60.)), Rect::from_min_size(pos2(100., 100.), vec2(200., 100.))];
		let mut commands = Vec::new();
		store.handle(&pressed(pos2(150., 150.), MouseButton::Right, MouseKeys::RIGHT), &shown, &[], LayerId::background(), &mut commands);
		store.handle(&pressed(pos2(400., 150.), MouseButton::Right, MouseKeys::RIGHT), &shown, &[], LayerId::background(), &mut commands);
		assert!(store.open);
		assert!(commands.is_empty());
	}

	#[test]
	fn a_press_while_closed_tells_the_editor_nothing() {
		let mut store = ContextMenuStore::default();
		let mut commands = Vec::new();
		store.handle(&pressed(pos2(10., 10.), MouseButton::Right, MouseKeys::RIGHT), &[], &[], LayerId::background(), &mut commands);
		show_menu(&mut store, &edit_menu());
		send_layout(&mut store, Layout::default());
		store.handle(&pressed(pos2(10., 10.), MouseButton::Right, MouseKeys::RIGHT), &[], &[], LayerId::background(), &mut commands);
		assert!(commands.is_empty());
	}

	#[test]
	fn an_anchor_point_lies_on_the_side_the_menu_opens_toward() {
		let point = |direction| anchor(direction).point(BUTTON);
		assert_eq!(point(MenuDirection::Top), pos2(118., 50.));
		assert_eq!(point(MenuDirection::Left), pos2(100., 62.));
		assert_eq!(point(MenuDirection::Right), pos2(136., 62.));
		assert_eq!(point(MenuDirection::Bottom), pos2(118., 74.));
		assert_eq!(point(MenuDirection::TopRight), pos2(118., 74.), "any other direction opens from the bottom");
	}

	#[test]
	fn a_shown_menu_takes_the_requested_anchor() {
		let mut store = ContextMenuStore::default();
		store.request(anchor(MenuDirection::Top));
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.anchor, Some(anchor(MenuDirection::Top)));
		assert!(store.shown_for(anchor(MenuDirection::Top).id));

		send_layout(&mut store, Layout::default());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.anchor, None, "only the next menu shown takes it");
	}

	#[test]
	fn a_press_elsewhere_cancels_a_request_the_editor_did_not_answer() {
		let mut store = ContextMenuStore::default();
		store.request(anchor(MenuDirection::Bottom));
		let mut commands = Vec::new();
		let on_button = store.handle(
			&pressed(pos2(300., 200.), MouseButton::Left, MouseKeys::LEFT),
			&[],
			&drawn_at(BUTTON),
			LayerId::background(),
			&mut commands,
		);
		assert!(!on_button, "its click still counts");
		assert_eq!(commands, [close()]);
		show_menu(&mut store, &edit_menu());
		assert!(!store.open, "the late answer stays closed");
	}

	#[test]
	fn a_button_clicked_before_an_earlier_buttons_answer_gets_the_only_menu_shown() {
		let mut store = ContextMenuStore::default();
		let other = Anchor {
			id: Id::unique("other"),
			direction: MenuDirection::Bottom,
		};
		store.request(anchor(MenuDirection::Bottom));
		store.handle(&pressed(pos2(300., 60.), MouseButton::Left, MouseKeys::LEFT), &[], &[], LayerId::background(), &mut Vec::new());
		store.request(other.clone());
		show_menu(&mut store, &edit_menu());
		assert!(!store.open, "the earlier button's menu stays closed");
		send_layout(&mut store, Layout::default());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.anchor, Some(other));
	}

	#[test]
	fn a_double_click_on_a_button_then_a_click_on_another_gets_only_the_others_menu() {
		let mut store = ContextMenuStore::default();
		let other = Anchor {
			id: Id::unique("other"),
			direction: MenuDirection::Bottom,
		};
		let drawn = drawn_at(BUTTON);
		store.request(anchor(MenuDirection::Bottom));
		store.handle(&pressed(BUTTON.center(), MouseButton::Left, MouseKeys::LEFT), &[], &drawn, LayerId::background(), &mut Vec::new());
		store.handle(&pressed(pos2(300., 60.), MouseButton::Left, MouseKeys::LEFT), &[], &drawn, LayerId::background(), &mut Vec::new());
		store.request(other.clone());
		show_menu(&mut store, &edit_menu());
		assert!(!store.open, "the first button's menu stays closed");
		send_layout(&mut store, Layout::default());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.anchor, Some(other));
	}

	#[test]
	fn a_triple_click_on_a_button_before_the_editor_answers_ends_with_its_menu_open() {
		let mut store = ContextMenuStore::default();
		let button = anchor(MenuDirection::Bottom);
		let drawn = drawn_at(BUTTON);
		let press = pressed(BUTTON.center(), MouseButton::Left, MouseKeys::LEFT);
		let mut commands = Vec::new();
		store.request(button.clone());
		assert!(store.handle(&press, &[], &drawn, LayerId::background(), &mut commands), "the second click is cancelled");
		assert!(!store.handle(&press, &[], &drawn, LayerId::background(), &mut commands), "the third is not");
		store.request(button.clone());
		show_menu(&mut store, &edit_menu());
		assert!(!store.open, "the first click's answer stays closed");
		send_layout(&mut store, Layout::default());
		show_menu(&mut store, &edit_menu());
		assert_eq!(store.anchor, Some(button), "the third click's answer opens");
		assert_eq!(commands, [close()]);
	}

	#[test]
	fn escape_before_the_editor_answers_keeps_the_menu_closed() {
		let mut store = ContextMenuStore::default();
		store.request(anchor(MenuDirection::Bottom));
		let escape = Translated::Key {
			name: Some("Escape".into()),
			down: true,
			repeat: false,
			modifiers: ModifierKeys::empty(),
		};
		let mut commands = Vec::new();
		store.handle(&escape, &[], &[], LayerId::background(), &mut commands);
		assert_eq!(commands, [close()]);
		show_menu(&mut store, &edit_menu());
		assert!(!store.open);
	}

	#[test]
	fn a_press_on_a_button_awaiting_its_menu_closes_the_menu_it_gets() {
		let mut store = ContextMenuStore::default();
		let button = anchor(MenuDirection::Bottom);
		store.request(button.clone());
		let mut commands = Vec::new();
		let on_button = store.handle(
			&pressed(BUTTON.center(), MouseButton::Left, MouseKeys::LEFT),
			&[],
			&drawn_at(BUTTON),
			LayerId::background(),
			&mut commands,
		);
		assert!(on_button, "the click ending that press is cancelled");
		show_menu(&mut store, &edit_menu());
		assert!(!store.open);
		assert!(!store.shown_for(button.id));
		assert_eq!(commands, [close()]);

		send_layout(&mut store, Layout::default());
		show_menu(&mut store, &edit_menu());
		assert!(store.open, "only that menu");
	}

	#[test]
	fn a_press_on_the_anchor_closes_the_menu_and_cancels_its_click() {
		let mut store = ContextMenuStore::default();
		store.request(anchor(MenuDirection::Bottom));
		show_menu(&mut store, &edit_menu());
		let mut commands = Vec::new();
		assert!(store.handle(
			&pressed(BUTTON.center(), MouseButton::Left, MouseKeys::LEFT),
			&[],
			&drawn_at(BUTTON),
			LayerId::background(),
			&mut commands
		));
		assert!(!store.open);
		assert_eq!(commands, [close()]);
	}

	#[test]
	fn the_next_press_on_the_button_keeps_its_click() {
		let mut store = ContextMenuStore::default();
		store.request(anchor(MenuDirection::Bottom));
		show_menu(&mut store, &edit_menu());
		let drawn = drawn_at(BUTTON);
		store.handle(&pressed(BUTTON.center(), MouseButton::Left, MouseKeys::LEFT), &[], &drawn, LayerId::background(), &mut Vec::new());
		assert!(!store.handle(&pressed(BUTTON.center(), MouseButton::Left, MouseKeys::LEFT), &[], &drawn, LayerId::background(), &mut Vec::new()));
	}

	#[test]
	fn closing_drops_the_anchor() {
		let mut store = ContextMenuStore::default();
		let button = anchor(MenuDirection::Bottom);
		store.request(button.clone());
		show_menu(&mut store, &edit_menu());
		store.close(&mut Vec::new());
		assert!(!store.shown_for(button.id));

		store.request(button.clone());
		show_menu(&mut store, &edit_menu());
		send_layout(&mut store, Layout::default());
		assert!(!store.shown_for(button.id), "as does an empty layout");
	}
}
