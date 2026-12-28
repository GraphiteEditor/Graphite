use crate::components::editor::{self, Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::layout::place;
use crate::components::widgets::buttons::text_button::{self, TextButtonShape};
use crate::components::widgets::inputs::field_input::{self, FieldInputProps, text_editing, words};
use crate::components::widgets::labels::{icon_label, text_label};
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, ContainerAtom, CursorIcon, Event, FontId, Frame, Id, IdSalt, Key, Margin, Pos2, Rect, Sense, SurrenderFocusOn, TextBuffer, TextEdit, TextWrapMode, Ui, UiBuilder, Vec2,
	pos2, vec2,
};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{MenuDirection, TextButton};
use graphite_wasm_wrapper::EditorCommand;

const READ_ONLY_TEXT: &str = "The contents of this built-in node are shared by all its instances and read-only";
const READ_ONLY_ICON: &str = "PadlockLocked";
const BANNER_TOP: f32 = 8.;
const BANNER_GAP: f32 = 8.;
const BANNER_PADDING: (f32, f32, f32, f32) = (4., 4., 4., 8.);
const BANNER_RADIUS: u8 = 4;
const BUTTON_HEIGHT: f32 = 24.;
const DESCRIPTION_SIZE: Vec2 = vec2(300., 200. + 2. * field_input::TEXTAREA_MARGIN);
const NAME_INPUT_HEIGHT: f32 = 24.;
const NAME_INPUT_PADDING: f32 = 4.;
const NAME_INPUT_RADIUS: f32 = 2.;

const DIMMED: &str = "dimmed";
const ICON: &str = "icon";
const BUTTON: &str = "button";

#[derive(Clone, Debug)]
pub(crate) struct GraphStyle {
	pub banner: AtomLayoutStyle,
	pub banner_top: f32,
	pub button_height: f32,
	pub description: Vec2,
}

impl WidgetStyle for GraphStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> GraphStyle {
	let (top, right, bottom, left) = BANNER_PADDING;
	GraphStyle {
		banner: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: Vec2::ZERO,
			gap: BANNER_GAP,
			frame: Frame::new().fill(COLOR_3_DARKGRAY).corner_radius(BANNER_RADIUS).inner_margin(Margin {
				left: left as i8,
				right: right as i8,
				top: top as i8,
				bottom: bottom as i8,
			}),
			text_style: TextVisuals {
				font_id: FONT,
				color: COLOR_E_NEARWHITE,
			},
			image_tint: COLOR_E_NEARWHITE,
		},
		banner_top: BANNER_TOP,
		button_height: BUTTON_HEIGHT,
		description: DESCRIPTION_SIZE,
	}
}

#[derive(Clone, Debug)]
pub(crate) struct NameInputStyle {
	pub frame: Frame,
	pub height: f32,
	pub text: TextVisuals,
	pub caret_width: f32,
}

impl WidgetStyle for NameInputStyle {}

pub(crate) fn name_input_style(args: &StyleArgs<'_>) -> NameInputStyle {
	NameInputStyle {
		frame: Frame::new()
			.fill(COLOR_1_NEARBLACK)
			.corner_radius(NAME_INPUT_RADIUS as u8)
			.inner_margin(Margin::symmetric(NAME_INPUT_PADDING as i8, 0)),
		height: NAME_INPUT_HEIGHT,
		text: TextVisuals {
			font_id: FONT,
			color: if args.classes.has_class(DIMMED) { COLOR_A_SOFTGRAY } else { COLOR_E_NEARWHITE },
		},
		caret_width: field_input::CARET_WIDTH,
	}
}

fn themed(ui: &Ui) -> GraphStyle {
	theme::style(ui, &Classes::default(), WidgetState::Noninteractive)
}

fn name_input_themed(ui: &Ui, dimmed: bool) -> NameInputStyle {
	theme::style(ui, &Classes::default().with_class_if(DIMMED, dimmed), WidgetState::Noninteractive)
}

