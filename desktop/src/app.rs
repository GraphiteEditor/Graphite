use graphite_desktop_ui_types::{InputEventKind, PointerAction};
use graphite_desktop_update::Installation;
use rand::RngExt;
use rfd::AsyncFileDialog;
use std::cell::Cell;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};
use winit::application::ApplicationHandler;
use winit::data_transfer::{DataTransferId, TypeHint};
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseButton, PointerSource, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, DndAction, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::WindowId;

use crate::data_transfer::{self, TransferReads, TransferTarget};
use crate::dirs;
use crate::event::{AppEvent, AppEventScheduler};
use crate::frame_clock::{FrameClock, FrameTick};
use crate::input::{InputState, PressHold};
use crate::persist;
use crate::preferences;
use crate::render::{RenderError, RenderState, ViewportBounds};
use crate::spawner::TokioSpawner;
use crate::ui::{InputEvent, Ui, UiCommand};
use crate::window::Window;
use crate::wrapper::messages::{DataTransfer, DesktopFrontendMessage, DesktopWrapperMessage, FrontendMessage, IngestAction, InputMessage};
use crate::wrapper::{DesktopWrapper, FolderStore, MmapResourceStorage, WgpuContext, WgpuExecutor, WgpuFeatures};

mod frame_pacer;
use frame_pacer::FramePacer;

/// How far the pointer moves before a press on the title bar drags the window, in logical pixels.
const WINDOW_DRAG_THRESHOLD: f64 = 4.;

pub(crate) struct App {
	render_state: Option<RenderState>,
	wgpu_executor: WgpuExecutor,
	window: Option<Window>,
	window_scale: f64,
	window_size: PhysicalSize<u32>,
	window_maximized: bool,
	window_fullscreen: bool,
	window_pending_drag: bool,
	left_press_position: Option<PhysicalPosition<f64>>,
	/// Where the pointer is in the window while dragging it, which stays the same as the window follows.
	window_drag_position: Option<PhysicalPosition<f64>>,
	transfer_reads: TransferReads,
	incoming_drag: Option<IncomingDrag>,
	input_state: InputState,
	press_hold: PressHold,
	app_event_receiver: Receiver<AppEvent>,
	app_event_scheduler: AppEventScheduler,
	desktop_wrapper: DesktopWrapper,
	runtime_command_sender: Sender<RuntimeCommand>,
	frame_clock: FrameClock,
	frame_pacer: FramePacer,
	/// More than one means the system is running its own loop, like Windows does while the window is moved or resized, which never gets to `about_to_wait`.
	ticks_since_wait: u32,
	ui: Ui,
	ui_initialized: bool,
	ui_frame_received: bool,
	interface_shown: bool,
	ui_startup_buffer: Vec<Vec<FrontendMessage>>,
	preferences: preferences::DesktopPreferences,
	launch_documents: Option<Vec<PathBuf>>,
	exiting: bool,
	exit_reason: ExitReason,
	update_in_home_folder: bool,
}

impl App {
	pub(crate) fn init() {
		Window::init();
	}

