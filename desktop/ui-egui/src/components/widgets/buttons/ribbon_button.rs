use crate::components::editor::{self, TooltipExt, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::floating_menu::{self, FloatingMenu, MenuType};
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use crate::utility_functions::drag_out;
use crate::utility_functions::ribbon_layout::{self, RibbonPanelLayout, RibbonStack, layout_ribbon};
use egui::class::{Classes, HasClasses};
use egui::epaint::TextShape;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, Color32, ContainerAtom, CornerRadius, FontId, Frame, Galley, Id, IdSalt, Margin, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, TextWrapMode, Ui, UiBuilder, UiKind, Vec2,
	WidgetInfo, pos2, vec2,
};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{IconButton, MenuDirection, RibbonButton as Props, RibbonPanel};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
use graphite_wasm_wrapper::EditorCommand;
use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

const SIZE: u32 = 32;
const WIDEST: f32 = 1100.;
const HORIZONTAL_CHROME: f32 = 70.;
const VERTICAL_CHROME: f32 = 24.;
const TOP_PADDING: f32 = 8.;
const HOVER_TRANSFER_DELAY: f64 = 0.2;

const CORNER_RADIUS: u8 = 2;
const TITLE_PADDING: Margin = Margin::symmetric(3, 8);
const STACKS_PADDING: f32 = 4.;
const STACK_PADDING: f32 = 4.;
const SECTION_SPACING: f32 = 4.;
const LABEL_PADDING: Margin = Margin { left: 8, right: 8, top: 0, bottom: 2 };
const ENTRY_GAP: f32 = 6.;
const ENTRY_PADDING: Margin = Margin { left: 4, right: 8, top: 0, bottom: 0 };

const DISABLED: &str = "disabled";
const ICON: &str = "icon";

#[derive(Clone, Debug)]
pub(crate) struct RibbonButtonStyle {
	pub open: Color32,
	pub corner_radius: u8,
	pub gap: f32,
	pub padding: Margin,
	pub title: Frame,
	pub title_text: TextVisuals,
	pub panel: Stroke,
	pub stacks_padding: f32,
	pub stack_padding: f32,
	pub divider: Stroke,
	pub section_spacing: f32,
	pub label: Frame,
	pub label_color: Color32,
	pub entry: AtomLayoutStyle,
	pub later_column_margin: f32,
}

impl WidgetStyle for RibbonButtonStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> RibbonButtonStyle {
	let disabled = args.classes.has_class(DISABLED);
	let hovered = args.state == WidgetState::Hovered && !disabled;
	RibbonButtonStyle {
		open: COLOR_5_DULLGRAY,
		corner_radius: CORNER_RADIUS,
		gap: ribbon_layout::PANEL_GAP,
		padding: floating_menu::frame().inner_margin,
		title: Frame::new().fill(COLOR_3_DARKGRAY).corner_radius(CORNER_RADIUS).inner_margin(TITLE_PADDING),
		title_text: TextVisuals {
			font_id: FontId::new(FONT_SIZE, family(true, false)),
			color: COLOR_E_NEARWHITE,
		},
		panel: Stroke::new(1., COLOR_4_DIMGRAY),
		stacks_padding: STACKS_PADDING,
		stack_padding: STACK_PADDING,
		divider: Stroke::new(1., COLOR_4_DIMGRAY),
		section_spacing: SECTION_SPACING,
		label: Frame::new().fill(COLOR_3_DARKGRAY).inner_margin(LABEL_PADDING),
		label_color: COLOR_B_LIGHTGRAY,
		entry: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: vec2(0., ribbon_layout::LINE_HEIGHT),
			gap: ENTRY_GAP,
			frame: Frame::new()
				.fill(if hovered { COLOR_5_DULLGRAY } else { Color32::TRANSPARENT })
				.corner_radius(CORNER_RADIUS)
				.inner_margin(ENTRY_PADDING),
			text_style: TextVisuals {
				font_id: FONT,
				color: if disabled { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE },
			},
			image_tint: COLOR_E_NEARWHITE,
		},
		later_column_margin: ribbon_layout::COLUMN_GAP,
	}
}

pub(crate) fn flex(_ui: &Ui, _button: &Props) -> FlexItem {
	FlexItem::fixed(SIZE as f32)
}

