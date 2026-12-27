use super::LayersState;
use super::listing::scroll_listing_into_view;
use super::paint::measure_name;
use super::style::{LayerRowStyle, Styles};
use crate::components::editor::Cx;
use crate::components::layout::place;
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::components::widgets::labels::text_label;
use crate::theme::with_alpha;
use egui::{Align2, Event, Id, InputState, Key, Rect, Ui, pos2, vec2};
use graph_craft::document::NodeId;
use graphite_wasm_wrapper::EditorCommand;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditingKind {
	Layer,
	ChainNode(NodeId),
}

#[derive(Clone)]
pub(super) struct Editing {
	pub(super) row: usize,
	pub(super) kind: EditingKind,
	input_id: Id,
	pub(super) started: bool,
	pub(super) text: String,
	original: String,
	pub(super) rect: Rect,
}

pub(super) fn start_editing(state: &mut LayersState, styles: &Styles, id: Id, list_area: Rect, row: usize, kind: EditingKind) {
	if row >= state.layers.len() {
		return;
	}

	if kind == EditingKind::Layer {
		scroll_listing_into_view(state, styles, list_area, row);
	}

	state.editing_sessions += 1;
	state.blur_requested = false;
	state.editing = Some(Editing {
		row,
		kind,
		input_id: id.with(("name-input", state.editing_sessions)),
		started: false,
		text: String::new(),
		original: String::new(),
		rect: Rect::NOTHING,
	});
}

/// Which layer F2 renames.
pub(super) fn layer_to_rename(state: &LayersState) -> Option<usize> {
	if state.editing.is_some() || state.pending_edit.is_some() {
		return None;
	}
	state.layers.iter().position(|layer| layer.selected)
}

pub(super) fn handle_layer_panel_key_down(ui: &Ui, state: &mut LayersState) {
	if ui.ctx().text_edit_focused() {
		return;
	}
	let Some(layer) = layer_to_rename(state) else { return };

	let pressed = ui.ctx().input_mut(|input| {
		let is_rename_key = |event: &Event| matches!(event, Event::Key { key: Key::F2, pressed: true, .. });
		let Some(position) = input.events.iter().position(is_rename_key) else { return false };

		// The field opens in this same frame, where it's only meant to get what was typed after the key
		let after = input.events.split_off(position);
		input.events.retain(|event| !is_typing(event));
		input.events.extend(after);
		true
	});
	if pressed {
		state.pending_edit = Some((layer, EditingKind::Layer));
	}
}

/// Whether a layer's rename has begun but can't show its field until the details of its row arrive.
fn awaiting_field(state: &LayersState) -> bool {
	state.editing.as_ref().is_some_and(|editing| !editing.started && editing.kind == EditingKind::Layer)
}

/// Keeps what is typed for a rename field that has yet to open, giving whether one has.
pub(super) fn hold_keys_for_field(ui: &Ui, state: &mut LayersState) -> bool {
	if awaiting_field(state) {
		state.held_keys = ui.ctx().input_mut(|input| take_typing(input, 0));
		return true;
	}
	state.pending_edit.is_some()
}

fn is_typing(event: &Event) -> bool {
	matches!(event, Event::Key { .. } | Event::Text(_) | Event::Ime(_) | Event::Cut | Event::Copy | Event::Paste(_))
}

fn take_typing(input: &mut InputState, from: usize) -> Vec<Event> {
	input.events.extract_if(from.., |event| is_typing(event)).collect()
}

/// Takes the first press of a key that moves to another layer's name, giving its place among the events and by how many layers it moves.
fn take_navigation_key(input: &mut InputState) -> Option<(usize, isize)> {
	let offset = |event: &Event| match event {
		Event::Key {
			key: Key::Tab,
			pressed: true,
			modifiers,
			..
		} => Some(if modifiers.shift { -1 } else { 1 }),
		Event::Key { key: Key::ArrowUp, pressed: true, .. } => Some(-1),
		Event::Key {
			key: Key::ArrowDown, pressed: true, ..
		} => Some(1),
		_ => None,
	};

	let found = input.events.iter().enumerate().find_map(|(position, event)| Some((position, offset(event)?)))?;
	input.events.remove(found.0);
	Some(found)
}