	pub(crate) fn new(
		ui: Ui,
		wgpu_context: WgpuContext,
		app_event_receiver: Receiver<AppEvent>,
		app_event_scheduler: AppEventScheduler,
		preferences: preferences::DesktopPreferences,
		launch_documents: Vec<PathBuf>,
	) -> Self {
		let ctrlc_app_event_scheduler = app_event_scheduler.clone();
		ctrlc::set_handler(move || {
			tracing::info!("Termination signal received, exiting...");
			ctrlc_app_event_scheduler.schedule(AppEvent::Exit);
		})
		.expect("Error setting Ctrl-C handler");

		let (runtime_command_sender, start_render_receiver) = std::sync::mpsc::channel();

		let async_runtime = tokio::runtime::Builder::new_multi_thread()
			.thread_name("graphite-async")
			.enable_all()
			.build()
			.expect("failed to construct tokio runtime");

		let resource_storage = MmapResourceStorage::new(dirs::app_resources_dir()).expect("Failed to initialize on-disk resource storage");

		let wake_scheduler = app_event_scheduler.clone();
		let editor_wake = move || {
			wake_scheduler.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::Wake));
		};
		let runtime_wake_sender = runtime_command_sender.clone();
		let runtime_wake = move || {
			let _ = runtime_wake_sender.send(RuntimeCommand::Run);
		};
		let wgpu_executor = WgpuExecutor::with_context(wgpu_context).expect("Failed to create WgpuExecutor");
		let (desktop_wrapper, mut node_runtime) = DesktopWrapper::new(
			rand::rng().random(),
			Arc::new(resource_storage),
			Arc::new(FolderStore::new(dirs::app_autosave_documents_dir())),
			wgpu_executor.clone(),
			TokioSpawner::new(async_runtime.handle().clone()),
			editor_wake,
			runtime_wake,
		);

		let rendering_app_event_scheduler = app_event_scheduler.clone();

		let node_runtime_thread = std::thread::Builder::new()
			.name("graphite-node-runtime".to_string())
			.stack_size(64 * 1024 * 1024) // 64 MB
			.spawn(move || {
				loop {
					let first = start_render_receiver.recv_timeout(Duration::from_millis(100)).ok();
					let timed_out = first.is_none();
					let mut updated = false;
					for command in first.into_iter().chain(start_render_receiver.try_iter()) {
						match command {
							RuntimeCommand::Update => updated = true,
							RuntimeCommand::Run => {}
							RuntimeCommand::Exit => return,
						}
					}

					if updated || timed_out {
						node_runtime.update();
					}
					let texture = async_runtime.block_on(node_runtime.run());
					rendering_app_event_scheduler.schedule(AppEvent::ViewportTexture { texture, updated });
				}
			});

		if let Err(e) = node_runtime_thread {
			tracing::error!("Failed to spawn node runtime thread: {e}");
		}

		let frame_clock = FrameClock::new(app_event_scheduler.clone());

		Self {
			render_state: None,
			wgpu_executor,
			window: None,
			window_scale: 1.,
			window_size: PhysicalSize { width: 0, height: 0 },
			window_maximized: false,
			window_fullscreen: false,
			window_pending_drag: false,
			left_press_position: None,
			window_drag_position: None,
			transfer_reads: TransferReads::default(),
			incoming_drag: None,
			input_state: InputState::new(),
			press_hold: PressHold::default(),
			app_event_receiver,
			app_event_scheduler,
			desktop_wrapper,
			ui,
			ui_frame_received: false,
			interface_shown: false,
			runtime_command_sender,
			frame_clock,
			frame_pacer: FramePacer::default(),
			ticks_since_wait: 0,
			ui_initialized: false,
			ui_startup_buffer: Vec::new(),
			preferences,
			launch_documents: Some(launch_documents),
			exiting: false,
			exit_reason: ExitReason::Shutdown,
			update_in_home_folder: false,
		}
	}

	pub(crate) fn run(mut self, mut event_loop: EventLoop) -> ExitReason {
		event_loop.run_on_demand_ext().unwrap().run_app_on_demand(&mut self).unwrap();
		self.exit_reason
	}

	fn exit(&mut self, reason: Option<ExitReason>) {
		if std::mem::replace(&mut self.exiting, true) {
			return;
		}
		let _ = self.runtime_command_sender.send(RuntimeCommand::Exit);
		if let Some(reason) = reason {
			self.exit_reason = reason;
		}
		self.app_event_scheduler.schedule(AppEvent::Exit);
	}

	fn restart_ui(&mut self) {
		if let Err(error) = self.ui.restart() {
			tracing::error!("Failed to restart the UI: {error}");
			self.exit(Some(ExitReason::Shutdown));
			return;
		}
		self.ui_initialized = false;
		let held = self.press_hold.reset();
		self.dispatch_input(held);

		self.window_size = PhysicalSize { width: 0, height: 0 };
		self.window_scale = 1.;
		self.window_maximized = false;
		self.window_fullscreen = false;
		self.resize();
	}

	fn resize(&mut self) {
		let Some(window) = &self.window else {
			tracing::error!("Resize failed due to missing window");
			return;
		};

		let maximized = window.is_maximized();
		if maximized != self.window_maximized {
			self.window_maximized = maximized;
			self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::UpdateMaximized { maximized }));
		}

		let fullscreen = window.is_fullscreen();
		if fullscreen != self.window_fullscreen {
			self.window_fullscreen = fullscreen;
			self.app_event_scheduler
				.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::UpdateFullscreen { fullscreen }));
		}

		let size = window.surface_size();
		let scale = window.scale_factor() * self.preferences.ui_scale;
		let is_new_size = size != self.window_size;
		let is_new_scale = scale != self.window_scale;

		if !is_new_size && !is_new_scale {
			return;
		}

		if is_new_size {
			self.ui.send(UiCommand::Resized {
				width: size.width,
				height: size.height,
			});
		}
		if is_new_scale {
			self.ui.send(UiCommand::ScaleChanged(scale));
		}

		self.ui.send(UiCommand::Refresh);

		if let Some(render_state) = &mut self.render_state {
			render_state.resize(size.width, size.height);
		}

		window.request_redraw();

		self.window_size = size;
		self.window_scale = scale;
	}

	fn process_input(&mut self, event: &WindowEvent) {
		let ui_told_of_press = Cell::new(false);
		let button_held = self.input_state.dragging_on_canvas();
		let passed_positions = self.window.as_ref().map(|window| window.passed_positions(event, button_held)).unwrap_or_default();

		self.input_state.process(
			event,
			&passed_positions,
			|message| {
				if let Some(message) = self.press_hold.pass(message, ui_told_of_press.get()) {
					self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::Input(message)));
				}
			},
			|input| {
				let is_press = matches!(
					input.kind,
					InputEventKind::Pointer {
						action: PointerAction::Press { .. },
						..
					}
				);
				ui_told_of_press.set(ui_told_of_press.get() || is_press);
				self.ui.send(UiCommand::Input(input));
			},
		);
		if ui_told_of_press.get() {
			self.press_hold.ui_told_of_press();
		}
	}

	fn dispatch_input(&mut self, messages: Vec<InputMessage>) {
		for message in messages {
			self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::Input(message));
		}
	}

	fn begin_frame(&mut self, tick: FrameTick) {
		if let Some(window) = &self.window {
			if !window.can_render() {
				if window.is_minimized() {
					self.frame_clock.set_paused(true);
				}
				return;
			}
			self.frame_clock.follow(window.current_monitor());
		}
		self.frame_pacer.begin_frame(tick);

		let touchpad_events = self.window.as_ref().map(Window::touchpad_events).unwrap_or_default();
		for event in touchpad_events.into_iter().chain(self.input_state.momentum_event()) {
			self.process_input(&event);
		}

		if self.ui_initialized {
			let timestamp = UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64;
			self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::AnimationFrame { timestamp });
		}
		self.ui.send(UiCommand::BeginFrame);
	}

	fn advance_frame(&mut self) {
		let damaged = self.render_state.as_ref().is_some_and(RenderState::surface_outdated) && self.window.as_ref().is_some_and(Window::can_render);
		if self.frame_pacer.draw_due(Instant::now(), damaged)
			&& let Some(window) = &self.window
		{
			window.request_redraw();
		}
		if self.frame_pacer.runtime_update_due() {
			let _ = self.runtime_command_sender.send(RuntimeCommand::Update);
		}
	}

	fn handle_desktop_frontend_message(&mut self, message: DesktopFrontendMessage, responses: &mut Vec<DesktopWrapperMessage>) {
		match message {
			DesktopFrontendMessage::ToUi(messages) => self.send_or_queue_ui_message(messages),
			DesktopFrontendMessage::OpenFileDialog { title, options, action } => {
				let app_event_scheduler = self.app_event_scheduler.clone();
				let (dialog, owner) = self.file_dialog();
				let _ = thread::spawn(move || {
					let _owner = owner;
					let mut dialog = dialog.set_title(title);
					for filter in data_transfer::selectable_file_types(options.filters) {
						dialog = dialog.add_filter(filter.name, &filter.extensions);
					}

					let handles = if options.multiple {
						futures::executor::block_on(dialog.pick_files()).unwrap_or_default()
					} else {
						futures::executor::block_on(dialog.pick_file()).into_iter().collect()
					};

					let files = data_transfer::read_files(handles.iter().map(|handle| handle.path().to_path_buf()));
					if !files.is_empty() {
						let message = DesktopWrapperMessage::Ingest { content: DataTransfer(files), action };
						app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
					}
				});
			}
			DesktopFrontendMessage::SaveFileDialog {
				title,
				default_filename,
				default_folder,
				filters,
				context,
			} => {
				let app_event_scheduler = self.app_event_scheduler.clone();
				let (dialog, owner) = self.file_dialog();
				let _ = thread::spawn(move || {
					let _owner = owner;
					let mut dialog = dialog.set_title(title).set_file_name(default_filename);
					if let Some(folder) = default_folder {
						dialog = dialog.set_directory(folder);
					}
					for filter in filters {
						dialog = dialog.add_filter(filter.name, &filter.extensions);
					}

					let show_dialog = async move { dialog.save_file().await.map(|f| f.path().to_path_buf()) };

					let path = futures::executor::block_on(show_dialog);
					let message = DesktopWrapperMessage::SaveFileDialogResult { path, context };
					app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
				});
			}
			DesktopFrontendMessage::ChooseExportFolder {
				export_id,
				title,
				name,
				default_folder,
			} => {
				let app_event_scheduler = self.app_event_scheduler.clone();
				let (dialog, owner) = self.file_dialog();
				let _ = thread::spawn(move || {
					let _owner = owner;
					let mut dialog = dialog.set_title(title);
					if let Some(folder) = default_folder {
						dialog = dialog.set_directory(folder);
					}

					let picked = futures::executor::block_on(dialog.pick_folder());
					let result = picked.map(|parent| create_new_folder(parent.path(), &name)).transpose().map_err(|e| e.to_string());
					let message = DesktopWrapperMessage::ExportFolderCreated { export_id, result };
					app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
				});
			}
			DesktopFrontendMessage::WriteExportFrame { export_id, path, content } => {
				if let Err(e) = fs::write(&path, content) {
					tracing::error!("Failed to write file {}: {}", path.display(), e);
					responses.push(DesktopWrapperMessage::ExportFrameWriteFailed { export_id, error: e.to_string() });
				}
			}
			DesktopFrontendMessage::WriteFile { path, content, document_id } => {
				let result = fs::write(&path, content);
				if let Err(e) = &result {
					tracing::error!("Failed to write file {}: {}", path.display(), e);
				}

				if let Some(document_id) = document_id {
					let result = result.map(|()| path).map_err(|e| e.to_string());
					let message = DesktopWrapperMessage::DocumentWriteResult { document_id, result };
					self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
				}
			}
			DesktopFrontendMessage::OpenUrl(url) => {
				let _ = thread::spawn(move || {
					if let Err(e) = open::that(&url) {
						tracing::error!("Failed to open URL: {}: {}", url, e);
					}
				});
			}
			DesktopFrontendMessage::UpdateViewportPhysicalBounds { x, y, width, height } => {
				self.input_state.set_viewport_info(x, y, width, height, self.window_scale);

				if let Some(render_state) = &mut self.render_state {
					render_state.set_viewport_bounds(ViewportBounds { x, y, width, height });
				}
			}
			DesktopFrontendMessage::WindowUpdateDirectInput { enabled } => {
				self.input_state.set_direct_input(enabled);
			}
			DesktopFrontendMessage::WakeNodeRuntime => {
				self.frame_pacer.request_runtime_update();
			}
			DesktopFrontendMessage::PersistenceWriteState { state } => {
				persist::write_state(state);
			}
			DesktopFrontendMessage::PersistenceReadState => {
				responses.push(DesktopWrapperMessage::LoadPersistedState {
					state: persist::read_state_with_crash(),
				});
			}
			DesktopFrontendMessage::PersistenceUpdatePreferences { preferences } => {
				let old_preferences = self.preferences.clone();
				self.preferences = preferences::DesktopPreferences::from(&preferences);

				preferences::write(preferences);

				if old_preferences.present_mode != self.preferences.present_mode
					&& let Some(render_state) = &mut self.render_state
				{
					render_state.set_present_mode(self.preferences.present_mode);
					self.frame_pacer.set_present_mode(render_state.surface_configuration().present_mode);
				}

				if old_preferences.ui_scale != self.preferences.ui_scale {
					self.resize();
				}
			}
			DesktopFrontendMessage::PersistenceLoadPreferences => {
				let preferences = preferences::read();
				let message = DesktopWrapperMessage::LoadPreferences { preferences };
				responses.push(message);
			}
			DesktopFrontendMessage::OpenLaunchDocuments => {
				let Some(launch_documents) = std::mem::take(&mut self.launch_documents) else {
					return;
				};
				self.app_event_scheduler.schedule(AppEvent::OpenFiles(launch_documents));
			}
			DesktopFrontendMessage::UpdateMenu { entries } => {
				if let Some(window) = &self.window {
					window.update_menu(entries);
				}
			}
			DesktopFrontendMessage::ClipboardRead { action } => {
				self.app_event_scheduler.schedule(AppEvent::ClipboardRead(action));
			}
			DesktopFrontendMessage::ClipboardWrite(content) => {
				self.app_event_scheduler.schedule(AppEvent::ClipboardWrite(content));
			}
			DesktopFrontendMessage::PointerLock => {
				if self.input_state.lock_pointer()
					&& let Some(window) = &self.window
				{
					window.start_pointer_lock();
				}
			}
			DesktopFrontendMessage::WindowClose => {
				self.app_event_scheduler.schedule(AppEvent::Exit);
			}
			DesktopFrontendMessage::WindowMinimize => {
				if let Some(window) = &self.window {
					window.minimize();
				}
			}
			DesktopFrontendMessage::WindowMaximize => {
				if let Some(window) = &mut self.window {
					window.toggle_maximize();
				}
			}
			DesktopFrontendMessage::WindowFullscreen => {
				if let Some(window) = &mut self.window {
					window.toggle_fullscreen();

					// With an auto-hiding taskbar, maximized and fullscreen can be the same size, so the title bar can't rely on a resize event
					self.resize();
				}
			}
			DesktopFrontendMessage::WindowDrag => {
				// The button may already be released by the time this arrives, and Winit ignores all later drags once one starts without it held
				self.window_pending_drag = self.left_press_position.is_some();
			}
			DesktopFrontendMessage::WindowFocus => {
				if let Some(window) = &self.window {
					window.focus();
				}
			}
			DesktopFrontendMessage::WindowHide => {
				if let Some(window) = &self.window {
					window.hide();
				}
			}
			DesktopFrontendMessage::WindowHideOthers => {
				if let Some(window) = &self.window {
					window.hide_others();
				}
			}
			DesktopFrontendMessage::WindowShowAll => {
				if let Some(window) = &self.window {
					window.show_all();
				}
			}
			DesktopFrontendMessage::Restart => {
				self.exit(Some(ExitReason::Restart {
					update_in_home_folder: self.update_in_home_folder,
				}));
			}
			DesktopFrontendMessage::AllowUpdateInHomeFolder => {
				self.update_in_home_folder = true;
			}
			DesktopFrontendMessage::LoadThirdPartyLicenses => {
				let compressed = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/third-party-licenses.txt.xz"));
				let mut reader = lzma_rust2::XzReader::new(compressed.as_slice(), false);
				let mut text = String::new();
				if let Err(e) = reader.read_to_string(&mut text) {
					tracing::error!("Failed to decompress third-party licenses: {e}");
					return;
				}

				let message = DesktopWrapperMessage::LoadThirdPartyLicenses { text };
				responses.push(message);
			}
		}
	}

	fn handle_desktop_frontend_messages(&mut self, messages: Vec<DesktopFrontendMessage>) {
		let mut responses = Vec::new();
		for message in messages {
			self.handle_desktop_frontend_message(message, &mut responses);
		}
		for message in responses {
			self.dispatch_desktop_wrapper_message(message);
		}
	}

	fn dispatch_desktop_wrapper_message(&mut self, message: DesktopWrapperMessage) {
		let responses = self.desktop_wrapper.dispatch(message);
		self.handle_desktop_frontend_messages(responses);
	}

	fn send_or_queue_ui_message(&mut self, message: Vec<FrontendMessage>) {
		if self.ui_initialized {
			self.ui.send(UiCommand::Message(message));
		} else {
			self.ui_startup_buffer.push(message);
		}
	}

	fn user_event(&mut self, event_loop: &dyn ActiveEventLoop, event: AppEvent) {
		match event {
			AppEvent::UiInitialized => {
				self.ui_initialized = true;
				self.ui_frame_received = false;
				for message in self.ui_startup_buffer.drain(..) {
					self.ui.send(UiCommand::Message(message));
				}
			}
			AppEvent::TextFieldFocus { focused, answered_presses } => {
				let released = self.press_hold.answer(focused, answered_presses);
				self.dispatch_input(released);
			}
			AppEvent::DesktopWrapperMessage(message) => self.dispatch_desktop_wrapper_message(message),
			AppEvent::ViewportTexture { texture, updated } => {
				self.frame_pacer.runtime_answered(updated, texture.is_some());
				if let Some(texture) = texture
					&& let Some(render_state) = self.render_state.as_mut()
				{
					render_state.bind_viewport_texture(texture);
				}
			}
			AppEvent::BeginFrame => {
				// The system's own loop doesn't wake the app at the last frame's deadline, so it's checked here
				self.ticks_since_wait += 1;
				if self.ticks_since_wait > 1 {
					self.advance_frame();
				}

				if let Some(tick) = self.frame_clock.take_tick() {
					self.begin_frame(tick);
				}
			}
			AppEvent::UiUpdate(texture) => {
				if let Some(render_state) = self.render_state.as_mut() {
					render_state.bind_ui_texture(texture);
				}
				if !self.ui_frame_received {
					self.ui_frame_received = true;
					if self.ui_initialized
						&& let Some(window) = &self.window
						&& let Some(render_state) = &self.render_state
					{
						print_graphics_info(event_loop, window, render_state, self.wgpu_executor.context());
					}
				}
			}
			AppEvent::ClipboardRead(action) => match event_loop.clipboard() {
				Ok(Some(id)) => {
					if let Err(e) = self.transfer_reads.start(event_loop, id, TransferTarget::Ingest(action)) {
						tracing::error!("Failed to read from clipboard: {e}");
					}
				}
				Ok(None) => {}
				Err(e) => tracing::error!("Failed to read from clipboard: {e}"),
			},
			AppEvent::ClipboardWrite(content) => {
				if let Err(e) = event_loop.set_clipboard(data_transfer::send(content)) {
					tracing::error!("Failed to write to clipboard: {e}");
				}
			}
			AppEvent::CursorChange(cursor) => {
				if let Some(window) = &mut self.window {
					window.set_cursor(event_loop, cursor);
				}
			}
			AppEvent::DropTargetChange(target) => {
				let Some(drag) = &mut self.incoming_drag else { return };

				if target.is_some() != drag.target.is_some() {
					set_accepts_drag(event_loop, drag.id, target.is_some());
				}
				drag.target = target;
			}
			AppEvent::KeptAreasChange(areas) => self.input_state.set_kept_areas(areas),
			AppEvent::TextCaretChange { area, interrupted } => {
				if let Some(window) = &self.window {
					window.set_text_caret(area, interrupted);
				}
			}
			AppEvent::Exit => {
				tracing::info!("Exiting main event loop");
				if let Some(window) = &mut self.window {
					window.save_placement();
				}
				event_loop.exit();
			}
			AppEvent::UiCrashed if self.ui_initialized => {
				tracing::error!("UI thread crashed, restarting it.");
				self.restart_ui();
			}
			AppEvent::UiCrashed => {
				tracing::error!("UI thread crashed, exiting.");
				self.exit(Some(ExitReason::Shutdown));
			}
			AppEvent::Focus => {
				if let Some(window) = &self.window {
					window.focus();
				}
			}
			AppEvent::OpenFiles(paths) => {
				// Accumulate launch documents until OpenLaunchDocuments message is received
				if let Some(launch_documents) = &mut self.launch_documents {
					launch_documents.extend(paths);
					return;
				}

				if paths.is_empty() {
					return;
				}
				let app_event_scheduler = self.app_event_scheduler.clone();
				let _ = thread::spawn(move || {
					for path in &paths {
						tracing::info!("Opening file: {}", path.display());
					}
					let files = data_transfer::read_files(paths);
					if !files.is_empty() {
						let message = DesktopWrapperMessage::Ingest {
							content: DataTransfer(files),
							action: IngestAction::Open,
						};
						app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
					}
				});
			}
			#[cfg(target_os = "windows")]
			AppEvent::AltCode(character) => self.process_input(&WindowEvent::Ime(winit::event::Ime::Commit(character.to_string()))),
			#[cfg(target_os = "macos")]
			AppEvent::MenuEvent { id } => {
				self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::MenuEvent { id });
			}
		}
	}

	/// A file dialog that belongs to the window, which has to be created on the window's thread. The window given with it has to be kept until the dialog closes.
	fn file_dialog(&self) -> (AsyncFileDialog, Option<Arc<dyn winit::window::Window>>) {
		let Some(window) = &self.window else { return (AsyncFileDialog::new(), None) };
		let (dialog, owner) = window.file_dialog();
		(dialog, Some(owner))
	}

	fn drag_over(&self, position: PhysicalPosition<f64>) {
		let Some(drag) = &self.incoming_drag else { return };
		let input = InputEvent::drag(position, drag.has_files).modifiers(self.input_state.modifiers()).build();
		self.ui.send(UiCommand::Input(input));
	}

	fn end_drag(&mut self) -> Option<IncomingDrag> {
		let drag = self.incoming_drag.take()?;
		self.ui.send(UiCommand::Input(InputEvent::drag_ended().modifiers(self.input_state.modifiers()).build()));
		Some(drag)
	}

	fn moved_enough_to_drag_window(&self, position: PhysicalPosition<f64>) -> bool {
		let threshold = WINDOW_DRAG_THRESHOLD * self.window_scale;
		self.left_press_position
			.is_some_and(|press| (position.x - press.x).abs() > threshold || (position.y - press.y).abs() > threshold)
	}
}

