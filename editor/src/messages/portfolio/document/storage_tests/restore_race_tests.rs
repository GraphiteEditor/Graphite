//! Restoring and closing tabs, with async completions interleaved by hand.

use crate::messages::dialog::simple_dialogs::CrashedDocumentDialog;
use crate::messages::frontend::utility_types::PersistedState;
use crate::messages::layout::utility_types::layout_widget::DialogLayoutHolder;
use crate::messages::portfolio::document_locks::MemoryLockManager;
use crate::messages::portfolio::document_storage_io::document_key;
use crate::messages::prelude::*;
use crate::test_utils::{EditorTestUtils, QueuedSpawner};
use document_container::store::{DocumentStore, MemoryStore};
use peer_transport::{MemoryRooms, SessionToken};
use std::sync::Arc;

fn portfolio(editor: &EditorTestUtils) -> &PortfolioMessageHandler {
	&editor.editor.dispatcher.message_handlers.portfolio_message_handler
}

fn new_document(editor: &mut EditorTestUtils, name: &str) -> DocumentId {
	editor.dispatch(PortfolioMessage::NewDocumentWithName { name: name.into() });
	portfolio(editor).active_document_id.unwrap()
}

/// A previous session with saved documents named `names`, selecting the one at `selected`.
fn previous_session(names: &[&str], selected: usize) -> (Arc<MemoryStore>, PersistedState, Vec<DocumentId>) {
	let store = Arc::new(MemoryStore::default());
	let mut editor = EditorTestUtils::create_with_store(store.clone());
	let ids = names
		.iter()
		.map(|name| {
			let document_id = new_document(&mut editor, name);
			editor.dispatch(DocumentMessage::MarkAsSaved);
			document_id
		})
		.collect::<Vec<_>>();

	let mut state = portfolio(&editor).persisted_state_snapshot();
	state.current_document = Some(ids[selected]);
	// Closed normally
	state.opening_document = None;

	(store, state, ids)
}

/// Restarts over `store` and stops once the stored documents are listed, before any of them finished loading.
fn restart_until_listed(store: Arc<MemoryStore>, state: PersistedState) -> (EditorTestUtils, QueuedSpawner) {
	let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(store);
	editor.dispatch(PersistentStateMessage::LoadState { state });

	assert_eq!(spawner.pending(), 1, "only the store listing should be queued");
	editor.run_queued_task(&spawner);

	(editor, spawner)
}

fn run_all(editor: &mut EditorTestUtils, spawner: &QueuedSpawner) {
	while editor.run_queued_task(spawner).is_some() {}
}

#[tokio::test]
async fn selecting_a_loading_document_activates_it_once_loaded() {
	let (store, state, ids) = previous_session(&["A", "B"], 0);
	let (mut editor, spawner) = restart_until_listed(store, state);

	editor.dispatch(PortfolioMessage::SelectDocument { document_id: ids[1] });
	run_all(&mut editor, &spawner);

	let portfolio = portfolio(&editor);
	assert_eq!(portfolio.active_document_id, Some(ids[1]));
	assert!(portfolio.documents[&ids[1]].is_loaded, "the selected document never ran its activation");
}

#[tokio::test]
async fn closing_an_inactive_tab_keeps_the_selection() {
	let mut editor = EditorTestUtils::create();
	let a = new_document(&mut editor, "A");
	let b = new_document(&mut editor, "B");
	new_document(&mut editor, "C");
	editor.dispatch(PortfolioMessage::SelectDocument { document_id: a });

	editor.dispatch(PortfolioMessage::CloseDocument { document_id: b });

	assert_eq!(portfolio(&editor).active_document_id, Some(a));
}

#[tokio::test]
async fn closing_the_restore_target_while_it_loads_selects_another_tab() {
	let (store, state, ids) = previous_session(&["A", "B"], 1);
	let (mut editor, spawner) = restart_until_listed(store, state);

	editor.dispatch(PortfolioMessage::CloseDocument { document_id: ids[1] });
	run_all(&mut editor, &spawner);

	let portfolio = portfolio(&editor);
	assert_eq!(portfolio.document_ids().collect::<Vec<_>>(), vec![ids[0]]);
	assert_eq!(portfolio.active_document_id, Some(ids[0]), "a tab remains but none is active");
	assert!(portfolio.documents.contains_key(&ids[0]), "the remaining tab was not decoded");
}

