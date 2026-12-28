use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::inputs::field_input;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::components::widgets::widget_layout::{self, SpanClass, SpanStyle};
use crate::components::widgets::widget_span;
use crate::icons;
use crate::stores::Stores;
use crate::stores::dialog::DialogStore;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, ContainerAtom, CornerRadius, EventFilter, Frame, Id, IdSalt, Margin, Rect, Sense, TextWrapMode, Ui, UiBuilder, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, Widget, WidgetInstance};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;

const PADDING_X: f32 = 24.;
const PADDING_Y: f32 = 16.;
const TITLE_LINE_HEIGHT: f32 = 24.;
const ICON_MARGIN: f32 = 12.;
const CONTENT_MARGIN: f32 = -4.;
const COLUMN_MARGIN: f32 = 48.;
const WINDOW_EDGE_MARGIN: f32 = 6.;

const ICON: &str = "icon";
const BUTTONS: &str = "buttons";

#[derive(Clone, Debug)]
pub(crate) struct DialogStyle {
	pub padding: f32,
	pub header: AtomLayoutStyle,
	pub icon_size: f32,
	pub content: Frame,
	pub column_margin: f32,
	pub details_max_size: Vec2,
	pub footer: AtomLayoutStyle,
}

impl WidgetStyle for DialogStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> DialogStyle {
	let window = args.ctx.content_rect();
	let padding = Margin::symmetric(PADDING_X as i8, PADDING_Y as i8);
	let area = Frame::new().fill(COLOR_1_NEARBLACK).inner_margin(padding);
	DialogStyle {
		padding: 0.,
		header: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: vec2(0., TITLE_LINE_HEIGHT + 2. * PADDING_Y),
			gap: ICON_MARGIN,
			frame: area.corner_radius(CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }),
			text_style: TextVisuals {
				font_id: FONT,
				color: COLOR_E_NEARWHITE,
			},
			image_tint: COLOR_E_NEARWHITE,
		},
		icon_size: TITLE_LINE_HEIGHT,
		content: Frame::new().inner_margin(padding).outer_margin(Margin::symmetric(0, CONTENT_MARGIN as i8)),
		column_margin: COLUMN_MARGIN,
		details_max_size: vec2(0.8 * window.width(), 0.6 * window.height()),
		footer: AtomLayoutStyle {
			align2: Some(Align2::RIGHT_TOP),
			frame: area.corner_radius(CornerRadius { nw: 0, ne: 0, sw: 4, se: 4 }),
			..Default::default()
		},
	}
}

const FOCUS_EVENT_FILTER: EventFilter = EventFilter {
	horizontal_arrows: true,
	vertical_arrows: true,
	tab: true,
	escape: false,
};

fn row<'a>(style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	match style.align2 {
		Some(align2) => container.align2(align2),
		None => container,
	}
}

fn header_area<'a>(dialog: &DialogStore, style: &DialogStyle) -> ContainerAtom<'a> {
	let mut container = row(&style.header);
	if dialog.icon.is_some() {
		container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(style.icon_size)));
	}
	let text = &style.header.text_style;
	container.push_right(text_label::line_atom(&dialog.title, text.font_id.clone(), text.color));
	container
}

fn footer_area<'a>(buttons: Vec2, style: &DialogStyle) -> ContainerAtom<'a> {
	let mut container = row(&style.footer);
	container.push_right(Atom::custom(IdSalt::new(BUTTONS), buttons).atom_align(Align2::LEFT_TOP));
	container
}

