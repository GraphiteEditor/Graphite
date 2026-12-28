use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::layout::flex::FlexItem;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, CornerRadius, Id, Rect, Response, Role, Sense, Ui, Widget, WidgetInfo, vec2};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::ProgressBar as Props;

const TRACK_HEIGHT: f32 = 4.;
const TRACK_CORNER_RADIUS: u8 = 2;
const FILL_TRANSITION: f32 = 0.1;
const INDETERMINATE_WIDTH: f32 = 0.35;
const INDETERMINATE_PERIOD: f64 = 1.4;

#[derive(Clone, Debug)]
pub(crate) struct ProgressBarStyle {
	pub track_height: f32,
	pub track_corner_radius: CornerRadius,
	pub track: Color32,
	pub fill: Color32,
	pub fill_transition: f32,
}

impl WidgetStyle for ProgressBarStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> ProgressBarStyle {
	ProgressBarStyle {
		track_height: TRACK_HEIGHT,
		track_corner_radius: CornerRadius::same(TRACK_CORNER_RADIUS),
		track: COLOR_1_NEARBLACK,
		fill: COLOR_E_NEARWHITE,
		fill_transition: FILL_TRANSITION,
	}
}

fn bar_style(ui: &Ui) -> ProgressBarStyle {
	theme::style(ui, &Classes::default(), WidgetState::Noninteractive)
}

pub(crate) fn flex() -> FlexItem {
	FlexItem::grow(0.)
}

fn indeterminate_span(time: f64) -> (f32, f32) {
	let progress = (time / INDETERMINATE_PERIOD).fract() as f32;
	let start = progress * (1. + INDETERMINATE_WIDTH) - INDETERMINATE_WIDTH;
	(start.max(0.), (start + INDETERMINATE_WIDTH).min(1.))
}

pub(crate) struct ProgressBar {
	id: Id,
	fraction: Option<f64>,
}

impl ProgressBar {
	pub(crate) fn new(id: Id, fraction: Option<f64>) -> Self {
		Self { id, fraction }
	}

	pub(crate) fn show(self, ui: &mut Ui, props: &Props) -> Response {
		ui.add(self)
			.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
	}
}

impl Widget for ProgressBar {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, fraction } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = bar_style(ui);
		let fraction = fraction.map(|fraction| fraction.clamp(0., 1.));

		let track = Rect::from_center_size(rect.center(), vec2(rect.width(), style.track_height));
		ui.painter().rect_filled(track, style.track_corner_radius, style.track);
		let (start, end) = match fraction {
			Some(fraction) => {
				let fill_id = id.with("fill");
				let transition = if take_state::<()>(ui, fill_id).is_some() { style.fill_transition } else { 0. };
				keep_state(ui, fill_id, ());
				(0., ui.ctx().animate_value_with_time(fill_id, fraction as f32, transition))
			}
			None => {
				ui.ctx().request_repaint();
				indeterminate_span(ui.input(|input| input.time))
			}
		};
		let fill = Rect::from_min_size(track.min + vec2(track.width() * start, 0.), vec2(track.width() * (end - start), track.height()));
		ui.painter().with_clip_rect(fill.intersect(ui.clip_rect())).rect_filled(track, style.track_corner_radius, style.fill);

		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo {
			value: fraction,
			..WidgetInfo::new(Role::ProgressIndicator)
		});
		ui.ctx().accesskit_node_builder(id, |node| {
			node.set_min_numeric_value(0.);
			node.set_max_numeric_value(1.);
		});
		response
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::epaint::ClippedShape;
	use egui::{Shape, UiBuilder, pos2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::{NodeT, Queryable};

	const BAR: Rect = Rect::from_min_max(pos2(10., 0.), pos2(210., 24.));

	fn drawn(fraction: f64) -> Vec<ClippedShape> {
		let ctx = egui::Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);
		let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
			ui.new_child(UiBuilder::new().max_rect(BAR)).add(ProgressBar::new(Id::unique("progress"), Some(fraction)));
		});
		output.textures_delta.clear();
		output.shapes
	}

	fn painted(shapes: &[ClippedShape], color: Color32) -> Vec<Rect> {
		shapes
			.iter()
			.filter_map(|ClippedShape { clip_rect, shape, .. }| match shape {
				Shape::Rect(rect) if rect.fill == color => Some(rect.rect.intersect(*clip_rect)),
				_ => None,
			})
			.collect()
	}

	#[test]
	fn the_fill_covers_the_fraction_of_the_track_clamped_to_its_ends() {
		for (fraction, covered) in [(-0.5, 0.), (0.25, 50.), (1.5, 200.)] {
			let shapes = drawn(fraction);
			assert_eq!(painted(&shapes, COLOR_1_NEARBLACK), [Rect::from_min_max(pos2(10., 10.), pos2(210., 14.))]);
			let fill: f32 = painted(&shapes, COLOR_E_NEARWHITE).iter().map(|fill| fill.width().max(0.)).sum();
			assert_eq!(fill, covered, "fraction {fraction}");
		}
	}

	#[test]
	fn an_indeterminate_fill_enters_at_the_start_of_the_track_and_leaves_at_its_end() {
		let (start, end) = indeterminate_span(0.);
		assert_eq!((start, end), (0., 0.));

		let (start, end) = indeterminate_span(INDETERMINATE_PERIOD / 2.);
		assert!((end - start - INDETERMINATE_WIDTH).abs() < 1e-4, "the whole fill is on the track halfway through");
		assert!((start + end - 1.).abs() < 1e-4, "the fill is centered halfway through");

		let (start, end) = indeterminate_span(INDETERMINATE_PERIOD * 0.999);
		assert!(start > 0.99 && end == 1., "the fill has nearly left the track");
	}

	#[test]
	fn a_bar_shown_again_starts_at_its_new_fill() {
		let ctx = egui::Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);
		let fill = |time: f64, fraction: Option<f64>| {
			let input = egui::RawInput {
				time: Some(time),
				..Default::default()
			};
			let mut output = ctx.run_ui(input, |ui| {
				if let Some(fraction) = fraction {
					ui.new_child(UiBuilder::new().max_rect(BAR)).add(ProgressBar::new(Id::unique("progress"), Some(fraction)));
				}
			});
			output.textures_delta.clear();
			painted(&output.shapes, COLOR_E_NEARWHITE).iter().map(|fill| fill.width().max(0.)).sum::<f32>()
		};
		assert_eq!(fill(0., Some(0.9)), 180.);
		fill(1., None);
		assert_eq!(fill(2., Some(0.1)), 20.);
	}

	#[test]
	fn assistive_technology_reads_the_fraction_clamped_from_0_to_1() {
		for (fraction, read) in [(-0.5, 0.), (0.25, 0.25), (1.5, 1.)] {
			let harness = Harness::builder()
				.with_size(vec2(200., 24.))
				.with_context_setup(|ctx| {
					ctx.set_fonts(theme::font_definitions());
					theme::register(ctx);
				})
				.build_ui(|ui| {
					ui.add(ProgressBar::new(Id::unique("progress"), Some(fraction)));
				});
			let node = harness.get_by_role(Role::ProgressIndicator).accesskit_node();
			assert_eq!((node.numeric_value(), node.min_numeric_value(), node.max_numeric_value()), (Some(read), Some(0.), Some(1.)));
		}
	}
}
