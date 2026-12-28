use super::containers::{slot, tool_shelf};
use super::style::DocumentStyle;
use super::{BUTTONS, SWATCHES, TOOLS};
use crate::components::editor::Cx;
use crate::components::layout::place;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::labels::separator;
use crate::components::widgets::widget_layout::SpanStyle;
use crate::components::widgets::widget_span;
use crate::utility_functions::context_menu_areas;
use egui::{Id, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use graphite_editor::messages::context_menu::ContextMenuArea;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, Widget};
use graphite_wasm_wrapper::EditorCommand;

pub(super) fn tool_shelf_columns(layout: &Layout, available: f32, tool_height: f32) -> (usize, bool) {
	let Some(LayoutGroup::Row(row)) = layout.0.first() else {
		return (1, false);
	};

	let groups = row.widgets.split(|instance| matches!(&*instance.widget, Widget::Separator(_)));
	let separators: f32 = row
		.widgets
		.iter()
		.filter_map(|instance| match &*instance.widget {
			Widget::Separator(line) => Some(separator::extent(line)),
			_ => None,
		})
		.sum();

	let needed_for = |columns: usize| {
		let rows: usize = groups.clone().map(|tools| tools.len().div_ceil(columns)).sum();
		rows as f32 * tool_height + separators
	};
	let columns = (1..3).find(|&columns| needed_for(columns) < available).unwrap_or(3);
	(columns, needed_for(columns) > available)
}

pub(super) fn show_tool_shelf(ui: &mut Ui, cx: &mut Cx, id: Id, style: &DocumentStyle, shelf: Rect, columns: usize, graph_open: bool) {
	let custom = tool_shelf(style, shelf.width()).measure(ui, shelf.size()).paint_at(ui, shelf);
	let (swatches, buttons) = (slot(&custom, SWATCHES), slot(&custom, BUTTONS));

	let tools = slot(&custom, TOOLS);
	let mut tools_ui = ui.new_child(UiBuilder::new().id_salt("tools").max_rect(tools));
	tools_ui.shrink_clip_rect(tools);
	let scroll_area = |area: ScrollArea| area.auto_shrink(false);
	scrollbar::show_area(&mut tools_ui, id.with("tools"), Look::SCROLLABLE, [false, true], scroll_area, |ui| {
		let origin = ui.cursor().min;
		let width = columns as f32 * style.tool.x;
		let target = if graph_open { LayoutTarget::NodeShelf } else { LayoutTarget::ToolShelf };
		cx.with_layout(
			|stores| {
				if graph_open {
					&mut stores.document.node_shelf_layout
				} else {
					&mut stores.document.tool_shelf_layout
				}
			},
			|cx, layout| {
				let Some(LayoutGroup::Row(row)) = layout.0.first() else { return };

				let mut x = origin.x;
				let mut y = origin.y;
				let mut column = 0;
				for instance in &row.widgets {
					if let Widget::Separator(line) = &*instance.widget {
						if column > 0 {
							y += style.tool.y;
						}
						let height = separator::extent(line);
						place(ui, Rect::from_min_size(pos2(origin.x, y), vec2(width, height)), |ui| ui.add(separator::Separator::new(line)));
						y += height;
						x = origin.x;
						column = 0;
						continue;
					}
					let rect = Rect::from_min_size(pos2(x, y), style.tool);
					if let Widget::IconButton(button) = &*instance.widget {
						let id = id.with(("tool-shelf", instance.widget_id.0));
						let response = place(ui, rect, |ui| ui.add(crate::components::widgets::buttons::icon_button::IconButton::new(id, button)));
						if response.clicked() {
							widget_span::WidgetRef::new(target, instance).commit_and_update(cx, serde_json::Value::Null, true);
						}
					} else {
						widget_span::show_widget(ui, cx, instance, rect, target, SpanStyle::DEFAULT);
					}
					column += 1;
					x += style.tool.x;
					if column >= columns {
						column = 0;
						x = origin.x;
						y += style.tool.y;
					}
				}
				if column > 0 {
					y += style.tool.y;
				}
				ui.allocate_exact_size(vec2(width, y - origin.y), Sense::hover());
			},
		);
	});

	cx.with_layout(
		|stores| &mut stores.document.working_colors_layout,
		|cx, layout| {
			for ((group, span), rect) in layout.0.iter().zip(style.working_colors).zip([swatches, buttons]) {
				let LayoutGroup::Row(row) = group else { continue };
				widget_span::show_row_in(ui, cx, &row.widgets, rect, LayoutTarget::WorkingColors, span);
			}
		},
	);
	if context_menu_areas::pressed_in(ui, swatches.union(buttons)) {
		cx.send(EditorCommand::OpenContextMenu { area: ContextMenuArea::WorkingColors });
	}
}

#[cfg(test)]
mod tests {
	use super::super::style::TOOL_SIZE;
	use super::*;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton;
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::{Separator, SeparatorDirection, SeparatorStyle};

	#[test]
	fn tool_shelf_takes_another_column_once_the_room_is_no_more_than_needed() {
		let separator = Separator::new(SeparatorStyle::Section).direction(SeparatorDirection::Vertical).widget_instance();
		let tool = || IconButton::new("Tool", 32).widget_instance();
		let layout = Layout(vec![LayoutGroup::row((0..6).map(|_| tool()).chain([separator]).chain((0..4).map(|_| tool())).collect())]);
		let columns = |room: f32| tool_shelf_columns(&layout, room, TOOL_SIZE);
		assert_eq!(columns(346.), (1, false));
		assert_eq!(columns(345.), (2, false));
		assert_eq!(columns(185.), (3, false));
		assert_eq!(columns(153.), (3, false));
		assert_eq!(columns(152.), (3, true));
	}
}
