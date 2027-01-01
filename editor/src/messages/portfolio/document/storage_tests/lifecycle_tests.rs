//! Document store lifecycle: discovery, session restore, legacy/storage reconciliation, mode changes, and removal.

use crate::messages::frontend::utility_types::PersistedState;
use crate::messages::portfolio::document_storage_io::{document_key, legacy_path};
use crate::messages::portfolio::history::utility_types::LineChange;
use crate::messages::prelude::*;
use crate::test_utils::{EditorTestUtils, UnavailableStore};
use document_container::archive::ArchiveFormat;
use document_container::{AnyContainer, AsyncContainer};
use glam::DVec2;
use std::sync::Arc;

fn dispatch(editor: &mut EditorTestUtils, message: impl Into<Message>) -> Vec<FrontendMessage> {
	editor.dispatch(message)
}

fn portfolio(editor: &EditorTestUtils) -> &PortfolioMessageHandler {
	&editor.editor.dispatcher.message_handlers.portfolio_message_handler
}

/// Closes the session normally and starts another.
fn restart(editor: &mut EditorTestUtils, state: PersistedState) {
	let state = PersistedState { opening_document: None, ..state };
	dispatch(editor, PortfolioMessage::DestroyAllDocuments);
	dispatch(editor, PersistentStateMessage::LoadState { state });
}

fn new_document(editor: &mut EditorTestUtils, name: &str) -> DocumentId {
	dispatch(editor, PortfolioMessage::NewDocumentWithName { name: name.into() });
	portfolio(editor).active_document_id.unwrap()
}

async fn container(editor: &EditorTestUtils, document_id: DocumentId) -> AnyContainer {
	portfolio(editor).document_store().open(document_key(document_id)).await.unwrap()
}

async fn stored_ids(editor: &EditorTestUtils) -> Vec<DocumentId> {
	portfolio(editor).document_store().list().await.unwrap().into_iter().map(|key| DocumentId(key.0)).collect()
}

#[tokio::test]
async fn stored_documents_are_discovered_without_session_state() {
	let mut editor = EditorTestUtils::create();
	let one = new_document(&mut editor, "One");
	let two = new_document(&mut editor, "Two");

	restart(&mut editor, PersistedState::default());

	let state = portfolio(&editor).persisted_state_snapshot();
	let mut ids: Vec<_> = state.documents.iter().map(|info| info.id).collect();
	ids.sort();
	let mut expected = vec![one, two];
	expected.sort();
	assert_eq!(ids, expected);
	assert_ne!(
		state.documents[0].name, state.documents[1].name,
		"names are not stored in the legacy file, so discovered documents get distinct generated ones"
	);
	assert_eq!(portfolio(&editor).documents.len(), 1, "only the selected document is decoded");
	assert!(portfolio(&editor).active_document().is_some());
}

#[tokio::test]
async fn session_state_restores_order_names_and_selection() {
	let mut editor = EditorTestUtils::create();
	new_document(&mut editor, "First");
	let selected = new_document(&mut editor, "Second");
	let state = portfolio(&editor).persisted_state_snapshot();
	let expected: Vec<_> = state.documents.iter().map(|info| (info.id, info.name.clone())).collect();

	restart(&mut editor, state);

	let restored = portfolio(&editor).persisted_state_snapshot();
	assert_eq!(restored.documents.iter().map(|info| (info.id, info.name.clone())).collect::<Vec<_>>(), expected);
	assert_eq!(portfolio(&editor).active_document_id, Some(selected));
}

