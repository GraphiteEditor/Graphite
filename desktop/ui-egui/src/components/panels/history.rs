mod banner;
mod parts;
mod rows;
mod step;
mod style;
mod text;
mod wrap;

pub(crate) use style::{chip_style, expand_style, row_style, style};

use crate::components::editor::{self, Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::place;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::buttons::text_button;
use crate::components::widgets::labels::text_label;
use crate::theme;
use banner::{PreviewingClick, show_following_banner, show_previewing_banner};
use egui::class::Classes;
use egui::widget_style::WidgetState;
use egui::{Align2, Atom, AtomExt, AtomKind, ContainerAtom, Frame, Id, IdSalt, IntoSizedResult, Rect, ScrollArea, SizedAtomKind, TextWrapMode, Ui, UiBuilder, Vec2, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::TextButton;
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;
use graphite_editor::messages::portfolio::history::utility_types::{HistoryPanelState, HistoryProgressRow};
use graphite_wasm_wrapper::EditorCommand;
use rows::{show_delta_row, show_progress_row};
use std::time::{SystemTime, UNIX_EPOCH};
use step::show_step_row;
use style::HistoryStyle;

const CLOCK_INTERVAL: f64 = 15.;
const EMPTY_MESSAGE: &str = "Nothing in the history yet.";

const HEAD: &str = "head";
const PREVIEWED: &str = "previewed";
const UNDONE: &str = "undone";
const ABANDONED: &str = "abandoned";
const DELTA: &str = "delta";
const NAMED: &str = "named";
const ANONYMOUS: &str = "anonymous";
const MARKER: &str = "marker";
const TAG: &str = "tag";
const GUTTER_SLOT: &str = "gutter";
const RAIL_SLOT: &str = "rail";
const TEXT: &str = "text";
const NAME: &str = "name";
const ICON: &str = "icon";
const LABEL: &str = "label";
const BUTTON: &str = "button";
const LIST: &str = "list";
const BANNER: &str = "banner";
const ACTIONS: &str = "actions";
const TAGS: &str = "tags";
const BRANCHES: &str = "branches";
const REMOVE: &str = "remove";
const MORE: &str = "more";
const EMPTY: &str = "empty";

#[derive(Clone)]
struct State {
	now: f64,
	next_tick: f64,
	pointer_inside: bool,
	retirement_due: bool,
	/// The pending steps last asked to enter history.
	retirement_asked: Vec<HistoryProgressRow>,
	renaming: Option<OpenField>,
	tagging: Option<OpenField>,
	/// The button pressed last, which keeps its row's buttons shown until the next press.
	focused_button: Option<Id>,
}

#[derive(Clone)]
struct OpenField {
	id: String,
	focused: bool,
}

impl OpenField {
	fn new(id: &str) -> Self {
		Self { id: id.to_string(), focused: false }
	}
}

struct Shared<'a> {
	history: &'a HistoryPanelState,
	pending_head: bool,
	now: f64,
}

fn epoch_ms() -> f64 {
	SystemTime::now().duration_since(UNIX_EPOCH).map_or(0., |elapsed| elapsed.as_secs_f64() * 1000.)
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let body = ui.max_rect();
	let history = cx.stores.history.state.clone();
	let has_documents = !cx.stores.portfolio.documents.is_empty();
	let time = ui.input(|input| input.time);
	let inside = editor::hovers(ui, body);
	let mut state: State = take_state(ui, id).unwrap_or_else(|| State {
		now: epoch_ms(),
		next_tick: time + CLOCK_INTERVAL,
		pointer_inside: false,
		retirement_due: false,
		retirement_asked: Vec::new(),
		renaming: None,
		tagging: None,
		focused_button: None,
	});

	if time >= state.next_tick {
		state.now = epoch_ms();
		while state.next_tick <= time {
			state.next_tick += CLOCK_INTERVAL;
		}
	}
	ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(state.next_tick - time));

	if ui.input(|input| input.pointer.any_pressed()) {
		state.focused_button = None;
	}

	let pending_head = !history.collaborating && !history.progress.is_empty();

	// The step of a drag released over the panel is only listed some frames after the pointer enters
	if inside != state.pointer_inside {
		state.pointer_inside = inside;
		state.retirement_due = inside;
		state.retirement_asked.clear();
	}

	// The editor ignores this partway through an edit, so it's asked again when the pending steps change, until there are none
	if !pending_head && !state.retirement_asked.is_empty() {
		state.retirement_due = false;
		state.retirement_asked.clear();
	}
	if state.retirement_due && pending_head && state.retirement_asked != history.progress {
		state.retirement_asked.clone_from(&history.progress);
		cx.send(EditorCommand::RetirePendingHistory {});
	}

	let shared = Shared {
		history: &history,
		pending_head,
		now: state.now,
	};

	let style: HistoryStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	let previewing_banner = history.previewing.is_some();
	let following_banner = history.following.is_some() && !previewing_banner;
	let parts = panel(&style, previewing_banner || following_banner).measure(ui, body.size()).paint_at(ui, body);
	let part = |name| atoms::custom_rect(&parts, IdSalt::new(name)).unwrap_or(Rect::NOTHING);
	let list = part(LIST);

	let mut list_ui = ui.new_child(UiBuilder::new().id_salt(id.with("body")).max_rect(list));
	list_ui.shrink_clip_rect(list);
	scrollbar::show_area(
		&mut list_ui,
		id.with("scroll"),
		Look::SCROLLABLE,
		[false, true],
		|area: ScrollArea| area.auto_shrink(false),
		|ui| {
			ui.spacing_mut().item_spacing = Vec2::ZERO;
			let origin = ui.cursor().min;
			let width = ui.max_rect().width();
			let mut y = origin.y;

			for (index, row) in history.progress.iter().enumerate() {
				y += show_progress_row(ui, pos2(origin.x, y), width, row, pending_head && index == 0, &shared);
			}
			for row in &history.rows {
				y += show_step_row(ui, cx, id.with(("row", &row.id)), pos2(origin.x, y), width, row, &shared, &mut state);
				if row.expanded {
					for delta in &row.details {
						y += show_delta_row(ui, pos2(origin.x, y), width, row, delta, &shared);
					}
				}
			}
			let more = history.more.then(|| TextButton::new("Show older").tooltip_description("List up to 100 more of the earlier steps."));
			let empty = has_documents && history.rows.is_empty() && history.progress.is_empty();
			if more.is_some() || empty {
				let button_width = more.as_ref().map(|button| text_button::natural_width(ui, button, Default::default()));
				let size = atoms::natural_size(ui, list_end(&style, width, button_width, empty));
				let rect = Rect::from_min_size(pos2(origin.x, y), vec2(width, size.y));
				let parts = list_end(&style, width, button_width, empty).measure(ui, rect.size()).paint_at(ui, rect);
				if let Some(button) = &more
					&& let Some(button_rect) = atoms::custom_rect(&parts, IdSalt::new(MORE))
					&& place(ui, button_rect, |ui| ui.add(text_button::TextButton::new(id.with("more"), button))).clicked()
				{
					cx.send(EditorCommand::LoadMoreHistory {});
				}
				if let Some(message) = atoms::custom_rect(&parts, IdSalt::new(EMPTY)) {
					place(ui, message, |ui| ui.add(text_label::TextLabel::new(id.with("empty"), &TextLabel::new(EMPTY_MESSAGE).italic(true))));
				}
				y = rect.max.y;
			}

			ui.expand_to_include_rect(Rect::from_min_max(origin, pos2(origin.x + width, y)));
		},
	);

	let banner = part(BANNER);
	if let Some(previewing) = &history.previewing {
		match place(ui, banner, |ui| show_previewing_banner(ui, id.with("previewing"), &style, history.collaborating)) {
			Some(PreviewingClick::GoBack) => cx.send(EditorCommand::GoBackToHistoryInteraction { id: previewing.clone() }),
			Some(PreviewingClick::BackToNow) => cx.send(EditorCommand::PreviewHistoryInteraction { id: None }),
			None => {}
		}
	} else if following_banner && place(ui, banner, |ui| show_following_banner(ui, id.with("following"), &style)) {
		cx.send(EditorCommand::FollowHistoryBranch { id: None });
	}

	keep_state(ui, id, state);
}

