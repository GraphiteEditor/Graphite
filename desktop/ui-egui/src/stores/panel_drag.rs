use egui::{Pos2, Rect};
use graphite_desktop_ui_types::MouseButton;
use graphite_editor::messages::portfolio::utility_types::{DockingSplitDirection, PanelType};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DockingEdge {
	Split(DockingSplitDirection),
	Center,
}

#[derive(Clone, Debug)]
pub(crate) struct PanelBounds {
	pub panel_id: u64,
	pub body: Rect,
	pub tab_bar: Option<(Rect, Vec<Rect>)>,
	pub active: Option<PanelType>,
	/// The panel of each tab in the tab bar, if that's given.
	pub tab_types: Vec<PanelType>,
}

impl PanelBounds {
	/// The panel in front once a press is handled, since a left press on a tab brings its panel to the front.
	pub(crate) fn active_after_press(&self, position: Pos2, button: MouseButton) -> Option<PanelType> {
		let pressed_tab = self
			.tab_bar
			.as_ref()
			.filter(|(tab_bar, _)| button == MouseButton::Left && tab_bar.contains(position))
			.and_then(|(_, tabs)| tabs.iter().position(|tab| tab.contains(position)));

		pressed_tab.and_then(|tab| self.tab_types.get(tab).copied()).or(self.active)
	}
}

#[derive(Clone, Debug)]
pub(crate) struct CrossPanelDrag {
	pub source_panel_id: u64,
	pub dragged_tabs: Vec<PanelType>,
	pub source_tab_index: usize,
	pub dragging_group: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DragHover {
	TabBar { panel_id: u64, insertion_index: usize, marker_left: f32 },
	Docking { panel_id: u64, edge: DockingEdge },
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PanelDragStore {
	pub drag: Option<CrossPanelDrag>,
	pub hover: Option<DragHover>,
}

impl PanelDragStore {
	pub(crate) fn end_cross_panel_drag(&mut self) {
		*self = Self::default();
	}
}