#[tokio::test]
async fn reloaded_frontend_gets_the_active_document_instead_of_the_session_state() {
	let mut editor = EditorTestUtils::create();
	dispatch(&mut editor, PersistentStateMessage::LoadState { state: PersistedState::default() });
	new_document(&mut editor, "First");
	let active = new_document(&mut editor, "Second");

	let responses = dispatch(&mut editor, PortfolioMessage::Init);

	let reads_session = responses.iter().any(|message| matches!(message, FrontendMessage::TriggerPersistenceReadState));
	let resends_active = responses
		.iter()
		.any(|message| matches!(message, FrontendMessage::UpdateActiveDocument { document_id } if *document_id == active));
	assert!(!reads_session);
	assert!(resends_active);
	assert_eq!(portfolio(&editor).active_document_id, Some(active));
}

#[tokio::test]
async fn session_entries_without_stored_content_are_dropped() {
	let mut editor = EditorTestUtils::create();
	let kept = new_document(&mut editor, "Kept");
	let mut state = portfolio(&editor).persisted_state_snapshot();
	let mut ghost = state.documents[0].clone();
	ghost.id = DocumentId(0xdead);
	state.documents.push(ghost);

	restart(&mut editor, state);

	let ids: Vec<_> = portfolio(&editor).persisted_state_snapshot().documents.iter().map(|info| info.id).collect();
	assert_eq!(ids, vec![kept]);
}

#[tokio::test]
async fn legacy_only_container_gets_storage() {
	let mut editor = EditorTestUtils::create();
	let id = DocumentId(0xabc);
	let container = container(&editor, id).await;
	container.write("legacy.graphite", DocumentMessageHandler::default().serialize_document().as_bytes()).await.unwrap();

	restart(&mut editor, PersistedState::default());

	assert!(portfolio(&editor).documents.contains_key(&id));
	assert!(editor.active_document().storage().is_some());
	assert!(container.exists("manifest.json").await);
	assert!(container.exists("legacy.graphite").await);
}

#[tokio::test]
async fn saving_writes_a_zip_archive_with_the_gsd_extension() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Saved");
	let container = container(&editor, id).await;
	assert!(container.exists("manifest.json").await);

	let saved = dispatch(&mut editor, DocumentMessage::SaveDocumentAs);
	let (name, content) = saved
		.iter()
		.find_map(|message| match message {
			FrontendMessage::TriggerSaveDocument { name, content, .. } => Some((name.clone(), content.clone())),
			_ => None,
		})
		.expect("the save is sent to the frontend");
	assert_eq!(name, "Saved.gsd");
	assert_eq!(ArchiveFormat::detect(&content), Some(ArchiveFormat::Zip));
}

#[tokio::test]
async fn opening_a_file_moves_its_resources_into_the_resource_storage() {
	use graphene_std::raster::{Color, PixelGrid};

	fn save(editor: &mut EditorTestUtils) -> Vec<u8> {
		let saved = dispatch(editor, DocumentMessage::SaveDocumentAs);
		let content = saved.iter().find_map(|message| match message {
			FrontendMessage::TriggerSaveDocument { content, .. } => Some(content.to_vec()),
			_ => None,
		});
		content.expect("the save is sent to the frontend")
	}
	async fn saved_resources(content: &[u8]) -> Vec<String> {
		let mut unpacked = document_container::backends::memory::MemoryBackend::new();
		document_container::archive::open_auto(content, &mut unpacked).unwrap();
		let mut resources = unpacked.list("resources").await.unwrap_or_default();
		resources.sort();
		resources
	}

	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Saved");
	editor.create_raster_image(PixelGrid::new(2, 2, Color::WHITE), None).await;
	let content = save(&mut editor);
	let resources = saved_resources(&content).await;
	assert!(!resources.is_empty(), "the file carries the document's resources");

	editor
		.handle_message(PortfolioMessage::OpenDocumentFile {
			document_name: Some("Opened".into()),
			document_path: None,
			content,
			fresh_identity: true,
		})
		.await;
	let opened = portfolio(&editor).active_document_id.unwrap();
	assert_ne!(opened, id);

	let container = container(&editor, opened).await;
	assert_eq!(container.list("resources").await.unwrap_or_default(), Vec::<String>::new(), "the working copy keeps no resources");
	assert_eq!(saved_resources(&save(&mut editor)).await, resources, "saving writes them from the resource storage");
}

