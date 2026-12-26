use super::style::DocumentStyle;
use super::{
	AREA, BOTTOM, BOTTOM_SCROLLBAR, BUTTONS, CONTROL_BAR, DOCUMENT_BAR, HORIZONTAL_RULER, INNER, RIGHT_SCROLLBAR, ROW, RULER_CORNER, SHELF, SWATCHES, TOOL_OPTIONS, TOOLS, TOP_RULER, VERTICAL_RULER,
	VIEWPORT, VIEWPORT_CONTAINER,
};
use crate::components::layout::atoms;
use egui::{Align2, Atom, AtomExt, AtomKind, ContainerAtom, Frame, IdSalt, IntoSizedResult, Rect, SizedAtomKind, TextWrapMode, Vec2, vec2};

fn room<'a>(name: &str, size: impl FnOnce(Vec2) -> Vec2 + 'a) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty {
			size: Some(size(args.available_size)),
		},
	})
	.atom_id(IdSalt::new(name))
	.atom_align(Align2::LEFT_TOP)
}

fn rest<'a>(name: &str) -> Atom<'a> {
	room(name, |room| room).atom_shrink(true)
}

pub(super) fn slot(custom: &[(IdSalt, Rect)], name: &str) -> Rect {
	atoms::custom_rect(custom, IdSalt::new(name)).unwrap_or(Rect::NOTHING)
}

pub(super) fn horizontal<'a>() -> ContainerAtom<'a> {
	ContainerAtom::new(())
		.gap(0.)
		.min_size(Vec2::splat(f32::NEG_INFINITY))
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend)
}

pub(super) fn vertical<'a>() -> ContainerAtom<'a> {
	horizontal().direction(egui::Direction::TopDown)
}

pub(super) fn document<'a>(style: &DocumentStyle) -> ContainerAtom<'a> {
	let height = style.control_bar_height;
	let mut document = vertical();
	document.push_right(room(CONTROL_BAR, move |room| vec2(room.x, height)));
	document.push_right(rest(AREA));
	document
}

pub(super) fn control_bar<'a>(style: &DocumentStyle) -> ContainerAtom<'a> {
	let mut bar = horizontal().frame(style.control_bar);
	bar.push_right(rest(ROW));
	bar
}

pub(super) fn control_bar_row<'a>(style: &DocumentStyle, tool_options: f32, document_bar: f32, height: f32) -> ContainerAtom<'a> {
	let mut row = horizontal();
	row.push_right(Atom::custom(IdSalt::new(TOOL_OPTIONS), vec2(tool_options, height)).atom_align(Align2::LEFT_TOP));
	row.push_right(Atom::grow().atom_size(vec2(style.spacer_min_width, 0.)));
	row.push_right(Atom::custom(IdSalt::new(DOCUMENT_BAR), vec2(document_bar, height)).atom_align(Align2::LEFT_TOP));
	row
}

pub(super) fn tool_shelf_and_viewport_area<'a>(shelf_width: f32) -> ContainerAtom<'a> {
	let mut area = horizontal();
	area.push_right(room(SHELF, move |room| vec2(shelf_width, room.y)));
	area.push_right(rest(VIEWPORT_CONTAINER));
	area
}

pub(super) fn tool_shelf<'a>(style: &DocumentStyle, width: f32) -> ContainerAtom<'a> {
	let layout = &style.tool_shelf;
	let mut container = ContainerAtom::new(())
		.direction(egui::Direction::TopDown)
		.gap(layout.gap)
		.frame(layout.frame)
		.min_size(layout.min_size)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	container.push_right(rest(TOOLS));
	for (name, row) in [SWATCHES, BUTTONS].into_iter().zip(style.working_colors) {
		container.push_right(Atom::custom(IdSalt::new(name), vec2(width, row.row_height)).atom_align(Align2::LEFT_TOP));
	}
	container
}

pub(super) fn viewport_container<'a>(style: &DocumentStyle, rulers: bool) -> ContainerAtom<'a> {
	let margin = style.viewport_margin;
	let mut container = vertical();
	if rulers {
		container.push_right(room(TOP_RULER, move |room| vec2(room.x, margin.topf())));
	}
	container.push_right(rest(INNER));
	container.push_right(room(BOTTOM, move |room| vec2(room.x, margin.bottomf())));
	container
}

fn ruler_corner<'a>(style: &DocumentStyle, height: f32) -> ContainerAtom<'a> {
	let mut corner = ContainerAtom::new(())
		.frame(style.ruler_corner)
		.min_size(vec2(style.ruler_corner_width, height))
		.align2(Align2::RIGHT_BOTTOM)
		.gap(0.)
		.wrap_mode(TextWrapMode::Extend);
	let mut origin = vertical();
	origin.push_right(Atom::container(ContainerAtom::new(()).frame(style.ruler_origin).min_size(style.ruler_origin_size)));
	corner.push_right(Atom::container(origin));
	let border = ContainerAtom::new(())
		.frame(Frame::new().fill(style.ruler_border.color))
		.min_size(Vec2::splat(style.ruler_border.width));
	let mut joint = ContainerAtom::new(()).min_size(vec2(style.ruler_border.width, height)).align2(Align2::RIGHT_BOTTOM);
	joint.push_right(Atom::container(border));
	corner.push_right(Atom::container(joint));
	corner
}

pub(super) fn top_ruler_row<'a>(style: &DocumentStyle, height: f32) -> ContainerAtom<'a> {
	let mut row = horizontal().frame(style.ruler_or_scrollbar);
	row.push_right(Atom::container(ruler_corner(style, height)).atom_id(IdSalt::new(RULER_CORNER)).atom_align(Align2::LEFT_TOP));
	row.push_right(rest(HORIZONTAL_RULER));
	row.push_right(Atom::default().atom_size(vec2(style.viewport_margin.rightf(), 0.)));
	row
}

pub(super) fn viewport_row<'a>(style: &DocumentStyle, rulers: bool, height: f32) -> ContainerAtom<'a> {
	let margin = style.viewport_margin;
	let side = |name: &str, width: f32| {
		let filled = ContainerAtom::new(()).frame(style.ruler_or_scrollbar).min_size(vec2(width, height));
		Atom::container(filled).atom_id(IdSalt::new(name)).atom_align(Align2::LEFT_TOP)
	};
	let mut row = horizontal();
	if rulers {
		row.push_right(side(VERTICAL_RULER, margin.leftf()));
	}
	row.push_right(rest(VIEWPORT));
	row.push_right(side(RIGHT_SCROLLBAR, margin.rightf()));
	row
}

pub(super) fn bottom_scrollbar_row<'a>(style: &DocumentStyle) -> ContainerAtom<'a> {
	let mut row = horizontal().frame(style.bottom_scrollbar);
	row.push_right(rest(BOTTOM_SCROLLBAR));
	row.push_right(Atom::default().atom_size(vec2(style.viewport_margin.rightf(), 0.)));
	row
}
