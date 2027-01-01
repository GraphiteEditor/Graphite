use crate::consts::LEGACY_FILE_EXTENSION;
use crate::messages::dialog::simple_dialogs;
use crate::messages::frontend::utility_types::{DocumentInfo, FileFilter};
use crate::messages::layout::utility_types::layout_widget::DialogLayoutHolder;
use crate::messages::portfolio::document_storage_io::{DocumentStoreHandle, document_key, legacy_path, remove_stored_document};
use crate::messages::portfolio::file_bundle::{sanitize_filename_stem, zip_file, zip_file_filter};
use crate::messages::prelude::*;
use document_container::AsyncContainer;

#[derive(ExtractField)]
pub struct FailedDocumentsMessageContext<'a> {
	pub document_store: &'a DocumentStoreHandle,
}

#[derive(Debug, Default, ExtractField)]
pub struct FailedDocumentsMessageHandler {
	/// Stored documents that failed to load. Their store entries stay until explicitly discarded.
	// TODO: Eventually remove this document upgrade code
	failed_to_load_documents: HashMap<DocumentId, DocumentInfo>,
}

#[message_handler_data]
impl MessageHandler<FailedDocumentsMessage, FailedDocumentsMessageContext<'_>> for FailedDocumentsMessageHandler {
	fn process_message(&mut self, message: FailedDocumentsMessage, responses: &mut VecDeque<Message>, context: FailedDocumentsMessageContext) {
		let FailedDocumentsMessageContext { document_store } = context;

		match message {
			// TODO: Eventually remove this document upgrade code
			FailedDocumentsMessage::ShowFailedToLoadDocumentsDialog => {
				if self.failed_to_load_documents.is_empty() {
					return;
				}
				let failed_document_names = self.failed_to_load_documents.values().map(display_name_with_fallback).collect();
				let dialog = simple_dialogs::FailedToLoadDocumentsDialog { failed_document_names };
				dialog.send_dialog_to_frontend(responses);
			}
			// TODO: Eventually remove this document upgrade code
			FailedDocumentsMessage::DiscardFailedToLoadDocuments => {
				for document_id in std::mem::take(&mut self.failed_to_load_documents).into_keys() {
					responses.add(remove_stored_document(document_store.clone(), document_id));
				}
			}
			// TODO: Eventually remove this document upgrade code
			FailedDocumentsMessage::DownloadFailedToLoadDocuments => {
				if self.failed_to_load_documents.is_empty() {
					return;
				}

				download_stored_documents(document_store.clone(), self.failed_to_load_documents.values(), responses);
			}
			FailedDocumentsMessage::DownloadDocument { document } => {
				download_stored_documents(document_store.clone(), std::iter::once(&document), responses);
			}
		}
	}

	advertise_actions!(FailedDocumentsMessageDiscriminant;);
}

impl FailedDocumentsMessageHandler {
	// TODO: Eventually remove this document upgrade code
	pub(crate) fn record_failure(&mut self, document_id: DocumentId, info: DocumentInfo) {
		self.failed_to_load_documents.insert(document_id, info);
	}

	pub(crate) fn has_failures(&self) -> bool {
		!self.failed_to_load_documents.is_empty()
	}
}

fn display_name_with_fallback(info: &DocumentInfo) -> String {
	if info.name.trim().is_empty() {
		format!("Untitled Document ({:x})", info.id.0)
	} else {
		info.name.clone()
	}
}

fn download_stored_documents<'a>(store: DocumentStoreHandle, documents: impl Iterator<Item = &'a DocumentInfo>, responses: &mut VecDeque<Message>) {
	let files = recovery_file_names(documents);
	responses.add(async move {
		let mut entries = Vec::new();
		for (document_id, filename) in files {
			let content = match store.open(document_key(document_id)).await {
				Ok(container) => container.read(legacy_path()).await.map(|bytes| bytes.as_slice().to_vec()),
				Err(error) => Err(error),
			};
			match content {
				Ok(bytes) => entries.push((filename, bytes)),
				Err(error) => log::error!("Reading the stored document {document_id:?} for recovery failed: {error}"),
			}
		}
		recovery_download(entries)
	});
}

/// These are in the legacy format, which the older release that the dialog links to only opens by its legacy extension.
fn recovery_file_names<'a>(infos: impl Iterator<Item = &'a DocumentInfo>) -> Vec<(DocumentId, String)> {
	let mut used_names = HashSet::new();
	infos
		.map(|info| {
			let stem = sanitize_filename_stem(&info.name).unwrap_or_else(|| format!("document-{:x}", info.id.0));

			// A name that was already given out, even as another document's numbered copy, takes the next free number
			let mut unique = format!("{stem}.{LEGACY_FILE_EXTENSION}");
			let mut copy_number = 1;
			while !used_names.insert(unique.clone()) {
				unique = format!("{stem} ({copy_number}).{LEGACY_FILE_EXTENSION}");
				copy_number += 1;
			}

			(info.id, unique)
		})
		.collect()
}

fn recovery_download(files: Vec<(String, Vec<u8>)>) -> Message {
	const FOLDER_NAME: &str = "Graphite Recovered Documents";

	if files.is_empty() {
		return DialogMessage::DisplayDialogError {
			title: "Failed to download".to_string(),
			description: "None of the failed documents could be read from storage.".to_string(),
		}
		.into();
	}

	if files.len() == 1 {
		let (filename, content) = files.into_iter().next().expect("just checked there's one entry");
		return FrontendMessage::TriggerSaveFile {
			name: filename,
			folder: None,
			filters: vec![FileFilter {
				name: "Graphite Document".into(),
				extensions: vec![LEGACY_FILE_EXTENSION.into()],
				mime_types: Vec::new(),
			}],
			content: serde_bytes::ByteBuf::from(content),
		}
		.into();
	}

	match zip_file(files) {
		Ok(zip_bytes) => FrontendMessage::TriggerSaveFile {
			name: format!("{FOLDER_NAME}.zip"),
			folder: None,
			filters: vec![zip_file_filter()],
			content: serde_bytes::ByteBuf::from(zip_bytes),
		}
		.into(),
		Err(e) => {
			log::error!("Failed to build recovery zip: {e}");
			DialogMessage::DisplayDialogError {
				title: "Failed to download".to_string(),
				description: format!("Could not bundle the failed documents for download.\n\n{e}"),
			}
			.into()
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn recovered_documents_sharing_a_name_with_a_numbered_copy_get_distinct_file_names() {
		let infos = [(1, "Art"), (2, "Art"), (3, "Art (1)")].map(|(id, name)| DocumentInfo {
			id: DocumentId(id),
			name: name.to_string(),
			path: None,
			is_saved: true,
			session: None,
			session_token: None,
		});

		let names: HashSet<_> = recovery_file_names(infos.iter()).into_iter().map(|(_, name)| name).collect();
		assert_eq!(names.len(), 3);
	}
}