#[derive(Clone)]
struct Ribbon {
	highest_top: f32,
	lines: Vec<Vec<RibbonPanelLayout>>,
}

impl Ribbon {
	fn open(ui: &Ui, props: &Props, button: Rect) -> Self {
		let window = ui.ctx().content_rect();
		let scrolled = ui.stack().iter().any(|stack| stack.kind() == Some(UiKind::ScrollArea));
		let highest_top = if scrolled { ui.clip_rect().top() } else { window.top() } + TOP_PADDING;

		let layout = theme::style::<RibbonButtonStyle>(ui, &Classes::default(), WidgetState::Inactive).entry;
		let entry_width = |entry: &MenuListEntry| atoms::natural_size(ui, container(entry, &layout)).x.ceil();
		let max_width = WIDEST.min(window.right() - button.right() - HORIZONTAL_CHROME);
		let max_height = window.bottom() - highest_top - VERTICAL_CHROME;
		Self {
			highest_top,
			lines: layout_ribbon(&props.panels, entry_width, max_width, max_height),
		}
	}
}

pub(crate) struct RibbonButtonOutput {
	pub picked: Option<String>,
}

pub(crate) struct RibbonButton<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> RibbonButton<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui, start: &dyn Fn(&str) -> EditorCommand) -> RibbonButtonOutput {
		let Self { id, props } = self;
		let open_id = id.with("open");
		let mut ribbon: Option<Ribbon> = take_state(ui, open_id);

		let button = IconButton::new(props.icon.clone(), SIZE).disabled(props.disabled).tooltip_label(props.tooltip_label.clone());
		let background = ui.painter().add(Shape::Noop);
		let response = ui.add(icon_button::IconButton::new(id, &button));
		if ribbon.is_some() && response.hovered() {
			editor::frame(ui.ctx(), |frame| frame.tooltip = None);
		}
		if (floating_menu::spawner(ui, id, response.rect) || response.clicked()) && !props.disabled {
			ribbon = Some(Ribbon::open(ui, props, response.rect));
		}

		let mut picked = None;
		if let Some(shown) = &ribbon {
			let style = theme::style::<RibbonButtonStyle>(ui, &Classes::default(), WidgetState::Inactive);
			ui.painter().set(background, Shape::rect_filled(response.rect, style.corner_radius, style.open));

			let chrome = 2. * floating_menu::frame().stroke.width;
			let mut open = true;
			let mut entries = EntryDragOut { start, started: false };
			picked = FloatingMenu::new(id.with("ribbon"), response.rect, MenuType::Popover, MenuDirection::Right)
				.padding(0.)
				.highest_top(shown.highest_top)
				.hover_transfer(id)
				.hover_transfer_in_scope()
				.hover_transfer_delay(HOVER_TRANSFER_DELAY)
				.show_placed(ui, &mut open, |ui, placement| show_ribbon(ui, &mut entries, id, props, shown, &style, placement.room - chrome))
				.flatten();
			if !open || picked.is_some() || entries.started {
				ribbon = None;
			}
		}
		if let Some(ribbon) = ribbon {
			keep_state(ui, open_id, ribbon);
		}

		RibbonButtonOutput { picked }
	}
}

struct EntryDragOut<'a> {
	start: &'a dyn Fn(&str) -> EditorCommand,
	started: bool,
}

