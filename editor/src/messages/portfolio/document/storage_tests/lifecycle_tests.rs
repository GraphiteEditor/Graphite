//! Document store lifecycle: discovery, session restore, legacy/storage reconciliation, mode changes, and removal.

use crate::messages::frontend::utility_types::{ActiveDocumentState, DocumentAccess, PersistedState};
use crate::messages::portfolio::document_storage_io::document_key;
use crate::messages::prelude::*;
use crate::test_utils::EditorTestUtils;
use document_container::archive::ArchiveFormat;
use document_container::{AnyContainer, AsyncContainer};

fn dispatch(editor: &mut EditorTestUtils, message: impl Into<Message>) -> Vec<FrontendMessage> {
	editor.dispatch(message)
}

fn portfolio(editor: &EditorTestUtils) -> &PortfolioMessageHandler {
	&editor.editor.dispatcher.message_handlers.portfolio_message_handler
}

fn restart(editor: &mut EditorTestUtils, state: PersistedState) {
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
	assert_eq!(portfolio(&editor).documents.len(), 2);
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
async fn web_restore_loads_the_selected_tab_then_only_requested_tabs() {
	use crate::application::{DEFAULT_ENVIRONMENT, Environment, Platform};
	let mut editor = EditorTestUtils::with_environment(Environment {
		platform: Platform::Web,
		..DEFAULT_ENVIRONMENT
	});
	let first = new_document(&mut editor, "First");
	let second = new_document(&mut editor, "Second");
	let active = new_document(&mut editor, "Active");
	editor.portfolio_message_handler_mut().documents.get_mut(&second).unwrap().set_save_state(true);
	dispatch(&mut editor, PortfolioMessage::AutoSaveDocument { document_id: second });
	let mut state = portfolio(&editor).persisted_state_snapshot();
	assert!(state.documents[1].is_saved);
	// A tab list read before another tab stored newer contents still says they're saved
	state.documents[0].is_saved = true;
	restart(&mut editor, state);

	assert_eq!(portfolio(&editor).documents.len(), 1);
	assert_eq!(portfolio(&editor).active_document_id, Some(active));
	let restored = portfolio(&editor).persisted_state_snapshot();
	assert_eq!(restored.documents.iter().map(|info| info.id).collect::<Vec<_>>(), [first, second, active]);

	// Closing an inactive saved tab shouldn't switch away or spend memory decoding it
	dispatch(&mut editor, PortfolioMessage::CloseDocumentWithConfirmation { document_id: second });
	assert_eq!(portfolio(&editor).active_document_id, Some(active));
	assert_eq!(portfolio(&editor).documents.len(), 1);
	assert!(!stored_ids(&editor).await.contains(&second));

	// An unsaved inactive tab's dialog appears without decoding it, which only its Save button needs, going by its storage over the tab list
	let responses = dispatch(&mut editor, PortfolioMessage::CloseDocumentWithConfirmation { document_id: first });
	assert!(
		responses
			.iter()
			.any(|message| matches!(message, FrontendMessage::DisplayDialog { title, .. } if title == "Closing Document"))
	);
	assert_eq!(portfolio(&editor).active_document_id, Some(active));
	assert_eq!(portfolio(&editor).documents.len(), 1);
	assert!(stored_ids(&editor).await.contains(&first));

	let responses = dispatch(&mut editor, PortfolioMessage::SaveDocumentAfterLoading { document_id: first });
	assert_eq!(portfolio(&editor).active_document_id, Some(first));
	assert_eq!(portfolio(&editor).documents.len(), 2);
	assert!(
		responses
			.iter()
			.any(|message| matches!(message, FrontendMessage::TriggerSaveDocument { document_id, .. } if *document_id == first))
	);
}

#[tokio::test]
async fn a_document_held_back_after_a_crash_opens_only_when_asked() {
	use crate::application::{DEFAULT_ENVIRONMENT, Environment, Platform};
	let mut editor = EditorTestUtils::with_environment(Environment {
		platform: Platform::Web,
		..DEFAULT_ENVIRONMENT
	});
	let crashed = new_document(&mut editor, "Crashed");
	let other = new_document(&mut editor, "Other");
	let mut state = portfolio(&editor).persisted_state_snapshot();
	state.current_document = Some(crashed);

	dispatch(&mut editor, PortfolioMessage::DestroyAllDocuments);
	dispatch(&mut editor, PortfolioMessage::HoldBackDocument { document_id: crashed });
	dispatch(&mut editor, PersistentStateMessage::LoadState { state });
	assert_eq!(portfolio(&editor).active_document_id, Some(other), "another document opens in its place");

	let responses = dispatch(&mut editor, PortfolioMessage::SelectDocument { document_id: crashed });
	let held_back = |message: &FrontendMessage| matches!(message, FrontendMessage::UpdateActiveDocument { document_id, state: ActiveDocumentState::HeldBack } if *document_id == crashed);
	assert!(responses.iter().any(held_back));
	assert!(portfolio(&editor).document(crashed).is_none(), "selecting it alone doesn't decode it");

	dispatch(&mut editor, PortfolioMessage::OpenHeldBackDocument { document_id: crashed });
	assert_eq!(portfolio(&editor).active_document_id, Some(crashed));
	assert!(portfolio(&editor).document(crashed).is_some());
}

#[tokio::test]
async fn an_unsaved_tab_closes_without_being_decoded() {
	use crate::application::{DEFAULT_ENVIRONMENT, Environment, Platform};
	let mut editor = EditorTestUtils::with_environment(Environment {
		platform: Platform::Web,
		..DEFAULT_ENVIRONMENT
	});
	let unsaved = new_document(&mut editor, "Unsaved");
	let active = new_document(&mut editor, "Active");
	let mut state = portfolio(&editor).persisted_state_snapshot();
	state.documents[0].is_saved = false;
	restart(&mut editor, state);

	dispatch(&mut editor, PortfolioMessage::CloseDocumentWithConfirmation { document_id: unsaved });
	dispatch(&mut editor, PortfolioMessage::CloseDocument { document_id: unsaved });
	assert_eq!(portfolio(&editor).active_document_id, Some(active));
	assert_eq!(portfolio(&editor).documents.len(), 1);
	assert!(!stored_ids(&editor).await.contains(&unsaved));
}

#[tokio::test]
async fn locked_tabs_follow_the_shared_index_without_becoming_local_documents() {
	let mut editor = EditorTestUtils::create();
	let local = new_document(&mut editor, "Local");
	let mut state = portfolio(&editor).persisted_state_snapshot();
	let mut other = state.documents[0].clone();
	let remote = DocumentId(404);
	other.id = remote;
	other.name = "Remote".into();
	other.is_saved = false;
	state.documents.insert(0, other);
	state.current_document = Some(remote);

	let responses = dispatch(&mut editor, PortfolioMessage::SyncBrowserTabs { state: state.clone() });
	assert!(
		responses
			.iter()
			.any(|message| matches!(message, FrontendMessage::UpdateOpenDocumentsList { open_documents, locked_documents }
		if open_documents == &state.documents && locked_documents == &[remote]))
	);
	assert!(!responses.iter().any(|message| matches!(message, FrontendMessage::TriggerPersistenceWriteState { .. })));
	assert_eq!(portfolio(&editor).active_document_id, Some(local));
	assert_eq!(portfolio(&editor).persisted_state_snapshot().documents.len(), 1);

	dispatch(&mut editor, PortfolioMessage::SelectDocument { document_id: remote });
	assert!(portfolio(&editor).active_document().is_none());
	dispatch(&mut editor, PortfolioMessage::RenameDocument { new_name: "Wrong".into() });
	dispatch(&mut editor, PortfolioMessage::CloseDocumentWithConfirmation { document_id: remote });
	dispatch(&mut editor, PortfolioMessage::CloseDocument { document_id: remote });
	dispatch(&mut editor, PortfolioMessage::AutoSaveAllDocuments);
	assert_eq!(portfolio(&editor).active_document_id, Some(remote));
	assert_eq!(portfolio(&editor).document(local).unwrap().name, "Local");
	assert_eq!(stored_ids(&editor).await, [local]);
	state.documents[0].name = "Renamed".into();
	state.documents.reverse();
	let responses = dispatch(&mut editor, PortfolioMessage::SyncBrowserTabs { state: state.clone() });
	assert!(responses.iter().any(|message| matches!(message, FrontendMessage::UpdateOpenDocumentsList { open_documents, .. }
		if open_documents[1].name == "Renamed")));
	assert_eq!(portfolio(&editor).active_document_id, Some(remote));
	state.documents.pop();
	dispatch(&mut editor, PortfolioMessage::SyncBrowserTabs { state });
	assert_eq!(portfolio(&editor).active_document_id, Some(local));
}

#[tokio::test]
async fn handing_off_and_reclaiming_preserves_the_original_container() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Original");
	editor.draw_rect(0., 0., 80., 50.).await;
	let nodes = editor.active_document().network_interface.document_network().nodes.len();
	let manifest = editor.active_document().storage().unwrap().manifest().document_id;
	let responses = dispatch(
		&mut editor,
		PortfolioMessage::ReleaseDocument {
			document_id: id,
			request: "transfer".into(),
		},
	);
	assert!(responses.iter().any(|m| matches!(m, FrontendMessage::TriggerDocumentAccess { status: DocumentAccess::Indexing, .. })));
	let responses = dispatch(
		&mut editor,
		PortfolioMessage::ReleasingDocumentIndexed {
			document_id: id,
			request: "transfer".into(),
			index_written: true,
		},
	);
	assert!(responses.iter().any(|m| matches!(m, FrontendMessage::TriggerDocumentAccess { status: DocumentAccess::Released, .. })));
	assert!(portfolio(&editor).active_document().is_none());
	assert!(portfolio(&editor).persisted_state_snapshot().documents.is_empty());
	dispatch(&mut editor, PortfolioMessage::CloseAllDocuments);
	assert_eq!(stored_ids(&editor).await, [id]);
	dispatch(
		&mut editor,
		PortfolioMessage::ClaimDocument {
			document_id: id,
			request: "return".into(),
		},
	);
	assert_eq!(portfolio(&editor).active_document_id, Some(id));
	assert_eq!(editor.active_document().name, "Original");
	assert_eq!(editor.active_document().network_interface.document_network().nodes.len(), nodes);
	assert_eq!(editor.active_document().storage().unwrap().manifest().document_id, manifest);
	assert_eq!(stored_ids(&editor).await, [id]);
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
		.any(|message| matches!(message, FrontendMessage::UpdateActiveDocument { document_id, state: ActiveDocumentState::Editable } if *document_id == active));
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
async fn saving_writes_a_zip_archive_with_the_graphite_extension() {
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
	assert_eq!(name, "Saved.graphite");
	assert_eq!(ArchiveFormat::detect(&content), Some(ArchiveFormat::Zip));
}

#[tokio::test]
async fn opening_a_file_moves_its_resources_into_the_resource_storage() {
	use graphene_std::raster::{Color, Image};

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
	editor.create_raster_image(Image::new(2, 2, Color::WHITE), None).await;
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
async fn legacy_wins_over_stale_storage_and_history_is_kept() {
	let mut editor = EditorTestUtils::create();
	let id = new_document(&mut editor, "Changed");
	let container = container(&editor, id).await;
	let before = editor.active_document().serialize_document();
	let network_before = editor.active_document().document_network().clone();
	editor.draw_rect(0., 0., 100., 100.).await;
	dispatch(&mut editor, PortfolioMessage::AutoSaveDocument { document_id: id });
	container.write("legacy.graphite", before.as_bytes()).await.unwrap();

	restart(&mut editor, PersistedState::default());

	assert_eq!(editor.active_document().document_network(), &network_before);
	let storage = editor.active_document().storage().expect("storage attached");
	assert!(storage.can_undo(), "the stale stored state stays reachable as history");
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
