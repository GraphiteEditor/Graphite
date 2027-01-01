use super::node_section;
use super::widget_span::{self, Direction};
use super::widget_table::{self, TableStyle};
use crate::components::editor::Cx;
use egui::{Pos2, Rect, Ui, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, WidgetInstance};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SpanStyle {
	pub row_height: f32,
	pub widget_height: f32,
	pub class: SpanClass,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum SpanClass {
	#[default]
	Default,
	StatusBarHints,
	StatusBarInfo,
	DialogButtons,
	DialogColumn2,
	Centered,
	Popover,
	ControlBar,
	Ellipsis,
	CornersInTwoRows,
}

impl Default for SpanStyle {
	fn default() -> Self {
		Self::DEFAULT
	}
}

impl SpanStyle {
	pub(crate) const DEFAULT: Self = Self {
		row_height: 32.,
		widget_height: 24.,
		class: SpanClass::Default,
	};

	pub(crate) const fn narrow(self) -> Self {
		Self { row_height: 24., ..self }
	}

	pub(crate) fn margin(self) -> f32 {
		(self.row_height - self.widget_height) / 2.
	}
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, layout: &Layout, target: LayoutTarget, style: SpanStyle) {
	let mut previous = None;
	for group in &layout.0 {
		match group {
			LayoutGroup::Row(row) => widget_span::show(ui, cx, &row.widgets, Direction::Row, target, style),
			LayoutGroup::Column(column) => widget_span::show(ui, cx, &column.widgets, Direction::Column, target, style),
			LayoutGroup::Table(table) => widget_table::show(ui, cx, table, target),
			LayoutGroup::NodeSection(section) => node_section::show(ui, cx, section, target, previous),
		}
		previous = Some(group);
	}
}

pub(crate) fn natural_width(ui: &Ui, layout: &Layout, style: SpanStyle) -> f32 {
	natural_and_least_widths(ui, layout, style).0
}

/// The natural width, and the width if text that wraps took up no room.
pub(crate) fn natural_and_least_widths(ui: &Ui, layout: &Layout, style: SpanStyle) -> (f32, f32) {
	let widest = |a: (f32, f32), b: (f32, f32)| (a.0.max(b.0), a.1.max(b.1));
	let widths = |widgets: &[WidgetInstance]| widget_span::natural_and_least_widths(ui, widgets, style);
	layout
		.0
		.iter()
		.map(|group| match group {
			LayoutGroup::Row(row) => widths(&row.widgets),
			LayoutGroup::Column(column) => column.widgets.iter().map(|widget| widths(std::slice::from_ref(widget))).fold((0., 0.), widest),
			LayoutGroup::Table(table) => {
				let width = widget_table::natural_width(ui, table, TableStyle::of(ui, table));
				(width, width)
			}
			LayoutGroup::NodeSection(_) => (0., 0.),
		})
		.fold((0., 0.), widest)
}

pub(crate) fn natural_row_width(ui: &Ui, layout: &Layout, style: SpanStyle) -> f32 {
	spans(layout).map(|widgets| widget_span::natural_width(ui, widgets, style)).sum()
}

pub(crate) fn spans(layout: &Layout) -> impl Iterator<Item = &[WidgetInstance]> + Clone {
	layout.0.iter().filter_map(|group| match group {
		LayoutGroup::Row(row) => Some(row.widgets.as_slice()),
		LayoutGroup::Column(column) => Some(column.widgets.as_slice()),
		_ => None,
	})
}

pub(crate) fn show_row_of_natural_width(ui: &mut Ui, cx: &mut Cx, position: Pos2, layout: &Layout, target: LayoutTarget, style: SpanStyle) -> f32 {
	let mut x = position.x;
	for widgets in spans(layout) {
		let width = widget_span::natural_width(ui, widgets, style);
		let rect = Rect::from_min_size(pos2(x, position.y), vec2(width, style.row_height));
		widget_span::show_row_in(ui, cx, widgets, rect, target, style);
		x += width;
	}
	x - position.x
}

pub(crate) fn show_rows_spaced_between(ui: &mut Ui, cx: &mut Cx, rect: Rect, layout: &Layout, target: LayoutTarget, style: SpanStyle) {
	let rows: Vec<_> = spans(layout).collect();
	let widths: Vec<f32> = rows.iter().map(|widgets| widget_span::natural_width(ui, widgets, style)).collect();
	let gap = if rows.len() > 1 {
		((rect.width() - widths.iter().sum::<f32>()) / (rows.len() - 1) as f32).max(0.)
	} else {
		0.
	};
	let mut x = rect.min.x;
	for (widgets, width) in rows.into_iter().zip(widths) {
		let row_rect = Rect::from_min_size(pos2(x, rect.min.y), vec2(width, style.row_height));
		widget_span::show_row_in(ui, cx, widgets, row_rect, target, style);
		x += width + gap;
	}
}