#[derive(Clone)]
struct EditingDescription {
	is_import: bool,
	index: usize,
	anchor: Pos2,
	text: String,
	committed_text: String,
	focusing: bool,
}

#[derive(Clone)]
struct NameFieldState {
	text: String,
	focused: bool,
}

#[derive(Clone, Default)]
struct State {
	name_field: Option<NameFieldState>,
	editing_description: Option<EditingDescription>,
}

fn to_screen(cx: &Cx, viewport: Rect, point: Pos2) -> Pos2 {
	viewport.min + cx.stores.node_graph.transform.to_viewport(point).to_vec2()
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let viewport = ui.max_rect();
	let id = id.with("graph");
	let mut state: State = take_state(ui, id).unwrap_or_default();

	if !cx.stores.document.graph_view_overlay_open {
		cx.stores.node_graph.edit_description = None;
		cx.stores.node_graph.tooltip_arrived = false;
		if let Some(editing) = state.editing_description.take() {
			commit_description(cx, editing);
		}
		keep_state(ui, id, state);
		return;
	}

	let mut graph = ui.new_child(UiBuilder::new().id_salt(id).max_rect(viewport));
	graph.shrink_clip_rect(viewport);

	let banner = cx.stores.node_graph.read_only.then(|| banner_rect(&graph, viewport));
	let name_field = name_field_rect(&graph, cx, &state, viewport);
	show_tooltip(&graph, cx, viewport, [banner, name_field]);

	if let Some(banner) = banner
		&& place(&mut graph, banner, |ui| show_read_only_banner(ui, id))
	{
		cx.send(EditorCommand::MakeNetworkEditable {});
	}
	show_description_popover(&graph, cx, &mut state, id, viewport);
	show_name_field(&mut graph, cx, &mut state, id, viewport);

	keep_state(ui, id, state);
}

fn show_tooltip(ui: &Ui, cx: &mut Cx, viewport: Rect, elements: [Option<Rect>; 2]) {
	let arrived = std::mem::take(&mut cx.stores.node_graph.tooltip_arrived);
	let hovered = ui
		.ctx()
		.pointer_hover_pos()
		.is_some_and(|pointer| viewport.contains(pointer) && ui.ctx().layer_id_at(pointer) == Some(ui.layer_id()) && !elements.into_iter().flatten().any(|element| element.contains(pointer)));
	if !hovered {
		return;
	}

	if arrived {
		cx.stores.tooltip.retarget(ui.input(|input| input.time));
	}

	let (label, description) = &cx.stores.node_graph.tooltip;
	editor::offer_tooltip(ui.ctx(), TooltipContent::new(label, description, &None));
}

fn read_only_button() -> TextButton {
	TextButton {
		label: "Edit Contents".into(),
		tooltip_description: "Gives this instance of the node its own editable copy of the contents, so changes don't affect its other instances.".into(),
		..Default::default()
	}
}

fn read_only_banner<'a>(ui: &Ui, style: &GraphStyle) -> ContainerAtom<'a> {
	let layout = &style.banner;
	let mut container = ContainerAtom::new(())
		.gap(layout.gap)
		.frame(layout.frame)
		.min_size(layout.min_size)
		.fallback_text_color(layout.text_style.color)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	let button = text_button::natural_width(ui, &read_only_button(), TextButtonShape::default());
	container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(READ_ONLY_ICON))).atom_align(Align2::LEFT_CENTER));
	container.push_right(text_label::line_atom(READ_ONLY_TEXT, layout.text_style.font_id.clone(), layout.text_style.color).atom_align(Align2::LEFT_CENTER));
	container.push_right(Atom::custom(IdSalt::new(BUTTON), vec2(button, style.button_height)).atom_align(Align2::LEFT_CENTER));
	container
}

fn banner_rect(ui: &Ui, viewport: Rect) -> Rect {
	let style = themed(ui);
	let size = atoms::natural_size(ui, read_only_banner(ui, &style));
	Rect::from_min_size(pos2(viewport.center().x - size.x / 2., viewport.min.y + style.banner_top), size)
}

