use super::{UiBackend, UiCommand, UiError, UiEvent};
use crate::preferences::{Acceleration, DesktopPreferences};
use crate::wrapper::WgpuContext;
use crate::wrapper::messages::DesktopWrapperMessage;
use graphite_desktop_ui_cef as cef;
use graphite_wasm_wrapper::native_communication::{decode_editor_command, encode_frontend_messages};
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Mutex;

pub(crate) use cef::{Cursor, InputEvent, InputEventBuilder, MULTICLICK_ALLOWED_TRAVEL, MULTICLICK_TIMEOUT, PINCH_ZOOM_SPEED, SCROLL_LINE_HEIGHT, SCROLL_LINE_WIDTH, SCROLL_SPEED_X, SCROLL_SPEED_Y};

#[derive(Clone)]
pub(crate) struct Ui {
	instance: cef::UiInstance,
}

static SETUP: Mutex<Option<cef::UiContext<cef::Setup>>> = Mutex::new(None);

pub(crate) fn setup() -> Option<ExitCode> {
	match cef::UiContext::setup() {
		cef::UiSetupResult::Ready(context) => {
			*SETUP.lock().unwrap() = Some(context);
			None
		}
		cef::UiSetupResult::Failed => {
			tracing::error!("Failed to set up the UI runtime");
			Some(ExitCode::FAILURE)
		}
		cef::UiSetupResult::Helper(code) => Some(code),
	}
}

impl UiBackend for Ui {
	fn start(preferences: &DesktopPreferences, wgpu_context: &WgpuContext) -> Result<Self, UiError> {
		let setup = SETUP.lock().unwrap().take().ok_or("The UI was started before it was set up")?;

		clear_dir(&cef::temp_dir_root());

		let context = setup.start(config(preferences))?;
		let instance = context.instance(&wgpu_context.device, &wgpu_context.queue)?;
		Ok(Self { instance })
	}

	fn send(&self, command: UiCommand) {
		let command = match command {
			UiCommand::Input(event) => cef::UiCommand::Input(event),
			UiCommand::Resized { width, height } => cef::UiCommand::Resized { width, height },
			UiCommand::ScaleChanged(scale) => cef::UiCommand::ScaleChanged(scale),
			UiCommand::Refresh => cef::UiCommand::Refresh,
			UiCommand::Message(messages) => {
				let Some(bytes) = encode_frontend_messages(messages) else {
					tracing::error!("Failed to serialize frontend messages");
					return;
				};
				cef::UiCommand::Message(bytes)
			}
		};
		self.instance.send(command);
	}

	fn recv(&self) -> Option<UiEvent> {
		loop {
			let event = match self.instance.recv()? {
				cef::UiEvent::Ready => UiEvent::Ready,
				cef::UiEvent::Frame(texture) => UiEvent::Frame(texture),
				cef::UiEvent::Cursor(cursor) => UiEvent::Cursor(cursor),
				cef::UiEvent::Message(bytes) => {
					let Some(message) = decode_editor_command(&bytes) else {
						tracing::error!("Failed to deserialize web message");
						continue;
					};
					UiEvent::Message(DesktopWrapperMessage::FromUi(message.into()))
				}
				cef::UiEvent::Failure(error) => {
					tracing::error!("UI failure: {error}");
					UiEvent::Crashed
				}
				cef::UiEvent::Crashed => UiEvent::Crashed,
			};
			return Some(event);
		}
	}

	fn restart(&self, preferences: &DesktopPreferences) -> Result<(), UiError> {
		Ok(self.instance.restart(config(preferences))?)
	}

	fn shutdown(&self) {
		self.instance.shutdown();
	}
}

fn config(preferences: &DesktopPreferences) -> cef::UiConfig {
	let acceleration = match preferences.acceleration {
		Acceleration::Auto => cef::Acceleration::Auto,
		Acceleration::Disabled => cef::Acceleration::Disabled,
	};
	cef::UiConfig { acceleration }
}

fn clear_dir(path: &PathBuf) {
	let Ok(entries) = fs::read_dir(path) else {
		tracing::error!("Failed to read directory at {path:?}");
		return;
	};
	for entry in entries.flatten() {
		let entry_path = entry.path();
		if entry_path.is_dir() {
			if let Err(e) = fs::remove_dir_all(&entry_path) {
				tracing::error!("Failed to remove directory at {:?}: {}", entry_path, e);
			}
		} else if entry_path.is_file()
			&& let Err(e) = fs::remove_file(&entry_path)
		{
			tracing::error!("Failed to remove file at {:?}: {}", entry_path, e);
		}
	}
}
