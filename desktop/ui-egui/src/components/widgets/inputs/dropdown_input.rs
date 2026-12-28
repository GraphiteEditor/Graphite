use crate::components::editor::{self, TooltipExt, keep_state, take_state};
use crate::components::floating_menus::menu_list::{self, MenuListProps, MenuSearch};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::floating_menu;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::components::widgets::widget_span;
use crate::stores::menu_search::MenuSearchReply;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::epaint::RoundedRect;
use egui::epaint::tessellator::path;
use egui::text::LayoutJob;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, AtomKind, Color32, ContainerAtom, Frame, Id, IdSalt, IntoSizedResult, Margin, Rect, Response, Role, Sense, Shape, SizedAtomKind, Stroke, TextWrapMode, Ui, Vec2, Widget,
	WidgetInfo, WidgetText, vec2,
};
use graphite_editor::messages::layout::utility_types::layout_widget::WidgetId;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{DropdownInput as Props, MenuListEntry};
use std::sync::Arc;

const MENU_MAX_HEIGHT: f32 = 400.;
const LABEL_MARGIN_LEFT: f32 = 8.;
const ICON_MARGIN_X: f32 = 8.;
const ARROW_ICON: &str = "DropdownArrow";
const ARROW_MARGIN_LEFT: f32 = 4.;
const ARROW_MARGIN_RIGHT: f32 = 2.;

const DISABLED: &str = "disabled";
const OPEN: &str = "open";
const ICON: &str = "icon";
const LABEL: &str = "label";
const ARROW: &str = "arrow";

#[derive(Clone, Debug)]
pub(crate) struct DropdownInputStyle {
	pub layout: AtomLayoutStyle,
	pub arrow_gap: f32,
	pub file_drop_outline: Stroke,
	pub file_drop_outline_radius: f32,
	pub file_drop_outline_reach: f32,
}

impl WidgetStyle for DropdownInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> DropdownInputStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (background, text) = colors(has, args.state == WidgetState::Hovered);
	let padding_left = if has(ICON) { ICON_MARGIN_X } else { LABEL_MARGIN_LEFT };
	DropdownInputStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: Vec2::ZERO,
			gap: ICON_MARGIN_X,
			frame: Frame::new().fill(background).corner_radius(2).inner_margin(Margin {
				left: padding_left as i8,
				right: ARROW_MARGIN_RIGHT as i8,
				..Margin::ZERO
			}),
			text_style: TextVisuals { font_id: FONT, color: text },
			image_tint: text,
		},
		arrow_gap: ARROW_MARGIN_LEFT,
		file_drop_outline: Stroke::new(1., COLOR_E_NEARWHITE),
		file_drop_outline_radius: 4.,
		file_drop_outline_reach: 4.,
	}
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Color32, Color32) {
	if has(DISABLED) {
		(COLOR_2_MILDBLACK, COLOR_8_UPPERGRAY)
	} else if hovered || has(OPEN) {
		(COLOR_4_DIMGRAY, COLOR_E_NEARWHITE)
	} else {
		(COLOR_1_NEARBLACK, COLOR_E_NEARWHITE)
	}
}

fn spacer<'a>(width: f32) -> Atom<'a> {
	Atom::default().atom_size(vec2(width, 0.))
}

fn container<'a>(icon: Option<&str>, label: Atom<'a>, style: &DropdownInputStyle) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let mut container = ContainerAtom::new(()).gap(0.).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	if let Some(icon) = icon {
		container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(icon))));
		container.push_right(spacer(layout.gap));
	}
	container.push_right(label);
	container.push_right(spacer(style.arrow_gap));
	container.push_right(Atom::custom(IdSalt::new(ARROW), Vec2::splat(icon_label::icon_size(ARROW_ICON))));
	container
}

fn label_job(label: &str, style: &AtomLayoutStyle) -> LayoutJob {
	text_label::job(label.to_string(), style.text_style.font_id.clone(), style.text_style.color)
}

