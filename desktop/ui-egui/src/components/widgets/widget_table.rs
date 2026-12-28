use super::widget_layout::{SpanClass, SpanStyle};
use super::widget_span;
use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::{self, FlexItem};
use crate::theme::{self, *};
use crate::utility_functions::colors::{Pattern, pattern_texture};
use egui::class::{Classes, HasClasses};
use egui::epaint::{RectShape, Shadow};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align, Align2, Atom, AtomExt, Color32, ContainerAtom, Frame, Id, IdSalt, Margin, Pos2, Rect, Sense, TextWrapMode, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, TableScrollWindow, Widget, WidgetInstance, WidgetTable};
use graphite_wasm_wrapper::EditorCommand;

const ROW_HEIGHT: f32 = 32.;
const ROW_SPACING: f32 = 4.;
const ROW_PITCH: f32 = ROW_HEIGHT + ROW_SPACING;
const REQUESTED_BEYOND_VIEW_PIXELS: f32 = 720.;
const REQUEST_AHEAD_PIXELS: f32 = 240.;
const HEADING_SHADOW_SPREAD: f32 = 4.;

const UNSTYLED: &str = "unstyled";
const CONTENT: &str = "content";

#[derive(Clone, Debug)]
pub(crate) struct WidgetTableStyle {
	pub frame: Frame,
	pub spacing: f32,
	pub cell: Frame,
	pub cell_align: Align,
	pub heading_shadow: Shadow,
	pub heading_dots: Color32,
	pub stand_in: Frame,
}

impl WidgetStyle for WidgetTableStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> WidgetTableStyle {
	if args.classes.has_class(UNSTYLED) {
		return WidgetTableStyle {
			frame: Frame::NONE,
			spacing: 2.,
			cell: Frame::NONE.inner_margin(Margin::same(1)),
			cell_align: Align::Center,
			heading_shadow: Shadow::NONE,
			heading_dots: Color32::TRANSPARENT,
			stand_in: Frame::NONE,
		};
	}
	WidgetTableStyle {
		frame: Frame::new().fill(COLOR_3_DARKGRAY).corner_radius(2),
		spacing: 4.,
		cell: Frame::new().fill(COLOR_2_MILDBLACK).corner_radius(2).inner_margin(Margin::symmetric(8, 4)),
		cell_align: Align::Min,
		heading_shadow: Shadow {
			spread: HEADING_SHADOW_SPREAD as u8,
			color: COLOR_3_DARKGRAY,
			..Shadow::NONE
		},
		heading_dots: COLOR_4_DIMGRAY,
		stand_in: Frame::new().fill(COLOR_2_MILDBLACK),
	}
}

