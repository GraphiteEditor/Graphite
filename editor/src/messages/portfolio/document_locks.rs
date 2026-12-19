//! Editor windows of one origin share the document store, so only one of them may write a document. A second writer
//! would write the same container and rejoin its session as the same peer. A window holds a lock for each document it
//! writes, and they release when the window goes away. Other windows wait for the lock to take the document over.

use super::document::utility_types::misc::DocumentId;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

#[cfg(not(target_family = "wasm"))]
pub type LockFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
#[cfg(target_family = "wasm")]
pub type LockFuture<T> = Pin<Box<dyn Future<Output = T> + 'static>>;

/// One editor window's locks on the documents of a store shared with other windows.
pub trait DocumentLocks: Send + Sync {
	/// Takes the lock on `document_id` unless another window holds it, returning whether this window holds it.
	fn claim(&self, document_id: DocumentId) -> LockFuture<bool>;
	/// Waits until no other window holds `document_id` and takes its lock, returning whether this window holds it.
	fn claim_when_free(&self, document_id: DocumentId) -> LockFuture<bool>;
	/// Stops waiting for `document_id`, so the window holding it no longer counts this one as waiting.
	fn abandon_claim(&self, document_id: DocumentId);
	/// Lets other windows claim `document_id`.
	fn release(&self, document_id: DocumentId);
	/// Marks this window as open until it goes away.
	fn hold_tab(&self) -> LockFuture<()>;
	/// Whether another window is open. Locks that cannot tell count one as open.
	fn other_tabs_open(&self) -> LockFuture<bool>;
	/// Whether another window waits to take `document_id` over, asked by the window holding it. A query that fails
	/// counts one as waiting.
	fn others_waiting(&self, document_id: DocumentId) -> LockFuture<bool>;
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
	/// Waiting claims of each document as `(window, claim, waker)`, granted in order like Web Locks.
	waiting: HashMap<DocumentId, VecDeque<(u64, u64, Waker)>>,
	/// Waiting claims granted the lock but not polled since.
	granted: HashSet<u64>,
	next_claim: u64,
	open_windows: HashSet<u64>,
}

impl MemoryLockState {
	/// Frees the locks `window` holds that `released` selects and grants each to the window waiting longest for it,
	/// returning the wakers of the windows granted one.
	fn release_where(&mut self, window: u64, mut released: impl FnMut(DocumentId) -> bool) -> Vec<Waker> {
		let freed = self
			.holders
			.iter()
			.filter(|&(&document_id, &holder)| holder == window && released(document_id))
			.map(|(&document_id, _)| document_id)
			.collect::<Vec<_>>();
		freed
			.into_iter()
			.filter_map(|document_id| {
				self.holders.remove(&document_id);
				let (next, claim, waker) = self.waiting.get_mut(&document_id)?.pop_front()?;
				self.holders.insert(document_id, next);
				self.granted.insert(claim);
				Some(waker)
			})
			.collect()
	}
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

	fn claim_when_free(&self, document_id: DocumentId) -> LockFuture<bool> {
		Box::pin(WaitingClaim {
			manager: self.manager.clone(),
			window: self.window,
			document_id,
			claim: None,
		})
	}

	fn abandon_claim(&self, document_id: DocumentId) {
		if let Some(queue) = self.manager.lock().waiting.get_mut(&document_id) {
			queue.retain(|&(waiting, _, _)| waiting != self.window);
		}
	}

	fn release(&self, document_id: DocumentId) {
		let waiting = self.manager.lock().release_where(self.window, |released| released == document_id);
		waiting.into_iter().for_each(Waker::wake);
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

	fn others_waiting(&self, document_id: DocumentId) -> LockFuture<bool> {
		let (manager, window) = (self.manager.clone(), self.window);
		Box::pin(async move {
			let state = manager.lock();
			state.waiting.get(&document_id).is_some_and(|queue| queue.iter().any(|&(waiting, _, _)| waiting != window))
		})
	}
}

/// A claim waiting in line for a lock. Dropping it leaves the line, and gives the lock back if it was granted meanwhile.
struct WaitingClaim {
	manager: MemoryLockManager,
	window: u64,
	document_id: DocumentId,
	claim: Option<u64>,
}

impl Future for WaitingClaim {
	type Output = bool;

