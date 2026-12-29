//! Several editor windows over one document store and lock manager, with their async work interleaved by a seeded schedule.

use crate::messages::frontend::utility_types::PersistedState;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document_locks::{DocumentLocks, MemoryLockManager};
use crate::messages::portfolio::document_storage_io::document_key;
use crate::messages::portfolio::fonts::FALLBACK_FONT_RESOURCE;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::graph_modification_utils::get_text;
use crate::test_utils::test_prelude::{LayerNodeIdentifier, ModifierKeys, ToolType};
use crate::test_utils::{EditorTestUtils, QueuedSpawner, SteppedLocks, SteppedStore};
use document_container::store::{DocumentStore, MemoryStore};
use graph_craft::application_io::resource::ResourceHash;
use graphene_std::text::Font;
use peer_transport::{MemoryRooms, SessionToken};
use std::collections::HashSet;
use std::sync::Arc;

/// Steps a cap on how long a schedule may run, far above what startup needs.
const MAX_STEPS: usize = 100_000;

struct Window {
	editor: EditorTestUtils,
	spawner: QueuedSpawner,
	lock_holder: u64,
}

impl Window {
	fn portfolio(&self) -> &PortfolioMessageHandler {
		&self.editor.editor.dispatcher.message_handlers.portfolio_message_handler
	}
}

/// A small deterministic generator, so a failing seed replays the same schedule.
struct Schedule(u64);

impl Schedule {
	fn below(&mut self, bound: usize) -> usize {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		(self.0 % bound as u64) as usize
	}
}

/// A previous session's store and its tab list, with saved documents named `names`.
fn previous_session(names: &[&str]) -> (Arc<MemoryStore>, PersistedState) {
	let store = Arc::new(MemoryStore::default());
	let mut editor = EditorTestUtils::create_with_store(store.clone());
	for name in names {
		editor.dispatch(PortfolioMessage::NewDocumentWithName { name: (*name).into() });
		editor.dispatch(DocumentMessage::MarkAsSaved);
	}

	let mut state = editor.editor.dispatcher.message_handlers.portfolio_message_handler.persisted_state_snapshot();
	// Closed normally
	state.opening_document = None;

	(store, state)
}

fn open_windows(store: Arc<MemoryStore>, locks: &MemoryLockManager, count: usize) -> Vec<Window> {
	let stepped = Arc::new(SteppedStore(store));
	let rooms = Arc::new(MemoryRooms::default());
	(0..count)
		.map(|_| {
			let window_locks = locks.window();
			let lock_holder = window_locks.window_id();
			let (editor, spawner) = EditorTestUtils::create_window(stepped.clone(), Arc::new(SteppedLocks(window_locks)), rooms.clone());
			Window { editor, spawner, lock_holder }
		})
		.collect()
}

/// Steps a random runnable task of a random window until every task waits on something that never comes. With `kill`,
/// a random window goes away once that many steps ran, or once nothing is runnable before then.
fn run_schedule(windows: &mut Vec<Window>, seed: u64, mut kill: Option<usize>) {
	let mut schedule = Schedule(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);

	for step in 0..MAX_STEPS {
		let runnable = windows
			.iter()
			.enumerate()
			.filter(|(_, window)| !window.spawner.runnable().is_empty())
			.map(|(index, _)| index)
			.collect::<Vec<_>>();
		if kill.is_some_and(|kill_at| step >= kill_at || runnable.is_empty()) {
			kill = None;
			windows.remove(schedule.below(windows.len()));
			continue;
		}
		if runnable.is_empty() {
			return;
		}

		let window = &mut windows[runnable[schedule.below(runnable.len())]];
		let tasks = window.spawner.runnable();
		let _ = window.editor.step_queued_task(&window.spawner, tasks[schedule.below(tasks.len())]);
	}
	panic!("seed {seed} still had work after {MAX_STEPS} steps");
}

