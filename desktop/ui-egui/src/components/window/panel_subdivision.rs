use super::panel::{self, PanelActions, PanelProps, TabLabel};
use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::{self, FlexItem};
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, CursorIcon, Direction, Frame, Id, IdSalt, Key, PointerButton, Pos2, Rect, Response, Sense, TextWrapMode, Ui, UiBuilder, vec2};
use graphite_desktop_ui_types::MULTICLICK_TIMEOUT;
use graphite_editor::messages::context_menu::ContextMenuArea;
use graphite_editor::messages::layout::utility_types::tooltip_markdown::escape_markdown;
use graphite_editor::messages::portfolio::utility_types::{PanelGroupState, PanelLayoutSubdivision, PanelType, SplitChild};
use graphite_wasm_wrapper::EditorCommand;

const GUTTER: f32 = 4.;
const MIN_PANEL_SIZE: f32 = 100.;
const MIN_SUBDIVISION_HEIGHT: f32 = 28.;
const DOCUMENT_PANEL_SHARE: f64 = 0.8;
const EQUAL_PANEL_SHARE: f64 = 0.5;
const HOVER_DELAY: f64 = 0.1;

const CHILD: &str = "child";
const GUTTER_SLOT: &str = "gutter";

#[derive(Clone, Debug)]
pub(crate) struct PanelSubdivisionStyle {
	pub min_height: f32,
	pub gutter: f32,
	pub gutter_frame: Frame,
	pub gutter_transition: f32,
	pub gutter_transition_delay: f64,
}

impl WidgetStyle for PanelSubdivisionStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> PanelSubdivisionStyle {
	css(args.state)
}

fn css(state: WidgetState) -> PanelSubdivisionStyle {
	let lit = matches!(state, WidgetState::Hovered | WidgetState::Active);
	PanelSubdivisionStyle {
		min_height: MIN_SUBDIVISION_HEIGHT,
		gutter: GUTTER,
		gutter_frame: Frame::new().fill(if lit { COLOR_5_DULLGRAY } else { Color32::TRANSPARENT }).corner_radius(2),
		gutter_transition: 0.2,
		gutter_transition_delay: if lit { HOVER_DELAY } else { 0. },
	}
}

#[derive(Clone)]
struct SizeOverrides {
	base: Vec<f64>,
	sizes: Vec<f64>,
	drag: Option<GutterDrag>,
}

#[derive(Clone, Copy)]
struct GutterDrag {
	next_index: usize,
	start_sizes: (f32, f32),
	adjacent_total: f64,
	start_pointer: f32,
	moved: bool,
}

pub(crate) fn show_root(ui: &mut Ui, cx: &mut Cx) {
	let rect = ui.max_rect();
	let root = cx.stores.portfolio.panel_layout.root.clone();
	show(ui, cx, &root, rect, &mut Vec::new());
}

fn is_document_group(state: &PanelGroupState) -> bool {
	state.tabs.iter().any(|tab| matches!(tab, PanelType::Document | PanelType::Welcome))
}

fn show(ui: &mut Ui, cx: &mut Cx, subdivision: &PanelLayoutSubdivision, rect: Rect, split_path: &mut Vec<u32>) {
	match subdivision {
		PanelLayoutSubdivision::PanelGroup { id, state } => show_group(ui, cx, id.0, state, rect),
		PanelLayoutSubdivision::Split { children } => {
			let horizontal = split_path.len().is_multiple_of(2);
			let split_id = Id::unique(("panel-split", split_path.as_slice()));
			let overrides_id = split_id.with("overrides");
			let mut overrides = take_state::<SizeOverrides>(ui, overrides_id).filter(|overrides| overrides.base.iter().eq(children.iter().map(|child| &child.size)));

			// Apply the drag before laying out either panel so both follow the pointer in the same frame
			drag_gutter(ui, cx, split_id, &mut overrides, horizontal, split_path);
			let sizes: Vec<f64> = match &overrides {
				Some(overrides) => overrides.sizes.clone(),
				None => children.iter().map(|child| child.size).collect(),
			};

			let style: PanelSubdivisionStyle = theme::style(ui, &Classes::default(), WidgetState::Inactive);
			let (extent, across) = if horizontal { (rect.width(), rect.height()) } else { (rect.height(), rect.width()) };
			let lengths = lengths(&sizes, extent, horizontal, &style);

			let custom = split(&lengths, style.gutter, across, horizontal).measure(ui, rect.size()).paint_at(ui, rect);
			let part = |salt: &str, index: usize| atoms::custom_rect(&custom, IdSalt::new((salt, index))).unwrap_or(Rect::NOTHING);
			for (index, child) in children.iter().enumerate() {
				if index > 0 {
					let gutter = part(GUTTER_SLOT, index);
					show_gutter(ui, cx, gutter, split_id.with(index), &mut overrides, children, &sizes, &lengths, index, horizontal, split_path);
				}
				split_path.push(index as u32);
				show(ui, cx, &child.subdivision, part(CHILD, index), split_path);
				split_path.pop();
			}
			if let Some(overrides) = overrides {
				keep_state(ui, overrides_id, overrides);
			}
		}
	}
}

