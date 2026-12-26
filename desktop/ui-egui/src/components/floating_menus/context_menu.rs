use crate::components::editor::{self, Cx, keep_state, take_state};
use crate::components::floating_menus::menu_list::{self, MenuListProps};
use crate::components::layout::floating_menu;
use crate::components::widgets::widget_span::WidgetRef;
use crate::input::{Translated, egui_button};
use crate::stores::context_menu::{ContextMenuStore, menu_button};
use crate::stores::dropdown_menus;
use egui::{Context, Id, LayerId, Pos2, Rect, Ui, Vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::LayoutTarget;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::prelude::Message;
use serde_json::json;

const MIN_WIDTH: f32 = 200.;
const SEARCHABLE_MIN_WIDTH: f32 = 280.;
const WINDOW_EDGE_MARGIN: f32 = 32.;
const SEARCHABLE_MAX_HEIGHT: f32 = 400.;

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx) {
	let window = ui.ctx().content_rect();
	let window_id = Id::unique("context_menu_window");
	if take_state::<Rect>(ui, window_id).is_some_and(|shown_in| shown_in != window) {
		cx.stores.context_menu.close(cx.commands);
	}
	keep_state(ui, window_id, window);

	let store = &cx.stores.context_menu;
	if !store.open {
		return;
	}
	let id = Id::unique(("context_menu", store.generation));
	let point_id = id.with("anchor_point");
	let last_point = take_state::<Pos2>(ui, point_id);
	let anchor_point = store
		.anchor
		.as_ref()
		.and_then(|anchor| editor::last_frame(ui.ctx(), |last| dropdown_menus::rect_of(&last.spawners, anchor.id)).map(|button| anchor.point(button)))
		.or(last_point);
	if let Some(point) = anchor_point {
		keep_state(ui, point_id, point);
	}
	let spawner = Rect::from_min_size(anchor_point.unwrap_or(store.position), Vec2::ZERO);

	let Some((instance, button)) = menu_button(&cx.stores.context_menu.layout) else { return };
	let widget = WidgetRef::new(LayoutTarget::ContextMenu, instance);
	let anchor = &cx.stores.context_menu.anchor;
	let props = MenuListProps {
		entries: &button.menu_list_children,
		entries_hash: button.menu_list_children_hash,
		direction: anchor.as_ref().map_or(MenuDirection::Bottom, |anchor| anchor.direction.clone()),
		min_width: if button.menu_search.is_some() { SEARCHABLE_MIN_WIDTH } else { MIN_WIDTH },
		max_height: button.menu_search.is_some().then_some(SEARCHABLE_MAX_HEIGHT),
		draw_icon: true,
		scrollable_y: true,
		width_only_grows: button.menu_search.is_some(),
		window_edge_margin: WINDOW_EDGE_MARGIN,
		slides_to_fit: anchor.is_none(),
		kept_open: true,
		popover: anchor.is_some(),
		widget_id: Some(instance.widget_id),
		search_reply: cx.stores.menu_search.reply.as_ref(),
		initial_search: button.menu_search.as_deref(),
		..Default::default()
	};

	let (first_menu, first_tail) = editor::frame(ui.ctx(), |frame| (frame.floating_menus.len(), frame.floating_menu_tails.len()));
	let mut open = true;
	let output = menu_list::show(ui, id, spawner, props, &mut open);
	editor::frame(ui.ctx(), |frame| {
		frame.context_menus = [&frame.floating_menus[first_menu..], &frame.floating_menu_tails[first_tail..]].concat()
	});

	if let Some(search) = output.search {
		widget.search(cx, search);
	}
	if let Some(path) = output.selected_entry_value_path {
		widget.commit_and_update(cx, json!(path), false);
	}
	if !open {
		cx.stores.context_menu.close(cx.commands);
	}
}