#[derive(Clone, Copy)]
pub(crate) struct RowRequests {
	pub id: Id,
	pub request: fn(u32, u32) -> EditorCommand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowsSent {
	start: u32,
	end: u32,
	total: u32,
}

impl RowsSent {
	fn of(table: &WidgetTable) -> Option<Self> {
		let TableScrollWindow { rows_before, rows_after } = table.scroll_window?;
		let end = rows_before + table.rows.len().saturating_sub(1) as u32;
		Some(Self {
			start: rows_before,
			end,
			total: end + rows_after,
		})
	}
}

#[derive(Clone, Default)]
struct VirtualScrollState {
	rows_sent: Option<RowsSent>,
	requested: Option<(u32, u32)>,
	column_content_widths: Vec<f32>,
	column_content_widths_table: Option<(u32, usize)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TableStyle {
	pub spacing: f32,
	pub padding: Margin,
	pub width: Option<f32>,
	pub cell_max_width: Option<f32>,
	pub narrow_unlabeled_first_column: bool,
}

impl TableStyle {
	pub(crate) fn of(ui: &Ui, table: &WidgetTable) -> Self {
		let look = look(ui, table);
		Self {
			spacing: look.spacing,
			padding: look.cell.inner_margin,
			width: None,
			cell_max_width: None,
			narrow_unlabeled_first_column: false,
		}
	}
}

fn look(ui: &Ui, table: &WidgetTable) -> WidgetTableStyle {
	theme::style(ui, &Classes::default().with_class_if(UNSTYLED, table.unstyled), WidgetState::Inactive)
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, table: &WidgetTable, target: LayoutTarget) {
	let style = TableStyle::of(ui, table);
	let layout = lay_out(ui, table, target, style, &[]);
	let (rect, _) = ui.allocate_exact_size(layout.size, Sense::hover());
	paint(ui, cx, table, target, style, &layout, rect.min);
}

pub(crate) fn show_at(ui: &mut Ui, cx: &mut Cx, table: &WidgetTable, target: LayoutTarget, style: TableStyle, position: Pos2) -> Vec2 {
	show_scrolled_at(ui, cx, table, target, style, position, None)
}

pub(crate) fn show_scrolled_at(ui: &mut Ui, cx: &mut Cx, table: &WidgetTable, target: LayoutTarget, style: TableStyle, position: Pos2, requests: Option<RowRequests>) -> Vec2 {
	let rows_sent = RowsSent::of(table);
	let state_id = requests.filter(|_| rows_sent.is_some()).map(|requests| requests.id.with("virtual_scroll"));
	let mut state: VirtualScrollState = state_id.and_then(|id| take_state(ui, id)).unwrap_or_default();

	if let Some(rows_sent) = rows_sent
		&& state_id.is_some()
	{
		widen_columns_to_fit_rows_sent(ui, table, style, rows_sent, &mut state);
	}
	let layout = lay_out(ui, table, target, style, &state.column_content_widths);

	if let (Some(rows_sent), Some(requests), Some(id)) = (rows_sent, requests, state_id) {
		if state.rows_sent != Some(rows_sent) {
			state.rows_sent = Some(rows_sent);
			state.requested = None;
		}
		request_rows_in_view(ui, cx, &layout, position, rows_sent, requests, &mut state);
		keep_state(ui, id, state);
	}

	paint(ui, cx, table, target, style, &layout, position);
	layout.size
}

pub(crate) fn size(ui: &Ui, table: &WidgetTable, target: LayoutTarget, style: TableStyle) -> Vec2 {
	lay_out(ui, table, target, style, &[]).size
}

fn widen_columns_to_fit_rows_sent(ui: &Ui, table: &WidgetTable, style: TableStyle, rows_sent: RowsSent, state: &mut VirtualScrollState) {
	let columns = table.rows.first().map_or(0, Vec::len);
	let table_counts = (rows_sent.total, columns);
	if state.column_content_widths_table != Some(table_counts) {
		state.column_content_widths_table = Some(table_counts);
		state.column_content_widths.clear();
	}

	let widths = &mut state.column_content_widths;
	for (row, row_spans) in table.rows.iter().zip(cell_spans(table)).skip(1) {
		for (cell, (start, span)) in row.iter().zip(row_spans) {
			if span != 1 {
				continue;
			}
			if widths.len() <= start {
				widths.resize(start + 1, 0.);
			}
			widths[start] = widths[start].max(cell_natural_width(ui, cell, style).ceil());
		}
	}
}

fn request_rows_in_view(ui: &Ui, cx: &mut Cx, layout: &TableLayout, position: Pos2, rows_sent: RowsSent, requests: RowRequests, state: &mut VirtualScrollState) {
	let Some(&(_, heading_height)) = layout.rows.first() else { return };
	let scroller = ui.clip_rect();
	let total = rows_sent.total;

	let first_row_top = position.y + ROW_SPACING + heading_height + ROW_SPACING;
	let view_top = scroller.min.y - first_row_top;
	let view_bottom = view_top + scroller.height();

	let rows_covering = |top: f32, bottom: f32| {
		let clamp = |row: f32| (row.max(0.) as u32).min(total);
		(clamp((top / ROW_PITCH).floor()), clamp((bottom / ROW_PITCH).ceil()))
	};

	let needed = rows_covering(view_top - REQUEST_AHEAD_PIXELS, view_bottom + REQUEST_AHEAD_PIXELS);
	if needed.0 >= rows_sent.start && needed.1 <= rows_sent.end {
		return;
	}

	let requested = rows_covering(view_top - REQUESTED_BEYOND_VIEW_PIXELS, view_bottom + REQUESTED_BEYOND_VIEW_PIXELS);
	if state.requested == Some(requested) {
		return;
	}

	state.requested = Some(requested);
	cx.send((requests.request)(requested.0, requested.1));
}

pub(crate) fn natural_width(ui: &Ui, table: &WidgetTable, style: TableStyle) -> f32 {
	let columns = column_widths(ui, table, TableStyle { width: None, ..style }, &[]);
	columns.iter().sum::<f32>() + style.spacing * (columns.len() as f32 + 1.)
}

fn span_style(style: TableStyle) -> SpanStyle {
	let class = if style.cell_max_width.is_some() { SpanClass::Ellipsis } else { SpanClass::Default };
	SpanStyle {
		class,
		..SpanStyle::default().narrow()
	}
}

struct TableLayout {
	columns: Vec<(f32, f32)>,
	rows: Vec<(f32, f32)>,
	stand_ins: Vec<(f32, f32)>,
	cells: Vec<Vec<CellLayout>>,
	size: Vec2,
}

struct CellLayout {
	start: usize,
	span: usize,
	placed: Vec<(f32, f32)>,
	height: f32,
}

fn cell_spans(table: &WidgetTable) -> Vec<Vec<(usize, usize)>> {
	let columns = table.rows.first().map_or(0, Vec::len);
	table
		.rows
		.iter()
		.map(|row| {
			let span = if row.len() < columns { columns - row.len() + 1 } else { 1 };
			(0..row.len()).map(|index| (index * span, span)).collect()
		})
		.collect()
}

fn cell_items(ui: &Ui, cell: &[WidgetInstance], style: TableStyle) -> Vec<FlexItem> {
	let mut items = widget_span::flex_items(ui, cell, span_style(style));
	let Some(max_width) = style.cell_max_width else { return items };
	for (item, instance) in items.iter_mut().zip(cell) {
		let capped = match &*instance.widget {
			Widget::TextLabel(label) => label.sizing.max_width.is_none(),
			Widget::TextButton(button) => button.sizing.max_width.is_none(),
			_ => false,
		};
		if capped {
			item.max = max_width;
		}
	}
	items
}

fn cell_natural_width(ui: &Ui, cell: &[WidgetInstance], style: TableStyle) -> f32 {
	cell_items(ui, cell, style).iter().map(|item| item.margin_left + item.natural()).sum()
}

fn column_widths(ui: &Ui, table: &WidgetTable, style: TableStyle, min_content: &[f32]) -> Vec<f32> {
	let spans = cell_spans(table);
	let count = spans.iter().map(|row| row.last().map_or(0, |(start, span)| start + span)).max().unwrap_or(0);
	let mut widths: Vec<f32> = (0..count).map(|column| min_content.get(column).map_or(0., |width| width + style.padding.sum().x)).collect();

	let mut spanning = Vec::new();
	for (row, row_spans) in table.rows.iter().zip(&spans) {
		for (cell, &(start, span)) in row.iter().zip(row_spans) {
			let width = cell_natural_width(ui, cell, style) + style.padding.sum().x;
			if span == 1 {
				widths[start] = widths[start].max(width);
			} else {
				spanning.push((start, span, width));
			}
		}
	}

	spanning.sort_by_key(|(_, span, _)| *span);
	for (start, span, width) in spanning {
		let columns = &mut widths[start..start + span];
		let current = columns.iter().sum::<f32>() + style.spacing * (span as f32 - 1.);
		widen(columns, width - current, None);
	}

	if let Some(width) = style.width {
		let natural = widths.iter().sum::<f32>() + style.spacing * (count as f32 + 1.);
		let first_cell_unlabeled = table
			.rows
			.first()
			.and_then(|row| row.first())
			.is_some_and(|cell| cell.iter().any(|instance| matches!(&*instance.widget, Widget::TextLabel(label) if label.value.is_empty())));
		let fixed = (count > 1 && table.rows.len() > 1 && style.narrow_unlabeled_first_column && first_cell_unlabeled).then_some(0);
		widen(&mut widths, width - natural, fixed);
	}

	widths
}

fn widen(columns: &mut [f32], extra: f32, fixed: Option<usize>) {
	if extra <= 0. {
		return;
	}
	let widening = |index: usize| Some(index) != fixed;
	let total: f32 = columns.iter().enumerate().filter(|&(index, _)| widening(index)).map(|(_, width)| width).sum();
	let count = (0..columns.len()).filter(|&index| widening(index)).count().max(1) as f32;
	for (index, width) in columns.iter_mut().enumerate() {
		if widening(index) {
			*width += if total > 0. { extra * *width / total } else { extra / count };
		}
	}
}

fn lay_out(ui: &Ui, table: &WidgetTable, target: LayoutTarget, style: TableStyle, min_content: &[f32]) -> TableLayout {
	let widths = column_widths(ui, table, style, min_content);
	let mut columns = Vec::with_capacity(widths.len());
	let mut x = style.spacing;
	for width in widths {
		columns.push((x, width));
		x += width + style.spacing;
	}

	let spans = cell_spans(table);
	let mut rows = Vec::with_capacity(table.rows.len());
	let mut cells = Vec::with_capacity(table.rows.len());
	let mut stand_ins = Vec::new();
	let mut y = style.spacing;
	let mut stand_in = |y: &mut f32, unsent: u32| {
		if unsent > 0 {
			let height = unsent as f32 * ROW_PITCH - ROW_SPACING;
			stand_ins.push((*y, height));
			*y += height + style.spacing;
		}
	};
	for (row_index, (row, row_spans)) in table.rows.iter().zip(&spans).enumerate() {
		if row_index == 1
			&& let Some(window) = table.scroll_window
		{
			stand_in(&mut y, window.rows_before);
		}
		let row_cells: Vec<CellLayout> = row
			.iter()
			.zip(row_spans)
			.map(|(cell, &(start, span))| {
				let items = cell_items(ui, cell, style);
				let placed = flex::place(&items, spanned_width(&columns, start, span) - style.padding.sum().x);
				let height = widget_span::row_height(ui, cell, &flex::widths(&placed), target, span_style(style));
				CellLayout { start, span, placed, height }
			})
			.collect();
		let height = row_cells.iter().map(|cell| cell.height + style.padding.sum().y).fold(0., f32::max);
		rows.push((y, height));
		cells.push(row_cells);
		y += height + style.spacing;
	}
	if table.rows.len() == 1
		&& let Some(window) = table.scroll_window
	{
		stand_in(&mut y, window.rows_before);
	}
	if let Some(window) = table.scroll_window {
		stand_in(&mut y, window.rows_after);
	}

	TableLayout {
		size: vec2(x, if table.rows.is_empty() { 0. } else { y }),
		columns,
		rows,
		stand_ins,
		cells,
	}
}

fn spanned_width(columns: &[(f32, f32)], start: usize, span: usize) -> f32 {
	let (left, _) = columns[start];
	let (last_left, last_width) = columns[start + span - 1];
	last_left + last_width - left
}

fn cell<'a>(look: &WidgetTableStyle, padding: Margin, heading: bool, content: Vec2) -> ContainerAtom<'a> {
	let shadow = if heading { look.heading_shadow } else { Shadow::NONE };
	let mut container = ContainerAtom::new(())
		.gap(0.)
		.frame(look.cell.inner_margin(padding).shadow(shadow))
		.align2(Align2([Align::Min, look.cell_align]))
		.wrap_mode(TextWrapMode::Extend);
	container.push_right(Atom::custom(IdSalt::new(CONTENT), content).atom_align(Align2::LEFT_TOP));
	container
}

fn stand_in_row<'a>(look: &WidgetTableStyle, layout: &TableLayout, spacing: f32, height: f32) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(spacing).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	for &(_, width) in &layout.columns {
		container.push_right(Atom::container(ContainerAtom::new(()).frame(look.stand_in).min_size(vec2(width, height))));
	}
	container
}

