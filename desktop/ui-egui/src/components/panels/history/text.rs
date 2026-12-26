use super::column;
use super::style::HistoryRowStyle;
use crate::utility_functions::time::short_date;
use chrono::{DateTime, Local};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, FontId, Galley, Ui, WidgetText, vec2};
use std::sync::Arc;

pub(super) fn layout_text(ui: &Ui, sections: &[(&str, FontId, Color32)], line_height: f32, max_width: Option<f32>) -> Arc<Galley> {
	let mut job = LayoutJob::default();
	for (text, font_id, color) in sections {
		job.append(
			text,
			0.,
			TextFormat {
				font_id: font_id.clone(),
				color: *color,
				line_height: Some(line_height),
				..Default::default()
			},
		);
	}
	if let Some(max_width) = max_width {
		job.wrap = TextWrapping::truncate_at_width(max_width);
	}
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
}

pub(super) fn galley_atom<'a>(galley: Arc<Galley>, height: f32) -> Atom<'a> {
	let size = vec2(galley.size().x, height);
	Atom::from(WidgetText::Galley(galley)).atom_size(size).atom_align(Align2::LEFT_TOP)
}

pub(super) fn line<'a>(ui: &Ui, style: &HistoryRowStyle, width: f32, sections: &[(&str, FontId, Color32)]) -> Atom<'a> {
	let galley = layout_text(ui, sections, style.line_height, Some(width.max(1.)));
	let color = style.layout.text_style.color;
	Atom::paint(vec2(width, style.line_height), move |ui, args| {
		ui.painter().with_clip_rect(args.rect.intersect(ui.clip_rect())).galley(args.rect.min, Arc::clone(&galley), color);
	})
	.atom_align(Align2::LEFT_TOP)
}

pub(super) fn text_column<'a>(style: &HistoryRowStyle) -> ContainerAtom<'a> {
	column(Align2::LEFT_TOP).fallback_text_color(style.layout.text_style.color)
}

pub(super) fn count(n: u32, one: &str, many: &str) -> String {
	format!("{n} {}", if n == 1 { one } else { many })
}

pub(super) fn author_label(author: &str, mine: bool) -> String {
	if mine { format!("{author} (you)") } else { author.to_string() }
}

pub(super) fn truthy(time: Option<f64>) -> bool {
	time.is_some_and(|time| time != 0.)
}

pub(super) fn when(ms: Option<f64>, now: f64) -> String {
	let Some(ms) = ms else { return String::new() };
	let seconds = ((now - ms) / 1000.).round().max(0.);
	if seconds < 45. {
		return "just now".into();
	}
	let minutes = (seconds / 60.).round();
	if minutes < 60. {
		return format!("{minutes} min ago");
	}
	let hours = (minutes / 60.).round();
	if hours < 24. {
		return format!("{hours} h ago");
	}
	let days = (hours / 24.).round();
	if days < 7. {
		return if days == 1. { "yesterday".into() } else { format!("{days} days ago") };
	}
	DateTime::from_timestamp_millis(ms as i64).map_or_else(String::new, |date| short_date(date.with_timezone(&Local)))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn times_read_relative_for_a_week() {
		let now = 1_000_000_000_000.;
		let ago = |seconds: f64| when(Some(now - seconds * 1000.), now);
		assert_eq!(when(None, now), "");
		assert_eq!(ago(44.), "just now");
		assert_eq!(ago(-10.), "just now");
		assert_eq!(ago(90.), "2 min ago");
		assert_eq!(ago(59. * 60.), "59 min ago");
		assert_eq!(ago(3. * 3600.), "3 h ago");
		assert_eq!(ago(30. * 3600.), "yesterday");
		assert_eq!(ago(4. * 86400.), "4 days ago");

		let date = DateTime::from_timestamp_millis(now as i64 - 8 * 86_400_000).unwrap();
		assert_eq!(ago(8. * 86400.), short_date(date.with_timezone(&Local)));
	}
}
