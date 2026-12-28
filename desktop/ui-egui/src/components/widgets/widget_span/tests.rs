use super::*;
use crate::components::editor;
use crate::managers::file_drop::IncomingDrag;
use crate::stores::Stores;
use crate::theme;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Role, Shape};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, HarnessBuilder};
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::layout::utility_types::layout_widget::{DiffUpdate, Layout, LayoutGroup, WidgetDiff};
use graphite_editor::messages::layout::utility_types::menu_search::MenuSearchResult;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{BreadcrumbTrailButtons, IconButton, PopoverButton, RibbonButton, RibbonPanel, TextButton};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{
	CheckboxId, CheckboxInput, CornerRadiusInput, DropdownInput, MathExpressionInput, MenuListEntry, NumberInput, RadioEntryData, RadioInput, TextAreaInput, TextInput,
};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::{Separator, SeparatorStyle, TextLabel};
use graphite_editor::messages::prelude::Message;
use graphite_editor::messages::tool::common_functionality::pivot::{PivotGizmoState, PivotGizmoType, pivot_options_widget};
use graphite_wasm_wrapper::editor_commands::FillChoiceSRGBA8;

const TARGET: LayoutTarget = LayoutTarget::ToolOptions;

struct Row {
	stores: Stores,
	commands: Vec<Message>,
	widgets: Vec<WidgetInstance>,
}

fn row<'a>(widgets: Vec<WidgetInstance>) -> Harness<'a, Row> {
	row_in(TARGET, widgets)
}

fn row_in<'a>(target: LayoutTarget, widgets: Vec<WidgetInstance>) -> Harness<'a, Row> {
	row_styled(target, SpanStyle::default(), widgets)
}

fn row_styled<'a>(target: LayoutTarget, style: SpanStyle, widgets: Vec<WidgetInstance>) -> Harness<'a, Row> {
	let has_only_lines = widgets.iter().all(|instance| matches!(&*instance.widget, Widget::Separator(_)));
	let builder = Harness::builder().with_accessibility_check(!has_only_lines);
	build_row(builder, target, style, widgets)
}

fn build_row<'a>(builder: HarnessBuilder<Row>, target: LayoutTarget, style: SpanStyle, widgets: Vec<WidgetInstance>) -> Harness<'a, Row> {
	builder
		.with_size(vec2(600., 300.))
		.with_context_setup(|ctx| {
			ctx.set_fonts(theme::font_definitions());
			theme::register(ctx);
		})
		.build_ui_state(
			move |ui, row: &mut Row| {
				let mut cx = Cx {
					stores: &mut row.stores,
					commands: &mut row.commands,
				};
				show(ui, &mut cx, &row.widgets, Direction::Row, target, style);
				editor::unmount_expired(ui, &mut cx);
			},
			Row {
				stores: Stores::default(),
				commands: Vec::new(),
				widgets,
			},
		)
}

fn commit_and_update(harness: &Harness<Row>, index: usize, value: Value, resend_widget: bool) -> Message {
	EditorCommand::WidgetValueCommitAndUpdate {
		layout_target: TARGET,
		widget_id: harness.state().widgets[index].widget_id.0,
		value: any(value),
		resend_widget,
	}
	.into()
}

fn update(harness: &Harness<Row>, index: usize, value: Value, resend_widget: bool) -> Message {
	EditorCommand::WidgetValueUpdate {
		layout_target: TARGET,
		widget_id: harness.state().widgets[index].widget_id.0,
		value: any(value),
		resend_widget,
	}
	.into()
}

fn menu_button(count: usize) -> WidgetInstance {
	let entries = (1..=count).map(|number| MenuListEntry::new(number.to_string()).label(format!("Entry {number}"))).collect();
	TextButton::new("Menu").menu_list_children(vec![entries]).widget_instance()
}

fn click_at(harness: &Harness<Row>, position: Pos2) {
	harness.hover_at(position);
	harness.drag_at(position);
	harness.drop_at(position);
}

fn entry(value: &str) -> MenuListEntry {
	MenuListEntry::new(value).label(value)
}

fn edit_entries() -> Vec<Vec<MenuListEntry>> {
	vec![vec![entry("Edit").children(vec![vec![entry("Copy"), entry("Paste")]]), entry("Delete")]]
}

fn edit_menu() -> WidgetInstance {
	TextButton::new("Menu").menu_list_children(edit_entries()).widget_instance()
}

fn open_menu(harness: &mut Harness<Row>) {
	harness.get_by_label("Menu").click();
	harness.run();
}

fn type_into_menu(harness: &mut Harness<Row>, text: &str) {
	harness.event(Event::Text(text.into()));
	harness.run();
}

fn key(harness: &mut Harness<Row>, key: Key) {
	harness.key_press(key);
	harness.run();
}

fn search_command(harness: &Harness<Row>, index: usize, search: &str) -> Message {
	submenu_search_command(harness, index, &[], search)
}

fn submenu_search_command(harness: &Harness<Row>, index: usize, value_path: &[&str], search: &str) -> Message {
	EditorCommand::SearchMenu {
		layout_target: TARGET,
		widget_id: harness.state().widgets[index].widget_id.0,
		value_path: value_path.iter().map(|value| value.to_string()).collect(),
		search: search.into(),
	}
	.into()
}

fn reply(harness: &mut Harness<Row>, widget_id: WidgetId, search: &str, results: &[&[&str]]) {
	let message = FrontendMessage::UpdateMenuSearchResults {
		widget_id,
		value_path: Vec::new(),
		search: search.into(),
		results: results
			.iter()
			.map(|path| MenuSearchResult {
				value_path: path.iter().map(|value| value.to_string()).collect(),
				..Default::default()
			})
			.collect(),
	};
	assert!(harness.state_mut().stores.apply(message).is_none());
	harness.run();
}

fn edit_menu_button<'h>(harness: &'h mut Harness<'_, Row>) -> &'h mut TextButton {
	let Widget::TextButton(button) = &mut *harness.state_mut().widgets[0].widget else {
		panic!("the row holds the menu's text button")
	};
	button
}

