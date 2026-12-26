pub(crate) mod release_candidate_expiry;

use super::{panel_subdivision, status_bar, title_bar};
use crate::components::editor::{self, Cx};
use crate::components::floating_menus::{context_menu, dialog, tooltip};
use crate::components::layout::atoms;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, AtomKind, Color32, ContainerAtom, CornerRadius, Direction, IdSalt, IntoSizedResult, Rect, Shape, SizedAtomKind, TextWrapMode, Ui, UiBuilder, Vec2, pos2, vec2};
use graphite_editor::messages::app_window::app_window_message_handler::AppWindowPlatform;

const TITLE_BAR: &str = "title-bar";
const WORKSPACE: &str = "workspace";
const STATUS_BAR: &str = "status-bar";

#[derive(Clone, Debug)]
pub(crate) struct MainWindowStyle {
	pub layout: AtomLayoutStyle,
	pub background: Color32,
}

impl WidgetStyle for MainWindowStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> MainWindowStyle {
	MainWindowStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			..Default::default()
		},
		background: COLOR_2_MILDBLACK,
	}
}

fn slot<'a>(name: &str, size: Vec2) -> Atom<'a> {
	Atom::custom(IdSalt::new(name), size).atom_align(Align2::LEFT_TOP)
}

fn rest<'a>(name: &str) -> Atom<'a> {
	AtomKind::closure(|_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty { size: Some(args.available_size) },
	})
	.atom_shrink(true)
	.atom_align(Align2::LEFT_TOP)
	.atom_id(IdSalt::new(name))
}

fn container<'a>(style: &AtomLayoutStyle, width: f32, title_bar_height: f32, status_bar_height: f32) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(())
		.direction(Direction::TopDown)
		.gap(style.gap)
		.frame(style.frame)
		.min_size(style.min_size)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	container.push_right(slot(TITLE_BAR, vec2(width, title_bar_height)));
	container.push_right(rest(WORKSPACE));
	container.push_right(slot(STATUS_BAR, vec2(width, status_bar_height)));
	container
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx) {
	let window = ui.max_rect();
	let style: MainWindowStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);

	let background = ui.painter().add(Shape::Noop);

	let title_bar_height = if cx.stores.app_window.platform == AppWindowPlatform::Mac && cx.stores.app_window.fullscreen {
		0.
	} else {
		title_bar::height(ui, cx)
	};
	let custom = container(&style.layout, window.width(), title_bar_height, status_bar::height(ui))
		.measure(ui, window.size())
		.paint_at(ui, window);
	let part = |name| atoms::custom_rect(&custom, IdSalt::new(name));
	let (Some(title_bar_rect), Some(workspace), Some(status_bar_rect)) = (part(TITLE_BAR), part(WORKSPACE), part(STATUS_BAR)) else {
		return;
	};

	if title_bar_height > 0. {
		title_bar::show(&mut ui.new_child(UiBuilder::new().max_rect(title_bar_rect)), cx);
	}
	panel_subdivision::show_root(&mut ui.new_child(UiBuilder::new().max_rect(workspace)), cx);
	status_bar::show(&mut ui.new_child(UiBuilder::new().max_rect(status_bar_rect)), cx);
	context_menu::show(ui, cx);

	ui.painter()
		.set(background, Shape::Vec(fill_around(window, editor::frame(ui.ctx(), |frame| frame.viewport), style.background)));

	if cx.stores.dialog.visible {
		dialog::show(ui, cx);
	}
	tooltip::show(ui, cx);
	release_candidate_expiry::show(ui);
}

pub(crate) fn fill_around(rect: Rect, hole: Option<Rect>, color: Color32) -> Vec<Shape> {
	let Some(hole) = hole else {
		return vec![Shape::rect_filled(rect, CornerRadius::ZERO, color)];
	};
	let pieces = [
		Rect::from_min_max(rect.min, pos2(rect.max.x, hole.min.y)),
		Rect::from_min_max(pos2(rect.min.x, hole.max.y), rect.max),
		Rect::from_min_max(pos2(rect.min.x, hole.min.y), pos2(hole.min.x, hole.max.y)),
		Rect::from_min_max(pos2(hole.max.x, hole.min.y), pos2(rect.max.x, hole.max.y)),
	];
	pieces
		.into_iter()
		.filter(|piece| piece.is_positive())
		.map(|piece| Shape::rect_filled(piece, CornerRadius::ZERO, color))
		.collect()
}
