mod completions;
mod drawn;
mod edits;
mod focus;
mod frame;
mod indices;
mod keys;
mod paint;
mod popover;
mod selection;
mod signature;
mod style;
mod text_layout;

pub(crate) use style::style;

use super::field_input;
use crate::components::editor::{self, Cx, Unmount, keep_mounted, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::stores::math_expression::MathExpressionStore;
use crate::stores::tooltip::TooltipContent;
use crate::utility_functions::decimal::Digit;
use egui::emath::GuiRounding;
use egui::{Atom, AtomExt, ContainerAtom, Context, Event, Id, IdSalt, Rect, Response, TextWrapMode, Ui, Vec2, Widget, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::WidgetId;
use graphite_editor::messages::layout::utility_types::math_expression::MathExpressionCompletions;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MathExpressionInput as Props, MathExpressionRange, MathExpressionToken, MathExpressionTooltip};
use style::{MathExpressionInputStyle, look};
use text_layout::{TextLayout, text_job};

const EDITOR: &str = "editor";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TextRange {
	anchor: usize,
	focus: usize,
}

impl TextRange {
	fn caret(at: usize) -> Self {
		Self { anchor: at, focus: at }
	}

	fn ordered(self) -> (usize, usize) {
		if self.anchor <= self.focus { (self.anchor, self.focus) } else { (self.focus, self.anchor) }
	}

	fn collapsed(self) -> bool {
		self.anchor == self.focus
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Anchor {
	left: f32,
	bottom: f32,
}

impl Anchor {
	fn spawner(self, field: Rect) -> Rect {
		Rect::from_min_size(field.min + vec2(self.left, self.bottom), Vec2::ZERO)
	}
}

#[derive(Clone, Debug)]
struct Snapshot {
	text: String,
	selection: TextRange,
}

#[derive(Clone, Debug)]
struct Rendered {
	text: String,
	tokens: Vec<MathExpressionToken>,
	tooltips: Vec<MathExpressionTooltip>,
	errors: Vec<MathExpressionRange>,
}

#[derive(Clone, Debug)]
struct Completion {
	offered: MathExpressionCompletions,
	text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
	left: f32,
	top: f32,
	bottom: f32,
}

#[derive(Clone, Debug)]
struct Signature {
	tooltip: TooltipContent,
	bounds: Bounds,
}

#[derive(Clone, Debug)]
struct Constant {
	start: usize,
	end: usize,
	text: String,
	digit: Digit,
	after_operand: bool,
	anchor: Anchor,
}

#[derive(Clone, Debug)]
struct ConstantOpened {
	text: String,
	selection: TextRange,
	start: usize,
}

#[derive(Clone, Debug)]
struct Evaluating {
	source: String,
	start: usize,
	literal: String,
}

struct DocumentedGroup {
	documented: usize,
	opener: usize,
	argument: usize,
}

pub(crate) enum MathExpressionInputEvent {
	Analyze { source: String, caret: Option<usize>, asked: bool },
	Evaluate(String),
	CommitText(String),
	UpdateText(String),
	StartHistoryTransaction,
	CommitHistoryTransaction,
	PointerLock,
}

#[derive(Clone, Default)]
struct State {
	value: String,
	text: String,
	editing: bool,
	focused: bool,
	undo_stack: Vec<Snapshot>,
	redo_stack: Vec<Snapshot>,
	typing_end: Option<usize>,
	pending: Option<TextRange>,
	rendered: Option<Rendered>,
	matched: Option<(usize, usize)>,
	completion: Option<Completion>,
	completion_open: bool,
	completion_asked: Option<String>,
	completion_anchor: Anchor,
	signature_open: bool,
	signature: Option<Signature>,
	constant_open: bool,
	constant: Option<Constant>,
	adjusting: bool,
	pressing: bool,
	dragging: bool,
	held_selection: Option<TextRange>,
	constant_opened: Option<ConstantOpened>,
	reverted: bool,
	evaluating: Option<Evaluating>,

	selection: TextRange,
	notified_selection: Option<(TextRange, bool)>,
	last_interaction: f64,
	popover: Option<Rect>,
	completions_menu: Option<Rect>,
	popover_field_focused: bool,
	released_at: Option<u64>,

	/// What was typed but has to wait, in order, and since when.
	held_events: Vec<Event>,
	held_since: Option<f64>,
}

fn editor_width(field_width: f32, look: &MathExpressionInputStyle) -> f32 {
	(field_width - look.text_inset().sum().x).max(look.editor_min_width)
}

fn rows_id(id: Id) -> Id {
	id.with("math_rows")
}

fn container<'a>(editor_size: Vec2, look: &MathExpressionInputStyle) -> ContainerAtom<'a> {
	let style = &look.layout;
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	let mut editor = Atom::custom(IdSalt::new(EDITOR), editor_size);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
		editor = editor.atom_align(align2);
	}
	container.push_right(editor);
	container
}

fn paint_field(ui: &Ui, field: Rect, editor_width: f32, look: &MathExpressionInputStyle) -> Rect {
	let editor_size = vec2(editor_width, field.height() - look.layout.frame.total_margin().sum().y);
	let custom = container(editor_size, look).measure(ui, field.size()).paint_at(ui, field);
	atoms::custom_rect(&custom, IdSalt::new(EDITOR)).expect("the field holds its editor")
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let look = look(ui, props.disabled);
	let (job, _) = text_job(&props.value, &props.tokens, &look, f32::INFINITY);
	let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
	let editor_size = galley.size() + look.editor_padding.sum();
	let mut item = FlexItem::grow(atoms::natural_size(ui, container(editor_size, &look)).x.ceil());
	item.min = look.min_width;
	item
}

fn field_height(rows: usize, look: &MathExpressionInputStyle) -> f32 {
	look.text_inset().sum().y + rows.max(1) as f32 * look.line_height
}

pub(crate) fn height(ui: &Ui, id: Id, props: &Props, width: f32) -> f32 {
	let look = look(ui, props.disabled);
	let rows = ui.data(|data| data.get_temp::<usize>(rows_id(id))).unwrap_or_else(|| {
		let (job, _) = text_job(&props.value, &props.tokens, &look, editor_width(width, &look));
		ui.ctx().fonts_mut(|fonts| fonts.layout_job(job)).rows.len()
	});
	field_height(rows, &look)
}

pub(crate) struct MathExpressionInputOutput {
	pub response: Response,
	pub events: Vec<MathExpressionInputEvent>,
}

pub(crate) struct MathExpressionInput<'a> {
	id: Id,
	props: &'a Props,
	widget_id: WidgetId,
	store: &'a MathExpressionStore,
}

impl<'a> MathExpressionInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, widget_id: WidgetId, store: &'a MathExpressionStore) -> Self {
		Self { id, props, widget_id, store }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> MathExpressionInputOutput {
		let Self { id, props, widget_id, store } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let state_id = id.with("math_state");
		let state = take_state(ui, state_id).unwrap_or_else(|| State {
			value: props.value.clone(),
			text: props.value.clone(),
			..Default::default()
		});
		keep_mounted(ui, state_id, Mount(widget_id.0));

		let edit_id = id.with("editor");
		editor::frame(ui.ctx(), |frame| frame.text_field_rects.push(rect.intersect(ui.clip_rect())));
		let given_focus = field_input::register_text_field(ui, edit_id, props.disabled);
		let ctx = ui.ctx().clone();
		let now = ui.input(|input| input.time);
		let pass = ctx.cumulative_pass_nr();
		let look = look(ui, props.disabled);
		let mut instance = Instance {
			props,
			widget_id,
			store,
			state,
			edit_id,
			given_focus,
			id,
			field: rect.round_to_pixels(ui.pixels_per_point()),
			editor: Rect::NOTHING,
			width: editor_width(rect.width(), &look),
			look,
			layout: None,
			outgoing: Vec::new(),
			ctx,
			now,
			pass,
		};
		if given_focus {
			instance.set_selection(TextRange::caret(0));
		}
		let response = instance.show(ui);

		let Instance { state, layout, outgoing, .. } = instance;
		if !outgoing.is_empty() {
			ui.ctx().request_repaint();
		}

		let rows = layout.as_ref().map_or(1, |layout| layout.galley.rows.len());
		if ui.data(|data| data.get_temp::<usize>(rows_id(id))).is_some_and(|measured| measured != rows) {
			ui.ctx().request_discard("A math expression's height comes from its rows");
		}
		ui.data_mut(|data| data.insert_temp(rows_id(id), rows));
		keep_state(ui, state_id, state);

		MathExpressionInputOutput { response, events: outgoing }
	}
}

