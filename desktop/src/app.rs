use rand::RngExt;
use rfd::AsyncFileDialog;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::data_transfer::TypeHint;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, StartCause, WindowEvent};
use winit::event_loop::run_on_demand::EventLoopExtRunOnDemand;
use winit::event_loop::{ActiveEventLoop, ControlFlow, DndAction, EventLoop};
use winit::window::WindowId;

use crate::data_transfer::{self, TransferReads};
use crate::dirs;
use crate::event::{AppEvent, AppEventScheduler};
use crate::input::InputState;
use crate::persist;
use crate::preferences::{self, Acceleration};
use crate::render::{FrameSlotWaiter, RenderError, RenderState};
use crate::spawner::TokioSpawner;
use crate::ui::{InputEvent, Ui, UiBackend, UiCommand};
use crate::window::Window;
use crate::wrapper::messages::{DataTransfer, DesktopFrontendMessage, DesktopWrapperMessage, FrontendMessage, IngestAction, InputMessage};
use crate::wrapper::{DesktopWrapper, FolderStore, MmapResourceStorage, WgpuContext, WgpuExecutor};

pub(crate) struct App {
	render_state: Option<RenderState>,
	wgpu_executor: WgpuExecutor,
	window: Option<Window>,
	window_scale: f64,
	window_size: PhysicalSize<u32>,
	window_maximized: bool,
	window_fullscreen: bool,
	window_pending_drag: bool,
	transfer_reads: TransferReads,
	input_state: InputState,
	app_event_receiver: Receiver<AppEvent>,
	app_event_scheduler: AppEventScheduler,
	desktop_wrapper: DesktopWrapper,
	runtime_command_sender: Sender<RuntimeCommand>,
	ui: Ui,
	ui_initialized: Option<Instant>,
	ui_frame_received: bool,
	ui_startup_buffer: Vec<Vec<FrontendMessage>>,
	preferences: preferences::DesktopPreferences,
	launch_documents: Option<Vec<PathBuf>>,
	exiting: bool,
	exit_reason: ExitReason,
	slot_pacing: Option<SlotPacing>,
	/// Set while dispatching an editor message when it sends messages to the UI or queues a node runtime request.
	dispatch_sent_ui: bool,
	dispatch_queued_runtime: bool,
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
				let mut update = false;
				let mut frame_in_flight = false;
				// The frame slot whose permit started the next run
				let mut answering_slot = None;
				loop {
					if update {
						node_runtime.update();
					}
					let texture = async_runtime.block_on(node_runtime.run());
					frame_in_flight |= texture.is_some();
					rendering_app_event_scheduler.schedule(AppEvent::ViewportTexture(texture, answering_slot.take()));

					update = false;
					let mut run = false;
					while !run {
						let first = start_render_receiver.recv_timeout(Duration::from_millis(100)).unwrap_or(RuntimeCommand::Update);
						for command in std::iter::once(first).chain(start_render_receiver.try_iter()) {
							match command {
								RuntimeCommand::Update => {
									frame_in_flight = false;
									update = true;
									run = true;
								}
								RuntimeCommand::Slot(slot) => {
									frame_in_flight = false;
									update = true;
									run = true;
									answering_slot = Some(slot);
								}
								RuntimeCommand::RequestQueued if !frame_in_flight => {
									update = true;
									run = true;
								}
								RuntimeCommand::RequestQueued => {}
								RuntimeCommand::Run => run = true,
								RuntimeCommand::Exit => return,
							}
						}
					}
				}
			});

		if let Err(e) = node_runtime_thread {
			tracing::error!("Failed to spawn node runtime thread: {e}");
		}

		Self {
			render_state: None,
			wgpu_executor,
			window: None,
			window_scale: 1.,
			window_size: PhysicalSize { width: 0, height: 0 },
			window_maximized: false,
			window_fullscreen: false,
			window_pending_drag: false,
			transfer_reads: TransferReads::default(),
			input_state: InputState::new(),
			app_event_receiver,
			app_event_scheduler,
			desktop_wrapper,
			ui,
			ui_frame_received: false,
			runtime_command_sender,
			ui_initialized: None,
			ui_startup_buffer: Vec::new(),
			preferences,
			launch_documents: Some(launch_documents),
			exiting: false,
			exit_reason: ExitReason::Shutdown,
			slot_pacing: None,
			dispatch_sent_ui: false,
			dispatch_queued_runtime: false,
		}
	}

	pub(crate) fn run(mut self, mut event_loop: EventLoop) -> ExitReason {
		event_loop.run_app_on_demand(&mut self).unwrap();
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
		if let Err(error) = self.ui.restart(&self.preferences) {
			tracing::error!("Failed to restart the UI: {error}");
			self.exit(Some(ExitReason::Shutdown));
			return;
		}
		self.ui_initialized = None;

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

	fn handle_desktop_frontend_message(&mut self, message: DesktopFrontendMessage, responses: &mut Vec<DesktopWrapperMessage>) {
		match message {
			DesktopFrontendMessage::ToUi(messages) => {
				self.dispatch_sent_ui = true;
				self.send_or_queue_ui_message(messages);
			}
			DesktopFrontendMessage::OpenFileDialog { title, options, action } => {
				let app_event_scheduler = self.app_event_scheduler.clone();
				let _ = thread::spawn(move || {
					let mut dialog = AsyncFileDialog::new().set_title(title);
					for filter in options.filters {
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
				let _ = thread::spawn(move || {
					let mut dialog = AsyncFileDialog::new().set_title(title).set_file_name(default_filename);
					if let Some(folder) = default_folder {
						dialog = dialog.set_directory(folder);
					}
					for filter in filters {
						dialog = dialog.add_filter(filter.name, &filter.extensions);
					}

					let show_dialog = async move { dialog.save_file().await.map(|f| f.path().to_path_buf()) };

					if let Some(path) = futures::executor::block_on(show_dialog) {
						let message = DesktopWrapperMessage::SaveFileDialogResult { path, context };
						app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
					}
				});
			}
			DesktopFrontendMessage::WriteFile { path, content } => {
				if let Err(e) = fs::write(&path, content) {
					tracing::error!("Failed to write file {}: {}", path.display(), e);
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

				if let Some(render_state) = &mut self.render_state
					&& let Some(window) = &self.window
				{
					let window_size = window.surface_size();

					let viewport_offset_x = x / window_size.width as f64;
					let viewport_offset_y = y / window_size.height as f64;
					render_state.set_viewport_offset([viewport_offset_x as f32, viewport_offset_y as f32]);

					let viewport_scale_x = if width != 0. { window_size.width as f64 / width } else { 1. };
					let viewport_scale_y = if height != 0. { window_size.height as f64 / height } else { 1. };
					render_state.set_viewport_scale([viewport_scale_x as f32, viewport_scale_y as f32]);
				}
			}
			DesktopFrontendMessage::WindowUpdateDirectInput { enabled } => {
				self.input_state.set_direct_input(enabled);
			}
			DesktopFrontendMessage::WakeNodeRuntime => {
				self.dispatch_queued_runtime = true;
				let _ = self.runtime_command_sender.send(RuntimeCommand::RequestQueued);
			}
			DesktopFrontendMessage::PersistenceWriteState { state } => {
				persist::write_state(state);
			}
			DesktopFrontendMessage::PersistenceReadState => {
				responses.push(DesktopWrapperMessage::LoadPersistedState { state: persist::read_state() });
			}
			DesktopFrontendMessage::PersistenceUpdatePreferences { preferences } => {
				let old_preferences = self.preferences.clone();
				self.preferences = preferences::DesktopPreferences::from(&preferences);

				preferences::write(preferences);

				if old_preferences.present_mode != self.preferences.present_mode
					&& let Some(render_state) = &mut self.render_state
				{
					render_state.set_present_mode(self.preferences.present_mode);
					self.refresh_frame_latency_waitable();
				}

				if old_preferences.ui_scale != self.preferences.ui_scale {
					self.resize();
				}

				if old_preferences.acceleration != self.preferences.acceleration {
					tracing::info!("UI acceleration preference changed, restarting UI");
					self.restart_ui();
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
			DesktopFrontendMessage::ClipboardRead => {
				self.app_event_scheduler.schedule(AppEvent::ClipboardRead);
			}
			DesktopFrontendMessage::ClipboardWrite(content) => {
				self.app_event_scheduler.schedule(AppEvent::ClipboardWrite(content));
			}
			DesktopFrontendMessage::PointerLock => {
				self.input_state.lock_pointer();
				if let Some(window) = &self.window {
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
				if let Some(window) = &self.window {
					window.toggle_maximize();
				}
			}
			DesktopFrontendMessage::WindowFullscreen => {
				if let Some(window) = &mut self.window {
					window.toggle_fullscreen();
				}
			}
			DesktopFrontendMessage::WindowDrag => {
				self.window_pending_drag = true;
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
				self.exit(Some(ExitReason::Restart));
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

	/// Sends input straight to the editor. With an idle open frame slot, the present then waits for the frames this input causes so they show together.
	fn dispatch_input(&mut self, message: InputMessage) {
		self.dispatch_sent_ui = false;
		self.dispatch_queued_runtime = false;
		self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::Input(message));

		// An idle open slot means this input starts a frame, so release the editor's held back updates right away
		let starts_frame = self.slot_pacing.as_ref().is_some_and(|pacing| pacing.slot_open && pacing.gather.is_none());
		if starts_frame {
			self.dispatch_animation_frame();
		}

		let (sent_ui, queued_runtime) = (self.dispatch_sent_ui, self.dispatch_queued_runtime);
		if let Some(pacing) = &mut self.slot_pacing
			&& starts_frame
			&& (sent_ui || queued_runtime)
		{
			pacing.gather = Some(Gather {
				deadline: Instant::now() + GATHER_BUDGET,
				viewport: if queued_runtime { Awaiting::AnyFrame } else { Awaiting::Nothing },
				ui: if sent_ui { Awaiting::AnyFrame } else { Awaiting::Nothing },
			});
		}
	}

	/// Gives the node runtime and the UI a permit to render the newest state for the frame slot that just opened, then waits for both before presenting.
	fn open_frame_slot(&mut self) {
		let Some(pacing) = &mut self.slot_pacing else { return };
		pacing.slot_open = true;
		pacing.slot += 1;
		let slot = pacing.slot;
		pacing.gather = Some(Gather {
			deadline: Instant::now() + GATHER_BUDGET,
			viewport: Awaiting::Slot(slot),
			ui: Awaiting::Slot(slot),
		});

		// The editor's frame starts with the slot, so the overlays and rulers it held back render in this present
		self.dispatch_animation_frame();
		let _ = self.runtime_command_sender.send(RuntimeCommand::Slot(slot));
		self.ui.send(UiCommand::Presented(slot));
	}

	fn dispatch_animation_frame(&mut self) {
		if let Some(pacing) = &mut self.slot_pacing {
			pacing.last_animation_frame = Instant::now();
		}
		let timestamp = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as u64;
		self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::AnimationFrame { timestamp });
	}

	/// Presents once a frame slot is open and the frames being gathered have arrived or their deadline has passed.
	fn present_when_ready(&mut self) {
		let Some(pacing) = &mut self.slot_pacing else { return };
		if !pacing.slot_open {
			// A slot always opens within a few frames of a present, so a long wait means the waiter missed it
			if pacing.last_present.elapsed() < Duration::from_millis(100) {
				return;
			}
			tracing::warn!("No frame slot opened since the last present, presenting anyway");
			pacing.slot_open = true;
		}
		if let Some(gather) = &pacing.gather
			&& (gather.viewport != Awaiting::Nothing || gather.ui != Awaiting::Nothing)
			&& Instant::now() < gather.deadline
		{
			return;
		}
		pacing.gather = None;

		let (Some(render_state), Some(window)) = (&mut self.render_state, &self.window) else { return };
		if !window.can_render() {
			return;
		}
		let presented = match render_state.render(window, |_| {}) {
			Ok(presented) => presented,
			Err(RenderError::OutdatedUITextureError) => {
				self.ui.send(UiCommand::Refresh);
				true
			}
			Err(RenderError::SurfaceLost) => {
				tracing::warn!("lost surface");
				false
			}
			Err(other) => {
				tracing::error!("Render error: {:?}", other);
				false
			}
		};
		if presented && let Some(pacing) = &mut self.slot_pacing {
			pacing.slot_open = false;
			pacing.last_present = Instant::now();
			pacing.waiter.arm();
		}
		self.refresh_frame_latency_waitable();
	}

	fn check_ui_acceleration(&mut self) {
		if !self.ui_frame_received
			&& self.preferences.acceleration != Acceleration::Disabled
			&& let Some(initialized) = self.ui_initialized
			&& initialized.elapsed() > Duration::from_secs(3)
		{
			tracing::error!("UI acceleration not working, disabling it.");
			let mut preferences = preferences::read();
			preferences.disable_ui_acceleration = true;
			self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::LoadPreferences { preferences });
		}
	}

	/// Points the frame slot waiter at the current swapchain after the surface is configured again.
	fn refresh_frame_latency_waitable(&mut self) {
		let (Some(pacing), Some(render_state)) = (&mut self.slot_pacing, &self.render_state) else {
			return;
		};
		let configurations = render_state.configurations();
		if configurations == pacing.waitable_configuration {
			return;
		}
		pacing.waitable_configuration = configurations;
		if let Some(waitable) = render_state.frame_latency_waitable() {
			pacing.waiter.set_waitable(waitable);
		}
	}

	fn send_or_queue_ui_message(&mut self, message: Vec<FrontendMessage>) {
		if self.ui_initialized.is_some() {
			self.ui.send(UiCommand::Message(message));
		} else {
			self.ui_startup_buffer.push(message);
		}
	}

	fn user_event(&mut self, event_loop: &dyn ActiveEventLoop, event: AppEvent) {
		match event {
			AppEvent::UiInitialized => {
				self.ui_initialized = Some(Instant::now());
				self.ui_frame_received = false;
				if self.slot_pacing.is_some() {
					self.ui.send(UiCommand::HostDrivesAnimationFrames);
				}
				for message in self.ui_startup_buffer.drain(..) {
					self.ui.send(UiCommand::Message(message));
				}
			}
			AppEvent::DesktopWrapperMessage(message) => self.dispatch_desktop_wrapper_message(message),
			AppEvent::ViewportTexture(texture, answered_slot) => {
				if let Some(texture) = texture
					&& let Some(render_state) = self.render_state.as_mut()
					&& let Some(window) = self.window.as_ref()
				{
					render_state.bind_viewport_texture(texture);
					if self.slot_pacing.is_none() {
						window.request_redraw();
					}
				}
				if let Some(gather) = self.slot_pacing.as_mut().and_then(|pacing| pacing.gather.as_mut()) {
					gather.viewport.answered_by(answered_slot);
				}
				self.present_when_ready();
			}
			AppEvent::UiUpdate(texture, answered_slot) => {
				if let Some(render_state) = self.render_state.as_mut() {
					render_state.bind_ui_texture(texture);
				}
				if self.slot_pacing.is_none()
					&& let Some(window) = &self.window
				{
					window.request_redraw();
				}
				if !self.ui_frame_received {
					self.ui_frame_received = true;
				}
				if let Some(gather) = self.slot_pacing.as_mut().and_then(|pacing| pacing.gather.as_mut()) {
					gather.ui.answered_by(answered_slot);
				}
				self.present_when_ready();
			}
			AppEvent::UiIdle(answered_slot) => {
				if let Some(gather) = self.slot_pacing.as_mut().and_then(|pacing| pacing.gather.as_mut()) {
					gather.ui.answered_by(answered_slot);
				}
				self.present_when_ready();
			}
			AppEvent::FrameSlot => self.open_frame_slot(),
			AppEvent::ClipboardRead => {
				let read = event_loop
					.clipboard()
					.and_then(|id| id.map_or(Ok(()), |id| self.transfer_reads.start(event_loop, id, IngestAction::Paste)));
				if let Err(e) = read {
					tracing::error!("Failed to read from clipboard: {e}");
				}
			}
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
			AppEvent::Exit => {
				tracing::info!("Exiting main event loop");
				event_loop.exit();
			}
			AppEvent::UiCrashed if self.ui_initialized.is_some() => {
				tracing::error!("UI process crashed, restarting it.");
				self.restart_ui();
			}
			AppEvent::UiCrashed => {
				tracing::error!("UI process crashed, exiting.");
				self.exit(Some(ExitReason::Shutdown));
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
			#[cfg(target_os = "macos")]
			AppEvent::MenuEvent { id } => {
				self.dispatch_desktop_wrapper_message(DesktopWrapperMessage::MenuEvent { id });
			}
		}
	}
}
impl ApplicationHandler for App {
	fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
		let window = Window::new(event_loop, self.app_event_scheduler.clone());
		self.window = Some(window);

		let mut render_state = RenderState::new(self.window.as_ref().unwrap(), self.wgpu_executor.clone());
		if self.preferences.present_mode.is_some() {
			render_state.set_present_mode(self.preferences.present_mode);
		}

		if crate::render::slot_pacing_enabled()
			&& let Some(waitable) = render_state.frame_latency_waitable()
			&& let Some(waiter) = FrameSlotWaiter::spawn(self.app_event_scheduler.clone())
		{
			waiter.set_waitable(waitable);
			waiter.arm();
			self.slot_pacing = Some(SlotPacing {
				waiter,
				waitable_configuration: render_state.configurations(),
				slot_open: false,
				slot: 0,
				gather: None,
				last_present: Instant::now(),
				last_animation_frame: Instant::now(),
			});
		}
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
	}

	fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
		// Handle pointer lock release
		if let WindowEvent::PointerButton {
			state: ElementState::Released,
			button,
			..
		} = &event
			&& button.clone().mouse_button() == Some(MouseButton::Left)
			&& let Some(pointer_lock_position) = self.input_state.unlock_pointer()
		{
			if let Some(window) = &self.window {
				window.end_pointer_lock();
			}
			self.ui.send(UiCommand::Input(
				InputEvent::pointer().position(pointer_lock_position).moved().modifiers(self.input_state.modifiers()).build(),
			));
		}

		let mut editor_inputs = Vec::new();
		self.input_state.process(&event, |message| editor_inputs.push(message), |input| self.ui.send(UiCommand::Input(input)));
		for message in editor_inputs {
			if self.slot_pacing.is_some() {
				self.dispatch_input(message);
			} else {
				self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::Input(message)));
			}
		}

		match event {
			WindowEvent::CloseRequested => {
				self.app_event_scheduler.schedule(AppEvent::Exit);
			}
			WindowEvent::SurfaceResized(_) | WindowEvent::ScaleFactorChanged { .. } => {
				self.resize();
			}
			WindowEvent::RedrawRequested if self.slot_pacing.is_some() => {
				#[cfg(target_os = "macos")]
				self.resize();

				self.present_when_ready();
				self.check_ui_acceleration();
			}
			WindowEvent::RedrawRequested => {
				#[cfg(target_os = "macos")]
				self.resize();

				let Some(render_state) = &mut self.render_state else { return };
				if let Some(window) = &self.window {
					if !window.can_render() {
						return;
					}

					// Frames that arrive while waiting for the swapchain are bound before compositing, and other events wait until after the present
					let mut deferred_events = Vec::new();
					let mut ui_frame_arrived = false;
					let app_event_receiver = &self.app_event_receiver;
					let result = render_state.render(window, |render_state| {
						while let Ok(event) = app_event_receiver.try_recv() {
							match event {
								AppEvent::UiUpdate(texture, _) => {
									render_state.bind_ui_texture(texture);
									ui_frame_arrived = true;
								}
								AppEvent::ViewportTexture(Some(texture), _) => render_state.bind_viewport_texture(texture),
								AppEvent::ViewportTexture(None, _) => {}
								other => deferred_events.push(other),
							}
						}
					});

					match result {
						Ok(_) => self.ui.send(UiCommand::Presented(0)),
						Err(RenderError::OutdatedUITextureError) => {
							self.ui.send(UiCommand::Refresh);
						}
						Err(RenderError::SurfaceLost) => {
							tracing::warn!("lost surface");
						}
						Err(other) => tracing::error!("Render error: {:?}", other),
					}
					let _ = self.runtime_command_sender.send(RuntimeCommand::Update);

					self.ui_frame_received |= ui_frame_arrived;
					for event in deferred_events {
						self.user_event(event_loop, event);
					}
				}

				self.check_ui_acceleration();
			}
			WindowEvent::DragEntered { id, .. } => {
				let accepts = event_loop.data_transfer(id).is_ok_and(|data_transfer| {
					data_transfer.has_type(&TypeHint::UriList) || data_transfer.has_type(&TypeHint::Image { extension_hint: None }) || data_transfer.has_type(&TypeHint::Plaintext)
				});
				let actions: &[DndAction] = if accepts { &[DndAction::Copy] } else { &[] };
				if let Err(e) = event_loop.set_valid_dnd_actions(id, actions) {
					tracing::error!("Failed to set valid drag and drop actions: {e}");
				}
			}
			WindowEvent::DragDropped { id, .. } => {
				if let Err(e) = self.transfer_reads.start(event_loop, id, IngestAction::Import) {
					tracing::error!("Failed to fetch dropped data: {e}");
				}
			}
			WindowEvent::DataTransferReceived { serial, ref value, .. } => {
				if let Some((content, action)) = self.transfer_reads.receive(serial, value.as_ref()) {
					let message = DesktopWrapperMessage::Ingest { content, action };
					self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
				}
			}

			WindowEvent::PointerMoved { .. } | WindowEvent::PointerLeft { position: Some(_), .. } | WindowEvent::PointerEntered { .. }
				if !self.input_state.pointer_locked() && self.window_pending_drag =>
			{
				self.window_pending_drag = false;
				if let Some(window) = &self.window {
					window.start_drag();
				}
			}

			WindowEvent::PointerButton {
				button,
				state: ElementState::Released,
				..
			} if button.clone().mouse_button() == Some(MouseButton::Left) => {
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

	fn new_events(&mut self, _event_loop: &dyn ActiveEventLoop, cause: winit::event::StartCause) {
		if let StartCause::ResumeTimeReached { .. } = cause
			&& let Some(window) = &self.window
		{
			window.request_redraw();
		}

		// Frame slots only open after presents, so keep animations ticking while nothing is being presented
		if self.slot_pacing.as_ref().is_some_and(|pacing| pacing.last_animation_frame.elapsed() > Duration::from_millis(20)) {
			self.dispatch_animation_frame();
		}
	}

	fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
		let tick = Instant::now() + Duration::from_millis(10);
		let gather_deadline = self.slot_pacing.as_ref().and_then(|pacing| pacing.gather.as_ref()).map(|gather| gather.deadline);
		event_loop.set_control_flow(ControlFlow::WaitUntil(gather_deadline.map_or(tick, |deadline| deadline.min(tick))));
	}
}

enum RuntimeCommand {
	Update,
	/// Allows rendering the next frame, answering this frame slot.
	Slot(u64),
	RequestQueued,
	Run,
	Exit,
}

/// Presents once per frame slot of the swapchain, with the newest frames the node runtime and UI can produce for it.
/// When a slot opens, both get a permit to render the latest state, and the present waits for both answers or a deadline.
struct SlotPacing {
	waiter: FrameSlotWaiter,
	/// The render state configuration whose frame latency waitable the waiter watches.
	waitable_configuration: u64,
	/// The swapchain can take a frame without blocking.
	slot_open: bool,
	slot: u64,
	gather: Option<Gather>,
	last_present: Instant,
	last_animation_frame: Instant,
}

/// How long a present waits for the frames it gathers, leaving the rest of a 60 Hz frame for compositing and presenting before the next vblank.
const GATHER_BUDGET: Duration = Duration::from_millis(10);

/// Frames a present is waiting for.
struct Gather {
	deadline: Instant,
	viewport: Awaiting,
	ui: Awaiting,
}

#[derive(PartialEq)]
enum Awaiting {
	Nothing,
	/// The answer to this frame slot's permit.
	Slot(u64),
	/// The next frame of any kind.
	AnyFrame,
}

impl Awaiting {
	fn answered_by(&mut self, answered_slot: Option<u64>) {
		let answered = match self {
			Awaiting::Nothing => false,
			Awaiting::Slot(slot) => answered_slot == Some(*slot),
			Awaiting::AnyFrame => true,
		};
		if answered {
			*self = Awaiting::Nothing;
		}
	}
}

pub(crate) enum ExitReason {
	Shutdown,
	Restart,
}
