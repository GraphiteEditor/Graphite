use crate::components::editor::{self, Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::node_section::NodeSectionStyle;
use crate::components::widgets::widget_layout::{self, SpanStyle};
use crate::components::window::panel::BODY_PADDING_BOTTOM;
use crate::theme::{self, *};
use crate::utility_functions::auto_scroll::AutoScroller;
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, AtomKind, ContainerAtom, Direction, Frame, Id, IdSalt, IntoSizedResult, Key, Margin, Pos2, Rect, ScrollArea, Sense, SizedAtomKind, Stroke, TextWrapMode, Ui, UiBuilder,
	Vec2, pos2, vec2,
};
use graphite_editor::messages::layout::utility_types::layout_widget::LayoutTarget;
use graphite_wasm_wrapper::EditorCommand;

const PADDING_TOP: f32 = 4.;
const DRAG_THRESHOLD: f32 = 5.;
const INSERT_MARK_HEIGHT: f32 = 5.;

const SECTIONS: &str = "sections";
const LAYOUT: &str = "layout";

#[derive(Clone, Debug)]
pub(crate) struct InspectorStyle {
	pub layout: AtomLayoutStyle,
	pub sections: AtomLayoutStyle,
	pub insert_mark: Stroke,
}

impl WidgetStyle for InspectorStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> InspectorStyle {
	InspectorStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			frame: Frame::new().inner_margin(Margin {
				bottom: BODY_PADDING_BOTTOM as i8,
				..Margin::ZERO
			}),
			..Default::default()
		},
		sections: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			frame: Frame::new().inner_margin(Margin {
				top: PADDING_TOP as i8,
				..Margin::ZERO
			}),
			..Default::default()
		},
		insert_mark: Stroke::new(INSERT_MARK_HEIGHT, COLOR_E_NEARWHITE),
	}
}

fn column<'a>(style: &AtomLayoutStyle, atom: Atom<'a>) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(())
		.direction(Direction::TopDown)
		.gap(style.gap)
		.frame(style.frame)
		.min_size(style.min_size)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	container.push_right(atom);
	container
}

fn filling<'a>(salt: &'static str) -> Atom<'a> {
	AtomKind::closure(|_, args| IntoSizedResult {
		intrinsic_size: Vec2::ZERO,
		sized: SizedAtomKind::Empty { size: Some(args.available_size) },
	})
	.atom_id(IdSalt::new(salt))
	.atom_align(Align2::LEFT_TOP)
}

fn sections_column<'a>(style: &AtomLayoutStyle, layout: Vec2) -> ContainerAtom<'a> {
	column(style, Atom::custom(IdSalt::new(LAYOUT), layout).atom_align(Align2::LEFT_TOP))
}

#[derive(Clone, Default)]
struct State {
	drag_state: Option<DragState>,
	auto_scroller: AutoScroller,
	scroll_top: f32,
	max_scroll_top: f32,
}