#[tokio::test]
async fn an_opened_demo_reloads_before_its_first_edit() {
	let content = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../demo-artwork/procedural-string-lights.gsd")).unwrap();
	let mut editor = EditorTestUtils::create();
	editor
		.handle_message(PortfolioMessage::OpenDocumentFile {
			document_name: Some("Lights".into()),
			document_path: None,
			content,
			fresh_identity: true,
		})
		.await;

	// Upgrades made on opening aren't in history yet, so a reload has to make them again
	let nodes = |editor: &EditorTestUtils| editor.active_document().network_interface.document_network().recursive_nodes().count();
	let opened = nodes(&editor);
	for _ in 0..2 {
		let state = portfolio(&editor).persisted_state_snapshot();
		restart(&mut editor, state);
		editor.eval_graph_until_finished().await.expect("the reloaded document renders");
		assert_eq!(nodes(&editor), opened);
	}
}

#[tokio::test]
async fn storage_only_container_recovers_and_writes_legacy() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Storage");
	let container = container(&editor, id).await;
	container.remove("legacy.graphite").await.unwrap();

	restart(&mut editor, PersistedState::default());

	assert!(portfolio(&editor).documents.contains_key(&id));
	assert!(editor.active_document().storage().is_some());
	assert!(container.exists("legacy.graphite").await);
}

#[tokio::test]
async fn storage_wins_over_a_diverged_legacy_file() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Changed");
	let container = container(&editor, id).await;
	let before = editor.active_document().serialize_document();
	editor.draw_rect(0., 0., 100., 100.).await;
	dispatch(&mut editor, PortfolioMessage::AutoSaveDocument { document_id: id });
	let network_after = editor.active_document().document_network().clone();
	container.write("legacy.graphite", before.as_bytes()).await.unwrap();

	restart(&mut editor, PersistedState::default());

	assert_eq!(editor.active_document().document_network(), &network_after);
	assert!(editor.active_document().storage().is_some());
}

/// Whether the message has the document written to storage.
async fn writes(editor: &mut EditorTestUtils, message: PortfolioMessage) -> bool {
	let container = container(editor, portfolio(editor).active_document_id.unwrap()).await;
	let stored = container.read(legacy_path()).await.unwrap().as_slice().to_vec();
	container.write_non_blocking(legacy_path(), b"untouched").unwrap();

	dispatch(editor, message);
	let is_untouched = container.read(legacy_path()).await.unwrap().as_slice() == b"untouched";
	if is_untouched {
		container.write_non_blocking(legacy_path(), &stored).unwrap();
	}
	!is_untouched
}

#[tokio::test]
async fn unloading_writes_only_what_the_last_autosave_did_not_have() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unload");
	editor.draw_rect(0., 0., 100., 100.).await;
	dispatch(&mut editor, PortfolioMessage::AutoSaveDocument { document_id });
	let unload = PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id };
	assert!(!writes(&mut editor, unload.clone()).await);

	// Neither of these is a change to the document
	dispatch(&mut editor, DocumentMessage::ToggleOverlaysVisibility);
	assert!(writes(&mut editor, unload.clone()).await);
	editor.handle_message(DocumentMessage::ToggleSelectedLocked).await;
	assert!(writes(&mut editor, unload.clone()).await);
	dispatch(&mut editor, DocumentMessage::SetRulerOrigin { origin: DVec2::splat(40.) });
	assert!(writes(&mut editor, unload.clone()).await);
	assert!(!writes(&mut editor, unload.clone()).await);

	// A step of history stores the view too, so going back to the one autosaved leaves storage with another
	dispatch(&mut editor, DocumentMessage::ToggleOverlaysVisibility);
	editor
		.active_document_mut()
		.commit_storage_snapshot(&graph_craft::application_io::resource::HashMapResourceStorage::default());
	dispatch(&mut editor, DocumentMessage::ToggleOverlaysVisibility);
	assert!(writes(&mut editor, unload).await);
}

