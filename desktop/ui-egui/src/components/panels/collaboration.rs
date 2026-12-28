use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::widget_layout::SpanStyle;
use crate::components::widgets::widget_span::{self, Direction};
use crate::components::widgets::{node_section, widget_table};
use crate::components::window::panel::BODY_PADDING_BOTTOM;
use crate::theme;
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, AtomKind, ContainerAtom, Frame, Id, IdSalt, IntoSizedResult, Margin, Pos2, Rect, ScrollArea, Sense, SizedAtomKind, TextWrapMode, Ui, UiBuilder, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, Widget, WidgetInstance};

const PADDING: Vec2 = vec2(8., 4.);
const TARGET: LayoutTarget = LayoutTarget::CollaborationPanel;

const SPAN: &str = "span";
const INSIDE: &str = "inside";

#[derive(Clone, Debug)]
pub(crate) struct CollaborationStyle {
	pub padding: Margin,
	pub body_padding: Margin,
	pub layout: AtomLayoutStyle,
}

impl WidgetStyle for CollaborationStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> CollaborationStyle {
	CollaborationStyle {
		padding: Margin {
			bottom: BODY_PADDING_BOTTOM as i8,
			..Margin::ZERO
		},
		body_padding: Margin {
			left: PADDING.x as i8,
			right: PADDING.x as i8,
			top: PADDING.y as i8,
			bottom: 0,
		},
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			..Default::default()
		},
	}
}

fn span_column<'a>(layout: &AtomLayoutStyle, width: f32, heights: &[f32]) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(())
		.direction(egui::Direction::TopDown)
		.gap(layout.gap)
		.frame(layout.frame)
		.min_size(layout.min_size)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	for (index, height) in heights.iter().enumerate() {
		container.push_right(Atom::custom(IdSalt::new((SPAN, index)), vec2(width, *height)).atom_align(Align2::LEFT_TOP));
	}
	container
}

fn inside(ui: &Ui, margin: Margin, rect: Rect) -> Rect {
	let mut padded = ContainerAtom::new(())
		.gap(0.)
		.frame(Frame::new().inner_margin(margin))
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend);
	padded.push_right(
		AtomKind::closure(|_, args| IntoSizedResult {
			intrinsic_size: Vec2::ZERO,
			sized: SizedAtomKind::Empty { size: Some(args.available_size) },
		})
		.atom_id(IdSalt::new(INSIDE))
		.atom_shrink(true)
		.atom_align(Align2::LEFT_TOP),
	);
	let custom = padded.measure(ui, rect.size()).paint_at(ui, rect);
	atoms::custom_rect(&custom, IdSalt::new(INSIDE)).unwrap_or(Rect::NOTHING)
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let body = ui.max_rect();
	let look: CollaborationStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	let panel = inside(ui, look.padding, body);
	let mut body_ui = ui.new_child(UiBuilder::new().id_salt("collaboration_panel_body").max_rect(panel));
	body_ui.shrink_clip_rect(panel);
	let scroll_area = |area: ScrollArea| area.auto_shrink(false);
	scrollbar::show_area(&mut body_ui, id.with("body"), Look::SCROLLABLE, [false, true], scroll_area, |ui| {
		ui.spacing_mut().item_spacing = Vec2::ZERO;
		let top = ui.cursor().min;
		let contents = inside(ui, look.body_padding, Rect::from_min_max(top, ui.max_rect().max));
		let mut contents_ui = ui.new_child(UiBuilder::new().id_salt("collaboration_layout").max_rect(contents));
		cx.with_layout(
			|stores| &mut stores.portfolio.collaboration_panel_layout,
			|cx, layout| show_layout(&mut contents_ui, cx, id.with("layout"), &look.layout, layout),
		);
		ui.allocate_exact_size(vec2(ui.available_width(), contents_ui.min_rect().max.y - top.y), Sense::hover());
	});
}

fn show_layout(ui: &mut Ui, cx: &mut Cx, id: Id, look: &AtomLayoutStyle, layout: &Layout) {
	let style = SpanStyle::default();
	let origin = ui.cursor().min;
	let width = ui.available_width();
	let mut measured: Vec<f32> = take_state(ui, id).unwrap_or_default();
	measured.resize(layout.0.len(), 0.);

	let spans: Vec<Span> = layout.0.iter().zip(&measured).map(|(group, measured)| Span::of(ui, group, width, *measured, style)).collect();
	let heights = flex_heights(&spans, ui.max_rect().height());
	let rects = span_rects(ui, look, origin, width, &heights);

	let mut bottom = origin.y;
	let mut previous = None;
	for (index, (group, rect)) in layout.0.iter().zip(rects).enumerate() {
		let mut span_ui = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(rect.min, vec2(width, f32::INFINITY))));
		match group {
			LayoutGroup::Row(row) => {
				span_ui.shrink_clip_rect(rect);
				let items = widget_span::flex_items(&span_ui, &row.widgets, style);
				widget_span::show_items(&mut span_ui, cx, &row.widgets, &flex::place(&items, width), rect, TARGET, style);
			}
			LayoutGroup::Column(column) => widget_span::show(&mut span_ui, cx, &column.widgets, Direction::Column, TARGET, style),
			LayoutGroup::Table(table) => {
				widget_table::show(&mut span_ui, cx, table, TARGET);
				measured[index] = span_ui.min_rect().height();
			}
			LayoutGroup::NodeSection(section) => {
				node_section::show(&mut span_ui, cx, section, TARGET, previous);
				measured[index] = span_ui.min_rect().height();
			}
		}
		previous = Some(group);
		bottom = rect.max.y;
	}
	ui.allocate_exact_size(vec2(width, bottom - origin.y), Sense::hover());
	keep_state(ui, id, measured);
}

