use super::style::{HistoryChipStyle, chip_look};
use super::text::{galley_atom, layout_text};
use super::{MARKER, REMOVE, TAG};
use crate::components::editor::TooltipExt;
use crate::components::layout::atoms;
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::stores::tooltip::TooltipContent;
use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Atom, AtomExt, ContainerAtom, CursorIcon, CustomRects, Frame, Galley, Id, IdSalt, Rect, Response, Role, Sense, TextWrapMode, Ui, UiBuilder, Vec2, Widget, WidgetInfo, vec2};
use std::sync::Arc;

pub(super) struct TextFieldOutput {
	pub(super) committed: Option<String>,
	pub(super) closed: bool,
	pub(super) editing: bool,
}

pub(super) fn show_text_field(ui: &mut Ui, id: Id, value: &str, placeholder: &str, narrow: bool, focus: bool, tooltip: TooltipContent) -> TextFieldOutput {
	let output = field_input::FieldInput::new(
		id,
		FieldInputProps {
			value,
			editing_value: Some(value),
			placeholder: Some(placeholder),
			narrow,
			select_all: true,
			focus,
			tooltip,
			..Default::default()
		},
	)
	.show(ui);
	TextFieldOutput {
		committed: output.text_changed.filter(|text| text != value),
		closed: output.text_change_canceled,
		editing: output.editing,
	}
}

fn chip<'a>(style: &HistoryChipStyle, text: Arc<Galley>) -> ContainerAtom<'a> {
	chip_around(style, galley_atom(text, style.line_height))
}

fn chip_around<'a>(style: &HistoryChipStyle, text: Atom<'a>) -> ContainerAtom<'a> {
	let mut chip = ContainerAtom::new(())
		.frame(style.frame)
		.gap(style.gap)
		.align2(Align2::LEFT_TOP)
		.fallback_text_color(style.text.color)
		.wrap_mode(TextWrapMode::Extend);
	chip.push_right(text);
	chip
}

fn paint_clipped(ui: &mut Ui, container: ContainerAtom<'_>, rect: Rect) -> CustomRects {
	let mut clipped = ui.new_child(UiBuilder::new().max_rect(rect));
	clipped.shrink_clip_rect(rect);
	container.measure(&clipped, rect.size()).paint_at(&clipped, rect)
}

pub(super) struct Chip<'a> {
	id: Id,
	label: &'a str,
	tooltip: &'a str,
	tooltip_description: &'a str,
}

impl<'a> Chip<'a> {
	pub(super) fn new(id: Id, label: &'a str, tooltip: &'a str) -> Self {
		Self {
			id,
			label,
			tooltip,
			tooltip_description: "",
		}
	}

	pub(super) fn tooltip_description(mut self, tooltip_description: &'a str) -> Self {
		self.tooltip_description = tooltip_description;
		self
	}
}

impl Widget for Chip<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self {
			id,
			label,
			tooltip,
			tooltip_description,
		} = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::click());
		let hovered = response.hovered();
		let style = chip_look(ui, None, hovered);
		let text = &style.text;
		let galley = layout_text(
			ui,
			&[(label, text.font_id.clone(), text.color)],
			style.line_height,
			Some((rect.width() - style.frame.inner_margin.sum().x).max(1.)),
		);
		paint_clipped(ui, chip(&style, galley), rect);
		if hovered {
			ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
		}
		response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
		response.on_hover_tooltip(|| TooltipContent::new(tooltip, tooltip_description, &None))
	}
}

pub(super) fn chip_size(ui: &Ui, label: &str) -> Vec2 {
	let style = chip_look(ui, None, false);
	atoms::natural_size(ui, chip(&style, layout_text(ui, &[(label, style.text.font_id.clone(), style.text.color)], style.line_height, None)))
}

fn marker<'a>(ui: &Ui, style: &HistoryChipStyle, text: &str) -> ContainerAtom<'a> {
	chip(style, layout_text(ui, &[(text, style.text.font_id.clone(), style.text.color)], style.line_height, None))
}

pub(super) fn paint_marker(ui: &mut Ui, rect: Rect, text: &str) {
	let marker = marker(ui, &chip_look(ui, Some(MARKER), false), text);
	paint_clipped(ui, marker, rect);
}

pub(super) fn marker_size(ui: &Ui, text: &str) -> Vec2 {
	atoms::natural_size(ui, marker(ui, &chip_look(ui, Some(MARKER), false), text))
}

fn tag<'a>(ui: &Ui, style: &HistoryChipStyle, tag: &str, max_width: f32) -> ContainerAtom<'a> {
	let mut remove = ContainerAtom::new(())
		.frame(Frame::new().inner_margin(style.remove_padding))
		.align2(Align2::LEFT_CENTER)
		.fallback_text_color(style.remove.color)
		.wrap_mode(TextWrapMode::Extend);
	remove.push_right(galley_atom(
		layout_text(ui, &[("×", style.remove.font_id.clone(), style.remove.color)], style.line_height, None),
		style.line_height,
	));

	let text = layout_text(ui, &[(tag, style.text.font_id.clone(), style.text.color)], style.line_height, None);
	let room = (max_width - style.frame.total_margin().sum().x - style.gap - atoms::natural_size(ui, remove.clone()).x).max(1.);
	let mut container = if text.size().x <= room {
		chip(style, text)
	} else {
		let mut job = LayoutJob::clone(&text.job);
		job.wrap = TextWrapping::wrap_at_width(room);
		let wrapped = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
		let height = wrapped.size().y;
		chip_around(style, galley_atom(wrapped, height).atom_size(vec2(room, height)))
	};
	container.push_right(Atom::container(remove).atom_id(IdSalt::new(REMOVE)).atom_align(Align2::LEFT_CENTER));
	container
}