pub(crate) fn show(ui: &Ui, cx: &mut Cx) {
	field_input::tab_into_dialog(ui);
	ui.memory_mut(|memory| {
		if let Some(focused) = memory.focused() {
			memory.set_focus_lock_filter(focused, FOCUS_EVENT_FILTER);
		}
	});

	// The first pass only measures the dialog, with its widgets disabled, so they can't keep the focus until the second
	let passes_shown_id = Id::unique("dialog_passes_shown");
	let passes_shown: usize = take_state(ui, passes_shown_id).unwrap_or_default();
	if passes_shown < 2 {
		focus_button(ui, &cx.stores.dialog);
	}
	keep_state(ui, passes_shown_id, passes_shown + 1);

	let style = theme::style::<DialogStyle>(ui, &Classes::default(), WidgetState::Noninteractive);
	let window = ui.ctx().content_rect();
	let menu = FloatingMenu::new(Id::unique("dialog"), Rect::from_center_size(window.center(), Vec2::ZERO), MenuType::Dialog, MenuDirection::Center)
		.padding(style.padding)
		.kept_open();
	menu.show(ui, &mut true, |ui| {
		let header_size = atoms::natural_size(ui, header_area(&cx.stores.dialog, &style));
		let (header_rect, _) = ui.allocate_exact_size(vec2(0., header_size.y), Sense::hover());

		let span_style = SpanStyle {
			class: SpanClass::DialogButtons,
			..SpanStyle::default()
		};
		let row_height = if cx.stores.dialog.buttons.0.is_empty() { 0. } else { span_style.row_height };
		let buttons_width = widget_layout::natural_row_width(ui, &cx.stores.dialog.buttons, span_style);
		let buttons = vec2(buttons_width, row_height);
		let footer_size = atoms::natural_size(ui, footer_area(buttons, &style));

		let content_margin = style.content.total_margin();
		let inner = ui.cursor().min + content_margin.left_top();
		let has_column2 = !cx.stores.dialog.column2.0.is_empty();
		// Text wraps rather than widening the dialog past half the window
		let room = window.width() / 2. - content_margin.sum().x;
		// Columns too tall for the window scroll, keeping the buttons in reach
		let room_height = (window.height() - 2. * WINDOW_EDGE_MARGIN - header_size.y - footer_size.y - content_margin.sum().y).max(0.);
		let row_style = SpanStyle {
			class: if cx.stores.dialog.title == "Demo Artwork" { SpanClass::Centered } else { SpanClass::Default },
			..SpanStyle::default()
		};
		let column2_style = SpanStyle {
			class: SpanClass::DialogColumn2,
			..row_style
		};
		let beside_first = if has_column2 {
			style.column_margin + widget_layout::natural_width(ui, &cx.stores.dialog.column2, column2_style)
		} else {
			0.
		};
		let first_room = Rect::from_min_size(inner, vec2(room - beside_first, room_height));
		let first = show_column(ui, cx, first_room, |stores| &mut stores.dialog.column1, LayoutTarget::DialogColumn1, row_style, style.details_max_size);
		let second = has_column2.then(|| {
			let offset = first.x + style.column_margin;
			show_column(
				ui,
				cx,
				Rect::from_min_size(inner + vec2(offset, 0.), vec2(room - offset, room_height)),
				|stores| &mut stores.dialog.column2,
				LayoutTarget::DialogColumn2,
				column2_style,
				style.details_max_size,
			)
		});
		let columns = second.map_or(first, |second| vec2(first.x + style.column_margin + second.x, first.y.max(second.y)));
		let content_size = columns + content_margin.sum();

		let used_width = even_ceil(header_size.x.max(content_size.x).max(footer_size.x));
		let height = header_rect.height() + content_size.y + footer_size.y;
		let content_height = content_size.y + even_ceil(height) - height;
		ui.allocate_exact_size(vec2(used_width, content_height), Sense::hover());

		let (footer_rect, _) = ui.allocate_exact_size(vec2(used_width, footer_size.y), Sense::hover());
		let custom = footer_area(buttons, &style).measure(ui, footer_rect.size()).paint_at(ui, footer_rect);
		if let Some(buttons) = atoms::custom_rect(&custom, IdSalt::new(BUTTONS)) {
			cx.with_layout(
				|stores| &mut stores.dialog.buttons,
				|cx, layout| widget_layout::show_row_of_natural_width(ui, cx, buttons.min, layout, LayoutTarget::DialogButtons, span_style),
			);
		}

		let header_rect = Rect::from_min_size(header_rect.min, vec2(used_width, header_rect.height()));
		let custom = header_area(&cx.stores.dialog, &style).measure(ui, header_rect.size()).paint_at(ui, header_rect);
		if let Some(name) = &cx.stores.dialog.icon
			&& let Some(icon) = icons::icon(name)
			&& let Some(icon_rect) = atoms::custom_rect(&custom, IdSalt::new(ICON))
		{
			icon_label::paint_sized(ui.painter(), icon.svg, icon_rect, icons::IconFill::Tintable, style.header.image_tint, 0);
		}
	});
}

