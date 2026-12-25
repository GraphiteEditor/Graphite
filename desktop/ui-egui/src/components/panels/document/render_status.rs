use super::containers::horizontal;
use crate::components::editor::Cx;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::text::LayoutJob;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, FontId, Frame, Galley, Margin, Rect, Stroke, TextFormat, Ui, Vec2, vec2};
use graphite_editor::messages::frontend::utility_types::RenderStatus;
use std::sync::Arc;

const RENDER_STATUS_FONT_SIZE: f32 = 18.;
const RENDER_STATUS_LINE_HEIGHT: f32 = 24.;
const RENDER_STATUS_PADDING: Vec2 = vec2(20., 14.);
const RENDER_STATUS_RADIUS: u8 = 4;

const PARTIAL: &str = "partial";
const FALLBACK: &str = "fallback";
const ERROR: &str = "error";
const PANIC: &str = "panic";

#[derive(Clone, Debug)]
pub(crate) struct RenderStatusStyle {
	pub backdrop: Color32,
	pub frame: Frame,
	pub text: TextVisuals,
	pub line_height: f32,
	pub paragraph: Frame,
	pub outline: Stroke,
}

impl WidgetStyle for RenderStatusStyle {}

pub(crate) fn render_status_style(args: &StyleArgs<'_>) -> RenderStatusStyle {
	let (fill, outline) = render_status_colors(|class| args.classes.has_class(class));
	RenderStatusStyle {
		backdrop: COLOR_2_MILDBLACK,
		frame: Frame::new()
			.fill(fill.unwrap_or(Color32::TRANSPARENT))
			.corner_radius(RENDER_STATUS_RADIUS)
			.inner_margin(Margin::symmetric(RENDER_STATUS_PADDING.x as i8, RENDER_STATUS_PADDING.y as i8)),
		text: TextVisuals {
			font_id: FontId::proportional(RENDER_STATUS_FONT_SIZE),
			color: COLOR_2_MILDBLACK,
		},
		line_height: RENDER_STATUS_LINE_HEIGHT,
		paragraph: Frame::new().inner_margin(Margin::symmetric(0, RENDER_STATUS_FONT_SIZE as i8)),
		outline: outline.map_or(Stroke::NONE, |color| Stroke::new(1., color)),
	}
}

fn render_status_colors(has: impl Fn(&str) -> bool) -> (Option<Color32>, Option<Color32>) {
	if has(PANIC) {
		(Some(COLOR_ERROR_RED), Some(COLOR_ERROR_RED))
	} else if has(ERROR) {
		(Some(COLOR_WARNING_YELLOW), Some(COLOR_ERROR_RED))
	} else if has(FALLBACK) {
		(None, Some(COLOR_ERROR_RED))
	} else if has(PARTIAL) {
		(None, Some(COLOR_WARNING_YELLOW))
	} else {
		(None, None)
	}
}

fn render_status_themed(ui: &Ui, status: RenderStatus) -> RenderStatusStyle {
	let classes = Classes::default()
		.with_class_if(PARTIAL, status == RenderStatus::Partial)
		.with_class_if(FALLBACK, status == RenderStatus::Fallback)
		.with_class_if(ERROR, status == RenderStatus::Error)
		.with_class_if(PANIC, status == RenderStatus::Panic);
	theme::style(ui, &classes, WidgetState::Noninteractive)
}

pub(super) fn show_render_status(ui: &mut Ui, cx: &Cx, graph_open: bool) {
	let viewport = ui.max_rect();
	ui.shrink_clip_rect(viewport);
	let status = cx.stores.document.render_status;
	let runs: &[(bool, bool, &str)] = match status {
		RenderStatus::Rendering | RenderStatus::Partial | RenderStatus::Fallback => return,
		RenderStatus::Error if graph_open => return,
		RenderStatus::Error => &[
			(true, false, "The document cannot render in its current state.\n"),
			(false, false, "Undo to go back, if available, or check for error details\nby clicking the "),
			(false, true, "Node Graph"),
			(false, false, " button up at the top right."),
		],
		RenderStatus::Panic => &[
			(true, false, "The document crashed while being rendered in its current state.\n"),
			(
				false,
				false,
				"The editor is now unstable! Undo your last action to restore the artwork,\nthen save your document and restart the editor before continuing work.",
			),
		],
	};
	let style = render_status_themed(ui, status);
	let mut job = LayoutJob {
		halign: egui::Align::Center,
		..Default::default()
	};
	for &(bold, italic, text) in runs {
		let format = TextFormat {
			font_id: FontId::new(style.text.font_id.size, family(bold, italic)),
			color: style.text.color,
			line_height: Some(style.line_height),
			..Default::default()
		};
		job.append(text, 0., format);
	}
	let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
	render_status_overlay(&style, galley).measure(ui, viewport.size()).paint_at(ui, viewport);
}

fn render_status_overlay<'a>(style: &RenderStatusStyle, galley: Arc<Galley>) -> ContainerAtom<'a> {
	let color = style.text.color;
	let text = Atom::paint(galley.size(), move |ui, args| {
		ui.painter().galley(args.rect.center_top(), Arc::clone(&galley), color);
	})
	.atom_align(Align2::LEFT_TOP);
	let mut paragraph = horizontal().frame(style.paragraph);
	paragraph.push_right(text);
	let mut label = horizontal().frame(style.frame);
	label.push_right(Atom::container(paragraph).atom_align(Align2::LEFT_TOP));
	let mut overlay = horizontal().frame(Frame::new().fill(style.backdrop)).align2(Align2::CENTER_CENTER);
	overlay.push_right(Atom::container(label).atom_align(Align2::LEFT_TOP));
	overlay
}

pub(super) fn show_render_status_outline(ui: &Ui, cx: &Cx, viewport: Rect) {
	let outline = render_status_themed(ui, cx.stores.document.render_status).outline;
	if outline.is_empty() {
		return;
	}
	ui.painter().rect_stroke(viewport, 0, outline, egui::StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use egui::{UiBuilder, pos2};

	#[test]
	fn the_render_status_overlay_stays_inside_a_viewport_narrower_than_it() {
		let ctx = egui::Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);
		let mut stores = Stores::default();
		stores.document.render_status = RenderStatus::Error;
		let mut commands = Vec::new();
		let viewport = Rect::from_min_size(pos2(100., 50.), vec2(200., 300.));
		let mut shapes = Vec::new();
		for _ in 0..2 {
			let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
				let cx = Cx {
					stores: &mut stores,
					commands: &mut commands,
				};
				show_render_status(&mut ui.new_child(UiBuilder::new().max_rect(viewport)), &cx, false);
			});
			output.textures_delta.clear();
			shapes = output.shapes;
		}
		assert!(!shapes.is_empty());
		assert!(shapes.iter().all(|shape| viewport.contains_rect(shape.clip_rect)));
	}

	#[test]
	fn only_an_error_or_a_panic_has_a_label_and_only_a_partial_render_a_yellow_outline() {
		let colors = |status: &str| render_status_colors(|class| class == status);
		assert_eq!(colors(""), (None, None));
		assert_eq!(colors(PARTIAL), (None, Some(COLOR_WARNING_YELLOW)));
		assert_eq!(colors(FALLBACK), (None, Some(COLOR_ERROR_RED)));
		assert_eq!(colors(ERROR), (Some(COLOR_WARNING_YELLOW), Some(COLOR_ERROR_RED)));
		assert_eq!(colors(PANIC), (Some(COLOR_ERROR_RED), Some(COLOR_ERROR_RED)));
	}
}
