use crate::components::editor::{self, Cx, Unmount, keep_mounted, take_state};
use crate::components::layout::atoms;
use crate::components::layout::scrollbar::{self, Look};
use crate::components::widgets::node_section::NodeSectionStyle;
use crate::components::widgets::widget_layout::{self, SpanStyle};
use crate::components::window::panel::BODY_PADDING_BOTTOM;
use crate::input::window_lost_focus;
use crate::managers::drag_toggle::{DragToggle, Member};
use crate::theme::{self, *};
use crate::utility_functions::auto_scroll::AutoScroller;
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, AtomKind, ContainerAtom, Direction, Event, Frame, Id, IdSalt, IntoSizedResult, Key, Margin, PointerButton, Pos2, Rect, ScrollArea, Sense, SizedAtomKind, Stroke,
	TextWrapMode, Ui, UiBuilder, Vec2, pos2, vec2,
};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget};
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
	visibility_toggle: DragToggle<u64, ()>,
	auto_scroller: AutoScroller,
	scroll_top: f32,
	max_scroll_top: f32,
}

#[derive(Clone, Copy)]
struct DragState {
	node_id: u64,
	start: Pos2,
	active: bool,
	last_y: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct ReorderableSection {
	pub node_id: u64,
	pub rect: Rect,
	pub content_above: Option<f32>,
}

/// A section's header as drawn this frame, which a middle press or drag toggles the visibility of.
#[derive(Clone, Copy)]
pub(crate) struct SectionHeader {
	pub node_id: u64,
	pub rect: Rect,
	pub visible: bool,
}

impl Unmount for State {
	fn unmount(self, _: &Ui, cx: &mut Cx, _: Id) {
		visibility_toggle_ended(cx, self.visibility_toggle.engaged());
	}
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

		if let Some(drag) = state.drag_state.filter(|drag| drag.active) {
			let marker = editor::frame(ui.ctx(), |frame| {
				insert_marker(&frame.reorderable_sections, drag.last_y, sections.min.y, style.insert_mark.width, section_gap)
			});
			if let Some(rect) = marker {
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
			last_y: start.y,
		});
	}
	toggle_visibility(ui, cx, &mut state);
	keep_mounted(ui, id, state);
}

/// Middle-clicking a section's header toggles its node's visibility, and dragging on across other headers does the same to theirs.
fn toggle_visibility(ui: &Ui, cx: &mut Cx, state: &mut State) {
	let (middle_pressed, middle_down, other_button_down, focused) = ui.input(|input| {
		let pointer = &input.pointer;
		(
			pointer.button_pressed(PointerButton::Middle),
			pointer.middle_down(),
			pointer.primary_down() || pointer.secondary_down(),
			input.focused,
		)
	});
	if !middle_pressed && !state.visibility_toggle.engaged() {
		return;
	}

	let headers = editor::frame(ui.ctx(), |frame| frame.section_headers.clone());
	let member = |node_id: u64| {
		let header = headers.iter().find(|header| header.node_id == node_id)?;
		Some(Member { group: (), state: header.visible })
	};
	let header_at = |position: Pos2| {
		let header = headers.iter().find(|header| header.rect.contains(position))?;
		(ui.ctx().layer_id_at(position) == Some(ui.layer_id())).then_some(header.node_id)
	};

	for event in ui.input(|input| input.events.clone()) {
		match event {
			Event::PointerButton {
				pos,
				button: PointerButton::Middle,
				pressed: true,
				..
			} if !other_button_down => {
				let Some((node_id, member)) = header_at(pos).and_then(|node_id| Some((node_id, member(node_id)?))) else {
					continue;
				};
				state.visibility_toggle.press_engaged(node_id, member);
				cx.send(EditorCommand::StartTransaction {});
				cx.send(EditorCommand::ToggleNodeVisibilityInspector { id: node_id });
			}
			Event::PointerMoved(position) => {
				let Some(entered) = header_at(position) else { continue };
				for id in state.visibility_toggle.enter(entered, member) {
					cx.send(EditorCommand::ToggleNodeVisibilityInspector { id });
				}
			}
			Event::PointerButton {
				button: PointerButton::Middle,
				pressed: false,
				..
			} => visibility_toggle_ended(cx, state.visibility_toggle.release()),
			_ => {}
		}
	}

	if !middle_down || !focused {
		visibility_toggle_ended(cx, state.visibility_toggle.cancel());
	}
}

