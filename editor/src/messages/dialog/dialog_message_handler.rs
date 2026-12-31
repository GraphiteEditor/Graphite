use super::simple_dialogs::{self, AboutGraphiteDialog, DemoArtworkDialog, LicensesDialog};
use crate::application::{Environment, GRAPHITE_GIT_COMMIT_DATE};
use crate::messages::dialog::simple_dialogs::{AutosaveNotWorkingDialog, ConfirmRestartDialog, InstallUpdateInHomeFolderDialog, LicensesThirdPartyDialog, UpdateAvailableDialog};
use crate::messages::frontend::utility_types::ExportBounds;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

#[derive(ExtractField)]
pub struct DialogMessageContext<'a> {
	pub environment: Environment,
	pub portfolio: &'a PortfolioMessageHandler,
	pub preferences: &'a PreferencesMessageHandler,
}

/// Stores the dialogs which require state. These are the ones that have their own message handlers, and are not the ones defined in `simple_dialogs`.
#[derive(Debug, Default, Clone, ExtractField)]
pub struct DialogMessageHandler {
	on_dismiss: Option<Message>,
	redisplay: Option<Message>,
	export_dialog: ExportDialogMessageHandler,
	new_document_dialog: NewDocumentDialogMessageHandler,
	preferences_dialog: PreferencesDialogMessageHandler,
}

#[message_handler_data]
impl MessageHandler<DialogMessage, DialogMessageContext<'_>> for DialogMessageHandler {
	fn process_message(&mut self, message: DialogMessage, responses: &mut VecDeque<Message>, context: DialogMessageContext) {
		let DialogMessageContext { environment, portfolio, preferences } = context;

		match message {
			DialogMessage::ExportDialog(message) => self.export_dialog.process_message(message, responses, ExportDialogMessageContext { portfolio }),
			DialogMessage::NewDocumentDialog(message) => self.new_document_dialog.process_message(message, responses, ()),
			DialogMessage::PreferencesDialog(message) => self.preferences_dialog.process_message(message, responses, PreferencesDialogMessageContext { preferences }),

			DialogMessage::Display { title, icon } => {
				self.redisplay = Some(
					DialogMessage::Display {
						title: title.clone(),
						icon: icon.clone(),
					}
					.into(),
				);
				responses.add(FrontendMessage::DisplayDialog { title, icon });
			}
			DialogMessage::Redisplay => {
				if let Some(message) = self.redisplay.clone() {
					responses.add(message);
				}
			}
			DialogMessage::Dismiss => {
				if let Some(message) = self.on_dismiss.take() {
					responses.add(message);
				}
			}
			DialogMessage::Close => {
				self.on_dismiss = None;
				self.redisplay = None;
				responses.add(FrontendMessage::DialogClose)
			}
			DialogMessage::CloseAndThen { followups } => {
				for message in followups.into_iter() {
					responses.add(message);
				}

				// This come after followups, so that the followups (which can cause the dialog to open) happen first, then we close it afterwards.
				// If it comes before, the dialog reopens (and appears to not close at all).
				responses.add(DialogMessage::Close);
			}
			DialogMessage::CloseAllDocumentsWithConfirmation => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = simple_dialogs::CloseAllDocumentsDialog {
					unsaved_document_names: portfolio.unsaved_document_names(None),
				};
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::CloseOtherDocumentsWithConfirmation { document_id } => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = simple_dialogs::CloseOtherDocumentsDialog {
					unsaved_document_names: portfolio.unsaved_document_names(Some(document_id)),
					document_id,
				};
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::DisplayDialogError { title, description } => {
				self.on_dismiss = None;
				let dialog = simple_dialogs::ErrorDialog { title, description };
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestAboutGraphiteDialog => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				responses.add(FrontendMessage::TriggerAboutGraphiteLocalizedCommitDate {
					commit_date: GRAPHITE_GIT_COMMIT_DATE.into(),
				});
			}
			DialogMessage::RequestAboutGraphiteDialogWithLocalizedCommitDate {
				localized_commit_date,
				localized_commit_year,
			} => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = AboutGraphiteDialog {
					localized_commit_date,
					localized_commit_year,
				};

				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestAutosaveNotWorkingDialog { description } => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				AutosaveNotWorkingDialog { description }.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestDemoArtworkDialog => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = DemoArtworkDialog;
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestExportDialog => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				if let Some(document) = portfolio.active_document() {
					// Only what's drawn can be exported, so hidden artboards and selections aren't offered
					self.export_dialog.artboards = document.artboard_names();
					self.export_dialog.artboards.retain(|&(layer, _)| document.network_interface.is_layer_visible(layer));

					if let ExportBounds::Artboard(layer) = self.export_dialog.bounds
						&& !self.export_dialog.artboards.iter().any(|(artboard, _)| *artboard == layer)
					{
						self.export_dialog.bounds = self.export_dialog.default_bounds();
						self.export_dialog.bounds_chosen = false;
					}

					self.export_dialog.has_selection = document
						.network_interface
						.selected_nodes()
						.selected_layers(document.metadata())
						.any(|layer| document.network_interface.is_layer_visible(layer));
					self.export_dialog.send_dialog_to_frontend(responses);
				}
			}
			DialogMessage::RequestLicensesDialogWithLocalizedCommitDate { localized_commit_year } => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = LicensesDialog { localized_commit_year };
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestLicensesThirdPartyDialogWithLicenseText { license_text } => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = LicensesThirdPartyDialog { license_text };
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestNewDocumentDialog => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				self.new_document_dialog = NewDocumentDialogMessageHandler {
					name: portfolio.generate_new_document_name(None),
					infinite: false,
					dimensions: glam::UVec2::new(1920, 1080),
				};
				self.new_document_dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestPreferencesDialog => {
				self.on_dismiss = Some(PreferencesDialogMessage::Confirm.into());
				self.redisplay = Some(DialogMessage::RequestPreferencesDialog.into());
				self.preferences_dialog.send_dialog_to_frontend(responses, preferences);
			}
			DialogMessage::RequestConfirmRestartDialog { preferences_requiring_restart } => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = ConfirmRestartDialog { preferences_requiring_restart };
				dialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestInstallUpdateInHomeFolderDialog => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				InstallUpdateInHomeFolderDialog.send_dialog_to_frontend(responses);
			}
			DialogMessage::RequestUpdateAvailableDialog { joining } => {
				self.on_dismiss = Some(DialogMessage::Close.into());
				let dialog = UpdateAvailableDialog {
					joining,
					desktop: environment.is_desktop(),
				};
				dialog.send_dialog_to_frontend(responses);
			}
		}
	}

	advertise_actions!(DialogMessageDiscriminant;
		CloseAllDocumentsWithConfirmation,
		RequestExportDialog,
		RequestNewDocumentDialog,
		RequestPreferencesDialog,
	);
}
