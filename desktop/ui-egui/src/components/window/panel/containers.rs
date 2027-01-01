use super::style::{SessionButtonStyle, TabBarStyle, TabStyle};
use super::{BODY, CLOSE, INPUT, SESSION, TAB, TAB_BAR, TEXT, TabLabel};
use crate::components::widgets::labels::text_label;
use egui::text::TextWrapping;
use egui::widget_style::{AtomLayoutStyle, TextVisuals};
use egui::{Align2, Atom, AtomExt, AtomKind, AtomPaintArgs, ContainerAtom, Direction, Galley, IdSalt, IntoSizedResult, SizedAtomKind, TextWrapMode, Ui, Vec2, vec2};
use std::sync::Arc;

fn spacer<'a>(width: f32) -> Atom<'a> {
	Atom::default().atom_size(vec2(width, 0.))
}

pub(super) fn slot<'a>(name: &'static str, height: Option<f32>) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty {
			size: Some(vec2(args.available_size.x, height.unwrap_or(args.available_size.y))),
		},
	})
	.atom_id(IdSalt::new(name))
	.atom_align(Align2::LEFT_TOP)
}

pub(super) fn layout<'a>(style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	match style.align2 {
		Some(align2) => container.align2(align2),
		None => container,
	}
}

pub(super) fn panel_column<'a>(bar: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut column = ContainerAtom::new(()).direction(Direction::TopDown).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	column.push_right(slot(TAB_BAR, Some(bar.min_size.y)));
	column.push_right(slot(BODY, None).atom_shrink(true));
	column
}

pub(super) fn tab_group<'a>(style: &TabBarStyle, tabs: &[Vec2]) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.tab_gap).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	for (index, size) in tabs.iter().enumerate() {
		container.push_right(Atom::custom(IdSalt::new((TAB, index)), *size).atom_align(Align2::LEFT_TOP));
	}
	container.push_right(spacer(style.end_space));
	container
}

pub(super) fn tab_container<'a>(style: &TabStyle, session: Option<&SessionButtonStyle>, close: bool, name: Atom<'a>) -> ContainerAtom<'a> {
	let mut container = layout(&style.layout);
	container.push_right(name);
	let mut close_margin = style.close_button_margin;
	if let Some(session) = session {
		container.push_right(spacer(session.margin));
		container.push_right(Atom::custom(IdSalt::new(SESSION), Vec2::splat(session.size)).atom_align(Align2::LEFT_CENTER));
		close_margin = session.margin;
	}
	if close {
		container.push_right(spacer(close_margin));
		container.push_right(Atom::custom(IdSalt::new(CLOSE), Vec2::splat(style.close_button)).atom_align(Align2::LEFT_CENTER));
	}
	container
}

pub(super) fn name_container<'a>(ui: &Ui, style: &TabStyle, label: &'a TabLabel, rename: Option<&str>) -> ContainerAtom<'a> {
	let text_style = &style.layout.text_style;
	let mut container = ContainerAtom::new(()).gap(0.).align2(Align2::LEFT_CENTER).wrap_mode(TextWrapMode::Extend);
	match rename {
		Some(text) => {
			container.push_right(rename_slot(vec2(measure(ui, text, text_style), style.rename_input_height)));
			if label.unsaved {
				container.push_right(spacer(measure(ui, "*", text_style)));
			}
		}
		None => {
			container.push_right(name_text(&label.name, text_style, style.layout.min_size.y));
			if label.unsaved {
				container.push_right(text_label::line_atom("*", text_style.font_id.clone(), text_style.color).atom_align(Align2::LEFT_CENTER));
			}
		}
	}
	container
}

fn rename_slot<'a>(natural: Vec2) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: natural,
		sized: SizedAtomKind::Empty {
			size: Some(vec2(natural.x.min(args.available_size.x.max(0.)), natural.y)),
		},
	})
	.atom_shrink(true)
	.atom_id(IdSalt::new(INPUT))
	.atom_align(Align2::LEFT_CENTER)
}

fn name_text<'a>(text: &'a str, style: &TextVisuals, height: f32) -> Atom<'a> {
	let style = style.clone();
	AtomKind::closure(move |ui, args| {
		let room = args.available_size.x.max(1.);
		let natural = line(ui, text, &style, None);
		let width = natural.size().x;
		let galley = if width > room { line(ui, text, &style, Some(room)) } else { natural };
		let color = style.color;
		IntoSizedResult {
			intrinsic_size: vec2(width, height),
			sized: SizedAtomKind::Paint {
				paint: Arc::new(move |ui: &Ui, args: AtomPaintArgs| {
					let rect = Align2::LEFT_CENTER.anchor_size(args.rect.left_center(), galley.size());
					ui.painter().galley(rect.min, galley.clone(), color);
				}),
				size: vec2(width.min(room), height),
			},
		}
	})
	.atom_shrink(true)
	.atom_id(IdSalt::new(TEXT))
	.atom_align(Align2::LEFT_TOP)
}

fn line(ui: &Ui, text: &str, style: &TextVisuals, max_width: Option<f32>) -> Arc<Galley> {
	let mut job = text_label::job(text.to_string(), style.font_id.clone(), style.color);
	if let Some(max_width) = max_width {
		job.wrap = TextWrapping::truncate_at_width(max_width);
	}
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
}

fn measure(ui: &Ui, text: &str, style: &TextVisuals) -> f32 {
	line(ui, text, style, None).size().x
}