pub(super) struct Tag<'a> {
	id: Id,
	text: &'a str,
	max_width: f32,
}

impl<'a> Tag<'a> {
	pub(super) fn new(id: Id, text: &'a str, max_width: f32) -> Self {
		Self { id, text, max_width }
	}
}

impl Widget for Tag<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, text, max_width } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let tag = tag(ui, &chip_look(ui, Some(TAG), false), text, max_width);
		let parts = paint_clipped(ui, tag, rect);
		let remove = atoms::custom_rect(&parts, IdSalt::new(REMOVE)).unwrap_or(Rect::NOTHING);
		let response = ui.interact(remove, id, Sense::click());
		if response.hovered() {
			ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
		}
		response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Remove the tag {text}")));
		response.on_hover_tooltip(|| TooltipContent::new("Remove the tag", "", &None))
	}
}

pub(super) fn tag_size(ui: &Ui, text: &str, max_width: f32) -> Vec2 {
	atoms::natural_size(ui, tag(ui, &chip_look(ui, Some(TAG), false), text, max_width))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::place;
	use crate::theme;
	use egui::{Pos2, pos2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;

	#[derive(Default)]
	struct Clicks {
		chip: usize,
		tag: usize,
	}

	fn chip_and_tag<'a>() -> Harness<'a, Clicks> {
		Harness::builder()
			.with_size(vec2(300., 100.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, clicks: &mut Clicks| {
					let chip = Rect::from_min_size(pos2(10., 10.), vec2(60., 20.));
					if place(ui, chip, |ui| ui.add(Chip::new(Id::unique("chip"), "Name", "Name this step"))).clicked() {
						clicks.chip += 1;
					}
					let tag = Rect::from_min_size(pos2(10., 50.), tag_size(ui, "v1", f32::INFINITY));
					if place(ui, tag, |ui| ui.add(Tag::new(Id::unique("tag"), "v1", f32::INFINITY))).clicked() {
						clicks.tag += 1;
					}
				},
				Clicks::default(),
			)
	}

	#[test]
	fn clicking_a_chip_reports_a_click() {
		let mut harness = chip_and_tag();
		harness.get_by_label("Name").click();
		harness.run();
		assert_eq!((harness.state().chip, harness.state().tag), (1, 0));
	}

	#[test]
	fn clicking_the_cross_of_a_tag_reports_a_click() {
		let mut harness = chip_and_tag();
		harness.get_by_label("Remove the tag v1").click();
		harness.run();
		assert_eq!((harness.state().chip, harness.state().tag), (0, 1));
	}

	#[test]
	fn a_wrapped_tag_has_room_for_all_its_lines_at_a_fractional_scale() {
		let mut harness = Harness::builder()
			.with_size(vec2(300., 200.))
			.with_pixels_per_point(1.25)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, sizes: &mut [Vec2; 2]| {
					let text = "Several words ".repeat(12);
					let style = chip_look(ui, Some(TAG), false);
					let size = tag_size(ui, &text, 100.);
					let text_width = size.x - tag_size(ui, "", f32::INFINITY).x;
					let mut job = LayoutJob::simple(text, style.text.font_id.clone(), style.text.color, text_width);
					job.sections[0].format.line_height = Some(style.line_height);
					*sizes = [size, ui.ctx().fonts_mut(|fonts| fonts.layout_job(job)).size()];
				},
				[Vec2::ZERO; 2],
			);
		harness.run();
		let [tag, text] = *harness.state();
		assert!(tag.y >= text.y, "{tag:?} for {text:?}");
	}

	#[test]
	fn a_wide_tag_wraps_to_keep_its_cross_within_its_room() {
		const TOP_LEFT: Pos2 = pos2(10., 10.);
		const ROOM: f32 = 100.;

		for text in ["Before the client's changes to the logo", "beforetheclientschangestothelogo"] {
			let mut harness = Harness::builder()
				.with_size(vec2(300., 100.))
				.with_context_setup(|ctx| {
					ctx.set_fonts(theme::font_definitions());
					theme::register(ctx);
				})
				.build_ui_state(
					|ui, size: &mut Vec2| {
						*size = tag_size(ui, text, ROOM);
						place(ui, Rect::from_min_size(TOP_LEFT, *size), |ui| ui.add(Tag::new(Id::unique("tag"), text, ROOM)));
					},
					Vec2::ZERO,
				);
			harness.run();

			let size = *harness.state();
			assert!((size.x - ROOM).abs() < 0.1 && size.y >= 28., "{size:?}");
			let cross = harness.get_by_label(&format!("Remove the tag {text}")).rect();
			assert!(Rect::from_min_size(TOP_LEFT, size).expand(0.1).contains_rect(cross), "{cross:?}");
		}
	}
}