#[test]
fn clicking_a_checkbox_commits_its_toggled_value() {
	let mut harness = row(vec![CheckboxInput::new(false).tooltip_label("Snap").widget_instance()]);
	harness.get_by_label("Snap").click();
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(true), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn hovering_the_text_beside_a_checkbox_offers_its_tooltip() {
	let id = CheckboxId::new();
	let checkbox = CheckboxInput::new(false).for_label(id).tooltip_label("Snap").widget_instance();
	let label = TextLabel::new("Snap").for_checkbox(id).tooltip_label("Snapping").widget_instance();
	let mut harness = row(vec![checkbox, label]);
	harness.run();
	harness.get_by_role(Role::Label).hover();
	harness.run();
	let tooltip = editor::frame(&harness.ctx, |frame| frame.tooltip.take());
	assert_eq!(tooltip.map(|tooltip| tooltip.label).as_deref(), Some("Snapping"));
}

#[test]
fn clicking_a_text_button_commits_it() {
	let mut harness = row(vec![TextButton::new("Apply").widget_instance()]);
	harness.get_by_label("Apply").click();
	harness.run();
	let expected = commit_and_update(&harness, 0, json!([]), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn clicking_an_icon_button_commits_it() {
	let mut harness = row(vec![IconButton::new("Checkmark", 24).tooltip_label("Confirm").widget_instance()]);
	harness.get_by_label("Confirm").click();
	harness.run();
	let expected = commit_and_update(&harness, 0, Value::Null, true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn a_small_icon_button_is_as_tall_as_the_widgets_beside_it() {
	let harness = row(vec![IconButton::new("SwapHorizontal", 16).tooltip_label("Swap").widget_instance()]);
	assert_eq!(harness.get_by_label("Swap").rect().size(), vec2(16., 24.));

	let short = SpanStyle {
		row_height: 16.,
		widget_height: 16.,
		..SpanStyle::default()
	};
	let harness = row_styled(TARGET, short, vec![IconButton::new("SwapVertical", 16).tooltip_label("Swap").widget_instance()]);
	assert_eq!(harness.get_by_label("Swap").rect().size(), vec2(16., 16.), "below the working colors");
}

#[test]
fn a_line_between_sections_ends_as_far_from_the_edges_of_any_row() {
	let line_height = |row_height| {
		let style = SpanStyle { row_height, ..SpanStyle::default() };
		let harness = row_styled(TARGET, style, vec![Separator::new(SeparatorStyle::Section).widget_instance()]);
		harness.output().shapes.iter().find_map(|clipped| match &clipped.shape {
			Shape::Rect(line) if line.fill == theme::COLOR_5_DULLGRAY => Some(line.rect.height()),
			_ => None,
		})
	};
	assert_eq!(line_height(32.), Some(24.), "in the tool options");
	assert_eq!(line_height(24.), Some(16.), "in the status bar");
}

#[test]
fn clicking_a_radio_entry_commits_its_index() {
	let entries = vec![RadioEntryData::new("a").label("Alpha"), RadioEntryData::new("b").label("Beta")];
	let mut harness = row(vec![RadioInput::new(entries).selected_index(Some(0)).widget_instance()]);
	harness.get_by_label("Beta").click();
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(1), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn clicking_a_breadcrumb_commits_its_index() {
	let mut harness = row(vec![BreadcrumbTrailButtons::new(vec!["Root".into(), "Group".into(), "Layer".into()]).widget_instance()]);
	harness.get_by_label("Group").click();
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(1), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn an_alt_code_is_inserted_in_a_text_field() {
	let mut harness = row(vec![TextInput::new("").tooltip_label("Name").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	harness.event(Event::Ime(egui::ImeEvent::Commit("©".into())));
	harness.run();
	harness.key_press(Key::Enter);
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("©"), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn typing_into_a_text_input_and_pressing_enter_commits_the_text() {
	let mut harness = row(vec![TextInput::new("").tooltip_label("Name").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	harness.get_by_role(Role::TextInput).type_text("Lake");
	harness.key_press(Key::Enter);
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("Lake"), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn dragging_a_text_areas_resize_grip_changes_its_height_down_to_its_minimum() {
	let mut harness = row(vec![TextAreaInput::new("").tooltip_label("Text").widget_instance()]);
	harness.run();
	let text = |harness: &Harness<Row>| harness.get_by_role(Role::MultilineTextInput).rect();
	let minimum = text(&harness);
	let grip = minimum.right_bottom() - vec2(6., 6.);

	harness.hover_at(grip);
	harness.run();
	harness.drag_at(grip);
	harness.run();
	assert_eq!(text(&harness).height(), minimum.height(), "pressed");

	harness.hover_at(grip + vec2(0., 40.));
	harness.run();
	assert_eq!(text(&harness).height(), minimum.height() + 40., "dragged down");

	harness.hover_at(grip - vec2(0., 100.));
	harness.run();
	assert_eq!(text(&harness).height(), minimum.height(), "dragged above the minimum");

	harness.hover_at(grip + vec2(0., 20.));
	harness.run();
	harness.drop_at(grip + vec2(0., 20.));
	harness.run();
	harness.hover_at(grip + vec2(0., 200.));
	harness.run();
	assert_eq!(text(&harness).height(), minimum.height() + 20., "released");
}

#[test]
fn the_scrollbar_of_a_text_area_ends_above_its_resize_grip() {
	let lines = (1..=20).map(|line| line.to_string()).collect::<Vec<_>>().join("\n");
	let mut harness = row(vec![TextAreaInput::new(lines).tooltip_label("Text").widget_instance()]);
	harness.run();
	let text = harness.get_by_role(Role::MultilineTextInput).rect();
	let down_arrow = text.right_top() + vec2(5., 54. - 15. - 6.);

	harness.hover_at(down_arrow);
	harness.run();
	harness.drag_at(down_arrow);
	harness.run();
	harness.drop_at(down_arrow);
	harness.run();
	assert!(harness.get_by_role(Role::MultilineTextInput).rect().top() < text.top());
}

#[test]
fn pressing_the_resize_grip_keeps_editing_the_text_area() {
	let mut harness = row(vec![TextAreaInput::new("").tooltip_label("Text").widget_instance()]);
	harness.ctx.options_mut(|options| options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses);
	harness.get_by_role(Role::MultilineTextInput).click();
	harness.run();
	harness.get_by_role(Role::MultilineTextInput).type_text("Lake");
	harness.run();

	let grip = harness.get_by_role(Role::MultilineTextInput).rect().right_bottom() - vec2(6., 6.);
	harness.hover_at(grip);
	harness.run();
	harness.drag_at(grip);
	harness.run();
	harness.drop_at(grip);
	harness.run();
	assert_eq!(harness.state().commands, []);
}

#[test]
fn a_number_typed_over_a_focused_number_input_is_sent_as_text_to_evaluate() {
	let mut harness = row(vec![NumberInput::new(Some(2.)).tooltip_label("Width").widget_instance()]);
	harness.get_by_role(Role::SpinButton).click();
	harness.run();
	harness.get_by_role(Role::TextInput).type_text("5");
	harness.key_press(Key::Enter);
	harness.run();
	let expected = update(&harness, 0, json!("5"), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn a_number_input_without_a_value_is_clicked_to_type_one() {
	for input in [NumberInput::new(None), NumberInput::new(None).mode_range()] {
		let mut harness = row(vec![input.tooltip_label("Opacity").widget_instance()]);
		harness.ctx.options_mut(|options| options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses);
		harness.get_by_role(Role::SpinButton).click();
		harness.run();
		harness.get_by_role(Role::TextInput).type_text("50");
		harness.key_press(Key::Enter);
		harness.run();
		let expected = update(&harness, 0, json!("50"), true);
		assert_eq!(harness.state().commands, [expected]);
	}
}

#[test]
fn text_typed_into_a_corner_radius_field_is_sent_as_that_corners_radius_text() {
	let mut harness = row(vec![CornerRadiusInput::new([1., 2., 3., 4.]).widget_instance()]);
	harness.get_by_label("Bottom Right Radius").click();
	harness.run();
	harness.get_by_role_and_label(Role::TextInput, "Bottom Right Radius").type_text("5");
	harness.key_press(Key::Enter);
	harness.run();
	let expected = update(&harness, 0, json!({ "RadiusText": { "corner": 2, "text": "5" } }), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn dragging_a_corner_radius_field_sends_that_corners_radius_within_one_transaction() {
	let mut harness = row(vec![CornerRadiusInput::new([1., 2., 3., 4.]).widget_instance()]);
	let field = harness.get_by_label("Top Right Radius").rect().center();
	harness.hover_at(field);
	harness.run();
	harness.drag_at(field);
	harness.run();
	for step in 1..=2 {
		harness.hover_at(field + vec2(10. * step as f32, 0.));
		harness.event(Event::MouseMoved(vec2(10., 0.)));
		harness.run();
	}
	harness.drop_at(field + vec2(20., 0.));
	harness.run();
	let start = EditorCommand::WidgetValueCommit {
		layout_target: TARGET,
		widget_id: harness.state().widgets[0].widget_id.0,
		value: any(Value::Null),
	};
	let radius = update(&harness, 0, json!({ "Radius": { "corner": 1, "radius": 3. } }), true);
	assert_eq!(
		harness.state().commands,
		[EditorCommand::AppWindowPointerLock {}.into(), start.into(), radius, EditorCommand::EndTransaction {}.into()]
	);
}

fn number_commands(harness: &Harness<Row>, value: f64) -> (Message, Message) {
	let start = EditorCommand::WidgetValueCommit {
		layout_target: TARGET,
		widget_id: harness.state().widgets[0].widget_id.0,
		value: any(json!(value)),
	};
	(start.into(), EditorCommand::EndTransaction {}.into())
}

#[test]
fn a_number_flicked_and_let_go_within_one_frame_is_not_opened_for_typing() {
	let mut harness = row(vec![NumberInput::new(Some(2.)).tooltip_label("Width").widget_instance()]);
	let field = harness.get_by_role(Role::SpinButton).rect().center();
	harness.hover_at(field);
	harness.run();
	harness.drag_at(field);
	harness.run();
	let released = Event::PointerButton {
		pos: field + vec2(5., 0.),
		button: egui::PointerButton::Primary,
		pressed: false,
		modifiers: Modifiers::NONE,
	};
	harness.input_mut().events.extend([Event::PointerMoved(field + vec2(5., 0.)), released]);
	harness.run();

	assert!(harness.state().commands.is_empty(), "a transaction would clear Redo: {:?}", harness.state().commands);
	assert!(!editor::frame(&harness.ctx, |frame| frame.text_field_focused));
}

#[test]
fn escape_while_dragging_a_number_puts_its_value_back() {
	let mut harness = row(vec![NumberInput::new(Some(2.)).tooltip_label("Width").widget_instance()]);
	let field = harness.get_by_role(Role::SpinButton).rect().center();
	harness.hover_at(field);
	harness.drag_at(field);
	harness.run();
	for step in 1..=2 {
		harness.hover_at(field + vec2(10. * step as f32, 0.));
		harness.event(Event::MouseMoved(vec2(10., 0.)));
		harness.run();
	}
	assert!(editor::frame(&harness.ctx, |frame| frame.pointer_locked));

	// Movement that arrives along with Escape isn't followed
	harness.input_mut().events.push(Event::MouseMoved(vec2(10., 0.)));
	key(&mut harness, Key::Escape);
	assert!(!editor::frame(&harness.ctx, |frame| frame.pointer_locked));
	harness.event(Event::MouseMoved(vec2(10., 0.)));
	harness.drop_at(field + vec2(20., 0.));
	harness.run();

	let (start, end) = number_commands(&harness, 2.);
	let [dragged, restored] = [3., 2.].map(|value| update(&harness, 0, json!(value), true));
	assert_eq!(harness.state().commands, [EditorCommand::AppWindowPointerLock {}.into(), start, dragged, restored, end]);
}

#[test]
fn dragging_a_number_in_the_color_picker_leaves_the_pickers_step_of_history_open() {
	let end: Message = EditorCommand::EndTransaction {}.into();
	for (target, ends) in [(TARGET, true), (LayoutTarget::ColorPickerDetails, false), (LayoutTarget::ColorPickerPickersAndGradient, false)] {
		for goes_away in [false, true] {
			let mut harness = row_in(target, vec![NumberInput::new(Some(2.)).tooltip_label("Red").widget_instance()]);
			let field = harness.get_by_role(Role::SpinButton).rect().center();
			harness.hover_at(field);
			harness.drag_at(field);
			harness.run();
			for step in 1..=2 {
				harness.hover_at(field + vec2(10. * step as f32, 0.));
				harness.event(Event::MouseMoved(vec2(10., 0.)));
				harness.run();
			}
			assert!(harness.state().commands.len() > 1, "{:?}", harness.state().commands);

			// The picker may also close partway through the drag
			if goes_away {
				harness.state_mut().widgets.clear();
			} else {
				harness.drop_at(field + vec2(20., 0.));
			}
			harness.run();
			assert_eq!(harness.state().commands.contains(&end), ends, "{target:?}, goes away: {goes_away}");
		}
	}
}

/// Presses near the right edge of a number input, moves the pointer left, and presses Escape before letting go.
fn cancel_a_press(input: NumberInput, moved: f32, modifiers: Modifiers) -> Harness<'static, Row> {
	let mut harness = row(vec![input.tooltip_label("Width").widget_instance()]);
	let claimed = |harness: &Harness<Row>| editor::frame(&harness.ctx, |frame| frame.escape_cancels_press);
	let right_edge = harness.get_by_role(Role::SpinButton).rect().right_center() - vec2(5., 0.);
	harness.hover_at(right_edge);
	harness.run();
	harness.drag_at(right_edge);
	harness.step();
	if moved > 0. {
		harness.hover_at(right_edge - vec2(moved, 0.));
		harness.step();
	}
	assert!(claimed(&harness));

	harness.key_down_modifiers(modifiers, Key::Escape);
	harness.step();
	assert!(!claimed(&harness));
	harness.drop_at(right_edge - vec2(moved, 0.));
	harness.run();
	harness
}

#[test]
fn escape_puts_the_value_back_while_sliding_a_number_even_with_ctrl_held() {
	for modifiers in [Modifiers::NONE, Modifiers::CTRL] {
		let harness = cancel_a_press(NumberInput::new(Some(0.2)).mode_range(), 20., modifiers);
		let (start, end) = number_commands(&harness, 0.2);
		let restored = update(&harness, 0, json!(0.2), true);
		let commands = &harness.state().commands;
		assert_eq!(commands.len(), 4, "{commands:?}");
		assert_eq!(commands[0], start);
		assert_ne!(commands[1], restored, "the slid value");
		assert_eq!(commands[2..], [restored, end]);
	}
}

#[test]
fn escape_puts_the_value_back_while_holding_an_arrow_even_with_ctrl_held() {
	for modifiers in [Modifiers::NONE, Modifiers::CTRL] {
		let harness = cancel_a_press(NumberInput::new(Some(2.)), 0., modifiers);
		let (start, end) = number_commands(&harness, 2.);
		let [increased, restored] = [3., 2.].map(|value| update(&harness, 0, json!(value), true));
		assert_eq!(harness.state().commands, [start, increased, restored, end]);
	}
}

#[test]
fn picking_a_dropdown_entry_by_keyboard_commits_its_index() {
	let entries = vec![vec![MenuListEntry::new("a").label("Alpha"), MenuListEntry::new("b").label("Beta")]];
	let mut harness = row(vec![DropdownInput::new(entries).selected_index(Some(0)).tooltip_label("Mode").widget_instance()]);
	harness.get_by_role(Role::ComboBox).click();
	harness.run();
	harness.key_press(Key::ArrowDown);
	harness.run();
	harness.key_press(Key::Enter);
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(1), true);
	assert_eq!(harness.state().commands.last(), Some(&expected), "{:?}", harness.state().commands);
}

#[test]
fn a_long_text_button_menu_scrolls_within_the_window() {
	let mut harness = row(vec![menu_button(40)]);
	harness.get_by_label("Menu").click();
	harness.run();
	let menu = editor::frame(&harness.ctx, |frame| frame.floating_menus[0]);
	assert_eq!(menu.bottom(), 310., "the entries end at 305, the padding and border at 310");

	harness.key_press(Key::ArrowUp);
	harness.run();
	click_at(&harness, pos2(menu.center().x, 290.));
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(["40"]), false);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn the_search_box_stays_in_place_while_the_entries_scroll() {
	let mut harness = row(vec![menu_button(40)]);
	harness.get_by_label("Menu").click();
	harness.run();
	harness.event(Event::Text("e".into()));
	harness.run();
	let search = harness.get_by_role(Role::TextInput).rect();

	harness.key_press(Key::ArrowUp);
	harness.run();
	assert_eq!(harness.get_by_role(Role::TextInput).rect(), search);
	click_at(&harness, pos2(search.center().x, 290.));
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(["40"]), false);
	assert_eq!(harness.state().commands.last(), Some(&expected));
}

#[test]
fn the_search_box_keeps_its_full_width_beside_the_scrollbar() {
	let search_inset = |count: usize| {
		let mut harness = row(vec![menu_button(count)]);
		harness.get_by_label("Menu").click();
		harness.run();
		harness.event(Event::Text("e".into()));
		harness.run();
		let menu = editor::frame(&harness.ctx, |frame| frame.floating_menus[0]);
		menu.right() - harness.get_by_role(Role::TextInput).rect().right()
	};
	assert_eq!(search_inset(40), search_inset(3), "it ends as far from the scrolling menu's right edge as in a menu that fits");
}

#[test]
fn typing_in_a_text_button_menu_asks_the_editor_to_search() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	let expected = search_command(&harness, 0, "p");
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn a_reply_shows_its_results_and_enter_commits_the_full_path() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "p", &[&["Edit", "Paste"]]);
	key(&mut harness, Key::Enter);
	let expected = [search_command(&harness, 0, "p"), commit_and_update(&harness, 0, json!(["Edit", "Paste"]), false)];
	assert_eq!(harness.state().commands, expected);
}

#[test]
fn a_reply_to_an_older_search_is_passed_over_and_enter_picks_nothing() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	type_into_menu(&mut harness, "a");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "p", &[&["Edit", "Paste"]]);
	key(&mut harness, Key::Enter);
	let expected = [search_command(&harness, 0, "p"), search_command(&harness, 0, "pa")];
	assert_eq!(harness.state().commands, expected);
}

#[test]
fn a_reply_for_another_widget_is_passed_over() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	let other = WidgetId(harness.state().widgets[0].widget_id.0 + 1);
	reply(&mut harness, other, "p", &[&["Delete"]]);
	key(&mut harness, Key::Enter);
	let expected = search_command(&harness, 0, "p");
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn an_initial_search_shows_the_box_focused_and_asks_the_editor() {
	let menu = TextButton::new("Menu").menu_list_children(edit_entries()).menu_search("co").widget_instance();
	let mut harness = row(vec![menu]);
	open_menu(&mut harness);
	assert!(harness.query_by_role(Role::TextInput).is_some(), "the box shows");
	assert!(editor::frame(&harness.ctx, |frame| frame.text_field_focused), "the box is focused");
	let expected = search_command(&harness, 0, "co");
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn text_typed_into_an_empty_initial_search_box_goes_in_order() {
	let menu = TextButton::new("Menu").menu_list_children(edit_entries()).menu_search("").widget_instance();
	let mut harness = row(vec![menu]);
	open_menu(&mut harness);
	for text in ["m", "e", "r"] {
		type_into_menu(&mut harness, text);
	}
	let expected = search_command(&harness, 0, "mer");
	assert_eq!(harness.state().commands.last(), Some(&expected), "{:?}", harness.state().commands);
}

#[test]
fn text_typed_after_clearing_the_search_goes_in_order() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "a");
	key(&mut harness, Key::Backspace);
	for text in ["e", "x", "p"] {
		type_into_menu(&mut harness, text);
	}
	let expected = search_command(&harness, 0, "exp");
	assert_eq!(harness.state().commands.last(), Some(&expected), "{:?}", harness.state().commands);
}

#[test]
fn an_empty_search_box_leaves_the_navigation_keys_to_the_menu() {
	let menu = || TextButton::new("Menu").menu_list_children(edit_entries()).menu_search("").widget_instance();
	let highlighted_by = |keys: &[Key]| {
		let mut harness = row(vec![menu()]);
		open_menu(&mut harness);
		for &pressed in keys {
			key(&mut harness, pressed);
		}
		harness.event(Event::Text(" ".into()));
		harness.run();
		let picked = commit_and_update(&harness, 0, json!(["Delete"]), false);
		harness.state().commands.contains(&picked)
	};
	assert!(highlighted_by(&[Key::End]), "End highlights the last entry and Space picks it");
	assert!(!highlighted_by(&[Key::Home]));
}

#[test]
fn a_new_search_highlights_its_first_enabled_result() {
	let entries = vec![vec![entry("Edit").children(vec![vec![entry("Copy").disabled(true), entry("Paste")]]), entry("Delete")]];
	let mut harness = row(vec![TextButton::new("Menu").menu_list_children(entries).widget_instance()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "e");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "e", &[&["Edit", "Copy"], &["Edit", "Paste"], &["Delete"]]);
	key(&mut harness, Key::Enter);
	let expected = commit_and_update(&harness, 0, json!(["Edit", "Paste"]), false);
	assert_eq!(harness.state().commands.last(), Some(&expected), "{:?}", harness.state().commands);
}

#[test]
fn clearing_the_search_returns_the_highlight_to_the_held_value() {
	let entries = vec![vec![entry("Alpha"), entry("Beta"), entry("Gamma")]];
	let mut harness = row(vec![DropdownInput::new(entries).selected_index(Some(0)).tooltip_label("Mode").widget_instance()]);
	harness.get_by_role(Role::ComboBox).click();
	harness.run();
	type_into_menu(&mut harness, "g");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "g", &[&["Gamma"]]);
	key(&mut harness, Key::Backspace);
	key(&mut harness, Key::Enter);
	let expected = commit_and_update(&harness, 0, json!(0), true);
	assert_eq!(harness.state().commands.last(), Some(&expected), "{:?}", harness.state().commands);
}

#[test]
fn text_being_typed_is_committed_once_the_window_loses_focus() {
	let mut harness = row(vec![TextInput::new("").tooltip_label("Text").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	harness.event(Event::Text("Typed".into()));
	harness.run();
	assert!(harness.state().commands.is_empty(), "{:?}", harness.state().commands);

	harness.event(Event::WindowFocused(false));
	harness.run();
	harness.event(Event::WindowFocused(true));
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("Typed"), true);
	assert_eq!(harness.state().commands, [expected]);
	assert!(!editor::frame(&harness.ctx, |frame| frame.text_field_focused));
}

#[test]
fn a_math_field_commits_its_text_once_the_window_loses_focus_and_keeps_its_own_focus() {
	let mut harness = row(vec![MathExpressionInput::new("").tooltip_label("Expression").widget_instance()]);
	harness.get_by_role(Role::MultilineTextInput).click();
	harness.run();
	harness.event(Event::Text("7".into()));
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("7"), true);
	assert!(!harness.state().commands.contains(&expected));

	harness.event(Event::WindowFocused(false));
	harness.run();
	assert!(harness.state().commands.contains(&expected), "{:?}", harness.state().commands);
	assert!(editor::frame(&harness.ctx, |frame| frame.text_field_focused));
}

#[test]
fn picking_a_result_leaves_no_text_field_focused() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "p", &[&["Edit", "Paste"]]);
	let search = harness.get_by_role(Role::TextInput).rect();
	let result = pos2(search.center().x, search.bottom() + 10.);
	harness.hover_at(result);
	harness.drag_at(result);
	harness.step();
	harness.drop_at(result);
	harness.step();
	let expected = commit_and_update(&harness, 0, json!(["Edit", "Paste"]), false);
	assert_eq!(harness.state().commands.last(), Some(&expected), "{:?}", harness.state().commands);
	assert!(!editor::frame(&harness.ctx, |frame| frame.text_field_focused), "the pick pass leaves the search box unfocused");
}

#[test]
fn the_same_reply_to_a_search_asked_again_shows_the_changed_entries() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "p", &[&["Edit", "Paste"]]);
	let button = edit_menu_button(&mut harness);
	button.menu_list_children[0][0].children[0][1].disabled = true;
	button.menu_list_children_hash = 1;
	harness.run();
	reply(&mut harness, widget_id, "p", &[&["Edit", "Paste"]]);
	key(&mut harness, Key::Enter);
	let expected = [search_command(&harness, 0, "p"), search_command(&harness, 0, "p")];
	assert_eq!(harness.state().commands, expected, "the now disabled Paste is not picked");
}

#[test]
fn leaving_a_submenu_refocuses_an_empty_initial_search_box() {
	let menu = TextButton::new("Menu").menu_list_children(edit_entries()).menu_search("").widget_instance();
	let mut harness = row(vec![menu]);
	open_menu(&mut harness);
	key(&mut harness, Key::ArrowDown);
	key(&mut harness, Key::ArrowRight);
	assert!(!editor::frame(&harness.ctx, |frame| frame.text_field_focused), "the submenu takes the keys");
	key(&mut harness, Key::ArrowLeft);
	assert!(editor::frame(&harness.ctx, |frame| frame.text_field_focused));
}

#[test]
fn enter_in_the_frame_of_a_letter_waits_for_the_search_with_that_letter() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "p");
	let widget_id = harness.state().widgets[0].widget_id;
	reply(&mut harness, widget_id, "p", &[&["Edit", "Paste"]]);
	let enter = Event::Key {
		key: Key::Enter,
		pressed: true,
		modifiers: Modifiers::NONE,
		repeat: false,
		physical_key: None,
	};
	harness.input_mut().events.extend([Event::Text("a".into()), enter]);
	harness.run();
	let expected = [search_command(&harness, 0, "p"), search_command(&harness, 0, "pa")];
	assert_eq!(harness.state().commands, expected, "Paste, the result for \"p\", is not picked");
}

#[test]
fn searches_that_two_levels_ask_in_one_frame_both_reach_the_editor() {
	let mut harness = row(vec![edit_menu()]);
	open_menu(&mut harness);
	type_into_menu(&mut harness, "e");
	key(&mut harness, Key::ArrowDown);
	key(&mut harness, Key::ArrowRight);
	type_into_menu(&mut harness, "c");
	let asked = harness.state().commands.len();
	let button = edit_menu_button(&mut harness);
	button.menu_list_children_hash = 1;
	button.menu_list_children[0][0].children_hash = 1;
	harness.run();
	let expected = [search_command(&harness, 0, "e"), submenu_search_command(&harness, 0, &["Edit"], "c")];
	assert_eq!(harness.state().commands[asked..], expected);
}

#[test]
fn a_popover_button_without_a_popover_asks_the_editor_with_a_null_update() {
	let mut harness = row(vec![PopoverButton::new().tooltip_label("New Node").widget_instance()]);
	harness.get_by_label("New Node").click();
	harness.run();
	let expected = update(&harness, 0, Value::Null, false);
	assert_eq!(harness.state().commands, [expected]);
	assert!(editor::frame(&harness.ctx, |frame| frame.floating_menus.is_empty()), "its own popover stays shut");
}

#[test]
fn a_popover_closes_once_its_layout_is_empty() {
	let popover_button = |popover_layout: Layout| PopoverButton::new().tooltip_label("Options").popover_layout(popover_layout).widget_instance();
	let shown = |harness: &Harness<Row>| editor::frame(&harness.ctx, |frame| !frame.floating_menus.is_empty());

	let mut harness = row(vec![popover_button(Layout(vec![LayoutGroup::row(vec![menu_button(3)])]))]);
	harness.get_by_label("Options").click();
	harness.run();
	assert!(shown(&harness));

	let filled = std::mem::replace(&mut harness.state_mut().widgets[0].widget, popover_button(Layout::default()).widget);
	harness.run();
	assert!(!shown(&harness));

	harness.state_mut().widgets[0].widget = filled;
	harness.run();
	assert!(!shown(&harness), "it takes another click to open again");
}

#[test]
fn a_color_picker_opens_again_after_another_took_over_from_it() {
	let color_input = |label: &str| ColorInput::new(FillChoice::None).tooltip_label(label).widget_instance();
	let mut harness = row(vec![color_input("First"), color_input("Second")]);
	let opened = |harness: &Harness<Row>| {
		let command = EditorCommand::OpenColorPicker {
			initial_value: FillChoiceSRGBA8(FillChoice::None),
			allow_none: true,
			disabled: false,
		};
		let message = Message::from(command);
		harness.state().commands.iter().filter(|sent| **sent == message).count()
	};

	// Unlike with the pointer, the second opens without a press outside the first closing it
	for label in ["First", "Second"] {
		harness.get_by_label(label).click_accesskit();
		harness.run_steps(3);
	}
	assert_eq!(opened(&harness), 2);

	click_at(&harness, pos2(500., 280.));
	harness.run_steps(3);
	assert!(editor::frame(&harness.ctx, |frame| frame.floating_menus.is_empty()));

	harness.get_by_label("First").click_accesskit();
	harness.run_steps(3);
	assert_eq!(opened(&harness), 3);
}

#[test]
fn an_anchored_popover_button_is_drawn_open() {
	let drawn_open = |harness: &Harness<Row>| {
		harness
			.output()
			.shapes
			.iter()
			.any(|clipped| matches!(&clipped.shape, Shape::Rect(rect) if rect.fill == theme::COLOR_5_DULLGRAY))
	};
	let mut harness = row(vec![PopoverButton::new().tooltip_label("New Node").widget_instance()]);
	harness.get_by_label("New Node").click();
	harness.run();
	harness.hover_at(pos2(500., 200.));
	harness.run();
	assert!(!drawn_open(&harness));

	let diff = vec![WidgetDiff {
		widget_path: Vec::new(),
		new_value: DiffUpdate::Layout(Layout(vec![LayoutGroup::row(vec![menu_button(3)])])),
	}];
	let message = FrontendMessage::UpdateLayout {
		layout_target: LayoutTarget::ContextMenu,
		diff,
	};
	assert!(harness.state_mut().stores.apply(message).is_none());
	harness.run();
	assert!(drawn_open(&harness));
}

#[test]
fn a_ribbon_entry_picked_sends_its_value() {
	let panel = RibbonPanel {
		label: "Panel".into(),
		entries: vec![vec![entry("a"), entry("b")]],
	};
	let mut harness = row(vec![RibbonButton::new("NodeCategoryColor24px", "Color").panels(vec![panel]).tooltip_label("Color").widget_instance()]);
	harness.get_by_label("Color").click();
	harness.run();
	harness.get_by_label("b").click();
	harness.run();
	let expected = update(&harness, 0, json!("b"), false);
	assert_eq!(harness.state().commands, [expected]);
	assert!(editor::frame(&harness.ctx, |frame| frame.floating_menus.is_empty()), "the ribbon closes");
}

#[test]
fn a_ribbon_entry_offers_its_value_to_drag_out() {
	let panel = RibbonPanel {
		label: "Panel".into(),
		entries: vec![vec![entry("a"), entry("b")]],
	};
	let mut harness = row(vec![RibbonButton::new("NodeCategoryColor24px", "Color").panels(vec![panel]).tooltip_label("Color").widget_instance()]);
	harness.get_by_label("Color").click();
	harness.run();
	harness.get_by_label("b").hover();
	harness.run();
	let expected = update(&harness, 0, json!("b"), false);
	assert_eq!(offered(&harness).map(|(_, start)| start), Some(expected));
}

fn drag_out_button() -> WidgetInstance {
	IconButton::new("NewLayer", 24).tooltip_label("New Layer").drags_out(true).widget_instance()
}

fn offered(harness: &Harness<Row>) -> Option<(Id, Message)> {
	editor::frame(&harness.ctx, |frame| frame.drag_out.take()).map(|button| (button.id, button.start.into()))
}

#[test]
fn a_button_that_drags_out_offers_its_action_while_hovered() {
	let mut harness = row(vec![drag_out_button(), IconButton::new("Trash", 24).tooltip_label("Delete").widget_instance()]);
	let id = widget_id(TARGET, &harness.state().widgets[0]);
	harness.get_by_label("Delete").hover();
	harness.run();
	assert_eq!(offered(&harness), None, "a button that doesn't drag out");
	harness.get_by_label("New Layer").hover();
	harness.run();
	assert_eq!(offered(&harness), Some((id, commit_and_update(&harness, 0, Value::Null, true))));

	harness.state_mut().widgets[0] = IconButton::new("NewLayer", 24).tooltip_label("New Layer").drags_out(true).disabled(true).widget_instance();
	harness.run();
	assert_eq!(offered(&harness), None, "while disabled");
}

#[test]
fn a_release_back_on_a_dragged_out_button_is_no_click() {
	let mut harness = row(vec![drag_out_button()]);
	let id = widget_id(TARGET, &harness.state().widgets[0]);
	let center = harness.get_by_label("New Layer").rect().center();
	for released_with_the_drag_out in [false, true] {
		harness.hover_at(center);
		harness.drag_at(center);
		harness.run();
		editor::frame(&harness.ctx, |frame| frame.dragged_out = Some(id));
		if !released_with_the_drag_out {
			harness.run();
		}
		harness.drop_at(center);
		harness.run();
		assert!(harness.state().commands.is_empty(), "released with the drag out: {released_with_the_drag_out}");
	}
}

#[test]
fn enter_does_not_press_a_button_that_drags_out_again() {
	let mut harness = row(vec![drag_out_button()]);
	let id = widget_id(TARGET, &harness.state().widgets[0]);
	harness.run();
	harness.ctx.memory_mut(|memory| memory.request_focus(id));
	key(&mut harness, Key::Enter);
	key(&mut harness, Key::Enter);
	let expected = commit_and_update(&harness, 0, Value::Null, true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn a_text_button_that_drags_out_offers_its_action_while_hovered() {
	let mut harness = row(vec![TextButton::new("New Custom Node").drags_out(true).widget_instance()]);
	let id = widget_id(TARGET, &harness.state().widgets[0]);
	harness.get_by_label("New Custom Node").hover();
	harness.run();
	assert_eq!(offered(&harness), Some((id, commit_and_update(&harness, 0, json!([]), true))));
}

#[test]
fn the_status_bar_spaces_its_progress_and_counts() {
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::{ProgressBar, Separator, SeparatorStyle, TextLabel};

	let ctx = egui::Context::default();
	ctx.set_fonts(theme::font_definitions());
	theme::register(&ctx);
	let style = SpanStyle {
		row_height: 24.,
		widget_height: 24.,
		class: SpanClass::StatusBarInfo,
	};
	let widgets = [
		Separator::new(SeparatorStyle::Section).widget_instance(),
		TextLabel::new("Vectorize").disabled(true).widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		IconButton::new("CloseX", 16).widget_instance(),
		Separator::new(SeparatorStyle::Related).widget_instance(),
		ProgressBar::new(Some(0.5)).widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		TextButton::new("1 Node Stopped").icon("Stopped").flush(true).narrow(true).widget_instance(),
	];

	let mut items = Vec::new();
	let mut placed = Vec::new();
	let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
		items = flex_items(ui, &widgets, style);
		placed = flex::place(&items, natural_width(ui, &widgets, style));
	});
	output.textures_delta.clear();

	let margins: Vec<_> = items.iter().map(|item| item.margin_left).collect();
	assert_eq!(margins, [0.; 8]);
	assert_eq!(items[5].natural(), 80.);
	assert!(
		placed.iter().zip(&items).all(|((_, width), item)| (width - item.natural()).abs() < 0.01),
		"nothing is squeezed at the row's natural width"
	);
}

#[test]
fn the_status_bar_cuts_off_only_a_name_wider_than_its_limit() {
	use graphite_editor::messages::layout::utility_types::layout_widget::WidgetSizing;
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;

	let ctx = egui::Context::default();
	ctx.set_fonts(theme::font_definitions());
	theme::register(&ctx);
	let style = SpanStyle {
		row_height: 24.,
		widget_height: 24.,
		class: SpanClass::StatusBarInfo,
	};

	for (name, cut_off) in [("Vectorize", false), ("A custom name for a node that is much longer than usual", true)] {
		let widgets = [TextLabel::new(name).disabled(true).sizing(WidgetSizing::default().max_width(160)).widget_instance()];
		let mut stores = Stores::default();
		let mut width = 0.;
		let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
			width = natural_width(ui, &widgets, style);
			let mut row = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(Pos2::ZERO, vec2(width, 24.))));
			let mut cx = Cx {
				stores: &mut stores,
				commands: &mut Vec::new(),
			};
			show(&mut row, &mut cx, &widgets, Direction::Row, LayoutTarget::StatusBarInfo, style);
		});
		output.textures_delta.clear();

		let elided: Vec<_> = output
			.shapes
			.iter()
			.filter_map(|clipped| match &clipped.shape {
				Shape::Text(text) => Some(text.galley.elided),
				_ => None,
			})
			.collect();
		assert_eq!(elided, [cut_off], "{name}");
		assert_eq!(width == 160., cut_off, "{name} is {width} wide");
	}
}