fn visibility_toggle_ended(cx: &mut Cx, engaged: bool) {
	if engaged {
		cx.send(EditorCommand::EndTransaction {});
	}
}

fn process_events(ui: &Ui, cx: &mut Cx, state: &mut State, container: Rect) {
	let (latest_pointer, release, primary_down, secondary_pressed, escape, lost_focus) = ui.input(|input| {
		let release = input.events.iter().enumerate().find_map(|(index, event)| match event {
			Event::PointerButton {
				pos,
				button: PointerButton::Primary,
				pressed: false,
				modifiers,
			} => Some((index, (*pos, *modifiers))),
			_ => None,
		});
		// Escape is too late to cancel once the section is dropped
		let during_drag = &input.events[..release.map_or(input.events.len(), |(index, _)| index)];
		let escape = during_drag.iter().any(|event| matches!(event, Event::Key { key: Key::Escape, pressed: true, .. }));
		(
			input.pointer.latest_pos(),
			release.map(|(_, release)| release),
			input.pointer.primary_down(),
			input.pointer.secondary_pressed(),
			escape,
			window_lost_focus(input),
		)
	});

	if lost_focus || (state.drag_state.is_some_and(|drag| drag.active) && (escape || secondary_pressed)) {
		abort_drag(state);
	}

	if release.is_none() && !primary_down {
		abort_drag(state);
	}

	let Some(drag) = state.drag_state.as_mut() else { return };

	// The dragged section goes away if something else is selected during the drag, even if that's since the last frame it was drawn in
	let node_id = drag.node_id;
	let from_index =
		editor::last_frame(ui.ctx(), |last| last.reorderable_sections.iter().position(|section| section.node_id == node_id)).filter(|_| has_section(&cx.stores.portfolio.inspector_layout, node_id));
	let Some(from_index) = from_index else {
		abort_drag(state);
		return;
	};

	if let Some(pointer) = release.map(|(position, _)| position).or(latest_pointer) {
		if !drag.active && (pointer - drag.start).length() > DRAG_THRESHOLD {
			drag.active = true;
		}
		if drag.active && (release.is_some() || ui.input(|input| input.pointer.delta() != Vec2::ZERO)) {
			drag.last_y = pointer.y;
			state.auto_scroller.update(container, pointer, 1.);
		}
	}

	if let Some((_, modifiers)) = release {
		if drag.active {
			editor::frame(ui.ctx(), |frame| frame.section_click_suppressed = true);

			// The marker was last drawn before the move that may have come along with this release
			let insert_index = editor::last_frame(ui.ctx(), |last| insert_index(&last.reorderable_sections, drag.last_y));

			let duplicate = modifiers.alt;
			let into_own_slot = insert_index == from_index || insert_index == from_index + 1;
			if duplicate || !into_own_slot {
				cx.send(EditorCommand::ReorderInspectorSection { node_id, insert_index, duplicate });
			}
		}
		abort_drag(state);
	}

	editor::frame(ui.ctx(), |frame| frame.section_dragging = state.drag_state.is_some_and(|drag| drag.active));
}

fn has_section(layout: &Layout, node_id: u64) -> bool {
	layout.0.iter().any(|group| match group {
		LayoutGroup::NodeSection(section) => section.id == node_id || has_section(&section.layout, node_id),
		_ => false,
	})
}

fn abort_drag(state: &mut State) {
	state.auto_scroller.stop();
	state.drag_state = None;
}