#[tokio::test]
async fn a_view_is_autosaved_once_it_is_no_longer_being_panned() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Pan");
	dispatch(&mut editor, PortfolioMessage::AutoSaveDocument { document_id });

	for _ in 0..3 {
		dispatch(&mut editor, NavigationMessage::CanvasPan { delta: DVec2::new(30., 0.) });
		assert!(!writes(&mut editor, PortfolioMessage::AutoSaveAllDocuments).await);
	}
	assert!(writes(&mut editor, PortfolioMessage::AutoSaveAllDocuments).await);
	assert!(!writes(&mut editor, PortfolioMessage::AutoSaveAllDocuments).await);
	assert!(!writes(&mut editor, PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id }).await);

	let ptz = editor.active_document().document_ptz;
	restart(&mut editor, PersistedState::default());
	assert_eq!(editor.active_document().document_ptz, ptz);
}

#[tokio::test]
async fn unused_resources_being_forgotten_is_autosaved_before_unloading() {
	use graph_craft::application_io::resource::{DataSource, ResourceId};

	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Resources");
	editor.active_document_mut().resources.registry.push_source_back(&ResourceId::new(), DataSource::Embedded);
	for message in [PortfolioMessage::AutoSaveDocument { document_id }, PortfolioMessage::AutoSaveAllDocuments] {
		dispatch(&mut editor, message);
	}

	editor.active_document_mut().garbage_collect_resources();
	assert!(writes(&mut editor, PortfolioMessage::AutoSaveAllDocuments).await);
	assert!(!writes(&mut editor, PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id }).await);
}

#[tokio::test]
async fn unchanged_content_keeps_cursor_and_redo_across_restart() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Undo");
	let network_before = editor.active_document().document_network().clone();
	editor.draw_rect(0., 0., 100., 100.).await;
	dispatch(&mut editor, PortfolioMessage::AutoSaveDocument { document_id: id });
	// Undoing a hot step takes it back instead of moving the cursor
	editor.active_document_mut().retire_storage_interaction();

	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(editor.active_document().document_network(), &network_before);
	assert!(editor.active_document().storage().unwrap().can_redo());
	assert!(editor.active_document().is_auto_saved(), "the rebuild completion autosaves the cursor's network");

	restart(&mut editor, PersistedState::default());

	assert_eq!(editor.active_document().document_network(), &network_before);
	let storage = editor.active_document().storage().expect("storage attached");
	assert!(storage.can_redo(), "reopening identical content must not stage a new interaction");
	assert!(!storage.can_undo());
}

#[tokio::test]
async fn undo_and_redo_availability_follows_the_history() {
	let mut editor = EditorTestUtils::create();
	new_document(&mut editor, "History");
	let availability = |editor: &EditorTestUtils| (editor.active_document().can_undo(), editor.active_document().can_redo());
	assert_eq!(availability(&editor), (false, false), "a new document has nothing to undo or redo");

	editor.draw_rect(0., 0., 100., 100.).await;
	assert_eq!(availability(&editor), (true, false), "drawing makes a step to undo");

	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(availability(&editor), (false, true), "undoing the only step leaves just a step to redo");

	editor.handle_message(DocumentMessage::RenameDocument { new_name: "Renamed".into() }).await;
	assert_eq!(availability(&editor), (true, false), "renaming makes a step to undo in place of the one to redo");
}