fn show_column(ui: &mut Ui, cx: &mut Cx, room: Rect, layout: fn(&mut Stores) -> &mut Layout, target: LayoutTarget, style: SpanStyle, scrolling_max_size: Vec2) -> Vec2 {
	let (width, least, scrolls) = {
		let layout = layout(cx.stores);
		let scrolls = widgets(layout).any(|instance| matches!(&*instance.widget, Widget::TextLabel(label) if label.multiline && label.monospace));
		if scrolls {
			let least = widget_layout::spans(layout)
				.map(|widgets| widget_span::flex_items(ui, widgets, style).iter().map(|item| item.margin_left + item.min).sum::<f32>())
				.fold(0., f32::max);
			(widget_layout::natural_width(ui, layout, style), least, scrolls)
		} else {
			let (natural, least) = widget_layout::natural_and_least_widths(ui, layout, style);
			(natural.min(room.width()).max(least), 0., scrolls)
		}
	};
	let height_id = Id::unique(("dialog_column_height", target));
	let too_tall = take_state::<f32>(ui, height_id).is_some_and(|height| height > room.height());
	let max_size = if scrolls {
		vec2(scrolling_max_size.x, scrolling_max_size.y.min(room.height()))
	} else if too_tall {
		vec2(width + Look::default().thickness(ui), room.height())
	} else {
		vec2(width, f32::INFINITY)
	};
	let scrolls = scrolls || too_tall;
	let mut column = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(room.min, max_size)));
	column.spacing_mut().item_spacing = Vec2::ZERO;
	let mut show = |ui: &mut Ui| {
		cx.with_layout(layout, |cx, layout| widget_layout::show(ui, cx, layout, target, style));

		let height = ui.min_rect().height();
		if !scrolls && height > room.height() {
			ui.ctx().request_discard("A dialog too tall for the window scrolls");
		}
		keep_state(ui, height_id, height);
	};
	if !scrolls {
		show(&mut column);
		return vec2(width, column.min_rect().height());
	}
	let id = Id::unique(("dialog_details", target));
	let scrolled = scrollbar::scrolled_by_keys(&column, id);
	scrollbar::show_area(
		&mut column,
		id,
		Look::default(),
		true,
		|area| match scrolled {
			Some(offset) => area.scroll_offset(offset),
			None => area,
		},
		|ui| {
			ui.set_width(width.min(ui.available_width()).max(least));
			show(ui);
		},
	);
	column.min_rect().size()
}

fn focus_button(ui: &Ui, dialog: &DialogStore) {
	let layouts = [
		(&dialog.column1, LayoutTarget::DialogColumn1),
		(&dialog.column2, LayoutTarget::DialogColumn2),
		(&dialog.buttons, LayoutTarget::DialogButtons),
	];
	let buttons: Vec<(bool, Id)> = layouts
		.into_iter()
		.flat_map(|(layout, target)| {
			widgets(layout).filter_map(move |instance| match &*instance.widget {
				Widget::TextButton(button) => Some((button.emphasized, widget_span::widget_id(target, instance))),
				_ => None,
			})
		})
		.collect();
	if let Some(&(_, id)) = buttons.iter().find(|(emphasized, _)| *emphasized).or(buttons.first()) {
		ui.memory_mut(|memory| memory.request_focus(id));
	}
}

