use super::style::DocumentStyle;
use super::text_outlines::rasterize_outlines;
use crate::components::editor::{self, Cx, TextToolInput};
use crate::components::widgets::inputs::field_input;
use crate::managers::clicks;
use crate::stores::document::EditableTextbox;
use crate::theme::FONT;
use egui::os::OperatingSystem;
use egui::text::{CCursor, CCursorRange, LayoutJob};
use egui::text_edit::TextEditState;
use egui::{
	Color32, CursorIcon, Event, EventFilter, Frame, Id, ImeEvent, Key, Mesh, Modifiers, Pos2, Rect, Sense, Shape, Stroke, TextBuffer, TextEdit, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2,
	pos2, vec2,
};
use glam::DVec2;
use graphene_std::color::SRGBA8;
use graphite_editor::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use graphite_editor::messages::tool::common_functionality::text_editing::{CaretKey, LaidOutText, SelectionDrag};
use graphite_wasm_wrapper::EditorCommand;
use kurbo::{Affine, Point};
use parley::{Affinity, BoundingBox, Cursor, Selection};
use std::sync::Arc;

#[derive(Clone, Default)]
struct TextInputState {
	generation: Option<u64>,
	text: String,
	laid_out: Option<Arc<LaidOutText>>,
	selection: Selection,
	/// Whether the selection is text being composed with an input method, which egui's widget keeps selected.
	composing: bool,
	drag: Option<SelectionDrag>,
	caret_shown_at: f64,
	drawn: Option<DrawnText>,
}

#[derive(Clone, Copy, Default)]
struct PendingPress {
	time: f64,
	position: Pos2,
	count: u32,
}

#[derive(Clone)]
struct DrawnText {
	laid_out: Arc<LaidOutText>,
	to_pixels: Affine,
	viewport: kurbo::Rect,
	color: Color32,
	image: Option<(Rect, TextureHandle)>,
}

