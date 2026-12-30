use crate::components::editor::{Cx, Unmount, keep_mounted, take_state};
use crate::components::layout::scrollbar;
use crate::components::widgets::widget_layout::{self, SpanStyle};
use egui::{Id, ScrollArea, Ui, UiBuilder, vec2};
use graphite_wasm_wrapper::editor_commands::LayoutTarget;

const BOTTOM_BAR_HEIGHT: f32 = 32.;
const BOTTOM_BAR_SEPERATION: f32 = 20.;

#[derive(Clone, Default)]
struct PaletteState {
	bottom_bar_scroll: f32,
}

impl Unmount for PaletteState {
	fn unmount(self, _ui: &Ui, _cx: &mut Cx, _id: Id) {}
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let id = id.with("palette");
	let mut state: PaletteState = take_state(ui, id).unwrap_or_default();

	let body = ui.max_rect();
	let split_y = body.max.y - BOTTOM_BAR_HEIGHT;
	let content_rect = body.with_max_y(split_y);
	let bottom_rect = body.with_min_y(split_y);

	let palette_store = &cx.stores.palette;
	let bottom_left_size = widget_layout::natural_row_width(ui, &palette_store.palette_panel_bottom_left_bar, SpanStyle::default());
	let bottom_right_size = widget_layout::natural_row_width(ui, &palette_store.palette_panel_bottom_right_bar, SpanStyle::default());
	let bottom_seperation = (bottom_rect.size().x - bottom_left_size - bottom_right_size).max(BOTTOM_BAR_SEPERATION);
	let total_bottom_size = bottom_left_size + bottom_right_size + bottom_seperation;

	let scroll_area = |area: ScrollArea| area.auto_shrink(false);
	ui.scope_builder(UiBuilder::new().id_salt("body").max_rect(content_rect), |ui| {
		ui.shrink_clip_rect(content_rect);
		scrollbar::show_area(ui, id.with("content"), scrollbar::Look::SCROLLABLE, [false, true], scroll_area, |ui| {
			cx.with_layout(
				|stores| &mut stores.palette.palette,
				|cx, layout| widget_layout::show(ui, cx, layout, LayoutTarget::Palette, SpanStyle::default()),
			);
		});
	});

	scrollbar::scroll_sideways(ui, bottom_rect, total_bottom_size, &mut state.bottom_bar_scroll);

	ui.scope_builder(UiBuilder::new().id_salt("bottom").max_rect(bottom_rect), |ui| {
		let left_position = ui.max_rect().min - vec2(state.bottom_bar_scroll, 0.);
		let right_position = left_position + vec2(bottom_left_size + bottom_seperation, 0.);

		cx.with_layout(
			|stores| &mut stores.palette.palette_panel_bottom_left_bar,
			|cx, layout| widget_layout::show_row_of_natural_width(ui, cx, left_position, layout, LayoutTarget::PalettePanelBottomLeftBar, SpanStyle::default()),
		);
		cx.with_layout(
			|stores| &mut stores.palette.palette_panel_bottom_right_bar,
			|cx, layout| widget_layout::show_row_of_natural_width(ui, cx, right_position, layout, LayoutTarget::PalettePanelBottomRightBar, SpanStyle::default()),
		);
	});

	keep_mounted(ui, id, state);
}
