use crate::components::editor::{self, Editor};
use crate::components::floating_menus::context_menu;
use crate::input::InputTranslator;
use crate::managers::clicks::{self, ClickRules};
use crate::managers::clipboard;
use crate::managers::font_previews;
use crate::managers::input::{InputManager, capture_press};
use crate::managers::press_hold::PressHold;
use crate::renderer::Renderer;
use crate::{UiCommand, UiEvent, theme};
use egui::{Context, Rect, pos2, vec2};
use egui_system_font_provider::SystemFontProvider;
use graphite_desktop_ui_types::{InputEvent, InputEventKind, PointerAction, WindowArea};
use graphite_wasm_wrapper::EditorCommand;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use winit::dpi::{PhysicalPosition, PhysicalSize};

const AUTO_SAVE_INTERVAL: Duration = Duration::from_secs(graphite_editor::consts::AUTO_SAVE_TIMEOUT_SECONDS);

pub(crate) enum Command {
	Ui(UiCommand),
	Restart,
	Shutdown,
}

fn context() -> Context {
	let ctx = Context::default();
	ctx.set_fonts(theme::font_definitions());
	// Characters our own fonts lack, such as Chinese, Arabic, and emoji, are drawn with an installed font that has them
	ctx.add_font_provider(Arc::new(SystemFontProvider::new()));
	theme::register(&ctx);
	font_previews::install(&ctx);
	ctx.add_plugin(ClickRules::default());
	ctx.all_styles_mut(|style| {
		style.spacing.item_spacing = egui::Vec2::ZERO;
		style.interaction.interact_radius = 0.;
	});
	ctx.options_mut(|options| {
		options.max_passes = std::num::NonZeroUsize::new(3).unwrap();
		options.zoom_with_keyboard = false;
		options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses;
		options.input_options.max_click_duration = f64::INFINITY;
	});
	ctx
}

pub(crate) fn supervise(events: &Sender<UiEvent>, mut run: impl FnMut(bool)) {
	let mut crashed = false;
	while std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(crashed))).is_err() {
		crashed = true;
		if events.send(UiEvent::Crashed).is_err() {
			return;
		}
	}
}

fn restarted(commands: &Receiver<Command>) -> bool {
	loop {
		match commands.recv() {
			Ok(Command::Restart) => return true,
			Ok(Command::Ui(_)) => {}
			Ok(Command::Shutdown) | Err(_) => return false,
		}
	}
}