fn natural_label<'a>(ui: &Ui, label: &str, style: &AtomLayoutStyle) -> Atom<'a> {
	let job = label_job(label, style);
	let size = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job.clone())).size();
	Atom::from(WidgetText::LayoutJob(Arc::new(job))).atom_size(vec2(size.x.ceil(), size.y))
}

fn label_slot<'a>() -> Atom<'a> {
	let kind = AtomKind::closure(|_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty { size: Some(args.available_size) },
	});
	kind.atom_id(IdSalt::new(LABEL)).atom_grow(true).atom_shrink(true)
}

fn paint_label(ui: &Ui, rect: Rect, label: &str, style: &AtomLayoutStyle) {
	let text = Atom::from(WidgetText::LayoutJob(Arc::new(label_job(label, style)))).atom_shrink(true);
	let line = ContainerAtom::new(text)
		.gap(0.)
		.align2(Align2::LEFT_CENTER)
		.wrap_mode(TextWrapMode::Truncate)
		.fallback_text_color(style.text_style.color);
	line.measure(ui, vec2(rect.width().max(1.), rect.height())).paint_at(ui, rect);
}

fn entry_icon(entry: Option<&MenuListEntry>) -> Option<&str> {
	entry.and_then(|entry| entry.icon.as_deref())
}

#[derive(Clone, Default)]
struct DropdownState {
	open: bool,
	was_open: bool,
	initial_selected_index: Option<u32>,
	previewed_index: Option<u32>,
	committed_entry: Option<String>,
	last_given: (Option<u32>, u64),
}

fn hold_id(widget_id: WidgetId) -> Id {
	Id::unique(("dropdown_held_width", widget_id.0))
}

fn entry_by_index(props: &Props, index: u32) -> Option<&MenuListEntry> {
	props.entries.iter().flatten().nth(index as usize)
}

fn entry_index(props: &Props, entry: &MenuListEntry) -> Option<u32> {
	let index = props.entries.iter().flatten().position(|candidate| candidate.value == entry.value).map(|index| index as u32);
	if index.is_none() {
		tracing::error!("Dropdown entry not found in entries: {:?}", entry.value);
	}
	index
}

fn given_active_entry(props: &Props) -> Option<&MenuListEntry> {
	props.selected_index.and_then(|index| entry_by_index(props, index))
}

fn box_width(ui: &Ui, entry: Option<&MenuListEntry>, placeholder: &str) -> f32 {
	let icon = entry_icon(entry);
	let classes = Classes::default().with_class_if(ICON, icon.is_some());
	let style = theme::style::<DropdownInputStyle>(ui, &classes, WidgetState::Inactive);
	let label = natural_label(ui, entry.map_or(placeholder, |entry| entry.label.as_str()), &style.layout);
	atoms::natural_size(ui, container(icon, label, &style)).x
}

fn natural_width(ui: &Ui, props: &Props) -> f32 {
	let cache_id = Id::unique(("dropdown_natural_width", props.entries_hash, props.draw_icon));
	if let Some(width) = ui.data(|data| data.get_temp::<f32>(cache_id)) {
		return width;
	}
	let width = menu_list::natural_width(ui, &props.entries, props.draw_icon);
	ui.data_mut(|data| data.insert_temp(cache_id, width));
	width
}