fn show_read_only_banner(ui: &mut Ui, id: Id) -> bool {
	let banner = ui.max_rect();
	let style = themed(ui);
	let custom = read_only_banner(ui, &style).measure(ui, banner.size()).paint_at(ui, banner);
	if let Some(icon) = atoms::custom_rect(&custom, IdSalt::new(ICON)) {
		icon_label::paint(ui, READ_ONLY_ICON, icon, style.banner.image_tint, false);
	}
	let clicked =
		atoms::custom_rect(&custom, IdSalt::new(BUTTON)).is_some_and(|button| place(ui, button, |ui| ui.add(text_button::TextButton::new(id.with("read-only-banner"), &read_only_button()))).clicked());

	editor::frame(ui.ctx(), |frame| frame.kept_presses.push(banner));
	editor::frame(ui.ctx(), |frame| frame.kept_wheel.push(banner));
	clicked
}

fn commit_description(cx: &mut Cx, mut editing: EditingDescription) -> EditingDescription {
	if editing.text != editing.committed_text {
		let (index, description) = (editing.index, editing.text.clone());
		cx.send(if editing.is_import {
			EditorCommand::SetImportDescription { index, description }
		} else {
			EditorCommand::SetExportDescription { index, description }
		});
		editing.committed_text.clone_from(&editing.text);
	}
	editing
}

fn show_description_popover(ui: &Ui, cx: &mut Cx, state: &mut State, id: Id, viewport: Rect) {
	if let Some(edit) = cx.stores.node_graph.edit_description.take() {
		state.editing_description = Some(EditingDescription {
			is_import: edit.is_import,
			index: edit.index as usize,
			anchor: pos2(edit.anchor.0 as f32, edit.anchor.1 as f32),
			text: edit.description.clone(),
			committed_text: edit.description,
			focusing: true,
		});
	}
	let Some(mut editing) = state.editing_description.take() else { return };
	let at = to_screen(cx, viewport, editing.anchor);
	let popover_id = id.with("description-popover");
	let direction = if editing.is_import { MenuDirection::Right } else { MenuDirection::Left };

	let text_id = popover_id.with("text");
	let close_key = field_input::has_focus(ui.ctx(), text_id) && ui.input(|input| input.modifiers.command && input.key_pressed(Key::Enter));

	let mut open = true;
	let style = themed(ui);
	let output = FloatingMenu::new(popover_id, Rect::from_min_size(at, Vec2::ZERO), MenuType::Popover, direction)
		.stray_closes(false)
		.show(ui, &mut open, |ui| {
			let height = field_input::textarea_height(ui, text_id, style.description.y);
			let (rect, _) = ui.allocate_exact_size(vec2(style.description.x, height), Sense::hover());
			let sizing = ui.is_sizing_pass();
			let output = place(ui, rect, |ui| {
				field_input::FieldInput::new(
					text_id,
					FieldInputProps {
						value: &editing.committed_text,
						textarea: true,
						focus: editing.focusing && !sizing,
						..Default::default()
					},
				)
				.show(ui)
			});
			(output, sizing)
		});

	if let Some((output, sizing)) = output {
		if output.editing && !sizing {
			editing.focusing = false;
		}
		editing.text = output.text;
		if output.text_changed.is_some() {
			editing = commit_description(cx, editing);
		}
	}

	if !open || close_key {
		commit_description(cx, editing);
	} else {
		state.editing_description = Some(editing);
	}
}

fn name_layouter(style: &NameInputStyle, scale: f32) -> impl FnMut(&Ui, &dyn TextBuffer, f32) -> std::sync::Arc<egui::Galley> {
	let font = FontId::new(style.text.font_id.size * scale, style.text.font_id.family.clone());
	let (color, height) = (style.text.color, style.height * scale);
	move |ui: &Ui, text: &dyn TextBuffer, _wrap_width: f32| field_input::layout_line(ui, text.as_str(), font.clone(), color, height)
}