fn room<'a>(id: IdSalt, size: impl FnOnce(Vec2) -> Vec2 + 'a) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty {
			size: Some(size(args.available_size)),
		},
	})
	.atom_id(id)
	.atom_align(Align2::LEFT_TOP)
}

fn slot<'a>(id: IdSalt, size: Vec2) -> Atom<'a> {
	Atom::custom(id, size).atom_align(Align2::LEFT_TOP)
}

fn space<'a>(size: Vec2) -> Atom<'a> {
	Atom::default().atom_size(size)
}

fn column<'a>(align2: Align2) -> ContainerAtom<'a> {
	ContainerAtom::new(()).direction(egui::Direction::TopDown).gap(0.).align2(align2).wrap_mode(TextWrapMode::Extend)
}

fn panel<'a>(style: &HistoryStyle, banner: bool) -> ContainerAtom<'a> {
	let mut panel = column(Align2::LEFT_TOP).frame(Frame::new().inner_margin(style.padding));
	panel.push_right(room(IdSalt::new(LIST), |room| room.max(Vec2::ZERO)).atom_shrink(true));
	if banner {
		let height = style.banner.frame.inner_margin.sum().y + style.widget_height;
		panel.push_right(room(IdSalt::new(BANNER), move |room| vec2(room.x, height)));
	}
	panel
}