#[tokio::test]
async fn renaming_after_undoing_a_history_panel_move_leaves_nothing_to_redo() {
	let mut editor = EditorTestUtils::create();
	new_document(&mut editor, "History");
	editor.draw_rect(0., 0., 100., 100.).await;
	editor.active_document_mut().retire_storage_interaction();
	let first_step = editor.active_document().storage().unwrap().session().head_rev().unwrap();
	editor.draw_rect(200., 0., 300., 100.).await;

	let change = LineChange::MoveHead;
	editor.handle_message(DocumentMessage::ChangeHistoryLine { rev: first_step, change }).await;
	editor.handle_message(DocumentMessage::Undo).await;
	assert!(editor.active_document().can_redo(), "the move can be made again");

	editor.handle_message(DocumentMessage::RenameDocument { new_name: "Renamed".into() }).await;
	assert!(!editor.active_document().can_redo());
}

#[tokio::test]
async fn renaming_a_document_before_it_is_decoded_also_renames_it_in_storage() {
	let mut editor = EditorTestUtils::create();
	let background = new_document(&mut editor, "Background");
	editor.handle_message(DocumentMessage::RenameDocument { new_name: "Old".into() }).await;
	editor.active_document_mut().retire_storage_interaction();
	new_document(&mut editor, "Active");
	let state = portfolio(&editor).persisted_state_snapshot();
	restart(&mut editor, state);
	assert!(portfolio(&editor).document(background).is_none(), "the background document is already decoded");

	let rename = PortfolioMessage::RenameDocument {
		document_id: background,
		new_name: "New".into(),
	};
	editor.handle_message(rename).await;
	editor.handle_message(PortfolioMessage::SelectDocument { document_id: background }).await;

	assert_eq!(editor.active_document().name, "New");
	let stored_name_differs = editor.active_document_mut().adopt_name_from_storage();
	assert!(!stored_name_differs, "joining a session would bring the old name back");
}

#[tokio::test]
async fn closing_removes_the_stored_document() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Closed");
	assert_eq!(stored_ids(&editor).await, vec![id]);

	dispatch(&mut editor, PortfolioMessage::CloseDocument { document_id: id });

	assert!(stored_ids(&editor).await.is_empty());
	restart(&mut editor, PersistedState::default());
	assert!(portfolio(&editor).persisted_state_snapshot().documents.is_empty());
}

#[tokio::test]
async fn unreadable_document_is_reported_and_kept_until_discarded() {
	let mut editor = EditorTestUtils::create();
	let id = DocumentId(7);
	container(&editor, id).await.write("legacy.graphite", b"not a document").await.unwrap();

	restart(&mut editor, PersistedState::default());

	assert!(!portfolio(&editor).documents.contains_key(&id));
	assert!(portfolio(&editor).persisted_state_snapshot().documents.is_empty());
	assert_eq!(stored_ids(&editor).await, vec![id]);

	dispatch(&mut editor, FailedDocumentsMessage::DiscardFailedToLoadDocuments);
	assert!(stored_ids(&editor).await.is_empty());
}

/// Sends a message to the document, returning the file if a save handed one over to be written.
fn send(editor: &mut EditorTestUtils, document_id: DocumentId, message: DocumentMessage) -> Option<Vec<u8>> {
	let responses = dispatch(editor, PortfolioMessage::DocumentPassMessage { document_id, message });
	saved_file(responses)
}

fn saved_file(responses: Vec<FrontendMessage>) -> Option<Vec<u8>> {
	responses.into_iter().find_map(|message| match message {
		FrontendMessage::TriggerSaveDocument { content, .. } => Some(content.to_vec()),
		_ => None,
	})
}

/// Reports the save underway as written, the way the desktop does.
fn finish_save(editor: &mut EditorTestUtils, document_id: DocumentId) -> Option<Vec<u8>> {
	send(editor, document_id, DocumentMessage::SavedDocument { path: Some("Saved.gsd".into()) })
}