pub(crate) fn run(device: &wgpu::Device, queue: wgpu_sync::Queue, commands: &Receiver<Command>, events: &Sender<UiEvent>, crashed: bool) {
	if crashed && !restarted(commands) {
		return;
	}

	let ctx = context();
	let mut editor = Editor::default();
	let mut input = InputTranslator::default();
	let mut input_manager = InputManager::default();
	let mut press_hold = PressHold::default();
	let mut renderer = Renderer::new(device, queue);

	let mut size = (0_u32, 0_u32);
	let mut scale = 1_f32;

	let mut ui_repaint = true;
	let mut ui_repaint_at: Option<Instant> = None;
	let mut frame_begun = false;
	let mut initialized = false;
	let start = Instant::now();
	let mut next_auto_save = start + AUTO_SAVE_INTERVAL;
	let mut latest_cursor = None;
	let mut waiting_press = None;
	let mut latest_drop_target = None;
	let mut latest_kept_areas = None;
	let mut latest_text_caret = None;

	if events.send(UiEvent::Ready).is_err() {
		return;
	}

	loop {
		let wake = ui_repaint_at.map_or(next_auto_save, |at| at.min(next_auto_save));

		let first = match waiting_press.take() {
			Some(press) => Some(press),
			None => match commands.recv_timeout(wake.saturating_duration_since(Instant::now())) {
				Ok(command) => Some(command),
				Err(RecvTimeoutError::Timeout) => None,
				Err(RecvTimeoutError::Disconnected) => return,
			},
		};

		for command in first.into_iter().chain(std::iter::from_fn(|| commands.try_recv().ok())) {
			// A press may close the menu that an earlier click is in, so the interface responds to that click first
			if size.0 > 0 && size.1 > 0 && is_press(&command) && clicks::any_waiting(&ctx, &input.events) {
				waiting_press = Some(command);
				break;
			}

			let command = match command {
				Command::Ui(command) => command,
				Command::Restart => {
					if events.send(UiEvent::Ready).is_err() {
						return;
					}
					continue;
				}
				Command::Shutdown => return,
			};
			match command {
				UiCommand::Input(event) => {
					if let Some(translated) = input.translate(event, scale) {
						let first_command = editor.commands.len();
						editor::frame(&ctx, |frame| press_hold.handle(&translated, frame));
						editor::frame(&ctx, |frame| {
							clipboard::handle_other_shortcuts(&translated, frame, &mut input.events, &mut editor.selection_read);
						});
						editor::frame(&ctx, |frame| capture_press(&translated, frame, &mut editor.commands));
						input_manager.pen = input.pen;
						editor.stores.tooltip.handle(&translated, start.elapsed().as_secs_f64());
						context_menu::handle(&ctx, &mut editor.stores.context_menu, &translated, &mut editor.commands);
						editor::frame(&ctx, |frame| {
							input_manager.handle(translated, start.elapsed().as_secs_f64(), &editor.stores, frame, &mut editor.commands)
						});
						press_hold.hold(&mut editor.commands, first_command);
					}
					if input.incoming_drag.is_none() {
						latest_drop_target = None;
					}
					ui_repaint = true;
				}
				UiCommand::Resized { width, height } => {
					if size != (width, height) {
						size = (width, height);
						ui_repaint = true;
					}
				}
				UiCommand::ScaleChanged(new_scale) => {
					scale = new_scale as f32;
					ui_repaint = true;
				}
				UiCommand::Refresh => ui_repaint = true,
				UiCommand::Message(messages) => {
					for message in messages {
						if let Some(message) = editor.stores.apply(message) {
							crate::managers::handle_message(message, &ctx, &mut editor, &mut input.events);
						}
					}
					ui_repaint = true;
				}
				UiCommand::BeginFrame => frame_begun = true,
			}
		}

		let now = Instant::now();
		if now >= next_auto_save {
			next_auto_save = now + AUTO_SAVE_INTERVAL;
			editor.commands.push(EditorCommand::AutoSaveAllDocuments {}.into());
		}
		if ui_repaint_at.is_some_and(|at| now >= at) {
			ui_repaint = true;
			ui_repaint_at = None;
		}

		let mut focus_report = None;
		if (frame_begun && ui_repaint || waiting_press.is_some()) && size.0 > 0 && size.1 > 0 {
			ui_repaint = false;
			clicks::add_counts(&ctx, input.click_counts.drain(..));
			let raw_input = egui::RawInput {
				screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0 as f32, size.1 as f32) / scale)),
				time: Some(start.elapsed().as_secs_f64()),
				events: take_events(
					&mut input.events,
					editor::frame(&ctx, |frame| frame.text_field_focused || (editor.stores.dialog.visible && !frame.menu_takes_keys)),
					editor::frame(&ctx, |frame| frame.menu_takes_keys),
				),
				viewports: std::iter::once((
					egui::ViewportId::ROOT,
					egui::ViewportInfo {
						native_pixels_per_point: Some(scale),
						..Default::default()
					},
				))
				.collect(),
				focused: !input.window_unfocused,
				max_texture_side: Some(device.limits().max_texture_dimension_2d as usize),
				..Default::default()
			};
			editor::frame(&ctx, |frame| frame.incoming_drag = input.incoming_drag);
			let output = ctx.run_ui(raw_input, |ui| editor.ui(ui));
			focus_report = editor::frame(&ctx, |frame| press_hold.drawn(frame, &mut editor.commands));

			let tooltip_was_visible = editor.stores.tooltip.visible_at.is_some();
			if let Some(deadline) = editor.stores.tooltip.update(editor::frame(&ctx, |frame| frame.tooltip.take()), start.elapsed().as_secs_f64()) {
				let deadline = start + Duration::from_secs_f64(deadline);
				ui_repaint_at = Some(ui_repaint_at.map_or(deadline, |at| at.min(deadline)));
			}
			if editor.stores.tooltip.visible_at.is_some() != tooltip_was_visible {
				ui_repaint = true;
			}

			if let Some(viewport_output) = output.viewport_output.get(&egui::ViewportId::ROOT) {
				let delay = viewport_output.repaint_delay;
				if delay.is_zero() {
					ui_repaint = true;
				} else if let Some(at) = Instant::now().checked_add(delay) {
					ui_repaint_at = Some(ui_repaint_at.map_or(at, |existing| existing.min(at)));
				}
			}

			let cursor = crate::cursor::cursor_for(&ctx, output.platform_output.cursor_icon, &editor);
			if latest_cursor.as_ref() != Some(&cursor) {
				latest_cursor = Some(cursor.clone());
				if events.send(UiEvent::Cursor(cursor)).is_err() {
					return;
				}
			}

			if input.incoming_drag.is_some() {
				let graph_open = editor.stores.document.graph_view_overlay_open;
				let drop_target = editor::frame(&ctx, |frame| frame.drop_target(graph_open));
				if latest_drop_target.as_ref() != Some(&drop_target) {
					latest_drop_target = Some(drop_target.clone());
					if events.send(UiEvent::DropTarget(drop_target)).is_err() {
						return;
					}
				}
			}

			let kept_areas = editor::frame(&ctx, |frame| {
				frame.kept_presses.iter().chain(&frame.kept_wheel).map(|&area| window_area(area, scale)).collect::<Vec<_>>()
			});
			if latest_kept_areas.as_ref() != Some(&kept_areas) {
				latest_kept_areas = Some(kept_areas.clone());
				if events.send(UiEvent::KeptAreas(kept_areas)).is_err() {
					return;
				}
			}

			let ime = output.platform_output.ime;
			let text_caret = ime.map(|ime| window_area(ime.cursor_rect, scale));
			let interrupted = ime.is_some_and(|ime| ime.should_interrupt_composition);
			if interrupted || latest_text_caret != Some(text_caret) {
				latest_text_caret = Some(text_caret);
				if events.send(UiEvent::TextCaret { area: text_caret, interrupted }).is_err() {
					return;
				}
			}

			editor::frame(&ctx, |frame| input_manager.update_direct_input(frame, &mut editor.commands));
			crate::managers::clipboard::answer_selection_read(&ctx, &mut editor, &output.platform_output.commands);

			let texture = renderer.render(&ctx, output, size);
			if frame_begun && events.send(UiEvent::Frame(texture)).is_err() {
				return;
			}

			if !initialized {
				initialized = true;
				editor.commands.push(EditorCommand::InitPortfolio {}.into());
				if crashed {
					editor.commands.push(EditorCommand::ResendAllLayouts {}.into());
				}
			}
			frame_begun = false;
		}

		for message in editor.commands.drain(..) {
			if events.send(UiEvent::Message(Box::new(message))).is_err() {
				return;
			}
		}
		if let Some((focused, answered_presses)) = focus_report
			&& events.send(UiEvent::TextFieldFocus { focused, answered_presses }).is_err()
		{
			return;
		}
	}
}

