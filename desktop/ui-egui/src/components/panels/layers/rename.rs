use super::LayersState;
use super::listing::scroll_listing_into_view;
use super::paint::measure_name;
use super::style::{LayerRowStyle, Styles};
use crate::components::editor::Cx;
use crate::components::layout::place;
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::components::widgets::labels::text_label;
use crate::theme::with_alpha;
use egui::{Align2, Event, Id, Key, Modifiers, Rect, Ui, pos2, vec2};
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

pub(super) fn handle_layer_panel_key_down(ui: &Ui, state: &mut LayersState) {
	if state.editing.is_some() || ui.ctx().text_edit_focused() {
		return;
	}

	if let Some(selected_layer) = state.layers.iter().position(|layer| layer.selected) {
		state.pending_edit = Some((selected_layer, EditingKind::Layer));
	}
}

fn take_key(ui: &Ui, key: Key) -> Option<Modifiers> {
	ui.ctx().input_mut(|input| {
		let position = input
			.events
			.iter()
			.position(|event| matches!(event, Event::Key { key: pressed_key, pressed: true, .. } if *pressed_key == key))?;
		match input.events.remove(position) {
			Event::Key { modifiers, .. } => Some(modifiers),
			_ => None,
		}
	})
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

	let direction: Option<isize> = if !navigable {
		None
	} else if let Some(modifiers) = take_key(ui, Key::Tab) {
		Some(if modifiers.shift { -1 } else { 1 })
	} else if take_key(ui, Key::ArrowUp).is_some() {
		Some(-1)
	} else {
		take_key(ui, Key::ArrowDown).map(|_| 1)
	};
	let navigate_to = direction.and_then(|direction| row.checked_add_signed(direction)).filter(|target| *target < state.layers.len());

	if direction.is_some() && navigate_to.is_none() {
		cx.send(EditorCommand::SetLayerName { id: id.0, name: editing.text.clone() });
		state.alias_updates.push((id, editing.text.clone()));
	}

	let (escape, enter) = ui.input(|input| (input.key_pressed(Key::Escape), input.key_pressed(Key::Enter)));
	let unfocus = std::mem::take(&mut state.blur_requested) || escape || navigate_to.is_some();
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
	// Moving on in the frame the field opens leaves it no chance to be focused and then report losing the focus
	let moved_on_at_once = starting && navigate_to.is_some();
	let Some(text) = output.text_changed.or_else(|| moved_on_at_once.then(|| editing.text.clone())) else {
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
	if let Some(target) = navigate_to {
		state.pending_edit = Some((target, EditingKind::Layer));
	}
}
