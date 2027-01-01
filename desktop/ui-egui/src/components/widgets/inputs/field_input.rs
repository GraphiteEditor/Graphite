use crate::components::editor::{self, TooltipExt, keep_state, peek_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::labels::text_label;
use crate::components::widgets::widget_span;
use crate::input::window_lost_focus;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::layers::ShapeIdx;
use egui::style::ImeComposition;
use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::text_edit::TextEditOutput;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, AtomKind, Color32, ContainerAtom, CursorIcon, CustomRects, Event, EventFilter, FontId, Frame, Galley, Id, IdSalt, IntoSizedResult, Key, LayerId, Margin, Mesh, Modifiers,
	Order, Pos2, Rect, Response, ScrollArea, Sense, Shape, SizedAtomKind, Stroke, SurrenderFocusOn, TextBuffer, TextEdit, TextWrapMode, Ui, UiBuilder, Vec2, Widget, WidgetText, pos2, vec2,
};
use std::sync::Arc;

pub(crate) mod text_editing;
pub(crate) mod words;

pub(crate) const FIELD_MARGIN: f32 = 8.;
const AFTER_LABEL_SPACER: f32 = 4.;
const VERTICAL_PADDING: f32 = 3.;
pub(crate) const TEXTAREA_MARGIN: f32 = 3.;
const TEXTAREA_PADDING: i8 = 5;
const PANEL_TEXTAREA_MARGIN: f32 = 4.;
const RESIZE_GRIP_SIZE: f32 = 15.;
pub(crate) const LINE_HEIGHT: f32 = 18.;
pub(crate) const CARET_WIDTH: f32 = 1.;

const DISABLED: &str = "disabled";
const MONOSPACE: &str = "monospace";
const TEXTAREA: &str = "textarea";
const LABEL: &str = "label";
const TEXT: &str = "text";

#[derive(Clone, Debug)]
pub(crate) struct FieldInputStyle {
	pub layout: AtomLayoutStyle,
	pub text: TextVisuals,
	pub text_padding: Margin,
	pub placeholder: Color32,
	pub selection: Color32,
	pub caret: Stroke,
	pub resize_grip: (Color32, Color32),
}

impl WidgetStyle for FieldInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> FieldInputStyle {
	let (background, color) = colors(|class| args.classes.has_class(class));
	let (margin, text_padding) = if args.classes.has_class(TEXTAREA) {
		(Margin::same(TEXTAREA_MARGIN as i8), Margin::symmetric(TEXTAREA_PADDING, 0))
	} else {
		(Margin::symmetric(FIELD_MARGIN as i8, 0), Margin::symmetric(0, VERTICAL_PADDING as i8))
	};
	let font_id = if args.classes.has_class(MONOSPACE) { FontId::monospace(FONT_SIZE) } else { FONT };
	FieldInputStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			min_size: Vec2::ZERO,
			gap: AFTER_LABEL_SPACER,
			frame: Frame::new().fill(background).corner_radius(2).inner_margin(margin),
			text_style: TextVisuals { font_id: FONT, color },
			image_tint: color,
		},
		text: TextVisuals { font_id, color },
		text_padding,
		placeholder: PLACEHOLDER_COLOR,
		selection: COLOR_4_DIMGRAY,
		caret: Stroke::new(CARET_WIDTH, COLOR_E_NEARWHITE),
		resize_grip: (Color32::from_gray(0x9f), Color32::from_gray(0x06)),
	}
}

fn colors(has: impl Fn(&str) -> bool) -> (Color32, Color32) {
	if has(DISABLED) {
		(COLOR_2_MILDBLACK, COLOR_8_UPPERGRAY)
	} else {
		(COLOR_1_NEARBLACK, COLOR_E_NEARWHITE)
	}
}

#[derive(Default)]
pub(crate) struct FieldInputProps<'a> {
	pub value: &'a str,
	pub label: Option<&'a str>,
	pub placeholder: Option<&'a str>,
	pub disabled: bool,
	pub monospace: bool,
	pub narrow: bool,
	pub textarea: bool,
	/// Whether this is a text area as tall as its panel, which can't be resized.
	pub fills_panel: bool,
	/// Whether this renames something in place, where the space beside the text is padding that takes presses rather than a margin.
	pub rename: bool,
	pub inset: (f32, f32),
	pub centered: bool,
	pub keeps_press: bool,
	pub editing_value: Option<&'a str>,
	pub text_color: Option<Color32>,
	pub focus: bool,
	pub select_all: bool,
	pub unfocus: bool,
	pub set_text: Option<&'a str>,
	pub tooltip: TooltipContent,
}

pub(crate) struct FieldInputOutput {
	pub press: Option<Response>,
	pub response: Response,
	pub middle_clicked: bool,
	pub editing: bool,
	pub text_changed: Option<String>,
	pub text_change_canceled: bool,
	pub text: String,
	pub underlay: ShapeIdx,
}

