use super::{UiBackend, UiCommand, UiError, UiEvent};
use crate::data_transfer::TransferTarget;
use crate::wrapper::WgpuContext;
use crate::wrapper::messages::DesktopWrapperMessage;
use graphite_desktop_ui_egui as egui;

#[derive(Clone)]
pub(crate) struct Ui {
	instance: egui::UiInstance,
}

impl UiBackend for Ui {
	fn start(wgpu_context: &WgpuContext) -> Result<Self, UiError> {
		let instance = egui::UiInstance::new(&wgpu_context.device, &wgpu_context.queue)?;
		Ok(Self { instance })
	}

	fn send(&self, command: UiCommand) {
		self.instance.send(match command {
			UiCommand::BeginFrame => egui::UiCommand::BeginFrame,
			UiCommand::Input(event) => egui::UiCommand::Input(event),
			UiCommand::Resized { width, height } => egui::UiCommand::Resized { width, height },
			UiCommand::ScaleChanged(scale) => egui::UiCommand::ScaleChanged(scale),
			UiCommand::Refresh => egui::UiCommand::Refresh,
			UiCommand::Message(messages) => egui::UiCommand::Message(messages),
		});
	}

	fn recv(&self) -> Option<UiEvent> {
		Some(match self.instance.recv()? {
			egui::UiEvent::Ready => UiEvent::Ready,
			egui::UiEvent::Frame(texture) => UiEvent::Frame(texture),
			egui::UiEvent::Cursor(cursor) => UiEvent::Cursor(cursor),
			egui::UiEvent::TextFieldFocus { focused, answered_presses } => UiEvent::TextFieldFocus { focused, answered_presses },
			egui::UiEvent::DropTarget(target) => UiEvent::DropTarget(target.map(|target| match target {
				egui::DropTarget::Ingest(action) => TransferTarget::Ingest(action),
				egui::DropTarget::Widget { layout_target, widget_id } => TransferTarget::Widget { layout_target, widget_id },
			})),
			egui::UiEvent::KeptAreas(areas) => UiEvent::KeptAreas(areas),
			egui::UiEvent::TextCaret { area, interrupted } => UiEvent::TextCaret { area, interrupted },
			egui::UiEvent::Message(message) => UiEvent::Message(DesktopWrapperMessage::FromUi(message)),
			egui::UiEvent::Failure(error) => {
				tracing::error!("UI failure: {error}");
				UiEvent::Crashed
			}
			egui::UiEvent::Crashed => UiEvent::Crashed,
		})
	}

	fn restart(&self) -> Result<(), UiError> {
		Ok(self.instance.restart()?)
	}

	fn shutdown(&self) {
		self.instance.shutdown();
	}
}
