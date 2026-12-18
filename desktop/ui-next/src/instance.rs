use crate::components::editor::{self, Editor};
use crate::input::InputTranslator;
use crate::managers::input::InputManager;
use crate::renderer::Renderer;
use crate::{UiCommand, UiEvent, theme};
use egui::{Context, Rect, pos2, vec2};
use graphite_desktop_ui_types::MULTICLICK_TIMEOUT;
use graphite_wasm_wrapper::EditorCommand;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, UNIX_EPOCH};

const AUTO_SAVE_INTERVAL: Duration = Duration::from_secs(graphite_editor::consts::AUTO_SAVE_TIMEOUT_SECONDS);
const ANIMATION_FRAME_INTERVAL: Duration = Duration::from_millis(16);
const FRAME_SHOWN_TIMEOUT: Duration = Duration::from_millis(50);

pub(crate) enum Command {
	Ui(UiCommand),
	Restart,
	Shutdown,
}

fn context() -> Context {
	let ctx = Context::default();
	ctx.set_fonts(theme::font_definitions());
	theme::register(&ctx);
	ctx.all_styles_mut(|style| {
		style.spacing.item_spacing = egui::Vec2::ZERO;
		style.interaction.interact_radius = 0.;
	});
	ctx.options_mut(|options| {
		options.max_passes = std::num::NonZeroUsize::new(3).unwrap();
		options.zoom_with_keyboard = false;
		options.input_options.surrender_focus_on = egui::SurrenderFocusOn::Presses;
		options.input_options.max_click_duration = f64::INFINITY;
		options.input_options.max_double_click_delay = MULTICLICK_TIMEOUT.as_secs_f64();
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
	let mut renderer = Renderer::new(device, queue);

	let mut size = (0_u32, 0_u32);
	let mut scale = 1_f32;

	let mut ui_repaint = true;
	let mut ui_repaint_at: Option<Instant> = None;
	let mut pacing = Pacing::default();
	let mut initialized = false;
	let start = Instant::now();
	let mut next_animation_frame = start;
	let mut host_drives_animation_frames = false;
	let mut next_auto_save = start + AUTO_SAVE_INTERVAL;
	let mut latest_cursor = None;

	if events.send(UiEvent::Ready).is_err() {
		return;
	}

	loop {
		let next_tick = if host_drives_animation_frames { next_auto_save } else { next_animation_frame.min(next_auto_save) };
		let wake = [ui_repaint_at, pacing.deadline()].into_iter().flatten().fold(next_tick, Instant::min);

		let first = match commands.recv_timeout(wake.saturating_duration_since(Instant::now())) {
			Ok(command) => Some(command),
			Err(RecvTimeoutError::Timeout) => None,
			Err(RecvTimeoutError::Disconnected) => return,
		};

		for command in first.into_iter().chain(std::iter::from_fn(|| commands.try_recv().ok())) {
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
						editor.stores.tooltip.handle(&translated, start.elapsed().as_secs_f64());
						editor::frame(&ctx, |frame| {
							input_manager.handle(translated, start.elapsed().as_secs_f64(), &editor.stores, frame, &mut editor.commands)
						});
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
				UiCommand::Presented(slot) => pacing.shown(slot),
				UiCommand::HostDrivesAnimationFrames => host_drives_animation_frames = true,
			}
		}

		let now = Instant::now();
		if !host_drives_animation_frames && now >= next_animation_frame {
			next_animation_frame = now + ANIMATION_FRAME_INTERVAL;
			editor.commands.push(
				EditorCommand::AnimationFrame {
					timestamp: UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64,
				}
				.into(),
			);
		}
		if now >= next_auto_save {
			next_auto_save = now + AUTO_SAVE_INTERVAL;
			editor.commands.push(EditorCommand::AutoSaveAllDocuments {}.into());
		}
		if ui_repaint_at.is_some_and(|at| now >= at) {
			ui_repaint = true;
			ui_repaint_at = None;
		}

		if pacing.ready() && ui_repaint && size.0 > 0 && size.1 > 0 {
			ui_repaint = false;
			let raw_input = egui::RawInput {
				screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(size.0 as f32, size.1 as f32) / scale)),
				time: Some(start.elapsed().as_secs_f64()),
				events: take_events(&mut input.events, editor::frame(&ctx, |frame| frame.text_field_focused) || editor.stores.dialog.visible),
				viewports: std::iter::once((
					egui::ViewportId::ROOT,
					egui::ViewportInfo {
						native_pixels_per_point: Some(scale),
						..Default::default()
					},
				))
				.collect(),
				max_texture_side: Some(device.limits().max_texture_dimension_2d as usize),
				..Default::default()
			};
			let output = ctx.run_ui(raw_input, |ui| editor.ui(ui));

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

			editor::frame(&ctx, |frame| input_manager.update_direct_input(frame, &mut editor.commands));
			crate::managers::clipboard::answer_selection_read(&mut editor, &output.platform_output.commands);

			let sent = match renderer.render(&ctx, output, size) {
				Some(texture) => {
					let answered_slot = pacing.drew();
					events.send(UiEvent::Frame(texture, answered_slot))
				}
				None => events.send(UiEvent::Idle(pacing.take_unanswered_slot())),
			};
			if sent.is_err() {
				return;
			}

			if !initialized {
				initialized = true;
				editor.commands.push(EditorCommand::InitPortfolio {}.into());
				if crashed {
					editor.commands.push(EditorCommand::ResendAllLayouts {}.into());
				}
			}
		} else if !ui_repaint
			&& let Some(slot) = pacing.take_unanswered_slot()
			&& events.send(UiEvent::Idle(Some(slot))).is_err()
		{
			return;
		}

		for message in editor.commands.drain(..) {
			if events.send(UiEvent::Message(Box::new(message))).is_err() {
				return;
			}
		}
	}
}

fn take_events(events: &mut Vec<egui::Event>, tab_moves_focus: bool) -> Vec<egui::Event> {
	let mut events = std::mem::take(events);
	if !tab_moves_focus {
		events.retain(|event| !matches!(event, egui::Event::Key { key: egui::Key::Tab, .. }));
	}
	events
}

#[derive(Default)]
struct Pacing {
	waiting_since: Option<Instant>,
	/// The frame slot of the latest `Presented`, until a drawn frame or an `Idle` answers it.
	unanswered_slot: Option<u64>,
}

impl Pacing {
	fn deadline(&self) -> Option<Instant> {
		self.waiting_since.map(|since| since + FRAME_SHOWN_TIMEOUT)
	}

	fn shown(&mut self, slot: u64) {
		self.waiting_since = None;
		self.unanswered_slot = Some(slot);
	}

	fn take_unanswered_slot(&mut self) -> Option<u64> {
		self.unanswered_slot.take()
	}

	fn ready(&mut self) -> bool {
		if self.waiting_since.is_some_and(|since| since.elapsed() >= FRAME_SHOWN_TIMEOUT) {
			self.waiting_since = None;
		}
		self.waiting_since.is_none()
	}

	/// Returns the frame slot this frame answers, if it is the first drawn since that slot's `Presented`.
	fn drew(&mut self) -> Option<u64> {
		self.waiting_since = Some(Instant::now());
		self.unanswered_slot.take()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::mpsc::channel;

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
		for command in [Command::Ui(UiCommand::Refresh), Command::Restart, Command::Ui(UiCommand::Presented(0))] {
			commands.send(command).unwrap();
		}
		assert!(restarted(&queued));
		assert!(matches!(queued.try_recv(), Ok(Command::Ui(UiCommand::Presented(0)))));
	}
}
