use super::has_children;
use super::style::MenuListStyle;
use crate::components::layout::atoms;
use crate::components::widgets::labels::shortcut_label::{self, ShortcutStyle};
use crate::components::widgets::labels::{icon_label, text_label};
use crate::icons::{self, IconFill};
use egui::text::{LayoutJob, TextFormat};
use egui::widget_style::TextVisuals;
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, IdSalt, Margin, Rect, TextWrapMode, Ui, Vec2, WidgetText, vec2};
use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;
use std::sync::Arc;

const ICON: &str = "icon";
const SHORTCUT: &str = "shortcut";
const ANNOTATION: &str = "annotation";
const ARROW: &str = "arrow";

const SYNTHETIC_BOLD_OFFSET: f32 = 0.5;

#[derive(Clone, Copy, Default)]
pub(super) struct Found<'a> {
	pub breadcrumb: Option<&'a str>,
	pub label_matches: &'a [u32],
	pub keyword: Option<&'a str>,
	pub keyword_matches: &'a [u32],
}

fn shown_shortcut(entry: &MenuListEntry) -> Option<&ActionShortcut> {
	entry.tooltip_shortcut.as_ref().filter(|shortcut| shortcut_label::has_keys(shortcut))
}

fn shown_annotation<'t>(entry: &'t MenuListEntry, found: Found<'t>) -> (&'t str, &'t [u32]) {
	found.keyword.map_or((&entry.annotation, &[]), |keyword| (keyword, found.keyword_matches))
}

fn ends_in_arrow(entry: &MenuListEntry, shortcut: Option<&ActionShortcut>, annotation: &str) -> bool {
	has_children(entry) || annotation.is_empty() || shortcut.is_some()
}

fn push_with_margin<'a>(container: &mut ContainerAtom<'a>, margin: Margin, atom: Atom<'a>) {
	container.push_right(Atom::default().atom_size(vec2(margin.leftf(), 0.)));
	container.push_right(atom);
	container.push_right(Atom::default().atom_size(vec2(margin.rightf(), 0.)));
}

fn row_container<'a>(ui: &Ui, entry: &MenuListEntry, found: Found, draw_icon: bool, style: &MenuListStyle, overflow: f32) -> ContainerAtom<'a> {
	let layout = &style.row;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}

	if draw_icon {
		push_with_margin(&mut container, style.icon_margin, Atom::custom(IdSalt::new(ICON), Vec2::splat(style.icon_size)));
	}
	if let Some(breadcrumb) = found.breadcrumb {
		let atom = text_label::line_atom(breadcrumb, style.breadcrumb.font_id.clone(), style.breadcrumb.color);
		push_with_margin(&mut container, style.breadcrumb_margin, atom);
	}
	let label = if found.label_matches.is_empty() {
		text_label::line_atom(&entry.label, layout.text_style.font_id.clone(), layout.text_style.color)
	} else {
		Atom::from(WidgetText::LayoutJob(Arc::new(match_job(&entry.label, found.label_matches, &layout.text_style, &style.search_match))))
	};
	push_with_margin(&mut container, style.label_margin, label);
	container.push_right(if overflow > 0. { Atom::default().atom_size(vec2(-overflow, 0.)) } else { Atom::grow() });

	let shortcut = shown_shortcut(entry).filter(|_| found.keyword.is_none());
	let (annotation_text, annotation_matches) = shown_annotation(entry, found);
	if let Some(shortcut) = shortcut {
		let size = vec2(shortcut_label::width(ui, shortcut, ShortcutStyle::MenuRow), shortcut_label::KEY_LABEL_HEIGHT);
		push_with_margin(&mut container, style.shortcut_margin, Atom::custom(IdSalt::new(SHORTCUT), size));
	} else if !annotation_text.is_empty() {
		let size = atoms::natural_size(ui, annotation(annotation_text, annotation_matches, style));
		push_with_margin(&mut container, style.annotation_margin, Atom::custom(IdSalt::new(ANNOTATION), size));
	}
	if ends_in_arrow(entry, shortcut, annotation_text) {
		container.push_right(Atom::custom(IdSalt::new(ARROW), Vec2::splat(style.arrow_size)));
	}
	container
}

