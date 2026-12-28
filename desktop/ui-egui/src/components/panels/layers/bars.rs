use super::LayersState;
use super::drag::{DragKind, accepts};
use super::layout::ListFrame;
use super::paint::fill;
use super::style::{DISABLED, DROPPABLE, LayersButtonStyle, LayersStyle, hover_state};
use super::target::contains;
use crate::components::editor::Cx;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::scrollbar;
use crate::components::widgets::labels::icon_label;
use crate::components::widgets::widget_layout::{self, SpanStyle};
use crate::components::widgets::widget_span;
use crate::theme;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{Align2, Atom, AtomExt, ContainerAtom, IdSalt, Pos2, Rect, TextWrapMode, Ui, UiBuilder, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, Widget, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::DragDropKinds;

fn slots_side_by_side(ui: &Ui, rect: Rect, align2: Align2, gap: f32, widths: &[f32], height: f32) -> Vec<Rect> {
	let mut strip = ContainerAtom::new(()).gap(gap).align2(align2).wrap_mode(TextWrapMode::Extend);
	for (index, width) in widths.iter().enumerate() {
		strip.push_right(Atom::custom(IdSalt::new(index), vec2(*width, height)).atom_align(Align2::LEFT_TOP));
	}
	strip.measure(ui, rect.size()).paint_at(ui, rect).into_iter().map(|(_, slot)| slot).collect()
}

#[derive(Clone, Copy)]
pub(super) struct Droppable {
	pub(super) layout_target: LayoutTarget,
	pub(super) widget_id: u64,
	pub(super) rect: Rect,
	pub(super) kinds: DragDropKinds,
}

pub(super) struct BottomBarLayout {
	pub(super) rect: Rect,
	left: Vec<Rect>,
	right: Vec<Rect>,
	pub(super) droppable: Vec<Droppable>,
}

pub(super) fn lay_out_bottom_bar(ui: &Ui, cx: &mut Cx, state: &mut LayersState, style: &LayersStyle, bottom_bar: Rect) -> BottomBarLayout {
	let widths = |layout: &Layout| -> Vec<f32> {
		widget_layout::spans(layout)
			.flatten()
			.map(|instance| widget_span::natural_width(ui, std::slice::from_ref(instance), style.bottom_bar_span()))
			.collect()
	};
	let left_widths = widths(&cx.stores.portfolio.layers_panel_bottom_bar_left_layout);
	let right_widths = widths(&cx.stores.portfolio.layers_panel_bottom_bar_right_layout);

	let bar = Rect::from_min_max(
		pos2(bottom_bar.min.x + style.bar_margin, bottom_bar.max.y - style.bottom_bar_height),
		pos2(bottom_bar.max.x - style.bar_margin, bottom_bar.max.y),
	);
	let (left_width, right_width): (f32, f32) = (left_widths.iter().sum(), right_widths.iter().sum());

	let rect = Rect::from_min_max(pos2(bar.min.x, bottom_bar.min.y + style.bar_border.width), bar.max);
	scrollbar::scroll_sideways(ui, rect, left_width + right_width, &mut state.bottom_bar_scroll);
	let strip = Rect::from_min_max(bar.min, pos2(bar.max.x.max(bar.min.x + left_width + right_width), bar.max.y)).translate(vec2(-state.bottom_bar_scroll, 0.));
	let left = slots_side_by_side(ui, strip, Align2::LEFT_TOP, style.bar_gap, &left_widths, style.bottom_bar_height);
	let right = slots_side_by_side(ui, strip, Align2::RIGHT_TOP, style.bar_gap, &right_widths, style.bottom_bar_height);

	let mut droppable = Vec::new();
	let portfolio = &cx.stores.portfolio;
	for (layout, layout_target, rects) in [
		(&portfolio.layers_panel_bottom_bar_left_layout, LayoutTarget::LayersPanelBottomLeftBar, &left),
		(&portfolio.layers_panel_bottom_bar_right_layout, LayoutTarget::LayersPanelBottomRightBar, &right),
	] {
		for (instance, rect) in widget_layout::spans(layout).flatten().zip(rects) {
			if let Widget::IconButton(button) = &*instance.widget
				&& button.drag_drop_kinds != DragDropKinds::None
			{
				droppable.push(Droppable {
					layout_target,
					widget_id: instance.widget_id.0,
					rect: *rect,
					kinds: button.drag_drop_kinds,
				});
			}
		}
	}

	BottomBarLayout { rect, left, right, droppable }
}

fn control_bar_flex_item(ui: &Ui, style: &LayersStyle, instance: &WidgetInstance) -> FlexItem {
	let mut item = widget_span::flex_item(ui, instance);
	if let Widget::DropdownInput(_) | Widget::NumberInput(_) = &*instance.widget {
		item.min = item.min.max(style.control_bar_input_min_width);
	}
	if let Widget::DropdownInput(_) = &*instance.widget {
		item.shrink = style.control_bar_dropdown_shrink;
	}
	item
}

pub(super) fn show_control_bar(ui: &mut Ui, cx: &mut Cx, state: &mut LayersState, style: &LayersStyle, control_bar: Rect) {
	let bar = Rect::from_min_size(
		pos2(control_bar.min.x + style.bar_margin, control_bar.min.y),
		vec2(control_bar.width() - 2. * style.bar_margin, style.control_bar_height),
	);
	let border = Rect::from_min_size(bar.left_bottom(), vec2(bar.width(), style.bar_border.width));
	fill(ui, border, 0., style.bar_border.color);

	let mut bar_ui = ui.new_child(UiBuilder::new().id_salt("layers-control-bar").max_rect(bar));
	bar_ui.shrink_clip_rect(bar);
	let scroll = &mut state.control_bar_scroll;
	cx.with_layout(
		|stores| &mut stores.portfolio.layers_panel_control_bar_left_layout,
		|cx, layout| {
			let span = SpanStyle::default();
			let items: Vec<FlexItem> = widget_layout::spans(layout).flatten().map(|instance| control_bar_flex_item(&bar_ui, style, instance)).collect();
			let widths = flex::resolve(&items, bar.width());

			let total: f32 = widths.iter().sum();
			scrollbar::scroll_sideways(ui, control_bar.shrink2(vec2(style.bar_margin, 0.)), total, scroll);
			let strip = Rect::from_min_size(pos2(bar.min.x - *scroll, bar.min.y), vec2(bar.width().max(total), span.row_height));
			let rects = slots_side_by_side(&bar_ui, strip, Align2::LEFT_TOP, style.bar_gap, &widths, span.row_height);
			for (instance, rect) in widget_layout::spans(layout).flatten().zip(rects) {
				widget_span::show_in_slot(&mut bar_ui, cx, instance, rect, LayoutTarget::LayersPanelControlLeftBar, span);
			}
		},
	);
}

pub(super) fn show_bottom_bar(ui: &mut Ui, cx: &mut Cx, state: &LayersState, style: &LayersStyle, frame: &ListFrame, bottom_bar: Rect, pointer: Option<Pos2>) {
	let bar = Rect::from_min_max(pos2(bottom_bar.min.x + style.bar_margin, bottom_bar.min.y), pos2(bottom_bar.max.x - style.bar_margin, bottom_bar.max.y));
	let border = Rect::from_min_size(bar.min, vec2(bar.width(), style.bar_border.width));
	fill(ui, border, 0., style.bar_border.color);

	let drag = if state.internal_drag_state.as_ref().is_some_and(|drag| drag.active) {
		Some(DragKind::Layers)
	} else if state.chain_drag_state.as_ref().is_some_and(|drag| drag.active) {
		Some(DragKind::ChainNodes)
	} else {
		None
	};

	let mut bar_ui = ui.new_child(UiBuilder::new().id_salt("layers-bottom-bar").max_rect(bar));
	bar_ui.shrink_clip_rect(bar);
	let pointer = pointer.filter(|pointer| frame.over_bottom_bar(*pointer) && ui.ctx().layer_id_at(*pointer) == Some(ui.layer_id()));
	let span = style.bottom_bar_span();
	cx.with_layout(
		|stores| &mut stores.portfolio.layers_panel_bottom_bar_left_layout,
		|cx, layout| {
			for (instance, rect) in widget_layout::spans(layout).flatten().zip(&frame.bottom_bar.left) {
				show_bottom_bar_widget(&mut bar_ui, cx, instance, *rect, LayoutTarget::LayersPanelBottomLeftBar, span, drag, pointer);
			}
		},
	);
	cx.with_layout(
		|stores| &mut stores.portfolio.layers_panel_bottom_bar_right_layout,
		|cx, layout| {
			for (instance, rect) in widget_layout::spans(layout).flatten().zip(&frame.bottom_bar.right) {
				show_bottom_bar_widget(&mut bar_ui, cx, instance, *rect, LayoutTarget::LayersPanelBottomRightBar, span, drag, pointer);
			}
		},
	);
}

#[allow(clippy::too_many_arguments)]
fn show_bottom_bar_widget(ui: &mut Ui, cx: &mut Cx, instance: &WidgetInstance, rect: Rect, target: LayoutTarget, span: SpanStyle, drag: Option<DragKind>, pointer: Option<Pos2>) {
	let Some(kind) = drag else {
		widget_span::show_in_slot(ui, cx, instance, rect, target, span);
		return;
	};

	match &*instance.widget {
		Widget::IconButton(button) if accepts(button.drag_drop_kinds, kind) => {
			let hovered = pointer.is_some_and(|pointer| contains(rect, pointer));
			let style = theme::style::<LayersButtonStyle>(ui, &Classes::default().with_class(DROPPABLE), hover_state(hovered));
			if let Some(color) = style.fill {
				fill(ui, rect, style.corner_radius, color);
			}
			icon_label::paint(ui, &button.icon, rect, style.tint, false);
		}
		Widget::IconButton(button) => {
			let style = theme::style::<LayersButtonStyle>(ui, &Classes::default().with_class(DISABLED), WidgetState::Inactive);
			icon_label::paint(ui, &button.icon, rect, style.tint, true);
		}
		Widget::PopoverButton(_) => {
			let mut grayed_out = instance.clone();
			if let Widget::PopoverButton(button) = &mut *grayed_out.widget {
				button.disabled = true;
				button.tooltip_label.clear();
				button.tooltip_description.clear();
				button.tooltip_shortcut = None;
			}
			widget_span::show_in_slot(ui, cx, &grayed_out, rect, target, span);
		}
		_ => widget_span::show_in_slot(ui, cx, instance, rect, target, span),
	}
}