impl ApplicationHandler for App {
	fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
		let window = Window::new(event_loop, self.app_event_scheduler.clone());
		self.frame_pacer.set_redraws_paced(window.paces_redraws());
		self.window = Some(window);

		let mut render_state = RenderState::new(self.window.as_ref().unwrap(), self.wgpu_executor.clone());
		if self.preferences.present_mode.is_some() {
			render_state.set_present_mode(self.preferences.present_mode);
		}
		self.frame_pacer.set_present_mode(render_state.surface_configuration().present_mode);
		self.render_state = Some(render_state);

		if let Some(window) = &self.window.as_ref() {
			window.show();
		}

		self.resize();
	}

	fn proxy_wake_up(&mut self, event_loop: &dyn ActiveEventLoop) {
		while let Ok(event) = self.app_event_receiver.try_recv() {
			self.user_event(event_loop, event);
		}

		if self.ticks_since_wait > 1 {
			self.advance_frame();
		}
	}

	fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
		// A button let go while another window has the mouse, like after Alt+Tab, counts as released once the mouse is back
		if let WindowEvent::PointerMoved {
			position,
			source: PointerSource::Mouse,
			..
		} = &event
			&& self.window_drag_position.is_none()
			&& let Some(held) = self.window.as_ref().and_then(Window::held_mouse_buttons)
		{
			for button in self.input_state.buttons_let_go(held) {
				let released = WindowEvent::PointerButton {
					device_id: None,
					state: ElementState::Released,
					position: *position,
					primary: true,
					button: button.into(),
					is_macos_activation_click: false,
				};
				self.window_event(event_loop, window_id, released);
			}
		}

		// Handle pointer lock release
		let ends_pointer_lock = match &event {
			WindowEvent::PointerButton {
				state: ElementState::Released,
				button,
				..
			} => button.clone().mouse_button() == Some(MouseButton::Left),
			// These cancel what's being dragged
			WindowEvent::PointerButton {
				state: ElementState::Pressed, button, ..
			} => button.clone().mouse_button() == Some(MouseButton::Right),
			WindowEvent::KeyboardInput { event, .. } => event.state.is_pressed() && event.logical_key == Key::Named(NamedKey::Escape),
			WindowEvent::Focused(focused) => !focused,
			_ => false,
		};
		if ends_pointer_lock && let Some(pointer_lock_position) = self.input_state.unlock_pointer() {
			if let Some(window) = &self.window {
				window.end_pointer_lock();
			}
			self.ui.send(UiCommand::Input(
				InputEvent::pointer().position(pointer_lock_position).moved().modifiers(self.input_state.modifiers()).build(),
			));
		}

		// Winit reports the release that ends a window drag at the window's corner, so it's replaced with one that isn't a click there
		if let WindowEvent::PointerButton {
			state: ElementState::Released,
			button,
			..
		} = &event
			&& button.clone().mouse_button() == Some(MouseButton::Left)
			&& let Some(position) = self.window_drag_position.take()
		{
			self.left_press_position = None;
			self.input_state.finish_window_drag(position, button, |input| self.ui.send(UiCommand::Input(input)));
			return;
		}

		// Restoring the window always asks for a redraw, and the clock pauses again if the window is still minimized
		self.frame_clock.set_paused(false);

		self.process_input(&event);

		match event {
			WindowEvent::CloseRequested => {
				self.app_event_scheduler.schedule(AppEvent::Exit);
			}
			WindowEvent::SurfaceResized(_) | WindowEvent::ScaleFactorChanged { .. } => {
				self.resize();
			}
			// Saved ahead of closing too, since the system may shut down or the app may crash first
			WindowEvent::Focused(false) => {
				if let Some(window) = &mut self.window {
					window.save_placement();
				}
			}
			WindowEvent::RedrawRequested => {
				#[cfg(target_os = "macos")]
				self.resize();

				let Some(render_state) = &mut self.render_state else { return };
				if let Some(window) = &self.window {
					if !window.can_render() {
						self.frame_pacer.draw_skipped();
						return;
					}

					match render_state.render(window) {
						Ok(_) => {}
						Err(RenderError::OutdatedUITextureError) => {
							self.ui.send(UiCommand::Refresh);
						}
						Err(RenderError::SurfaceLost) => {
							tracing::warn!("lost surface");
						}
						Err(other) => tracing::error!("Render error: {:?}", other),
					}
					self.frame_pacer.drawn();

					if render_state.interface_presented() && !std::mem::replace(&mut self.interface_shown, true) {
						Installation::launch_succeeded();

						// Now that this copy is known to work
						#[cfg(target_os = "linux")]
						crate::desktop_entry::register();
					}
				}
			}
			WindowEvent::DragEntered { id, position } => {
				let data_transfer = event_loop.data_transfer(id);
				let has_type = |hint: TypeHint| data_transfer.as_ref().is_ok_and(|data_transfer| data_transfer.has_type(&hint));
				let has_files = has_type(TypeHint::UriList) || has_type(TypeHint::Image { extension_hint: None });
				let accepts = has_files || has_type(TypeHint::Plaintext);

				set_accepts_drag(event_loop, id, accepts);
				self.incoming_drag = accepts.then_some(IncomingDrag {
					id,
					has_files,
					target: Some(TransferTarget::Ingest(IngestAction::Import)),
				});

				if let Some(position) = position {
					self.drag_over(position);
				}
			}
			WindowEvent::DragPosition { position, .. } => self.drag_over(position),
			WindowEvent::DragLeft { .. } => {
				self.end_drag();
			}
			WindowEvent::DragDropped { id, .. } => {
				if let Some(target) = self.end_drag().and_then(|drag| drag.target)
					&& let Err(e) = self.transfer_reads.start(event_loop, id, target)
				{
					tracing::error!("Failed to fetch dropped data: {e}");
				}
			}
			WindowEvent::DataTransferReceived { serial, ref value, .. } => {
				if let Some((content, target)) = self.transfer_reads.receive(serial, value.as_ref())
					&& let Some(message) = target.receive(content)
				{
					self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
				}
			}

			// Dragging the window swallows the button's release, so a click has to be told apart from a drag for double-clicks to work
			WindowEvent::PointerMoved { position, .. } | WindowEvent::PointerLeft { position: Some(position), .. } | WindowEvent::PointerEntered { position, .. }
				if !self.input_state.pointer_locked() && self.window_pending_drag && self.moved_enough_to_drag_window(position) =>
			{
				self.window_pending_drag = false;
				self.window_drag_position = Some(position);
				if let Some(window) = &self.window {
					window.start_drag();
				}
			}

			WindowEvent::PointerButton { button, state, position, .. } if button.clone().mouse_button() == Some(MouseButton::Left) => {
				self.left_press_position = state.is_pressed().then_some(position);
				self.window_drag_position = None;
				self.window_pending_drag = false;
			}

			_ => {}
		}
	}

	fn device_event(&mut self, _event_loop: &dyn ActiveEventLoop, _device_id: Option<winit::event::DeviceId>, event: winit::event::DeviceEvent) {
		if self.input_state.pointer_locked()
			&& let winit::event::DeviceEvent::PointerMotion { delta: (x, y) } = event
		{
			let message = DesktopWrapperMessage::PointerLockMove { x, y };
			self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
		}
	}

	fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
		self.ticks_since_wait = 0;
		self.advance_frame();
		event_loop.set_control_flow(self.frame_pacer.deadline().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
	}
}