/// Two windows restoring a saved session at once, interleaved by `seed`, with one of them going away after `kill` steps.
fn restore_in_two_windows(seed: u64, kill: Option<usize>) -> (Vec<Window>, PersistedState, MemoryLockManager) {
	graphene_std::uuid::seed_thread_uuids(seed);

	let (store, state) = previous_session(&["A", "B", "C"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);

	for window in &mut windows {
		window.editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	}
	run_schedule(&mut windows, seed, kill);

	(windows, state, locks)
}

/// A decoded document is written by one window, which holds its lock, no lock is held without that, each window's
/// active document is decoded, and every window keeps all saved documents as tabs.
fn assert_documents_shared_out(windows: &[Window], state: &PersistedState, locks: &MemoryLockManager, seed: u64) {
	let saved = state.documents.iter().map(|info| info.id).collect::<HashSet<_>>();
	let holders = locks.holders();
	let mut decoded = HashSet::new();
	for window in windows {
		for &document_id in window.portfolio().documents.keys().filter(|&&id| window.portfolio().writes(id)) {
			assert!(decoded.insert(document_id), "seed {seed}: {document_id:?} is written by two windows");
			assert_eq!(holders.get(&document_id), Some(&window.lock_holder), "seed {seed}: {document_id:?} is decoded without its lock");
		}

		let tabs = window.portfolio().document_ids().collect::<HashSet<_>>();
		assert_eq!(tabs, saved, "seed {seed}: a window lost tabs of documents another window holds");
	}
	let locked = holders.keys().copied().collect::<HashSet<_>>();
	assert_eq!(locked, decoded, "seed {seed}: a window holds the lock of a document it does not write");
	for window in windows {
		let active = window.portfolio().active_document_id;
		assert!(
			active.is_some_and(|id| window.portfolio().documents.contains_key(&id)),
			"seed {seed}: the active document is not decoded"
		);
	}
}

#[tokio::test]
async fn windows_starting_together_decode_only_documents_they_hold() {
	for seed in 0..32 {
		let (windows, state, locks) = restore_in_two_windows(seed, None);
		assert_documents_shared_out(&windows, &state, &locks, seed);
	}
}

#[tokio::test]
async fn the_remaining_window_keeps_the_documents_of_one_that_went_away() {
	for seed in 0..64 {
		let kill_at = Schedule(seed | 1).below(60);
		let (windows, state, locks) = restore_in_two_windows(seed, Some(kill_at));
		assert_eq!(windows.len(), 1);
		assert_documents_shared_out(&windows, &state, &locks, seed);
	}
}

#[tokio::test]
async fn a_seed_replays_the_same_run() {
	let decoded_per_window = |windows: &[Window]| {
		windows
			.iter()
			.map(|window| {
				let mut documents = window.portfolio().documents.keys().copied().collect::<Vec<_>>();
				documents.sort();
				documents
			})
			.collect::<Vec<_>>()
	};

	for seed in 0..8 {
		let (first, ..) = restore_in_two_windows(seed, None);
		let (second, ..) = restore_in_two_windows(seed, None);
		assert_eq!(decoded_per_window(&first), decoded_per_window(&second), "seed {seed} decoded different documents when run again");
	}
}

fn tabs(window: &Window) -> Vec<DocumentId> {
	window.portfolio().document_ids().collect()
}

#[tokio::test]
async fn closing_a_tab_closes_it_in_every_window() {
	let (store, state) = previous_session(&["A", "B"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);

	let (closed, kept) = (state.documents[0].id, state.documents[1].id);
	windows[1].editor.dispatch(PortfolioMessage::CloseDocumentWithConfirmation { document_id: closed });
	run_schedule(&mut windows, 0, None);
	assert_eq!(tabs(&windows[0]), [kept], "the writing window kept the closed tab");
	assert_eq!(tabs(&windows[1]), [kept]);

	let stored = store.list().await.unwrap();
	assert!(!stored.contains(&document_key(closed)), "the closed document stayed stored");
	assert!(stored.contains(&document_key(kept)));
}

/// Polls every window's sessions and runs what that wakes, for a fixed number of rounds.
fn settle(windows: &mut Vec<Window>) {
	settle_with(windows, 0);
}

fn settle_with(windows: &mut Vec<Window>, seed: u64) {
	for round in 0..8 {
		for window in windows.iter_mut() {
			window.editor.dispatch(SyncMessage::Poll);
		}
		run_schedule(windows, seed.wrapping_add(round), None);
	}
}

fn node_count(window: &Window, document_id: DocumentId) -> usize {
	window.portfolio().documents[&document_id].network_interface.document_network().nodes.len()
}

#[tokio::test]
async fn two_windows_edit_a_document_together() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;

	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id });
	settle(&mut windows);
	assert!(windows[1].portfolio().documents.contains_key(&document_id), "the second window did not join");

	windows[1].editor.draw_rect(0., 0., 100., 100.).await;
	settle(&mut windows);
	let after_guest_edit = node_count(&windows[1], document_id);
	assert!(after_guest_edit > 0);
	assert_eq!(node_count(&windows[0], document_id), after_guest_edit, "the guest's edit did not reach the writer");

	windows[0].editor.draw_rect(200., 0., 300., 100.).await;
	settle(&mut windows);
	let after_writer_edit = node_count(&windows[0], document_id);
	assert!(after_writer_edit > after_guest_edit);
	assert_eq!(node_count(&windows[1], document_id), after_writer_edit, "the writer's edit did not reach the guest");
}