#[test]
fn keys_press_again_what_was_clicked_in_a_dialog() {
	let presses = |target, widget: WidgetInstance, label: &str, pressed: Key| {
		let mut harness = row_in(target, vec![widget]);
		harness.get_by_label(label).click();
		harness.run();
		let clicked = harness.state().commands.len();
		assert_eq!(clicked, 1);

		key(&mut harness, pressed);
		harness.state().commands.len() - clicked
	};
	let button = || TextButton::new("Apply").widget_instance();
	let checkbox = || CheckboxInput::new(false).tooltip_label("Snap").widget_instance();

	assert_eq!(presses(LayoutTarget::DialogButtons, button(), "Apply", Key::Space), 1);
	assert_eq!(presses(LayoutTarget::DialogButtons, button(), "Apply", Key::Enter), 1);
	assert_eq!(presses(LayoutTarget::DialogColumn1, checkbox(), "Snap", Key::Space), 1);
	assert_eq!(presses(LayoutTarget::DialogColumn1, checkbox(), "Snap", Key::Enter), 0, "browsers toggle a checkbox with only Space");
	assert_eq!(presses(TARGET, button(), "Apply", Key::Space), 0, "outside of a dialog");
}

fn copy_after_dragging_over(harness: &mut Harness<Row>, rect: Rect, width: f32) -> Option<String> {
	harness.hover_at(rect.left_top() + vec2(1., 1.));
	harness.drag_at(rect.left_top() + vec2(1., 1.));
	harness.hover_at(rect.left_bottom() + vec2(width, -1.));
	harness.drop_at(rect.left_bottom() + vec2(width, -1.));
	harness.run();

	harness.event(Event::Copy);
	harness.step();
	harness.output().platform_output.commands.iter().find_map(|command| match command {
		egui::OutputCommand::CopyText(text) => Some(text.clone()),
		_ => None,
	})
}