#[tokio::test]
async fn a_legacy_file_is_renamed_before_the_document_saves_to_it() {
	let mut editor = EditorTestUtils::create();
	let open = |path: &str| PortfolioMessage::OpenLegacyDocumentFile {
		document_name: None,
		document_path: Some(path.into()),
		document_serialized_content: DocumentMessageHandler::default().serialize_document(),
	};
	let rename = |messages: Vec<FrontendMessage>| {
		messages.into_iter().find_map(|message| match message {
			FrontendMessage::TriggerRenameDocumentFile { document_id, path, new_path } => Some((document_id, path, new_path)),
			_ => None,
		})
	};

	let (document_id, path, new_path) = rename(dispatch(&mut editor, open("folder/Drawing.graphite"))).expect("the file is renamed");
	assert_eq!((path, new_path.clone()), ("folder/Drawing.graphite".into(), "folder/Drawing.gsd".into()));
	assert_eq!(editor.active_document().path, None, "it has no file until then");

	send(&mut editor, document_id, DocumentMessage::FileRenamed { path: new_path.clone() });
	assert_eq!(editor.active_document().path, Some(new_path));

	assert!(rename(dispatch(&mut editor, open("folder/Other.gsd"))).is_none());
	assert_eq!(editor.active_document().path, Some("folder/Other.gsd".into()));

	dispatch(&mut editor, open("folder/Backup.graphite.migrated"));
	assert_eq!(editor.active_document().path, None, "a save would replace the backup");
}

fn rename_first_layer(editor: &mut EditorTestUtils) {
	let layer = editor.active_document().metadata().all_layers().next().unwrap();
	let message = NodeGraphMessage::SetDisplayName {
		node_id: layer.to_node(),
		network_path: Vec::new(),
		alias: "Renamed".into(),
		skip_adding_history_step: false,
	};
	dispatch(editor, message);
}

fn open_file(editor: &mut EditorTestUtils, content: Vec<u8>) {
	let message = PortfolioMessage::OpenDocumentFile {
		document_name: Some("Opened".into()),
		document_path: None,
		content,
		fresh_identity: true,
	};
	dispatch(editor, message);
}

#[tokio::test]
async fn saving_from_the_closing_dialog_closes_only_once_the_file_is_written() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;

	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose).is_some());
	assert!(!portfolio(&editor).document(document_id).unwrap().is_saved(), "the file isn't written yet");

	// Moving the edits into history during the save isn't an edit
	editor.active_document_mut().retire_storage_interaction();

	finish_save(&mut editor, document_id);
	assert!(portfolio(&editor).document(document_id).is_none());
}

#[tokio::test]
async fn saving_from_the_closing_dialog_as_a_download_keeps_the_document_open() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;

	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose).is_some());

	// The web reports a download as saved without a path
	send(&mut editor, document_id, DocumentMessage::SavedDocument { path: None });
	let document = portfolio(&editor).document(document_id).expect("closing would lose the work if the download is canceled");
	assert!(document.is_saved());
}

#[tokio::test]
async fn saving_only_part_of_a_document_from_the_closing_dialog_keeps_it_open() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");

	send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose);
	send(&mut editor, document_id, DocumentMessage::SaveLeftPartOut);
	finish_save(&mut editor, document_id);
	let document = portfolio(&editor).document(document_id).expect("closing would lose what the file left out");
	assert!(!document.is_saved());
}

#[tokio::test]
async fn a_save_requested_during_the_one_that_closes_keeps_the_document_open_for_it() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");

	send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose);
	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentAs).is_none(), "the earlier save isn't done");
	assert!(finish_save(&mut editor, document_id).is_some(), "the second file is still made");
	assert!(portfolio(&editor).document(document_id).is_some());
}

#[tokio::test]
async fn saving_a_background_tab_from_its_closing_dialog_keeps_the_active_one() {
	let mut editor = EditorTestUtils::create();
	let background = new_document(&mut editor, "Background");
	editor.draw_rect(0., 0., 100., 100.).await;
	let active = new_document(&mut editor, "Active");

	assert!(send(&mut editor, background, DocumentMessage::SaveDocumentThenClose).is_some());
	assert!(portfolio(&editor).document(background).is_some(), "the file isn't written yet");

	finish_save(&mut editor, background);
	assert!(portfolio(&editor).document(background).is_none());
	assert_eq!(portfolio(&editor).active_document_id, Some(active));
}

