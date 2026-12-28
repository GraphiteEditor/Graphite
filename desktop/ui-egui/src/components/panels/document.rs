mod containers;
mod control_bar;
mod loading_overlay;
mod pickers;
mod render_status;
mod style;
mod text_input;
mod text_outlines;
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
use egui::{Id, Ui, UiBuilder, vec2};
use loading_overlay::show_loading_overlay;
use pickers::{show_eyedropper_preview, show_gradient_stop_picker};
use render_status::show_render_status;
use style::DocumentStyle;
use text_input::show_text_input;
use tool_shelf::{show_tool_shelf, tool_shelf_columns};
use viewport::{ruler_cursor_position, send_viewport_bounds, show_ruler_corner, show_scrollbar};

pub(crate) use loading_overlay::loading_overlay_style;
pub(crate) use render_status::render_status_style;
pub(crate) use style::style;

const RULERS: &str = "rulers";
const ORIGIN_MOVED: &str = "origin-moved";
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
const RULER_CORNER: &str = "ruler-corner";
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
	let origin_moved = cx.stores.document.rulers.rulers.iter().any(|ruler| ruler.origin_moved);
	let classes = Classes::default().with_class_if(RULERS, rulers_visible).with_class_if(ORIGIN_MOVED, origin_moved);
	let style: DocumentStyle = theme::style(ui, &classes, WidgetState::Noninteractive);

	let parts = document(&style).measure(ui, body.size()).paint_at(ui, body);

	show_control_bar(ui, cx, id, &style, slot(&parts, CONTROL_BAR), graph_open);

	let area = slot(&parts, AREA);
	let shelf_layout = if graph_open {
		&cx.stores.document.node_shelf_layout
	} else {
		&cx.stores.document.tool_shelf_layout
	};
	let (shelf_columns, tools_overflow) = tool_shelf_columns(shelf_layout, area.height() - style.height_of_elements_below_tools(), style.tool.y);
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
	send_viewport_bounds(ui, cx, id, viewport, viewport.min - slot(&parts, AREA).min - vec2(style.tool.x, 0.));

	let cursor = ruler_cursor_position(ui, id, viewport, graph_open);
	if let Some(top_ruler) = top_ruler {
		show_ruler_corner(ui, cx, id, slot(&top_ruler, RULER_CORNER));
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
	show_loading_overlay(ui, cx, id, viewport);
	show_render_status(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx, graph_open);
	graph::show(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx, id);
	remote_cursor::show(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), cx);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::widgets::widget_span;
	use crate::stores::Stores;
	use crate::stores::dropdown_menus;
	use crate::stores::tooltip::TooltipContent;
	use crate::theme::{COLOR_8_UPPERGRAY, COLOR_WARNING_YELLOW};
	use egui::epaint::ClippedShape;
	use egui::{Context, Event, Modifiers, PointerButton, Pos2, Rect, Shape, Vec2, pos2, vec2};
	use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
	use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, WidgetInstance};
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{IconButton, RibbonButton};
	use graphite_editor::messages::portfolio::document::rulers::RulerPart;
	use graphite_editor::messages::prelude::Message;
	use graphite_wasm_wrapper::EditorCommand;

	const PANEL_BODY: Rect = Rect::from_min_max(pos2(0., 0.), pos2(1000., 700.));

	struct Panel {
		ctx: Context,
		stores: Stores,
		commands: Vec<Message>,
	}

	impl Panel {
		fn new(stores: Stores) -> Self {
			let ctx = Context::default();
			ctx.set_fonts(theme::font_definitions());
			theme::register(&ctx);
			let mut panel = Self { ctx, stores, commands: Vec::new() };
			panel.pass(Vec::new());
			panel.commands.clear();
			panel
		}

		fn pass(&mut self, events: Vec<Event>) -> Vec<ClippedShape> {
			let mut shapes = Vec::new();
			for events in [events, Vec::new()] {
				let input = egui::RawInput { events, ..Default::default() };
				let mut output = self.ctx.run_ui(input, |ui| {
					let mut cx = Cx {
						stores: &mut self.stores,
						commands: &mut self.commands,
					};
					show(&mut ui.new_child(UiBuilder::new().max_rect(PANEL_BODY)), &mut cx, Id::unique("document"));
				});
				output.textures_delta.clear();
				shapes = output.shapes;
			}
			shapes
		}

		fn point_at(&mut self, position: Pos2) {
			self.pass(vec![Event::PointerMoved(position)]);
		}

		fn ruler(&self, part: RulerPart) -> Option<Rect> {
			editor::frame(&self.ctx, |frame| frame.rulers.iter().find(|(_, ruler)| *ruler == part).map(|(rect, _)| *rect))
		}

		fn corner(&self) -> Rect {
			let viewport = editor::frame(&self.ctx, |frame| frame.viewport).expect("the panel lays out a viewport");
			Rect::from_min_max(viewport.min - Vec2::splat(17.), viewport.min)
		}

		fn viewport_updates(&mut self, inset_x: f64, inset_y: f64) -> usize {
			self.pass(Vec::new());
			let viewport = editor::frame(&self.ctx, |frame| frame.viewport).expect("the panel lays out a viewport");
			let update = Message::from(EditorCommand::UpdateViewport {
				x: f64::from(viewport.min.x),
				y: f64::from(viewport.min.y),
				width: f64::from(viewport.width()),
				height: f64::from(viewport.height()),
				scale: 1.,
				inset_x,
				inset_y,
			});
			self.commands.drain(..).filter(|command| *command == update).count()
		}

		fn tooltip(&self) -> Option<TooltipContent> {
			editor::frame(&self.ctx, |frame| frame.tooltip.clone())
		}
	}

	fn left_button(position: Pos2, pressed: bool) -> Event {
		Event::PointerButton {
			pos: position,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		}
	}

	fn over_the_graph() -> Stores {
		let mut stores = Stores::default();
		stores.document.graph_view_overlay_open = true;
		stores
	}

	fn tools(count: usize) -> Layout {
		Layout(vec![LayoutGroup::row((0..count).map(|_| IconButton::new("Tool", 32).widget_instance()).collect())])
	}

	#[test]
	fn the_corner_is_as_wide_as_the_left_ruler_so_the_top_ruler_starts_where_the_viewport_does() {
		let panel = Panel::new(Stores::default());
		let [corner, top, left] = [RulerPart::Corner, RulerPart::Top, RulerPart::Left].map(|part| panel.ruler(part).expect("the ruler can be pressed"));
		assert_eq!(corner, panel.corner());
		assert_eq!(corner.width(), left.width());
		assert_eq!(top.min, corner.right_top());
		assert_eq!(left.min, corner.left_bottom());
	}

	#[test]
	fn the_corner_fills_warning_yellow_within_the_borders_while_the_origin_of_either_ruler_is_moved() {
		let filled = |moved: Option<usize>| {
			let mut stores = Stores::default();
			if let Some(ruler) = moved {
				stores.document.rulers.rulers[ruler].origin_moved = true;
			}
			let mut panel = Panel::new(stores);
			let corner = panel.ruler(RulerPart::Corner).expect("the corner can be pressed");
			let fills: Vec<_> = panel
				.pass(Vec::new())
				.iter()
				.filter_map(|shape| match &shape.shape {
					Shape::Rect(rect) if rect.fill == COLOR_WARNING_YELLOW => Some(rect.rect.translate(-corner.min.to_vec2())),
					_ => None,
				})
				.collect();
			fills
		};
		let square = Rect::from_min_size(Pos2::ZERO, Vec2::splat(16.));
		assert_eq!(filled(None), []);
		assert_eq!(filled(Some(0)), [square]);
		assert_eq!(filled(Some(1)), [square]);
	}

	#[test]
	fn the_editor_is_told_when_the_pointer_enters_and_leaves_the_corner_even_over_the_node_graph() {
		for stores in [Stores::default(), over_the_graph()] {
			let mut panel = Panel::new(stores);
			let corner = panel.corner();
			let hovers = |panel: &mut Panel| -> Vec<Message> {
				let hover = |hovered| Message::from(EditorCommand::HoverRulerCorner { hovered });
				panel.commands.drain(..).filter(|command| [hover(true), hover(false)].contains(command)).collect()
			};
			panel.point_at(corner.center());
			assert_eq!(hovers(&mut panel), [EditorCommand::HoverRulerCorner { hovered: true }.into()]);
			panel.point_at(corner.center() + vec2(1., 1.));
			assert_eq!(hovers(&mut panel), []);
			panel.point_at(corner.center() + vec2(100., 100.));
			assert_eq!(hovers(&mut panel), [EditorCommand::HoverRulerCorner { hovered: false }.into()]);
		}
	}

	#[test]
	fn the_corner_is_not_hovered_on_the_pixel_where_the_top_ruler_begins() {
		let mut panel = Panel::new(Stores::default());
		let corner = panel.corner();
		panel.point_at(pos2(corner.max.x, corner.center().y));
		assert!(!panel.commands.contains(&EditorCommand::HoverRulerCorner { hovered: true }.into()));
	}

	#[test]
	fn the_corner_tells_how_to_offset_the_ruler_origin_and_shows_the_click_shortcut() {
		let shortcut = Some(ActionShortcut::Keys(Default::default()));
		let tooltip = |mut stores: Stores| {
			stores.tooltip.click_shortcut = shortcut.clone();
			let mut panel = Panel::new(stores);
			let corner = panel.corner();
			panel.point_at(corner.center());
			panel.tooltip()
		};
		let shown = tooltip(Stores::default()).expect("the corner has a tooltip");
		assert_eq!(shown.label, "Ruler Origin Offset");
		assert_eq!(
			shown.description,
			"Drag from here to offset the zero coordinate of the rulers from the document's origin. To reset it, perform the shortcut shown."
		);
		assert_eq!(shown.shortcut, shortcut);
	}

	#[test]
	fn the_cursor_indicator_is_not_shown_while_a_press_begun_on_a_ruler_is_held() {
		let mut panel = Panel::new(Stores::default());
		let in_the_viewport = panel.corner().max + vec2(100., 100.);
		let on_the_top_ruler = panel.ruler(RulerPart::Top).expect("the ruler can be pressed").min + vec2(100., 8.);
		let indicators = |panel: &mut Panel, events: Vec<Event>| {
			let drawn = |shape: &&ClippedShape| matches!(&shape.shape, Shape::LineSegment { stroke, .. } if stroke.color == COLOR_8_UPPERGRAY);
			panel.pass(events).iter().filter(drawn).count()
		};
		assert_eq!(indicators(&mut panel, vec![Event::PointerMoved(in_the_viewport)]), 2, "one on each ruler");
		let dragged_off_the_ruler = vec![Event::PointerMoved(on_the_top_ruler), left_button(on_the_top_ruler, true), Event::PointerMoved(in_the_viewport)];
		assert_eq!(indicators(&mut panel, dragged_off_the_ruler), 0);
		let moved_after_the_release = vec![left_button(in_the_viewport, false), Event::PointerMoved(in_the_viewport + vec2(1., 0.))];
		assert_eq!(indicators(&mut panel, moved_after_the_release), 2);
	}

	#[test]
	fn the_cursor_indicator_stays_while_a_press_begun_on_the_canvas_is_dragged_outside_it() {
		let mut panel = Panel::new(Stores::default());
		let in_the_viewport = panel.corner().max + vec2(100., 100.);
		let on_the_left_ruler = pos2(panel.corner().center().x, in_the_viewport.y);
		let indicators = |panel: &mut Panel, events: Vec<Event>| {
			let drawn = |shape: &&ClippedShape| matches!(&shape.shape, Shape::LineSegment { stroke, .. } if stroke.color == COLOR_8_UPPERGRAY);
			panel.pass(events).iter().filter(drawn).count()
		};
		let dragged_off_the_canvas = vec![Event::PointerMoved(in_the_viewport), left_button(in_the_viewport, true), Event::PointerMoved(on_the_left_ruler)];
		assert_eq!(indicators(&mut panel, dragged_off_the_canvas), 2);

		let right_button = |pressed: bool| Event::PointerButton {
			pos: on_the_left_ruler,
			button: PointerButton::Secondary,
			pressed,
			modifiers: Modifiers::NONE,
		};
		assert_eq!(indicators(&mut panel, vec![right_button(true), right_button(false)]), 2, "another button clicked meanwhile");
		let moved_along_the_ruler = vec![Event::PointerMoved(on_the_left_ruler + vec2(0., 1.))];
		assert_eq!(indicators(&mut panel, moved_along_the_ruler), 2);
		assert_eq!(indicators(&mut panel, vec![left_button(on_the_left_ruler, false)]), 0, "released off the canvas");
	}

	#[test]
	fn a_press_begun_beside_the_corner_does_not_hover_it_while_dragged_over_it() {
		let mut panel = Panel::new(Stores::default());
		let corner = panel.corner();
		let in_the_viewport = corner.max + vec2(100., 100.);
		let hovers = |panel: &mut Panel| -> Vec<Message> {
			let hover = |hovered| Message::from(EditorCommand::HoverRulerCorner { hovered });
			panel.commands.drain(..).filter(|command| [hover(true), hover(false)].contains(command)).collect()
		};
		panel.pass(vec![Event::PointerMoved(in_the_viewport), left_button(in_the_viewport, true), Event::PointerMoved(corner.center())]);
		assert_eq!(hovers(&mut panel), []);
		panel.pass(vec![left_button(corner.center(), false)]);
		assert_eq!(hovers(&mut panel), [EditorCommand::HoverRulerCorner { hovered: true }.into()]);
		panel.pass(vec![left_button(corner.center(), true), Event::PointerMoved(corner.center() + vec2(1., 1.))]);
		assert_eq!(hovers(&mut panel), [], "a press begun on the corner");
	}

	#[test]
	fn over_the_node_graph_the_node_shelf_takes_the_place_and_the_columns_of_the_tools() {
		let buttons: Vec<WidgetInstance> = (0..20).map(|_| RibbonButton::new("NodeCategoryVector24px", "Vector".to_string()).widget_instance()).collect();
		let mut stores = over_the_graph();
		stores.document.tool_shelf_layout = tools(1);
		stores.document.node_shelf_layout = Layout(vec![LayoutGroup::row(buttons.clone())]);
		let panel = Panel::new(stores);
		let button = |index: usize| {
			let id = widget_span::widget_id(LayoutTarget::NodeShelf, &buttons[index]);
			editor::frame(&panel.ctx, |frame| dropdown_menus::rect_of(&frame.spawners, id)).expect("the button is shown")
		};
		let tool = Vec2::splat(32.);
		assert_eq!(button(0), Rect::from_min_size(pos2(0., 32.), tool));
		assert_eq!(button(1), Rect::from_min_size(pos2(32., 32.), tool), "twenty need a second column");
	}

	#[test]
	fn a_document_opened_after_none_was_shown_sends_the_viewport_again() {
		let mut panel = Panel::new(Stores::default());
		assert_eq!(panel.viewport_updates(17., 17.), 0, "unchanged while the document stays open");

		panel.ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
		assert_eq!(panel.viewport_updates(17., 17.), 1);
	}

	#[test]
	fn the_viewport_inset_counts_the_rulers_and_the_shelf_columns_past_the_first() {
		let mut panel = Panel::new(Stores::default());
		panel.stores.document.rulers_visible = false;
		assert_eq!(panel.viewport_updates(0., 0.), 1);
		panel.stores.document.rulers_visible = true;
		assert_eq!(panel.viewport_updates(17., 17.), 1);
		panel.stores.document.tool_shelf_layout = tools(20);
		assert_eq!(panel.viewport_updates(49., 17.), 1, "twenty tools need a second column");
	}
}
