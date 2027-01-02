use crate::app::App;
use crate::cli::Cli;
use crate::consts::{APP_LOCK_FILE_NAME, APP_UPDATE_HISTORY_FILE_NAME};
use crate::data_transfer::TransferTarget;
use crate::event::{AppEvent, CreateAppEventSchedulerEventLoopExt};
use clap::Parser;
use graphite_desktop_update::{Commit, Install, Installation, Updater};
use std::io::Write;
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;
use ui::{Ui, UiEvent};
use winit::event_loop::EventLoop;
use wrapper::messages::{DesktopWrapperMessage, UpdateInstall};

pub(crate) use graphite_desktop_wrapper as wrapper;

mod app;
mod cli;
mod crash_log;
mod data_transfer;
#[cfg(target_os = "linux")]
mod desktop_entry;
mod dirs;
mod event;
mod frame_clock;
mod gpu_context;
mod input;
mod persist;
mod preferences;
mod render;
mod socket;
mod spawner;
mod ui;
mod window;

pub(crate) mod consts;

pub fn start() -> ExitCode {
	start_registering(|| {})
}

/// Also registers the app's file types, once it's clear that it isn't only being asked for something like its version.
pub fn start_registering(register_file_types: impl FnOnce()) -> ExitCode {
	tracing_subscriber::fmt().with_env_filter(EnvFilter::from_default_env()).init();

	let cli = Cli::parse();

	register_file_types();
	#[cfg(target_os = "windows")]
	if cli.register_file_types {
		return ExitCode::SUCCESS;
	}

	// Reading the preferences already generates an ID, so this can't wait for the editor to be created
	wrapper::set_uuid_seed(rand::random());

	let Ok(lock_file) = std::fs::OpenOptions::new()
		.read(true)
		.write(true)
		.create(true)
		.truncate(true)
		.open(dirs::app_data_dir().join(APP_LOCK_FILE_NAME))
	else {
		tracing::error!("Failed to open lock file.");
		return ExitCode::FAILURE;
	};
	let mut lock = fd_lock::RwLock::new(lock_file);
	let lock = match lock.try_write() {
		Ok(mut guard) => {
			tracing::info!("Acquired application lock");
			let _ = guard.set_len(0);
			let _ = write!(guard, "{}", std::process::id());
			let _ = guard.sync_all();
			guard
		}
		Err(_) => {
			tracing::error!("Another instance is already running, Exiting.");
			let message = if cli.files.is_empty() { socket::Message::Focus } else { socket::Message::OpenFiles(cli.files) };
			if let Err(error) = socket::send(message) {
				tracing::error!("Failed to send socket message to running instance: {}", error);
				return ExitCode::FAILURE;
			}
			return ExitCode::SUCCESS;
		}
	};

	// Before anything that could fail, and leaving the crash log for the version that's launched instead
	if let Some(installation) = Installation::swap_before_launch() {
		drop(lock);
		installation.launch(&cli.files);
		return ExitCode::SUCCESS;
	}

	crash_log::start();

	println!("{}", wrapper::commit_info());

	// Must be called before event loop initialization or native window integrations will break
	App::init();

	let event_loop = EventLoop::new().unwrap();
	let (app_event_sender, app_event_receiver) = std::sync::mpsc::channel();
	let app_event_scheduler = event_loop.create_app_event_scheduler(app_event_sender);

	// Other instances can send their files from here on, so this comes before the GPU context, which can take seconds
	let socket_handle = socket::start(app_event_scheduler.clone());

	// Also before the GPU context, so a version that can't start can still be updated
	let update_scheduler = app_event_scheduler.clone();
	let commit = Commit {
		hash: wrapper::GRAPHITE_GIT_COMMIT_HASH,
		date: wrapper::GRAPHITE_GIT_COMMIT_DATE,
	};
	let mut updater = Updater::start(commit, dirs::app_data_dir().join(APP_UPDATE_HISTORY_FILE_NAME), move |version, install| {
		let message = DesktopWrapperMessage::OfferUpdate {
			version: version.to_string(),
			install: match install {
				Install::OnClose => UpdateInstall::OnClose,
				Install::InHomeFolder => UpdateInstall::InHomeFolder,
				Install::Manually { link } => UpdateInstall::Manually { link },
			},
		};
		update_scheduler.schedule(AppEvent::DesktopWrapperMessage(message));
	});

	let Some(wgpu_context) = futures::executor::block_on(gpu_context::create_wgpu_context()) else {
		drop((socket_handle, lock));
		return startup_failed("Graphite requires a graphics processor to render, and none is available. Try updating the graphics driver and rebooting this machine.");
	};

	let ui_scale = preferences::read().ui_scale;

	let ui = match Ui::new(&wgpu_context.device, &wgpu_context.queue) {
		Ok(ui) => ui,
		Err(error) => {
			drop((socket_handle, lock));
			return startup_failed(&format!("The user interface failed to start: {error}"));
		}
	};
	tracing::info!("UI runtime started successfully");

	{
		let ui = ui.clone();
		let scheduler = app_event_scheduler.clone();
		let spawned = std::thread::Builder::new().name("ui-events".to_string()).spawn(move || {
			while let Some(event) = ui.recv() {
				match event {
					UiEvent::Ready => scheduler.schedule(AppEvent::UiInitialized),
					UiEvent::Frame(texture) => scheduler.schedule(AppEvent::UiUpdate(texture)),
					UiEvent::Cursor(cursor) => scheduler.schedule(AppEvent::CursorChange(cursor)),
					UiEvent::TextFieldFocus { focused, answered_presses } => scheduler.schedule(AppEvent::TextFieldFocus { focused, answered_presses }),
					UiEvent::DropTarget(target) => scheduler.schedule(AppEvent::DropTargetChange(target.map(TransferTarget::from))),
					UiEvent::KeptAreas(areas) => scheduler.schedule(AppEvent::KeptAreasChange(areas)),
					UiEvent::TextCaret { area, interrupted } => scheduler.schedule(AppEvent::TextCaretChange { area, interrupted }),
					UiEvent::Message(message) => scheduler.schedule(AppEvent::DesktopWrapperMessage(DesktopWrapperMessage::FromUi(message))),
					UiEvent::Crashed => scheduler.schedule(AppEvent::UiCrashed),
				}
			}
		});
		if let Err(error) = spawned {
			tracing::error!("Failed to spawn the UI event bridge thread: {error}");
			return ExitCode::FAILURE;
		}
	}

	let app = App::new(ui.clone(), wgpu_context, app_event_receiver, app_event_scheduler, ui_scale, cli.files);

	let exit_reason = app.run(event_loop);

	persist::closed_normally();

	// ui needs to be shutdown before restarting
	ui.shutdown();
	drop(socket_handle);

	// The instance lock keeps the app from being launched partway through
	let restarting = matches!(exit_reason, app::ExitReason::Restart { .. });
	updater.install(matches!(exit_reason, app::ExitReason::Restart { update_in_home_folder: true }));

	// Explicitly drop the instance lock
	drop(lock);

	if restarting {
		tracing::info!("Restarting application");
		updater.launch();
	}

	ExitCode::SUCCESS
}

/// Says why the app is about to close, since there's no window or visible console to say it in.
/// The instance lock should be let go of first, so launching it again while this is open tries again.
fn startup_failed(reason: &str) -> ExitCode {
	tracing::error!("Graphite can't start: {reason}");
	rfd::MessageDialog::new()
		.set_level(rfd::MessageLevel::Error)
		.set_title("Graphite Had Trouble Starting")
		.set_description(reason)
		.show();
	ExitCode::FAILURE
}
