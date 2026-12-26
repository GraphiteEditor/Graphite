use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::inputs::field_input;
use crate::components::widgets::widget_layout::{self, SpanStyle};
use crate::components::widgets::widget_span::{self, Direction};
use crate::components::widgets::widget_table::{self, RowRequests, TableStyle};
use crate::components::window::panel::BODY_PADDING_BOTTOM;
use crate::stores::Stores;
use crate::theme;
use egui::class::Classes;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, AtomKind, ContainerAtom, Frame, Id, IdSalt, IntoSizedResult, Margin, Pos2, Rect, ScrollArea, Sense, SizedAtomKind, TextWrapMode, Ui, UiBuilder, Vec2, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, Widget, WidgetInstance};
use graphite_wasm_wrapper::EditorCommand;

const PADDING_X: f32 = 4.;
const TABLE_MARGIN: f32 = 4.;
const CELL_MAX_WIDTH: f32 = 400.;
const TEXT_AREA_PADDING_Y: f32 = 4.;

const BAR: &str = "bar";
const BODY: &str = "body";
const PATH: &str = "path";
const CONTEXT: &str = "context";

#[derive(Clone, Debug)]
pub(crate) struct DataStyle {
	pub padding: Margin,
	pub top_bar_padding: Margin,
	pub body_padding: Margin,
	pub table_margin: f32,
	pub cell_max_width: f32,
	pub text_area_padding: Margin,
}

impl WidgetStyle for DataStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> DataStyle {
	DataStyle {
		padding: Margin {
			bottom: BODY_PADDING_BOTTOM as i8,
			..Margin::ZERO
		},
		top_bar_padding: Margin::symmetric(PADDING_X as i8, 0),
		body_padding: Margin::symmetric(PADDING_X as i8, 0),
		table_margin: TABLE_MARGIN,
		cell_max_width: CELL_MAX_WIDTH,
		text_area_padding: Margin::symmetric(0, TEXT_AREA_PADDING_Y as i8),
	}
}

fn themed(ui: &Ui) -> DataStyle {
	theme::style(ui, &Classes::default(), WidgetState::Noninteractive)
}

fn room<'a>(name: &str, size: impl FnOnce(Vec2) -> Vec2 + 'a) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty {
			size: Some(size(args.available_size)),
		},
	})
	.atom_id(IdSalt::new(name))
	.atom_align(Align2::LEFT_TOP)
}

fn panel<'a>(look: &DataStyle, bar_height: Option<f32>) -> ContainerAtom<'a> {
	let mut panel = ContainerAtom::new(())
		.direction(egui::Direction::TopDown)
		.gap(0.)
		.frame(Frame::new().inner_margin(look.padding))
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(height) = bar_height {
		panel.push_right(room(BAR, move |room| vec2(room.x, height)));
	}
	panel.push_right(room(BODY, |room| room).atom_shrink(true));
	panel
}

