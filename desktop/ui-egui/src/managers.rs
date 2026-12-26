pub(crate) mod clicks;
pub(crate) mod clipboard;
pub(crate) mod drag_toggle;
pub(crate) mod file_drop;
pub(crate) mod font_previews;
pub(crate) mod input;
pub(crate) mod localization;
pub(crate) mod press_hold;

use crate::components::editor::Editor;
use crate::stores::portfolio;
use egui::{Context, Event};
use graphite_editor::messages::frontend::FrontendMessage;

pub(crate) fn handle_message(message: FrontendMessage, ctx: &Context, editor: &mut Editor, events: &mut Vec<Event>) {
	let Some(message) = clipboard::handle_message(message, ctx, editor, events) else { return };
	let Some(message) = localization::handle_message(message, &mut editor.commands) else { return };
	let Some(message) = input::handle_message(message, events) else { return };
	let Some(message) = portfolio::handle_message(message, &mut editor.commands) else { return };
	tracing::debug!("Nothing handles {message:?}");
}
