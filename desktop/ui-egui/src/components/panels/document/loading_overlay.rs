use super::containers::{slot, vertical};
use crate::components::editor::{self, Cx, keep_state, take_state};
use crate::components::layout::place;
use crate::components::widgets::labels::progress_bar::ProgressBar;
use crate::components::widgets::labels::text_label;
use crate::stores::portfolio::PortfolioStore;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::text::TextWrapping;
use egui::widget_style::{StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align, Align2, Atom, Color32, FontId, Frame, Galley, Id, IdSalt, Margin, Rect, Ui, UiBuilder, Vec2, vec2};
use graphite_editor::messages::frontend::utility_types::JoinStage;
use std::sync::Arc;

const GAP: f32 = 8.;
const DETAIL_MAX_WIDTH: f32 = 320.;
const PROGRESS_BAR_SIZE: Vec2 = vec2(240., 24.);
const PROGRESS_LABEL_FONT_SIZE: f32 = 12.;
const FADE_DELAY: f32 = 0.5;
const FADE_DURATION: f32 = 0.5;

const LABEL: &str = "label";
const DETAIL: &str = "detail";
const PROGRESS: &str = "progress";

const AWAITING_UPDATE_DETAIL: &str = "For now, everyone in a live session needs the exact same version of Graphite. The session runs an older one and was asked to reload.";

#[derive(Clone, Debug)]
pub(crate) struct LoadingOverlayStyle {
	pub backdrop: Color32,
	pub gap: f32,
	pub label: TextVisuals,
	pub detail: TextVisuals,
	pub detail_max_width: f32,
	pub detail_margin: Margin,
	pub progress_bar: Vec2,
	pub progress_label: TextVisuals,
	pub fade_delay: f32,
	pub fade_duration: f32,
}

impl WidgetStyle for LoadingOverlayStyle {}

pub(crate) fn loading_overlay_style(_: &StyleArgs<'_>) -> LoadingOverlayStyle {
	LoadingOverlayStyle {
		backdrop: COLOR_2_MILDBLACK,
		gap: GAP,
		label: TextVisuals {
			font_id: FontId::new(FONT_SIZE, family(false, true)),
			color: COLOR_E_NEARWHITE,
		},
		detail: TextVisuals {
			font_id: FONT,
			color: COLOR_E_NEARWHITE,
		},
		detail_max_width: DETAIL_MAX_WIDTH,
		detail_margin: Margin::symmetric(0, text_label::MULTILINE_MARGIN as i8),
		progress_bar: PROGRESS_BAR_SIZE,
		progress_label: TextVisuals {
			font_id: FontId::proportional(PROGRESS_LABEL_FONT_SIZE),
			color: COLOR_A_SOFTGRAY,
		},
		fade_delay: FADE_DELAY,
		fade_duration: FADE_DURATION,
	}
}

#[derive(Debug, Default, PartialEq)]
struct LoadingMessage {
	label: &'static str,
	detail: Option<&'static str>,
	/// The bytes received and their total.
	transfer: Option<(u32, u32)>,
}

fn loading_message(portfolio: &PortfolioStore) -> Option<LoadingMessage> {
	let document_id = portfolio.documents.get(portfolio.active_document_index)?.id;
	if portfolio.loading_documents.contains(&document_id) {
		return Some(LoadingMessage {
			label: "Loading Document…",
			..Default::default()
		});
	}

	Some(match *portfolio.joining_documents.get(&document_id)? {
		JoinStage::Connecting => LoadingMessage {
			label: "Connecting to Session…",
			..Default::default()
		},
		// Unreachable since a native editor has no other window to open the document from
		JoinStage::ConnectingToWindow => return None,
		JoinStage::Receiving { received, total } => LoadingMessage {
			label: "Receiving Document…",
			transfer: Some((received, total)),
			..Default::default()
		},
		JoinStage::Building => LoadingMessage {
			label: "Building Document…",
			..Default::default()
		},
		JoinStage::AwaitingUpdate => LoadingMessage {
			label: "Waiting for the Session to Update…",
			detail: Some(AWAITING_UPDATE_DETAIL),
			..Default::default()
		},
	})
}

