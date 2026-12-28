use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::floating_menus::menu_list::{self, MenuListProps, MenuSearch};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::floating_menu;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::components::widgets::widget_span;
use crate::stores::dropdown_menus;
use crate::stores::menu_search::MenuSearchReply;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::epaint::MarginF32;
use egui::widget_style::{AtomLayoutStyle, ButtonStyle, StyleArgs, TextVisuals, WidgetState};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, CornerRadius, Frame, Id, IdSalt, Margin, Rect, Response, Role, Sense, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, pos2};
use graphite_editor::messages::layout::utility_types::layout_widget::WidgetId;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::{MenuDirection, TextButton as Props};

pub(crate) const PADDING: f32 = 8.;
const ICON_MARGIN: f32 = 8.;
const MENU_MIN_WIDTH: f32 = 240.;
pub(crate) const SIBLING_MARGIN: f32 = 8.;

const EMPHASIZED: &str = "emphasized";
const FLUSH: &str = "flush";
const DISABLED: &str = "disabled";
const OPEN: &str = "open";
const TRANSPARENT: &str = "transparent";
const ERROR: &str = "error";
const FADED: &str = "faded";
const ICON: &str = "icon";

pub(crate) fn style(args: &StyleArgs<'_>) -> ButtonStyle {
	let hovered = args.state == WidgetState::Hovered || args.classes.has_class(OPEN);
	let (background, text) = colors(|class| args.classes.has_class(class), hovered);
	ButtonStyle {
		atom_layout: AtomLayoutStyle {
			align2: Some(Align2::CENTER_CENTER),
			min_size: Vec2::ZERO,
			gap: ICON_MARGIN,
			frame: Frame::new()
				.fill(background.unwrap_or(Color32::TRANSPARENT))
				.corner_radius(2)
				.inner_margin(Margin::symmetric(PADDING as i8, 0)),
			text_style: TextVisuals { font_id: FONT, color: text },
			image_tint: text,
		},
	}
}

fn layout_style(ui: &Ui, button: &Props, shape: TextButtonShape, state: WidgetState, open: bool) -> AtomLayoutStyle {
	let classes = Classes::default()
		.with_class_if(EMPHASIZED, button.emphasized)
		.with_class_if(FLUSH, button.flush)
		.with_class_if(DISABLED, button.disabled)
		.with_class_if(TRANSPARENT, shape.transparent)
		.with_class_if(ERROR, button.error)
		.with_class_if(FADED, shape.faded)
		.with_class_if(OPEN, open);
	let mut style = theme::style::<ButtonStyle>(ui, &classes, state).atom_layout;
	style.frame.corner_radius = shape.corner_radius;
	if shape.start_aligned {
		style.align2 = Some(Align2::LEFT_CENTER);
	}
	style
}

fn padding(style: &AtomLayoutStyle, shape: TextButtonShape) -> MarginF32 {
	MarginF32 {
		left: shape.padding_left,
		..style.frame.inner_margin.into()
	}
}

fn container<'a>(button: &Props, style: &AtomLayoutStyle, label_max_width: f32) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	if let Some(icon) = &button.icon {
		container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(icon))));
	}
	if !button.label.is_empty() {
		container.push_right(text_label::line_atom(&button.label, style.text_style.font_id.clone(), style.text_style.color).atom_max_width(label_max_width));
	}
	container
}

fn label_max_width(button: &Props, style: &AtomLayoutStyle, shape: TextButtonShape, content: Rect) -> f32 {
	let x = if shape.start_aligned { content.min.x } else { content.center().x - content.width() / 2. };
	let label_x = button.icon.as_ref().map_or(x, |icon| x + (icon_label::icon_size(icon) + style.gap));
	(content.max.x - label_x).max(1.)
}

pub(crate) fn natural_width(ui: &Ui, button: &Props, shape: TextButtonShape) -> f32 {
	let style = layout_style(ui, button, shape, WidgetState::Inactive, false);
	let padding = padding(&style, shape);
	padding.left + atoms::natural_size(ui, container(button, &style, f32::INFINITY)).x + padding.right
}

pub(crate) fn flex(ui: &Ui, button: &Props) -> FlexItem {
	FlexItem::hug(natural_width(ui, button, TextButtonShape::default())).with_sizing(&button.sizing)
}

pub(crate) struct TextButtonOutput {
	pub response: Response,
	pub selected_entry_value_path: Option<Vec<String>>,
	pub background: Option<Color32>,
	pub search: Option<MenuSearch>,
}

#[derive(Clone, Copy)]
pub(crate) struct TextButtonShape {
	pub corner_radius: CornerRadius,
	pub reach: (f32, f32),
	pub interactive: bool,
	pub start_aligned: bool,
	pub padding_left: f32,
	pub transparent: bool,
	pub faded: bool,
}

impl Default for TextButtonShape {
	fn default() -> Self {
		Self {
			corner_radius: CornerRadius::same(2),
			reach: (0., 0.),
			interactive: true,
			start_aligned: false,
			padding_left: PADDING,
			transparent: false,
			faded: false,
		}
	}
}

pub(crate) struct TextButton<'a> {
	id: Id,
	props: &'a Props,
	shape: TextButtonShape,
	search: Option<(WidgetId, Option<&'a MenuSearchReply>)>,
}