fn paint(ui: &mut Ui, cx: &mut Cx, table: &WidgetTable, target: LayoutTarget, style: TableStyle, layout: &TableLayout, position: Pos2) {
	let look = look(ui, table);
	let shadow_spread = f32::from(look.heading_shadow.spread);
	let table_rect = Rect::from_min_size(position, layout.size);
	if !table.unstyled {
		ui.painter().rect_filled(table_rect, look.frame.corner_radius, look.frame.fill);
	}

	if !table.unstyled {
		for &(top, height) in &layout.stand_ins {
			paint_stand_in(ui, &look, layout, style.spacing, Rect::from_min_size(position + vec2(0., top), vec2(layout.size.x, height)));
		}
	}

	let row_count = table.rows.len();
	for row_index in (1..row_count).chain(0..row_count.min(1)) {
		let (row, cells, (natural_top, height)) = (&table.rows[row_index], &layout.cells[row_index], layout.rows[row_index]);
		let heading = row_index == 0 && !table.unstyled;
		let top = if heading { sticky_top(ui, natural_top, height, position, layout) } else { natural_top };
		let row_rect = Rect::from_min_size(position + vec2(0., top), vec2(layout.size.x, height));
		if !ui.is_rect_visible(row_rect) {
			continue;
		}
		if heading && top != natural_top {
			ui.interact(row_rect.expand(shadow_spread), Id::unique(("table_heading", position.x.to_bits(), cells.len())), Sense::click());
		}
		for (widgets, cell_layout) in row.iter().zip(cells) {
			let width = spanned_width(&layout.columns, cell_layout.start, cell_layout.span);
			let cell_rect = Rect::from_min_size(position + vec2(layout.columns[cell_layout.start].0, top), vec2(width, height));
			let content = vec2(width - style.padding.sum().x, cell_layout.height);
			let custom = cell(&look, style.padding, heading, content).measure(ui, cell_rect.size()).paint_at(ui, cell_rect);
			if !table.unstyled && row_index == 0 {
				paint_dots(ui, &look, cell_rect);
			}
			if let Some(span_rect) = atoms::custom_rect(&custom, IdSalt::new(CONTENT)) {
				widget_span::show_items(ui, cx, widgets, &cell_layout.placed, span_rect, target, span_style(style));
			}
		}
	}
}