/// Two windows sharing a document in which the second has the Text tool editing a layer reading "Before".
async fn editing_text_in_two_windows() -> (Vec<Window>, DocumentId, LayerNodeIdentifier) {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;

	let font: Arc<[u8]> = Arc::from(FALLBACK_FONT_RESOURCE.as_ref());
	for index in 0..2 {
		let hash = ResourceHash::from(font.as_ref());
		windows[index].editor.dispatch(ResourceStorageMessage::Store { data: font.clone() });
		windows[index].editor.dispatch(FontsMessage::ResourceResolved { font: Font::default(), hash });
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id });
	settle(&mut windows);

	windows[1].editor.drag_tool(ToolType::Text, 200., 200., 400., 300., ModifierKeys::empty()).await;
	finish_typing(&mut windows[1], "Before");
	settle(&mut windows);
	let layer = windows[1].editor.get_selected_layer().await.expect("the new text should be selected");
	assert_eq!(text_of(&windows[0], document_id, layer), Some("Before"));

	windows[1].editor.dispatch(TextToolMessage::EditSelected { double_clicked: false });
	windows[1].editor.dispatch(TextToolMessage::UpdateBounds { new_text: "After".into() });
	settle(&mut windows);
	(windows, document_id, layer)
}

fn finish_typing(window: &mut Window, text: &str) {
	window.editor.dispatch(TextToolMessage::TextChange {
		new_text: text.into(),
		is_left_or_right_click: false,
	});
}

fn text_of(window: &Window, document_id: DocumentId, layer: LayerNodeIdentifier) -> Option<&str> {
	let interface = &window.portfolio().documents[&document_id].network_interface;
	interface.document_metadata().layer_exists(layer).then(|| get_text(layer, interface).unwrap().0.as_str())
}

#[tokio::test]
async fn windows_keep_getting_each_others_edits_while_one_types() {
	let (mut windows, document_id, layer) = editing_text_in_two_windows().await;
	assert_eq!(text_of(&windows[0], document_id, layer), Some("Before"), "the other window lost the text being edited");

	let before = node_count(&windows[1], document_id);
	windows[0].editor.draw_rect(0., 0., 100., 100.).await;
	settle(&mut windows);
	assert!(node_count(&windows[1], document_id) > before, "the edit waited for the typing to finish");

	finish_typing(&mut windows[1], "After");
	settle(&mut windows);
	assert_eq!(text_of(&windows[0], document_id, layer), Some("After"));

	windows[1].editor.dispatch(DocumentMessage::Undo);
	settle(&mut windows);
	for window in &windows {
		assert_eq!(text_of(window, document_id, layer), Some("Before"), "one undo should go straight back to the earlier text");
	}
}