#[derive(Clone, Default)]
struct FieldState {
	editing: bool,
	text: String,
	last_value: String,
}

fn field_style(ui: &Ui, props: &FieldInputProps, textarea: bool) -> FieldInputStyle {
	let classes = Classes::default()
		.with_class_if(DISABLED, props.disabled)
		.with_class_if(MONOSPACE, props.monospace)
		.with_class_if(TEXTAREA, textarea);
	let mut style = theme::style::<FieldInputStyle>(ui, &classes, WidgetState::Inactive);
	style.text.color = props.text_color.unwrap_or(style.text.color);
	style
}

fn slot<'a>(id: &str, width: f32, reserved: f32) -> Atom<'a> {
	let kind = AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty {
			size: Some(vec2(width.min(args.available_size.x - reserved), args.available_size.y)),
		},
	});
	kind.atom_id(IdSalt::new(id)).atom_align(Align2::LEFT_TOP)
}

fn spacer<'a>(width: f32) -> Atom<'a> {
	Atom::default().atom_size(vec2(width, 0.))
}

fn line_layout(style: &AtomLayoutStyle, inset: (f32, f32)) -> (AtomLayoutStyle, (f32, f32)) {
	let (left, right) = (inset.0.floor(), inset.1.floor());
	let mut layout = style.clone();
	layout.frame.inner_margin.left += left as i8;
	layout.frame.inner_margin.right += right as i8;
	(layout, (inset.0 - left, inset.1 - right))
}

fn container<'a>(label: Option<Atom<'a>>, text: Atom<'a>, fractions: (f32, f32), style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(0.).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	container.push_right(spacer(fractions.0));
	if let Some(label) = label {
		container.push_right(label);
		container.push_right(spacer(style.gap));
	}
	container.push_right(text);
	container.push_right(spacer(fractions.1));
	container
}

fn paint_field(ui: &Ui, rect: Rect, text_width_beside_label: Option<f32>, inset: (f32, f32), style: &AtomLayoutStyle) -> CustomRects {
	let (layout, fractions) = line_layout(style, inset);
	let label = text_width_beside_label.map(|_| slot(LABEL, f32::INFINITY, 0.).atom_shrink(true));
	let text = slot(TEXT, text_width_beside_label.unwrap_or(f32::INFINITY), fractions.0 + fractions.1);
	container(label, text, fractions, &layout).measure(ui, rect.size()).paint_at(ui, rect)
}

fn content_rect(rect: Rect, inset: (f32, f32), style: &AtomLayoutStyle) -> Rect {
	let (layout, fractions) = line_layout(style, inset);
	let content = rect - layout.frame.total_margin();
	Rect::from_min_max(content.min + vec2(fractions.0, 0.), content.max - vec2(fractions.1, 0.))
}

pub(crate) fn field_rect(ui: &Ui, rect: Rect, narrow: bool) -> Rect {
	widget_span::narrow_rect(rect, narrow).round_to_pixels(ui.pixels_per_point())
}

fn line_height(rect: Rect, style: &FieldInputStyle) -> f32 {
	(rect.height() - style.text_padding.sum().y).max(1.)
}

fn line_job(text: &str, font: FontId, color: Color32, line_height: f32) -> LayoutJob {
	let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
	job.keep_trailing_whitespace = true;
	job.sections[0].format.line_height = Some(line_height);
	job
}

pub(crate) fn layout_line(ui: &Ui, text: &str, font: FontId, color: Color32, line_height: f32) -> Arc<Galley> {
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(line_job(text, font, color, line_height)))
}

pub(crate) struct FieldInput<'a> {
	id: Id,
	props: FieldInputProps<'a>,
}

impl<'a> FieldInput<'a> {
	pub(crate) fn new(id: Id, props: FieldInputProps<'a>) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> FieldInputOutput {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let rect = field_rect(ui, rect, props.narrow);
		let clip = rect.intersect(ui.clip_rect());
		let edit_id = text_edit_id(id);
		let state_id = id.with("field_state");
		let mut state: FieldState = take_state(ui, state_id).unwrap_or_default();
		let style = field_style(ui, &props, props.textarea);
		let text_color = style.text.color;

		editor::frame(ui.ctx(), |frame| frame.text_field_rects.push(clip));
		if !props.rename {
			let given_focus = register_text_field(ui, edit_id, props.disabled);
			if given_focus {
				scrollbar::reveal(ui, rect);
			}
		}

		if props.disabled && state.editing {
			state.editing = false;
			ui.memory_mut(|memory| memory.surrender_focus(edit_id));
		}
		if !props.disabled && props.focus {
			ui.memory_mut(|memory| memory.request_focus(edit_id));
		}
		if props.unfocus {
			ui.memory_mut(|memory| memory.surrender_focus(edit_id));
		}

		if props.value != state.last_value {
			state.last_value = props.value.to_string();
			if props.textarea && state.text != state.last_value {
				text_editing::place_caret_at_end(ui, edit_id, &state.last_value);
			}
			state.text.clone_from(&state.last_value);
		}

		let mut select_all = false;
		if !state.editing && !props.disabled && ui.memory(|memory| memory.has_focus(edit_id)) {
			begin_editing(ui, edit_id, &mut state, &props);
			select_all = props.select_all;
		}
		if let Some(text) = props.set_text {
			state.text = text.to_string();
			text_editing::place_caret_at_end(ui, edit_id, &state.text);
		}

		let (mut cancel, mut commit) = (false, false);
		if state.editing {
			ui.input_mut(|input| {
				cancel = input.consume_key(Modifiers::NONE, Key::Escape);
				commit = input.consume_key(Modifiers::COMMAND, Key::Enter);
				if !props.textarea {
					commit |= input.consume_key(Modifiers::NONE, Key::Enter);
				}
				commit |= window_lost_focus(input);
			});
			tab_between_text_fields(ui, edit_id);
		}
		// A disabled text area is only focused to select its text
		else if props.disabled && ui.memory(|memory| memory.has_focus(edit_id)) && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
			ui.memory_mut(|memory| memory.surrender_focus(edit_id));
		}