fn split<'a>(lengths: &[f32], gutter: f32, across: f32, horizontal: bool) -> ContainerAtom<'a> {
	let direction = if horizontal { Direction::LeftToRight } else { Direction::TopDown };
	let size = |length: f32| if horizontal { vec2(length, across) } else { vec2(across, length) };
	let mut container = ContainerAtom::new(()).direction(direction).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	for (index, length) in lengths.iter().enumerate() {
		if index > 0 {
			container.push_right(Atom::custom(IdSalt::new((GUTTER_SLOT, index)), size(gutter)).atom_align(Align2::LEFT_TOP));
		}
		container.push_right(Atom::custom(IdSalt::new((CHILD, index)), size(*length)).atom_align(Align2::LEFT_TOP));
	}
	container
}

fn lengths(sizes: &[f64], extent: f32, horizontal: bool, style: &PanelSubdivisionStyle) -> Vec<f32> {
	let min = if horizontal { 0. } else { style.min_height };
	let items: Vec<FlexItem> = sizes
		.iter()
		.enumerate()
		.map(|(index, size)| FlexItem {
			grow: *size as f32,
			min,
			margin_left: if index > 0 { style.gutter } else { 0. },
			..Default::default()
		})
		.collect();
	flex::resolve(&items, extent)
}

