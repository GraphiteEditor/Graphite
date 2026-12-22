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
use crate::render::{RenderError, RenderState};
use crate::spawner::TokioSpawner;
use crate::ui::{InputEvent, Ui, UiBackend, UiCommand};
use crate::window::Window;
use crate::wrapper::messages::{DataTransfer, DesktopFrontendMessage, DesktopWrapperMessage, FrontendMessage, IngestAction};
use crate::wrapper::{DesktopWrapper, FolderStore, MmapResourceStorage, WgpuContext, WgpuExecutor, WgpuFeatures};

pub(crate) struct App {
	render_state: Option<RenderState>,
	wgpu_executor: WgpuExecutor,
	window: Option<Window>,
	window_scale: f64,
	window_size: PhysicalSize<u32>,
	window_maximized: bool,
	window_fullscreen: bool,
	window_pending_drag: bool,
	pointer_warp_unlock_frame: Option<u64>,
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
				loop {
					if update {
						node_runtime.update();
					}
					let texture = async_runtime.block_on(node_runtime.run());
					frame_in_flight |= texture.is_some();
					rendering_app_event_scheduler.schedule(AppEvent::ViewportTexture(texture));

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
			pointer_warp_unlock_frame: None,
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
			DesktopFrontendMessage::ToUi(messages) => self.send_or_queue_ui_message(messages),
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
				if !enabled {
					self.release_pointer_warp();
				}
			}
			DesktopFrontendMessage::WakeNodeRuntime => {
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
			DesktopFrontendMessage::PointerWrap { enabled } => {
				self.release_pointer_warp();
				self.input_state.pointer_wrap.reset(enabled);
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
				for message in self.ui_startup_buffer.drain(..) {
					self.ui.send(UiCommand::Message(message));
				}
			}
			AppEvent::DesktopWrapperMessage(message) => self.dispatch_desktop_wrapper_message(message),
			AppEvent::ViewportTexture(texture) => {
				if let Some(texture) = texture
					&& let Some(render_state) = self.render_state.as_mut()
					&& let Some(window) = self.window.as_ref()
				{
					render_state.bind_viewport_texture(texture);
					window.request_redraw();
				}
			}
			AppEvent::UiUpdate(texture) => {
				if let Some(render_state) = self.render_state.as_mut() {
					render_state.bind_ui_texture(texture);
				}
				if let Some(window) = &self.window {
					window.request_redraw();
				}
				if !self.ui_frame_received {
					self.ui_frame_received = true;
					if self.ui_initialized.is_some()
						&& let Some(window) = &self.window
						&& let Some(render_state) = &self.render_state
					{
						print_graphics_info(event_loop, window, render_state, self.wgpu_executor.context());
					}
				}
			}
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

	fn warp_pointer(&mut self, target: winit::dpi::PhysicalPosition<f64>) {
		use crate::window::PointerWarp;

		let (Some(window), Some(render)) = (&self.window, &self.render_state) else { return };
		match window.warp_pointer(target) {
			Ok(PointerWarp::Moved) => {}
			Ok(PointerWarp::Locked) => {
				// Wayland commits the hint on present. Allow another frame for off-thread presentation.
				self.pointer_warp_unlock_frame = Some(render.presented_frames() + 2);
				window.request_redraw();
			}
			Err(e) => {
				tracing::warn!("Failed to wrap the pointer: {e}");
				self.input_state.pointer_wrap.stop();
			}
		}
	}

	fn release_pointer_warp(&mut self) {
		if self.pointer_warp_unlock_frame.take().is_some()
			&& let Some(window) = &self.window
		{
			window.end_pointer_warp();
			self.input_state.pointer_wrap.settle();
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
		} = &event && button.clone().mouse_button() == Some(MouseButton::Left)
			&& let Some(pointer_lock_position) = self.input_state.unlock_pointer()
		{
			if let Some(window) = &self.window {
				window.end_pointer_lock();
			}
			self.ui.send(UiCommand::Input(
				InputEvent::pointer().position(pointer_lock_position).moved().modifiers(self.input_state.modifiers()).build(),
			));
		}

		if let Some(target) = self.input_state.process(
			&event,
			|message| self.app_event_scheduler.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::Input(message))),
			|input| self.ui.send(UiCommand::Input(input)),
		) {
			self.warp_pointer(target);
		}

		match event {
			WindowEvent::Focused(false) | WindowEvent::Occluded(true) => self.release_pointer_warp(),
			WindowEvent::CloseRequested => {
				self.app_event_scheduler.schedule(AppEvent::Exit);
			}
			WindowEvent::SurfaceResized(_) | WindowEvent::ScaleFactorChanged { .. } => {
				self.resize();
			}
			WindowEvent::RedrawRequested => {
				#[cfg(target_os = "macos")]
				self.resize();

				let Some(render_state) = &mut self.render_state else { return };
				if let Some(window) = &self.window {
					if !window.can_render() {
						self.release_pointer_warp();
						return;
					}

					match render_state.render(window, self.pointer_warp_unlock_frame.is_some()) {
						Ok(_) => {}
						Err(RenderError::OutdatedUITextureError) => {
							self.ui.send(UiCommand::Refresh);
						}
						Err(RenderError::SurfaceLost) => {
							tracing::warn!("lost surface");
						}
						Err(other) => tracing::error!("Render error: {:?}", other),
					}
					let _ = self.runtime_command_sender.send(RuntimeCommand::Update);

					if let Some(unlock_frame) = self.pointer_warp_unlock_frame {
						if render_state.presented_frames() >= unlock_frame {
							self.release_pointer_warp();
						} else {
							window.request_redraw();
						}
					}
				}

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
	}

	fn about_to_wait(&mut self, event_loop: &dyn ActiveEventLoop) {
		event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(10)));
	}
}

enum RuntimeCommand {
	Update,
	RequestQueued,
	Run,
	Exit,
}

pub(crate) enum ExitReason {
	Shutdown,
	Restart,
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