		let label = props.label.filter(|label| !label.is_empty() && !state.editing && !props.textarea);
		let text_width_beside_label = label.map(|_| text_width(ui, &props, &style, &state.text));
		let inset = if props.textarea { (0., 0.) } else { props.inset };
		let slots = paint_field(ui, rect, text_width_beside_label, inset, &style.layout);
		let underlay = ui.painter().add(Shape::Noop);
		let content = content_rect(rect, inset, &style.layout);
		let text_rect = atoms::custom_rect(&slots, IdSalt::new(TEXT)).unwrap_or(rect);
		let text_rect = text_width_beside_label.map_or(text_rect, |text_width| text_rect.with_min_x((content.max.x - text_width).max(content.min.x)));
		let label_rect = atoms::custom_rect(&slots, IdSalt::new(LABEL));

		if let Some(label) = label
			&& let Some(label_rect) = label_rect
		{
			let label_width = text_rect.min.x - style.layout.gap - content.min.x;
			if label_width > 0. {
				paint_label(ui, label_rect, label_width, clip, label, &style);
			}
			if !props.keeps_press && !props.disabled {
				let label_response = ui.interact(label_rect, id.with("label"), Sense::click());
				if label_response.hovered() {
					ui.ctx().set_cursor_icon(CursorIcon::Text);
				}
				if label_response.clicked() {
					ui.memory_mut(|memory| memory.request_focus(edit_id));
				}
			}
		}

		if select_all {
			select_all_text(ui, edit_id, &state.text);
		}
		let mut press = None;
		let mut middle_clicked = false;
		if props.textarea {
			let margin = if props.fills_panel { PANEL_TEXTAREA_MARGIN - TEXTAREA_MARGIN } else { 0. };
			show_textarea(ui, id, text_rect.shrink2(vec2(0., margin)), &props, &mut state, &style);
			if !props.fills_panel {
				paint_resize_grip(ui, rect, style.resize_grip);
				drag_resize_grip(ui, id, rect, state.editing);
			}
		} else if state.editing || (!props.keeps_press && !props.disabled) {
			let centered = props.centered && !state.editing;
			let align = if centered { Align2::CENTER_CENTER } else { Align2::LEFT_CENTER };
			paint_placeholder(ui, &props, &state, text_rect, clip, &style, centered);

			let line = line_height(rect, &style);
			let font_id = style.text.font_id.clone();
			let mut layouter = move |ui: &Ui, text: &dyn TextBuffer, _wrap_width: f32| {
				let mut job = line_job(text.as_str(), font_id.clone(), text_color, line);
				job.halign = align.x();
				ui.fonts_mut(|fonts| fonts.layout_job(job))
			};

			// Registered ahead of the text, which takes what's pressed within it
			let padding = (state.editing && props.rename).then(|| ui.interact(rect, id.with("padding"), Sense::CLICK | Sense::DRAG));
			let surrender_focus_on = ui.ctx().options(|options| options.input_options.surrender_focus_on);
			if padding.as_ref().is_some_and(Response::contains_pointer) {
				ui.ctx().set_cursor_icon(CursorIcon::Text);
				ui.ctx().options_mut(|options| options.input_options.surrender_focus_on = SurrenderFocusOn::Never);
			}

			let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(id.with("edit_ui")).max_rect(text_rect));
			edit_ui.shrink_clip_rect(text_rect);
			style_text_edit(&mut edit_ui, edit_id, text_color);
			if state.editing {
				words::pass_decimal_points(ui, edit_id, &state.text);
			}
			let focused_before = ui.memory(|memory| memory.focused());
			let mut edit_output = TextEdit::singleline(&mut state.text)
				.id(edit_id)
				.frame(Frame::NONE)
				.desired_width(text_rect.width())
				.min_size(text_rect.size())
				.align(align)
				.layouter(&mut layouter)
				.event_filter(FIELD_EVENT_FILTER)
				.return_key(None)
				.show(&mut edit_ui);