pub(super) fn show_text_input(ui: &mut Ui, cx: &mut Cx, id: Id, style: &DocumentStyle) {
	let id = id.with("text-tool-input");
	let edit_id = id.with("edit");
	let Some(textbox) = &cx.stores.document.editable_textbox else {
		// The second press may reach the canvas before the tool's reply to the first click.
		remember_repeated_press(ui, id);
		editor::frame(ui.ctx(), |frame| frame.text_tool_input = None);
		ui.data_mut(|data| {
			data.remove::<TextInputState>(id);
			data.remove::<TextEditState>(edit_id);
		});
		return;
	};

	let mut state: TextInputState = ui.data(|data| data.get_temp(id)).unwrap_or_default();
	let opening = state.generation != Some(textbox.generation);
	if opening {
		state.drag = None;
		state.composing = false;
		state.text = textbox.text.clone();
		ui.memory_mut(|memory| memory.request_focus(edit_id));
		if textbox.selection_start.is_none() {
			field_input::select_all_text(ui, edit_id, &state.text);
		}
	}

	let viewport = ui.max_rect();
	let to_screen = Affine::translate((f64::from(viewport.min.x), f64::from(viewport.min.y))) * Affine::new(textbox.transform);
	let drawable = to_screen.is_finite() && to_screen.determinant().is_normal();
	let SRGBA8 { red, green, blue, alpha } = textbox.color;
	let color = Color32::from_rgba_unmultiplied(red, green, blue, alpha);

	let selection_before = state.selection;
	let mut laid_out = lay_out(&mut state, textbox);
	if opening
		&& drawable
		&& let Some([x, y]) = textbox.selection_start
	{
		let start = Affine::new(textbox.transform).inverse() * Point::new(x, y);
		state.selection = Selection::from_point(&laid_out.layout, start.x as f32, start.y as f32);
		state.drag = Some(SelectionDrag::CharactersOrWords);
		store_selection(ui, edit_id, &laid_out.text, &state.selection);
	} else {
		state.selection = synced_selection(ui, edit_id, &laid_out, state.selection);
	}

	let focused = ui.memory(|memory| memory.has_focus(edit_id));
	if focused {
		field_input::consume_tab(ui);
	}
	let events = ui.input(|input| input.events.clone());
	let is_mac = ui.ctx().os() == OperatingSystem::Mac;
	let steps = keyboard_steps(if focused { &events } else { &[] }, is_mac);

	let mut changed = false;
	for step in steps {
		match step {
			KeyboardStep::Edit(edits) => {
				// A press elsewhere in the same frame takes the focus each time the widget is shown
				if focused && !ui.memory(|memory| memory.has_focus(edit_id)) {
					ui.memory_mut(|memory| memory.request_focus(edit_id));
				}
				if let Some(composing) = edits.iter().rev().find_map(composes) {
					state.composing = composing;
				}
				ui.input_mut(|input| input.events = edits);
				changed |= edit_text(ui, id, edit_id, &mut state.text);

				laid_out = lay_out(&mut state, textbox);
				state.selection = synced_selection(ui, edit_id, &laid_out, state.selection);
			}
			KeyboardStep::SelectToLineStart => {
				if state.selection.is_collapsed() {
					state.selection = laid_out.moved_selection(state.selection, CaretKey::Home, ModifierKeys::SHIFT, is_mac);
					store_selection(ui, edit_id, &laid_out.text, &state.selection);
				}
			}
			KeyboardStep::Move(key, modifiers) => {
				state.selection = laid_out.moved_selection(state.selection, key, modifiers, is_mac);
				store_selection(ui, edit_id, &laid_out.text, &state.selection);
			}
		}
	}
	ui.input_mut(|input| input.events = events);

	let size = laid_out.size();
	let size = vec2(size.x as f32, size.y as f32);
	let input = TextToolInput {
		from_screen: to_screen.inverse(),
		size,
		text: state.text.clone(),
	};
	let bounds = if drawable { screen_bounds(to_screen, size) } else { Rect::NOTHING };
	let pressed = drawable && select_with_pointer(ui, id, &input, bounds.intersect(viewport), &laid_out, &mut state, opening);
	state.generation = Some(textbox.generation);

	let has_focus = ui.memory(|memory| memory.has_focus(edit_id));
	state.composing &= has_focus && !pressed && !state.selection.is_collapsed();
	field_input::report_selection(ui.ctx(), Some(character_range(&state.text, &state.selection)).filter(|_| has_focus), &state.text);
	if changed || pressed || state.selection != selection_before {
		state.caret_shown_at = ui.input(|input| input.time);
	}

	if drawable {
		let painter = ui.painter().with_clip_rect(viewport);

		if has_focus && !state.selection.is_collapsed() && !state.composing {
			let selected = state.selection.geometry(&laid_out.layout).into_iter();
			let selected = selected.filter(|(_, line)| laid_out.shows_line(*line)).map(|(bounds, _)| bounds);
			painter.add(Shape::mesh(transformed_boxes(selected, to_screen, style.text_selection)));
		}

		if let Some((rect, texture)) = drawn_text(ui, &mut state, &laid_out, to_screen, viewport, color) {
			painter.image(texture.id(), rect, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), Color32::WHITE);
		}

		if state.composing {
			for underline in laid_out.underlines(&state.selection) {
				let ends = underline.map(|point| transform_point(to_screen, Point::new(point.x, point.y)));
				painter.line_segment(ends, Stroke::new(style.text_caret_width, color));
			}
		}

		if has_focus && ui.input(|input| input.focused) {
			let caret_at = |cursor: Cursor| {
				let caret = cursor.geometry(&laid_out.layout, 0.);
				(caret, [caret.y0, caret.y1].map(|y| transform_point(to_screen, Point::new(caret.x0, y))))
			};
			let (caret, ends) = caret_at(state.selection.focus());

			// The hidden TextEdit doesn't report an IME position, so use the caret even between blinks, or where the text being composed begins
			let composition_start = Cursor::from_byte_index(&laid_out.layout, state.selection.anchor().index(), Affinity::Downstream);
			let ime_ends = if state.composing { caret_at(composition_start).1 } else { ends };
			let cursor_rect = Rect::from_two_pos(ime_ends[0], ime_ends[1]);
			ui.output_mut(|output| {
				output.ime = Some(egui::output::IMEOutput {
					purpose: egui::IMEPurpose::Normal,
					rect: bounds,
					cursor_rect,
					should_interrupt_composition: false,
				});
			});

			let in_view = viewport.intersects(Rect::from_two_pos(ends[0], ends[1]).expand(style.text_caret_width));
			if (state.selection.is_collapsed() || state.composing) && in_view && laid_out.shows_caret(&caret) && caret_blinks_on(ui, state.caret_shown_at) {
				painter.line_segment(ends, Stroke::new(style.text_caret_width, color));
			}
		}
	}

	if changed {
		cx.send(EditorCommand::UpdateBounds { new_text: state.text.clone() });
	}
	if cx.stores.document.editable_textbox.as_mut().is_some_and(|textbox| std::mem::take(&mut textbox.commit_requested)) {
		cx.send(EditorCommand::OnChangeText {
			new_text: state.text.clone(),
			is_left_or_right_click: false,
		});
	}

	editor::frame(ui.ctx(), |frame| frame.text_tool_input = Some(input));
	if has_focus {
		editor::frame(ui.ctx(), |frame| frame.text_field_focused = true);
	}
	ui.data_mut(|data| data.insert_temp(id, state));
}

fn lay_out(state: &mut TextInputState, textbox: &EditableTextbox) -> Arc<LaidOutText> {
	if let Some(laid_out) = &state.laid_out
		&& laid_out.is_of(&state.text, &textbox.font, textbox.typesetting)
	{
		return laid_out.clone();
	}

	let laid_out = Arc::new(LaidOutText::new(&state.text, &textbox.font, textbox.typesetting));
	state.laid_out = Some(laid_out.clone());
	laid_out
}