#[tokio::test]
async fn a_background_restore_leaves_the_active_document_alone() {
	let (store, mut state, ids) = previous_session(&["A", "B"], 0);
	state.documents[1].session_token = Some("graphite-shared".into());
	let (mut editor, spawner) = restart_until_listed(store, state);
	editor.run_queued_task(&spawner);
	assert_eq!(portfolio(&editor).active_document_id, Some(ids[0]));
	assert!(!portfolio(&editor).documents.contains_key(&ids[1]), "the shared document decoded alongside the selected one");
	editor.dispatch(DocumentMessage::GraphViewOverlay { open: true });

	run_all(&mut editor, &spawner);

	let portfolio = portfolio(&editor);
	assert_eq!(portfolio.active_document_id, Some(ids[0]));
	assert!(portfolio.documents.contains_key(&ids[1]), "the shared document was not restored");
	assert!(portfolio.documents[&ids[0]].is_graph_overlay_open(), "the late restore closed the active document's node graph");
}

#[tokio::test]
async fn restoring_never_writes_a_session_without_its_documents_or_selection() {
	let (store, state, ids) = previous_session(&["A", "B"], 1);
	let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(store);

	let mut responses = editor.dispatch(PersistentStateMessage::LoadState { state });
	while let Some(more) = editor.run_queued_task(&spawner) {
		responses.extend(more);
	}

	let written = responses
		.iter()
		.filter_map(|message| match message {
			FrontendMessage::TriggerPersistenceWriteState { state } => Some((state.documents.len(), state.current_document)),
			_ => None,
		})
		.collect::<Vec<_>>();
	assert!(!written.is_empty());
	assert!(
		written.iter().all(|&written| written == (ids.len(), Some(ids[1]))),
		"writes during the restore dropped documents or the selection: {written:?}"
	);
}

#[tokio::test]
async fn a_failed_store_listing_never_writes_the_session() {
	let (store, state, _) = previous_session(&["A", "B"], 1);
	let (mut editor, _spawner) = EditorTestUtils::create_with_queued_tasks(store);
	editor.dispatch(PersistentStateMessage::LoadState { state });

	let mut responses = editor.dispatch(PortfolioMessage::StoredDocumentsListed { document_ids: None, held: Vec::new() });
	responses.extend(editor.dispatch(PortfolioMessage::NewDocumentWithName { name: "New".into() }));

	let writes = responses.iter().filter(|message| matches!(message, FrontendMessage::TriggerPersistenceWriteState { .. })).count();
	assert_eq!(writes, 0, "the session was written without knowing its documents");
}

#[tokio::test]
async fn a_file_opened_during_discovery_is_not_restored_from_its_folder() {
	let (store, state, _) = previous_session(&["A"], 0);
	let content = {
		let mut editor = EditorTestUtils::create();
		new_document(&mut editor, "Saved");
		let saved = editor.dispatch(DocumentMessage::SaveDocumentAs);
		saved
			.into_iter()
			.find_map(|message| match message {
				FrontendMessage::TriggerSaveDocument { content, .. } => Some(content.to_vec()),
				_ => None,
			})
			.expect("the save is sent to the frontend")
	};
	let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(store.clone());

	// The listing runs while the file open has created its folder but not yet reported back
	editor.dispatch(PersistentStateMessage::LoadState { state });
	editor.dispatch(PortfolioMessage::OpenDocumentFile {
		document_name: Some("Opened".into()),
		document_path: None,
		content,
		fresh_identity: true,
	});
	let opened = portfolio(&editor).opening_files().next().unwrap();
	store.open(document_key(opened)).await.unwrap();
	editor.run_queued_task(&spawner);
	assert!(!portfolio(&editor).document_ids().any(|id| id == opened), "discovery adopted the folder of the file being opened");

	run_all(&mut editor, &spawner);

	let portfolio = portfolio(&editor);
	assert!(portfolio.documents.contains_key(&opened));
	assert_eq!(portfolio.document_ids().filter(|&id| id == opened).count(), 1);
	assert!(store.list().await.unwrap().contains(&document_key(opened)), "the open document lost its folder");
}

#[tokio::test]
async fn restoring_decodes_the_selected_document_then_the_shared_ones() {
	let (store, mut state, ids) = previous_session(&["A", "B", "C", "D"], 2);
	state.documents[3].session_token = Some("graphite-shared".into());
	let (mut editor, spawner) = restart_until_listed(store, state);

	let mut load_order = Vec::new();
	while editor.run_queued_task(&spawner).is_some() {
		let loaded = portfolio(&editor).documents.keys().copied().filter(|id| !load_order.contains(id)).collect::<Vec<_>>();
		load_order.extend(loaded);
	}

	assert_eq!(load_order, vec![ids[2], ids[3]]);
}