fn search_match_runs<'t>(text: &'t str, matches: &[u32]) -> Vec<(&'t str, bool)> {
	let mut runs: Vec<(usize, bool)> = Vec::new();
	for (position, (start, _)) in text.char_indices().enumerate() {
		let matched = matches.contains(&(position as u32));
		if runs.last().is_none_or(|(_, previous)| *previous != matched) {
			runs.push((start, matched));
		}
	}
	let ends = runs.iter().skip(1).map(|(start, _)| *start).chain([text.len()]);
	runs.iter().zip(ends).map(|((start, matched), end)| (&text[*start..end], *matched)).collect()
}

fn match_job(label: &str, matches: &[u32], text: &TextVisuals, matched: &TextVisuals) -> LayoutJob {
	let mut job = text_label::job(String::new(), text.font_id.clone(), text.color);
	let format = job.sections.remove(0).format;
	for (run, is_matched) in search_match_runs(label, matches) {
		let TextVisuals { font_id, color } = if is_matched { matched } else { text }.clone();
		job.append(run, 0., TextFormat { font_id, color, ..format.clone() });
	}
	job
}

fn keyword_match(style: &MenuListStyle) -> TextVisuals {
	TextVisuals {
		font_id: style.keyword_match.clone(),
		..style.annotation.clone()
	}
}

fn annotation<'a>(text: &str, matches: &[u32], style: &MenuListStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	container.push_right(if matches.is_empty() {
		text_label::line_atom(text, style.annotation.font_id.clone(), style.annotation.color)
	} else {
		Atom::from(WidgetText::LayoutJob(Arc::new(match_job(text, matches, &style.annotation, &keyword_match(style)))))
	});
	container
}

fn row_width(ui: &Ui, entry: &MenuListEntry, found: Found, draw_icon: bool, style: &MenuListStyle) -> f32 {
	atoms::natural_size(ui, row_container(ui, entry, found, draw_icon, style, 0.)).x
}

pub(super) fn rows_width<'e>(ui: &Ui, rows: impl IntoIterator<Item = (&'e MenuListEntry, Found<'e>)>, draw_icon: bool, style: &MenuListStyle) -> f32 {
	rows.into_iter().map(|(entry, found)| row_width(ui, entry, found, draw_icon, style)).fold(0., f32::max) + style.row_margin.sum().x
}

pub(super) fn paint_row(ui: &Ui, rect: Rect, entry: &MenuListEntry, found: Found, draw_icon: bool, style: &MenuListStyle) {
	let overflow = row_width(ui, entry, found, draw_icon, style) - rect.width();
	let custom = row_container(ui, entry, found, draw_icon, style, overflow).measure(ui, rect.size()).paint_at(ui, rect);
	let color = style.row.image_tint;

	// Drawn again slightly to the side, as browsers do for a typeface without a bold weight
	if style.synthesize_bold && !found.label_matches.is_empty() {
		let mut matches_only = style.clone();
		matches_only.row.frame.fill = Color32::TRANSPARENT;
		matches_only.row.text_style.color = Color32::TRANSPARENT;
		let shifted = rect.translate(vec2(SYNTHETIC_BOLD_OFFSET, 0.));
		row_container(ui, entry, found, draw_icon, &matches_only, overflow).measure(ui, rect.size()).paint_at(ui, shifted);
	}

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
		let (text, matches) = shown_annotation(entry, found);
		annotation(text, matches, style).measure(ui, slot.size()).paint_at(ui, slot);
	}
}

#[cfg(test)]
mod tests {
	use super::super::tests::themed;
	use super::*;
	use crate::theme;
	use egui::class::Classes;
	use egui::widget_style::WidgetState;
	use egui::{Pos2, pos2};
	use serde_json::json;

	const BY_KEYWORD: Found = Found {
		breadcrumb: None,
		label_matches: &[],
		keyword: Some("Combine"),
		keyword_matches: &[0, 1],
	};