#[allow(clippy::too_many_arguments)]
fn show_gutter(
	ui: &mut Ui,
	cx: &mut Cx,
	gutter: Rect,
	id: Id,
	overrides: &mut Option<SizeOverrides>,
	children: &[SplitChild],
	sizes: &[f64],
	lengths: &[f32],
	next_index: usize,
	horizontal: bool,
	split_path: &[u32],
) {
	let prev_index = next_index - 1;
	// Clicks are sensed apart from drags because egui delays the drags of a widget sensing both
	let response = ui.interact(gutter, id, Sense::drag());
	let clicks = ui.interact(gutter, id.with("clicks"), Sense::click());

	let hovered = response.hovered() || clicks.hovered() || response.dragged();
	let lit = if response.dragged() { WidgetState::Active } else { WidgetState::Hovered };
	let style: PanelSubdivisionStyle = theme::style(ui, &Classes::default(), lit);
	let delay = style.gutter_transition_delay;
	let hovered_since_id = id.with("hovered_since");
	let now = ui.input(|input| input.time);
	let hovered_since = hovered.then(|| take_state(ui, hovered_since_id).unwrap_or(now));
	if let Some(since) = hovered_since {
		keep_state(ui, hovered_since_id, since);
	}
	let shown = hovered_since.is_some_and(|since| now - since >= delay);
	if hovered && !shown {
		ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(delay));
	}
	let opacity = ui.ctx().animate_bool_with_time_and_easing(id.with("hover"), shown, style.gutter_transition, ease);
	if opacity > 0. {
		ui.painter().rect_filled(gutter, style.gutter_frame.corner_radius, with_alpha(style.gutter_frame.fill, opacity));
	}
	if hovered {
		ui.ctx().set_cursor_icon(if horizontal { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
	}

	if pressed_again(ui, &response) {
		let adjacent_sum = sizes[prev_index] + sizes[next_index];
		let previous_has_document = children[prev_index].subdivision.contains_document();
		let next_has_document = children[next_index].subdivision.contains_document();
		let previous_share = match (previous_has_document, next_has_document) {
			(true, false) => DOCUMENT_PANEL_SHARE,
			(false, true) => 1. - DOCUMENT_PANEL_SHARE,
			_ => EQUAL_PANEL_SHARE,
		};
		let mut new_sizes = sizes.to_vec();
		new_sizes[prev_index] = adjacent_sum * previous_share;
		new_sizes[next_index] = adjacent_sum * (1. - previous_share);
		cx.send(EditorCommand::SetPanelGroupSizes {
			split_path: split_path.to_vec(),
			sizes: new_sizes.clone(),
		});
		*overrides = Some(SizeOverrides {
			base: children.iter().map(|child| child.size).collect(),
			sizes: new_sizes,
			drag: None,
		});
		return;
	}

	if response.drag_started()
		&& !response.drag_started_by(PointerButton::Secondary)
		&& let Some(pointer) = ui.input(|input| input.pointer.press_origin()).or(response.interact_pointer_pos())
	{
		*overrides = Some(SizeOverrides {
			base: children.iter().map(|child| child.size).collect(),
			sizes: sizes.to_vec(),
			drag: Some(GutterDrag {
				next_index,
				start_sizes: (lengths[prev_index], lengths[next_index]),
				adjacent_total: sizes[prev_index] + sizes[next_index],
				start_pointer: if horizontal { pointer.x } else { pointer.y },
				moved: false,
			}),
		});
	}
}

fn drag_gutter(ui: &Ui, cx: &mut Cx, split_id: Id, overrides: &mut Option<SizeOverrides>, horizontal: bool, split_path: &[u32]) {
	let Some(state) = overrides else { return };
	let Some(drag) = &mut state.drag else { return };
	let next_index = drag.next_index;
	let prev_index = next_index - 1;
	let Some(response) = ui.ctx().read_response(split_id.with(next_index)) else { return };
	if !response.dragged() && !response.drag_stopped() {
		return;
	}

	if ui.input(|input| input.key_pressed(Key::Escape) || input.pointer.secondary_pressed()) {
		*overrides = None;
		return;
	}

	// The pointer may have moved on in the same frame as the release that ends the drag
	let released_at = ui.input(|input| {
		input.events.iter().find_map(|event| match event {
			egui::Event::PointerButton { pos, pressed: false, .. } => Some(*pos),
			_ => None,
		})
	});
	let pointer_along = |position: Pos2| if horizontal { position.x } else { position.y };
	if let Some(pointer) = released_at.or(response.interact_pointer_pos()).map(pointer_along)
		&& (drag.moved || pointer != drag.start_pointer)
	{
		drag.moved = true;

		let (previous_start, next_start) = drag.start_sizes;
		let mut delta = drag.start_pointer - pointer;
		delta = (next_start + delta).max(MIN_PANEL_SIZE) - next_start;
		delta = previous_start - (previous_start - delta).max(MIN_PANEL_SIZE);
		let adjacent_pixels = previous_start + next_start;
		state.sizes[prev_index] = drag.adjacent_total * f64::from((previous_start - delta) / adjacent_pixels);
		state.sizes[next_index] = drag.adjacent_total * f64::from((next_start + delta) / adjacent_pixels);
	}

	if response.drag_stopped() {
		if drag.moved {
			cx.send(EditorCommand::SetPanelGroupSizes {
				split_path: split_path.to_vec(),
				sizes: state.sizes.clone(),
			});
		}
		state.drag = None;
	}
}

/// Whether a gutter was pressed twice in quick succession, however far apart along it.
fn pressed_again(ui: &Ui, gutter: &Response) -> bool {
	let (pressed, now) = ui.input(|input| (input.pointer.primary_pressed(), input.time));
	if !pressed || !gutter.contains_pointer() {
		return false;
	}

	let latest_press_id = Id::unique("latest_gutter_press");
	let latest_press = ui.data_mut(|data| {
		let latest_press: Option<(Id, f64)> = data.get_temp(latest_press_id);
		data.insert_temp(latest_press_id, (gutter.id, now));
		latest_press
	});
	latest_press.is_some_and(|(pressed_gutter, time)| pressed_gutter == gutter.id && now - time <= MULTICLICK_TIMEOUT.as_secs_f64())
}

fn show_group(ui: &mut Ui, cx: &mut Cx, group: u64, state: &PanelGroupState, rect: Rect) {
	let output = if is_document_group(state) {
		let documents = cx.stores.portfolio.documents.clone();
		let panel_types = if documents.is_empty() {
			vec![PanelType::Welcome]
		} else {
			vec![PanelType::Document; documents.len()]
		};
		let tab_labels = documents
			.iter()
			.map(|document| TabLabel {
				id: Some(document.id.0),
				name: document.name.clone(),
				unsaved: !document.is_saved,
				session: document.session,
				// TODO: Show the path on web tabs too when https://github.com/GraphiteEditor/Graphite/issues/747 makes it available
				tooltip_label: document.path.as_ref().map(|path| escape_markdown(&path.to_string_lossy())).unwrap_or_default(),
				..Default::default()
			})
			.collect();
		let requested_tab = documents.iter().position(|document| Some(document.id) == cx.stores.portfolio.requested_document_id);
		let document_to_rename = cx.stores.portfolio.document_to_rename.take();
		let begin_rename = documents.iter().position(|document| Some(document.id) == document_to_rename);
		let output = panel::show(
			&mut ui.new_child(UiBuilder::new().max_rect(rect)),
			cx,
			PanelProps {
				panel_id: group,
				is_document_panel: true,
				panel_types,
				tab_labels,
				tab_active_index: requested_tab.unwrap_or(cx.stores.portfolio.active_document_index),
				tab_close_buttons: true,
				tab_min_widths: true,
				begin_rename,
				actions: PanelActions {
					click: true,
					close: true,
					reorder: true,
					rename: true,
					empty_space: true,
					session: true,
					group_drop: true,
					split_drop: true,
					context_menu: true,
					..Default::default()
				},
			},
		);
		let frame = ui.ctx().cumulative_frame_nr();
		if let Some(index) = output.clicked
			&& let Some(document) = documents.get(index)
		{
			cx.stores.portfolio.requested_document_id = Some(document.id);
			cx.stores.portfolio.requested_in_frame = Some(frame);
			ui.ctx().request_discard("A clicked tab is highlighted in the frame of its click");
		}
		if let (Some(document_id), Some(requested_in_frame)) = (cx.stores.portfolio.requested_document_id, cx.stores.portfolio.requested_in_frame) {
			if frame > requested_in_frame {
				cx.stores.portfolio.requested_in_frame = None;
				cx.send(EditorCommand::SelectDocument { document_id: document_id.0 });
			} else {
				ui.ctx().request_repaint();
			}
		}
		// Closing the document asks about it by name, so a rename goes first
		if let Some((index, new_name)) = output.renamed.clone()
			&& let Some(document) = documents.get(index)
		{
			cx.send(EditorCommand::RenameDocument { document_id: document.id.0, new_name });
		}
		if let Some(index) = output.closed
			&& let Some(document) = documents.get(index)
		{
			cx.send(EditorCommand::CloseDocumentWithConfirmation { document_id: document.id.0 });
		}
		if output.empty_space_activated {
			cx.send(EditorCommand::NewDocumentDialog {});
		}
		if let Some((old_index, new_index)) = output.reordered
			&& let Some(document) = documents.get(old_index)
		{
			cx.send(EditorCommand::ReorderDocument {
				document_id: document.id.0,
				new_index,
			});
		}
		if let Some(index) = output.session_clicked
			&& let Some(document) = documents.get(index)
		{
			cx.send(EditorCommand::SelectDocument { document_id: document.id.0 });
			cx.send(EditorCommand::FocusPanel { panel_type: PanelType::Collaboration });
		}
		if let Some(index) = output.context_menu_requested
			&& let Some(document) = documents.get(index)
		{
			cx.send(EditorCommand::OpenContextMenu {
				area: ContextMenuArea::DocumentTab { id: document.id },
			});
		}
		output
	} else {
		let tab_labels = state
			.tabs
			.iter()
			.map(|tab| TabLabel {
				name: panel_name(*tab).to_string(),
				..Default::default()
			})
			.collect();
		let output = panel::show(
			&mut ui.new_child(UiBuilder::new().max_rect(rect)),
			cx,
			PanelProps {
				panel_id: group,
				is_document_panel: false,
				panel_types: state.tabs.clone(),
				tab_labels,
				tab_active_index: state.active_tab_index,
				tab_close_buttons: false,
				tab_min_widths: false,
				begin_rename: None,
				actions: PanelActions {
					click: true,
					reorder: true,
					cross_panel_drop: true,
					group_drop: true,
					split_drop: true,
					..Default::default()
				},
			},
		);
		if let Some(tab_index) = output.clicked {
			cx.send(EditorCommand::SetPanelGroupActiveTab { group, tab_index });
		}
		if let Some((old_index, new_index)) = output.reordered {
			cx.send(EditorCommand::ReorderPanelGroupTab { group, old_index, new_index });
		}
		output
	};

	if let Some((target_group, insert_index)) = output.cross_panel_dropped {
		cx.send(EditorCommand::MovePanelTab {
			source_group: group,
			target_group,
			insert_index,
		});
	}
	if let Some((target_group, insert_index)) = output.group_dropped {
		cx.send(EditorCommand::MoveAllPanelTabs {
			source_group: group,
			target_group,
			insert_index,
		});
	}
	if let Some((target_group, direction, tabs, active_tab_index)) = output.split_dropped {
		cx.send(EditorCommand::SplitPanelGroup {
			target_group,
			direction,
			tabs,
			active_tab_index,
		});
	}
}

fn panel_name(panel: PanelType) -> &'static str {
	match panel {
		PanelType::Welcome => "Welcome",
		PanelType::Document => "Document",
		PanelType::Layers => "Layers",
		PanelType::Inspector => "Inspector",
		PanelType::Data => "Data",
		PanelType::Palette => "Palette",
		PanelType::Collaboration => "Collaboration",
		PanelType::History => "History",
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::editor;
	use crate::stores::Stores;
	use egui::{Event, Modifiers, Role, Shape, pos2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::frontend::FrontendMessage;
	use graphite_editor::messages::frontend::utility_types::DocumentInfo;
	use graphite_editor::messages::portfolio::document::utility_types::misc::DocumentId;
	use graphite_editor::messages::portfolio::utility_types::PanelGroupId;
	use graphite_editor::messages::prelude::Message;

	#[test]
	fn a_column_keeps_each_child_28px_tall_and_shares_the_rest_by_size() {
		let style = css(WidgetState::Inactive);
		assert_eq!(lengths(&[0.5, 0.5], 204., true, &style), [100., 100.]);
		assert_eq!(lengths(&[0.1, 0.9], 248., false, &style), [28., 216.]);
	}

	struct Window {
		stores: Stores,
		commands: Vec<Message>,
	}

	fn document(id: u64, name: &str) -> DocumentInfo {
		DocumentInfo {
			id: DocumentId(id),
			name: name.to_string(),
			path: None,
			is_saved: true,
			session: None,
			session_token: None,
		}
	}

	fn group(id: u64, tabs: Vec<PanelType>) -> PanelLayoutSubdivision {
		PanelLayoutSubdivision::PanelGroup {
			id: PanelGroupId(id),
			state: PanelGroupState { tabs, active_tab_index: 0 },
		}
	}

	fn window<'a>() -> Harness<'a, Window> {
		let mut stores = Stores::default();
		stores.portfolio.documents = vec![document(1, "One"), document(2, "Two")];
		stores.portfolio.panel_layout.root = group(1, vec![PanelType::Document]);
		window_with(stores)
	}

	fn window_with<'a>(stores: Stores) -> Harness<'a, Window> {
		let mut harness = Harness::builder()
			.with_size(vec2(600., 300.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, window: &mut Window| {
					let mut cx = Cx {
						stores: &mut window.stores,
						commands: &mut window.commands,
					};
					show_root(ui, &mut cx);
				},
				Window { stores, commands: Vec::new() },
			);
		harness.run();
		harness
	}

	fn highlighted_tab(harness: &Harness<Window>) -> Rect {
		let tabs: Vec<Rect> = harness
			.output()
			.shapes
			.iter()
			.filter_map(|clipped| match &clipped.shape {
				Shape::Rect(rect) if rect.fill == COLOR_3_DARKGRAY && rect.corner_radius.nw == 6 && rect.corner_radius.sw == 0 => Some(rect.rect),
				_ => None,
			})
			.collect();
		let [tab] = tabs[..] else { panic!("one tab is highlighted, not {tabs:?}") };
		tab
	}

	fn second_tab(harness: &Harness<Window>) -> Pos2 {
		let first = highlighted_tab(harness);
		pos2(first.max.x + first.width() / 2., first.center().y)
	}

	fn click(harness: &mut Harness<Window>, position: Pos2) {
		let button = |pressed| Event::PointerButton {
			pos: position,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		};
		harness.input_mut().events.extend([Event::PointerMoved(position), button(true), button(false)]);
	}

	fn selections(harness: &Harness<Window>, document_id: u64) -> usize {
		let selection = Message::from(EditorCommand::SelectDocument { document_id });
		harness.state().commands.iter().filter(|command| **command == selection).count()
	}

	#[test]
	fn a_clicked_tab_is_highlighted_a_frame_before_the_editor_selects_it() {
		let mut harness = window();
		let second = second_tab(&harness);
		click(&mut harness, second);
		harness.step();
		assert!(highlighted_tab(&harness).contains(second));
		assert_eq!(selections(&harness, 2), 0);
		harness.step();
		assert_eq!(selections(&harness, 2), 1);
		harness.run();
		assert_eq!(selections(&harness, 2), 1);
	}

	#[test]
	fn a_gutter_is_pressed_again_however_far_along_it_but_not_after_another() {
		let pressed_again_at = |positions: [Pos2; 2]| {
			let mut harness = Harness::builder().with_step_dt(0.05).build_ui_state(
				|ui, count: &mut usize| {
					for x in [100., 200.] {
						let gutter = Rect::from_min_size(pos2(x, 0.), vec2(GUTTER, 300.));
						let response = ui.interact(gutter, Id::unique(("gutter", x as u32)), Sense::click_and_drag());
						*count += usize::from(pressed_again(ui, &response));
					}
				},
				0,
			);
			for position in positions {
				for pressed in [true, false] {
					harness.event(Event::PointerButton {
						pos: position,
						button: PointerButton::Primary,
						pressed,
						modifiers: Modifiers::NONE,
					});
				}
			}
			harness.step();
			*harness.state()
		};
		assert_eq!(pressed_again_at([pos2(102., 50.), pos2(102., 250.)]), 1);
		assert_eq!(pressed_again_at([pos2(102., 50.), pos2(202., 50.)]), 0);
	}

	#[test]
	fn a_tab_clicked_before_the_last_one_was_selected_replaces_it() {
		let mut harness = window();
		let (first, second) = (highlighted_tab(&harness).center(), second_tab(&harness));
		click(&mut harness, second);
		harness.step();
		click(&mut harness, first);
		harness.run();
		assert_eq!((selections(&harness, 2), selections(&harness, 1)), (0, 1));
	}

	#[test]
	fn a_request_the_editor_ends_first_is_neither_selected_nor_highlighted() {
		let mut harness = window();
		let (first, second) = (highlighted_tab(&harness), second_tab(&harness));
		click(&mut harness, second);
		harness.step();
		harness.state_mut().stores.portfolio.apply(FrontendMessage::UpdateActiveDocument { document_id: DocumentId(1) });
		harness.run();
		assert_eq!(selections(&harness, 2), 0);
		assert_eq!(highlighted_tab(&harness), first);
	}

	#[test]
	fn a_document_tab_shows_its_file_path_even_with_unsaved_edits() {
		let mut harness = window();
		let path = r"\\server\Art\`Draft`\One.graphite";
		let first = &mut harness.state_mut().stores.portfolio.documents[0];
		first.path = Some(path.into());
		first.is_saved = false;
		harness.step();

		let first_tab = highlighted_tab(&harness).center();
		let other_tab = second_tab(&harness);
		let mut hover = |position| {
			harness.input_mut().events.push(Event::PointerMoved(position));
			harness.step();
			editor::frame(&harness.ctx, |frame| frame.tooltip.as_ref().map(|tooltip| tooltip.label.clone()))
		};
		assert_eq!(hover(first_tab), Some(escape_markdown(path)));
		assert_eq!(hover(other_tab), None);
	}

	#[test]
	fn a_rename_left_without_typing_keeps_a_name_given_meanwhile() {
		let mut harness = window();
		harness.state_mut().stores.portfolio.apply(FrontendMessage::TriggerDocumentTabRename { document_id: DocumentId(2) });
		harness.run_steps(2);
		harness.state_mut().stores.portfolio.documents[1].name = "Changed".to_string();
		harness.step();
		harness.key_press(Key::Enter);
		harness.run();
		assert!(harness.query_by_role(Role::TextInput).is_none());

		let renames = ["Two", "Changed"].map(|name| {
			Message::from(EditorCommand::RenameDocument {
				document_id: 2,
				new_name: name.to_string(),
			})
		});
		assert!(!harness.state().commands.iter().any(|command| renames.contains(command)));
	}

	#[test]
	fn the_tab_the_editor_asks_to_rename_turns_its_name_into_a_text_field_once() {
		let mut harness = window();
		harness.state_mut().stores.portfolio.apply(FrontendMessage::TriggerDocumentTabRename { document_id: DocumentId(2) });
		harness.step();
		assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some("Two"));
		harness.key_press(Key::Escape);
		harness.run();
		assert!(harness.query_by_role(Role::TextInput).is_none());
	}

	#[test]
	fn a_rename_follows_its_tab_to_a_new_place_and_ends_if_it_closes() {
		let renaming_second = || {
			let mut harness = window();
			harness.state_mut().stores.portfolio.apply(FrontendMessage::TriggerDocumentTabRename { document_id: DocumentId(2) });
			harness.run();
			harness
		};

		let mut moved = renaming_second();
		moved.get_by_role(Role::TextInput).type_text("Typed");
		moved.run();
		moved.state_mut().stores.portfolio.documents.reverse();
		moved.run();
		moved.key_press(Key::Enter);
		moved.run();
		let rename = Message::from(EditorCommand::RenameDocument {
			document_id: 2,
			new_name: "Typed".to_string(),
		});
		assert!(moved.state().commands.contains(&rename));
		assert_eq!(selections(&moved, 2), 0, "renaming leaves the active document alone");

		let mut closed = renaming_second();
		closed.state_mut().stores.portfolio.documents.pop();
		closed.run();
		assert!(closed.query_by_role(Role::TextInput).is_none());
	}

	#[test]
	fn a_middle_click_on_the_rename_field_renames_the_document_ahead_of_closing_it() {
		let sent = |typed: Option<&str>, enter: bool| {
			let mut harness = window();
			harness.state_mut().stores.portfolio.apply(FrontendMessage::TriggerDocumentTabRename { document_id: DocumentId(1) });
			harness.run_steps(2);
			if let Some(typed) = typed {
				harness.event(Event::Text(typed.to_string()));
				harness.step();
			}

			let position = harness.get_by_role(Role::TextInput).rect().center();
			let button = |pressed| Event::PointerButton {
				pos: position,
				button: PointerButton::Middle,
				pressed,
				modifiers: Modifiers::NONE,
			};
			harness.input_mut().events.extend([Event::PointerMoved(position), button(true)]);
			harness.step();
			let enter = enter.then_some(Event::Key {
				key: Key::Enter,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: Modifiers::NONE,
			});
			harness.input_mut().events.extend(enter.into_iter().chain([button(false)]));
			harness.step();

			let close = Message::from(EditorCommand::CloseDocumentWithConfirmation { document_id: 1 });
			let [rename, keep_name] = ["Typed", "One"].map(|name| {
				Message::from(EditorCommand::RenameDocument {
					document_id: 1,
					new_name: name.to_string(),
				})
			});
			let named = [(rename, "rename"), (keep_name, "keep name"), (close, "close")];
			let commands = harness.state().commands.iter();
			commands
				.filter_map(|command| named.iter().find(|(message, _)| message == command).map(|(_, name)| *name))
				.collect::<Vec<_>>()
		};
		assert_eq!(sent(Some("Typed"), false), ["rename", "close"]);
		assert_eq!(sent(Some("Typed"), true), ["rename", "close"], "with Enter in the same frame");
		assert_eq!(sent(None, false), ["close"], "with nothing typed");
	}

	/// Two empty groups side by side, with a quarter and three quarters of the room.
	fn split_window<'a>() -> Harness<'a, Window> {
		let mut stores = Stores::default();
		stores.portfolio.panel_layout.root = PanelLayoutSubdivision::Split {
			children: [0.25, 0.75]
				.into_iter()
				.zip(1..)
				.map(|(size, id)| SplitChild {
					subdivision: group(id, Vec::new()),
					size,
				})
				.collect(),
		};
		window_with(stores)
	}

	fn panels(harness: &Harness<Window>) -> [Rect; 2] {
		let panels: Vec<Rect> = editor::frame(&harness.ctx, |frame| frame.panels.iter().map(|panel| panel.body).collect());
		panels.try_into().unwrap()
	}

	fn gap(harness: &Harness<Window>) -> Pos2 {
		let [left, right] = panels(harness);
		pos2((left.max.x + right.min.x) / 2., left.center().y)
	}

	fn press_or_release(harness: &mut Harness<Window>, position: Pos2, pressed: bool) {
		let button = Event::PointerButton {
			pos: position,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		};
		harness.input_mut().events.extend([Event::PointerMoved(position), button]);
		harness.step();
	}

	#[test]
	fn panels_follow_a_drag_of_the_gap_between_them_from_its_first_pixel() {
		let mut harness = split_window();
		let (start, before) = (gap(&harness), panels(&harness)[0].width());

		press_or_release(&mut harness, start, true);
		harness.input_mut().events.push(Event::PointerMoved(start + vec2(1., 0.)));
		harness.step();
		assert!((panels(&harness)[0].width() - before - 1.).abs() < 0.1);
		assert!(harness.state().commands.is_empty(), "until it's released");

		press_or_release(&mut harness, start + vec2(1., 0.), false);
		assert_eq!(harness.state().commands.len(), 1);
	}

	#[test]
	fn flicking_the_gap_between_panels_reaches_the_release_position_in_the_same_frame() {
		let mut harness = split_window();
		harness.ctx.add_plugin(crate::managers::clicks::ClickRules::default());
		let start = gap(&harness);
		let [left, right] = panels(&harness);
		let middle = pos2((left.min.x + right.max.x) / 2., start.y);

		press_or_release(&mut harness, start, true);
		harness.input_mut().events.extend([
			Event::PointerMoved(start + vec2(40., 0.)),
			Event::PointerButton {
				pos: middle,
				button: PointerButton::Primary,
				pressed: false,
				modifiers: Modifiers::NONE,
			},
			Event::PointerMoved(middle + vec2(40., 0.)),
		]);
		harness.step();
		assert!((gap(&harness).x - middle.x).abs() < 0.1);

		harness.step();
		assert!((gap(&harness).x - middle.x).abs() < 0.1);
		let resized = EditorCommand::SetPanelGroupSizes {
			split_path: Vec::new(),
			sizes: vec![0.5, 0.5],
		};
		assert_eq!(harness.state().commands, [Message::from(resized)]);
	}

	#[test]
	fn a_click_on_the_gap_between_panels_leaves_their_sizes() {
		let mut harness = split_window();
		let (position, before) = (gap(&harness), panels(&harness));

		press_or_release(&mut harness, position, true);
		press_or_release(&mut harness, position, false);
		harness.step();
		assert_eq!(panels(&harness), before);
		assert!(harness.state().commands.is_empty());
	}

	#[test]
	fn moving_on_after_releasing_the_gap_between_panels_leaves_their_sizes() {
		let mut harness = split_window();
		let (position, before) = (gap(&harness), panels(&harness));

		press_or_release(&mut harness, position, true);
		harness.input_mut().events.extend([
			Event::PointerButton {
				pos: position,
				button: PointerButton::Primary,
				pressed: false,
				modifiers: Modifiers::NONE,
			},
			Event::PointerMoved(position + vec2(50., 0.)),
		]);
		harness.run_steps(2);
		assert_eq!(panels(&harness), before);
		assert!(harness.state().commands.is_empty());
	}

	#[test]
	fn a_double_click_on_the_gap_between_panels_evens_their_sizes() {
		let mut harness = split_window();
		harness.ctx.options_mut(|options| options.input_options.max_double_click_delay = 1.);
		let position = gap(&harness);

		for pressed in [true, false, true, false] {
			press_or_release(&mut harness, position, pressed);
		}
		let evened = EditorCommand::SetPanelGroupSizes {
			split_path: Vec::new(),
			sizes: vec![0.5, 0.5],
		};
		assert_eq!(harness.state().commands, [Message::from(evened)]);

		harness.step();
		let [left, right] = panels(&harness);
		assert!((left.width() - right.width()).abs() < 0.1);
	}
}