pub(super) fn show_name_input(ui: &mut Ui, cx: &mut Cx, state: &mut LayersState, style: &LayerRowStyle, name: Rect, value: &str, placeholder: &str) {
	let padding = style.name_input_padding;
	let Some(editing) = &mut state.editing else { return };
	let row = editing.row;
	let (id, navigable) = match editing.kind {
		EditingKind::Layer => (state.layers[row].id, true),
		EditingKind::ChainNode(id) => (id, false),
	};
	let starting = !editing.started;
	if starting {
		editing.started = true;
		editing.text = value.to_string();
		editing.original = value.to_string();
	}

	// The content may outgrow the name's room by the padding, on top of the padding it has on both sides
	let shown_text = if editing.text.is_empty() { placeholder } else { &editing.text };
	let width = (measure_name(ui, shown_text, &style.layout.text_style) + field_input::CARET_WIDTH + 2. * padding).min(name.width() + 3. * padding);
	let rect = Rect::from_min_size(name.min - vec2(padding, 0.), vec2(width, name.height()));
	editing.rect = rect;

	// What's typed ahead of the key that moves on goes in this field, and what follows it is kept for the next
	let layer_count = state.layers.len();
	let mut navigate_to = None;
	let mut moved_past_the_ends = false;
	let mut later_keys = Vec::new();
	if navigable {
		ui.ctx().input_mut(|input| {
			while navigate_to.is_none()
				&& let Some((position, offset)) = take_navigation_key(input)
			{
				navigate_to = row.checked_add_signed(offset).filter(|target| *target < layer_count);
				if navigate_to.is_some() {
					later_keys = take_typing(input, position);
				} else {
					moved_past_the_ends = true;
				}
			}
		});
	}

	let (escape, enter) = ui.input(|input| (input.key_pressed(Key::Escape), input.key_pressed(Key::Enter)));
	// What was typed ahead of the press that ends the rename has yet to reach the field
	let typing = ui.input(|input| input.events.iter().any(is_typing));
	if state.blur_requested && typing {
		ui.ctx().request_repaint();
	}
	let blur = state.blur_requested && !typing;
	state.blur_requested &= typing;
	let unfocus = blur || escape;
	let output = place(ui, rect, |ui| {
		field_input::FieldInput::new(
			editing.input_id,
			FieldInputProps {
				value,
				rename: true,
				focus: starting,
				select_all: starting,
				unfocus,
				inset: (padding - field_input::FIELD_MARGIN, padding - field_input::FIELD_MARGIN),
				..Default::default()
			},
		)
		.show(ui)
	});

	if output.editing && output.text != editing.text {
		ui.ctx().request_repaint();
	}
	editing.text.clone_from(&output.text);

	if output.editing && editing.text.is_empty() {
		text_label::paint_line(
			ui,
			pos2(name.min.x, name.center().y),
			Align2::LEFT_CENTER,
			placeholder,
			with_alpha(style.layout.text_style.color, style.placeholder_opacity),
			Some((width - 2. * padding).max(1.)),
		);
	}

	if escape || output.text_change_canceled {
		state.editing = None;
		return;
	}
	if moved_past_the_ends && navigate_to.is_none() {
		cx.send(EditorCommand::SetLayerName { id: id.0, name: editing.text.clone() });
		state.alias_updates.push((id, editing.text.clone()));
	}
	let Some(text) = output.text_changed.or_else(|| navigate_to.map(|_| output.text)) else {
		return;
	};

	let commit = enter || navigate_to.is_some() || text != editing.original;
	state.editing = None;
	if commit {
		cx.send(EditorCommand::SetLayerName { id: id.0, name: text.clone() });
		if navigable {
			state.alias_updates.push((id, text));
		}
	}
	if let Some(target) = navigate_to.filter(|_| !enter) {
		state.pending_edit = Some((target, EditingKind::Layer));
		state.held_keys = later_keys;
	}
}