/// Lets egui's text editing widget apply what is typed, pasted, deleted, and undone. Returns whether that changed the text.
fn edit_text(ui: &mut Ui, id: Id, edit_id: Id, text: &mut String) -> bool {
	// The widget only needs a character for each of the text's, since it's never seen and the caret is moved by the artwork's layout
	let mut layouter = |ui: &Ui, text: &dyn TextBuffer, _wrap_width: f32| {
		let stand_in = text.as_str().chars().map(|character| if character == '\n' { '\n' } else { 'x' }).collect();
		let job = LayoutJob::simple(stand_in, FONT, Color32::BLACK, f32::INFINITY);
		ui.fonts_mut(|fonts| fonts.layout_job(job))
	};

	// Nothing is within its clip, which leaves the pointer to the text as it's drawn
	let mut edit_ui = ui.new_child(UiBuilder::new().id_salt(id));
	edit_ui.set_clip_rect(Rect::NOTHING);
	let output = TextEdit::multiline(text)
		.id(edit_id)
		.frame(Frame::NONE)
		.desired_rows(1)
		.layouter(&mut layouter)
		.event_filter(EventFilter {
			horizontal_arrows: true,
			vertical_arrows: true,
			tab: true,
			escape: false,
		})
		.show(&mut edit_ui);
	output.response.changed()
}

fn byte_index(text: &str, character_index: usize) -> usize {
	text.char_indices().nth(character_index).map_or(text.len(), |(index, _)| index)
}

fn character_range(text: &str, selection: &Selection) -> CCursorRange {
	let [anchor, focus] = [selection.anchor(), selection.focus()].map(|cursor| CCursor::new(text[..cursor.index()].chars().count()));
	CCursorRange::two(anchor, focus)
}

/// The selection as egui's widget has it, which keeps what more is known of it if it hasn't changed there.
fn synced_selection(ui: &Ui, edit_id: Id, laid_out: &LaidOutText, selection: Selection) -> Selection {
	let Some(range) = TextEdit::load_state(ui.ctx(), edit_id).and_then(|state| state.cursor.char_range()) else {
		return selection.refresh(&laid_out.layout);
	};

	let [anchor, focus] = [range.secondary, range.primary].map(|cursor| byte_index(&laid_out.text, cursor.index.0));
	laid_out.selection_between(selection, anchor, focus)
}

fn store_selection(ui: &Ui, edit_id: Id, text: &str, selection: &Selection) {
	let mut edit_state = TextEdit::load_state(ui.ctx(), edit_id).unwrap_or_default();
	edit_state.cursor.set_char_range(Some(character_range(text, selection)));
	edit_state.store(ui.ctx(), edit_id);
}

/// What the keyboard did in a frame.
enum KeyboardStep {
	/// Events for egui's widget to edit the text by.
	Edit(Vec<Event>),
	Move(CaretKey, ModifierKeys),
	/// Extends a caret to the start of its line as the artwork wraps it, for what's then deleted.
	SelectToLineStart,
}

/// Whether an event leaves text being composed with an input method, if it's about that.
fn composes(event: &Event) -> Option<bool> {
	match event {
		Event::Ime(ImeEvent::Preedit { text, .. }) => Some(!text.is_empty()),
		Event::Ime(ImeEvent::Commit(_)) => Some(false),
		_ => None,
	}
}

/// Splits the events of a frame into steps, in order. The first is always an edit, even an empty one, so egui's widget is shown in every frame.
fn keyboard_steps(events: &[Event], is_mac: bool) -> Vec<KeyboardStep> {
	let mut steps = vec![KeyboardStep::Edit(Vec::new())];
	for event in events {
		if let Event::Key { key, pressed: true, modifiers, .. } = event
			&& let Some((key, modifiers)) = caret_movement(*key, *modifiers, is_mac)
		{
			steps.push(KeyboardStep::Move(key, modifiers));
			continue;
		}
		// From the start of a line, this deletes the character before it
		if is_mac
			&& let Event::Key {
				key: Key::Backspace,
				pressed: true,
				modifiers,
				..
			} = event
			&& modifiers.mac_cmd
		{
			let mut backspace = event.clone();
			if let Event::Key { modifiers, .. } = &mut backspace {
				*modifiers = Modifiers::NONE;
			}
			steps.extend([KeyboardStep::SelectToLineStart, KeyboardStep::Edit(vec![backspace])]);
			continue;
		}
		if !matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Copy | Event::Ime(_)) {
			continue;
		}

		if let Some(KeyboardStep::Edit(edits)) = steps.last_mut() {
			edits.push(event.clone());
		} else {
			steps.push(KeyboardStep::Edit(vec![event.clone()]));
		}
	}
	steps
}

