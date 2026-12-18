//! Editor windows of one origin share the document store, so a document may be open in only one of them. A second
//! window would write the same container and rejoin its session as the same peer. A window holds a lock for each
//! open document, and they release when the window goes away.

use super::document::utility_types::misc::DocumentId;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

#[cfg(not(target_family = "wasm"))]
pub type LockFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
#[cfg(target_family = "wasm")]
pub type LockFuture<T> = Pin<Box<dyn Future<Output = T> + 'static>>;

/// One editor window's locks on the documents of a store shared with other windows.
pub trait DocumentLocks: Send + Sync {
	/// Takes the lock on `document_id` unless another window holds it, returning whether this window holds it.
	fn claim(&self, document_id: DocumentId) -> LockFuture<bool>;
	/// Lets other windows claim `document_id`.
	fn release(&self, document_id: DocumentId);
	/// Marks this window as open until it goes away.
	fn hold_tab(&self) -> LockFuture<()>;
	/// Whether another window is open. Locks that cannot tell count one as open.
	fn other_tabs_open(&self) -> LockFuture<bool>;
}

/// The locks of the platform's editor window: Web Locks in a browser, otherwise locks within this process.
pub fn platform_document_locks() -> Arc<dyn DocumentLocks> {
	#[cfg(all(target_family = "wasm", feature = "wasm"))]
	return Arc::new(browser::BrowserLocks);
	#[cfg(not(all(target_family = "wasm", feature = "wasm")))]
	Arc::new(MemoryLockManager::default().window())
}

/// Locks shared by the editor windows of one process. A native editor has a single window, and tests simulate several.
#[derive(Clone, Default)]
pub struct MemoryLockManager {
	state: Arc<Mutex<MemoryLockState>>,
}

#[derive(Default)]
struct MemoryLockState {
	next_window: u64,
	holders: HashMap<DocumentId, u64>,
	open_windows: HashSet<u64>,
}

impl MemoryLockManager {
	/// The locks of a new window.
	pub fn window(&self) -> MemoryLocks {
		let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
		state.next_window += 1;
		MemoryLocks {
			manager: self.clone(),
			window: state.next_window,
		}
	}

	/// Which window holds each document.
	pub fn holders(&self) -> HashMap<DocumentId, u64> {
		self.lock().holders.clone()
	}

	fn lock(&self) -> std::sync::MutexGuard<'_, MemoryLockState> {
		self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
	}
}

/// One window's locks from a [`MemoryLockManager`]. Dropping them releases every lock, like a browser does when the window goes away.
pub struct MemoryLocks {
	manager: MemoryLockManager,
	window: u64,
}

impl MemoryLocks {
	/// Identifies this window in [`MemoryLockManager::holders`].
	pub fn window_id(&self) -> u64 {
		self.window
	}
}

impl DocumentLocks for MemoryLocks {
	fn claim(&self, document_id: DocumentId) -> LockFuture<bool> {
		let (manager, window) = (self.manager.clone(), self.window);
		Box::pin(async move { *manager.lock().holders.entry(document_id).or_insert(window) == window })
	}

	fn release(&self, document_id: DocumentId) {
		let mut state = self.manager.lock();
		if state.holders.get(&document_id) == Some(&self.window) {
			state.holders.remove(&document_id);
		}
	}

	fn hold_tab(&self) -> LockFuture<()> {
		let (manager, window) = (self.manager.clone(), self.window);
		Box::pin(async move {
			manager.lock().open_windows.insert(window);
		})
	}

	fn other_tabs_open(&self) -> LockFuture<bool> {
		let (manager, window) = (self.manager.clone(), self.window);
		Box::pin(async move { manager.lock().open_windows.iter().any(|&open| open != window) })
	}
}

impl Drop for MemoryLocks {
	fn drop(&mut self) {
		let mut state = self.manager.lock();
		state.holders.retain(|_, holder| *holder != self.window);
		state.open_windows.remove(&self.window);
	}
}

#[cfg(all(target_family = "wasm", feature = "wasm"))]
mod browser {
	use super::{DocumentId, DocumentLocks, LockFuture};
	use futures::future::Either;
	use js_sys::Function;
	use std::cell::RefCell;
	use std::collections::HashMap;
	use wasm_bindgen::JsCast;
	use wasm_bindgen::prelude::*;
	use web_sys::{LockInfo, LockManager, LockManagerSnapshot, LockMode, LockOptions};