fn is_press(command: &Command) -> bool {
	let Command::Ui(UiCommand::Input(InputEvent { kind, .. })) = command else { return false };
	matches!(
		kind,
		InputEventKind::Pointer {
			action: PointerAction::Press { .. },
			..
		}
	)
}

fn window_area(area: Rect, scale: f32) -> WindowArea {
	let area = area * scale;
	WindowArea {
		position: PhysicalPosition::new(area.min.x, area.min.y).cast(),
		size: PhysicalSize::new(area.width(), area.height()).cast(),
	}
}

fn take_events(events: &mut Vec<egui::Event>, tab_moves_focus: bool, tab_moves_through_menu: bool) -> Vec<egui::Event> {
	let mut events = std::mem::take(events);
	if tab_moves_focus {
		return events;
	}

	// egui would move its focus by any Tab that it's given, so a menu gets the arrow key that does the same in it
	if tab_moves_through_menu {
		for event in &mut events {
			if let egui::Event::Key {
				key: key @ egui::Key::Tab, modifiers, ..
			} = event
			{
				*key = if modifiers.shift { egui::Key::ArrowUp } else { egui::Key::ArrowDown };
				modifiers.shift = false;
			}
		}
	}
	events.retain(|event| !matches!(event, egui::Event::Key { key: egui::Key::Tab, .. }));
	events
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::mpsc::channel;

	#[test]
	fn tab_steps_through_an_open_menu_and_is_otherwise_kept_from_moving_the_focus() {
		let taken = |modifiers, tab_moves_focus, tab_moves_through_menu| {
			let mut events = vec![egui::Event::Key {
				key: egui::Key::Tab,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers,
			}];
			take_events(&mut events, tab_moves_focus, tab_moves_through_menu).first().and_then(|event| match event {
				egui::Event::Key { key, .. } => Some(*key),
				_ => None,
			})
		};
		let (plain, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
		assert_eq!(taken(plain, false, true), Some(egui::Key::ArrowDown));
		assert_eq!(taken(shift, false, true), Some(egui::Key::ArrowUp));
		assert_eq!(taken(plain, true, true), Some(egui::Key::Tab), "in the menu's search box");
		assert_eq!(taken(plain, false, false), None);
	}

	#[test]
	fn a_run_that_panics_is_reported_as_a_crash_and_run_again() {
		let (events, reported) = channel();
		let mut runs = Vec::new();
		supervise(&events, |crashed| {
			runs.push(crashed);
			if !crashed {
				panic!("the first run");
			}
		});
		assert_eq!(runs, [false, true]);
		assert!(matches!(reported.try_recv(), Ok(UiEvent::Crashed)));
		assert!(reported.try_recv().is_err());
	}

	#[test]
	fn what_was_queued_for_a_crashed_run_is_dropped_up_to_the_restart() {
		let (commands, queued) = channel();
		for command in [Command::Ui(UiCommand::Refresh), Command::Restart, Command::Ui(UiCommand::BeginFrame)] {
			commands.send(command).unwrap();
		}
		assert!(restarted(&queued));
		assert!(matches!(queued.try_recv(), Ok(Command::Ui(UiCommand::BeginFrame))));
	}
}