#[tokio::test]
async fn the_latest_selection_decodes_next_while_another_decodes() {
	let (store, state, ids) = previous_session(&["A", "B", "C"], 0);
	let (mut editor, spawner) = restart_until_listed(store, state);

	let queued = spawner.pending();
	editor.dispatch(PortfolioMessage::SelectDocument { document_id: ids[1] });
	editor.dispatch(PortfolioMessage::SelectDocument { document_id: ids[2] });
	assert_eq!(spawner.pending(), queued, "a selection started a second decode");
	run_all(&mut editor, &spawner);

	let portfolio = portfolio(&editor);
	assert_eq!(portfolio.active_document_id, Some(ids[2]));
	assert!(portfolio.documents.contains_key(&ids[2]));
	assert!(!portfolio.documents.contains_key(&ids[1]), "a superseded selection was decoded");
}

#[tokio::test]
async fn closing_an_unsaved_loading_document_asks_first() {
	let (store, mut state, ids) = previous_session(&["A", "B"], 0);
	state.documents[1].is_saved = false;
	let (mut editor, _spawner) = restart_until_listed(store, state);

	let responses = editor.dispatch(PortfolioMessage::CloseDocumentWithConfirmation { document_id: ids[1] });

	assert!(
		responses.iter().any(|message| matches!(message, FrontendMessage::DisplayDialog { .. })),
		"closing skipped the unsaved changes prompt"
	);
	assert!(portfolio(&editor).document_ids().any(|id| id == ids[1]), "the unsaved document was closed without asking");
}

#[tokio::test]
async fn a_removal_cut_short_is_finished_instead_of_restored() {
	let (store, state, ids) = previous_session(&["A", "B"], 0);
	store.begin_removal(document_key(ids[1])).await.unwrap();

	let (mut editor, spawner) = restart_until_listed(store.clone(), state);
	run_all(&mut editor, &spawner);

	assert!(!portfolio(&editor).document_ids().any(|id| id == ids[1]));
	assert!(store.list_removing().await.unwrap().is_empty());
	assert!(store.open_existing(document_key(ids[1])).await.unwrap().is_none());
}

#[tokio::test]
async fn closing_a_document_waiting_to_decode_removes_it() {
	let (store, state, ids) = previous_session(&["A", "B"], 0);
	let locks = MemoryLockManager::default();
	let (mut editor, spawner) = EditorTestUtils::create_window(store.clone(), Arc::new(locks.window()), Arc::new(MemoryRooms::default()));
	editor.dispatch(PersistentStateMessage::LoadState { state });
	editor.run_queued_task(&spawner);

	editor.dispatch(PortfolioMessage::CloseDocumentWithConfirmation { document_id: ids[0] });
	run_all(&mut editor, &spawner);
	assert!(!locks.holders().contains_key(&ids[0]));
	assert!(store.open_existing(document_key(ids[0])).await.unwrap().is_none(), "the load brought the folder back");
}

#[tokio::test]
async fn closing_a_shared_document_waiting_to_decode_releases_and_removes_it() {
	let (store, mut state, ids) = previous_session(&["A", "B"], 0);
	state.documents[1].session_token = Some("graphite-shared".into());
	let locks = MemoryLockManager::default();
	let (mut editor, spawner) = EditorTestUtils::create_window(store.clone(), Arc::new(locks.window()), Arc::new(MemoryRooms::default()));
	editor.dispatch(PersistentStateMessage::LoadState { state });
	editor.run_queued_task(&spawner);
	assert!(locks.holders().contains_key(&ids[1]), "the shared document lost its claim before decoding");

	editor.dispatch(PortfolioMessage::CloseDocumentWithConfirmation { document_id: ids[1] });
	run_all(&mut editor, &spawner);
	assert!(!locks.holders().contains_key(&ids[1]), "the closed document stayed claimed");
	assert!(store.open_existing(document_key(ids[1])).await.unwrap().is_none(), "the closed document stayed stored");
	assert!(store.list_removing().await.unwrap().is_empty(), "the removal was left unfinished");
}

async fn restored_saved_flag(record: Option<&str>) -> bool {
	use crate::messages::portfolio::document_storage_io::SAVED_STATE_PATH;
	use document_container::AsyncContainer;

	let (store, state, ids) = previous_session(&["A"], 0);
	let container = store.open_existing(document_key(ids[0])).await.unwrap().unwrap();
	match record {
		Some(record) => container.write(SAVED_STATE_PATH, record.as_bytes()).await.unwrap(),
		None => container.remove(SAVED_STATE_PATH).await.unwrap(),
	}

	let (mut editor, spawner) = restart_until_listed(store, state);
	run_all(&mut editor, &spawner);
	portfolio(&editor).documents[&ids[0]].is_saved()
}