			ui.ctx().options_mut(|options| options.input_options.surrender_focus_on = surrender_focus_on);
			text_editing::ignore_other_buttons(ui, edit_id, focused_before, &mut edit_output);
			words::select_whole_number(ui, edit_id, &state.text, &mut edit_output);
			if let Some(padding) = padding {
				select_from_padding(ui, &padding, edit_id, &mut edit_output);
			}
			text_editing::keep_caret_moves_out_of_undo(ui, edit_id, &state.text);
			report_selection(ui.ctx(), edit_output.cursor_range, &state.text);
			middle_clicked = edit_output.response.response.middle_clicked();
			name(edit_output.response.response, &props);
		} else {
			paint_placeholder(ui, &props, &state, text_rect, clip, &style, props.centered);
			paint_value(ui, text_rect, clip, &state.text, &style, text_color, props.centered);

			if props.keeps_press && !props.disabled {
				press = Some(ui.interact(content, id.with("press"), Sense::click_and_drag()));
			}
		}

		let has_focus = ui.memory(|memory| memory.has_focus(edit_id));
		if !state.editing && !props.disabled && has_focus {
			begin_editing(ui, edit_id, &mut state, &props);
			if props.select_all {
				select_all_text(ui, edit_id, &state.text);
				ui.ctx().request_repaint();
			}
		}

		let (mut text_changed, mut text_change_canceled) = (None, false);
		if state.editing {
			if cancel {
				text_change_canceled = true;
				end_editing(ui, edit_id, &mut state);
			} else if commit || !has_focus {
				text_changed = Some(state.text.clone());
				end_editing(ui, edit_id, &mut state);
			}
		}
		if ui.memory(|memory| memory.has_focus(edit_id)) {
			editor::frame(ui.ctx(), |frame| frame.text_field_focused = true);
		}

		let response = ui.interact(rect, id, Sense::hover()).on_hover_tooltip(|| props.tooltip);

		let output = FieldInputOutput {
			press,
			response,
			middle_clicked,
			editing: state.editing,
			text_changed,
			text_change_canceled,
			text: state.text.clone(),
			underlay,
		};
		keep_state(ui, state_id, state);
		output
	}
}

impl Widget for FieldInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

pub(crate) const FIELD_EVENT_FILTER: EventFilter = EventFilter {
	horizontal_arrows: true,
	vertical_arrows: true,
	tab: true,
	escape: true,
};

fn begin_editing(ui: &Ui, edit_id: Id, state: &mut FieldState, props: &FieldInputProps) {
	state.editing = true;
	text_editing::forget_undo_steps(ui, edit_id);
	if let Some(text) = props.editing_value {
		state.text = text.to_string();
	}
}

fn end_editing(ui: &Ui, edit_id: Id, state: &mut FieldState) {
	state.editing = false;
	ui.memory_mut(|memory| memory.surrender_focus(edit_id));
}

pub(crate) fn style_text_edit(ui: &mut Ui, edit_id: Id, text_color: Color32) {
	let selecting = TextEdit::load_state(ui.ctx(), edit_id)
		.and_then(|state| state.cursor.char_range())
		.is_some_and(|range| !range.is_empty());
	let style = theme::style::<FieldInputStyle>(ui, &Classes::default(), WidgetState::Inactive);
	let visuals = ui.visuals_mut();
	visuals.selection.bg_fill = style.selection;
	visuals.selection.stroke = Stroke::new(1., text_color);
	visuals.text_cursor.stroke = if selecting { Stroke::NONE } else { style.caret };
	// Text being composed with an input method is underlined, as in browsers, with a thicker line below the part being converted
	visuals.ime_composition = ImeComposition {
		active_underline_stroke: Stroke::new(2., text_color),
		inactive_underline_stroke: Stroke::new(1., text_color),
		legacy_visuals: false,
	};
}

/// Moves the caret, or selects text, by a press or drag that began in the padding just as if it began at the nearest end of the text.
pub(crate) fn select_from_padding(ui: &Ui, padding: &Response, edit_id: Id, output: &mut TextEditOutput) {
	let Some(pointer) = padding.interact_pointer_pos() else { return };
	if !ui.input(|input| input.pointer.primary_down() || input.pointer.primary_released()) {
		return;
	}

	let selected_before = output.state.cursor.char_range();
	let cursor = output.galley.cursor_from_pos(pointer - output.galley_pos);
	if output.state.cursor.pointer_interaction(ui, padding, cursor, &output.galley, padding.dragged()) {
		TextEdit::store_state(ui.ctx(), edit_id, output.state.clone());
	}
	if output.state.cursor.char_range() != selected_before {
		ui.ctx().request_repaint();
	}
}