#[test]
fn holding_space_clicks_once_when_it_is_released() {
	for (widget, label) in [
		(TextButton::new("Apply").widget_instance(), "Apply"),
		(CheckboxInput::new(false).tooltip_label("Snap").widget_instance(), "Snap"),
	] {
		let mut harness = row_in(LayoutTarget::DialogColumn1, vec![widget]);
		harness.get_by_label(label).click();
		harness.run();

		for _ in 0..3 {
			harness.key_down(Key::Space);
			harness.run();
		}
		assert_eq!(harness.state().commands.len(), 1, "{label} while held");

		harness.key_up(Key::Space);
		harness.run();
		assert_eq!(harness.state().commands.len(), 2, "{label} once released");
	}
}

#[test]
fn only_the_paragraphs_of_a_dialog_can_be_selected() {
	let copied = |target, multiline| {
		let mut harness = row_in(target, vec![TextLabel::new("Commit abc123").multiline(multiline).widget_instance()]);
		harness.run();
		let rect = harness.get_by_role(Role::Label).rect();
		copy_after_dragging_over(&mut harness, rect, 40.)
	};

	let part = copied(LayoutTarget::DialogColumn1, true).expect("a paragraph is selectable");
	assert!(
		"Commit abc123".starts_with(&part) && !part.is_empty() && part.len() < "Commit abc123".len(),
		"only what was dragged over: {part}"
	);
	assert_eq!(copied(LayoutTarget::DialogColumn1, false), None);
	assert_eq!(copied(TARGET, true), None);
}

