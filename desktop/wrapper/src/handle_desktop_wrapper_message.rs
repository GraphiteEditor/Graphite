use graphite_editor::messages::prelude::*;

use super::DesktopWrapperMessageDispatcher;
use super::messages::{DesktopFrontendMessage, DesktopWrapperMessage, EditorMessage, SaveFileDialogContext};

pub(super) fn handle_desktop_wrapper_message(dispatcher: &mut DesktopWrapperMessageDispatcher, message: DesktopWrapperMessage) {
	match message {
		DesktopWrapperMessage::FromUi(message) => {
			dispatcher.queue_editor_message(*message);
		}
		DesktopWrapperMessage::Wake => {
			dispatcher.queue_editor_message(EditorMessage::Wake);
		}
		DesktopWrapperMessage::AnimationFrame { timestamp } => {
			dispatcher.queue_editor_message(InputPreprocessorMessage::CurrentTime { timestamp });
			dispatcher.queue_editor_message(AnimationMessage::IncrementFrameCounter);
			dispatcher.queue_editor_message(BroadcastMessage::TriggerEvent(EventMessage::AnimationFrame));
		}
		DesktopWrapperMessage::Input(message) => {
			dispatcher.queue_editor_message(EditorMessage::InputPreprocessor(message));
		}
		DesktopWrapperMessage::Ingest { content, action } => {
			dispatcher.queue_editor_message(IngestMessage::Ingest { content, action });
		}
		DesktopWrapperMessage::DropOnWidget { layout_target, widget_id, file } => {
			dispatcher.queue_editor_message(LayoutMessage::WidgetValueFileDrop { layout_target, widget_id, file });
		}
		DesktopWrapperMessage::SaveFileDialogResult { path, context } => match (path, context) {
			(Some(path), SaveFileDialogContext::Document { document_id, content }) => {
				let document_id = Some(document_id);
				dispatcher.respond(DesktopFrontendMessage::WriteFile { path, content, document_id });
			}
			(None, SaveFileDialogContext::Document { document_id, .. }) => {
				let message = DocumentMessage::SaveEndedWithoutFile { error: None };
				dispatcher.queue_editor_message(PortfolioMessage::DocumentPassMessage { document_id, message });
			}
			(Some(path), SaveFileDialogContext::File { content }) => {
				let document_id = None;
				dispatcher.respond(DesktopFrontendMessage::WriteFile { path, content, document_id });
			}
			(None, SaveFileDialogContext::File { .. }) => {}
		},
		DesktopWrapperMessage::ExportFolderCreated { export_id, result } => {
			dispatcher.queue_editor_message(DocumentExportMessage::FolderCreated { id: export_id, result });
		}
		DesktopWrapperMessage::ExportFrameWriteFailed { export_id, error } => {
			dispatcher.queue_editor_message(DocumentExportMessage::FrameWriteFailed { id: export_id, error });
		}
		DesktopWrapperMessage::DocumentWriteResult { document_id, result } => {
			let message = match result {
				Ok(path) => DocumentMessage::SavedDocument { path: Some(path) },
				Err(error) => DocumentMessage::SaveEndedWithoutFile { error: Some(error) },
			};
			dispatcher.queue_editor_message(PortfolioMessage::DocumentPassMessage { document_id, message });
		}
		DesktopWrapperMessage::DocumentFileRenamed { document_id, path } => {
			let message = DocumentMessage::FileRenamed { path };
			dispatcher.queue_editor_message(PortfolioMessage::DocumentPassMessage { document_id, message });
		}
		DesktopWrapperMessage::UpdateMaximized { maximized } => {
			let message = FrontendMessage::UpdateMaximized { maximized };
			dispatcher.queue_editor_message(message);
		}
		DesktopWrapperMessage::UpdateFullscreen { fullscreen } => {
			let message = FrontendMessage::UpdateFullscreen { fullscreen };
			dispatcher.queue_editor_message(message);
		}
		DesktopWrapperMessage::LoadPersistedState { state } => {
			let message = PersistentStateMessage::LoadState { state };
			dispatcher.queue_editor_message(message);
		}
		DesktopWrapperMessage::LoadPreferences { preferences } => {
			let message = PreferencesMessage::Load { preferences };
			dispatcher.queue_editor_message(message);
		}
		#[cfg(target_os = "macos")]
		DesktopWrapperMessage::MenuEvent { id } => {
			if let Some(message) = crate::utils::menu::parse_item_path(id) {
				dispatcher.queue_editor_message(message);
			} else {
				tracing::error!("Received a malformed MenuEvent id");
			}
		}
		#[cfg(not(target_os = "macos"))]
		DesktopWrapperMessage::MenuEvent { id: _ } => {}
		DesktopWrapperMessage::PointerLockMove { x, y } => {
			let message = AppWindowMessage::PointerLockMove { x, y };
			dispatcher.queue_editor_message(message);
		}
		DesktopWrapperMessage::OfferUpdate { version, install } => {
			dispatcher.queue_editor_message(AppWindowMessage::OfferUpdate { version, install });
		}
		DesktopWrapperMessage::LoadThirdPartyLicenses { text } => {
			let message = DialogMessage::RequestLicensesThirdPartyDialogWithLicenseText { license_text: text };
			dispatcher.queue_editor_message(message);
		}
	}
}