pub(crate) fn handle(ctx: &Context, store: &mut ContextMenuStore, event: &Translated, commands: &mut Vec<Message>) {
	let top_layer = if let Translated::PointerPressed { position, .. } = event {
		ctx.layer_id_at(*position).unwrap_or(LayerId::background())
	} else {
		LayerId::background()
	};
	let on_its_button = editor::frame(ctx, |frame| store.handle(event, &frame.context_menus, &frame.spawners, top_layer, commands));
	if on_its_button
		&& let Translated::PointerPressed { position, button, .. } = event
		&& let Some(button) = egui_button(*button)
	{
		floating_menu::cancel_upcoming_click(ctx, button, *position);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use crate::stores::context_menu::Anchor;
	use crate::theme;
	use egui::{Event, Key, pos2, vec2};
	use egui_kittest::Harness;
	use graphite_desktop_ui_types::MouseButton;
	use graphite_editor::messages::frontend::FrontendMessage;
	use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
	use graphite_editor::messages::input_mapper::utility_types::pointer::MouseKeys;
	use graphite_editor::messages::layout::utility_types::layout_widget::{DiffUpdate, Layout, LayoutGroup, WidgetDiff, WidgetInstance};
	use graphite_editor::messages::layout::utility_types::menu_search::MenuSearchResult;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::TextButton;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
	use graphite_wasm_wrapper::EditorCommand;

	#[derive(Default)]
	struct Shown {
		stores: Stores,
		commands: Vec<Message>,
		button: Option<Rect>,
	}

	fn harness<'a>() -> Harness<'a, Shown> {
		Harness::builder()
			.with_size(vec2(600., 400.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, shown: &mut Shown| {
					if let Some(button) = shown.button {
						floating_menu::spawner(ui, Id::unique("button"), button);
					}
					let mut cx = Cx {
						stores: &mut shown.stores,
						commands: &mut shown.commands,
					};
					show(ui, &mut cx);
				},
				Shown::default(),
			)
	}

	fn entry(value: &str) -> MenuListEntry {
		MenuListEntry::new(value).label(value)
	}

	fn menu(entries: Vec<MenuListEntry>) -> WidgetInstance {
		TextButton::new("").menu_list_children(vec![entries]).widget_instance()
	}

	fn searchable_menu(entries: Vec<MenuListEntry>) -> WidgetInstance {
		TextButton::new("").menu_list_children(vec![entries]).menu_search("").widget_instance()
	}

	fn edit_menu() -> WidgetInstance {
		menu(vec![entry("Edit").children(vec![vec![entry("Copy"), entry("Paste")]]), entry("Delete")])
	}

	fn send_layout(harness: &mut Harness<Shown>, layout: Layout) {
		let diff = vec![WidgetDiff {
			widget_path: Vec::new(),
			new_value: DiffUpdate::Layout(layout),
		}];
		let message = FrontendMessage::UpdateLayout {
			layout_target: LayoutTarget::ContextMenu,
			diff,
		};
		assert!(harness.state_mut().stores.apply(message).is_none());
	}

	fn show_menu(harness: &mut Harness<Shown>, menu: &WidgetInstance) {
		send_layout(harness, Layout(vec![LayoutGroup::row(vec![menu.clone()])]));
		harness.run();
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

	fn press(harness: &mut Harness<Shown>, position: Pos2) {
		let ctx = harness.ctx.clone();
		let shown = harness.state_mut();
		handle(&ctx, &mut shown.stores.context_menu, &pressed(position, MouseButton::Left, MouseKeys::LEFT), &mut shown.commands);
		harness.hover_at(position);
		harness.drag_at(position);
		harness.run();
	}

	fn key(harness: &mut Harness<Shown>, key: Key) {
		harness.key_press(key);
		harness.run();
	}

	fn commit(menu: &WidgetInstance, path: &[&str]) -> Message {
		EditorCommand::WidgetValueCommitAndUpdate {
			layout_target: LayoutTarget::ContextMenu,
			widget_id: menu.widget_id.0,
			value: serde_json::from_value(json!(path)).unwrap(),
			resend_widget: false,
		}
		.into()
	}

	fn close() -> Message {
		EditorCommand::CloseContextMenu {}.into()
	}

	fn anchor() -> Anchor {
		Anchor {
			id: Id::unique("button"),
			direction: MenuDirection::Bottom,
		}
	}

	fn search(menu: &WidgetInstance, search: &str) -> Message {
		EditorCommand::SearchMenu {
			layout_target: LayoutTarget::ContextMenu,
			widget_id: menu.widget_id.0,
			value_path: Vec::new(),
			search: search.into(),
		}
		.into()
	}

	fn reply(harness: &mut Harness<Shown>, menu: &WidgetInstance, search: &str, results: &[&str]) {
		let message = FrontendMessage::UpdateMenuSearchResults {
			widget_id: menu.widget_id,
			value_path: Vec::new(),
			search: search.into(),
			results: results
				.iter()
				.map(|value| MenuSearchResult {
					value_path: vec![value.to_string()],
					..Default::default()
				})
				.collect(),
		};
		assert!(harness.state_mut().stores.apply(message).is_none());
		harness.run();
	}

	#[test]
	fn picking_an_entry_commits_its_value_path_then_closes() {
		let mut harness = harness();
		let menu = edit_menu();
		show_menu(&mut harness, &menu);
		key(&mut harness, Key::ArrowDown);
		key(&mut harness, Key::ArrowRight);
		key(&mut harness, Key::Enter);
		assert_eq!(harness.state().commands, [commit(&menu, &["Edit", "Copy"]), close()]);
		assert!(!harness.state().stores.context_menu.open);
	}

	#[test]
	fn escape_closes_the_menu() {
		let mut harness = harness();
		show_menu(&mut harness, &edit_menu());
		key(&mut harness, Key::Escape);
		assert_eq!(harness.state().commands, [close()]);
		assert!(!harness.state().stores.context_menu.open);
	}

	#[test]
	fn resizing_the_window_closes_the_menu() {
		let mut harness = harness();
		show_menu(&mut harness, &edit_menu());
		harness.set_size(vec2(500., 400.));
		harness.run();
		assert_eq!(harness.state().commands, [close()]);
		assert!(!harness.state().stores.context_menu.open);
	}

	#[test]
	fn resizing_the_window_before_the_editor_answers_keeps_the_menu_closed() {
		let mut harness = harness();
		harness.run();
		harness.state_mut().stores.context_menu.request(anchor());
		harness.set_size(vec2(500., 400.));
		harness.run();
		assert_eq!(harness.state().commands, [close()]);
		show_menu(&mut harness, &edit_menu());
		assert!(!harness.state().stores.context_menu.open);
	}

	#[test]
	fn a_press_in_a_submenu_keeps_the_menu_open() {
		let mut harness = harness();
		show_menu(&mut harness, &edit_menu());
		key(&mut harness, Key::ArrowDown);
		key(&mut harness, Key::ArrowRight);
		let shown_menus = editor::frame(&harness.ctx, |frame| frame.context_menus.clone());
		assert_eq!(shown_menus.len(), 2, "the menu and its submenu");
		let submenu = shown_menus.iter().max_by(|a, b| a.min.x.total_cmp(&b.min.x)).unwrap();
		press(&mut harness, submenu.center());
		assert!(harness.state().commands.is_empty(), "{:?}", harness.state().commands);
		assert!(harness.state().stores.context_menu.open);
	}

	#[test]
	fn the_menu_stays_open_when_the_pointer_strays() {
		let mut harness = harness();
		show_menu(&mut harness, &edit_menu());
		let shown_menu = editor::frame(&harness.ctx, |frame| frame.context_menus[0]);
		harness.hover_at(shown_menu.right_top() + vec2(20., 0.));
		harness.run();
		harness.hover_at(shown_menu.right_top() + vec2(150., 0.));
		harness.run();
		assert!(harness.state().commands.is_empty(), "{:?}", harness.state().commands);
		assert!(harness.state().stores.context_menu.open);
	}

	#[test]
	fn a_menu_near_the_bottom_slides_up_to_fit() {
		let mut harness = harness();
		press(&mut harness, pos2(300., 380.));
		show_menu(&mut harness, &edit_menu());
		let shown_menus = editor::frame(&harness.ctx, |frame| frame.context_menus.clone());
		assert_eq!(shown_menus.len(), 1);
		assert_eq!(shown_menus[0].bottom(), 400. - WINDOW_EDGE_MARGIN);
	}

	#[test]
	fn an_anchored_menu_opens_as_a_popover_below_its_button() {
		let mut harness = harness();
		let button = Rect::from_min_size(pos2(284., 320.), vec2(36., 24.));
		harness.state_mut().button = Some(button);
		harness.run();
		harness.state_mut().stores.context_menu.request(anchor());
		show_menu(&mut harness, &edit_menu());
		let shown_menus = editor::frame(&harness.ctx, |frame| frame.floating_menus.clone());
		let [menu] = shown_menus[..] else { panic!("one menu is shown, not {shown_menus:?}") };
		let point = button.center_bottom();
		assert!((menu.center().x - point.x).abs() <= 1., "centered on the button, not {menu:?}");
		assert_eq!(menu.top(), point.y + 10., "below the button's tail, where a sliding menu would move up over it");
	}

	#[test]
	fn an_anchored_menu_whose_button_disappears_stays_where_it_pointed() {
		let mut harness = harness();
		let button = Rect::from_min_size(pos2(284., 320.), vec2(36., 24.));
		harness.state_mut().button = Some(button);
		harness.run();
		harness.state_mut().stores.context_menu.request(anchor());
		show_menu(&mut harness, &edit_menu());
		let shown_menus = editor::frame(&harness.ctx, |frame| frame.floating_menus.clone());
		harness.state_mut().button = None;
		harness.run_steps(2);
		assert_eq!(editor::frame(&harness.ctx, |frame| frame.floating_menus.clone()), shown_menus);
	}

	#[test]
	fn an_anchored_menu_whose_button_is_gone_points_at_the_last_press() {
		let mut harness = harness();
		press(&mut harness, pos2(300., 100.));
		harness.state_mut().stores.context_menu.request(anchor());
		show_menu(&mut harness, &edit_menu());
		let menu = editor::frame(&harness.ctx, |frame| frame.floating_menus[0]);
		assert!((menu.center().x - 300.).abs() <= 1., "centered on the press, not {menu:?}");
		assert_eq!(menu.top(), 110.);
	}

	#[test]
	fn a_press_on_an_anchored_menus_tail_keeps_it_open_but_not_one_beside_it() {
		let mut harness = harness();
		let button = Rect::from_min_size(pos2(284., 120.), vec2(36., 24.));
		harness.state_mut().button = Some(button);
		harness.run();
		harness.state_mut().stores.context_menu.request(anchor());
		show_menu(&mut harness, &edit_menu());
		press(&mut harness, button.center_bottom() + vec2(0., 6.));
		assert!(harness.state().stores.context_menu.open, "a press on its tail");
		press(&mut harness, button.center_bottom() + vec2(30., 6.));
		assert_eq!(harness.state().commands, [close()], "a press beside its tail");
	}

	#[test]
	fn a_new_menu_with_the_same_entries_starts_fresh() {
		let mut harness = harness();
		let menu = menu(vec![entry("Copy"), entry("Paste")]);
		show_menu(&mut harness, &menu);
		key(&mut harness, Key::ArrowDown);
		send_layout(&mut harness, Layout::default());
		show_menu(&mut harness, &menu);
		key(&mut harness, Key::ArrowDown);
		key(&mut harness, Key::Enter);
		assert_eq!(harness.state().commands, [commit(&menu, &["Copy"]), close()]);
	}

	#[test]
	fn typing_in_the_context_menu_asks_the_editor_to_search() {
		let mut harness = harness();
		let menu = edit_menu();
		show_menu(&mut harness, &menu);
		harness.event(Event::Text("c".into()));
		harness.run();
		assert_eq!(harness.state().commands, [search(&menu, "c")]);
	}

	#[test]
	fn a_new_menu_passes_over_the_reply_to_the_last_menus_search() {
		let mut harness = harness();
		let first = menu(vec![entry("Delete")]);
		show_menu(&mut harness, &first);
		harness.event(Event::Text("d".into()));
		harness.run();
		reply(&mut harness, &first, "d", &["Delete"]);
		key(&mut harness, Key::Escape);
		let second = WidgetInstance {
			widget_id: first.widget_id,
			..menu(vec![entry("Duplicate"), entry("Delete")])
		};
		show_menu(&mut harness, &second);
		harness.event(Event::Text("d".into()));
		harness.run();
		key(&mut harness, Key::Enter);
		assert_eq!(harness.state().commands, [search(&first, "d"), close(), search(&second, "d")]);
	}

	#[test]
	fn a_searchable_menu_grows_no_taller_than_its_max_height() {
		let mut harness = harness();
		harness.set_size(vec2(600., 1000.));
		harness.run();
		let entries = (0..40).map(|number| entry(&format!("Entry {number}"))).collect();
		show_menu(&mut harness, &searchable_menu(entries));
		let shown_menu = editor::frame(&harness.ctx, |frame| frame.context_menus[0]);
		assert_eq!(shown_menu.height(), SEARCHABLE_MAX_HEIGHT + 10., "its search box and entries, within its padding and border");
	}

	#[test]
	fn a_searchable_menu_keeps_its_width_when_a_search_finds_narrower_entries() {
		let mut harness = harness();
		let menu = searchable_menu(vec![entry("An entry with a label wider than a searchable menu starts"), entry("Delete")]);
		show_menu(&mut harness, &menu);
		let width = |harness: &Harness<Shown>| editor::frame(&harness.ctx, |frame| frame.context_menus[0].width());
		let before = width(&harness);
		assert!(before > SEARCHABLE_MIN_WIDTH + 10.);
		harness.event(Event::Text("d".into()));
		harness.run();
		reply(&mut harness, &menu, "d", &["Delete"]);
		assert_eq!(width(&harness), before);
	}
}
