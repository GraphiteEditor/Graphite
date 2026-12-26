use crate::components::editor::{Cx, TooltipExt};
use crate::components::layout::flex::{self, FlexItem};
use crate::components::widgets::inputs::dropdown_input;
use crate::components::widgets::labels::text_label;
use crate::components::widgets::widget_layout::{SpanClass, SpanStyle};
use crate::components::widgets::widget_span;
use crate::stores::tooltip::TooltipContent;
use egui::{Id, Rangef, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, Widget, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{ColorInput, TextButton};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{DropdownInput, NumberInput, TextInput};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::{SeparatorDirection, SeparatorStyle, TextLabel};

const WIRE_INDENT: f32 = 20.;
const CORNERS_IN_ONE_LINE_MIN_WIDTH: f32 = 345.;

#[allow(clippy::too_many_arguments)]
pub(super) fn show_parameter_row(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], left: f32, right: f32, top: f32, target: LayoutTarget, name_fade: f32) -> (f32, Option<Rect>) {
	let width = right - left;
	let style = SpanStyle {
		class: if width < CORNERS_IN_ONE_LINE_MIN_WIDTH { SpanClass::CornersInTwoRows } else { SpanClass::Default },
		..SpanStyle::default()
	};
	let count = widgets.len();
	let widget = |index: usize| widgets.get(index).map(|instance| &*instance.widget);
	let is_separator = |index: usize, kind: SeparatorStyle| matches!(widget(index), Some(Widget::Separator(separator)) if separator.style == kind);
	let first_label = widgets.iter().position(|instance| matches!(&*instance.widget, Widget::TextLabel(_) | Widget::ParameterChainToggle(_)));
	let starts_with_expose_button = matches!(widget(0), Some(Widget::ParameterExposeButton(_)));

	let (hidden, absorbed_room) = match first_label {
		Some(label) if is_separator(label + 1, SeparatorStyle::Section) && is_separator(label + 2, SeparatorStyle::Unrelated) => (label + 1..label + 3, 24. + 16.),
		Some(label) if is_separator(label + 1, SeparatorStyle::Unrelated) && is_separator(label + 2, SeparatorStyle::Related) => (label + 1..label + 2, 16.),
		_ => (0..0, 0.),
	};

	let shared = |min: f32| FlexItem { min, ..FlexItem::grow(0.) };
	let mut shown = Vec::with_capacity(count);
	let mut items = Vec::with_capacity(count);
	let mut auto_margin = None;
	for (index, instance) in widgets.iter().enumerate() {
		if hidden.contains(&index) {
			continue;
		}
		let own = widget_span::flex_item(ui, instance);
		let mut item = match &*instance.widget {
			Widget::TextLabel(label) if Some(index) == first_label => {
				let wire_indent = if index == 0 || (index == 1 && starts_with_expose_button) { WIRE_INDENT } else { 0. };
				FlexItem {
					basis: (0.2 * width + absorbed_room - wire_indent).max(0.),
					..FlexItem::default()
				}
				.with_sizing(&label.sizing)
			}
			Widget::NumberInput(NumberInput { sizing, .. })
			| Widget::TextInput(TextInput { sizing, .. })
			| Widget::DropdownInput(DropdownInput { sizing, .. })
			| Widget::ColorInput(ColorInput { sizing, .. })
			| Widget::TextButton(TextButton { sizing, .. }) => shared(64.).with_sizing(sizing),
			Widget::RadioInput(input) => shared(own.min).with_sizing(&input.sizing),
			Widget::SliderInput(_) => shared(32.),
			Widget::Separator(separator) if separator.direction == SeparatorDirection::Horizontal && separator.style == SeparatorStyle::Section => FlexItem::fixed(24.),
			Widget::Separator(separator) if separator.direction == SeparatorDirection::Horizontal && separator.style == SeparatorStyle::Unrelated => FlexItem { shrink: 1., min: 8., ..own },
			_ => own,
		};

		item.margin_left = match &*instance.widget {
			_ if Some(index) == first_label => {
				if index == 0 {
					WIRE_INDENT + 8. + 8.
				} else if index > 0 && matches!(widget(index - 1), Some(Widget::ParameterExposeButton(_))) {
					8.
				} else {
					16.
				}
			}
			Widget::TextButton(_) if index == 0 => 16.,
			Widget::ParameterExposeButton(_) if index == 0 => WIRE_INDENT,
			_ if index > 0 => widget_span::sibling_margin(&widgets[index - 1].widget, &instance.widget, style),
			_ => 0.,
		};
		let follows_named_expose_button = (0..index.saturating_sub(1))
			.any(|before| matches!(widget(before), Some(Widget::ParameterExposeButton(_))) && matches!(widget(before + 1), Some(Widget::TextLabel(_) | Widget::ParameterChainToggle(_))));
		if matches!(&*instance.widget, Widget::NumberInput(_)) && index + 1 == count && follows_named_expose_button {
			auto_margin = Some(items.len());
		}

		shown.push(index);
		items.push(item);
	}

	let widths = flex::resolve(&items, width);
	if let Some(auto) = auto_margin {
		let used: f32 = widths.iter().sum::<f32>() + items.iter().map(|item| item.margin_left).sum::<f32>();
		items[auto].margin_left += (width - used).max(0.);
	}

	let height = shown
		.iter()
		.zip(&widths)
		.map(|(&index, &width)| widget_span::height_in_row(ui, &widgets[index], target, width, style))
		.fold(style.row_height, f32::max);
	let row = Rect::from_min_max(pos2(left, top), pos2(right, top + height));

	let shows_chain = widgets.iter().any(|instance| matches!(&*instance.widget, Widget::ParameterChainToggle(toggle) if toggle.expanded));
	let mut chain_input = None;

	let ui = &mut ui.new_child(UiBuilder::new().id_salt(("row", widgets.first().map(|instance| instance.widget_id))).max_rect(row));

	// Fields too wide for the row are cut off at its sides, with room for the outline around a dropdown that files are dragged over
	let takes_file_drop = widgets.iter().any(|instance| matches!(&*instance.widget, Widget::DropdownInput(dropdown) if dropdown.takes_file_drop));
	let overhang = if takes_file_drop { dropdown_input::FILE_DROP_OUTLINE_REACH } else { 0. };
	ui.shrink_clip_rect(Rect::from_x_y_ranges(row.x_range().expand(overhang), Rangef::EVERYTHING));

	let mut x = left;
	for ((&index, item), &item_width) in shown.iter().zip(&items).zip(&widths) {
		x += item.margin_left;
		let instance = &widgets[index];
		let rect = Rect::from_min_size(pos2(x, top), vec2(item_width, height));
		let widget_rect = Rect::from_min_size(pos2(x, top + style.margin()), vec2(item_width, style.widget_height));
		match &*instance.widget {
			Widget::TextLabel(label) if Some(index) == first_label && !label.multiline => {
				show_parameter_name(ui, widget_span::widget_id(target, instance), widget_rect, label, (index + 1 < count).then_some(name_fade), row);
			}
			Widget::Separator(separator) if separator.direction == SeparatorDirection::Horizontal && separator.style == SeparatorStyle::Section => {}
			Widget::ParameterExposeButton(_) => {
				if shows_chain {
					chain_input = Some(widget_rect);
				}
				widget_span::show_in_slot(ui, cx, instance, rect, target, style);
			}
			_ => widget_span::show_in_slot(ui, cx, instance, rect, target, style),
		}
		x += item_width;
	}

	(height, chain_input)
}

