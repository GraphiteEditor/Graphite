//! Several editor windows over one document store and lock manager, with their async work interleaved by a seeded schedule.

use crate::messages::frontend::utility_types::PersistedState;
use crate::messages::portfolio::document_locks::MemoryLockManager;
use crate::messages::prelude::*;
use crate::test_utils::{EditorTestUtils, QueuedSpawner, SteppedLocks, SteppedStore};
use document_container::store::MemoryStore;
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
	}

	let portfolio = &editor.editor.dispatcher.message_handlers.portfolio_message_handler;
	let mut state = portfolio.persisted_state_snapshot();
	state.documents.iter_mut().for_each(|info| info.is_saved = true);

	(store, state)
}

fn open_windows(store: Arc<MemoryStore>, locks: &MemoryLockManager, count: usize) -> Vec<Window> {
	let stepped = Arc::new(SteppedStore(store));
	(0..count)
		.map(|_| {
			let window_locks = locks.window();
			let lock_holder = window_locks.window_id();
			let (editor, spawner) = EditorTestUtils::create_window(stepped.clone(), Arc::new(SteppedLocks(window_locks)));
			Window { editor, spawner, lock_holder }
		})
		.collect()
}

/// Steps a random queued task of a random window until no window has work left.
fn run_schedule(windows: &mut [Window], seed: u64) {
	let mut schedule = Schedule(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);

	for _ in 0..MAX_STEPS {
		let busy = windows
			.iter()
			.enumerate()
			.filter(|(_, window)| window.spawner.pending() > 0)
			.map(|(index, _)| index)
			.collect::<Vec<_>>();
		if busy.is_empty() {
			return;
		}

		let window = &mut windows[busy[schedule.below(busy.len())]];
		let task = schedule.below(window.spawner.pending());
		let _ = window.editor.step_queued_task(&window.spawner, task);
	}
	panic!("seed {seed} still had work after {MAX_STEPS} steps");
}

/// Two windows restoring a saved session at once, interleaved by `seed`.
fn restore_in_two_windows(seed: u64) -> (Vec<Window>, PersistedState, MemoryLockManager) {
	graphene_std::uuid::seed_thread_uuids(seed);

	let (store, state) = previous_session(&["A", "B", "C"]);
	let locks = MemoryLockManager::default();
	let mut windows = open_windows(store, &locks, 2);

	for window in &mut windows {
		window.editor.dispatch(PersistentStateMessage::LoadState { state: state.clone() });
	}
	run_schedule(&mut windows, seed);

	(windows, state, locks)
}

#[tokio::test]
async fn windows_starting_together_decode_only_documents_they_hold() {
	for seed in 0..32 {
		let (windows, state, locks) = restore_in_two_windows(seed);

		let holders = locks.holders();
		let mut decoded = HashSet::new();
		for window in &windows {
			for &document_id in window.portfolio().documents.keys() {
				assert!(decoded.insert(document_id), "seed {seed}: {document_id:?} is decoded in two windows");
				assert_eq!(holders.get(&document_id), Some(&window.lock_holder), "seed {seed}: {document_id:?} is decoded without its lock");
			}
		}

		let saved = state.documents.iter().map(|info| info.id).collect::<HashSet<_>>();
		assert_eq!(decoded, saved, "seed {seed}: the windows together should decode every saved document");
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
		let (first, ..) = restore_in_two_windows(seed);
		let (second, ..) = restore_in_two_windows(seed);
		assert_eq!(decoded_per_window(&first), decoded_per_window(&second), "seed {seed} decoded different documents when run again");
	}
}