#[derive(Clone, Copy)]
struct DragState {
	node_id: u64,
	start: Pos2,
	active: bool,
	from_index: Option<usize>,
	insert_index: Option<usize>,
	last_y: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct ReorderableSection {
	pub node_id: u64,
	pub rect: Rect,
	pub content_above: Option<f32>,
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	let body = ui.max_rect();
	let mut state: State = take_state(ui, id).unwrap_or_default();
	let style: InspectorStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	let section_gap = theme::style::<NodeSectionStyle>(ui, &Classes::default(), WidgetState::Inactive).gap;
	let custom = column(&style.layout, filling(SECTIONS)).measure(ui, body.size()).paint_at(ui, body);
	let sections = atoms::custom_rect(&custom, IdSalt::new(SECTIONS)).unwrap_or(Rect::NOTHING);

	process_events(ui, cx, &mut state, sections);

	let scrolled = state.auto_scroller.frame(ui.input(|input| input.time));
	if state.auto_scroller.running() {
		ui.ctx().request_repaint();
	}

	let mut sections_ui = ui.new_child(UiBuilder::new().id_salt("inspector_sections").max_rect(sections));
	sections_ui.shrink_clip_rect(sections);
	let offset = (scrolled != 0.).then(|| (state.scroll_top + scrolled).clamp(0., state.max_scroll_top));
	let scroll_area = |area: ScrollArea| {
		let area = area.auto_shrink(false);
		match offset {
			Some(offset) => area.vertical_scroll_offset(offset),
			None => area,
		}
	};

	let output = scrollbar::show_area(&mut sections_ui, id.with("scroll"), Look::SCROLLABLE, [false, true], scroll_area, |ui| {
		ui.spacing_mut().item_spacing = Vec2::ZERO;
		let top = ui.cursor().min;
		let width = ui.available_width();
		let column = sections_column(&style.sections, vec2(width, 0.));
		let empty = atoms::natural_size(ui, column.clone());
		let custom = column.measure(ui, empty).paint_at(ui, Rect::from_min_size(top, empty));
		let Some(layout_slot) = atoms::custom_rect(&custom, IdSalt::new(LAYOUT)) else {
			return;
		};
		let mut contents = ui.new_child(UiBuilder::new().id_salt("inspector_layout").max_rect(Rect::from_min_size(layout_slot.min, vec2(width, f32::INFINITY))));
		cx.with_layout(
			|stores| &mut stores.portfolio.inspector_layout,
			|cx, layout| widget_layout::show(&mut contents, cx, layout, LayoutTarget::Inspector, SpanStyle::default()),
		);
		let height = contents.min_rect().max.y - top.y;
		ui.allocate_exact_size(vec2(ui.available_width(), height.max(empty.y)), Sense::hover());

		if let Some(drag) = state.drag_state.as_mut().filter(|drag| drag.active) {
			let marker = editor::frame(ui.ctx(), |frame| {
				insert_marker(&frame.reorderable_sections, drag.last_y, sections.min.y, style.insert_mark.width, section_gap)
			});
			drag.insert_index = marker.map(|(index, _)| index);
			if let Some((_, rect)) = marker {
				ui.painter().rect_filled(rect, 0, style.insert_mark.color);
			}
		}
	});
	state.scroll_top = output.state.clamped_offset().y;
	state.max_scroll_top = (output.content_size.y - output.inner_rect.height()).max(0.);

	if let Some((node_id, start)) = editor::frame(ui.ctx(), |frame| frame.section_press) {
		state.drag_state = Some(DragState {
			node_id,
			start,
			active: false,
			from_index: None,
			insert_index: None,
			last_y: start.y,
		});
	}
	keep_state(ui, id, state);
}

fn process_events(ui: &Ui, cx: &mut Cx, state: &mut State, container: Rect) {
	let (pointer, any_released, secondary_pressed, escape, focused, alt) = ui.input(|input| {
		(
			input.pointer.latest_pos(),
			input.pointer.any_released(),
			input.pointer.secondary_pressed(),
			input.key_pressed(Key::Escape),
			input.focused,
			input.modifiers.alt,
		)
	});

	if state.drag_state.is_some_and(|drag| drag.active) && (!focused || escape || secondary_pressed) {
		abort_drag(state);
	}

	if !any_released && !ui.input(|input| input.pointer.primary_down()) {
		abort_drag(state);
	}

	let Some(drag) = state.drag_state.as_mut() else { return };

	if let Some(pointer) = pointer {
		if !drag.active && (pointer - drag.start).length() > DRAG_THRESHOLD {
			drag.active = true;
			let node_id = drag.node_id;
			drag.from_index = editor::last_frame(ui.ctx(), |last| last.reorderable_sections.iter().position(|section| section.node_id == node_id));
		}
		if drag.active && ui.input(|input| input.pointer.delta() != Vec2::ZERO) {
			drag.last_y = pointer.y;
			state.auto_scroller.update(container, pointer, 1.);
		}
	}

	if any_released {
		if drag.active {
			editor::frame(ui.ctx(), |frame| frame.section_click_suppressed = true);

			let duplicate = alt;
			let node_id = drag.node_id;

			if let (Some(insert_index), Some(from_index)) = (drag.insert_index, drag.from_index) {
				let into_own_slot = insert_index == from_index || insert_index == from_index + 1;
				if duplicate || !into_own_slot {
					cx.send(EditorCommand::ReorderInspectorSection { node_id, insert_index, duplicate });
				}
			}
		}
		abort_drag(state);
	}

	editor::frame(ui.ctx(), |frame| frame.section_dragging = state.drag_state.is_some_and(|drag| drag.active));
}

fn abort_drag(state: &mut State) {
	state.auto_scroller.stop();
	state.drag_state = None;
}

fn insert_marker(sections: &[ReorderableSection], y: f32, top: f32, mark_height: f32, section_gap: f32) -> Option<(usize, Rect)> {
	let first = sections.first()?;
	let index = sections.iter().take_while(|section| y >= section.rect.center().y).count();

	let marker_y = if index == 0 {
		(first.content_above.unwrap_or(top) + first.rect.min.y) / 2.
	} else if index >= sections.len() {
		sections[sections.len() - 1].rect.max.y + section_gap / 2.
	} else {
		(sections[index - 1].rect.max.y + sections[index].rect.min.y) / 2.
	};

	Some((index, Rect::from_center_size(pos2(first.rect.center().x, marker_y), vec2(first.rect.width(), mark_height))))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn insert_marker_gaps() {
		let section = |top: f32, bottom: f32| ReorderableSection {
			node_id: 0,
			rect: Rect::from_min_max(pos2(4., top), pos2(100., bottom)),
			content_above: None,
		};
		let sections = [section(10., 50.), section(58., 98.)];
		let gap = |y: f32| insert_marker(&sections, y, 0., INSERT_MARK_HEIGHT, 8.).map(|(index, marker)| (index, marker.center().y));
		assert_eq!(gap(29.), Some((0, 5.)));
		assert_eq!(gap(30.), Some((1, 54.)));
		assert_eq!(gap(78.), Some((2, 102.)));
		assert_eq!(insert_marker(&[], 0., 0., INSERT_MARK_HEIGHT, 8.), None);
	}
}