/// What another application is dragging over the window.
struct IncomingDrag {
	id: DataTransferId,
	has_files: bool,
	/// Where it would be dropped, which stays an import if the UI doesn't report it, or none where the UI refuses it.
	target: Option<TransferTarget>,
}

fn set_accepts_drag(event_loop: &dyn ActiveEventLoop, id: DataTransferId, accepts: bool) {
	let actions: &[DndAction] = if accepts { &[DndAction::Copy] } else { &[] };
	if let Err(e) = event_loop.set_valid_dnd_actions(id, actions) {
		tracing::error!("Failed to set valid drag and drop actions: {e}");
	}
}

enum RuntimeCommand {
	Update,
	Run,
	Exit,
}

pub(crate) enum ExitReason {
	Shutdown,
	Restart { update_in_home_folder: bool },
}

fn print_graphics_info(event_loop: &dyn ActiveEventLoop, window: &Window, render_state: &RenderState, context: &WgpuContext) {
	let adapter = context.adapter.get_info();
	let mut lines = vec![
		"graphics:".to_string(),
		format!("  adapter: {}", adapter.name),
		format!("    backend: {:?}", adapter.backend),
		format!("    type: {:?}", adapter.device_type),
	];
	let driver = [adapter.driver, adapter.driver_info].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>();
	if !driver.is_empty() {
		lines.push(format!("    driver: {}", driver.join(", ")));
	}
	if adapter.vendor != 0 && adapter.device != 0 {
		lines.push(format!("    pci: {:04x}:{:04x}", adapter.vendor, adapter.device));
	}
	if context.device.features().contains(WgpuFeatures::VULKAN_EXTERNAL_MEMORY_DMA_BUF) {
		lines.push("    features: DMA-BUF import".to_string());
	}

	let configuration = render_state.surface_configuration();
	let offered_present_modes = render_state.surface_capabilities().present_modes.iter().map(|mode| format!("{mode:?}")).collect::<Vec<_>>();
	lines.extend([
		format!("  surface: {}x{}", configuration.width, configuration.height),
		format!("    format: {:?}", configuration.format),
		format!("    present mode: {:?}", configuration.present_mode),
		format!("    offered present modes: {}", offered_present_modes.join(", ")),
		format!("    frame latency: {}", configuration.desired_maximum_frame_latency),
		"  monitors:".to_string(),
	]);

	let window_monitor = window.current_monitor();
	for monitor in event_loop.available_monitors() {
		let mut details = Vec::new();
		if let Some(mode) = monitor.current_video_mode() {
			details.push(format!("{}x{}", mode.size().width, mode.size().height));
			if let Some(refresh_rate) = mode.refresh_rate_millihertz() {
				details.push(format!("{:.1} Hz", refresh_rate.get() as f64 / 1000.));
			}
		}
		details.push(format!("scale {}", (monitor.scale_factor() * 100.).round() / 100.));
		let marker = if window_monitor.as_ref() == Some(&monitor) { " (window)" } else { "" };
		let name = monitor.name().unwrap_or("unknown".into());
		lines.push(format!("    {name}: {}{marker}", details.join(", ")));
	}

	println!("{}", lines.join("\n"));
}

/// Makes a new folder with this name, numbered if the name is taken so nothing gets overwritten.
fn create_new_folder(parent: &Path, name: &str) -> std::io::Result<PathBuf> {
	let mut folder = parent.join(name);
	let mut copy_number = 1;
	while let Err(error) = fs::create_dir(&folder) {
		if error.kind() != std::io::ErrorKind::AlreadyExists {
			return Err(error);
		}
		folder = parent.join(format!("{name} ({copy_number})"));
		copy_number += 1;
	}
	Ok(folder)
}