fn span_rects(ui: &Ui, look: &AtomLayoutStyle, origin: Pos2, width: f32, heights: &[f32]) -> Vec<Rect> {
	let column = span_column(look, width, heights);
	let size = atoms::natural_size(ui, column.clone());
	let custom = column.measure(ui, size).paint_at(ui, Rect::from_min_size(origin, size));
	(0..heights.len())
		.map(|index| atoms::custom_rect(&custom, IdSalt::new((SPAN, index))).unwrap_or(Rect::NOTHING))
		.collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
	natural: f32,
	min: Option<f32>,
}

impl Span {
	fn of(ui: &Ui, group: &LayoutGroup, width: f32, measured: f32, style: SpanStyle) -> Self {
		match group {
			LayoutGroup::Row(row) => {
				let items = widget_span::flex_items(ui, &row.widgets, style);
				let widths = flex::resolve(&items, width);
				let natural = widget_span::row_height(ui, &row.widgets, &widths, TARGET, style);
				Self {
					natural,
					min: has_multiline_label(&row.widgets).then_some(style.row_height),
				}
			}
			LayoutGroup::Column(column) => {
				let widgets = &column.widgets;
				let gaps: f32 = widgets.windows(2).map(|pair| widget_span::text_button_margin(&pair[0].widget, &pair[1].widget)).sum();
				let natural = gaps + widgets.iter().map(|instance| widget_span::widget_height(ui, instance, TARGET, width, style)).sum::<f32>();
				Self {
					natural,
					min: has_multiline_label(widgets).then_some(natural),
				}
			}
			LayoutGroup::Table(_) | LayoutGroup::NodeSection(_) => Self { natural: measured, min: None },
		}
	}
}

fn has_multiline_label(widgets: &[WidgetInstance]) -> bool {
	widgets.iter().any(|instance| matches!(&*instance.widget, Widget::TextLabel(label) if label.multiline))
}

fn flex_heights(spans: &[Span], container: f32) -> Vec<f32> {
	let fixed: f32 = spans.iter().filter(|span| span.min.is_none()).map(|span| span.natural).sum();
	let mut frozen = vec![false; spans.len()];
	loop {
		let frozen_total: f32 = spans.iter().zip(&frozen).filter(|(span, frozen)| span.min.is_some() && **frozen).filter_map(|(span, _)| span.min).sum();
		let flexible = spans.iter().zip(&frozen).filter(|(span, frozen)| span.min.is_some() && !**frozen).count();
		let share = (container - fixed - frozen_total) / flexible.max(1) as f32;
		let mut changed = false;
		for (span, frozen) in spans.iter().zip(&mut frozen) {
			if let Some(min) = span.min
				&& !*frozen
				&& min > share
			{
				*frozen = true;
				changed = true;
			}
		}
		if !changed {
			return spans
				.iter()
				.zip(&frozen)
				.map(|(span, frozen)| match span.min {
					None => span.natural,
					Some(min) if *frozen => min,
					Some(_) => share,
				})
				.collect();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	const ROW: Span = Span { natural: 32., min: None };

	fn note(natural: f32, min: f32) -> Span {
		Span { natural, min: Some(min) }
	}

	#[test]
	fn spans_with_a_multiline_label_share_out_the_room_the_others_leave() {
		assert_eq!(flex_heights(&[ROW, note(40., 32.), ROW, note(60., 60.)], 400.), vec![32., 168., 32., 168.]);
	}

	#[test]
	fn a_span_short_of_room_keeps_its_minimum_and_the_others_share_the_rest() {
		assert_eq!(flex_heights(&[ROW, note(40., 32.), note(120., 120.)], 200.), vec![32., 48., 120.]);
		assert_eq!(flex_heights(&[ROW, note(40., 32.)], 40.), vec![32., 32.]);
	}

	#[test]
	fn without_a_multiline_label_every_span_keeps_its_own_height() {
		assert_eq!(flex_heights(&[ROW, ROW], 400.), vec![32., 32.]);
	}
}
