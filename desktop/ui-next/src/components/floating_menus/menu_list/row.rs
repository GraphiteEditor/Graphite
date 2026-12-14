use super::has_children;
use super::style::MenuListStyle;
use crate::components::layout::atoms;
use crate::components::widgets::labels::shortcut_label::{self, ShortcutStyle};
use crate::components::widgets::labels::{icon_label, text_label};
use crate::icons::{self, IconFill};
use egui::{Align2, Atom, AtomExt, ContainerAtom, IdSalt, Margin, Rect, TextWrapMode, Ui, Vec2, vec2};
use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;

const ICON: &str = "icon";
const SHORTCUT: &str = "shortcut";
const ANNOTATION: &str = "annotation";
const ARROW: &str = "arrow";

fn shown_shortcut(entry: &MenuListEntry) -> Option<&ActionShortcut> {
	entry.tooltip_shortcut.as_ref().filter(|shortcut| shortcut_label::has_keys(shortcut))
}

fn ends_in_arrow(entry: &MenuListEntry, shortcut: Option<&ActionShortcut>) -> bool {
	has_children(entry) || entry.annotation.is_empty() || shortcut.is_some()
}

fn push_with_margin<'a>(container: &mut ContainerAtom<'a>, margin: Margin, atom: Atom<'a>) {
	container.push_right(Atom::default().atom_size(vec2(margin.leftf(), 0.)));
	container.push_right(atom);
	container.push_right(Atom::default().atom_size(vec2(margin.rightf(), 0.)));
}

fn row_container<'a>(ui: &Ui, entry: &MenuListEntry, draw_icon: bool, style: &MenuListStyle, overflow: f32) -> ContainerAtom<'a> {
	let layout = &style.row;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}

	if draw_icon {
		push_with_margin(&mut container, style.icon_margin, Atom::custom(IdSalt::new(ICON), Vec2::splat(style.icon_size)));
	}
	let label = text_label::line_atom(&entry.label, layout.text_style.font_id.clone(), layout.text_style.color);
	push_with_margin(&mut container, style.label_margin, label);
	container.push_right(if overflow > 0. { Atom::default().atom_size(vec2(-overflow, 0.)) } else { Atom::grow() });

	let shortcut = shown_shortcut(entry);
	if let Some(shortcut) = shortcut {
		let size = vec2(shortcut_label::width(ui, shortcut, ShortcutStyle::MenuRow), shortcut_label::KEY_LABEL_HEIGHT);
		push_with_margin(&mut container, style.shortcut_margin, Atom::custom(IdSalt::new(SHORTCUT), size));
	} else if !entry.annotation.is_empty() {
		let size = atoms::natural_size(ui, annotation(entry, style));
		push_with_margin(&mut container, style.annotation_margin, Atom::custom(IdSalt::new(ANNOTATION), size));
	}
	if ends_in_arrow(entry, shortcut) {
		container.push_right(Atom::custom(IdSalt::new(ARROW), Vec2::splat(style.arrow_size)));
	}
	container
}

fn annotation<'a>(entry: &MenuListEntry, style: &MenuListStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	container.push_right(text_label::line_atom(&entry.annotation, style.annotation.font_id.clone(), style.annotation.color));
	container
}

fn row_width(ui: &Ui, entry: &MenuListEntry, draw_icon: bool, style: &MenuListStyle) -> f32 {
	atoms::natural_size(ui, row_container(ui, entry, draw_icon, style, 0.)).x
}

pub(super) fn rows_width<'e>(ui: &Ui, rows: impl IntoIterator<Item = &'e MenuListEntry>, draw_icon: bool, style: &MenuListStyle) -> f32 {
	rows.into_iter().map(|entry| row_width(ui, entry, draw_icon, style)).fold(0., f32::max) + style.row_margin.sum().x
}

pub(super) fn paint_row(ui: &Ui, rect: Rect, entry: &MenuListEntry, draw_icon: bool, style: &MenuListStyle) {
	let overflow = row_width(ui, entry, draw_icon, style) - rect.width();
	let custom = row_container(ui, entry, draw_icon, style, overflow).measure(ui, rect.size()).paint_at(ui, rect);
	let color = style.row.image_tint;

	if let Some(icon_rect) = atoms::custom_rect(&custom, IdSalt::new(ICON))
		&& let Some(icon) = entry.icon.as_deref().and_then(icons::icon)
	{
		let (fill, tint) = icon_label::fill(icon, color, false, true);
		icon_label::paint_sized(ui.painter(), icon.svg, icon_rect, fill, tint, 0);
	}

	if let Some(shortcut) = shown_shortcut(entry)
		&& let Some(shortcut_rect) = atoms::custom_rect(&custom, IdSalt::new(SHORTCUT))
	{
		shortcut_label::paint(ui, shortcut, shortcut_rect.left_center(), ShortcutStyle::MenuRow);
	}

	if has_children(entry)
		&& let Some(icon) = icons::icon("DropdownArrow")
		&& let Some(arrow) = atoms::custom_rect(&custom, IdSalt::new(ARROW))
	{
		icon_label::paint_sized(ui.painter(), icon.svg, arrow, IconFill::Tintable, color, 3);
	}

	if let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(ANNOTATION)) {
		annotation(entry, style).measure(ui, slot.size()).paint_at(ui, slot);
	}
}
