use super::{UiBackend, UiCommand, UiError, UiEvent};
use crate::preferences::DesktopPreferences;
use crate::wrapper::WgpuContext;
use crate::wrapper::messages::DesktopWrapperMessage;
use graphite_desktop_ui_next as egui;

#[derive(Clone)]
pub(crate) struct Ui {
	instance: egui::UiInstance,
}

impl UiBackend for Ui {
	fn start(_preferences: &DesktopPreferences, wgpu_context: &WgpuContext) -> Result<Self, UiError> {
		let instance = egui::UiInstance::new(&wgpu_context.device, &wgpu_context.queue)?;
		Ok(Self { instance })
	}

	fn send(&self, command: UiCommand) {
		self.instance.send(match command {
			UiCommand::Input(event) => egui::UiCommand::Input(event),
			UiCommand::Resized { width, height } => egui::UiCommand::Resized { width, height },
			UiCommand::ScaleChanged(scale) => egui::UiCommand::ScaleChanged(scale),
			UiCommand::Refresh => egui::UiCommand::Refresh,
			UiCommand::Presented(slot) => egui::UiCommand::Presented(slot),
			UiCommand::HostDrivesAnimationFrames => egui::UiCommand::HostDrivesAnimationFrames,
			UiCommand::Message(messages) => egui::UiCommand::Message(messages),
		});
	}

	fn recv(&self) -> Option<UiEvent> {
		Some(match self.instance.recv()? {
			egui::UiEvent::Ready => UiEvent::Ready,
			egui::UiEvent::Frame(texture, answered_slot) => UiEvent::Frame(texture, answered_slot),
			egui::UiEvent::Idle(slot) => UiEvent::Idle(slot),
			egui::UiEvent::Cursor(cursor) => UiEvent::Cursor(cursor),
			egui::UiEvent::Message(message) => UiEvent::Message(DesktopWrapperMessage::FromUi(message)),
			egui::UiEvent::Failure(error) => {
				tracing::error!("UI failure: {error}");
				UiEvent::Crashed
			}
			egui::UiEvent::Crashed => UiEvent::Crashed,
		})
	}

	fn restart(&self, _preferences: &DesktopPreferences) -> Result<(), UiError> {
		Ok(self.instance.restart()?)
	}

	fn shutdown(&self) {
		self.instance.shutdown();
	}
}
