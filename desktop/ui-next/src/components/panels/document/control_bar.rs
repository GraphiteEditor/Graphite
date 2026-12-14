use super::containers::{control_bar, control_bar_row, slot};
use super::style::DocumentStyle;
use super::{DOCUMENT_BAR, ROW, TOOL_OPTIONS};
use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::scrollbar;
use crate::components::widgets::widget_layout::{self, SpanClass, SpanStyle};
use egui::{Id, Rect, Ui, UiBuilder, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget};

pub(super) fn show_control_bar(ui: &mut Ui, cx: &mut Cx, id: Id, style: &DocumentStyle, control_bar: Rect, graph_open: bool) {
	let span = SpanStyle {
		class: SpanClass::ControlBar,
		..SpanStyle::default()
	};
	let natural_width = |layout: &Layout| widget_layout::natural_row_width(ui, layout, span);
	let (natural, tool_options_width, document_bar_width) = if graph_open {
		(natural_width(&cx.stores.document.node_graph_control_bar_layout), 0., 0.)
	} else {
		let document_bar_width = natural_width(&cx.stores.document.document_bar_layout);
		let tool_options_width = natural_width(&cx.stores.document.tool_options_layout);
		let natural = atoms::natural_size(ui, control_bar_row(style, tool_options_width, document_bar_width, 0.)).x;
		(natural, tool_options_width, document_bar_width)
	};

	let id = id.with("control-bar");
	let mut offset: f32 = take_state(ui, id).unwrap_or_default();
	scrollbar::scroll_sideways(ui, control_bar, natural + style.control_bar.total_margin().sum().x, &mut offset);
	keep_state(ui, id, offset);
	let inner = slot(&self::control_bar(style).measure(ui, control_bar.size()).paint_at(ui, control_bar), ROW);
	let row = Rect::from_min_size(pos2(inner.min.x - offset, inner.min.y), vec2(natural.max(inner.width()), inner.height()));

	let mut bar = ui.new_child(UiBuilder::new().id_salt(id).max_rect(control_bar));
	bar.shrink_clip_rect(control_bar);
	if graph_open {
		cx.with_layout(
			|stores| &mut stores.document.node_graph_control_bar_layout,
			|cx, layout| widget_layout::show_rows_spaced_between(&mut bar, cx, row, layout, LayoutTarget::NodeGraphControlBar, span),
		);
	} else {
		let parts = control_bar_row(style, tool_options_width, document_bar_width, row.height())
			.measure(&bar, row.size())
			.paint_at(&bar, row);
		cx.with_layout(
			|stores| &mut stores.document.tool_options_layout,
			|cx, layout| widget_layout::show_row_of_natural_width(&mut bar, cx, slot(&parts, TOOL_OPTIONS).min, layout, LayoutTarget::ToolOptions, span),
		);
		cx.with_layout(
			|stores| &mut stores.document.document_bar_layout,
			|cx, layout| widget_layout::show_row_of_natural_width(&mut bar, cx, slot(&parts, DOCUMENT_BAR).min, layout, LayoutTarget::DocumentBar, span),
		);
	}
}