fn show_parameter_name(ui: &mut Ui, id: Id, rect: Rect, label: &TextLabel, fade: Option<f32>, row: Rect) {
	let color = text_label::color(label);
	let job = text_label::job(text_label::display_text(label), text_label::font_id(label), color);
	let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
	let position = pos2(rect.min.x, rect.center().y - galley.size().y / 2.);

	let shown = if fade.is_some() { rect } else { Rect::from_min_max(rect.min, pos2(row.max.x, rect.max.y)) }.intersect(ui.clip_rect());
	if let Some(fade) = fade.filter(|fade| galley.size().x > rect.width() - fade) {
		let solid = Rect::from_min_max(shown.min, pos2(rect.max.x - fade, shown.max.y)).intersect(shown);
		ui.painter().with_clip_rect(solid).galley(position, galley.clone(), color);
		for step in 0..fade as usize {
			let strip = Rect::from_min_max(pos2(rect.max.x - fade + step as f32, shown.min.y), pos2(rect.max.x - fade + step as f32 + 1., shown.max.y)).intersect(shown);
			let mut painter = ui.painter().with_clip_rect(strip);
			painter.set_opacity(1. - (step as f32 + 0.5) / fade);
			painter.galley(position, galley.clone(), color);
		}
	} else {
		ui.painter().with_clip_rect(shown).galley(position, galley, color);
	}

	let response = ui.interact(rect, id, Sense::hover());
	response.on_hover_tooltip(|| TooltipContent::new(&label.tooltip_label, &label.tooltip_description, &label.tooltip_shortcut));
}