/// The movement that a key makes, where macOS has its own for letters pressed with Control.
fn caret_movement(key: Key, modifiers: Modifiers, is_mac: bool) -> Option<(CaretKey, ModifierKeys)> {
	let caret_key = match key {
		Key::ArrowLeft => CaretKey::Left,
		Key::ArrowRight => CaretKey::Right,
		Key::ArrowUp => CaretKey::Up,
		Key::ArrowDown => CaretKey::Down,
		Key::Home => CaretKey::Home,
		Key::End => CaretKey::End,
		_ if !is_mac || !modifiers.ctrl || modifiers.shift => return None,
		Key::B => return Some((CaretKey::Left, ModifierKeys::empty())),
		Key::F => return Some((CaretKey::Right, ModifierKeys::empty())),
		Key::P => return Some((CaretKey::Up, ModifierKeys::empty())),
		Key::N => return Some((CaretKey::Down, ModifierKeys::empty())),
		Key::A => return Some((CaretKey::Home, ModifierKeys::empty())),
		Key::E => return Some((CaretKey::End, ModifierKeys::empty())),
		_ => return None,
	};

	let mut modifier_keys = ModifierKeys::empty();
	modifier_keys.set(ModifierKeys::SHIFT, modifiers.shift);
	modifier_keys.set(ModifierKeys::ALT, modifiers.alt);
	modifier_keys.set(ModifierKeys::CONTROL, modifiers.ctrl);
	modifier_keys.set(ModifierKeys::META_OR_COMMAND, modifiers.mac_cmd);
	Some((caret_key, modifier_keys))
}

fn transform_point(transform: Affine, point: Point) -> Pos2 {
	let point = transform * point;
	pos2(point.x as f32, point.y as f32)
}

fn screen_bounds(to_screen: Affine, size: Vec2) -> Rect {
	let bounds = to_screen.transform_rect_bbox(kurbo::Rect::new(0., 0., f64::from(size.x), f64::from(size.y)));
	Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32))
}

/// Places the caret and selects text where the pointer is once mapped back through the text's transform. Returns whether the text was pressed.
fn select_with_pointer(ui: &Ui, id: Id, input: &TextToolInput, bounds: Rect, laid_out: &LaidOutText, state: &mut TextInputState, opening: bool) -> bool {
	let edit_id = id.with("edit");
	let response = ui.interact(bounds, id.with("pointer"), Sense::CLICK | Sense::DRAG);
	let (press, release, pointer, is_down, shift) = ui.input(|input| {
		let button = |is_press: bool| {
			input.events.iter().rev().find_map(|event| match *event {
				Event::PointerButton { pos, pressed, .. } if pressed == is_press => Some(pos),
				_ => None,
			})
		};
		(button(true), button(false), input.pointer.interact_pos(), input.pointer.any_down(), input.modifiers.shift)
	});
	let point_within = |position: Pos2| {
		let Pos2 { x, y } = input.position_within(position);
		DVec2::new(x.into(), y.into())
	};

	// The tool handled the first click. A second press belongs to the word, even in the opening pass.
	let pending = if opening { ui.data_mut(|data| data.remove_temp::<PendingPress>(id)) } else { None };
	let pending = pending.filter(|press| ui.input(|input| input.time) - press.time <= graphite_desktop_ui_types::MULTICLICK_TIMEOUT.as_secs_f64());
	let count = if press.is_some() { clicks::count(ui.ctx()) } else { pending.map_or(1, |press| press.count) };
	let press = press.or_else(|| pending.map(|press| press.position)).filter(|_| !opening || (state.drag.is_none() && count > 1));
	let release = if opening && state.drag.is_some() {
		release.or_else(|| editor::frame(ui.ctx(), |frame| frame.first_press.last_primary_release))
	} else {
		release
	};
	if let Some(press) = press {
		state.drag = (input.contains(press) && editor::last_frame(ui.ctx(), |last| last.targets_canvas(press))).then_some(SelectionDrag::CharactersOrWords);
	}
	let pressed_text = press.filter(|_| state.drag.is_some());
	if let Some(press) = pressed_text {
		let (selection, drag) = laid_out.pressed_selection(state.selection, point_within(press), count, shift);
		state.selection = selection;
		state.drag = Some(drag);
	}
	// The hidden TextEdit can surrender focus to the same press that opened it.
	if opening || pressed_text.is_some() {
		ui.memory_mut(|memory| memory.request_focus(edit_id));
	}

	// The drag may have moved on and ended since the last frame
	let dragged_to = if is_down { pointer } else { release };
	let dragged_to = dragged_to.filter(|position| Some(*position) != press).zip(state.drag);
	if let Some((position, drag)) = dragged_to {
		state.selection = laid_out.dragged_selection(state.selection, drag, point_within(position));
	}

	if pressed_text.is_some() || dragged_to.is_some() {
		store_selection(ui, edit_id, &laid_out.text, &state.selection);
	}
	if !is_down {
		state.drag = None;
	}

	// The bounds of a rotated box cover more than the box
	if state.drag.is_some() || (response.hovered() && pointer.is_some_and(|position| input.contains(position))) {
		ui.ctx().set_cursor_icon(CursorIcon::Text);
	}
	pressed_text.is_some()
}