fn show_ribbon(ui: &mut Ui, entries: &mut EntryDragOut, id: Id, props: &Props, ribbon: &Ribbon, style: &RibbonButtonStyle, max_height: f32) -> Option<String> {
	let title = ui
		.ctx()
		.fonts_mut(|fonts| fonts.layout_job(text_label::job(props.label.clone(), style.title_text.font_id.clone(), style.title_text.color)));
	let title_size = vec2(title.size().y, title.size().x) + style.title.inner_margin.sum();

	let natural = |widths: &[f32]| widths.iter().sum::<f32>() + style.gap * widths.len().saturating_sub(1) as f32;
	let panel_widths: Vec<Vec<f32>> = ribbon
		.lines
		.iter()
		.map(|line| line.iter().map(|layout| panel_width(ui, &props.panels, layout, style)).collect())
		.collect();
	let lines_width = panel_widths.iter().map(|widths| natural(widths)).fold(0., f32::max);
	let line_heights: Vec<f32> = ribbon.lines.iter().map(|line| line.iter().map(|layout| layout.height).fold(0., f32::max)).collect();
	let height = natural(&line_heights).max(title_size.y);
	let grow = (height - natural(&line_heights)) / line_heights.len().max(1) as f32;
	let size = vec2(title_size.x + style.gap + lines_width, height);

	scrolling(ui, id.with("scroll"), size + style.padding.sum(), max_height, |ui| {
		let (rect, _) = ui.allocate_exact_size(size + style.padding.sum(), Sense::hover());
		let rect = rect - style.padding;
		paint_title(ui, Rect::from_min_size(rect.min, vec2(title_size.x, height.min(max_height - style.padding.sum().y))), title, style);

		let mut picked = None;
		let mut top = rect.min.y;
		for ((line, widths), line_height) in ribbon.lines.iter().zip(&panel_widths).zip(&line_heights) {
			let extra = (lines_width - natural(widths)) / widths.len().max(1) as f32;
			let mut left = rect.min.x + title_size.x + style.gap;
			for (layout, width) in line.iter().zip(widths) {
				let panel = Rect::from_min_size(pos2(left, top), vec2(width + extra, line_height + grow));
				if let Some(value) = show_panel(ui, entries, id, &props.panels, layout, panel, style) {
					picked = Some(value);
				}
				left = panel.right() + style.gap;
			}
			top += line_height + grow + style.gap;
		}
		picked
	})
}

fn scrolling<R>(ui: &mut Ui, id: Id, size: Vec2, max_height: f32, add_contents: impl FnOnce(&mut Ui) -> R) -> R {
	let room = vec2(size.x + Look::SCROLLABLE.thickness(ui), max_height.max(0.));
	let mut area_ui = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_size(ui.next_widget_position(), room)));
	let inner = scrollbar::show_area(&mut area_ui, id, Look::SCROLLABLE, [false, true], |area| area, add_contents).inner;
	ui.allocate_exact_size(area_ui.min_rect().size(), Sense::hover());
	inner
}

fn paint_title(ui: &Ui, rect: Rect, title: Arc<Galley>, style: &RibbonButtonStyle) {
	ui.painter().rect_filled(rect, style.title.corner_radius, style.title.fill);
	let top_left = rect.center() - title.size() / 2.;
	let text = TextShape::new(top_left, title, style.title_text.color).with_angle_and_anchor(-FRAC_PI_2, Align2::CENTER_CENTER);
	ui.painter().add(text);
}

fn stack_width(stack: &RibbonStack, first: bool, style: &RibbonButtonStyle) -> f32 {
	let divider = if first { 0. } else { style.divider.width };
	let gaps = style.later_column_margin * stack.column_widths.len().saturating_sub(1) as f32;
	divider + 2. * style.stack_padding + stack.column_widths.iter().sum::<f32>() + gaps
}

fn panel_width(ui: &Ui, panels: &[RibbonPanel], layout: &RibbonPanelLayout, style: &RibbonButtonStyle) -> f32 {
	let stacks: f32 = layout.stacks.iter().enumerate().map(|(index, stack)| stack_width(stack, index == 0, style)).sum();
	let label = panels.get(layout.panel).map_or(0., |panel| text_label::measure(ui, &panel.label) + style.label.inner_margin.sum().x);
	stacks.max(label) + 2. * style.panel.width
}

