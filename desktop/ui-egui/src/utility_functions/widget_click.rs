use crate::components::editor::{keep_state, take_state};
use egui::{Event, Key, PointerButton, Response, Ui};

/// Whether the widget was clicked, by the pointer or, while it has the focus, by a key as in browsers: Space once it's released, and Enter as it's pressed if the widget takes that.
///
/// egui instead counts every press of either key, including those repeated while it's held.
pub(crate) fn clicked(ui: &Ui, response: &Response, enter_clicks: bool) -> bool {
	let space_held_id = response.id.with("space_held");
	let mut space_held: bool = take_state(ui, space_held_id).unwrap_or_default();
	let focused = response.has_focus() && response.sense.senses_click();
	if !focused {
		return response.clicked();
	}

	let mut clicked_by_key = false;
	let key_pressed = ui.input(|input| {
		for event in &input.events {
			match event {
				Event::Key {
					key: Key::Space,
					pressed: true,
					repeat,
					..
				} => space_held |= !repeat,
				Event::Key { key: Key::Space, pressed: false, .. } => clicked_by_key |= std::mem::take(&mut space_held),
				Event::Key { key: Key::Enter, pressed: true, .. } => clicked_by_key |= enter_clicks,
				_ => {}
			}
		}
		input.key_pressed(Key::Space) || input.key_pressed(Key::Enter)
	});
	if space_held {
		keep_state(ui, space_held_id, true);
	}

	clicked_by_key || response.clicked_by(PointerButton::Primary) || (response.clicked() && !key_pressed)
}