#[tokio::test]
async fn new_text_in_a_document_closed_from_another_window_stays_out_of_the_next_document() {
	let (store, state) = previous_session(&["A", "B"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let (closed, kept) = (state.documents[0].id, state.documents[1].id);

	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[0].editor.dispatch(PortfolioMessage::SelectDocument { document_id: closed });
	settle(&mut windows);
	windows[0].editor.drag_tool(ToolType::Text, 200., 200., 400., 300., ModifierKeys::empty()).await;
	windows[0].editor.dispatch(TextToolMessage::UpdateBounds { new_text: "Lake".into() });

	windows[1].editor.dispatch(PortfolioMessage::CloseDocument { document_id: closed });
	settle(&mut windows);
	assert_eq!(windows[0].portfolio().active_document_id, Some(kept));
	finish_typing(&mut windows[0], "Lake");
	settle(&mut windows);
	assert_eq!(node_count(&windows[0], kept), 0, "the text went in the wrong document");
}

#[tokio::test]
async fn deleting_the_layer_someone_is_typing_in_ends_their_typing() {
	let (mut windows, document_id, layer) = editing_text_in_two_windows().await;

	windows[0].editor.dispatch(PortfolioMessage::DocumentPassMessage {
		document_id,
		message: NodeGraphMessage::DeleteNodes {
			node_ids: vec![layer.to_node()],
			delete_children: true,
		}
		.into(),
	});
	settle(&mut windows);
	assert_eq!(text_of(&windows[1], document_id, layer), None, "the deletion waited for the typing to finish");

	let context = OverlayContext::default();
	windows[1].editor.dispatch(TextToolMessage::EditedTextOverlays { context });
	let tools = &windows[1].editor.editor.dispatcher.message_handlers.tool_message_handler;
	assert!(tools.tool_state.tool_data.active_tool().uncommitted_text().is_none());
	finish_typing(&mut windows[1], "After");
	settle(&mut windows);
	assert_eq!(text_of(&windows[0], document_id, layer), None);
}

#[tokio::test]
async fn a_guest_takes_over_and_stores_what_both_windows_drew() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	let document_id = state.documents[0].id;

	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id });
	settle(&mut windows);
	windows[1].editor.draw_rect(0., 0., 100., 100.).await;
	windows[0].editor.draw_rect(200., 0., 300., 100.).await;
	settle(&mut windows);

	windows.remove(0);
	settle(&mut windows);
	assert_eq!(locks.holders().get(&document_id), Some(&windows[0].lock_holder), "the guest did not take the document over");

	windows[0].editor.draw_rect(400., 0., 500., 100.).await;
	settle(&mut windows);
	let drawn = node_count(&windows[0], document_id);
	windows[0].editor.dispatch(PortfolioMessage::AutoSaveDocument { document_id });

	windows.remove(0);
	let mut restarted = open_windows(store, &locks, 1);
	restarted[0].editor.dispatch(PersistentStateMessage::LoadState { state });
	run_schedule(&mut restarted, 0, None);
	assert_eq!(node_count(&restarted[0], document_id), drawn, "the stored document lost edits");
}

#[tokio::test]
async fn the_writer_closing_a_document_closes_it_for_the_guest() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	let document_id = state.documents[0].id;

	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id });
	settle(&mut windows);
	windows[1].editor.draw_rect(0., 0., 100., 100.).await;
	settle(&mut windows);

	windows[0].editor.dispatch(PortfolioMessage::CloseDocument { document_id });
	settle(&mut windows);
	assert!(tabs(&windows[1]).is_empty(), "the guest kept the closed document");
	assert!(!store.list().await.unwrap().contains(&document_key(document_id)), "the closed document stayed stored");
	assert!(!locks.holders().contains_key(&document_id), "a window still holds the closed document");
}