pub(super) fn show_loading_overlay(ui: &mut Ui, cx: &Cx, id: Id, viewport: Rect) {
	let Some(message) = loading_message(&cx.stores.portfolio) else { return };

	editor::frame(ui.ctx(), |frame| frame.viewport_covered = true);

	let ui = &mut ui.new_child(UiBuilder::new().max_rect(viewport));
	ui.shrink_clip_rect(viewport);

	let id = id.with("loading-overlay");
	let style: LoadingOverlayStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	let label = centered_text(ui, message.label, &style.label, f32::INFINITY);
	let detail = message.detail.map(|detail| centered_text(ui, detail, &style.detail, style.detail_max_width.min(viewport.width())));

	let mut overlay = vertical().gap(style.gap).frame(Frame::new().fill(style.backdrop)).align2(Align2::CENTER_CENTER);
	overlay.push_right(Atom::custom(IdSalt::new(LABEL), label.size()));
	if let Some(detail) = &detail {
		overlay.push_right(Atom::custom(IdSalt::new(DETAIL), detail.size() + style.detail_margin.sum()));
	}
	if message.transfer.is_some() {
		overlay.push_right(Atom::custom(IdSalt::new(PROGRESS), style.progress_bar));
	}
	let slots = overlay.measure(ui, viewport.size()).paint_at(ui, viewport);

	let faded = fade_in(ui, id.with(LABEL), &style);
	faded.painter().galley(slot(&slots, LABEL).center_top(), label, style.label.color);

	if let Some(detail) = detail {
		let faded = fade_in(ui, id.with(DETAIL), &style);
		let position = (slot(&slots, DETAIL) - style.detail_margin).center_top();
		faded.painter().galley(position, detail, style.detail.color);
	}

	if let Some((received, total)) = message.transfer {
		let mut faded = fade_in(ui, id.with(PROGRESS), &style);
		let megabytes = |bytes: u32| f64::from(bytes) / 1_000_000.;
		let label = format!("{:.1} / {:.1} MB", megabytes(received), megabytes(total));
		let fraction = f64::from(received) / f64::from(total.max(1));

		// The amounts sit at the right end, with the bar taking the rest of the width
		let row = slot(&slots, PROGRESS);
		let label = faded.painter().layout_no_wrap(label, style.progress_label.font_id.clone(), style.progress_label.color);
		let label_rect = Align2::RIGHT_CENTER.align_size_within_rect(label.size(), row);
		faded.painter().galley(label_rect.min, label, style.progress_label.color);

		let bar = row.with_max_x(label_rect.left() - style.gap);
		place(&mut faded, bar, |ui| ui.add(ProgressBar::new(id.with(PROGRESS), Some(fraction))));
	}
}

fn centered_text(ui: &Ui, text: &str, visuals: &TextVisuals, max_width: f32) -> Arc<Galley> {
	let mut job = text_label::job(text.to_string(), visuals.font_id.clone(), visuals.color);
	job.wrap = TextWrapping::wrap_at_width(max_width);
	job.halign = Align::Center;
	ui.ctx().fonts_mut(|fonts| fonts.layout_job(job))
}