fn name_text_rect(ui: &Ui, cx: &Cx, style: &NameInputStyle, text: &str, viewport: Rect) -> Option<Rect> {
	let field = cx.stores.node_graph.name_field.as_ref()?;
	let scale = cx.stores.node_graph.transform.scale;
	let width = name_layouter(style, scale)(ui, &text, f32::INFINITY).size().x + style.caret_width * scale;
	let anchor = to_screen(cx, viewport, pos2(field.x as f32, field.top as f32));
	let left = if field.align_right { anchor.x - width } else { anchor.x };
	Some(Rect::from_min_size(pos2(left, anchor.y), vec2(width, style.height * scale)))
}

fn name_field_rect(ui: &Ui, cx: &Cx, state: &State, viewport: Rect) -> Option<Rect> {
	let style = name_input_themed(ui, cx.stores.node_graph.name_field.as_ref()?.dimmed);
	let text = state.name_field.as_ref().map(|field| field.text.as_str()).unwrap_or_default();
	let text_rect = name_text_rect(ui, cx, &style, text, viewport)?;
	Some(text_rect.expand2(vec2(style.frame.inner_margin.leftf() * cx.stores.node_graph.transform.scale, 0.)))
}

fn end_name_edit(cx: &mut Cx, state: &mut State, name: Option<String>) {
	if cx.stores.node_graph.name_field.take().is_none() {
		return;
	}
	cx.stores.node_graph.name_field_opens = false;
	state.name_field = None;
	cx.send(EditorCommand::EndGraphNameEdit { name });
}

/// Takes the key that ends the edit, along with what's typed after it.
fn take_ending_key(ui: &Ui) -> Option<Key> {
	ui.input_mut(|input| {
		let ends_edit = |event: &Event| {
			matches!(
				event,
				Event::Key {
					key: Key::Enter | Key::Escape,
					pressed: true,
					..
				}
			)
		};
		let index = input.events.iter().position(ends_edit)?;
		let mut later = input.events.split_off(index).into_iter();
		let Some(Event::Key { key, .. }) = later.next() else { return None };

		let types = |event: &Event| matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Cut);
		input.events.extend(later.filter(|event| !types(event)));
		Some(key)
	})
}