#[tokio::test]
async fn a_window_joining_one_that_took_over_edits_with_it() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 3);
	let document_id = state.documents[0].id;

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	windows[0].editor.draw_rect(0., 0., 100., 100.).await;
	windows[0].editor.draw_rect(200., 0., 300., 100.).await;
	settle(&mut windows);

	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	settle(&mut windows);
	windows.remove(0);
	settle(&mut windows);
	assert!(windows[0].portfolio().writes(document_id), "the guest did not take over");

	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	settle(&mut windows);
	assert_eq!(node_count(&windows[1], document_id), node_count(&windows[0], document_id), "the new guest did not sync");
	let before = node_count(&windows[0], document_id);

	windows[1].editor.handle_message(DocumentMessage::SelectAllLayers).await;
	windows[1].editor.handle_message(DocumentMessage::DeleteSelectedLayers).await;
	settle(&mut windows);
	let after = node_count(&windows[1], document_id);
	assert!(after < before, "the guest did not delete");
	assert_eq!(node_count(&windows[0], document_id), after, "the guest's deletion did not reach the writer");
}

#[tokio::test]
async fn a_guest_deleting_layers_deletes_them_for_the_writer() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	windows[0].editor.draw_rect(0., 0., 100., 100.).await;
	windows[0].editor.draw_rect(200., 0., 300., 100.).await;
	settle(&mut windows);

	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	settle(&mut windows);
	assert_eq!(node_count(&windows[1], document_id), node_count(&windows[0], document_id), "the guest did not sync");
	let before = node_count(&windows[0], document_id);

	windows[1].editor.handle_message(DocumentMessage::SelectAllLayers).await;
	windows[1].editor.handle_message(DocumentMessage::DeleteSelectedLayers).await;
	settle(&mut windows);
	let after = node_count(&windows[1], document_id);
	assert!(after < before, "the guest did not delete");
	assert_eq!(node_count(&windows[0], document_id), after, "the guest's deletion did not reach the writer");
}

#[tokio::test]
async fn a_window_rejoining_during_a_takeover_edits_with_it() {
	for seed in 0..32 {
		rejoin_during_a_takeover(seed).await;
	}
}

async fn rejoin_during_a_takeover(seed: u64) {
	graphene_std::uuid::seed_thread_uuids(seed);
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 3);
	let document_id = state.documents[0].id;

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, seed, None);
	windows[0].editor.draw_rect(0., 0., 100., 100.).await;
	settle_with(&mut windows, seed);
	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle_with(&mut windows, seed);

	windows.remove(0);
	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle_with(&mut windows, seed);
	assert!(windows[0].portfolio().writes(document_id), "seed {seed}: the first guest did not take over");
	let before = node_count(&windows[0], document_id);
	assert_eq!(node_count(&windows[1], document_id), before, "seed {seed}: the new guest did not sync");

	windows[1].editor.handle_message(DocumentMessage::SelectAllLayers).await;
	windows[1].editor.handle_message(DocumentMessage::DeleteSelectedLayers).await;
	settle_with(&mut windows, seed);
	let after = node_count(&windows[1], document_id);
	assert!(after < before, "seed {seed}: the guest did not delete");
	assert_eq!(node_count(&windows[0], document_id), after, "seed {seed}: the guest's deletion did not reach the writer");
}

fn is_shared(window: &Window, document_id: DocumentId) -> bool {
	window.portfolio().documents[&document_id].storage().is_some_and(|storage| storage.is_shared())
}

#[tokio::test]
async fn sharing_takes_the_other_windows_into_the_session() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;

	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id });
	settle(&mut windows);
	assert!(!is_shared(&windows[0], document_id) && !is_shared(&windows[1], document_id), "a local room counts as shared");

	windows[0].editor.dispatch(SyncMessage::Share);
	settle(&mut windows);
	assert!(is_shared(&windows[0], document_id));
	assert!(is_shared(&windows[1], document_id), "the other window stayed behind in the local room");
}