fn show_panel(ui: &Ui, entries: &mut EntryDragOut, id: Id, panels: &[RibbonPanel], layout: &RibbonPanelLayout, rect: Rect, style: &RibbonButtonStyle) -> Option<String> {
	let panel = panels.get(layout.panel)?;
	let inner = rect.shrink(style.panel.width);

	let label_height = text_label::LINE_HEIGHT + style.label.inner_margin.sum().y;
	let label = Rect::from_min_max(pos2(inner.min.x, inner.max.y - label_height), inner.max);
	let inner_radius = style.corner_radius.saturating_sub(style.panel.width as u8);
	let label_corners = CornerRadius {
		sw: inner_radius,
		se: inner_radius,
		..CornerRadius::ZERO
	};
	ui.painter().rect_filled(label, label_corners, style.label.fill);
	let label_top = pos2(label.center().x, label.min.y + style.label.inner_margin.topf());
	text_label::paint_line(ui, label_top, Align2::CENTER_TOP, &panel.label, style.label_color, None);
	ui.painter().rect_stroke(rect, style.corner_radius, style.panel, StrokeKind::Inside);

	let stacks = Rect::from_min_max(inner.min, pos2(inner.max.x, label.min.y));
	let padded = stacks.shrink2(vec2(0., style.stacks_padding));
	let mut picked = None;
	let mut left = stacks.min.x;
	for (index, stack) in layout.stacks.iter().enumerate() {
		let right = if index + 1 == layout.stacks.len() {
			stacks.max.x
		} else {
			left + stack_width(stack, index == 0, style)
		};
		let divider = if index == 0 { 0. } else { style.divider.width };
		if index > 0 {
			ui.painter().rect_filled(Rect::from_x_y_ranges(left..=left + divider, padded.y_range()), 0, style.divider.color);
		}
		let content = Rect::from_min_max(
			pos2(left + divider + style.stack_padding, stacks.min.y + style.stacks_padding),
			pos2(right - style.stack_padding, stacks.max.y - style.stacks_padding),
		);
		if let Some(value) = show_stack(ui, entries, id.with(("panel", layout.panel)), panel, stack, content, style) {
			picked = Some(value);
		}
		left = right;
	}
	picked
}

fn show_stack(ui: &Ui, entries: &mut EntryDragOut, id: Id, panel: &RibbonPanel, stack: &RibbonStack, content: Rect, style: &RibbonButtonStyle) -> Option<String> {
	let row_height = style.entry.min_size.y;
	let mut picked = None;
	let mut top = content.min.y;
	for (position, section) in stack.sections.iter().enumerate() {
		if position > 0 {
			top += style.section_spacing;
			ui.painter()
				.rect_filled(Rect::from_x_y_ranges(content.x_range(), top..=top + style.divider.width), 0, style.divider.color);
			top += style.divider.width + style.section_spacing;
		}
		let rows = section.rows.max(1);
		for (index, entry) in panel.entries.get(section.index).into_iter().flatten().enumerate() {
			let column = index / rows;
			let Some(&width) = stack.column_widths.get(column) else { continue };
			let left = content.min.x + stack.column_widths[..column].iter().sum::<f32>() + style.later_column_margin * column as f32;
			let rect = Rect::from_min_size(pos2(left, top + (index % rows) as f32 * row_height), vec2(width, row_height));
			let response = show_entry(ui, id.with(("entry", section.index, index)), entry, rect);
			let dragged_out = !entry.disabled && drag_out::offer(ui, &response, || (entries.start)(&entry.value));
			entries.started |= dragged_out;
			if response.clicked() && !dragged_out {
				picked = Some(entry.value.clone());
			}
		}
		top += section.rows as f32 * row_height;
	}
	picked
}

fn show_entry(ui: &Ui, id: Id, entry: &MenuListEntry, rect: Rect) -> Response {
	let response = ui.interact(rect, id, if entry.disabled { Sense::hover() } else { Sense::click() });
	let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
	let layout = theme::style::<RibbonButtonStyle>(ui, &Classes::default().with_class_if(DISABLED, entry.disabled), state).entry;

	let custom = container(entry, &layout).measure(ui, rect.size()).paint_at(ui, rect);
	if let Some(icon) = &entry.icon
		&& let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(ICON))
	{
		icon_label::paint(ui, icon, slot, layout.image_tint, false);
	}

	response.widget_info(|| WidgetInfo::labeled(Role::Button, !entry.disabled, &entry.label));
	response.on_hover_tooltip(|| TooltipContent::new(&entry.tooltip_label, &entry.tooltip_description, &None))
}