fn remember_repeated_press(ui: &Ui, id: Id) {
	let action = ui.input(|input| {
		input.events.iter().rev().find_map(|event| match event {
			Event::PointerButton {
				pos,
				button: egui::PointerButton::Primary,
				pressed: true,
				..
			} => Some(Some(*pos)),
			Event::PointerButton { pressed: true, .. } | Event::Key { pressed: true, .. } | Event::WindowFocused(false) => Some(None),
			_ => None,
		})
	});
	let Some(position) = action else { return };
	let count = clicks::count(ui.ctx());
	if let Some(position) = position
		&& count > 1
		&& editor::last_frame(ui.ctx(), |last| last.targets_canvas(position))
	{
		let press = PendingPress {
			position,
			count,
			time: ui.input(|input| input.time),
		};
		ui.data_mut(|data| data.insert_temp(id, press));
	} else {
		ui.data_mut(|data| data.remove::<PendingPress>(id));
	}
}

fn transformed_boxes(boxes: impl Iterator<Item = BoundingBox>, transform: Affine, color: Color32) -> Mesh {
	let mut mesh = Mesh::default();
	for BoundingBox { x0, y0, x1, y1 } in boxes {
		let first = mesh.vertices.len() as u32;
		for corner in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
			mesh.colored_vertex(transform_point(transform, corner.into()), color);
		}
		mesh.add_triangle(first, first + 1, first + 2);
		mesh.add_triangle(first, first + 2, first + 3);
	}
	mesh
}

/// The image of the text and where it goes, which is drawn again only when something about it changes.
fn drawn_text(ui: &Ui, state: &mut TextInputState, laid_out: &Arc<LaidOutText>, to_screen: Affine, viewport: Rect, color: Color32) -> Option<(Rect, TextureHandle)> {
	let pixels_per_point = ui.ctx().pixels_per_point();
	let to_pixels = Affine::scale(f64::from(pixels_per_point)) * to_screen;
	let [left, top, right, bottom] = [viewport.min.x, viewport.min.y, viewport.max.x, viewport.max.y].map(|edge| f64::from(edge * pixels_per_point));
	let viewport = kurbo::Rect::new(left, top, right, bottom).expand();

	if let Some(drawn) = &state.drawn
		&& (drawn.to_pixels, drawn.viewport, drawn.color) == (to_pixels, viewport, color)
		&& Arc::ptr_eq(&drawn.laid_out, laid_out)
	{
		return drawn.image.clone();
	}

	let image = rasterize_outlines(&laid_out.outlines, to_pixels, viewport, color).map(|(covered, image)| {
		let [left, top, right, bottom] = [covered.x0, covered.y0, covered.x1, covered.y1].map(|edge| edge as f32 / pixels_per_point);
		let rect = Rect::from_min_max(pos2(left, top), pos2(right, bottom));
		(rect, ui.ctx().load_texture("text-tool-input", image, TextureOptions::NEAREST))
	});

	state.drawn = Some(DrawnText {
		laid_out: laid_out.clone(),
		to_pixels,
		viewport,
		color,
		image: image.clone(),
	});
	image
}

