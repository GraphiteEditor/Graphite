mod contents;
mod header;
mod reference;
mod rows;
mod style;
mod wires;

use crate::components::editor::{self, Cx};
use crate::components::panels::inspector::ReorderableSection;
use contents::show_contents;
use egui::widget_style::WidgetState;
use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutGroup, LayoutTarget, NodeSection};
use reference::show_reference;
use style::section_style;
use wires::paint_vertical_wire;

pub(crate) use style::{NodeSectionStyle, style};

pub(crate) const SECTION_GAP: f32 = 8.;

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, section: &NodeSection, target: LayoutTarget, previous: Option<&LayoutGroup>) {
	let style = section_style(ui, section, WidgetState::Inactive);
	let top = ui.cursor().min.y;
	let margin_top = if matches!(previous, Some(LayoutGroup::NodeSection(_))) { style.gap } else { 0. };
	let content_above = previous.is_some().then_some(top);

	let left = ui.cursor().min.x + style.margin.leftf();
	let right = ui.cursor().min.x + ui.available_width() - style.margin.rightf();
	let root = Id::unique(("node_section", target));
	let height = show_section(ui, cx, section, target, root, left, right, top + margin_top, content_above, true);

	ui.allocate_exact_size(vec2(ui.available_width(), margin_top + height), Sense::hover());
}

fn pointer_events(ui: &Ui, target: LayoutTarget) -> bool {
	target != LayoutTarget::Inspector || !editor::frame(ui.ctx(), |frame| frame.section_dragging)
}

fn contains_pointer(ui: &Ui, target: LayoutTarget, rect: Rect) -> bool {
	pointer_events(ui, target) && editor::hovers(ui, rect)
}

/// Whether a section inside another takes the hover from it, as it also does while a press that began in it is dragged out.
fn takes_hover(ui: &Ui, target: LayoutTarget, inner: Rect) -> bool {
	contains_pointer(ui, target, inner) || editor::holds_press(ui, inner)
}

#[allow(clippy::too_many_arguments)]
fn show_section(ui: &mut Ui, cx: &mut Cx, section: &NodeSection, target: LayoutTarget, parent: Id, left: f32, right: f32, top: f32, content_above: Option<f32>, output_wire_shown: bool) -> f32 {
	let style = section_style(ui, section, WidgetState::Inactive);
	let reorderable = target == LayoutTarget::Inspector && section.draggable;
	let reorderable_index = reorderable.then(|| {
		editor::frame(ui.ctx(), |frame| {
			frame.reorderable_sections.push(ReorderableSection {
				node_id: section.id,
				rect: Rect::NOTHING,
				content_above,
			});
			frame.reorderable_sections.len() - 1
		})
	});

	let height = if section.node_reference {
		show_reference(ui, cx, section, &style, target, left, right, top)
	} else {
		show_contents(ui, cx, section, &style, target, parent.with(section.id), left, right, top, reorderable)
	};

	if let Some(index) = reorderable_index {
		editor::frame(ui.ctx(), |frame| {
			frame.reorderable_sections[index].rect = Rect::from_min_max(pos2(left, top), pos2(right, top + height))
		});
	}

	if output_wire_shown && section.output_wire.is_some() {
		paint_vertical_wire(ui, style.output_wire, left + style.wire_center, top - style.gap, top);
	}

	height
}