pub(crate) fn select_all_text(ui: &Ui, edit_id: Id, text: &str) {
	let mut edit_state = TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
	edit_state.cursor.set_char_range(Some(CCursorRange::select_all_str(text)));
	TextEdit::store_state(ui.ctx(), edit_id, edit_state);
}

fn name(response: Response, props: &FieldInputProps) {
	let name = [props.label, Some(props.tooltip.label.as_str()), props.placeholder].into_iter().flatten().find(|name| !name.is_empty());
	if let Some(name) = name.or(props.rename.then_some("Name")) {
		response.accessible_name(name);
	}
}

pub(crate) fn report_selection(ctx: &egui::Context, cursor_range: Option<CCursorRange>, text: &str) {
	if let Some(range) = cursor_range
		&& !range.is_empty()
	{
		editor::frame(ctx, |frame| frame.text_field_selection = Some(range.slice_str(text).to_string()));
	}
}

fn show_textarea(ui: &mut Ui, id: Id, area: Rect, props: &FieldInputProps, state: &mut FieldState, style: &FieldInputStyle) {
	let edit_id = text_edit_id(id);
	let TextVisuals { font_id, color: text_color } = style.text.clone();
	let mut layouter = move |ui: &Ui, text: &dyn TextBuffer, wrap_width: f32| {
		let mut job = LayoutJob::simple(text.as_str().to_string(), font_id.clone(), text_color, wrap_width);
		job.keep_trailing_whitespace = true;
		job.sections[0].format.line_height = Some(LINE_HEIGHT);
		ui.fonts_mut(|fonts| fonts.layout_job(job))
	};

	let mut area_ui = ui.new_child(UiBuilder::new().id_salt(id.with("textarea")).max_rect(area));
	area_ui.shrink_clip_rect(area);
	style_text_edit(&mut area_ui, edit_id, text_color);

	let selecting_only = props.disabled && ui.memory(|memory| memory.has_focus(edit_id));
	if state.editing || selecting_only {
		text_editing::move_by_pages(&area_ui, area.height(), LINE_HEIGHT);
		words::pass_decimal_points(&area_ui, edit_id, &state.text);
	}
	let scroll_area = |scroll: ScrollArea| scroll.auto_shrink(false).min_scrolled_height(0.).max_height(area.height());
	let look = Look {
		clear_below: if props.fills_panel { 0. } else { RESIZE_GRIP_SIZE },
		..Look::SCROLLABLE
	};
	scrollbar::show_area(&mut area_ui, id.with("scroll"), look, [false, true], scroll_area, |ui| {
		let width = ui.available_width();
		let focused_before = ui.memory(|memory| memory.focused());
		let mut read_only;
		let text: &mut dyn TextBuffer = if props.disabled {
			read_only = state.text.as_str();
			&mut read_only
		} else {
			&mut state.text
		};
		let mut edit_output = TextEdit::multiline(text)
			.id(edit_id)
			.frame(Frame::NONE.inner_margin(style.text_padding))
			.desired_width(width)
			.desired_rows(1)
			.min_size(vec2(width, area.height()))
			.align(Align2::LEFT_TOP)
			.layouter(&mut layouter)
			.event_filter(FIELD_EVENT_FILTER)
			.show(ui);
		text_editing::ignore_other_buttons(ui, edit_id, focused_before, &mut edit_output);
		words::select_whole_number(ui, edit_id, &state.text, &mut edit_output);
		text_editing::scroll_to_dragged_caret(ui, &edit_output);
		text_editing::keep_caret_moves_out_of_undo(ui, edit_id, &state.text);
		report_selection(ui.ctx(), edit_output.cursor_range, &state.text);
		// Text that can't be edited has nothing to undo, and it can be long enough for copies of it to add up
		if props.disabled {
			let mut edit_state = edit_output.state;
			edit_state.clear_undoer();
			edit_state.store(ui.ctx(), edit_id);
		}
		name(edit_output.response.response, props);
	});
}

fn paint_resize_grip(ui: &Ui, rect: Rect, (light, dark): (Color32, Color32)) {
	let mut mesh = Mesh::default();
	let mut pixel = |left: f32, up: f32, color: Color32| mesh.add_colored_rect(Rect::from_min_size(pos2(rect.max.x - left, rect.max.y - up), vec2(1., 1.)), color);
	for (length, top) in [(6, 11.), (2, 7.)] {
		pixel(6., top + 1., dark);
		for step in 0..length {
			let step = step as f32;
			pixel(6. + step, top - step, light);
			pixel(7. + step, top - step, dark);
		}
	}
	ui.painter().with_clip_rect(rect).add(Shape::mesh(mesh));
}

#[derive(Clone, Copy)]
struct ResizedTextarea {
	height: f32,
	/// Where the grip was pressed, and the height then, while it's held.
	press: Option<(Pos2, f32)>,
}