#[tokio::test]
async fn a_window_joining_a_shared_document_is_sent_to_its_session() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	windows[0].editor.dispatch(SyncMessage::Share);
	settle(&mut windows);

	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle(&mut windows);
	assert!(is_shared(&windows[1], document_id), "the joining window waits in the local room nobody hosts");
}

#[tokio::test]
async fn a_join_nobody_answers_gives_up() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);

	// The writer's window is frozen, so none of its tasks run from here on
	let guest = &mut windows[1];
	guest.editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	while guest.editor.run_queued_task(&guest.spawner).is_some() {}
	guest.editor.dispatch(SyncMessage::Poll);
	assert!(guest.portfolio().documents.contains_key(&document_id), "the window did not try to join");

	std::thread::sleep(std::time::Duration::from_millis(1_100));
	guest.editor.dispatch(SyncMessage::Poll);
	while guest.editor.run_queued_task(&guest.spawner).is_some() {}
	assert!(!guest.portfolio().documents.contains_key(&document_id), "the window kept waiting for an answer");
	assert!(guest.portfolio().document_ids().any(|id| id == document_id), "the tab is gone");
}

#[tokio::test]
async fn closing_a_shared_document_closes_it_in_every_window() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	let document_id = state.documents[0].id;

	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	windows[0].editor.dispatch(SyncMessage::Share);
	settle(&mut windows);
	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle(&mut windows);
	assert!(is_shared(&windows[1], document_id));

	windows[0].editor.dispatch(PortfolioMessage::CloseDocumentWithConfirmation { document_id });
	settle(&mut windows);
	assert!(tabs(&windows[1]).is_empty(), "the window in the session kept the closed document");
	assert!(!store.list().await.unwrap().contains(&document_key(document_id)), "the closed document stayed stored");
}

#[tokio::test]
async fn a_tab_selected_while_joining_stays_selected_when_another_document_loads() {
	let (store, mut state) = previous_session(&["X", "Y"]);
	let (held, loaded) = (state.documents[0].id, state.documents[1].id);
	state.current_document = Some(loaded);
	let locks = MemoryLockManager::default();
	let holder = locks.window();
	assert!(futures::executor::block_on(holder.claim(held)));

	let (mut editor, spawner) = EditorTestUtils::create_window(store, Arc::new(locks.window()), Arc::new(MemoryRooms::default()));
	editor.dispatch(PersistentStateMessage::LoadState { state });
	editor.run_queued_task(&spawner);
	editor.dispatch(PortfolioMessage::SelectDocument { document_id: held });
	while editor.run_queued_task(&spawner).is_some() {}

	let portfolio = &editor.editor.dispatcher.message_handlers.portfolio_message_handler;
	assert!(portfolio.documents.contains_key(&loaded));
	assert_eq!(portfolio.active_document_id, Some(held), "the other document's load took the selection");
}

#[tokio::test]
async fn a_document_opened_in_one_window_appears_in_the_others() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}

	windows[0].editor.dispatch(PortfolioMessage::NewDocumentWithName { name: "B".into() });
	settle(&mut windows);
	let opened = windows[0].portfolio().active_document_id().expect("the new document is active");
	assert_eq!(tabs(&windows[1]), tabs(&windows[0]), "the other window did not get the new tab");
	assert_eq!(windows[1].portfolio().active_document_id(), Some(state.documents[0].id), "the other window switched to the new tab");

	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id: opened });
	settle(&mut windows);
	let before = node_count(&windows[0], opened);
	windows[1].editor.draw_rect(0., 0., 100., 100.).await;
	settle(&mut windows);
	assert!(node_count(&windows[1], opened) > before, "the drawing did not land in the new document");
	assert_eq!(
		node_count(&windows[0], opened),
		node_count(&windows[1], opened),
		"the other window does not edit the new document together"
	);
}