pub(crate) fn flex(ui: &Ui, widget_id: WidgetId, props: &Props) -> FlexItem {
	let any_menu_open = editor::last_frame(ui.ctx(), |last| last.open_dropdown_menus) > 0;
	let hold_id = hold_id(widget_id);

	let hugging = props.sized_to_selection || props.virtual_scrolling;
	let width = if hugging {
		box_width(ui, given_active_entry(props), &props.placeholder)
	} else {
		natural_width(ui, props)
	};

	let width = if props.virtual_scrolling && !props.sized_to_selection {
		width
	} else if !any_menu_open {
		if !props.sized_to_selection {
			ui.data_mut(|data| data.insert_temp(hold_id, width));
		}
		width
	} else {
		ui.data(|data| data.get_temp::<f32>(hold_id)).unwrap_or(width)
	};

	FlexItem::grow(width).with_sizing(&props.sizing)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum DropdownInputEvent {
	Preview(u32),
	Revert(u32),
	Commit(u32),
	FileDrop { name: String, data: Vec<u8> },
	Search(MenuSearch),
}

pub(crate) struct DropdownInputOutput {
	pub response: Response,
	pub events: Vec<DropdownInputEvent>,
}

pub(crate) struct DropdownInput<'a> {
	id: Id,
	widget_id: WidgetId,
	props: &'a Props,
	search_reply: Option<&'a MenuSearchReply>,
}

impl<'a> DropdownInput<'a> {
	pub(crate) fn new(id: Id, widget_id: WidgetId, props: &'a Props) -> Self {
		Self {
			id,
			widget_id,
			props,
			search_reply: None,
		}
	}

	pub(crate) fn search_reply(self, search_reply: Option<&'a MenuSearchReply>) -> Self {
		Self { search_reply, ..self }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> DropdownInputOutput {
		let Self { id, widget_id, props, search_reply } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let box_rect = widget_span::narrow_rect(rect, props.narrow);
		let mut events = Vec::new();

		let state_id = id.with("dropdown_state");
		let mut state: DropdownState = take_state(ui, state_id).unwrap_or_default();

		let response = ui.interact(box_rect, id, if props.disabled { Sense::hover() } else { Sense::click() });
		let clicked = floating_menu::spawner(ui, id, box_rect) || response.clicked();
		if clicked && !props.disabled {
			state.open = true;
		}

		if state.open {
			editor::frame(ui.ctx(), |frame| frame.open_dropdown_menus += 1);
		}
		if props.sized_to_selection && editor::last_frame(ui.ctx(), |last| last.open_dropdown_menus) == 0 {
			ui.data_mut(|data| data.insert_temp(hold_id(widget_id), rect.width()));
		}

		let given = (props.selected_index, props.entries_hash);
		if given != state.last_given {
			state.last_given = given;
			state.committed_entry = None;
		}
		let committed = state.committed_entry.as_ref().and_then(|value| props.entries.iter().flatten().find(|entry| &entry.value == value));
		let active_entry = committed.or_else(|| given_active_entry(props));
		let label = active_entry.map_or(&props.placeholder, |entry| &entry.label);

		let icon = entry_icon(active_entry);
		let classes = Classes::default()
			.with_class_if(DISABLED, props.disabled)
			.with_class_if(OPEN, state.open)
			.with_class_if(ICON, icon.is_some());
		let style = theme::style::<DropdownInputStyle>(ui, &classes, if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive });
		let color = style.layout.text_style.color;
		let custom = container(icon, label_slot(), &style).measure(ui, box_rect.size()).paint_at(ui, box_rect);
		if let Some(icon) = icon
			&& let Some(icon_rect) = atoms::custom_rect(&custom, IdSalt::new(ICON))
		{
			icon_label::paint(ui, icon, icon_rect, color, false);
		}
		if let Some(label_rect) = atoms::custom_rect(&custom, IdSalt::new(LABEL)) {
			paint_label(ui, label_rect, label, &style.layout);
		}
		if let Some(arrow_icon) = atoms::custom_rect(&custom, IdSalt::new(ARROW)) {
			icon_label::paint(ui, ARROW_ICON, arrow_icon, color, false);
		}

		let response = response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut));

		file_drop(ui, &mut events, rect, props, &style);

		if state.open && !state.was_open {
			state.initial_selected_index = props.selected_index;
		}
		let menu_props = MenuListProps {
			entries: &props.entries,
			entries_hash: props.entries_hash,
			active_entry,
			direction: MenuDirection::Bottom,
			max_height: Some(MENU_MAX_HEIGHT),
			draw_icon: props.draw_icon,
			scrollable_y: true,
			virtual_scrolling: props.virtual_scrolling,
			holds_value: true,
			widget_id: Some(widget_id),
			search_reply,
			..Default::default()
		};
		let output = menu_list::show(ui, id, box_rect, menu_props, &mut state.open);

		if let Some(entry) = output.preview {
			preview_entry(&mut events, props, &mut state, &entry);
		}
		if let Some(entry) = output.active_entry {
			commit_entry(&mut events, props, &mut state, &entry);
		}
		if let Some(search) = output.search {
			events.push(DropdownInputEvent::Search(search));
		}

		if !state.open && state.was_open {
			revert_preview(&mut events, &mut state);
			state.initial_selected_index = None;
		}
		state.was_open = state.open;

		keep_state(ui, state_id, state);

		response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, !props.disabled, label));
		DropdownInputOutput { response, events }
	}
}