fn insert_index(sections: &[ReorderableSection], y: f32) -> usize {
	sections.iter().take_while(|section| y >= section.rect.center().y).count()
}

fn insert_marker(sections: &[ReorderableSection], y: f32, top: f32, mark_height: f32, section_gap: f32) -> Option<Rect> {
	let first = sections.first()?;
	let index = insert_index(sections, y);

	let marker_y = if index == 0 {
		(first.content_above.unwrap_or(top) + first.rect.min.y) / 2.
	} else if index >= sections.len() {
		sections[sections.len() - 1].rect.max.y + section_gap / 2.
	} else {
		(sections[index - 1].rect.max.y + sections[index].rect.min.y) / 2.
	};

	Some(Rect::from_center_size(pos2(first.rect.center().x, marker_y), vec2(first.rect.width(), mark_height)))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use egui::Modifiers;
	use egui_kittest::Harness;
	use graphite_editor::messages::prelude::Message;

	struct Inspector {
		stores: Stores,
		commands: Vec<Message>,
	}

	fn section(id: u64, visible: bool, disabled: bool) -> LayoutGroup {
		let mut section = LayoutGroup::section("Blur", None, "", visible, false, false, id, Layout(vec![LayoutGroup::row(Vec::new())]));
		if let LayoutGroup::NodeSection(section) = &mut section {
			section.disabled = disabled;
		}
		section
	}

	fn inspector<'a>(sections: Vec<LayoutGroup>) -> Harness<'a, Inspector> {
		let mut stores = Stores::default();
		stores.portfolio.inspector_layout = Layout(sections);
		let mut harness = Harness::builder()
			.with_size(vec2(300., 300.))
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, inspector: &mut Inspector| {
					let mut cx = Cx {
						stores: &mut inspector.stores,
						commands: &mut inspector.commands,
					};
					show(ui, &mut cx, Id::unique("inspector"));
				},
				Inspector { stores, commands: Vec::new() },
			);
		harness.run();
		harness
	}

	fn header(harness: &Harness<Inspector>, node_id: u64) -> Pos2 {
		let headers = editor::frame(&harness.ctx, |frame| frame.section_headers.clone());
		headers.iter().find(|header| header.node_id == node_id).expect("the section is shown").rect.center()
	}

	fn left_button(pos: Pos2, pressed: bool) -> Event {
		Event::PointerButton {
			pos,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		}
	}

	fn draggable_section(id: u64) -> LayoutGroup {
		let mut section = section(id, true, false);
		if let LayoutGroup::NodeSection(section) = &mut section {
			section.draggable = true;
		}
		section
	}

	#[test]
	fn a_section_released_in_the_frame_of_its_last_move_lands_in_the_gap_it_was_moved_to() {
		let mut harness = inspector([1, 2, 3].map(draggable_section).to_vec());
		let [first, second, third] = [1, 2, 3].map(|id| header(&harness, id));
		let reordered = |insert_index| {
			Message::from(EditorCommand::ReorderInspectorSection {
				node_id: 1,
				insert_index,
				duplicate: false,
			})
		};

		// Released in the frame the drag begins, then in the frame after it was over another gap
		for (over_before, released_at, insert_index) in [(None, second, 2), (Some(second), third, 3)] {
			harness.state_mut().commands.clear();
			harness.hover_at(first);
			harness.event(left_button(first, true));
			harness.step();
			if let Some(position) = over_before {
				harness.hover_at(position + vec2(0., 2.));
				harness.step();
			}

			let position = released_at + vec2(0., 2.);
			harness.input_mut().events.extend([Event::PointerMoved(position), left_button(position, false)]);
			harness.run();
			assert_eq!(harness.state().commands, [reordered(insert_index)]);
		}
	}

	#[test]
	fn a_section_lands_where_it_was_released_whatever_the_pointer_and_keys_do_after() {
		let mut harness = inspector([1, 2, 3].map(draggable_section).to_vec());
		let [first, second] = [1, 2].map(|id| header(&harness, id));
		harness.hover_at(first);
		harness.event(left_button(first, true));
		harness.step();

		let position = second + vec2(0., 2.);
		let release = Event::PointerButton {
			pos: position,
			button: PointerButton::Primary,
			pressed: false,
			modifiers: Modifiers::ALT,
		};
		harness.input_mut().events.extend([Event::PointerMoved(position), release, Event::PointerMoved(first)]);
		harness.run();
		let duplicated = EditorCommand::ReorderInspectorSection {
			node_id: 1,
			insert_index: 2,
			duplicate: true,
		};
		assert_eq!(harness.state().commands, [Message::from(duplicated)]);
	}

	#[test]
	fn a_drag_ends_once_its_section_is_no_longer_shown() {
		let mut harness = inspector([1, 2].map(draggable_section).to_vec());
		let [first, second] = [1, 2].map(|id| header(&harness, id));
		harness.hover_at(second);
		harness.event(left_button(second, true));
		harness.hover_at(first - vec2(0., 2.));
		harness.step();

		// Released in the same frame as something else is shown
		harness.state_mut().stores.portfolio.inspector_layout = Layout(vec![draggable_section(3)]);
		harness.event(left_button(first - vec2(0., 2.), false));
		harness.run();
		assert!(harness.state().commands.is_empty());
	}

	fn middle_button(harness: &mut Harness<Inspector>, pos: Pos2, pressed: bool) {
		harness.hover_at(pos);
		harness.event(Event::PointerButton {
			pos,
			button: PointerButton::Middle,
			pressed,
			modifiers: Modifiers::NONE,
		});
		harness.run();
	}

	fn toggled(ids: &[u64]) -> Vec<Message> {
		let toggles = ids.iter().map(|&id| EditorCommand::ToggleNodeVisibilityInspector { id }.into());
		std::iter::once(EditorCommand::StartTransaction {}.into())
			.chain(toggles)
			.chain([EditorCommand::EndTransaction {}.into()])
			.collect()
	}

	#[test]
	fn insert_marker_gaps() {
		let section = |top: f32, bottom: f32| ReorderableSection {
			node_id: 0,
			rect: Rect::from_min_max(pos2(4., top), pos2(100., bottom)),
			content_above: None,
		};
		let sections = [section(10., 50.), section(58., 98.)];
		let gap = |y: f32| insert_marker(&sections, y, 0., INSERT_MARK_HEIGHT, 8.).map(|marker| (insert_index(&sections, y), marker.center().y));
		assert_eq!(gap(29.), Some((0, 5.)));
		assert_eq!(gap(30.), Some((1, 54.)));
		assert_eq!(gap(78.), Some((2, 102.)));
		assert_eq!(insert_marker(&[], 0., 0., INSERT_MARK_HEIGHT, 8.), None);
	}

	#[test]
	fn middle_clicking_a_section_header_toggles_its_node_once() {
		let mut harness = inspector(vec![section(1, true, false), section(2, true, false)]);
		let position = header(&harness, 2);
		middle_button(&mut harness, position, true);
		middle_button(&mut harness, position, false);
		assert_eq!(harness.state().commands, toggled(&[2]));
	}

	#[test]
	fn a_middle_drag_across_headers_toggles_those_that_started_alike_as_one_step() {
		let mut harness = inspector(vec![section(1, true, false), section(2, false, false), section(3, true, false)]);
		let positions = [1, 2, 3].map(|id| header(&harness, id));
		middle_button(&mut harness, positions[0], true);
		for position in [positions[1], positions[2], positions[1]] {
			harness.hover_at(position);
			harness.run();
		}
		middle_button(&mut harness, positions[1], false);
		assert_eq!(harness.state().commands, toggled(&[1, 3]));
	}

	#[test]
	fn a_disabled_section_offers_no_header_to_middle_click() {
		let harness = inspector(vec![section(1, true, true)]);
		assert!(editor::frame(&harness.ctx, |frame| frame.section_headers.is_empty()));
	}
}
