mod containers;
mod control_bar;
mod pickers;
mod render_status;
mod style;
mod text_input;
mod tool_shelf;
mod viewport;

use crate::components::editor::{self, Cx};
use crate::components::layout::place;
use crate::components::layout::scrollbar::Look;
use crate::components::views::{graph, remote_cursor};
use crate::components::widgets::inputs::ruler_input::{self, Direction};
use crate::theme;
use containers::{bottom_scrollbar_row, document, slot, tool_shelf_and_viewport_area, top_ruler_row, viewport_container, viewport_row};
use control_bar::show_control_bar;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{Id, Ui, UiBuilder};
use pickers::{show_eyedropper_preview, show_gradient_stop_picker};
use render_status::{show_render_status, show_render_status_outline};
use style::DocumentStyle;
use text_input::show_text_input;
use tool_shelf::{show_tool_shelf, tool_shelf_columns};
use viewport::{ruler_cursor_position, send_viewport_bounds, show_scrollbar};

pub(crate) use render_status::render_status_style;
pub(crate) use style::style;

const RULERS: &str = "rulers";
const SWATCHES: &str = "swatches";
const BUTTONS: &str = "buttons";
const CONTROL_BAR: &str = "control-bar";
const AREA: &str = "area";
const ROW: &str = "row";
const TOOL_OPTIONS: &str = "tool-options";
const DOCUMENT_BAR: &str = "document-bar";
const SHELF: &str = "shelf";
const TOOLS: &str = "tools";
const VIEWPORT_CONTAINER: &str = "viewport-container";
const TOP_RULER: &str = "top-ruler";
const INNER: &str = "inner";
const BOTTOM: &str = "bottom";
const HORIZONTAL_RULER: &str = "horizontal-ruler";
const VERTICAL_RULER: &str = "vertical-ruler";
const VIEWPORT: &str = "viewport";
const RIGHT_SCROLLBAR: &str = "right-scrollbar";
const BOTTOM_SCROLLBAR: &str = "bottom-scrollbar";

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let body = ui.max_rect();
	let graph_open = cx.stores.document.graph_view_overlay_open;
	let rulers_visible = cx.stores.document.rulers_visible;
	let style: DocumentStyle = theme::style(ui, &Classes::default().with_class_if(RULERS, rulers_visible), WidgetState::Noninteractive);

	let parts = document(&style).measure(ui, body.size()).paint_at(ui, body);

	show_control_bar(ui, cx, id, &style, slot(&parts, CONTROL_BAR), graph_open);

	let area = slot(&parts, AREA);
	let (shelf_columns, tools_overflow) = if graph_open {
		(1, false)
	} else {
		tool_shelf_columns(&cx.stores.document.tool_shelf_layout, area.height() - style.height_of_elements_below_tools(), style.tool.y)
	};
	let bar = if tools_overflow { Look::SCROLLABLE.thickness(ui) } else { 0. };
	let shelf_width = shelf_columns as f32 * style.tool.x + bar;
	let area = tool_shelf_and_viewport_area(shelf_width).measure(ui, area.size()).paint_at(ui, area);
	show_tool_shelf(ui, cx, id, &style, slot(&area, SHELF), shelf_columns, graph_open);

	let container = slot(&area, VIEWPORT_CONTAINER);
	let container = viewport_container(&style, rulers_visible).measure(ui, container.size()).paint_at(ui, container);
	let top_ruler = rulers_visible.then(|| {
		let row = slot(&container, TOP_RULER);
		top_ruler_row(&style, row.height()).measure(ui, row.size()).paint_at(ui, row)
	});
	let row = slot(&container, INNER);
	let viewport_row = viewport_row(&style, rulers_visible, row.height()).measure(ui, row.size()).paint_at(ui, row);
	let row = slot(&container, BOTTOM);
	let bottom_row = bottom_scrollbar_row(&style).measure(ui, row.size()).paint_at(ui, row);
	let viewport = slot(&viewport_row, VIEWPORT);

	editor::frame(ui.ctx(), |frame| frame.viewport = Some(viewport));
	send_viewport_bounds(ui, cx, id, viewport);

	let cursor = ruler_cursor_position(ui, id, viewport, graph_open);
	if let Some(top_ruler) = top_ruler {
		let rulers = &cx.stores.document.rulers;
		place(ui, slot(&top_ruler, HORIZONTAL_RULER), |ui| ui.add(ruler_input::RulerInput::new(Direction::Horizontal, rulers, cursor)));
		place(ui, slot(&viewport_row, VERTICAL_RULER), |ui| ui.add(ruler_input::RulerInput::new(Direction::Vertical, rulers, cursor)));
	}
	let right = slot(&viewport_row, RIGHT_SCROLLBAR);
	show_scrollbar(ui, cx, id, right.with_min_y(right.min.y + style.right_scrollbar_margin_top), Direction::Vertical);
	show_scrollbar(ui, cx, id, slot(&bottom_row, BOTTOM_SCROLLBAR), Direction::Horizontal);

	show_eyedropper_preview(&ui.new_child(UiBuilder::new().max_rect(viewport)), cx, id, &style);
	show_gradient_stop_picker(&ui.new_child(UiBuilder::new().max_rect(viewport)), cx, id);
	show_text_input(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx, id, &style);
	show_render_status(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx, graph_open);
	show_render_status_outline(ui, cx, viewport);
	graph::show(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx, id);
	remote_cursor::show(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx);
}
