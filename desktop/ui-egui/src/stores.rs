pub(crate) mod app_window;
pub(crate) mod color_picker;
pub(crate) mod context_menu;
pub(crate) mod dialog;
pub(crate) mod document;
pub(crate) mod dropdown_menus;
pub(crate) mod history;
pub(crate) mod math_expression;
pub(crate) mod menu_search;
pub(crate) mod node_graph;
pub(crate) mod palette;
pub(crate) mod panel_drag;
pub(crate) mod portfolio;
pub(crate) mod tooltip;

use crate::utility_functions::widgets::patch_layout;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};

#[derive(Default)]
pub(crate) struct Stores {
	pub app_window: app_window::AppWindowStore,
	pub color_picker: color_picker::ColorPickerStore,
	pub context_menu: context_menu::ContextMenuStore,
	pub dialog: dialog::DialogStore,
	pub document: document::DocumentStore,
	pub history: history::HistoryStore,
	pub palette: palette::PaletteStore,
	pub math_expression: math_expression::MathExpressionStore,
	pub menu_search: menu_search::MenuSearchStore,
	pub node_graph: node_graph::NodeGraphStore,
	pub panel_drag: panel_drag::PanelDragStore,
	pub portfolio: portfolio::PortfolioStore,
	pub tooltip: tooltip::TooltipStore,

	/// Counts the layout updates, so what's derived from a layout can be kept until it may have changed.
	pub layout_generation: u64,
	pub menu_bar_layout: Layout,
	pub status_bar_hints_layout: Layout,
	pub status_bar_info_layout: Layout,
}

impl Stores {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		if let FrontendMessage::UpdateLayout { layout_target, diff } = message {
			self.layout_generation += 1;
			self.apply_layout(layout_target, diff);
			return None;
		}
		let message = self.app_window.apply(message)?;
		let message = self.document.apply(message)?;
		let message = self.dialog.apply(message)?;
		let message = self.color_picker.apply(message)?;
		let message = self.math_expression.apply(message)?;
		let message = self.menu_search.apply(message)?;
		let message = self.history.apply(message)?;
		let message = self.tooltip.apply(message)?;
		let message = self.portfolio.apply(message)?;
		self.node_graph.apply(message)
	}

	fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) {
		let Err(diff) = self.document.apply_layout(target, diff) else { return };
		let Err(diff) = self.portfolio.apply_layout(target, diff) else { return };
		let Err(diff) = self.dialog.apply_layout(target, diff) else { return };
		let Err(diff) = self.color_picker.apply_layout(target, diff) else { return };
		let Err(diff) = self.context_menu.apply_layout(target, diff) else { return };
		let Err(diff) = self.palette.apply_layout(target, diff) else { return };
		match target {
			LayoutTarget::MenuBar => patch_layout(&mut self.menu_bar_layout, diff),
			LayoutTarget::StatusBarHints => patch_layout(&mut self.status_bar_hints_layout, diff),
			LayoutTarget::StatusBarInfo => patch_layout(&mut self.status_bar_info_layout, diff),
			_ => tracing::warn!("Received a layout update for {target:?} but nothing is showing it"),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_message_is_given_back_only_if_no_store_takes_it() {
		let mut stores = Stores::default();
		assert!(stores.apply(FrontendMessage::UpdateMaximized { maximized: true }).is_none());
		assert!(stores.apply(FrontendMessage::UpdateDocumentLayerStructure { layer_structure: Vec::new() }).is_none());
		assert!(stores.apply(FrontendMessage::TriggerSelectionWrite { content: String::new() }).is_some());
	}
}