impl<'a> TextButton<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self {
			id,
			props,
			shape: TextButtonShape::default(),
			search: None,
		}
	}

	pub(crate) fn shape(self, shape: TextButtonShape) -> Self {
		Self { shape, ..self }
	}

	pub(crate) fn searchable(self, widget_id: WidgetId, reply: Option<&'a MenuSearchReply>) -> Self {
		Self {
			search: Some((widget_id, reply)),
			..self
		}
	}

	pub(crate) fn show(self, ui: &mut Ui) -> TextButtonOutput {
		let Self { id, props: button, shape, search } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let rect = widget_span::narrow_rect(rect, button.narrow);
		let has_menu = !button.menu_list_children.is_empty();
		let sense = if !shape.interactive || (button.disabled && !has_menu) { Sense::hover() } else { Sense::click() };
		let reach = Rect::from_min_max(pos2(rect.min.x - shape.reach.0, rect.min.y), pos2(rect.max.x + shape.reach.1, rect.max.y));
		let response = ui.interact(reach, id, sense);
		let pointer_on = response.hovered() && shape.interactive;

		let open_id = id.with("open");
		let mut open = take_state(ui, open_id).unwrap_or_default();
		if has_menu && (floating_menu::spawner(ui, id, rect) || response.clicked()) {
			open = true;
		}

		let keyboard_leads = has_menu && dropdown_menus::with(ui.ctx(), |menus| menus.menu_bar_keyboard_leads);
		let state = if pointer_on && !keyboard_leads { WidgetState::Hovered } else { WidgetState::Inactive };
		let style = layout_style(ui, button, shape, state, open);
		let text = style.text_style.color;
		let background = (style.frame.fill != Color32::TRANSPARENT).then_some(style.frame.fill);
		if let Some(background) = background {
			ui.painter().rect_filled(rect, style.frame.corner_radius, background);
		}

		let content = rect - padding(&style, shape);
		let fits = atoms::natural_size(ui, container(button, &style, f32::INFINITY)).x <= content.width();
		let mut row = container(button, &style, if fits { f32::INFINITY } else { label_max_width(button, &style, shape, content) });
		if !fits {
			row = row.align2(Align2::LEFT_CENTER);
		}
		let custom = row.measure(ui, Vec2::INFINITY).paint_at(ui, content);
		if let Some(icon) = &button.icon
			&& let Some(icon_rect) = atoms::custom_rect(&custom, IdSalt::new(ICON))
		{
			let shown = match &button.hover_icon {
				Some(hover_icon) if pointer_on && !button.disabled => hover_icon,
				_ => icon,
			};
			icon_label::paint(ui, shown, icon_rect, text, button.disabled);
		}

		let response = if shape.interactive {
			response.on_hover_tooltip(|| TooltipContent::new(&button.tooltip_label, &button.tooltip_description, &button.tooltip_shortcut))
		} else {
			response
		};

		let mut menu = menu_list::MenuListOutput::default();
		if has_menu {
			let props = MenuListProps {
				entries: &button.menu_list_children,
				entries_hash: button.menu_list_children_hash,
				direction: MenuDirection::Bottom,
				min_width: MENU_MIN_WIDTH,
				draw_icon: true,
				scrollable_y: true,
				arrow_keys_open_neighbor_menus: true,
				widget_id: search.map(|(widget_id, _)| widget_id),
				search_reply: search.and_then(|(_, reply)| reply),
				initial_search: button.menu_search.as_deref(),
				..Default::default()
			};
			menu = menu_list::show(ui, id, rect, props, &mut open);
		}
		keep_state(ui, open_id, open);

		response.widget_info(|| WidgetInfo::labeled(Role::Button, !button.disabled, &button.label));
		TextButtonOutput {
			response,
			selected_entry_value_path: menu.selected_entry_value_path,
			background,
			search: menu.search,
		}
	}
}

impl Widget for TextButton<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Option<Color32>, Color32) {
	let disabled = has(DISABLED);
	let hover = || (hovered && !disabled).then_some(COLOR_5_DULLGRAY);
	let (background, text) = if has(FLUSH) {
		(hover(), if disabled { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE })
	} else if has(EMPHASIZED) {
		let background = if disabled {
			COLOR_8_UPPERGRAY
		} else if hovered {
			COLOR_F_WHITE
		} else {
			COLOR_E_NEARWHITE
		};
		(Some(background), COLOR_2_MILDBLACK)
	} else if disabled {
		(Some(COLOR_4_DIMGRAY), COLOR_8_UPPERGRAY)
	} else if hovered {
		(Some(COLOR_6_LOWERGRAY), COLOR_F_WHITE)
	} else {
		(Some(COLOR_4_DIMGRAY), COLOR_E_NEARWHITE)
	};
	let text = if has(ERROR) {
		COLOR_ERROR_RED
	} else if has(FADED) && !hovered {
		COLOR_8_UPPERGRAY
	} else {
		text
	};
	(if has(TRANSPARENT) { hover() } else { background }, text)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> (Option<Color32>, Color32) {
		colors(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn colors_follow_the_cascade() {
		assert_eq!(classed(&[DISABLED], true), (Some(COLOR_4_DIMGRAY), COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[EMPHASIZED, DISABLED], false), (Some(COLOR_8_UPPERGRAY), COLOR_2_MILDBLACK));
		assert_eq!(classed(&[EMPHASIZED], true), (Some(COLOR_F_WHITE), COLOR_2_MILDBLACK));
		assert_eq!(classed(&[EMPHASIZED, FLUSH], true), (Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[FLUSH, DISABLED], true), (None, COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[TRANSPARENT], true), (Some(COLOR_5_DULLGRAY), COLOR_F_WHITE));
		assert_eq!(classed(&[FLUSH, FADED], false), (None, COLOR_8_UPPERGRAY));
		assert_eq!(classed(&[FLUSH, FADED], true), (Some(COLOR_5_DULLGRAY), COLOR_E_NEARWHITE));
		assert_eq!(classed(&[FLUSH, FADED, ERROR], false), (None, COLOR_ERROR_RED));
	}
}