	fn poll(mut self: Pin<&mut Self>, context: &mut std::task::Context<'_>) -> Poll<bool> {
		let manager = self.manager.clone();
		let mut state = manager.lock();
		if let Some(claim) = self.claim
			&& state.granted.remove(&claim)
		{
			self.claim = None;
			return Poll::Ready(true);
		}
		if self.claim.is_none() && *state.holders.entry(self.document_id).or_insert(self.window) == self.window {
			return Poll::Ready(true);
		}

		match self.claim {
			// Gone from the line without a grant means abandoned, so it waits for good
			Some(claim) => {
				let queued = state.waiting.get_mut(&self.document_id).and_then(|queue| queue.iter_mut().find(|(_, waiting, _)| *waiting == claim));
				if let Some((_, _, waker)) = queued {
					waker.clone_from(context.waker());
				}
			}
			None => {
				state.next_claim += 1;
				let claim = state.next_claim;
				state.waiting.entry(self.document_id).or_default().push_back((self.window, claim, context.waker().clone()));
				self.claim = Some(claim);
			}
		}
		Poll::Pending
	}
}

impl Drop for WaitingClaim {
	fn drop(&mut self) {
		let Some(claim) = self.claim else { return };
		let waiting = {
			let mut state = self.manager.lock();
			if let Some(queue) = state.waiting.get_mut(&self.document_id) {
				queue.retain(|(_, waiting, _)| *waiting != claim);
			}
			match state.granted.remove(&claim) {
				true => state.release_where(self.window, |released| released == self.document_id),
				false => Vec::new(),
			}
		};
		waiting.into_iter().for_each(Waker::wake);
	}
}

impl Drop for MemoryLocks {
	fn drop(&mut self) {
		let waiting = {
			let mut state = self.manager.lock();
			state.open_windows.remove(&self.window);
			state.waiting.values_mut().for_each(|queue| queue.retain(|(waiting, _, _)| *waiting != self.window));
			state.release_where(self.window, |_| true)
		};
		waiting.into_iter().for_each(Waker::wake);
	}
}

#[cfg(all(target_family = "wasm", feature = "wasm"))]
pub(crate) mod browser {
	use super::{DocumentId, DocumentLocks, LockFuture};
	use futures::future::Either;
	use js_sys::Function;
	use std::cell::RefCell;
	use std::collections::HashMap;
	use wasm_bindgen::JsCast;
	use wasm_bindgen::prelude::*;
	use web_sys::{AbortController, LockInfo, LockManager, LockManagerSnapshot, LockMode, LockOptions};

	const TAB_LOCK: &str = "graphite-open-tab";

	thread_local! {
		static HELD: RefCell<HashMap<DocumentId, Function>> = RefCell::default();
		static WAITING: RefCell<HashMap<DocumentId, AbortController>> = RefCell::default();
	}

	/// Web Locks, which the browser releases when the tab goes away.
	pub struct BrowserLocks;

	impl DocumentLocks for BrowserLocks {
		fn claim(&self, document_id: DocumentId) -> LockFuture<bool> {
			Box::pin(claim(document_id, true))
		}

		fn claim_when_free(&self, document_id: DocumentId) -> LockFuture<bool> {
			Box::pin(claim(document_id, false))
		}

		fn abandon_claim(&self, document_id: DocumentId) {
			if let Some(controller) = WAITING.with_borrow_mut(|waiting| waiting.remove(&document_id)) {
				controller.abort();
			}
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

		fn others_waiting(&self, document_id: DocumentId) -> LockFuture<bool> {
			Box::pin(others_waiting(document_id))
		}
	}

	pub(crate) fn lock_manager() -> Option<LockManager> {
		let navigator = web_sys::window()?.navigator();
		js_sys::Reflect::has(&navigator, &JsValue::from_str("locks")).unwrap_or(false).then(|| navigator.locks())
	}

