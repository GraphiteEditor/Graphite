use super::*;
use crate::stores::Stores;
use crate::theme;
use egui::{Key, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{BreadcrumbTrailButtons, IconButton, TextButton};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{CheckboxInput, DropdownInput, MenuListEntry, NumberInput, RadioEntryData, RadioInput, TextInput};
use graphite_editor::messages::prelude::Message;

const TARGET: LayoutTarget = LayoutTarget::ToolOptions;

struct Row {
	stores: Stores,
	commands: Vec<Message>,
	widgets: Vec<WidgetInstance>,
}

fn row<'a>(widgets: Vec<WidgetInstance>) -> Harness<'a, Row> {
	Harness::builder()
		.with_size(vec2(600., 300.))
		.with_context_setup(|ctx| {
			ctx.set_fonts(theme::font_definitions());
			theme::register(ctx);
		})
		.build_ui_state(
			|ui, row: &mut Row| {
				let mut cx = Cx {
					stores: &mut row.stores,
					commands: &mut row.commands,
				};
				show(ui, &mut cx, &row.widgets, Direction::Row, TARGET, SpanStyle::default());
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

#[test]
fn clicking_a_checkbox_commits_its_toggled_value() {
	let mut harness = row(vec![CheckboxInput::new(false).tooltip_label("Snap").widget_instance()]);
	harness.get_by_label("Snap").click();
	harness.run();
	let expected = commit_and_update(&harness, 0, json!(true), true);
	assert_eq!(harness.state().commands, [expected]);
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
