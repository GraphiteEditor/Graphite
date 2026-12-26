use graphite_desktop_ui_types::{Cursor, InputEvent, WindowArea};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

mod components;
mod cursor;
mod icons;
mod input;
mod instance;
mod managers;
mod renderer;
mod stores;
mod theme;
mod utility_functions;

pub use graphite_editor::messages::frontend::FrontendMessage;
pub use graphite_editor::messages::prelude::Message;
pub use managers::file_drop::DropTarget;

pub struct UiContext<S: Stage = Started> {
	_stage: std::marker::PhantomData<S>,
}

impl UiContext<Setup> {
	pub fn setup() -> UiSetupResult {
		UiSetupResult::Ready(UiContext { _stage: std::marker::PhantomData })
	}

	pub fn start(self, _config: UiConfig) -> Result<UiContext<Started>, UiError> {
		Ok(UiContext { _stage: std::marker::PhantomData })
	}
}

#[must_use]
pub enum UiSetupResult {
	Ready(UiContext<Setup>),
	Failed,
	Helper(ExitCode),
}

impl UiContext<Started> {
	pub fn instance(&self, device: &wgpu::Device, queue: &wgpu_sync::Queue) -> Result<UiInstance, UiError> {
		UiInstance::new(device, queue)
	}
}

impl Clone for UiContext<Started> {
	fn clone(&self) -> Self {
		UiContext { _stage: std::marker::PhantomData }
	}
}

pub enum Setup {}
pub enum Started {}

#[expect(private_bounds)]
pub trait Stage: Sealed {}
impl Stage for Setup {}
impl Stage for Started {}
trait Sealed {}
impl Sealed for Setup {}
impl Sealed for Started {}

pub fn temp_dir_root() -> PathBuf {
	std::env::temp_dir().join("graphite-ui-egui")
}

pub fn run_helper() -> ExitCode {
	ExitCode::SUCCESS
}

pub struct UiConfig {
	pub acceleration: Acceleration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acceleration {
	Auto,
	Disabled,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum UiError {
	Spawn(std::io::Error),
	Exited,
}

impl std::fmt::Display for UiError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			UiError::Spawn(error) => write!(f, "failed to spawn the UI thread: {error}"),
			UiError::Exited => write!(f, "the UI thread has exited"),
		}
	}
}

impl std::error::Error for UiError {}

#[derive(Clone)]
pub struct UiInstance {
	commands: Sender<instance::Command>,
	events: Arc<Mutex<Receiver<UiEvent>>>,
}

impl UiInstance {
	pub fn new(device: &wgpu::Device, queue: &wgpu_sync::Queue) -> Result<UiInstance, UiError> {
		let (commands, command_receiver) = channel();
		let (event_sender, events) = channel();
		let (device, queue) = (device.clone(), queue.clone());
		std::thread::Builder::new()
			.name("ui-egui".to_string())
			.spawn(move || instance::supervise(&event_sender, |crashed| instance::run(&device, queue.clone(), &command_receiver, &event_sender, crashed)))
			.map_err(UiError::Spawn)?;
		Ok(UiInstance {
			commands,
			events: Arc::new(Mutex::new(events)),
		})
	}

	pub fn send(&self, command: UiCommand) {
		let _ = self.commands.send(instance::Command::Ui(command));
	}

	pub fn recv(&self) -> Option<UiEvent> {
		self.events.lock().ok()?.recv().ok()
	}

	pub fn restart(&self) -> Result<(), UiError> {
		self.commands.send(instance::Command::Restart).map_err(|_| UiError::Exited)
	}

	pub fn shutdown(&self) {
		let _ = self.commands.send(instance::Command::Shutdown);
	}
}

#[derive(Debug)]
pub enum UiCommand {
	BeginFrame,
	Input(InputEvent),
	Resized { width: u32, height: u32 },
	ScaleChanged(f64),
	Refresh,
	Message(Vec<FrontendMessage>),
}

#[derive(Debug)]
pub enum UiEvent {
	Ready,
	Frame(wgpu::Texture),
	Cursor(Cursor),
	/// Whether a text field is focused, sent when that changes and once the UI has responded to presses, with how many since it was last sent.
	/// What was typed in a field that a press left is sent ahead of this.
	TextFieldFocus {
		focused: bool,
		answered_presses: usize,
	},
	/// Where the drag over the window would be dropped, or none to refuse it there.
	DropTarget(Option<DropTarget>),
	/// The parts of the viewport that take presses and scrolls instead of the canvas under them.
	KeptAreas(Vec<WindowArea>),
	/// Where text is being typed, or none if it isn't. Text still being composed there is dropped if it was interrupted.
	TextCaret {
		area: Option<WindowArea>,
		interrupted: bool,
	},
	Message(Box<Message>),
	Failure(String),
	Crashed,
}