fn resized_textarea_id(id: Id) -> Id {
	id.with("resized_textarea")
}

fn drag_resize_grip(ui: &Ui, id: Id, rect: Rect, editing: bool) {
	let state_id = resized_textarea_id(id);
	let mut resized: Option<ResizedTextarea> = take_state(ui, state_id);

	let corner = rect.max - Vec2::splat(TEXTAREA_MARGIN);
	let grip = Rect::from_min_max(corner - Vec2::splat(RESIZE_GRIP_SIZE), corner);
	let response = ui.interact(grip, id.with("resize_grip"), Sense::click_and_drag());

	let (is_down, press_origin, pointer) = ui.input(|input| (input.pointer.primary_down(), input.pointer.press_origin(), input.pointer.interact_pos()));
	let pressed = is_down && response.is_pointer_button_down_on();
	if response.hovered() || pressed {
		ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
	}

	// The press lasts into the frame that has its release, as the grip may have moved since the last one
	let begun = press_origin.filter(|_| pressed).map(|position| (position, rect.height()));
	let press = resized.and_then(|resized| resized.press).or(begun);
	if let Some((position, height_at_press)) = press
		&& let Some(pointer) = pointer
	{
		let height = (height_at_press + pointer.y - position.y).max(textarea_natural_size(ui).y);
		if height != resized.map_or(rect.height(), |resized| resized.height) {
			ui.ctx().request_discard("A resized text area is as tall as it was dragged");
		}
		resized = Some(ResizedTextarea { height, press });
	}
	if let Some(resized) = &mut resized
		&& !is_down
	{
		resized.press = None;
	}

	// Pressing the grip isn't pressing outside the text, so it doesn't end the editing
	if pressed && editing {
		ui.memory_mut(|memory| memory.request_focus(text_edit_id(id)));
	}

	if let Some(resized) = resized {
		keep_state(ui, state_id, resized);
	}
}

pub(crate) fn textarea_height(ui: &Ui, id: Id, default_height: f32) -> f32 {
	peek_state::<ResizedTextarea>(ui, resized_textarea_id(id)).map_or(default_height, |resized| resized.height)
}

fn paint_label(ui: &mut Ui, rect: Rect, width: f32, clip: Rect, label: &str, style: &FieldInputStyle) {
	let TextVisuals { font_id, color } = style.layout.text_style.clone();
	let mut job = LayoutJob::simple_singleline(label.to_string(), font_id, color);
	job.sections[0].format.line_height = Some(line_height(rect, style));
	let text = Atom::from(WidgetText::LayoutJob(Arc::new(job))).atom_shrink(true);
	let line = ContainerAtom::new(text)
		.gap(0.)
		.align2(Align2::LEFT_CENTER)
		.wrap_mode(TextWrapMode::Truncate)
		.fallback_text_color(color);
	let unclipped = ui.clip_rect();
	ui.set_clip_rect(clip);
	line.measure(ui, vec2(width.max(1.), rect.height())).paint_at(ui, rect);
	ui.set_clip_rect(unclipped);
}

fn place_line(ui: &Ui, rect: Rect, text: &str, style: &FieldInputStyle, color: Color32, centered: bool) -> (Arc<Galley>, Pos2) {
	let galley = layout_line(ui, text, style.text.font_id.clone(), color, line_height(rect, style));
	let left = if centered { (rect.center().x - galley.size().x / 2.).max(rect.min.x) } else { rect.min.x };
	let top = rect.center().y - galley.size().y / 2.;
	(galley, pos2(left, top))
}

fn paint_value(ui: &Ui, rect: Rect, clip: Rect, text: &str, style: &FieldInputStyle, color: Color32, centered: bool) {
	let (galley, origin) = place_line(ui, rect, text, style, color, centered);
	ui.painter().with_clip_rect(rect.intersect(clip)).galley(origin, galley, color);
}

fn paint_placeholder(ui: &Ui, props: &FieldInputProps, state: &FieldState, rect: Rect, clip: Rect, style: &FieldInputStyle, centered: bool) {
	if !state.text.is_empty() {
		return;
	}
	if let Some(placeholder) = props.placeholder {
		paint_value(ui, rect, clip, placeholder, style, style.placeholder, centered);
	}
}

const PLACEHOLDER_COLOR: Color32 = Color32::from_rgb(0x75, 0x75, 0x75);

fn text_width(ui: &Ui, props: &FieldInputProps, style: &FieldInputStyle, text: &str) -> f32 {
	let shown = if text.is_empty() { props.placeholder.unwrap_or_default() } else { text };
	layout_unit_ceil(layout_line(ui, shown, style.text.font_id.clone(), style.text.color, LINE_HEIGHT).size().x)
}