impl Widget for DropdownInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

fn preview_entry(events: &mut Vec<DropdownInputEvent>, props: &Props, state: &mut DropdownState, entry: &MenuListEntry) {
	if state.initial_selected_index.is_none() {
		return;
	}
	let Some(index) = entry_index(props, entry) else { return };

	state.previewed_index = Some(index);
	events.push(DropdownInputEvent::Preview(index));
}

fn commit_entry(events: &mut Vec<DropdownInputEvent>, props: &Props, state: &mut DropdownState, entry: &MenuListEntry) {
	let Some(index) = entry_index(props, entry) else { return };

	revert_preview(events, state);

	state.committed_entry = Some(entry.value.clone());
	events.push(DropdownInputEvent::Commit(index));
}

fn revert_preview(events: &mut Vec<DropdownInputEvent>, state: &mut DropdownState) {
	if let (Some(previewed), Some(initial)) = (state.previewed_index, state.initial_selected_index)
		&& previewed != initial
	{
		events.push(DropdownInputEvent::Revert(initial));
	}
	state.previewed_index = None;
}

fn file_drop(ui: &Ui, events: &mut Vec<DropdownInputEvent>, rect: Rect, props: &Props, style: &DropdownInputStyle) {
	if !props.takes_file_drop || props.disabled {
		return;
	}
	let pointer_over = ui.input(|input| input.pointer.latest_pos()).is_some_and(|pointer| rect.contains(pointer));
	if !pointer_over {
		return;
	}

	if ui.input(|input| !input.raw.hovered_files.is_empty()) {
		let stroke = style.file_drop_outline;
		let half = stroke.width / 2.;
		let outline = rect.expand(style.file_drop_outline_reach - half);
		let mut points = Vec::new();
		path::rounded_rectangle(&mut points, RoundedRect::new(outline, style.file_drop_outline_radius - half));
		points.extend(points.first().copied());

		// Shown in full beside a dropdown at the edge of a row that cuts off what's too wide for it
		let mut painter = ui.painter().clone();
		painter.set_clip_rect(ui.clip_rect().expand2(vec2(style.file_drop_outline_reach, 0.)));
		painter.add(Shape::dashed_line(&points, stroke, 3., 3.));
	}

	let dropped = ui.input(|input| input.raw.dropped_files.first().cloned());
	if let Some(file) = dropped {
		let name = file.path().file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();
		match file.bytes() {
			Ok(data) => events.push(DropdownInputEvent::FileDrop { name, data }),
			Err(error) => tracing::error!("Failed to read the file dropped on a dropdown: {error}"),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> (Color32, Color32) {
		colors(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn colors_follow_the_cascade() {
		assert_eq!(classed(&[], false), (COLOR_1_NEARBLACK, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[], true), (COLOR_4_DIMGRAY, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[OPEN], false), (COLOR_4_DIMGRAY, COLOR_E_NEARWHITE));
		assert_eq!(classed(&[OPEN, DISABLED], true), (COLOR_2_MILDBLACK, COLOR_8_UPPERGRAY));
	}
}