fn top_bar<'a>(look: &DataStyle, context_shown: bool) -> ContainerAtom<'a> {
	let mut bar = ContainerAtom::new(())
		.gap(0.)
		.frame(Frame::new().inner_margin(look.top_bar_padding))
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend);
	if context_shown {
		bar.push_right(room(PATH, |room| vec2(room.x / 2., room.y)));
		bar.push_right(room(CONTEXT, |room| room).atom_shrink(true));
	} else {
		bar.push_right(room(PATH, |room| room).atom_shrink(true));
	}
	bar
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let body = ui.max_rect();
	let look = themed(ui);
	let style = SpanStyle::default();

	let portfolio = &cx.stores.portfolio;
	let empty = portfolio.data_panel_path_layout.0.is_empty() && portfolio.data_panel_context_layout.0.is_empty();
	let context_shown = widget_layout::spans(&portfolio.data_panel_context_layout).next().is_some();
	let parts = panel(&look, (!empty).then_some(style.row_height)).measure(ui, body.size()).paint_at(ui, body);
	let part = |parts: &[(IdSalt, Rect)], name| atoms::custom_rect(parts, IdSalt::new(name)).unwrap_or(Rect::NOTHING);
	if !empty {
		let bar = part(&parts, BAR);
		let bar_parts = top_bar(&look, context_shown).measure(ui, bar.size()).paint_at(ui, bar);
		show_bar_part(
			ui,
			cx,
			id,
			part(&bar_parts, PATH),
			|stores| &mut stores.portfolio.data_panel_path_layout,
			LayoutTarget::DataPanelPath,
			false,
		);
		if context_shown {
			show_bar_part(
				ui,
				cx,
				id,
				part(&bar_parts, CONTEXT),
				|stores| &mut stores.portfolio.data_panel_context_layout,
				LayoutTarget::DataPanelContext,
				true,
			);
		}
	}

	let body_rect = part(&parts, BODY);
	let mut body_ui = ui.new_child(UiBuilder::new().id_salt("data_panel_body").max_rect(body_rect));
	body_ui.shrink_clip_rect(body_rect);
	let scroll_area = |area: ScrollArea| area.auto_shrink(false);
	scrollbar::show_area(&mut body_ui, id.with("body"), Look::SCROLLABLE, [true, true], scroll_area, |ui| {
		ui.spacing_mut().item_spacing = Vec2::ZERO;
		let origin = ui.cursor().min;
		let viewport = ui.max_rect();
		let content_left = origin.x + look.body_padding.leftf();
		let content_width = (viewport.width() - look.body_padding.sum().x).max(0.);
		let mut y = origin.y;
		let mut extent = origin;

		cx.with_layout(
			|stores| &mut stores.portfolio.data_panel_layout,
			|cx, layout| {
				for group in &layout.0 {
					match group {
						LayoutGroup::Row(row) => {
							let rect = show_row(ui, cx, &row.widgets, pos2(content_left, y), content_width, viewport.max.y, style);
							y = rect.max.y;
							extent = extent.max(rect.max);
						}
						LayoutGroup::Column(column) => {
							let mut stack = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(pos2(content_left, y), vec2(content_width, f32::INFINITY))));
							widget_span::show(&mut stack, cx, &column.widgets, Direction::Column, LayoutTarget::DataPanel, style);
							let rect = stack.min_rect();
							y = rect.max.y;
							extent = extent.max(rect.max);
						}
						LayoutGroup::Table(table) => {
							let table_style = TableStyle {
								width: Some(content_width + 2. * look.table_margin),
								cell_max_width: Some(look.cell_max_width),
								narrow_unlabeled_first_column: true,
								..TableStyle::of(ui, table)
							};
							let top_left = pos2(content_left - look.table_margin, y - look.table_margin);
							let requests = RowRequests {
								id: id.with("table"),
								request: |start, end| EditorCommand::SetDataPanelRowsInView { start, end },
							};
							let size = widget_table::show_scrolled_at(ui, cx, table, LayoutTarget::DataPanel, table_style, top_left, Some(requests));
							extent = extent.max(top_left + size);
							y = top_left.y + size.y - look.table_margin;
						}
						LayoutGroup::NodeSection(_) => {}
					}
				}
			},
		);

		ui.allocate_exact_size(extent - origin, Sense::hover());
	});
}

fn show_bar_part(ui: &mut Ui, cx: &mut Cx, id: Id, rect: Rect, layout: fn(&mut Stores) -> &mut Layout, target: LayoutTarget, end_aligned: bool) {
	let style = SpanStyle::default();
	let id = id.with(target);
	let mut offset: f32 = take_state(ui, id).unwrap_or_default();
	let mut part = ui.new_child(UiBuilder::new().id_salt(id).max_rect(rect));
	part.shrink_clip_rect(rect);
	cx.with_layout(layout, |cx, layout| {
		let width = widget_layout::natural_row_width(&part, layout, style);
		scrollbar::scroll_sideways(&part, rect, width, &mut offset);
		let x = rect.min.x - offset + if end_aligned { (rect.width() - width).max(0.) } else { 0. };
		widget_layout::show_row_of_natural_width(&mut part, cx, pos2(x, rect.min.y), layout, target, style);
	});
	keep_state(ui, id, offset);
}

fn show_row(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], top_left: Pos2, width: f32, bottom: f32, style: SpanStyle) -> Rect {
	let target = LayoutTarget::DataPanel;
	let items = widget_span::flex_items(ui, widgets, style);
	let placed = flex::place(&items, width);
	let widths = flex::widths(&placed);
	let height = widget_span::row_height(ui, widgets, &widths, target, style);
	let is_text_area = |instance: &WidgetInstance| matches!(&*instance.widget, Widget::TextAreaInput(_));
	if !widgets.iter().any(is_text_area) {
		let rect = Rect::from_min_size(top_left, vec2(width, height));
		widget_span::show_items(ui, cx, widgets, &placed, rect, target, style);
		return rect;
	}

	let padding = themed(ui).text_area_padding;
	let rect = Rect::from_min_size(top_left, vec2(width, height.max(bottom - top_left.y)));
	let mut x = rect.min.x;
	for ((instance, item), width) in widgets.iter().zip(&items).zip(widths) {
		x += item.margin_left;
		let slot = Rect::from_min_size(pos2(x, rect.min.y), vec2(width, rect.height()));
		if is_text_area(instance) {
			let field = slot.shrink2(vec2(0., padding.topf() - field_input::TEXTAREA_MARGIN));
			widget_span::show_widget(ui, cx, instance, field, target, style);
		} else {
			widget_span::show_in_slot(ui, cx, instance, slot, target, style);
		}
		x += width;
	}
	rect
}