pub(crate) fn natural_width(ui: &Ui, props: &FieldInputProps) -> f32 {
	let style = field_style(ui, props, false);
	let TextVisuals { font_id, color } = style.layout.text_style.clone();
	let label = props.label.filter(|label| !label.is_empty()).map(|label| text_label::line_atom(label, font_id, color));
	let text = Atom::custom(IdSalt::new(TEXT), vec2(text_width(ui, props, &style, props.value), 0.));
	let (layout, fractions) = line_layout(&style.layout, props.inset);
	atoms::natural_size(ui, container(label, text, fractions, &layout)).x
}

const TEXTAREA_MIN_SIZE: Vec2 = vec2(30., 3. * LINE_HEIGHT);

pub(crate) fn textarea_natural_size(ui: &Ui) -> Vec2 {
	let style = theme::style::<FieldInputStyle>(ui, &Classes::default().with_class(TEXTAREA), WidgetState::Inactive);
	atoms::natural_size(ui, container(None, Atom::custom(IdSalt::new(TEXT), TEXTAREA_MIN_SIZE), (0., 0.), &style.layout))
}

fn layout_unit_ceil(width: f32) -> f32 {
	(width * 64.).ceil() / 64.
}

#[derive(Clone)]
pub(crate) struct TextField {
	id: Id,
	layer: LayerId,
	clip: Rect,
}

fn pending_focus_id() -> Id {
	Id::unique("text_field_pending_focus")
}

/// Has Tab stop at the field, returning whether it was just given the focus that way and so should be scrolled into view.
pub(crate) fn register_text_field(ui: &Ui, id: Id, disabled: bool) -> bool {
	if disabled {
		return false;
	}
	editor::frame(ui.ctx(), |frame| {
		frame.text_fields.push(TextField {
			id,
			layer: ui.layer_id(),
			clip: ui.clip_rect(),
		})
	});
	let given_focus = take_pending_focus(ui, id);
	if given_focus {
		ui.memory_mut(|memory| memory.request_focus(id));
	}
	given_focus
}

fn take_pending_focus(ui: &Ui, id: Id) -> bool {
	ui.data_mut(|data| {
		let pending = data.get_temp::<Id>(pending_focus_id()) == Some(id);
		if pending {
			data.remove::<Id>(pending_focus_id());
		}
		pending
	})
}

/// Takes Tab from the text editor, returning whether Shift is held with it. With other modifiers, it neither types nor moves the focus.
pub(crate) fn consume_tab(ui: &Ui) -> Option<bool> {
	ui.input_mut(|input| {
		input
			.events
			.retain(|event| !matches!(event, Event::Key { key: Key::Tab, modifiers, .. } if modifiers.ctrl || modifiers.mac_cmd || modifiers.alt));

		if input.consume_key(Modifiers::SHIFT, Key::Tab) {
			Some(true)
		} else if input.consume_key(Modifiers::NONE, Key::Tab) {
			Some(false)
		} else {
			None
		}
	})
}

fn focus_next_frame(ctx: &egui::Context, id: Id) {
	ctx.data_mut(|data| data.insert_temp(pending_focus_id(), id));
	ctx.request_repaint();
}

pub(crate) fn focus(ctx: &egui::Context, id: Id) {
	focus_next_frame(ctx, text_edit_id(id));
}

pub(crate) fn has_focus(ctx: &egui::Context, id: Id) -> bool {
	ctx.memory(|memory| memory.has_focus(text_edit_id(id)))
}

fn text_edit_id(id: Id) -> Id {
	id.with("text_edit")
}

fn tab_between_text_fields(ui: &Ui, id: Id) {
	let Some(backward) = consume_tab(ui) else { return };
	move_tab_focus(ui.ctx(), id, backward);
}

pub(crate) fn move_tab_focus(ctx: &egui::Context, id: Id, backward: bool) {
	if let Some(target) = editor::last_frame(ctx, |last| tab_target(&last.text_fields, id, backward)) {
		focus_next_frame(ctx, target);
	}
}

fn tab_target(fields: &[TextField], id: Id, backward: bool) -> Option<Id> {
	let this = fields.iter().find(|field| field.id == id)?;
	let scope: Vec<Id> = fields
		.iter()
		.filter(|field| field.layer == this.layer && field.clip.intersects(this.clip))
		.map(|field| field.id)
		.collect();
	let index = scope.iter().position(|&field| field == id)?;
	let target = scope[(index + if backward { scope.len() - 1 } else { 1 }) % scope.len()];
	(target != id).then_some(target)
}

pub(crate) fn tab_into_dialog(ui: &Ui) {
	if !ui.input(|input| input.key_pressed(Key::Tab)) {
		return;
	}
	let drawn = editor::last_frame(ui.ctx(), |last| last.text_fields.clone());
	let focused = ui.memory(|memory| memory.focused());
	if drawn.iter().any(|field| Some(field.id) == focused) {
		return;
	}

	let Some(backward) = consume_tab(ui) else { return };
	let mut in_dialog = drawn.iter().filter(|field| field.layer.order != Order::Background);
	let target = if backward { in_dialog.next_back() } else { in_dialog.next() };
	if let Some(target) = target {
		focus_next_frame(ui.ctx(), target.id);
	}
}