#[tokio::test]
async fn a_saved_document_restores_as_saved() {
	let (store, state, ids) = previous_session(&["A"], 0);
	let (mut editor, spawner) = restart_until_listed(store, state);
	run_all(&mut editor, &spawner);
	assert!(portfolio(&editor).documents[&ids[0]].is_saved());
}

#[tokio::test]
async fn the_stored_record_overrules_a_tab_list_that_says_saved() {
	assert!(!restored_saved_flag(Some("unsaved")).await);
	assert!(!restored_saved_flag(None).await, "a document without a record restored as saved");
}

#[tokio::test]
async fn a_document_still_joining_rejoins_its_session_after_a_restart() {
	let store = Arc::new(MemoryStore::default());
	let mut editor = EditorTestUtils::create_with_store(store.clone());
	let token = SessionToken([7; 16]).to_string();
	editor.dispatch(SyncMessage::Join { token: token.clone() });
	let state = portfolio(&editor).persisted_state_snapshot();
	assert_eq!(state.documents[0].session_token.as_deref(), Some(token.as_str()));

	let (mut editor, spawner) = restart_until_listed(store, state);
	run_all(&mut editor, &spawner);

	let restored = portfolio(&editor).persisted_state_snapshot();
	assert_eq!(restored.documents[0].session_token.as_deref(), Some(token.as_str()), "the restored document joined a room of its own");
}

fn shows_crash_dialog(responses: &[FrontendMessage]) -> bool {
	responses
		.iter()
		.any(|message| matches!(message, FrontendMessage::DisplayDialog { title, .. } if title == CrashedDocumentDialog::TITLE))
}

fn last_written_state(responses: &[FrontendMessage]) -> Option<&PersistedState> {
	responses.iter().rev().find_map(|message| match message {
		FrontendMessage::TriggerPersistenceWriteState { state } => Some(state),
		_ => None,
	})
}

#[tokio::test]
async fn the_session_names_the_document_being_opened_before_reading_it() {
	let (store, state, ids) = previous_session(&["A", "B"], 1);
	let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(store);
	editor.dispatch(PersistentStateMessage::LoadState { state });

	let listed = editor.run_queued_task(&spawner).unwrap();

	assert!(!portfolio(&editor).documents.contains_key(&ids[1]), "the document was already read");
	assert_eq!(last_written_state(&listed).unwrap().opening_document, Some(ids[1]));
}

#[tokio::test]
async fn a_document_that_crashed_the_last_session_stays_closed_until_tried_again() {
	let (store, mut state, ids) = previous_session(&["A", "B", "C"], 1);
	state.opening_document = Some(ids[1]);
	let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(store);

	let mut responses = editor.dispatch(PersistentStateMessage::LoadState { state });
	while let Some(more) = editor.run_queued_task(&spawner) {
		responses.extend(more);
	}
	assert!(shows_crash_dialog(&responses));
	assert_eq!(portfolio(&editor).active_document_id, Some(ids[0]), "another document opens in its place");
	assert_eq!(portfolio(&editor).document_ids().collect::<Vec<_>>(), ids, "its tab is kept");
	assert_eq!(last_written_state(&responses).unwrap().crashed_documents, vec![ids[1]], "the next launch leaves it closed too");

	// Its tab only explains why it's closed, and switching tabs passes over it
	assert!(shows_crash_dialog(&editor.dispatch(PortfolioMessage::SelectDocument { document_id: ids[1] })));
	assert_eq!(portfolio(&editor).active_document_id, Some(ids[0]));
	editor.dispatch(PortfolioMessage::NextDocument);
	run_all(&mut editor, &spawner);
	assert_eq!(portfolio(&editor).active_document_id, Some(ids[2]));

	editor.dispatch(PortfolioMessage::OpenCrashedDocument { document_id: ids[1] });
	run_all(&mut editor, &spawner);
	assert_eq!(portfolio(&editor).active_document_id, Some(ids[1]));
	assert!(portfolio(&editor).documents.contains_key(&ids[1]));
}

#[tokio::test]
async fn a_session_with_only_a_crashed_document_opens_nothing() {
	let (store, mut state, ids) = previous_session(&["A"], 0);
	state.opening_document = Some(ids[0]);
	let (mut editor, spawner) = restart_until_listed(store, state);
	run_all(&mut editor, &spawner);

	assert_eq!(portfolio(&editor).active_document_id, None);
	assert!(portfolio(&editor).documents.is_empty());

	// New work can start beside it, and closing that leaves it closed
	let new = new_document(&mut editor, "New");
	editor.dispatch(PortfolioMessage::CloseDocument { document_id: new });
	run_all(&mut editor, &spawner);
	assert_eq!(portfolio(&editor).active_document_id, None);
}