#[cfg(test)]
mod tests {
	use super::super::show;
	use super::show_parameter_row;
	use crate::components::editor::Cx;
	use crate::stores::Stores;
	use crate::theme;
	use egui::epaint::ClippedShape;
	use egui::{Rect, Role, Shape, vec2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, NodeSection, WidgetInstance};
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::ParameterExposeButton;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{CornerRadiusInput, NumberInput};
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;
	use graphite_editor::messages::prelude::Message;

	struct Inspector {
		stores: Stores,
		commands: Vec<Message>,
		section: NodeSection,
	}

	fn inspector<'a>(width: f32, rows: Vec<Vec<WidgetInstance>>) -> Harness<'a, Inspector> {
		let LayoutGroup::NodeSection(section) = LayoutGroup::section("Rectangle", None, "", true, false, true, 7, Layout(rows.into_iter().map(LayoutGroup::row).collect())) else {
			unreachable!("a section is made as a node section")
		};
		Harness::builder()
			.with_size(vec2(width, 200.))
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, inspector: &mut Inspector| {
					let mut cx = Cx {
						stores: &mut inspector.stores,
						commands: &mut inspector.commands,
					};
					show(ui, &mut cx, &inspector.section, LayoutTarget::Inspector, None);
				},
				Inspector {
					stores: Stores::default(),
					commands: Vec::new(),
					section,
				},
			)
	}

	fn corner_fields_and_next_row(width: f32) -> ([Rect; 4], Rect) {
		let harness = inspector(
			width,
			vec![
				vec![TextLabel::new("Corners").widget_instance(), CornerRadiusInput::new([1., 2., 3., 4.]).widget_instance()],
				vec![TextLabel::new("Next").widget_instance(), NumberInput::new(Some(0.)).tooltip_label("Next").widget_instance()],
			],
		);
		let field = |label: &str| harness.get_by_role_and_label(Role::SpinButton, label).rect();
		(["Top Left Radius", "Top Right Radius", "Bottom Right Radius", "Bottom Left Radius"].map(field), field("Next"))
	}

	struct Row {
		stores: Stores,
		commands: Vec<Message>,
	}

	fn parameter_row<'a>(width: f32, widgets: Vec<WidgetInstance>) -> Harness<'a, Row> {
		Harness::builder()
			.with_size(vec2(400., 100.))
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				move |ui, row: &mut Row| {
					let mut cx = Cx {
						stores: &mut row.stores,
						commands: &mut row.commands,
					};
					show_parameter_row(ui, &mut cx, &widgets, 0., width, 0., LayoutTarget::Inspector, 0.);
				},
				Row {
					stores: Stores::default(),
					commands: Vec::new(),
				},
			)
	}

	fn corner_fields_in_a_row(width: f32) -> [Rect; 4] {
		let widgets = vec![TextLabel::new("Corners").widget_instance(), CornerRadiusInput::new([1., 2., 3., 4.]).widget_instance()];
		let harness = parameter_row(width, widgets);
		["Top Left Radius", "Top Right Radius", "Bottom Right Radius", "Bottom Left Radius"].map(|label| harness.get_by_role_and_label(Role::SpinButton, label).rect())
	}

	#[test]
	fn corner_radius_fields_are_arranged_like_their_corners_in_a_row_narrower_than_345px_and_in_one_line_otherwise() {
		let [top_left, top_right, bottom_right, bottom_left] = corner_fields_in_a_row(344.);
		assert_eq!((top_left.min.y, bottom_left.min.y), (top_right.min.y, bottom_right.min.y));
		assert_eq!((top_left.min.x, top_right.min.x), (bottom_left.min.x, bottom_right.min.x));
		assert_eq!((top_right.min.x, bottom_left.min.y), (top_left.max.x + 4., top_left.max.y + 8.));

		let [top_left, top_right, bottom_right, bottom_left] = corner_fields_in_a_row(345.);
		assert!([top_right, bottom_right, bottom_left].iter().all(|field| field.min.y == top_left.min.y));
		assert_eq!(
			(top_right.min.x, bottom_right.min.x, bottom_left.min.x),
			(top_left.max.x + 4., top_right.max.x + 4., bottom_right.max.x + 4.)
		);
	}

	#[test]
	fn fields_too_wide_for_their_row_are_cut_off_at_its_right_side() {
		let field = |name: &str| NumberInput::new(Some(0.)).tooltip_label(name).widget_instance();
		let harness = parameter_row(120., vec![TextLabel::new("Size").widget_instance(), field("Width"), field("Height")]);

		assert!(harness.get_by_role_and_label(Role::SpinButton, "Height").rect().max.x > 120.);
		let fields = harness.output().shapes.iter().filter_map(|ClippedShape { shape, clip_rect }| match shape {
			Shape::Rect(shape) if shape.fill == theme::COLOR_1_NEARBLACK => Some(shape.rect.intersect(*clip_rect)),
			_ => None,
		});
		assert_eq!(fields.map(|field| field.max.x).reduce(f32::max), Some(120.));
	}

	#[test]
	fn corner_radius_fields_in_two_rows_make_their_row_as_tall_as_both() {
		let ([top_left, ..], next) = corner_fields_and_next_row(600.);
		assert_eq!(next.min.y - top_left.min.y, 32.);
		let ([top_left, .., bottom_left], next) = corner_fields_and_next_row(300.);
		assert_eq!((bottom_left.min.y - top_left.min.y, next.min.y - bottom_left.min.y), (32., 32.));
	}

	#[test]
	fn a_label_first_in_its_row_and_the_widgets_after_it_line_up_with_rows_that_start_with_an_expose_button() {
		let harness = inspector(
			600.,
			vec![
				vec![
					ParameterExposeButton::new().widget_instance(),
					TextLabel::new("Width").widget_instance(),
					NumberInput::new(Some(0.)).tooltip_label("Width").widget_instance(),
				],
				vec![TextLabel::new("Corners").widget_instance(), NumberInput::new(Some(0.)).tooltip_label("Corners").widget_instance()],
			],
		);
		let name = |text: &str| {
			harness.output().shapes.iter().find_map(|ClippedShape { shape, .. }| match shape {
				Shape::Text(shape) if shape.galley.text() == text => Some(shape.pos.x),
				_ => None,
			})
		};
		assert!(name("Width").is_some());
		assert_eq!(name("Corners"), name("Width"));
		let field = |label: &str| harness.get_by_role_and_label(Role::SpinButton, label).rect().min.x;
		assert_eq!(field("Corners"), field("Width"));
	}
}