fn container<'a>(entry: &MenuListEntry, layout: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	if let Some(icon) = &entry.icon {
		container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(icon))));
	}
	container.push_right(text_label::line_atom(&entry.label, layout.text_style.font_id.clone(), layout.text_style.color));
	container
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::place;
	use egui::ScrollArea;
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::layout::utility_types::layout_widget::LayoutTarget;

	const BUTTON: Rect = Rect::from_min_max(pos2(0., 100.), pos2(32., 132.));

	struct Shown {
		button: Props,
		column_top: Option<f32>,
		picked: Vec<String>,
	}

	fn start(value: &str) -> EditorCommand {
		EditorCommand::WidgetValueUpdate {
			layout_target: LayoutTarget::NodeShelf,
			widget_id: 0,
			value: serde_json::from_value(serde_json::json!(value)).unwrap(),
			resend_widget: false,
		}
	}

	fn entry(value: &str) -> MenuListEntry {
		MenuListEntry::new(value).label(value)
	}

	fn entries(count: usize) -> Vec<MenuListEntry> {
		(1..=count).map(|number| entry(&format!("Entry {number}"))).collect()
	}

	fn category(panels: Vec<Vec<Vec<MenuListEntry>>>) -> Props {
		let panels = panels.into_iter().map(|entries| RibbonPanel { label: "Panel".into(), entries }).collect::<Vec<_>>();
		Props::new("NodeCategoryColor24px", "Color").panels(panels).tooltip_label("Color")
	}

	fn shown<'a>(window: Vec2, button: Props, column_top: Option<f32>) -> Harness<'a, Shown> {
		let mut harness = Harness::builder()
			.with_size(window)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				move |ui, shown: &mut Shown| {
					let button = &shown.button;
					let show = |ui: &mut Ui| place(ui, BUTTON, |ui| RibbonButton::new(Id::unique("ribbon button"), button).show(ui, &start)).picked;
					let picked = match shown.column_top {
						Some(top) => {
							let mut column = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(0., top), pos2(32., window.y))));
							ScrollArea::vertical().show(&mut column, show).inner
						}
						None => show(ui),
					};
					shown.picked.extend(picked);
				},
				Shown {
					button,
					column_top,
					picked: Vec::new(),
				},
			);
		harness.run();
		harness
	}

	fn open(window: Vec2, button: Props, column_top: Option<f32>) -> Harness<'static, Shown> {
		let mut harness = shown(window, button, column_top);
		harness.get_by_label("Color").click();
		harness.run();
		harness
	}

	fn menus(harness: &Harness<Shown>) -> Vec<Rect> {
		editor::frame(&harness.ctx, |frame| frame.floating_menus.clone())
	}

	fn title(harness: &Harness<Shown>) -> (Rect, Rect) {
		let titles = harness.output().shapes.iter().filter_map(|clipped| match &clipped.shape {
			Shape::Rect(rect) if rect.fill == COLOR_3_DARKGRAY => Some((rect.rect, clipped.clip_rect)),
			_ => None,
		});
		titles.min_by(|a, b| a.0.left().total_cmp(&b.0.left())).expect("the title is drawn")
	}

	fn drawn_open(harness: &Harness<Shown>) -> bool {
		harness
			.output()
			.shapes
			.iter()
			.any(|clipped| matches!(&clipped.shape, Shape::Rect(rect) if rect.rect == BUTTON && rect.fill == COLOR_5_DULLGRAY))
	}

	#[test]
	fn clicking_a_ribbon_button_opens_its_ribbon_to_the_right() {
		let harness = open(vec2(600., 500.), category(vec![vec![vec![entry("Alpha"), entry("Beta")]]]), None);
		assert_eq!(menus(&harness).len(), 1);
		assert!(menus(&harness)[0].left() > BUTTON.right(), "past the button");
		assert!(harness.query_by_label("Beta").is_some());
	}

	#[test]
	fn picking_an_entry_closes_the_ribbon_with_its_value() {
		let mut harness = open(vec2(600., 500.), category(vec![vec![vec![entry("Alpha"), entry("Beta")]]]), None);
		harness.get_by_label("Beta").click();
		harness.run();
		assert_eq!(harness.state().picked, ["Beta"]);
		assert!(menus(&harness).is_empty());
	}

	#[test]
	fn a_disabled_entry_is_not_picked() {
		let mut harness = open(vec2(600., 500.), category(vec![vec![vec![entry("Alpha"), entry("Beta").disabled(true)]]]), None);
		harness.get_by_label("Beta").click();
		harness.run();
		assert!(harness.state().picked.is_empty());
		assert_eq!(menus(&harness).len(), 1, "the ribbon stays open");
	}

	#[test]
	fn an_open_ribbon_button_is_drawn_open_and_offers_no_tooltip() {
		let mut harness = shown(vec2(600., 500.), category(vec![vec![entries(3)]]), None);
		harness.hover_at(BUTTON.center());
		harness.run();
		assert_eq!(editor::frame(&harness.ctx, |frame| frame.tooltip.clone()).map(|tooltip| tooltip.label), Some("Color".into()));
		harness.hover_at(pos2(300., 450.));
		harness.run();
		assert!(!drawn_open(&harness));

		harness.get_by_label("Color").click();
		harness.run();
		assert!(editor::frame(&harness.ctx, |frame| frame.tooltip.is_none()), "hovered while open");
		let title = pos2(menus(&harness)[0].left() + 16., BUTTON.center().y);
		harness.hover_at(title);
		harness.run();
		assert!(drawn_open(&harness), "while the pointer is over the ribbon's title");
	}

	#[test]
	fn a_ribbon_lays_its_panels_out_in_the_room_right_of_its_button() {
		let long = |count| (1..=count).map(|number| entry(&format!("A rather long entry label {number}"))).collect::<Vec<_>>();
		let button = || category(vec![vec![long(3)], vec![long(3)], vec![long(3)]]);
		let wide = menus(&open(vec2(1200., 500.), button(), None))[0];
		let narrow = menus(&open(vec2(500., 500.), button(), None))[0];
		assert!(narrow.right() <= 500. - 6., "{narrow:?}");
		assert!(narrow.height() > wide.height(), "the panels wrap into more lines");
	}

	#[test]
	fn a_ribbon_reaches_no_higher_than_just_below_the_top_of_its_scrolling_column() {
		assert_eq!(menus(&open(vec2(600., 500.), category(vec![vec![entries(8)]]), Some(60.)))[0].top(), 68.);
		assert_eq!(
			menus(&open(vec2(600., 500.), category(vec![vec![entries(8)]]), None))[0].top(),
			8.,
			"below the window's top outside a scrolling column"
		);
	}

	#[test]
	fn a_scrolling_ribbon_clips_at_its_border_with_its_padding_inside() {
		let harness = open(vec2(600., 120.), category(vec![vec![entries(30)]]), None);
		let (menu, (title, clip)) = (menus(&harness)[0], title(&harness));
		let frame = floating_menu::frame();
		assert_eq!((clip.top(), clip.bottom()), (menu.top() + frame.stroke.width, menu.bottom() - frame.stroke.width));
		assert_eq!(title.top(), clip.top() + frame.inner_margin.topf());
	}

	#[test]
	fn the_title_of_a_scrolling_ribbon_spans_only_the_height_in_view() {
		let (title, clip) = title(&open(vec2(600., 120.), category(vec![vec![entries(30)]]), None));
		assert_eq!(title.bottom(), clip.bottom() - floating_menu::frame().inner_margin.bottomf());
	}

	#[test]
	fn a_ribbon_taller_than_its_room_scrolls_within_the_window() {
		let menu = menus(&open(vec2(600., 120.), category(vec![vec![entries(30)]]), None))[0];
		assert_eq!((menu.top(), menu.bottom()), (8., 114.));
	}

	#[test]
	fn a_disabled_entry_offers_nothing_to_drag_out() {
		let mut harness = open(vec2(600., 500.), category(vec![vec![vec![entry("Alpha"), entry("Beta").disabled(true)]]]), None);
		harness.get_by_label("Beta").hover();
		harness.run();
		assert!(editor::frame(&harness.ctx, |frame| frame.drag_out.is_none()));
	}

	#[test]
	fn an_entry_dragged_out_closes_the_ribbon_without_picking_it_again() {
		let mut harness = open(vec2(600., 500.), category(vec![vec![vec![entry("Alpha"), entry("Beta")]]]), None);
		let beta = harness.get_by_label("Beta").rect().center();
		harness.drag_at(beta);
		harness.run();
		let offered = editor::frame(&harness.ctx, |frame| frame.drag_out.take()).expect("the pressed entry is offered");
		editor::frame(&harness.ctx, |frame| frame.dragged_out = Some(offered.id));
		harness.drop_at(beta);
		harness.run();
		assert!(menus(&harness).is_empty());
		assert!(harness.state().picked.is_empty());
	}
}