fn list_end<'a>(style: &HistoryStyle, width: f32, more: Option<f32>, empty: bool) -> ContainerAtom<'a> {
	let mut end = column(Align2::CENTER_TOP);
	if let Some(button) = more {
		end.push_right(space(vec2(0., style.more_padding.topf())));
		end.push_right(Atom::custom(IdSalt::new(MORE), vec2(button, style.widget_height)).atom_align(Align2::CENTER_TOP));
		end.push_right(space(vec2(0., style.more_padding.bottomf())));
	}
	if empty {
		end.push_right(slot(IdSalt::new(EMPTY), vec2(width, style.label_height)));
	}
	end
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use egui::{CursorIcon, Pos2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::portfolio::history::utility_types::HistoryRow;
	use graphite_editor::messages::prelude::Message;

	const PANEL: Rect = Rect::from_min_max(pos2(100., 0.), pos2(400., 200.));
	const CANVAS: Pos2 = pos2(50., 100.);

	#[derive(Default)]
	struct History {
		stores: Stores,
		commands: Vec<Message>,
	}

	fn history<'a>() -> Harness<'a, History> {
		Harness::builder()
			.with_size(PANEL.max.to_vec2())
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, history: &mut History| {
					let mut cx = Cx {
						stores: &mut history.stores,
						commands: &mut history.commands,
					};
					let mut panel = ui.new_child(UiBuilder::new().max_rect(PANEL));
					panel.shrink_clip_rect(PANEL);
					show(&mut panel, &mut cx, Id::unique("history"));
				},
				History::default(),
			)
	}

	fn pending_step(label: &str) -> HistoryProgressRow {
		HistoryProgressRow {
			label: label.to_string(),
			author: String::new(),
			anonymous: false,
			mine: true,
			color: String::new(),
			ops: 1,
			open: false,
		}
	}

	fn step_of_two_changes(id: &str) -> HistoryRow {
		HistoryRow {
			id: id.to_string(),
			label: format!("Step {id}"),
			named: false,
			tags: Vec::new(),
			author: String::new(),
			anonymous: false,
			mine: true,
			color: String::new(),
			time: None,
			deltas: 2,
			branches: Vec::new(),
			undone: false,
			abandoned: false,
			head: false,
			expanded: false,
			details: Vec::new(),
		}
	}

	/// The panel with one step, and where its expand arrow, name, and trash button are.
	fn history_of_one_step<'a>() -> (Harness<'a, History>, [Pos2; 3]) {
		let mut harness = history();
		harness.state_mut().stores.history.state.rows = vec![step_of_two_changes("1")];

		let row_center_y = PANEL.min.y + 4. + 18.;
		let name = pos2(PANEL.min.x + 60., row_center_y);
		harness.hover_at(name);
		harness.step();
		harness.step();

		let trash = harness.get_by_label("Remove this step").rect().center();
		(harness, [pos2(PANEL.min.x + 12., row_center_y), name, trash])
	}

	#[test]
	fn a_row_keeps_its_buttons_after_its_arrow_is_clicked_until_something_else_is_pressed() {
		let (mut harness, [arrow, ..]) = history_of_one_step();
		let buttons_shown = |harness: &Harness<History>| harness.query_by_label("Remove this step").is_some();

		harness.hover_at(CANVAS);
		harness.step();
		harness.step();
		assert!(!buttons_shown(&harness), "hovered but not clicked");

		harness.hover_at(arrow);
		harness.drag_at(arrow);
		harness.drop_at(arrow);
		harness.hover_at(CANVAS);
		harness.step();
		harness.step();
		assert!(buttons_shown(&harness), "its arrow was clicked");

		harness.drag_at(CANVAS);
		harness.step();
		harness.step();
		assert!(!buttons_shown(&harness), "the canvas was pressed");
	}

	#[test]
	fn the_hand_cursor_shows_over_a_row_but_not_over_its_arrow_and_icon_buttons() {
		let (mut harness, [arrow, name, trash]) = history_of_one_step();
		for (position, cursor) in [(name, CursorIcon::PointingHand), (arrow, CursorIcon::Default), (trash, CursorIcon::Default)] {
			harness.hover_at(position);
			harness.step();
			harness.step();
			assert_eq!(harness.output().platform_output.cursor_icon, cursor, "at {position:?}");
		}

		harness.hover_at(CANVAS);
		harness.step();
		harness.step();
		harness.hover_at(trash);
		harness.step();
		assert_eq!(harness.output().platform_output.cursor_icon, CursorIcon::Default, "entered straight onto the trash button");
	}

	#[test]
	fn pending_steps_are_asked_to_enter_history_again_only_when_they_change_until_they_have() {
		let retired = Message::from(EditorCommand::RetirePendingHistory {});
		let mut harness = history();
		let mut asked_with = |progress: Vec<HistoryProgressRow>| {
			harness.state_mut().commands.clear();
			harness.state_mut().stores.history.state.progress = progress;
			harness.hover_at(PANEL.center());
			harness.step();
			harness.step();
			harness.state().commands.clone()
		};

		let earlier = pending_step("Move Layer");
		assert_eq!(asked_with(vec![earlier.clone()]), [retired.clone()], "entered");
		assert!(asked_with(vec![earlier.clone()]).is_empty(), "ignored since an edit is underway");
		assert_eq!(asked_with(vec![pending_step("Draw Spline"), earlier]), [retired], "the edit ended");

		assert!(asked_with(Vec::new()).is_empty(), "entered history");
		assert!(asked_with(vec![pending_step("Nudge Layer")]).is_empty(), "made while the pointer was already inside");
	}

	#[test]
	fn a_step_made_by_a_drag_released_over_the_panel_enters_history_once_it_is_listed() {
		let mut harness = history();
		harness.hover_at(CANVAS);
		harness.drag_at(CANVAS);
		harness.hover_at(PANEL.center());
		harness.step();
		harness.state_mut().stores.history.state.progress = vec![pending_step("Move Layer")];
		harness.step();
		assert!(harness.state().commands.is_empty(), "mid-drag");

		harness.state_mut().stores.history.state.progress.clear();
		harness.event(egui::Event::PointerButton {
			pos: PANEL.center(),
			button: egui::PointerButton::Primary,
			pressed: false,
			modifiers: egui::Modifiers::NONE,
		});
		harness.step();
		assert!(harness.state().commands.is_empty(), "nothing is listed yet");

		harness.state_mut().stores.history.state.progress = vec![pending_step("Move Layer")];
		harness.step();
		harness.step();
		assert_eq!(harness.state().commands, [Message::from(EditorCommand::RetirePendingHistory {})]);
	}
}
