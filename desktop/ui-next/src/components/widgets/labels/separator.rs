use crate::components::layout::flex::FlexItem;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Margin, Rect, Response, Role, Sense, Stroke, Ui, Widget, WidgetInfo, pos2};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::{Separator as Props, SeparatorDirection, SeparatorStyle};

pub(crate) const RELATED: f32 = 4.;
pub(crate) const UNRELATED: f32 = 16.;
const SECTION_MARGIN: f32 = 12.;
const LINE_MARGIN: f32 = 4.;
const LINE_WIDTH: f32 = 1.;

const CLASS_VERTICAL: &str = "vertical";
const CLASS_UNRELATED: &str = "unrelated";
const CLASS_SECTION: &str = "section";

#[derive(Clone, Debug)]
pub(crate) struct SeparatorWidgetStyle {
	pub extent: f32,
	pub line: Stroke,
	pub line_margin: Margin,
}

impl WidgetStyle for SeparatorWidgetStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> SeparatorWidgetStyle {
	cascade(|class| args.classes.has_class(class))
}

fn cascade(has: impl Fn(&str) -> bool) -> SeparatorWidgetStyle {
	if has(CLASS_SECTION) {
		let (along, across) = (SECTION_MARGIN as i8, LINE_MARGIN as i8);
		let (x, y) = if has(CLASS_VERTICAL) { (across, along) } else { (along, across) };
		SeparatorWidgetStyle {
			extent: 2. * SECTION_MARGIN + LINE_WIDTH,
			line: Stroke::new(LINE_WIDTH, COLOR_5_DULLGRAY),
			line_margin: Margin::symmetric(x, y),
		}
	} else {
		SeparatorWidgetStyle {
			extent: if has(CLASS_UNRELATED) { UNRELATED } else { RELATED },
			line: Stroke::NONE,
			line_margin: Margin::ZERO,
		}
	}
}

fn classes(separator: &Props) -> Classes {
	Classes::default()
		.with_class_if(CLASS_VERTICAL, matches!(separator.direction, SeparatorDirection::Vertical))
		.with_class_if(CLASS_UNRELATED, separator.style == SeparatorStyle::Unrelated)
		.with_class_if(CLASS_SECTION, separator.style == SeparatorStyle::Section)
}

pub(crate) fn extent(separator: &Props) -> f32 {
	let classes = classes(separator);
	cascade(|class| classes.has_class(class)).extent
}

pub(crate) fn flex(_ui: &Ui, separator: &Props) -> FlexItem {
	FlexItem::fixed(extent(separator))
}

pub(crate) fn height(_ui: &Ui, separator: &Props, widget_height: f32) -> f32 {
	match separator.direction {
		SeparatorDirection::Vertical => extent(separator),
		SeparatorDirection::Horizontal => widget_height,
	}
}

pub(crate) struct Separator<'a> {
	props: &'a Props,
}

impl<'a> Separator<'a> {
	pub(crate) fn new(props: &'a Props) -> Self {
		Self { props }
	}
}

impl Widget for Separator<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { props: separator } = self;
		let (id, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo::new(Role::Splitter));

		let style = theme::style::<SeparatorWidgetStyle>(ui, &classes(separator), WidgetState::Noninteractive);
		if style.line.is_empty() {
			return response;
		}
		let min = pos2(rect.min.x + style.line_margin.leftf(), rect.min.y + style.line_margin.topf());
		let max = match separator.direction {
			SeparatorDirection::Horizontal => pos2(min.x + style.line.width, rect.max.y - style.line_margin.bottomf()),
			SeparatorDirection::Vertical => pos2(rect.max.x - style.line_margin.rightf(), min.y + style.line.width),
		};
		let line = Rect::from_min_max(min, max);
		let line = Rect::from_min_size(line.min.round(), line.size());
		ui.painter().rect_filled(line, 0, style.line.color);
		response
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str]) -> SeparatorWidgetStyle {
		cascade(|class| classes.contains(&class))
	}

	#[test]
	fn a_section_keeps_its_wide_margins_along_its_direction() {
		assert_eq!(classed(&[CLASS_SECTION]).line_margin, Margin::symmetric(12, 4));
		assert_eq!(classed(&[CLASS_SECTION, CLASS_VERTICAL]).line_margin, Margin::symmetric(4, 12));
		assert_eq!(classed(&[CLASS_SECTION, CLASS_VERTICAL]).extent, 25.);
	}

	#[test]
	fn only_a_section_draws_a_line() {
		assert!(classed(&[]).line.is_empty());
		assert!(classed(&[CLASS_UNRELATED, CLASS_VERTICAL]).line.is_empty());
		assert!(!classed(&[CLASS_SECTION]).line.is_empty());
	}
}
