use crate::components::editor::{keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::widgets::labels::text_label;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, AtomKind, Color32, ContainerAtom, CornerRadius, FontId, FontSelection, Id, IdSalt, IntoSizedResult, Rect, Response, Role, Sense, SizedAtomKind, TextWrapMode, Ui, Vec2,
	Widget, WidgetInfo, vec2,
};

const GAP: f32 = 8.;
const TRACK_HEIGHT: f32 = 4.;
const TRACK_CORNER_RADIUS: u8 = 2;
const LABEL_FONT_SIZE: f32 = 12.;
const FILL_TRANSITION: f32 = 0.1;

const TRACK: &str = "track";

#[derive(Clone, Debug)]
pub(crate) struct ProgressBarStyle {
	pub gap: f32,
	pub track_height: f32,
	pub track_corner_radius: CornerRadius,
	pub track: Color32,
	pub fill: Color32,
	pub fill_transition: f32,
	pub label: TextVisuals,
}

impl WidgetStyle for ProgressBarStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> ProgressBarStyle {
	ProgressBarStyle {
		gap: GAP,
		track_height: TRACK_HEIGHT,
		track_corner_radius: CornerRadius::same(TRACK_CORNER_RADIUS),
		track: COLOR_1_NEARBLACK,
		fill: COLOR_E_NEARWHITE,
		fill_transition: FILL_TRANSITION,
		label: TextVisuals {
			font_id: FontId::proportional(LABEL_FONT_SIZE),
			color: COLOR_A_SOFTGRAY,
		},
	}
}

fn bar_style(ui: &Ui) -> ProgressBarStyle {
	theme::style(ui, &Classes::default(), WidgetState::Noninteractive)
}

fn track<'a>(height: f32) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty {
			size: Some(vec2(args.available_size.x.max(0.), height)),
		},
	})
	.atom_id(IdSalt::new(TRACK))
	.atom_shrink(true)
	.atom_align(Align2::LEFT_CENTER)
}

fn container<'a>(label: &str, style: &ProgressBarStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).align2(Align2::LEFT_CENTER).wrap_mode(TextWrapMode::Extend);
	container.push_right(track(style.track_height));
	if !label.is_empty() {
		container.push_right(text_label::line_atom(label, style.label.font_id.clone(), style.label.color));
	}
	container
}

pub(crate) fn natural_width(ui: &Ui, label: &str) -> f32 {
	Atom::container(container(label, &bar_style(ui)))
		.into_sized(ui, Vec2::INFINITY, None, FontSelection::Default)
		.intrinsic_size
		.x
}

pub(crate) struct ProgressBar<'a> {
	id: Id,
	fraction: f64,
	label: &'a str,
}

impl<'a> ProgressBar<'a> {
	pub(crate) fn new(id: Id, fraction: f64, label: &'a str) -> Self {
		Self { id, fraction, label }
	}
}

impl Widget for ProgressBar<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, fraction, label } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = bar_style(ui);
		let fraction = fraction.clamp(0., 1.);

		let custom = container(label, &style).measure(ui, rect.size()).paint_at(ui, rect);
		if let Some(track) = atoms::custom_rect(&custom, IdSalt::new(TRACK)) {
			ui.painter().rect_filled(track, style.track_corner_radius, style.track);
			let fill_id = id.with("fill");
			let transition = if take_state::<()>(ui, fill_id).is_some() { style.fill_transition } else { 0. };
			keep_state(ui, fill_id, ());
			let shown = ui.ctx().animate_value_with_time(fill_id, fraction as f32, transition);
			let fill = Rect::from_min_size(track.min, vec2(track.width() * shown, track.height()));
			ui.painter().with_clip_rect(fill).rect_filled(track, style.track_corner_radius, style.fill);
		}

		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo {
			value: Some(fraction),
			..WidgetInfo::labeled(Role::ProgressIndicator, true, label)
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

	fn drawn(fraction: f64, label: &str) -> Vec<ClippedShape> {
		let ctx = egui::Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);
		let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
			ui.new_child(UiBuilder::new().max_rect(BAR)).add(ProgressBar::new(Id::unique("progress"), fraction, label));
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
			let shapes = drawn(fraction, "");
			assert_eq!(painted(&shapes, COLOR_1_NEARBLACK), [Rect::from_min_max(pos2(10., 10.), pos2(210., 14.))]);
			let fill: f32 = painted(&shapes, COLOR_E_NEARWHITE).iter().map(|fill| fill.width().max(0.)).sum();
			assert_eq!(fill, covered, "fraction {fraction}");
		}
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
					ui.new_child(UiBuilder::new().max_rect(BAR)).add(ProgressBar::new(Id::unique("progress"), fraction, ""));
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
	fn the_label_follows_the_track_which_takes_the_width_left_beside_it() {
		let shapes = drawn(0.5, "50%");
		let [track] = painted(&shapes, COLOR_1_NEARBLACK)[..] else { panic!("one track is painted") };
		let label = shapes
			.iter()
			.find_map(|ClippedShape { shape, .. }| match shape {
				Shape::Text(text) if text.galley.text() == "50%" => Some(Rect::from_min_size(text.pos, text.galley.size())),
				_ => None,
			})
			.expect("the label is painted");
		assert_eq!(track.min.x, BAR.min.x);
		assert!((label.min.x - (track.max.x + GAP)).abs() < 1., "the label starts a gap past the track");
		assert!((label.max.x - BAR.max.x).abs() < 1., "the label ends at the bar's end");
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
					ui.add(ProgressBar::new(Id::unique("progress"), fraction, "Rendering"));
				});
			let node = harness.get_by_role_and_label(Role::ProgressIndicator, "Rendering").accesskit_node();
			assert_eq!((node.numeric_value(), node.min_numeric_value(), node.max_numeric_value()), (Some(read), Some(0.), Some(1.)));
		}
	}
}
