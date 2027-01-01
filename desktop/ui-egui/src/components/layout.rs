pub(crate) mod atoms;
pub(crate) mod flex;
pub(crate) mod floating_menu;
pub(crate) mod scroll_latch;
pub(crate) mod scrollbar;

use egui::{Direction, Layout, Rect, Ui, UiBuilder};

pub(crate) fn place<R>(ui: &mut Ui, rect: Rect, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
	add_contents(&mut ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::centered_and_justified(Direction::TopDown))))
}