/// A child whose opacity rises after a delay from when `id` was first shown.
fn fade_in(ui: &mut Ui, id: Id, style: &LoadingOverlayStyle) -> Ui {
	let time = ui.input(|input| input.time);
	let shown_at: f64 = take_state(ui, id).unwrap_or(time);
	keep_state(ui, id, shown_at);

	let fading_for = (time - shown_at) as f32 - style.fade_delay;
	if fading_for < 0. {
		ui.ctx().request_repaint_after_secs(-fading_for);
	} else if fading_for < style.fade_duration {
		ui.ctx().request_repaint();
	}

	let mut child = ui.new_child(UiBuilder::new());
	child.multiply_opacity(ease((fading_for / style.fade_duration).clamp(0., 1.)));
	child
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use egui::epaint::ClippedShape;
	use egui::{Context, FullOutput, Shape, ViewportId, pos2};
	use graphite_editor::messages::frontend::FrontendMessage;
	use graphite_editor::messages::frontend::utility_types::{DocumentInfo, JoiningDocument};
	use graphite_editor::messages::portfolio::document::utility_types::misc::DocumentId;
	use std::time::Duration;

	const VIEWPORT: Rect = Rect::from_min_max(pos2(100., 50.), pos2(900., 650.));

	fn document(id: u64) -> DocumentInfo {
		DocumentInfo {
			id: DocumentId(id),
			name: String::new(),
			path: None,
			is_saved: true,
			session: None,
			session_token: None,
		}
	}

	fn loading(id: u64) -> Stores {
		let mut stores = Stores::default();
		stores.apply(FrontendMessage::UpdateOpenDocumentsList {
			open_documents: vec![document(1), document(2)],
			loading_documents: vec![DocumentId(id)],
		});
		stores
	}

	fn joining(stage: JoinStage) -> Stores {
		let mut stores = Stores::default();
		stores.apply(FrontendMessage::UpdateOpenDocumentsList {
			open_documents: vec![document(1)],
			loading_documents: Vec::new(),
		});
		stores.apply(FrontendMessage::UpdateJoiningDocuments {
			joining_documents: vec![JoiningDocument { document_id: DocumentId(1), stage }],
		});
		stores
	}

	struct Canvas {
		ctx: Context,
		stores: Stores,
	}

	impl Canvas {
		fn new(stores: Stores) -> Self {
			let ctx = Context::default();
			ctx.set_fonts(theme::font_definitions());
			theme::register(&ctx);
			Self { ctx, stores }
		}

		fn pass(&mut self, time: f64, viewport: Rect) -> FullOutput {
			let input = egui::RawInput {
				time: Some(time),
				..Default::default()
			};
			let mut commands = Vec::new();
			let mut output = self.ctx.run_ui(input, |ui| {
				let cx = Cx {
					stores: &mut self.stores,
					commands: &mut commands,
				};
				show_loading_overlay(ui, &cx, Id::unique("document"), viewport);
			});
			output.textures_delta.clear();
			output
		}

		fn drawn(&mut self, time: f64) -> Vec<ClippedShape> {
			self.pass(time, VIEWPORT).shapes
		}
	}

	fn text_alpha(shapes: &[ClippedShape], text: &str) -> Option<u8> {
		shapes.iter().find_map(|ClippedShape { shape, .. }| match shape {
			Shape::Text(shape) if shape.galley.text() == text => shape.galley.rows.iter().flat_map(|row| &row.visuals.mesh.vertices).map(|vertex| vertex.color.a()).max(),
			_ => None,
		})
	}

	fn filled(shapes: &[ClippedShape], color: Color32) -> Vec<Rect> {
		shapes
			.iter()
			.filter_map(|ClippedShape { shape, .. }| match shape {
				Shape::Rect(rect) if rect.fill == color => Some(rect.rect),
				_ => None,
			})
			.collect()
	}

	#[test]
	fn each_stage_of_joining_a_session_has_its_message() {
		let message = |stage| {
			let message = loading_message(&joining(stage).portfolio).expect("the document is covered");
			(message.label, message.detail, message.transfer)
		};
		assert_eq!(message(JoinStage::Connecting), ("Connecting to Session…", None, None));
		assert_eq!(message(JoinStage::Receiving { received: 1, total: 4 }), ("Receiving Document…", None, Some((1, 4))));
		assert_eq!(message(JoinStage::Building), ("Building Document…", None, None));
		assert_eq!(message(JoinStage::AwaitingUpdate), ("Waiting for the Session to Update…", Some(AWAITING_UPDATE_DETAIL), None));
	}

	#[test]
	fn only_the_active_document_loading_covers_the_viewport() {
		assert_eq!(loading_message(&loading(1).portfolio).map(|message| message.label), Some("Loading Document…"));
		assert_eq!(loading_message(&loading(2).portfolio), None);
		assert_eq!(filled(&Canvas::new(loading(1)).drawn(0.), COLOR_2_MILDBLACK), [VIEWPORT]);
		assert!(filled(&Canvas::new(loading(2)).drawn(0.), COLOR_2_MILDBLACK).is_empty());

		let blocks_drawing = |stores: Stores| {
			let mut canvas = Canvas::new(stores);
			canvas.drawn(0.);
			editor::frame(&canvas.ctx, |frame| frame.viewport_covered)
		};
		assert!(blocks_drawing(loading(1)));
		assert!(!blocks_drawing(loading(2)));
	}

	#[test]
	fn the_viewport_is_covered_at_once_and_the_text_fades_in_after_a_delay() {
		let mut canvas = Canvas::new(loading(1));
		let mut alpha = |time: f64| {
			let shapes = canvas.drawn(time);
			assert_eq!(filled(&shapes, COLOR_2_MILDBLACK), [VIEWPORT]);
			text_alpha(&shapes, "Loading Document…").unwrap_or(0)
		};
		assert_eq!(alpha(0.), 0);
		assert_eq!(alpha(0.5), 0);
		assert!((1..255).contains(&alpha(0.6)));
		assert_eq!(alpha(1.), 255);
	}

	#[test]
	fn another_frame_is_asked_for_only_until_the_text_has_faded_in() {
		let mut canvas = Canvas::new(loading(1));
		let mut asked = |time: f64| {
			// Each request makes egui repaint once more, which these passes use up
			canvas.drawn(time);
			canvas.drawn(time);
			canvas.pass(time, VIEWPORT).viewport_output[&ViewportId::ROOT].repaint_delay
		};
		assert_eq!(asked(0.), Duration::from_millis(500));
		assert_eq!(asked(0.75), Duration::ZERO);
		assert_eq!(asked(1.), Duration::MAX);
	}

	#[test]
	fn the_progress_bar_fades_in_from_when_the_transfer_begins() {
		const PROGRESS_LABEL: &str = "3.1 / 12.4 MB";
		let mut canvas = Canvas::new(joining(JoinStage::Connecting));
		canvas.drawn(0.);
		canvas.stores = joining(JoinStage::Receiving {
			received: 3_100_000,
			total: 12_400_000,
		});
		let shapes = canvas.drawn(1.);
		assert_eq!(text_alpha(&shapes, "Receiving Document…"), Some(255));
		assert_eq!(text_alpha(&shapes, PROGRESS_LABEL).unwrap_or(0), 0);
		assert_eq!(text_alpha(&canvas.drawn(2.), PROGRESS_LABEL), Some(255));
	}

	#[test]
	fn nothing_is_drawn_outside_a_viewport_narrower_than_the_progress_bar() {
		let viewport = Rect::from_min_size(pos2(100., 50.), vec2(80., 300.));
		let mut canvas = Canvas::new(joining(JoinStage::Receiving { received: 1, total: 2 }));
		canvas.pass(0., viewport);
		let shapes = canvas.pass(1., viewport).shapes;
		assert!(!shapes.is_empty());
		assert!(shapes.iter().all(|shape| viewport.contains_rect(shape.clip_rect)));
	}
}
