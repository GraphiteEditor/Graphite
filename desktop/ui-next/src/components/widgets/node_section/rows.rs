use crate::components::editor::{Cx, TooltipExt};
use crate::components::layout::flex::{self, FlexItem};
use crate::components::widgets::labels::text_label;
use crate::components::widgets::widget_layout::SpanStyle;
use crate::components::widgets::widget_span;
use crate::stores::tooltip::TooltipContent;
use egui::{Id, Rect, Sense, Ui, UiBuilder, pos2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, Widget, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{ColorInput, TextButton};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{DropdownInput, NumberInput, TextInput};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::{SeparatorDirection, SeparatorStyle, TextLabel};

const WIRE_INDENT: f32 = 20.;

#[allow(clippy::too_many_arguments)]
pub(super) fn show_parameter_row(ui: &mut Ui, cx: &mut Cx, widgets: &[WidgetInstance], left: f32, right: f32, top: f32, target: LayoutTarget, name_fade: f32) -> (f32, Option<Rect>) {
	let style = SpanStyle::default();
	let width = right - left;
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
				let wire_indent = if index == 1 && starts_with_expose_button { WIRE_INDENT } else { 0. };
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
				if count == 1 {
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