impl Widget for MathExpressionInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

#[derive(Clone)]
struct Mount(u64);

impl Unmount for Mount {
	fn unmount(self, _: &Ui, cx: &mut Cx, _: Id) {
		cx.stores.math_expression.forget(self.0);
	}
}

struct Instance<'a> {
	props: &'a Props,
	widget_id: WidgetId,
	store: &'a MathExpressionStore,
	state: State,
	id: Id,
	edit_id: Id,
	given_focus: bool,
	field: Rect,
	editor: Rect,
	width: f32,
	look: MathExpressionInputStyle,
	layout: Option<TextLayout>,
	outgoing: Vec<MathExpressionInputEvent>,
	ctx: Context,
	now: f64,
	pass: u64,
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::scrollbar::{self, Look};
	use egui::{RawInput, Sense, UiBuilder, pos2};

	pub(super) fn themed(run: impl FnMut(&mut Ui)) {
		let ctx = Context::default();
		ctx.set_fonts(crate::theme::font_definitions());
		crate::theme::register(&ctx);
		ctx.run_ui(egui::RawInput::default(), run).textures_delta.clear();
	}

	#[test]
	fn the_field_adds_its_margin_and_padding_to_the_text() {
		themed(|ui| {
			let look = look(ui, false);
			assert_eq!((editor_width(100., &look), editor_width(40., &look)), (84., 30.));
			assert_eq!((field_height(0, &look), field_height(1, &look), field_height(3, &look)), (24., 24., 60.));
			assert_eq!(atoms::natural_size(ui, container(vec2(50.5, 24.), &look)), vec2(66.5, 24.));
		});
	}

	#[test]
	fn tab_scrolls_to_the_caret_of_a_field_taller_than_the_view() {
		let ctx = Context::default();
		ctx.set_fonts(crate::theme::font_definitions());
		crate::theme::register(&ctx);
		let props = Props::new(["1"; 20].join("\n"));
		let store = MathExpressionStore::default();
		let another_field = Id::unique("another_field");
		let view = Rect::from_min_size(pos2(0., 0.), vec2(200., 100.));

		let pass = || {
			let mut first_row = Rect::NOTHING;
			ctx.run_ui(RawInput::default(), |ui| {
				let mut area_ui = ui.new_child(UiBuilder::new().max_rect(view));
				area_ui.shrink_clip_rect(view);
				area_ui.spacing_mut().item_spacing = Vec2::ZERO;
				field_input::register_text_field(&area_ui, another_field, false);

				let output = scrollbar::show_area(
					&mut area_ui,
					Id::unique("area"),
					Look::SCROLLABLE,
					[false, true],
					|area| area.auto_shrink(false),
					|ui| {
						ui.add_space(2. * view.height());
						let id = Id::unique("expression");
						let (rect, _) = ui.allocate_exact_size(vec2(180., height(ui, id, &props, 180.)), Sense::hover());
						assert!(rect.height() > 2. * view.height(), "the field is far taller than the view");
						crate::components::layout::place(ui, rect, |ui| MathExpressionInput::new(id, &props, WidgetId(1), &store).show(ui));
						rect.with_max_y(rect.top() + field_height(1, &look(ui, false)))
					},
				);
				first_row = output.inner;
			})
			.textures_delta
			.clear();
			first_row
		};

		pass();
		assert!(pass().top() > view.bottom(), "the field starts below the view");
		field_input::move_tab_focus(&ctx, another_field, false);
		pass();
		pass();
		assert!(view.contains_rect(pass()), "Tab places the caret on the first row");
	}

	#[test]
	fn the_editor_spans_the_field_inside_its_side_margins() {
		themed(|ui| {
			let look = look(ui, false);
			for (field, width) in [
				(Rect::from_min_size(pos2(10., 20.), vec2(200., 24.)), 184.),
				(Rect::from_min_size(pos2(3.333_333_3, 7.333_333_5), vec2(120.666_664, 42.)), 104.666_664),
				(Rect::from_min_size(pos2(0., 0.), vec2(40., 24.)), 30.),
			] {
				let editor = paint_field(ui, field, width, &look);
				assert_eq!(editor, Rect::from_min_size(pos2(field.min.x + 8., field.min.y), vec2(width, field.height())));
				assert_eq!(editor.min + look.editor_padding.left_top(), field.min + vec2(8., 4.));
			}
		});
	}
}