fn show_name_field(ui: &mut Ui, cx: &mut Cx, state: &mut State, id: Id, viewport: Rect) {
	let edit_id = id.with("name-input");
	let Some(dimmed) = cx.stores.node_graph.name_field.as_ref().map(|field| field.dimmed) else {
		state.name_field = None;
		return;
	};

	if std::mem::take(&mut cx.stores.node_graph.name_field_opens) || state.name_field.is_none() {
		let text = cx.stores.node_graph.name_field.as_ref().map(|field| field.name.clone()).unwrap_or_default();
		ui.memory_mut(|memory| memory.request_focus(edit_id));
		field_input::select_all_text(ui, edit_id, &text);
		text_editing::forget_undo_steps(ui, edit_id);
		state.name_field = Some(NameFieldState { text, focused: false });
	}
	let Some(mut field) = state.name_field.take() else { return };

	editor::frame(ui.ctx(), |frame| frame.open_floating_menus += 1);

	// Escape pressed in the frame after the field opened has already taken its focus
	let focused = field.focused || ui.memory(|memory| memory.has_focus(edit_id));
	let ended_by = if focused { take_ending_key(ui) } else { None };

	let scale = cx.stores.node_graph.transform.scale;
	let style = name_input_themed(ui, dimmed);
	let Some(text_rect) = name_text_rect(ui, cx, &style, &field.text, viewport) else { return };
	let background = text_rect.expand2(vec2(style.frame.inner_margin.leftf() * scale, 0.));
	ui.painter().rect_filled(background, f32::from(style.frame.corner_radius.nw) * scale, style.frame.fill);

	// Registered ahead of the text, which takes what's pressed within it
	let padding = ui.interact(background, id.with("name-input-padding"), Sense::CLICK | Sense::DRAG);
	let surrender_focus_on = ui.ctx().options(|options| options.input_options.surrender_focus_on);
	if padding.contains_pointer() {
		ui.ctx().set_cursor_icon(CursorIcon::Text);
		ui.ctx().options_mut(|options| options.input_options.surrender_focus_on = SurrenderFocusOn::Never);
	}

	let mut layouter = name_layouter(&style, scale);
	let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(id.with("name-input-ui")).max_rect(text_rect));
	field_input::style_text_edit(&mut edit_ui, edit_id, style.text.color);
	if focused {
		words::pass_decimal_points(ui, edit_id, &field.text);
	}
	let focused_before = ui.memory(|memory| memory.focused());
	let mut output = TextEdit::singleline(&mut field.text)
		.id(edit_id)
		.frame(Frame::NONE)
		.desired_width(text_rect.width())
		.min_size(text_rect.size())
		.align(Align2::LEFT_CENTER)
		.layouter(&mut layouter)
		.event_filter(field_input::FIELD_EVENT_FILTER)
		.return_key(None)
		.show(&mut edit_ui);
	ui.ctx().options_mut(|options| options.input_options.surrender_focus_on = surrender_focus_on);
	// Only now has the text taken in what was typed ahead of the key
	if let Some(key) = ended_by {
		ui.memory_mut(|memory| memory.surrender_focus(edit_id));
		return end_name_edit(cx, state, (key == Key::Enter).then_some(field.text));
	}
	text_editing::ignore_other_buttons(ui, edit_id, focused_before, &mut output);
	words::select_whole_number(ui, edit_id, &field.text, &mut output);
	field_input::select_from_padding(ui, &padding, edit_id, &mut output);
	text_editing::keep_caret_moves_out_of_undo(ui, edit_id, &field.text);
	field_input::report_selection(ui.ctx(), output.cursor_range, &field.text);
	if output.response.changed() {
		ui.ctx().request_discard("The name field is as wide as its text");
	}

	let has_focus = output.response.has_focus();
	if field.focused && !has_focus {
		return end_name_edit(cx, state, Some(field.text));
	}
	field.focused = has_focus;
	editor::frame(ui.ctx(), |frame| frame.text_field_focused |= has_focus);
	editor::frame(ui.ctx(), |frame| frame.kept_presses.push(background));
	editor::frame(ui.ctx(), |frame| frame.text_field_rects.push(background));
	state.name_field = Some(field);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use egui::Modifiers;
	use graphite_editor::messages::portfolio::document::node_graph::graph_ui::GraphNameField;
	use graphite_editor::messages::prelude::Message;
	use std::cell::Cell;

	const VIEWPORT: Rect = Rect::from_min_max(pos2(40., 30.), pos2(840., 630.));

	fn offered(pointer: impl Fn(Rect) -> Pos2) -> Option<TooltipContent> {
		let ctx = egui::Context::default();
		ctx.set_fonts(font_definitions());
		register(&ctx);
		let mut stores = Stores::default();
		stores.document.graph_view_overlay_open = true;
		stores.node_graph.read_only = true;
		stores.node_graph.tooltip = ("Out".into(), String::new());
		let mut commands = Vec::new();
		let banner = Cell::new(Rect::NOTHING);
		for pass in 0..3 {
			let mut input = egui::RawInput::default();
			if pass == 2 {
				input.events.push(egui::Event::PointerMoved(pointer(banner.get())));
			}
			let mut output = ctx.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut stores,
					commands: &mut commands,
				};
				banner.set(banner_rect(ui, VIEWPORT));
				show(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), &mut cx, Id::unique("document"));
			});
			output.textures_delta.clear();
		}
		editor::frame(&ctx, |frame| frame.tooltip.take())
	}

	#[test]
	fn the_graphs_tooltip_is_offered_over_the_graph_but_not_over_the_read_only_banner() {
		let below_the_banner = offered(|banner| banner.center_bottom() + vec2(0., 40.));
		assert_eq!(below_the_banner.map(|tooltip| tooltip.label), Some("Out".to_string()));
		assert_eq!(offered(|banner| banner.left_center() + vec2(2., 0.)), None);
	}

	fn rename(frames: impl IntoIterator<Item = Vec<Event>>) -> Vec<Message> {
		let ctx = egui::Context::default();
		ctx.set_fonts(font_definitions());
		register(&ctx);
		ctx.options_mut(|options| options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses);
		let mut stores = Stores::default();
		stores.document.graph_view_overlay_open = true;
		stores.node_graph.name_field_opens = true;
		stores.node_graph.name_field = Some(GraphNameField {
			name: "Lake".into(),
			x: 100.,
			top: 100.,
			align_right: false,
			dimmed: false,
		});
		let mut commands = Vec::new();
		// The field is focused in the first frame, and only gets to hear of Escape from the second on
		for events in std::iter::repeat_n(Vec::new(), 2).chain(frames) {
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = ctx.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut stores,
					commands: &mut commands,
				};
				show(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), &mut cx, Id::unique("document"));
			});
			output.textures_delta.clear();
		}
		commands
	}

	fn renamed(name: Option<&str>) -> [Message; 1] {
		[EditorCommand::EndGraphNameEdit { name: name.map(str::to_string) }.into()]
	}

	fn key(key: Key) -> Event {
		Event::Key {
			key,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: Default::default(),
		}
	}

	#[test]
	fn a_name_has_what_was_typed_ahead_of_enter_in_the_same_frame_but_not_after_it() {
		let typed = |text: &str| Event::Text(text.into());
		assert_eq!(rename([vec![typed("Riv"), typed("er"), key(Key::Enter), typed("s")]]), renamed(Some("River")));
		assert_eq!(rename([vec![typed("River"), key(Key::Escape)]]), renamed(None));
	}

	#[test]
	fn a_press_beside_the_text_of_a_name_places_the_caret_there() {
		// The text starts at the field's position within the viewport, with padding on its left
		let beside = VIEWPORT.min + vec2(100. - NAME_INPUT_PADDING / 2., 100. + NAME_INPUT_HEIGHT / 2.);
		let button = |pressed: bool| Event::PointerButton {
			pos: beside,
			button: egui::PointerButton::Primary,
			pressed,
			modifiers: Default::default(),
		};
		let click = [vec![Event::PointerMoved(beside)], vec![button(true)], vec![button(false)]];
		assert!(rename(click.clone()).is_empty(), "the rename goes on");

		let typed = vec![Event::Text("Blue ".into()), key(Key::Enter)];
		assert_eq!(rename(click.into_iter().chain([typed])), renamed(Some("Blue Lake")));
	}

	fn name_edit_ended_by(key: Key, modifiers: Modifiers) -> Vec<Message> {
		let ctx = egui::Context::default();
		ctx.set_fonts(font_definitions());
		register(&ctx);
		let mut stores = Stores::default();
		stores.document.graph_view_overlay_open = true;
		stores.node_graph.name_field_opens = true;
		stores.node_graph.name_field = Some(GraphNameField {
			name: "Lake".into(),
			x: 100.,
			top: 100.,
			align_right: false,
			dimmed: false,
		});

		let mut commands = Vec::new();
		let press = egui::Event::Key {
			key,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers,
		};
		for events in [Vec::new(), Vec::new(), vec![press]] {
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = ctx.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut stores,
					commands: &mut commands,
				};
				show(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), &mut cx, Id::unique("document"));
			});
			output.textures_delta.clear();
		}
		commands
	}

	#[test]
	fn enter_saves_a_name_and_escape_cancels_it_whatever_modifiers_are_held() {
		for modifiers in [Modifiers::NONE, Modifiers::CTRL | Modifiers::COMMAND, Modifiers::SHIFT, Modifiers::ALT] {
			let saved = EditorCommand::EndGraphNameEdit { name: Some("Lake".into()) };
			assert_eq!(name_edit_ended_by(Key::Enter, modifiers), [saved.into()], "{modifiers:?}");
			assert_eq!(name_edit_ended_by(Key::Escape, modifiers), [EditorCommand::EndGraphNameEdit { name: None }.into()], "{modifiers:?}");
		}
	}
}
