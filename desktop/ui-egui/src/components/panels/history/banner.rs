use super::style::HistoryStyle;
use super::{BUTTON, LABEL, room, space};
use crate::components::layout::atoms;
use crate::components::layout::place;
use crate::components::widgets::buttons::text_button;
use crate::components::widgets::labels::text_label;
use egui::{Align2, Atom, AtomExt, ContainerAtom, Id, IdSalt, Rect, TextWrapMode, Ui, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::TextButton;
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;

pub(super) enum PreviewingClick {
	GoBack,
	BackToNow,
}

fn banner<'a>(style: &HistoryStyle, label_width: f32, button_widths: &[f32]) -> ContainerAtom<'a> {
	let layout = &style.banner;
	let mut container = ContainerAtom::new(()).gap(0.).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	let label_height = style.label_height;
	container.push_right(
		room(IdSalt::new(LABEL), move |room| vec2(label_width.min(room.x), label_height))
			.atom_shrink(true)
			.atom_align(Align2::LEFT_CENTER),
	);
	container.push_right(space(vec2(layout.gap, 0.)));
	container.push_right(Atom::grow());
	for (index, width) in button_widths.iter().enumerate() {
		if index > 0 {
			container.push_right(space(vec2(layout.gap + text_button::SIBLING_MARGIN, 0.)));
		}
		container.push_right(Atom::custom(IdSalt::new((BUTTON, index)), vec2(*width, style.widget_height)).atom_align(Align2::LEFT_CENTER));
	}
	container
}

pub(super) fn show_previewing_banner(ui: &mut Ui, id: Id, style: &HistoryStyle, collaborating: bool) -> Option<PreviewingClick> {
	let go_back = (!collaborating).then(|| TextButton::new("Go back to here").tooltip_description("Make this step current. The steps since stay as a branch. Editing while previewing does the same."));
	let back_to_now = TextButton::new("Back to now").tooltip_description("Show the current state again. Esc does the same.");

	let go_back_width = go_back.as_ref().map(|button| text_button::natural_width(ui, button, Default::default()));
	let back_to_now_width = text_button::natural_width(ui, &back_to_now, Default::default());
	let widths: Vec<f32> = go_back_width.into_iter().chain([back_to_now_width]).collect();
	let mut button_rects = show_banner_label(ui, id, style, "Previewing", &widths).into_iter();

	let mut clicked = None;
	if let Some(button) = &go_back
		&& let Some(button_rect) = button_rects.next()
		&& place(ui, button_rect, |ui| ui.add(text_button::TextButton::new(id.with("go_back"), button))).clicked()
	{
		clicked = Some(PreviewingClick::GoBack);
	}
	if let Some(button_rect) = button_rects.next()
		&& place(ui, button_rect, |ui| ui.add(text_button::TextButton::new(id.with("back_to_now"), &back_to_now))).clicked()
	{
		clicked = Some(PreviewingClick::BackToNow);
	}
	clicked
}

pub(super) fn show_following_banner(ui: &mut Ui, id: Id, style: &HistoryStyle) -> bool {
	let back_to_now = TextButton::new("Back to now").tooltip_description("List the steps leading to the current state again instead of this branch.");
	let width = text_button::natural_width(ui, &back_to_now, Default::default());
	let button_rects = show_banner_label(ui, id, style, "Viewing a branch", &[width]);
	button_rects
		.first()
		.is_some_and(|button_rect| place(ui, *button_rect, |ui| ui.add(text_button::TextButton::new(id.with("back_to_now"), &back_to_now))).clicked())
}

fn show_banner_label(ui: &mut Ui, id: Id, style: &HistoryStyle, text: &str, button_widths: &[f32]) -> Vec<Rect> {
	let rect = ui.max_rect();
	let parts = banner(style, text_label::measure(ui, text), button_widths).measure(ui, rect.size()).paint_at(ui, rect);
	if let Some(label) = atoms::custom_rect(&parts, IdSalt::new(LABEL)) {
		let label_rect = Rect::from_min_size(label.min, vec2(label.width().max(0.), label.height()));
		place(ui, label_rect, |ui| ui.add(text_label::TextLabel::new(id.with("label"), &TextLabel::new(text)).ellipsis(true)));
	}
	(0..button_widths.len()).filter_map(|index| atoms::custom_rect(&parts, IdSalt::new((BUTTON, index)))).collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::theme;
	use egui::class::Classes;
	use egui::pos2;
	use egui::widget_style::WidgetState;
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;

	#[test]
	fn the_previewing_banner_reports_which_button_was_clicked() {
		let mut harness = Harness::builder()
			.with_size(vec2(400., 100.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, clicks: &mut Vec<PreviewingClick>| {
					let style: HistoryStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
					let banner = Rect::from_min_size(pos2(0., 0.), vec2(400., 40.));
					clicks.extend(place(ui, banner, |ui| show_previewing_banner(ui, Id::unique("banner"), &style, false)));
				},
				Vec::new(),
			);
		harness.get_by_label("Go back to here").click();
		harness.run();
		harness.get_by_label("Back to now").click();
		harness.run();
		assert!(matches!(harness.state()[..], [PreviewingClick::GoBack, PreviewingClick::BackToNow]));
	}
}