fn caret_blinks_on(ui: &Ui, shown_at: f64) -> bool {
	let caret = &ui.visuals().text_cursor;
	if !caret.blink {
		return true;
	}

	let cycle = caret.on_duration + caret.off_duration;
	let time = ((ui.input(|input| input.time) - shown_at) % f64::from(cycle)) as f32;
	let on = time < caret.on_duration;
	ui.ctx().request_repaint_after_secs(if on { caret.on_duration - time } else { cycle - time });
	on
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::stores::Stores;
	use crate::theme;
	use egui::class::Classes;
	use egui::widget_style::WidgetState;
	use egui::{Context, PointerButton};
	use graphene_std::text::{FALLBACK_FONT_RESOURCE, TypesettingConfig};
	use graphite_editor::messages::prelude::Message;

	const VIEWPORT: Rect = Rect::from_min_max(pos2(40., 30.), pos2(840., 630.));

	fn textbox(text: &str, transform: [f64; 6]) -> EditableTextbox {
		EditableTextbox {
			text: text.into(),
			selection_start: None,
			font: FALLBACK_FONT_RESOURCE.clone(),
			typesetting: TypesettingConfig { font_size: 20., ..Default::default() },
			color: SRGBA8::new(0, 0, 0, 255),
			transform,
			generation: 1,
			commit_requested: false,
		}
	}

	fn key(key: Key) -> Event {
		Event::Key {
			key,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: Modifiers::NONE,
		}
	}

	fn button(position: Pos2, pressed: bool) -> Event {
		Event::PointerButton {
			pos: position,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		}
	}

	struct Editing {
		ctx: Context,
		stores: Stores,
		commands: Vec<Message>,
		/// Where input methods open their window.
		ime_position: Option<Pos2>,
	}

	impl Editing {
		fn new(textbox: EditableTextbox) -> Self {
			let ctx = Context::default();
			ctx.set_fonts(theme::font_definitions());
			theme::register(&ctx);
			ctx.options_mut(|options| options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses);

			let mut stores = Stores::default();
			stores.document.editable_textbox = Some(textbox);

			let mut editing = Self {
				ctx,
				stores,
				commands: Vec::new(),
				ime_position: None,
			};
			editing.pass(Vec::new());
			editing.pass(Vec::new());
			editing
		}

		/// Returns whether the font atlas was updated.
		fn pass(&mut self, events: Vec<Event>) -> bool {
			let input = egui::RawInput { events, ..Default::default() };
			let mut output = self.ctx.run_ui(input, |ui| {
				let mut cx = Cx {
					stores: &mut self.stores,
					commands: &mut self.commands,
				};
				editor::frame(ui.ctx(), |frame| frame.viewport = Some(VIEWPORT));
				let style: DocumentStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
				show_text_input(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), &mut cx, Id::unique("document"), &style);
			});
			let updates_atlas = output.textures_delta.set.iter().any(|(id, _)| *id == egui::TextureId::default());
			output.textures_delta.clear();
			self.ime_position = output.platform_output.ime.map(|ime| ime.cursor_rect.min);
			updates_atlas
		}

		/// Drags without a frame between the last movement and the release.
		fn drag(&mut self, from: Pos2, to: Pos2) {
			self.pass(vec![Event::PointerMoved(from)]);
			self.pass(vec![button(from, true)]);
			self.pass(vec![Event::PointerMoved(to), button(to, false)]);
		}

		/// Where the caret and the other end of the selection are, counted in characters.
		fn selection(&self) -> Option<(usize, usize)> {
			let edit_id = Id::unique("document").with("text-tool-input").with("edit");
			let range = TextEdit::load_state(&self.ctx, edit_id)?.cursor.char_range()?;
			Some((range.primary.index.0, range.secondary.index.0))
		}

		fn width(&self) -> f32 {
			editor::frame(&self.ctx, |frame| {
				let input = frame.text_tool_input.as_ref().expect("the text is edited");
				screen_bounds(input.from_screen.inverse(), input.size).size().max_elem()
			})
		}
	}

	#[test]
	fn an_alt_code_replaces_the_selected_text() {
		let mut editing = Editing::new(textbox("Lake", [1., 0., 0., 1., 100., 100.]));
		editing.pass(vec![Event::Ime(egui::ImeEvent::Commit("©".into()))]);
		assert_eq!(editing.selection(), Some((1, 1)));
		assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: "©".into() }.into()));
	}

	#[test]
	fn an_input_method_stays_where_the_text_it_composes_begins() {
		let mut editing = Editing::new(textbox("Lake ", [1., 0., 0., 1., 100., 100.]));
		editing.pass(vec![key(Key::End)]);
		let start = editing.ime_position;
		assert!(start.is_some());

		let state = |editing: &Editing| {
			editing
				.ctx
				.data(|data| data.get_temp::<TextInputState>(Id::unique("document").with("text-tool-input")))
				.unwrap_or_default()
		};
		for text in ["h", "hut"] {
			let active_range_chars = None;
			editing.pass(vec![Event::Ime(ImeEvent::Preedit {
				text: text.into(),
				active_range_chars,
			})]);
			assert_eq!(editing.ime_position, start);

			let state = state(&editing);
			assert!(state.composing);
			let underlines = lay_out(&mut state.clone(), editing.stores.document.editable_textbox.as_ref().unwrap()).underlines(&state.selection);
			assert!(matches!(underlines[..], [[from, to]] if from.x < to.x && from.y == to.y), "{underlines:?}");
		}

		editing.pass(vec![Event::Ime(ImeEvent::Commit("Hut".into()))]);
		assert!(!state(&editing).composing);
		assert_eq!(editing.selection(), Some((8, 8)));
		assert!(editing.ime_position.unwrap().x > start.unwrap().x);
	}

	#[test]
	fn an_input_method_composing_at_the_start_of_a_wrapped_line_stays_on_that_line() {
		let mut textbox = textbox("Lake Hut", [1., 0., 0., 1., 100., 100.]);
		textbox.typesetting.max_width = Some(55.);
		let mut editing = Editing::new(textbox);
		editing.pass(vec![key(Key::End), key(Key::Home)]);
		let start = editing.ime_position;

		let active_range_chars = None;
		editing.pass(vec![Event::Ime(ImeEvent::Preedit { text: "a".into(), active_range_chars })]);
		assert_eq!(editing.ime_position, start);
	}

	#[test]
	fn command_backspace_deletes_to_the_start_of_the_wrapped_line_on_macos() {
		let command_backspace = || Event::Key {
			key: Key::Backspace,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: Modifiers::MAC_CMD | Modifiers::COMMAND,
		};
		for (moves, left) in [(vec![Key::End], "Lake "), (vec![Key::End, Key::Home], "LakeHut")] {
			let mut textbox = textbox("Lake Hut", [1., 0., 0., 1., 100., 100.]);
			textbox.typesetting.max_width = Some(55.);
			let mut editing = Editing::new(textbox);
			editing.ctx.set_os(OperatingSystem::Mac);

			editing.pass(moves.into_iter().map(key).collect());
			editing.pass(vec![command_backspace()]);
			assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: left.into() }.into()), "{left}");
		}
	}

	#[test]
	fn typing_goes_where_the_arrow_keys_moved_the_caret() {
		let mut editing = Editing::new(textbox("Lake\nHut", [1., 0., 0., 1., 100., 100.]));
		assert_eq!(editing.selection(), Some((8, 0)), "all of the text starts out selected");

		editing.pass(vec![key(Key::ArrowLeft)]);
		assert_eq!(editing.selection(), Some((0, 0)));
		editing.pass(vec![key(Key::ArrowDown)]);
		assert_eq!(editing.selection(), Some((5, 5)));
		editing.pass(vec![key(Key::End)]);
		editing.pass(vec![Event::Text("s".into())]);
		assert_eq!(editing.selection(), Some((9, 9)));
		assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: "Lake\nHuts".into() }.into()));
	}

	#[test]
	fn keys_in_the_same_frame_are_applied_in_their_order() {
		let typed = |text: &str| Event::Text(text.into());
		let mut editing = Editing::new(textbox("", [1., 0., 0., 1., 100., 100.]));
		editing.pass(vec![typed("a"), key(Key::ArrowLeft), typed("b"), key(Key::End), typed("c")]);
		assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: "bac".into() }.into()));
		assert_eq!(editing.selection(), Some((3, 3)));
	}

	#[test]
	fn arrow_keys_follow_the_direction_of_right_to_left_text() {
		let mut editing = Editing::new(textbox("\u{5d0}\u{5d1}\u{5d2}", [1., 0., 0., 1., 100., 100.]));
		editing.pass(vec![key(Key::ArrowRight)]);
		assert_eq!(editing.selection(), Some((0, 0)), "the text starts at its right");
		editing.pass(vec![key(Key::ArrowLeft)]);
		assert_eq!(editing.selection(), Some((1, 1)));
	}

	#[test]
	fn drag_into_editing_extends_from_the_press_across_lines() {
		let mut editing = Editing::new(textbox("Lake\nHut", [2., 0., 0., 2., 100., 100.]));
		let textbox = editing.stores.document.editable_textbox.as_mut().unwrap();
		textbox.generation += 1;
		textbox.selection_start = Some([101., 172.]);

		let start = VIEWPORT.min + vec2(101., 172.);
		let top = VIEWPORT.min + vec2(101., 124.);
		editing.pass(vec![button(start, true), Event::PointerMoved(top)]);
		assert_eq!(editing.selection(), Some((0, 5)), "up to the first line");

		let end = VIEWPORT.min + vec2(300., 172.);
		editing.pass(vec![button(end, false)]);
		assert_eq!(editing.selection(), Some((8, 5)), "back past the anchor on release");
		editing.pass(vec![Event::Text("house".into())]);
		assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: "Lake\nhouse".into() }.into()));
	}

	#[test]
	fn drag_into_editing_uses_the_release_even_if_the_editor_opens_a_frame_later() {
		let mut editing = Editing::new(textbox("Lake\nHut", [1., 0., 0., 1., 100., 100.]));
		let textbox = editing.stores.document.editable_textbox.as_mut().unwrap();
		textbox.generation += 1;
		textbox.selection_start = Some([101., 112.]);
		let release = VIEWPORT.min + vec2(101., 136.);
		editor::frame(&editing.ctx, |frame| frame.first_press = frame.first_press.next_pass(&[button(release, false)]));
		editing.pass(vec![Event::PointerMoved(VIEWPORT.max)]);
		assert_eq!(editing.selection(), Some((5, 0)));
	}

	#[test]
	fn dragging_along_flipped_or_rotated_text_selects_from_its_start_to_its_end() {
		let mut editing = Editing::new(textbox("Lake", [-4., 0., 0., 4., 500., 100.]));
		editing.pass(vec![key(Key::End)]);
		assert_eq!(editing.selection(), Some((4, 4)));
		let start = VIEWPORT.min + vec2(499., 148.);
		editing.drag(start, start - vec2(editing.width() - 2., 0.));
		assert_eq!(editing.selection(), Some((4, 0)), "flipped");

		let mut editing = Editing::new(textbox("Lake", [0., 4., -4., 0., 500., 100.]));
		editing.pass(vec![key(Key::End)]);
		let start = VIEWPORT.min + vec2(452., 101.);
		editing.drag(start, start + vec2(0., editing.width() - 2.));
		assert_eq!(editing.selection(), Some((4, 0)), "turned clockwise");
	}

	#[test]
	fn triple_click_drag_selects_whole_wrapped_paragraphs_in_both_directions() {
		let text = "Lake Hut\nLake Hut\nLake Hut";
		let mut textbox = textbox(text, [1., 0., 0., 1., 100., 100.]);
		textbox.typesetting.max_width = Some(55.);
		let laid_out = LaidOutText::new(text, &textbox.font, textbox.typesetting);
		assert_eq!(laid_out.layout.len(), 6, "each paragraph wraps onto two lines");
		let line = |index| {
			let line = laid_out.layout.get(index).unwrap();
			let metrics = line.metrics();
			VIEWPORT.min + vec2(110., 100. + (metrics.block_min_coord + metrics.block_max_coord) / 2.)
		};
		let mut editing = Editing::new(textbox);
		clicks::add_counts(&editing.ctx, [3, 3]);
		editing.pass(vec![button(line(3), true)]);
		assert_eq!(editing.selection(), Some((17, 9)), "the middle paragraph");

		editing.pass(vec![Event::PointerMoved(line(4))]);
		assert_eq!(editing.selection(), Some((26, 9)), "just inside the last paragraph");
		editing.pass(vec![Event::PointerMoved(line(1))]);
		assert_eq!(editing.selection(), Some((0, 17)), "just inside the first paragraph");
		editing.pass(vec![Event::PointerMoved(line(2))]);
		assert_eq!(editing.selection(), Some((17, 9)), "back in the starting paragraph");
		editing.pass(vec![button(line(4), false)]);
		assert_eq!(editing.selection(), Some((26, 9)), "the release also extends by paragraph");
		editing.pass(vec![Event::Text("Boat".into())]);
		assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: "Lake Hut\nBoat".into() }.into()));
	}

	#[test]
	fn pressing_a_word_twice_selects_it() {
		let mut editing = Editing::new(textbox("Lake Hut", [4., 0., 0., 4., 100., 100.]));
		clicks::add_counts(&editing.ctx, [1, 1, 2, 2]);
		let start = VIEWPORT.min + vec2(105., 148.);
		editing.pass(vec![Event::PointerMoved(start)]);
		editing.pass(vec![button(start, true)]);
		editing.pass(vec![button(start, false)]);
		assert_eq!(editing.selection(), Some((0, 0)));
		editing.pass(vec![button(start, true)]);
		assert_eq!(editing.selection(), Some((4, 0)));
		editing.pass(vec![button(start, false)]);
		assert_eq!(editing.selection(), Some((4, 0)));
	}

	#[test]
	fn double_click_into_editing_selects_the_word_even_if_the_textbox_opens_late() {
		for open_at in 0..=3 {
			let mut editing = Editing::new(textbox("Lake Hut", [4., 0., 0., 4., 100., 100.]));
			let mut waiting = editing.stores.document.editable_textbox.take();
			let pos = VIEWPORT.min + vec2(300., 148.);
			editing.pass(vec![Event::PointerMoved(pos)]);
			clicks::add_counts(&editing.ctx, [1, 1, 2, 2]);
			editing.pass(vec![button(pos, true)]);
			editing.pass(vec![button(pos, false)]);

			// The textbox can appear before the second press, on that press, on release, or one frame later.
			for (step, events) in [vec![], vec![button(pos, true)], vec![button(pos, false)], vec![]].into_iter().enumerate() {
				if step == open_at {
					editing.stores.document.editable_textbox = waiting.take();
				}
				editing.pass(events);
				if step == 0 && open_at == 0 {
					assert_eq!(editing.selection(), Some((8, 0)), "a single click selects all immediately");
				}
			}
			assert_eq!(editing.selection(), Some((8, 5)), "textbox opened on step {open_at}");
			editing.pass(vec![Event::Text("Boat".into())]);
			assert!(editing.commands.contains(&EditorCommand::UpdateBounds { new_text: "Lake Boat".into() }.into()));
		}
	}

	#[test]
	fn a_separate_click_after_opening_places_the_caret() {
		let mut editing = Editing::new(textbox("Lake Hut", [4., 0., 0., 4., 100., 100.]));
		let textbox = editing.stores.document.editable_textbox.take();
		let pos = VIEWPORT.min + vec2(105., 148.);
		clicks::add_counts(&editing.ctx, [1, 1, 1, 1]);
		editing.pass(vec![button(pos, true)]);
		editing.pass(vec![button(pos, false)]);
		editing.stores.document.editable_textbox = textbox;
		editing.pass(vec![]);
		assert_eq!(editing.selection(), Some((8, 0)));
		editing.pass(vec![button(pos, true)]);
		editing.pass(vec![button(pos, false)]);
		assert_eq!(editing.selection(), Some((0, 0)));
	}

	#[test]
	fn a_press_beside_rotated_text_within_its_bounds_is_outside_the_box() {
		let diagonal = std::f64::consts::FRAC_1_SQRT_2 * 4.;
		let editing = Editing::new(textbox("Lake", [diagonal, diagonal, -diagonal, diagonal, 400., 100.]));
		editor::frame(&editing.ctx, |frame| {
			let input = frame.text_tool_input.as_ref().expect("the text is edited");
			let bounds = screen_bounds(input.from_screen.inverse(), input.size);
			assert!(input.contains(bounds.center()));
			assert!(!input.contains(bounds.left_top() + vec2(2., 2.)));
			assert!(!input.contains(bounds.right_top() + vec2(-2., 2.)));
		});
	}

	#[test]
	fn zooming_in_adds_nothing_to_the_font_atlas() {
		let mut editing = Editing::new(textbox("Lake", [1., 0., 0., 1., 100., 100.]));
		for zoom in [10., 1000., 1e5] {
			if let Some(textbox) = &mut editing.stores.document.editable_textbox {
				textbox.transform = [zoom, 0., 0., zoom, -zoom, -zoom];
			}
			assert!(!editing.pass(Vec::new()), "zoomed to {zoom}");
		}
	}
}
