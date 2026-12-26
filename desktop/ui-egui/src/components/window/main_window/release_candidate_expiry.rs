use crate::theme::{self, *};
use chrono::{NaiveDate, Utc};
use egui::class::Classes;
use egui::text::LayoutJob;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, FontId, Frame, Galley, Id, LayerId, Margin, Order, TextFormat, Ui, Vec2, vec2};
use std::sync::Arc;

const EXPIRES: NaiveDate = NaiveDate::from_ymd_opt(2027, 4, 1).unwrap();
const MESSAGE: [&str; 3] = [
	"This is an outdated desktop release candidate build. Its testing",
	"period has concluded and the next build is available for download.",
	"Please update to help us continue testing by reporting new issues.",
];

const TEXT_SIZE: f32 = 18.;
const LINE_HEIGHT: f32 = 1.5 * TEXT_SIZE;
const PADDING: Vec2 = vec2(40., 12.);
const RADIUS: u8 = 4;
const OPACITY: f32 = 0.9;

#[derive(Clone, Debug)]
pub(crate) struct ReleaseCandidateExpiryStyle {
	pub frame: Frame,
	pub text: TextVisuals,
	pub line_height: f32,
	pub opacity: f32,
}

impl WidgetStyle for ReleaseCandidateExpiryStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> ReleaseCandidateExpiryStyle {
	ReleaseCandidateExpiryStyle {
		frame: Frame::new()
			.fill(COLOR_E_NEARWHITE)
			.corner_radius(RADIUS)
			.inner_margin(Margin::symmetric(PADDING.x as i8, (PADDING.y + TEXT_SIZE) as i8)),
		text: TextVisuals {
			font_id: FontId::proportional(TEXT_SIZE),
			color: COLOR_2_MILDBLACK,
		},
		line_height: LINE_HEIGHT,
		opacity: OPACITY,
	}
}

pub(super) fn show(ui: &Ui) {
	show_on(ui, Utc::now().date_naive());
}

fn show_on(ui: &Ui, today: NaiveDate) {
	if today < EXPIRES {
		return;
	}

	let style: ReleaseCandidateExpiryStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	let lines = justified_lines(ui, &style);
	let width = lines.iter().map(|line| line.size().x).fold(0., f32::max);
	let text_size = vec2(width, lines.len() as f32 * style.line_height);

	let window = ui.max_rect();
	let text = Align2::CENTER_CENTER.align_size_within_rect(text_size, window);

	let mut painter = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::unique("release-candidate-expiry")));
	painter.set_opacity(style.opacity);
	painter.add(style.frame.paint(text));
	for (index, line) in lines.into_iter().enumerate() {
		painter.galley(text.min + vec2(0., index as f32 * style.line_height), line, style.text.color);
	}
}

fn justified_lines(ui: &Ui, style: &ReleaseCandidateExpiryStyle) -> [Arc<Galley>; 3] {
	let natural_width = |line| layout_line(ui, style, line, 0.).size().x;
	let width = MESSAGE.map(natural_width).into_iter().fold(0., f32::max);

	MESSAGE.map(|line| {
		let spaces = line.matches(' ').count() as f32;
		layout_line(ui, style, line, (width - natural_width(line)) / spaces)
	})
}

fn layout_line(ui: &Ui, style: &ReleaseCandidateExpiryStyle, line: &str, added_word_spacing: f32) -> Arc<Galley> {
	let format = TextFormat {
		font_id: style.text.font_id.clone(),
		color: style.text.color,
		line_height: Some(style.line_height),
		..Default::default()
	};

	let mut job = LayoutJob::default();
	for (index, word) in line.split_inclusive(' ').enumerate() {
		job.append(word, if index == 0 { 0. } else { added_word_spacing }, format.clone());
	}
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::Shape;
	use egui_kittest::Harness;

	fn line_widths(today: NaiveDate) -> Vec<f32> {
		let harness = Harness::builder()
			.with_size(vec2(1000., 600.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui(move |ui| show_on(ui, today));

		let shapes = &harness.output().shapes;
		shapes
			.iter()
			.filter_map(|clipped| match &clipped.shape {
				Shape::Text(text) => Some(text.galley.size().x),
				_ => None,
			})
			.collect()
	}

	#[test]
	fn the_notice_is_shown_from_the_expiry_date() {
		assert!(line_widths(EXPIRES.pred_opt().unwrap()).is_empty());
		assert_eq!(line_widths(EXPIRES).len(), MESSAGE.len());
	}

	#[test]
	fn every_line_is_stretched_to_the_same_width() {
		let widths = line_widths(EXPIRES);
		assert!(widths.iter().all(|width| (width - widths[0]).abs() < 1.), "{widths:?}");
	}
}