#[test]
fn a_disabled_text_area_can_be_selected_but_not_edited() {
	let mut harness = row(vec![TextAreaInput::new("Raw text".to_string()).disabled(true).widget_instance()]);
	harness.run();
	let rect = harness.get_by_role(Role::MultilineTextInput).rect();
	assert_eq!(copy_after_dragging_over(&mut harness, rect, rect.width() - 1.).as_deref(), Some("Raw text"));

	harness.event(Event::Text("typed".into()));
	harness.event(Event::Cut);
	harness.run();
	assert_eq!(harness.get_by_role(Role::MultilineTextInput).value().as_deref(), Some("Raw text"));

	key(&mut harness, Key::Escape);
	assert!(!editor::frame(&harness.ctx, |frame| frame.text_field_focused));
	assert!(harness.state().commands.is_empty(), "nothing was edited");
}

fn undo(harness: &mut Harness<Row>) {
	harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
	harness.run();
}

#[test]
fn undo_in_a_text_field_does_not_bring_back_the_text_of_the_layer_edited_before() {
	let mut harness = row(vec![TextInput::new("Lake").tooltip_label("Name").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	harness.get_by_role(Role::TextInput).type_text("River");
	harness.key_press(Key::Enter);
	harness.run();

	let Widget::TextInput(input) = &mut *harness.state_mut().widgets[0].widget else {
		panic!("the row holds a text input")
	};
	input.value = "Hill".into();
	harness.run();
	harness.state_mut().commands.clear();
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	undo(&mut harness);
	harness.key_press(Key::Enter);
	harness.run();
	assert!(harness.state().commands.is_empty(), "{:?}", harness.state().commands);
}

#[test]
fn undo_in_a_text_field_passes_over_caret_moves() {
	let mut harness = row(vec![TextInput::new("Lake").tooltip_label("Name").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	harness.get_by_role(Role::TextInput).type_text("River");
	harness.run();

	// Each step becomes one to undo after resting for a second
	harness.run_steps(6);
	for caret_key in [Key::Home, Key::ArrowRight, Key::End] {
		harness.key_press(caret_key);
		harness.run_steps(6);
	}

	undo(&mut harness);
	harness.key_press(Key::Enter);
	harness.run();
	assert!(harness.state().commands.is_empty(), "back to the text before typing: {:?}", harness.state().commands);
}

#[test]
fn ctrl_and_tab_type_nothing_in_a_multi_line_text_field() {
	let mut harness = row(vec![TextAreaInput::new("Lake").tooltip_label("Text").widget_instance()]);
	harness.get_by_role(Role::MultilineTextInput).click();
	harness.run();
	for modifiers in [Modifiers::CTRL, Modifiers::CTRL | Modifiers::SHIFT] {
		harness.key_press_modifiers(modifiers, Key::Tab);
		harness.run();
	}
	harness.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("Lake"), false);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn a_right_or_middle_click_on_selected_text_keeps_it_selected() {
	for button in [PointerButton::Secondary, PointerButton::Middle] {
		let mut harness = row(vec![TextInput::new("Lake").tooltip_label("Name").widget_instance()]);
		harness.get_by_role(Role::TextInput).click();
		harness.run();

		let on_text = harness.get_by_role(Role::TextInput).rect().left_center() + vec2(10., 0.);
		harness.hover_at(on_text);
		for pressed in [true, false] {
			harness.event(Event::PointerButton {
				pos: on_text,
				button,
				pressed,
				modifiers: Modifiers::NONE,
			});
		}
		harness.run();
		let selected = editor::frame(&harness.ctx, |frame| frame.text_field_selection.clone());
		assert_eq!(selected.as_deref(), Some("Lake"), "{button:?}");
	}
}

#[test]
fn a_middle_click_does_not_focus_a_text_field() {
	let mut harness = row(vec![TextInput::new("Lake").tooltip_label("Name").widget_instance()]);
	harness.get_by_role(Role::TextInput).click_button(PointerButton::Middle);
	harness.run();
	assert!(!editor::frame(&harness.ctx, |frame| frame.text_field_focused));
}

#[test]
fn a_multi_line_text_field_focused_after_it_was_given_other_text_has_the_caret_at_the_end() {
	let mut harness = row(vec![TextAreaInput::new("Lake").tooltip_label("Text").widget_instance()]);
	let id = widget_id(TARGET, &harness.state().widgets[0]);
	let append = |harness: &mut Harness<Row>, text: &str| {
		inputs::field_input::focus(&harness.ctx, id);
		harness.run();
		harness.event(Event::Text(text.into()));
		harness.key_press(Key::Home);
		harness.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
		harness.run();
		assert!(harness.state().commands.len() == 1, "{:?}", harness.state().commands);
		harness.state_mut().commands.remove(0)
	};
	harness.run();
	assert_eq!(append(&mut harness, "s"), commit_and_update(&harness, 0, json!("Lakes"), false));

	let Widget::TextAreaInput(input) = &mut *harness.state_mut().widgets[0].widget else {
		panic!("the row holds a text area")
	};
	input.value = "Hill".into();
	harness.run();
	assert_eq!(append(&mut harness, "s"), commit_and_update(&harness, 0, json!("Hills"), false));
}

#[test]
fn dragging_a_selection_below_a_multi_line_text_field_scrolls_it() {
	let lines = (1..=20).map(|line| line.to_string()).collect::<Vec<_>>().join("\n");
	let mut harness = row(vec![TextAreaInput::new(lines).tooltip_label("Text").widget_instance()]);
	let top = |harness: &Harness<Row>| harness.get_by_role(Role::MultilineTextInput).rect().top();
	let unscrolled = top(&harness);
	let start = harness.get_by_role(Role::MultilineTextInput).rect().left_top() + vec2(8., 8.);
	harness.hover_at(start);
	harness.drag_at(start);
	harness.hover_at(start + vec2(0., 150.));
	harness.run_steps(20);
	assert!(top(&harness) < unscrolled, "{} from {unscrolled}", top(&harness));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn page_down_in_a_multi_line_text_field_moves_the_caret_by_two_of_its_three_lines() {
	let mut harness = row(vec![TextAreaInput::new("1\n2\n3\n4\n5").tooltip_label("Text").widget_instance()]);
	harness.get_by_role(Role::MultilineTextInput).click();
	harness.run();
	harness.key_press_modifiers(Modifiers::CTRL, Key::Home);
	harness.run();
	harness.key_press(Key::PageDown);
	harness.key_press_modifiers(Modifiers::SHIFT, Key::PageDown);
	harness.run();
	let selected = editor::frame(&harness.ctx, |frame| frame.text_field_selection.clone());
	assert_eq!(selected.as_deref(), Some("3\n4\n"));
}

#[test]
fn ctrl_and_backspace_in_a_text_field_deletes_a_whole_decimal_number() {
	let mut harness = row(vec![TextInput::new("2 1.25").tooltip_label("Dashes").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	key(&mut harness, Key::End);
	harness.key_press_modifiers(Modifiers::CTRL, Key::Backspace);
	harness.key_press(Key::Enter);
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("2 "), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn keys_pressed_in_a_math_expression_before_it_is_analyzed_wait_and_keep_their_order() {
	let mut harness = row(vec![MathExpressionInput::new("").tooltip_label("Expression").widget_instance()]);
	harness.get_by_role(Role::MultilineTextInput).click();
	harness.run();

	let analyze = |harness: &Harness<Row>, source: &str, caret: u32| -> Message {
		EditorCommand::AnalyzeMathExpression {
			layout_target: TARGET,
			widget_id: harness.state().widgets[0].widget_id.0,
			source: source.into(),
			caret: Some(caret),
			asked: false,
		}
		.into()
	};
	for text in ["a", "b"] {
		harness.event(Event::Text(text.into()));
	}
	harness.key_press(Key::ArrowLeft);
	harness.event(Event::Text("c".into()));
	harness.step();
	assert_eq!(harness.state().commands.last(), Some(&analyze(&harness, "ab", 2)));

	let analysis = FrontendMessage::UpdateMathExpressionAnalysis {
		widget_id: harness.state().widgets[0].widget_id,
		source: "ab".into(),
		tokens: Vec::new(),
		tooltips: Vec::new(),
		completions: None,
	};
	assert!(harness.state_mut().stores.apply(analysis).is_none());
	harness.run_steps(3);
	assert_eq!(harness.state().commands.last(), Some(&analyze(&harness, "acb", 2)));
}

#[test]
fn leaving_a_math_expression_keeps_the_edits_that_were_waiting_for_it_to_be_analyzed() {
	let mut harness = row(vec![MathExpressionInput::new("").tooltip_label("Expression").widget_instance()]);
	harness.get_by_role(Role::MultilineTextInput).click();
	harness.run();

	let left = Event::Key {
		key: Key::ArrowLeft,
		pressed: true,
		modifiers: Modifiers::NONE,
		repeat: false,
		physical_key: None,
	};
	let text = |text: &str| Event::Text(text.into());
	harness.input_mut().events.extend([text("a"), text("b"), left, text("c")]);
	harness.step();
	click_at(&harness, pos2(500., 280.));
	harness.run();
	let expected = commit_and_update(&harness, 0, json!("acb"), true);
	assert_eq!(harness.state().commands.last(), Some(&expected));
}

#[test]
fn deleting_a_word_selected_in_the_same_frame_deletes_only_that() {
	let mut harness = row(vec![TextInput::new("1.25 abc").tooltip_label("Name").widget_instance()]);
	harness.get_by_role(Role::TextInput).click();
	harness.run();
	key(&mut harness, Key::End);
	let press = |key: Key, modifiers: Modifiers| Event::Key {
		key,
		pressed: true,
		modifiers,
		repeat: false,
		physical_key: None,
	};
	let events = [press(Key::ArrowLeft, Modifiers::CTRL | Modifiers::SHIFT), press(Key::Backspace, Modifiers::CTRL)];
	harness.input_mut().events.extend(events);
	harness.step();
	key(&mut harness, Key::Enter);
	let expected = commit_and_update(&harness, 0, json!("1.25 "), true);
	assert_eq!(harness.state().commands, [expected]);
}

#[test]
fn the_pivot_options_open_with_their_types_and_a_menu_for_several_layers() {
	let state = PivotGizmoState {
		gizmo_type: PivotGizmoType::Average,
		..Default::default()
	};
	// Its separators have no names
	let builder = Harness::builder().with_accessibility_check(false);
	let mut harness = build_row(builder, TARGET, SpanStyle::default(), vec![pivot_options_widget(state, true)]);
	harness.get_by_label("Pivot Options").click();
	harness.run();
	assert!(harness.query_by_label("Custom").is_some() && harness.query_by_label("Origins").is_some());

	// From the average point, the individual origins are two down
	harness.get_by_role(Role::ComboBox).click();
	harness.run();
	[Key::ArrowDown, Key::ArrowDown, Key::Enter].into_iter().for_each(|key| {
		harness.key_press(key);
		harness.run();
	});
	let individual_origins = format!("{:?}", json!(2));
	let committed = |message: &Message| {
		let message = format!("{message:?}");
		message.contains("WidgetValueCommit") && message.contains(&individual_origins)
	};
	assert!(harness.state().commands.iter().any(committed), "{:?}", harness.state().commands);
}

fn drag_files_over_a_dropdown(dropdown: DropdownInput, has_files: bool) -> Option<DropTarget> {
	let mut harness = row(vec![dropdown.tooltip_label("File").widget_instance()]);
	let position = harness.get_by_role(Role::ComboBox).rect().center();
	editor::frame(&harness.ctx, |frame| frame.incoming_drag = Some(IncomingDrag { position, has_files }));
	harness.run();
	editor::frame(&harness.ctx, |frame| frame.claimed_drop.clone())
}

#[test]
fn only_an_enabled_dropdown_that_takes_files_claims_the_files_dragged_over_it() {
	let dropdown = || DropdownInput::new(vec![vec![entry("a")]]);
	let taking_files = || dropdown().on_file_drop(|_| Message::NoOp);
	assert!(matches!(drag_files_over_a_dropdown(taking_files(), true), Some(DropTarget::Widget { layout_target: TARGET, .. })));
	assert_eq!(drag_files_over_a_dropdown(taking_files(), false), None, "dragging something other than files");
	assert_eq!(drag_files_over_a_dropdown(taking_files().disabled(true), true), None, "disabled");
	assert_eq!(drag_files_over_a_dropdown(dropdown(), true), None, "taking no files");
}