	/// Requests a lock, returning the function that releases it once granted.
	pub(crate) async fn request(locks: &LockManager, name: &str, options: &LockOptions) -> Option<Function> {
		let (sender, receiver) = futures::channel::oneshot::channel();
		let callback = Closure::once_into_js(move |lock: JsValue| {
			if lock.is_null() {
				let _ = sender.send(None);
				return js_sys::Promise::resolve(&JsValue::UNDEFINED);
			}
			// A granted lock is held until the returned promise settles
			let mut release = None;
			let held = js_sys::Promise::new(&mut |resolve, _| release = Some(resolve));
			// Nobody waits for a lock granted after its request was dropped, so it goes back at once
			if let Err(Some(release)) = sender.send(release) {
				let _ = release.call0(&JsValue::UNDEFINED);
			}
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
	async fn claim(document_id: DocumentId, if_available: bool) -> bool {
		if HELD.with_borrow(|held| held.contains_key(&document_id)) {
			return true;
		}
		let Some(locks) = lock_manager() else { return true };
		let options = LockOptions::new();
		options.set_if_available(if_available);
		if !if_available && let Ok(controller) = AbortController::new() {
			options.set_signal(&controller.signal());
			WAITING.with_borrow_mut(|waiting| waiting.insert(document_id, controller));
		}
		let granted = request(&locks, &document_lock_name(document_id), &options).await;
		WAITING.with_borrow_mut(|waiting| waiting.remove(&document_id));
		let Some(release) = granted else { return false };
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

	/// A window can't wait for a lock it holds, so every pending request is another window's.
	async fn others_waiting(document_id: DocumentId) -> bool {
		let Some(locks) = lock_manager() else { return false };
		let Ok(snapshot) = wasm_bindgen_futures::JsFuture::from(locks.query()).await else { return true };
		let snapshot: LockManagerSnapshot = snapshot.unchecked_into();
		let Some(pending) = snapshot.get_pending() else { return true };
		let name = document_lock_name(document_id);
		pending.iter().any(|lock| lock.unchecked_ref::<LockInfo>().get_name().as_deref() == Some(name.as_str()))
	}

	fn document_lock_name(document_id: DocumentId) -> String {
		format!("graphite-document-{:016x}", document_id.0)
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
	fn a_waiting_claim_is_granted_once_the_holder_goes_away() {
		let manager = MemoryLockManager::default();
		let first = manager.window();
		let second = manager.window();
		let document = DocumentId(1);
		assert!(futures::executor::block_on(first.claim(document)));

		let mut waiting = second.claim_when_free(document);
		let mut context = std::task::Context::from_waker(Waker::noop());
		assert!(waiting.as_mut().poll(&mut context).is_pending());

		drop(first);
		assert_eq!(waiting.as_mut().poll(&mut context), Poll::Ready(true));
		assert_eq!(manager.holders().get(&document), Some(&second.window_id()));
	}

	#[test]
	fn a_released_lock_goes_to_the_window_waiting_longest() {
		let manager = MemoryLockManager::default();
		let (holder, first, second) = (manager.window(), manager.window(), manager.window());
		let document = DocumentId(1);
		assert!(futures::executor::block_on(holder.claim(document)));

		let mut context = std::task::Context::from_waker(Waker::noop());
		let mut second_waiting = second.claim_when_free(document);
		let mut first_waiting = first.claim_when_free(document);
		assert!(first_waiting.as_mut().poll(&mut context).is_pending());
		assert!(second_waiting.as_mut().poll(&mut context).is_pending());

		holder.release(document);
		assert!(!futures::executor::block_on(manager.window().claim(document)), "a claim cut in ahead of the waiting windows");
		assert_eq!(manager.holders().get(&document), Some(&first.window_id()));
		assert!(second_waiting.as_mut().poll(&mut context).is_pending());
	}

	#[test]
	fn a_dropped_claim_leaves_the_line_and_gives_back_a_lock_granted_meanwhile() {
		let manager = MemoryLockManager::default();
		let (holder, first, second) = (manager.window(), manager.window(), manager.window());
		let document = DocumentId(1);
		assert!(futures::executor::block_on(holder.claim(document)));

		let mut context = std::task::Context::from_waker(Waker::noop());
		let mut first_waiting = first.claim_when_free(document);
		let mut second_waiting = second.claim_when_free(document);
		assert!(first_waiting.as_mut().poll(&mut context).is_pending());
		assert!(second_waiting.as_mut().poll(&mut context).is_pending());

		holder.release(document);
		drop(first_waiting);
		assert_eq!(second_waiting.as_mut().poll(&mut context), Poll::Ready(true));
		assert_eq!(manager.holders().get(&document), Some(&second.window_id()));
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