#[tokio::test]
async fn edits_made_during_a_save_stay_unsaved() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;

	send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose);
	editor.draw_rect(200., 0., 300., 100.).await;

	finish_save(&mut editor, document_id);
	let document = portfolio(&editor).document(document_id).expect("closing would lose the later edit");
	assert!(!document.is_saved());
}

#[tokio::test]
async fn a_layer_renamed_during_a_save_stays_unsaved_after_undoing_a_later_edit() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;

	send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose);
	rename_first_layer(&mut editor);
	editor.draw_rect(200., 0., 300., 100.).await;

	finish_save(&mut editor, document_id);
	editor.handle_message(DocumentMessage::Undo).await;
	let document = portfolio(&editor).document(document_id).expect("closing would lose the layer's new name");
	assert!(!document.is_saved());
}

#[tokio::test]
async fn a_document_renamed_during_a_save_stays_open_under_its_new_name() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");

	send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose);
	send(&mut editor, document_id, DocumentMessage::RenameDocument { new_name: "Renamed".into() });

	finish_save(&mut editor, document_id);
	let document = portfolio(&editor).document(document_id).expect("closing would lose the new name");
	assert!(!document.is_saved());
	assert_eq!(document.name, "Renamed");
	assert_eq!(document.path, None);
}

#[tokio::test]
async fn a_document_renamed_back_to_its_stored_name_during_a_save_stays_open() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	let rename = DocumentMessage::RenameDocument { new_name: "Stored".into() };
	send(&mut editor, document_id, rename.clone());

	// The document takes the file's name while its storage keeps the one it had
	send(&mut editor, document_id, DocumentMessage::SaveDocumentAs);
	finish_save(&mut editor, document_id);
	assert_eq!(editor.active_document().name, "Saved");

	send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose);
	send(&mut editor, document_id, rename);
	finish_save(&mut editor, document_id);
	let document = portfolio(&editor).document(document_id).expect("closing would lose the new name");
	assert!(!document.is_saved());
}

#[tokio::test]
async fn canceling_a_save_keeps_a_layer_renamed_meanwhile_unsaved() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;
	send(&mut editor, document_id, DocumentMessage::SaveDocument);
	finish_save(&mut editor, document_id);

	send(&mut editor, document_id, DocumentMessage::SaveDocumentAs);
	rename_first_layer(&mut editor);
	send(&mut editor, document_id, DocumentMessage::SaveEndedWithoutFile { error: None });
	assert!(!editor.active_document().is_saved());
}

#[tokio::test]
async fn a_save_requested_during_another_waits_and_holds_the_latest_edits() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;

	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentAs).is_some());
	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose).is_none(), "the earlier save isn't done");
	editor.draw_rect(200., 0., 300., 100.).await;
	let layers = editor.active_document().metadata().all_layers().count();

	let latest = finish_save(&mut editor, document_id).expect("the waiting save starts once the earlier one is done");
	assert!(portfolio(&editor).document(document_id).is_some(), "only the save that closes should close");

	finish_save(&mut editor, document_id);
	assert!(portfolio(&editor).document(document_id).is_none());

	open_file(&mut editor, latest);
	assert_eq!(editor.active_document().metadata().all_layers().count(), layers);
}

#[tokio::test]
async fn a_canceled_or_failed_save_keeps_the_document_and_lets_it_be_saved_again() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;
	send(&mut editor, document_id, DocumentMessage::SaveDocument);
	finish_save(&mut editor, document_id);
	assert!(portfolio(&editor).document(document_id).unwrap().is_saved());

	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentAs).is_some());
	send(&mut editor, document_id, DocumentMessage::SaveEndedWithoutFile { error: None });
	assert!(portfolio(&editor).document(document_id).unwrap().is_saved(), "canceling leaves the file it was saved to alone");

	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose).is_some());
	send(
		&mut editor,
		document_id,
		DocumentMessage::SaveEndedWithoutFile {
			error: Some("The disk is full".into()),
		},
	);
	let document = portfolio(&editor).document(document_id).expect("a failed save shouldn't close the document");
	assert!(!document.is_saved());

	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocument).is_some());
}