#[tokio::test]
async fn moving_a_tab_moves_it_in_every_window() {
	let (store, state) = previous_session(&["A", "B", "C"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}

	windows[1].editor.dispatch(PortfolioMessage::ReorderDocument {
		document_id: state.documents[2].id,
		new_index: 0,
	});
	settle(&mut windows);
	let expected = [state.documents[2].id, state.documents[0].id, state.documents[1].id];
	assert_eq!(tabs(&windows[1]), expected);
	assert_eq!(tabs(&windows[0]), expected, "the other window kept the old order");
}

#[tokio::test]
async fn renaming_a_tab_renames_it_in_every_window() {
	let (store, state) = previous_session(&["A", "B"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	let renamed = state.documents[0].id;
	windows[0].editor.dispatch(PortfolioMessage::SelectDocument { document_id: renamed });
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id: state.documents[1].id });
	settle(&mut windows);

	windows[0].editor.dispatch(PortfolioMessage::RenameDocument {
		document_id: renamed,
		new_name: "Renamed".into(),
	});
	settle(&mut windows);
	let name = |window: &Window| {
		window
			.portfolio()
			.persisted_state_snapshot()
			.documents
			.into_iter()
			.find(|info| info.id == renamed)
			.map(|info| info.name)
	};
	assert_eq!(name(&windows[0]).as_deref(), Some("Renamed"));
	assert_eq!(name(&windows[1]).as_deref(), Some("Renamed"), "the other window kept the old name");
}

#[tokio::test]
async fn a_window_opened_later_gets_the_tabs_opened_before() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);
	windows[0].editor.dispatch(PortfolioMessage::NewDocumentWithName { name: "B".into() });
	settle(&mut windows);

	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle(&mut windows);
	assert_eq!(tabs(&windows[1]), tabs(&windows[0]), "the later window misses a tab its stale tab list lacks");
}

#[tokio::test]
async fn closing_a_loading_document_closes_it_for_a_waiting_window() {
	let (store, state) = previous_session(&["A"]);
	let document_id = state.documents[0].id;

	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	let writer = &mut windows[0];
	writer.editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	writer.editor.run_queued_task(&writer.spawner);
	// The decode claims the document, then waits on the store
	while !locks.holders().contains_key(&document_id) {
		let decode = *writer.spawner.runnable().first().expect("the decode is queued");
		let _ = writer.editor.step_queued_task(&writer.spawner, decode);
	}
	let waiting = &mut windows[1];
	waiting.editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	while waiting.editor.run_queued_task(&waiting.spawner).is_some() {}

	windows[0].editor.dispatch(PortfolioMessage::CloseDocumentWithConfirmation { document_id });
	settle(&mut windows);
	assert!(tabs(&windows[0]).is_empty() && tabs(&windows[1]).is_empty(), "a window kept the closed document");
	assert!(!store.list().await.unwrap().contains(&document_key(document_id)), "the closed document stayed stored");
	assert!(!locks.holders().contains_key(&document_id), "a window still holds the closed document");
}

/// Saves the document from its closing dialog, with its file reported as written.
fn save_then_close(window: &mut Window, document_id: DocumentId) {
	let messages = [DocumentMessage::SaveDocumentThenClose, DocumentMessage::SavedDocument { path: Some("Saved.graphite".into()) }];
	for message in messages {
		window.editor.dispatch(PortfolioMessage::DocumentPassMessage { document_id, message });
		while window.editor.run_queued_task(&window.spawner).is_some() {}
	}
}

#[tokio::test]
async fn saving_from_the_closing_dialog_keeps_a_document_open_in_another_window() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;
	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id });
	settle(&mut windows);

	for index in 0..2 {
		save_then_close(&mut windows[index], document_id);
		settle(&mut windows);
		for window in &windows {
			assert_eq!(tabs(window), [document_id], "closing would lose what the other window hasn't sent, such as text being typed");
		}
	}
}