	const TAB_LOCK: &str = "graphite-open-tab";

	thread_local! {
		static HELD: RefCell<HashMap<DocumentId, Function>> = RefCell::default();
	}

	/// Web Locks, which the browser releases when the tab goes away.
	pub struct BrowserLocks;

	impl DocumentLocks for BrowserLocks {
		fn claim(&self, document_id: DocumentId) -> LockFuture<bool> {
			Box::pin(claim(document_id))
		}

		fn release(&self, document_id: DocumentId) {
			release(document_id);
		}

		fn hold_tab(&self) -> LockFuture<()> {
			Box::pin(hold_tab())
		}

		fn other_tabs_open(&self) -> LockFuture<bool> {
			Box::pin(other_tabs_open())
		}
	}

	fn lock_manager() -> Option<LockManager> {
		let navigator = web_sys::window()?.navigator();
		js_sys::Reflect::has(&navigator, &JsValue::from_str("locks")).unwrap_or(false).then(|| navigator.locks())
	}

	/// Requests a lock, returning the function that releases it once granted.
	async fn request(locks: &LockManager, name: &str, options: &LockOptions) -> Option<Function> {
		let (sender, receiver) = futures::channel::oneshot::channel();
		let callback = Closure::once_into_js(move |lock: JsValue| {
			if lock.is_null() {
				let _ = sender.send(None);
				return js_sys::Promise::resolve(&JsValue::UNDEFINED);
			}
			// A granted lock is held until the returned promise settles
			let mut release = None;
			let held = js_sys::Promise::new(&mut |resolve, _| release = Some(resolve));
			let _ = sender.send(release);
			held
		});
		let request = wasm_bindgen_futures::JsFuture::from(locks.request_with_options(name, options, callback.unchecked_ref()));

		// A request that fails never runs the callback, and another tab may hold the lock
		match futures::future::select(receiver, request).await {
			Either::Left((release, _)) => release.ok().flatten(),
			Either::Right(_) => None,
		}
	}

	/// A browser without Web Locks cannot tell whether another tab holds the document, so this tab holds it.
	async fn claim(document_id: DocumentId) -> bool {
		if HELD.with_borrow(|held| held.contains_key(&document_id)) {
			return true;
		}
		let Some(locks) = lock_manager() else { return true };
		let options = LockOptions::new();
		options.set_if_available(true);
		let Some(release) = request(&locks, &format!("graphite-document-{:016x}", document_id.0), &options).await else {
			return false;
		};
		HELD.with_borrow_mut(|held| held.insert(document_id, release));
		true
	}

	fn release(document_id: DocumentId) {
		if let Some(release) = HELD.with_borrow_mut(|held| held.remove(&document_id)) {
			let _ = release.call0(&JsValue::UNDEFINED);
		}
	}

	async fn hold_tab() {
		let Some(locks) = lock_manager() else { return };
		let options = LockOptions::new();
		options.set_mode(LockMode::Shared);
		request(&locks, TAB_LOCK, &options).await;
	}

	async fn other_tabs_open() -> bool {
		let Some(locks) = lock_manager() else { return true };
		let Ok(snapshot) = wasm_bindgen_futures::JsFuture::from(locks.query()).await else { return true };
		let snapshot: LockManagerSnapshot = snapshot.unchecked_into();
		let Some(held) = snapshot.get_held() else { return true };
		held.iter().filter(|lock| lock.unchecked_ref::<LockInfo>().get_name().as_deref() == Some(TAB_LOCK)).count() > 1
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_document_has_one_holder_until_its_window_goes_away() {
		let manager = MemoryLockManager::default();
		let first = manager.window();
		let second = manager.window();
		let document = DocumentId(1);

		assert!(futures::executor::block_on(first.claim(document)));
		assert!(futures::executor::block_on(first.claim(document)), "claiming again keeps the lock");
		assert!(!futures::executor::block_on(second.claim(document)));

		drop(first);
		assert!(futures::executor::block_on(second.claim(document)));
	}

	#[test]
	fn other_windows_count_only_while_open() {
		let manager = MemoryLockManager::default();
		let first = manager.window();
		futures::executor::block_on(first.hold_tab());
		assert!(!futures::executor::block_on(first.other_tabs_open()));

		let second = manager.window();
		futures::executor::block_on(second.hold_tab());
		assert!(futures::executor::block_on(first.other_tabs_open()));

		drop(second);
		assert!(!futures::executor::block_on(first.other_tabs_open()));
	}
}