#[tokio::test]
async fn saving_a_document_before_its_storage_opens_waits_for_it() {
	let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(Default::default());
	let document_id = new_document(&mut editor, "Unsaved");
	assert!(send(&mut editor, document_id, DocumentMessage::SaveDocumentThenClose).is_none());

	let mut file = None;
	while let Some(responses) = editor.run_queued_task(&spawner) {
		file = file.or(saved_file(responses));
	}
	assert!(file.is_some());

	finish_save(&mut editor, document_id);
	assert!(portfolio(&editor).document(document_id).is_none());
}

#[tokio::test]
async fn documents_work_from_memory_when_the_store_is_unavailable() {
	let mut editor = EditorTestUtils::create_with_store(Arc::new(UnavailableStore));
	let dialogs = |responses: &[FrontendMessage]| responses.iter().filter(|message| matches!(message, FrontendMessage::DisplayDialog { .. })).count();
	let started = dispatch(&mut editor, PersistentStateMessage::LoadState { state: PersistedState::default() });
	assert_eq!(dialogs(&started), 1, "one notice says documents won't be kept");

	let created = dispatch(&mut editor, PortfolioMessage::NewDocumentWithName { name: "Unstored".into() });
	assert_eq!(dialogs(&created), 0);
	let document_id = portfolio(&editor).active_document_id.unwrap();
	editor.draw_rect(0., 0., 100., 100.).await;
	let layers = |editor: &EditorTestUtils| editor.active_document().metadata().all_layers().count();

	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(layers(&editor), 0, "undo needs no store");
	editor.handle_message(DocumentMessage::Redo).await;
	assert_eq!(layers(&editor), 1, "neither does redo");

	let content = send(&mut editor, document_id, DocumentMessage::SaveDocumentAs).unwrap();
	open_file(&mut editor, content);
	assert_ne!(portfolio(&editor).active_document_id, Some(document_id), "a file opens even if it can't be stored");
	assert_eq!(layers(&editor), 1);
}

#[tokio::test]
async fn saving_includes_an_edit_that_was_not_autosaved_yet() {
	let mut editor = EditorTestUtils::create();
	let document_id = new_document(&mut editor, "Unsaved");
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor.active_document().metadata().all_layers().next().unwrap().to_node();

	// Edits made after their transaction finished wait for the next commit
	editor.active_document_mut().network_interface.set_display_name(&layer, "Renamed".into(), &[]);
	let content = send(&mut editor, document_id, DocumentMessage::SaveDocumentAs).unwrap();

	open_file(&mut editor, content);
	assert_ne!(portfolio(&editor).active_document_id, Some(document_id));
	assert_eq!(editor.active_document().network_interface.display_name(&layer, &[]), "Renamed");
}

#[tokio::test]
async fn restarting_waits_until_no_changes_would_be_lost() {
	async fn restarts(editor: &mut EditorTestUtils) -> bool {
		let messages = editor.handle_message(AppWindowMessage::Restart).await;
		let is_warned = messages
			.iter()
			.any(|message| matches!(message, FrontendMessage::DisplayDialog { title, .. } if title == "Autosave Not Working"));
		let restarts = messages.iter().any(|message| matches!(message, FrontendMessage::WindowRestart));
		assert_ne!(restarts, is_warned);
		restarts
	}

	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	assert!(restarts(&mut editor).await, "the changes are autosaved first");

	let mut editor = EditorTestUtils::create_with_store(Arc::new(UnavailableStore));
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	assert!(!restarts(&mut editor).await, "the changes can't be autosaved");
}