pub(crate) fn character_span(galley: &Galley, index: usize) -> (f32, f32) {
	let left = galley.pos_from_cursor(CCursor::new(index)).min.x;
	let right = galley.pos_from_cursor(CCursor::new(index + 1)).min.x;
	(left, right)
}

pub(crate) fn centered_text_origin(ui: &Ui, rect: Rect, text: &str) -> (Arc<Galley>, Pos2) {
	let style = theme::style::<FieldInputStyle>(ui, &Classes::default(), WidgetState::Inactive);
	place_line(ui, rect - style.layout.frame.total_margin(), text, &style, style.text.color, true)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn field(name: &str, layer: LayerId, clip: Rect) -> TextField {
		TextField { id: Id::unique(name), layer, clip }
	}

	#[test]
	fn tab_wraps_within_its_scope() {
		let panel = LayerId::background();
		let popover = LayerId::new(Order::Foreground, Id::unique("popover"));
		let clip = Rect::from_min_size(Pos2::ZERO, vec2(100., 100.));
		let elsewhere = Rect::from_min_size(pos2(200., 0.), vec2(100., 100.));
		let fields = [
			field("first", panel, clip),
			field("second", panel, clip),
			field("popover", popover, clip),
			field("elsewhere", panel, elsewhere),
			field("last", panel, clip),
		];
		let id = |index: usize| fields[index].id;

		assert_eq!(tab_target(&fields, id(4), false), Some(id(0)));
		assert_eq!(tab_target(&fields, id(0), true), Some(id(4)));
		assert_eq!(tab_target(&fields, id(1), false), Some(id(4)));
		assert_eq!(tab_target(&fields, id(4), true), Some(id(1)));
	}

	#[test]
	fn lone_field_keeps_the_focus() {
		let clip = Rect::from_min_size(Pos2::ZERO, vec2(100., 100.));
		let fields = [field("lone", LayerId::background(), clip)];

		assert_eq!(tab_target(&fields, fields[0].id, false), None);
		assert_eq!(tab_target(&fields, fields[0].id, true), None);
	}

	#[test]
	fn disabled_dims_the_field_and_its_text() {
		assert_eq!(colors(|_| false), (COLOR_1_NEARBLACK, COLOR_E_NEARWHITE));
		assert_eq!(colors(|class| class == DISABLED), (COLOR_2_MILDBLACK, COLOR_8_UPPERGRAY));
	}

	fn slots(text_width_beside_label: Option<f32>) -> (Option<Rect>, Option<Rect>) {
		let field = Rect::from_min_max(pos2(100., 50.), pos2(300., 74.));
		let mut slots = (None, None);
		egui::__run_test_ui(|ui| {
			theme::register(ui.ctx());
			let style = theme::style::<FieldInputStyle>(ui, &Classes::default(), WidgetState::Inactive);
			let rects = paint_field(ui, field, text_width_beside_label, (0., 0.), &style.layout);
			slots = (atoms::custom_rect(&rects, IdSalt::new(LABEL)), atoms::custom_rect(&rects, IdSalt::new(TEXT)));
		});
		slots
	}

	fn slot_rect(left: f32, right: f32) -> Option<Rect> {
		Some(Rect::from_min_max(pos2(left, 50.), pos2(right, 74.)))
	}

	#[test]
	fn text_fills_a_field_without_a_label() {
		assert_eq!(slots(None), (None, slot_rect(108., 292.)));
	}

	#[test]
	fn label_takes_what_the_text_leaves() {
		assert_eq!(slots(Some(40.5)), (slot_rect(108., 247.5), slot_rect(251.5, 292.)));
	}

	#[test]
	fn text_too_wide_for_the_field_leaves_no_label() {
		assert_eq!(slots(Some(182.)), (slot_rect(108., 106.), slot_rect(110., 292.)));
		assert_eq!(slots(Some(500.)), (slot_rect(108., 104.), slot_rect(108., 292.)));
	}

	#[test]
	fn an_inset_keeps_its_fraction() {
		egui::__run_test_ui(|ui| {
			theme::register(ui.ctx());
			let style = theme::style::<FieldInputStyle>(ui, &Classes::default(), WidgetState::Inactive);
			let field = Rect::from_min_max(pos2(100., 50.), pos2(300., 74.));
			let rects = paint_field(ui, field, None, (4.5, 2.25), &style.layout);
			assert_eq!(atoms::custom_rect(&rects, IdSalt::new(TEXT)), Some(Rect::from_min_max(pos2(112.5, 50.), pos2(289.75, 74.))));
		});
	}

	#[test]
	fn textarea_is_its_minimum_size_within_its_margins() {
		egui::__run_test_ui(|ui| {
			theme::register(ui.ctx());
			assert_eq!(textarea_natural_size(ui), vec2(36., 60.));
		});
	}
}
