use crate::utility_functions::widgets::patch_layout;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};

#[derive(Default)]
pub(crate) struct PaletteStore {
	pub palette: Layout,
	pub palette_panel_bottom_left_bar: Layout,
	pub palette_panel_bottom_right_bar: Layout,
}

impl PaletteStore {
	pub(crate) fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) -> Result<(), Vec<WidgetDiff>> {
		let layout = match target {
			LayoutTarget::Palette => &mut self.palette,
			LayoutTarget::PalettePanelBottomLeftBar => &mut self.palette_panel_bottom_left_bar,
			LayoutTarget::PalettePanelBottomRightBar => &mut self.palette_panel_bottom_right_bar,
			_ => return Err(diff),
		};
		patch_layout(layout, diff);
		Ok(())
	}
}