#[tokio::test]
async fn saving_from_the_closing_dialog_while_joining_keeps_the_document_open() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);
	let document_id = state.documents[0].id;
	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	run_schedule(&mut windows, 0, None);

	// The writer's window hasn't answered yet, so this one holds an empty document
	let guest = &mut windows[1];
	guest.editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	while guest.editor.run_queued_task(&guest.spawner).is_some() {}
	assert!(guest.portfolio().documents.contains_key(&document_id), "the window did not try to join");

	save_then_close(guest, document_id);
	settle(&mut windows);
	for window in &windows {
		assert_eq!(tabs(window), [document_id], "saving an empty document closed the original");
	}
}

#[tokio::test]
async fn saving_or_editing_in_one_window_updates_the_saved_flag_in_every_window() {
	let (store, state) = previous_session(&["A", "B"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 3);
	let (edited, other) = (state.documents[0].id, state.documents[1].id);
	for index in 0..3 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	windows[0].editor.dispatch(PortfolioMessage::SelectDocument { document_id: edited });
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id: edited });
	windows[2].editor.dispatch(PortfolioMessage::SelectDocument { document_id: other });
	settle(&mut windows);
	let saved = |windows: &[Window]| {
		windows
			.iter()
			.map(|window| window.portfolio().persisted_state_snapshot().documents.iter().any(|info| info.id == edited && info.is_saved))
			.collect::<Vec<_>>()
	};

	windows[0].editor.draw_rect(0., 0., 100., 100.).await;
	settle(&mut windows);
	assert_eq!(saved(&windows), [false; 3], "an edit left the document saved in another window");

	windows[0].editor.dispatch(DocumentMessage::MarkAsSaved);
	settle(&mut windows);
	assert_eq!(saved(&windows), [true; 3], "a save left the document unsaved in another window");

	windows[1].editor.draw_rect(0., 0., 50., 50.).await;
	settle(&mut windows);
	assert_eq!(saved(&windows), [false; 3], "a guest's edit left the document saved in another window");
}

#[tokio::test]
async fn opening_a_session_link_again_selects_its_tab() {
	let (store, state) = previous_session(&["A"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	for index in 0..2 {
		windows[index].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
		run_schedule(&mut windows, 0, None);
	}
	let link = SessionToken([7; 16]).to_string();

	windows[0].editor.dispatch(SyncMessage::Join { token: link.clone() });
	settle(&mut windows);
	let joined = windows[0].portfolio().active_document_id().expect("the joined document is active");

	windows[0].editor.dispatch(SyncMessage::Join { token: link.clone() });
	windows[1].editor.dispatch(SyncMessage::Join { token: link });
	settle(&mut windows);
	assert_eq!(tabs(&windows[0]), [state.documents[0].id, joined], "opening the link again added another tab");
	assert_eq!(tabs(&windows[1]), tabs(&windows[0]), "the other window added another tab");
	assert_eq!(windows[1].portfolio().active_document_id(), Some(joined), "the other window did not select the tab");
}

#[tokio::test]
async fn opening_the_link_of_a_document_shared_elsewhere_selects_its_tab() {
	let (store, state) = previous_session(&["A", "B"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store.clone(), &locks, 2);
	let (shared, other) = (state.documents[0].id, state.documents[1].id);
	windows[0].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle(&mut windows);
	windows[0].editor.dispatch(PortfolioMessage::SelectDocument { document_id: other });
	windows[0].editor.dispatch(PortfolioMessage::SelectDocument { document_id: shared });
	settle(&mut windows);
	windows[1].editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	settle(&mut windows);
	windows[1].editor.dispatch(PortfolioMessage::SelectDocument { document_id: other });
	settle(&mut windows);

	windows[0].editor.dispatch(SyncMessage::Share);
	settle(&mut windows);
	let manifest_id = windows[0].portfolio().documents[&shared].storage().expect("the shared document is stored").manifest().document_id;
	let link = SessionToken::for_document(manifest_id).to_string();

	windows[1].editor.dispatch(SyncMessage::Join { token: link });
	settle(&mut windows);
	assert_eq!(tabs(&windows[1]), [shared, other], "opening the link added another tab");
	assert_eq!(windows[1].portfolio().active_document_id(), Some(shared), "opening the link did not select the shared tab");
}