	fn slot(ui: &Ui, entry: &MenuListEntry, found: Found, slot: &'static str) -> Option<Rect> {
		let style = theme::style::<MenuListStyle>(ui, &Classes::default(), WidgetState::Inactive);
		let rect = Rect::from_min_max(Pos2::ZERO, pos2(400., 20.));
		let custom = row_container(ui, entry, found, false, &style, 0.).measure(ui, rect.size()).paint_at(ui, rect);
		atoms::custom_rect(&custom, IdSalt::new(slot))
	}

	fn with_shortcut(entry: MenuListEntry) -> MenuListEntry {
		let shortcut = serde_json::from_value(json!({ "shortcut": [{ "key": "KeyA", "label": "A" }] })).unwrap();
		entry.tooltip_shortcut(shortcut)
	}

	#[test]
	fn matched_positions_split_text_into_runs_counted_in_code_points() {
		assert_eq!(search_match_runs("Blur", &[]), [("Blur", false)]);
		assert_eq!(search_match_runs("Blur", &[0, 1, 3]), [("Bl", true), ("u", false), ("r", true)]);
		assert_eq!(search_match_runs("Flächen › Öl", &[2, 10]), [("Fl", false), ("ä", true), ("chen › ", false), ("Ö", true), ("l", false)]);
		assert_eq!(search_match_runs("", &[0]), []);
	}

	#[test]
	fn a_search_result_shows_its_matched_letters_bold() {
		themed(|ui| {
			let style = theme::style::<MenuListStyle>(ui, &Classes::default(), WidgetState::Inactive);
			let job = match_job("Merge", &[0, 3], &style.row.text_style, &style.search_match);
			let bold = |section: &egui::text::LayoutSection| section.format.font_id.family == theme::family(true, false);
			let text = |section: &egui::text::LayoutSection| &job.text[section.byte_range.start.0..section.byte_range.end.0];
			let runs: Vec<_> = job.sections.iter().map(|section| (text(section), bold(section))).collect();
			assert_eq!(runs, [("M", true), ("er", false), ("g", true), ("e", false)]);
		});
	}

	#[test]
	fn a_result_found_by_a_keyword_shows_it_in_place_of_its_shortcut_or_annotation() {
		themed(|ui| {
			let entry = with_shortcut(MenuListEntry::new("merge").label("Merge"));
			assert!(slot(ui, &entry, Found::default(), SHORTCUT).is_some());
			assert!(slot(ui, &entry, BY_KEYWORD, SHORTCUT).is_none());
			assert!(slot(ui, &entry, BY_KEYWORD, ANNOTATION).is_some());

			let entry = MenuListEntry::new("merge").label("Merge").annotation("Note");
			assert_eq!(shown_annotation(&entry, Found::default()), ("Note", &[][..]));
			assert_eq!(shown_annotation(&entry, BY_KEYWORD), ("Combine", &[0, 1][..]));
		});
	}

	#[test]
	fn a_result_found_by_a_keyword_has_no_arrow_spacer() {
		themed(|ui| {
			let entry = MenuListEntry::new("merge").label("Merge");
			assert!(slot(ui, &entry, Found::default(), ARROW).is_some());
			assert!(slot(ui, &entry, BY_KEYWORD, ARROW).is_none());
			assert!(slot(ui, &with_shortcut(entry.clone()), BY_KEYWORD, ARROW).is_none());
			let parent = entry.children(vec![vec![MenuListEntry::new("child")]]);
			assert!(slot(ui, &parent, BY_KEYWORD, ARROW).is_some(), "a submenu's arrow stays");
		});
	}

	#[test]
	fn a_keyword_is_dimmed_with_its_matched_letters_bold() {
		themed(|ui| {
			let style = theme::style::<MenuListStyle>(ui, &Classes::default(), WidgetState::Inactive);
			let job = match_job("Combine", &[0, 1], &style.annotation, &keyword_match(&style));
			let bold: Vec<_> = job.sections.iter().map(|section| section.format.font_id.family == theme::family(true, false)).collect();
			assert_eq!(bold, [true, false]);
			assert!(job.sections.iter().all(|section| section.format.color == style.annotation.color));
		});
	}
}