fn sticky_top(ui: &Ui, top: f32, height: f32, position: Pos2, layout: &TableLayout) -> f32 {
	let scrolled_past = ui.clip_rect().min.y - position.y;
	let lowest = layout.size.y - ROW_SPACING - height;
	scrolled_past.min(lowest).max(top)
}

fn paint_stand_in(ui: &Ui, look: &WidgetTableStyle, layout: &TableLayout, spacing: f32, rect: Rect) {
	let visible = rect.intersect(ui.clip_rect());
	if !visible.is_positive() {
		return;
	}
	let first = ((visible.min.y - rect.min.y) / ROW_PITCH).floor().max(0.) as u32;
	let last = ((visible.max.y - rect.min.y) / ROW_PITCH).ceil() as u32;
	let left = layout.columns.first().map_or(0., |&(left, _)| left);
	for stripe in first..last {
		let top = rect.min.y + stripe as f32 * ROW_PITCH;
		let stripe = Rect::from_x_y_ranges(rect.min.x + left..=rect.max.x, top..=(top + ROW_HEIGHT).min(rect.max.y));
		stand_in_row(look, layout, spacing, stripe.height()).measure(ui, stripe.size()).paint_at(ui, stripe);
	}
}

fn paint_dots(ui: &Ui, look: &WidgetTableStyle, rect: Rect) {
	let uv = Rect::from_min_size(Pos2::ZERO, rect.size() / Pattern::Dots.size());
	ui.painter()
		.add(RectShape::filled(rect, look.cell.corner_radius, look.heading_dots).with_texture(pattern_texture(ui.ctx(), Pattern::Dots), uv));
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;
	use graphite_editor::messages::prelude::Message;

	fn virtually_scrolled_table() -> WidgetTable {
		let row = |text: &str| vec![vec![TextLabel::new(text).widget_instance()]];
		WidgetTable {
			rows: vec![row("Heading"), row("10"), row("11")],
			unstyled: false,
			scroll_window: Some(TableScrollWindow { rows_before: 10, rows_after: 5 }),
		}
	}

	fn draw_in_view(table: &WidgetTable, view_height: f32, passes: usize) -> (Vec<Message>, Vec2) {
		let ctx = egui::Context::default();
		ctx.set_fonts(font_definitions());
		crate::theme::register(&ctx);
		let (mut stores, mut commands) = (Stores::default(), Vec::new());
		let mut size = Vec2::ZERO;
		for _ in 0..passes {
			ctx.run_ui(egui::RawInput::default(), |ui| {
				ui.set_clip_rect(Rect::from_min_size(Pos2::ZERO, vec2(400., view_height)));
				let mut cx = Cx {
					stores: &mut stores,
					commands: &mut commands,
				};
				let requests = RowRequests {
					id: Id::unique("table"),
					request: |start, end| EditorCommand::SetDataPanelRowsInView { start, end },
				};
				let style = TableStyle::of(ui, table);
				size = show_scrolled_at(ui, &mut cx, table, LayoutTarget::DataPanel, style, Pos2::ZERO, Some(requests));
			})
			.textures_delta
			.clear();
		}
		(commands, size)
	}

	#[test]
	fn the_unsent_rows_take_the_room_of_as_many_rows() {
		let table = virtually_scrolled_table();
		let (_, size) = draw_in_view(&table, 300., 1);
		let row = 24. + 2. * 4.;
		let heading_and_sent_rows = 4. + 3. * (row + 4.);
		assert_eq!(size.y, heading_and_sent_rows + (10. * ROW_PITCH - ROW_SPACING + 4.) + (5. * ROW_PITCH - ROW_SPACING + 4.));
	}

	#[test]
	fn rows_in_view_that_werent_sent_are_asked_for_once() {
		let table = virtually_scrolled_table();
		let (commands, _) = draw_in_view(&table, 300., 3);
		let expected: Message = EditorCommand::SetDataPanelRowsInView { start: 0, end: 17 }.into();
		assert_eq!(commands.iter().map(|command| format!("{command:?}")).collect::<Vec<_>>(), vec![format!("{expected:?}")]);
	}
}