fn widgets(layout: &Layout) -> impl Iterator<Item = &WidgetInstance> {
	layout.0.iter().flat_map(|group| -> Vec<&WidgetInstance> {
		match group {
			LayoutGroup::Row(row) => row.widgets.iter().collect(),
			LayoutGroup::Column(column) => column.widgets.iter().collect(),
			LayoutGroup::Table(table) => table.rows.iter().flatten().flatten().collect(),
			LayoutGroup::NodeSection(_) => Vec::new(),
		}
	})
}

fn even_ceil(length: f32) -> f32 {
	let ceiled = (length - 1e-3).ceil();
	if ceiled % 2. == 1. { ceiled + 1. } else { ceiled }
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::Key;
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::TextButton;
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;
	use graphite_editor::messages::prelude::Message;

	#[derive(Default)]
	struct Shown {
		stores: Stores,
		commands: Vec<Message>,
	}

	#[test]
	fn enter_presses_the_emphasized_button_as_soon_as_the_dialog_opens() {
		let buttons = vec![TextButton::new("Cancel").widget_instance(), TextButton::new("OK").emphasized(true).widget_instance()];
		let mut shown = Shown::default();
		shown.stores.dialog.buttons = Layout(vec![LayoutGroup::row(buttons)]);

		let mut harness = Harness::builder()
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, shown: &mut Shown| {
					let mut cx = Cx {
						stores: &mut shown.stores,
						commands: &mut shown.commands,
					};
					show(ui, &mut cx);
				},
				shown,
			);
		harness.run();
		assert!(harness.get_by_label("OK").is_focused());
		assert!(harness.state().commands.is_empty());

		harness.key_press(Key::Enter);
		harness.run();
		assert_eq!(harness.state().commands.len(), 1);
	}

	fn dialog<'a>(widget: WidgetInstance) -> Harness<'a, Shown> {
		let mut shown = Shown::default();
		shown.stores.dialog.column1 = Layout(vec![LayoutGroup::row(vec![widget])]);
		shown.stores.dialog.buttons = Layout(vec![LayoutGroup::row(vec![TextButton::new("Close").widget_instance()])]);

		let mut harness = Harness::builder()
			.with_size(vec2(600., 400.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, shown: &mut Shown| {
					let mut cx = Cx {
						stores: &mut shown.stores,
						commands: &mut shown.commands,
					};
					show(ui, &mut cx);
				},
				shown,
			);
		harness.run();
		harness
	}

	#[test]
	fn text_wraps_within_half_the_window_even_within_a_long_word() {
		for text in ["Several words ".repeat(20), "unbroken".repeat(20)] {
			let harness = dialog(TextLabel::new(&text).multiline(true).widget_instance());
			let label = harness.get_by_label(&text).rect();
			assert!((label.width() - (300. - 2. * PADDING_X)).abs() < 1.);
			assert!(label.height() > 2. * text_label::LINE_HEIGHT);
		}
	}

	#[test]
	fn the_buttons_stay_in_the_window_below_text_too_tall_for_it() {
		let paragraph = "Several words ".repeat(20);
		let name = "Line\n".repeat(40);
		for text in [paragraph.repeat(10), name] {
			let mut harness = dialog(TextLabel::new(&text).multiline(true).widget_instance());
			harness.run_steps(2);

			let button = harness.get_by_label("Close").rect();
			assert!(button.max.y < 400. - WINDOW_EDGE_MARGIN, "{button:?}");
			let label = harness.get_by_label(&text).rect();
			assert!(label.height() > 400. && label.min.y > 0., "it scrolls from its top");
		}
	}

	#[test]
	fn text_on_one_line_keeps_its_room() {
		let text = "Several words ".repeat(5);
		let harness = dialog(TextLabel::new(&text).widget_instance());
		assert!(harness.get_by_label(&text).rect().width() > 300.);
	}

	#[test]
	fn a_button_keeps_its_room() {
		let label = "A button with quite a long label for a dialog this narrow";
		let harness = dialog(TextButton::new(label).widget_instance());
		assert!(harness.get_by_label(label).rect().width() > 300.);
	}
}
