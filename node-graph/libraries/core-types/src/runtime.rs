use crate::poll::Poll;
use crate::uuid::NodeId;
use dyn_any::WasmNotSend;
use futures::future::{AbortHandle, Abortable};
use std::collections::HashMap;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Waker};
pub use web_time::Instant;

#[cfg(not(target_family = "wasm"))]
pub type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
#[cfg(target_family = "wasm")]
pub type Task = Pin<Box<dyn Future<Output = ()> + 'static>>;

pub trait Spawn {
	fn spawn(&self, task: Task);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, graphene_hash::CacheHash, dyn_any::DynAny)]
pub struct SourceId(pub u64);

impl SourceId {
	#[must_use]
	pub fn from_path(path: &[NodeId]) -> Self {
		let mut hasher = rustc_hash::FxHasher::default();
		path.hash(&mut hasher);
		Self(hasher.finish())
	}
}

pub type Generations = Arc<[(SourceId, u64)]>;

pub trait Runtime {
	fn spawn(&self, source: SourceId, task: Task);

	/// The count of evaluations begun so far, which tells slots when a new one starts.
	fn evaluation(&self) -> u64;
}

#[derive(Clone, dyn_any::DynAny)]
pub struct RuntimeHandle(Arc<RuntimeInner>);

impl Runtime for RuntimeHandle {
	fn spawn(&self, source: SourceId, task: Task) {
		self.0.spawn(source, task);
	}

	fn evaluation(&self) -> u64 {
		self.0.evaluation.load(Ordering::Acquire)
	}
}

impl std::fmt::Debug for RuntimeHandle {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("RuntimeHandle").finish_non_exhaustive()
	}
}

impl PartialEq for RuntimeHandle {
	fn eq(&self, other: &Self) -> bool {
		Arc::ptr_eq(&self.0, &other.0)
	}
}

impl graphene_hash::CacheHash for RuntimeHandle {
	fn cache_hash<H: Hasher>(&self, _state: &mut H) {}
}

pub struct AsyncRuntime(Arc<RuntimeInner>);

impl AsyncRuntime {
	pub fn new(spawner: Arc<dyn Spawn + Send + Sync>) -> Self {
		Self(Arc::new(RuntimeInner {
			generations: Mutex::default(),
			evaluation: AtomicU64::new(0),
			spawner,
		}))
	}

	pub fn update_sources<'a>(&self, live: impl IntoIterator<Item = &'a SourceId>) {
		let mut generations = self.0.generations.lock().unwrap_or_else(PoisonError::into_inner);
		*generations = live.into_iter().map(|source| (*source, generations.get(source).copied().unwrap_or(0))).collect();
	}

	/// Begins an evaluation, giving the generations it reads. Slots drop the results that a whole evaluation passes over.
	pub fn begin_evaluation(&self) -> Generations {
		self.0.evaluation.fetch_add(1, Ordering::AcqRel);
		self.snapshot()
	}

	pub fn snapshot(&self) -> Generations {
		let generations = self.0.generations.lock().unwrap_or_else(PoisonError::into_inner);
		let mut snapshot: Vec<_> = generations.iter().map(|(source, generation)| (*source, *generation)).collect();
		snapshot.sort_unstable();
		snapshot.into()
	}

	#[must_use]
	pub fn handle(&self) -> RuntimeHandle {
		RuntimeHandle(Arc::clone(&self.0))
	}
}

impl Runtime for AsyncRuntime {
	fn spawn(&self, source: SourceId, task: Task) {
		self.0.spawn(source, task);
	}

	fn evaluation(&self) -> u64 {
		self.0.evaluation.load(Ordering::Acquire)
	}
}

struct RuntimeInner {
	generations: Mutex<HashMap<SourceId, u64>>,
	/// How many evaluations have begun.
	evaluation: AtomicU64,
	spawner: Arc<dyn Spawn + Send + Sync>,
}

impl RuntimeInner {
	fn spawn(self: &Arc<Self>, source: SourceId, task: Task) {
		let inner = Arc::clone(self);
		self.spawner.spawn(Box::pin(async move {
			task.await;
			if let Some(generation) = inner.generations.lock().unwrap_or_else(PoisonError::into_inner).get_mut(&source) {
				*generation += 1;
			}
		}));
	}
}

/// A node's async results, one per context it was evaluated in, each kept until a whole evaluation passes without using it after it lands.
/// Work underway runs to completion, since a cache downstream (like Memoize) can wait on it without reaching the node.
pub struct Slots<T>(Arc<Mutex<SlotTable<T>>>);

struct SlotTable<T> {
	/// The evaluation that last reached the node.
	evaluation: u64,
	/// Each context's slot, with the latest evaluation known to need its result, which is unknown for a result landed since the node was last reached.
	slots: HashMap<u64, (Slot<T>, Option<u64>)>,
}

impl<T> SlotTable<T> {
	/// Starts using the slots in `evaluation`, if it's a new one, dropping results that an evaluation began and ended without using since they were last needed.
	fn begin(&mut self, evaluation: u64) {
		if evaluation == self.evaluation {
			return;
		}
		self.evaluation = evaluation;

		self.slots.retain(|_, (slot, needed)| match slot {
			Slot::Pending(_) => true,
			// A result landed since the node was last reached counts as needed now, so the evaluation after this one can still pick it up
			Slot::Ready(_) => *needed.get_or_insert(evaluation) + 2 > evaluation,
		});
	}
}

enum Slot<T> {
	Ready(Poll<T>),
	Pending(AbortHandle),
}

impl<T> Drop for Slot<T> {
	fn drop(&mut self) {
		if let Slot::Pending(task) = self {
			task.abort();
		}
	}
}

impl<T> Default for Slots<T> {
	fn default() -> Self {
		Self(Arc::new(Mutex::new(SlotTable { evaluation: 0, slots: HashMap::new() })))
	}
}

impl<T> Clone for Slots<T> {
	fn clone(&self) -> Self {
		Self(Arc::clone(&self.0))
	}
}

impl<T> std::fmt::Debug for Slots<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("Slots").finish_non_exhaustive()
	}
}

impl<T: Clone + WasmNotSend + 'static> Slots<T> {
	pub fn resolve<F>(&self, key: u64, runtime: &dyn Runtime, source: SourceId, placeholder: Option<T>, future: impl FnOnce() -> F) -> Poll<T>
	where
		F: Future<Output = Poll<T>> + WasmNotSend + 'static,
	{
		let evaluation = runtime.evaluation();
		{
			let mut table = self.0.lock().unwrap_or_else(PoisonError::into_inner);

			// The context asked for is needed now, which keeps its result through the sweep
			if let Some((_, needed)) = table.slots.get_mut(&key) {
				*needed = Some(evaluation);
			}
			table.begin(evaluation);

			if let Some((slot, _)) = table.slots.get(&key) {
				return match slot {
					Slot::Ready(landed) => landed.clone(),
					Slot::Pending(_) => placeholder.map_or(Poll::Pending, Poll::Partial),
				};
			}
		}

		// Fast path for futures that are ready immediately
		// TODO(Timon): check if this would ever cause a problem; running a future on the graph executor thread might also be a bit wierd
		let mut future = Box::pin(future());
		if let std::task::Poll::Ready(state) = future.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
			self.0.lock().unwrap_or_else(PoisonError::into_inner).slots.insert(key, (Slot::Ready(state.clone()), Some(evaluation)));
			return state;
		}

		let (handle, registration) = AbortHandle::new_pair();
		let table = Arc::downgrade(&self.0);
		runtime.spawn(
			source,
			Box::pin(async move {
				if let Ok(state) = Abortable::new(future, registration).await
					&& let Some(table) = table.upgrade()
				{
					table.lock().unwrap_or_else(PoisonError::into_inner).slots.insert(key, (Slot::Ready(state), None));
				}
			}),
		);
		let mut table = self.0.lock().unwrap_or_else(PoisonError::into_inner);
		match table.slots.get_mut(&key) {
			Some((Slot::Ready(landed), needed)) => {
				*needed = Some(evaluation);
				landed.clone()
			}
			_ => {
				table.slots.insert(key, (Slot::Pending(handle), Some(evaluation)));
				placeholder.map_or(Poll::Pending, Poll::Partial)
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::atomic::{AtomicBool, Ordering};

	fn poll_once(task: &mut Task) -> bool {
		task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready()
	}

	#[derive(Default)]
	struct CollectSpawner(Mutex<Vec<Task>>);

	impl Spawn for CollectSpawner {
		fn spawn(&self, task: Task) {
			self.0.lock().unwrap().push(task);
		}
	}

	impl CollectSpawner {
		fn drain(&self) -> usize {
			let tasks = std::mem::take(&mut *self.0.lock().unwrap());
			let count = tasks.len();
			for mut task in tasks {
				while !poll_once(&mut task) {}
			}
			count
		}
	}

	struct BlockingSpawner;

	impl Spawn for BlockingSpawner {
		fn spawn(&self, mut task: Task) {
			while !poll_once(&mut task) {}
		}
	}

	struct YieldOnce(bool);

	impl Future for YieldOnce {
		type Output = ();
		fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> std::task::Poll<()> {
			if self.0 {
				return std::task::Poll::Ready(());
			}
			self.0 = true;
			context.waker().wake_by_ref();
			std::task::Poll::Pending
		}
	}

	const SOURCE: SourceId = SourceId(7);

	#[test]
	fn a_completion_bumps_its_generation() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		runtime.update_sources(&[SOURCE]);

		runtime.handle().spawn(SOURCE, Box::pin(YieldOnce(false)));
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 0)]);

		assert_eq!(spawner.drain(), 1);
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 1)]);
	}

	#[test]
	fn updating_sources_keeps_live_generations() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		runtime.update_sources(&[SOURCE]);
		runtime.spawn(SOURCE, Box::pin(YieldOnce(false)));
		spawner.drain();

		runtime.update_sources(&[SOURCE, SourceId(9)]);
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 1), (SourceId(9), 0)]);

		runtime.update_sources(&[SourceId(9)]);
		assert_eq!(&*runtime.snapshot(), &[(SourceId(9), 0)]);
	}

	#[test]
	fn an_inline_completion_and_a_dropped_source_bump_nothing() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		runtime.update_sources(&[SOURCE]);

		let slots = Slots::default();
		assert_eq!(slots.resolve(1, &runtime, SOURCE, None, || async { Poll::Final(1u32) }), Poll::Final(1));
		assert_eq!(spawner.drain(), 0);
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 0)]);

		runtime.spawn(SOURCE, Box::pin(YieldOnce(false)));
		runtime.update_sources(&[]);
		assert_eq!(spawner.drain(), 1);
		assert!(runtime.snapshot().is_empty());
	}

	#[test]
	fn a_slot_serves_the_placeholder_until_the_response_lands() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		runtime.update_sources(&[SOURCE]);
		let slots = Slots::default();
		let fetch = || async {
			YieldOnce(false).await;
			Poll::Final(42u32)
		};

		assert_eq!(slots.resolve(1, &runtime, SOURCE, Some(0), fetch), Poll::Partial(0));
		assert_eq!(slots.resolve(1, &runtime, SOURCE, None, fetch), Poll::Pending);
		assert_eq!(spawner.drain(), 1, "an in-flight slot is not spawned twice");
		assert_eq!(slots.resolve(1, &runtime, SOURCE, Some(0), fetch), Poll::Final(42));
		assert_eq!(slots.resolve(2, &runtime, SOURCE, None, || async { Poll::Final(1u32) }), Poll::Final(1));
	}

	#[test]
	fn a_blocking_spawner_lands_the_slot_in_the_same_resolve() {
		let runtime = AsyncRuntime::new(Arc::new(BlockingSpawner));
		runtime.update_sources(&[SOURCE]);
		let slots = Slots::default();
		let fetch = || async {
			YieldOnce(false).await;
			Poll::Final(42u32)
		};

		assert_eq!(slots.resolve(1, &runtime, SOURCE, Some(0), fetch), Poll::Final(42));
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 1)]);
	}

	#[test]
	fn a_clone_keeps_the_task_running() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		let slots = Slots::default();
		let fetch = || async {
			YieldOnce(false).await;
			Poll::Final(42u32)
		};

		assert_eq!(slots.resolve(1, &runtime, SOURCE, None, fetch), Poll::Pending);
		let clone = slots.clone();
		drop(slots);
		assert_eq!(spawner.drain(), 1);
		assert_eq!(clone.resolve(1, &runtime, SOURCE, None, fetch), Poll::Final(42));
	}

	#[test]
	fn dropping_the_last_clone_aborts_the_task() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		let slots = Slots::default();
		let finished = Arc::new(AtomicBool::new(false));
		let fetch = || {
			let finished = Arc::clone(&finished);
			async move {
				YieldOnce(false).await;
				finished.store(true, Ordering::Relaxed);
				Poll::Final(42u32)
			}
		};

		assert_eq!(slots.resolve(1, &runtime, SOURCE, None, fetch), Poll::Pending);
		drop(slots);
		assert_eq!(spawner.drain(), 1);
		assert!(!finished.load(Ordering::Relaxed));
	}
	/// Counts how many times the future it makes runs, which is once per result the slots don't keep.
	fn counted(runs: &Arc<std::sync::atomic::AtomicUsize>) -> impl FnOnce() -> std::future::Ready<Poll<u32>> + '_ {
		move || {
			runs.fetch_add(1, Ordering::Relaxed);
			std::future::ready(Poll::Final(1))
		}
	}

	#[test]
	fn finished_results_go_once_a_whole_evaluation_passes_without_them() {
		let runtime = AsyncRuntime::new(Arc::new(CollectSpawner::default()));
		let slots = Slots::default();
		let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
		let evaluate = |keys: &[u64]| {
			runtime.begin_evaluation();
			keys.iter().for_each(|&key| _ = slots.resolve(key, &runtime, SOURCE, None, counted(&runs)));
			runs.load(Ordering::Relaxed)
		};

		// Several contexts in one evaluation, as under Repeat, are all kept for the next
		assert_eq!(evaluate(&[1, 2, 3]), 3);
		assert_eq!(evaluate(&[1, 2, 3]), 3, "contexts the latest evaluation used are reused");

		// A result is dropped once an evaluation begins and ends without using it
		assert_eq!(evaluate(&[4]), 4);
		assert_eq!(evaluate(&[4]), 4);
		assert_eq!(evaluate(&[1]), 5, "a context two evaluations old was dropped");
		assert_eq!(slots.0.lock().unwrap().slots.len(), 2, "only the latest two evaluations' contexts are held");
	}

	/// Two callers share a node: one through a Memoize, which holds the placeholder of its slow work without reaching the node, and one reaching it directly.
	#[test]
	fn work_a_cache_waits_on_runs_to_completion_while_other_callers_reach_the_node() {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		let slots = Slots::default();
		let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
		let slow = || {
			runs.fetch_add(1, Ordering::Relaxed);
			async {
				YieldOnce(false).await;
				Poll::Final(42u32)
			}
		};
		let fast = || async { Poll::Final(1u32) };
		let (memoized, direct) = (1, 2);

		runtime.begin_evaluation();
		assert_eq!(slots.resolve(memoized, &runtime, SOURCE, Some(0), slow), Poll::Partial(0));
		assert_eq!(slots.resolve(direct, &runtime, SOURCE, None, fast), Poll::Final(1));

		// The Memoize serves its cached placeholder while the work is underway
		for _ in 0..3 {
			runtime.begin_evaluation();
			assert_eq!(slots.resolve(direct, &runtime, SOURCE, None, fast), Poll::Final(1));
		}
		assert_eq!(spawner.drain(), 1, "the work ran to completion");

		// Its landing invalidates the Memoize, and the next evaluation picks up the result
		runtime.begin_evaluation();
		assert_eq!(slots.resolve(memoized, &runtime, SOURCE, Some(0), slow), Poll::Final(42));
		assert_eq!(runs.load(Ordering::Relaxed), 1, "the work wasn't restarted");

		// Once the Memoize holds the result, the slot's copy goes after a whole evaluation passes without it
		for _ in 0..2 {
			runtime.begin_evaluation();
			assert_eq!(slots.resolve(direct, &runtime, SOURCE, None, fast), Poll::Final(1));
		}
		runtime.begin_evaluation();
		assert_eq!(slots.resolve(memoized, &runtime, SOURCE, Some(0), slow), Poll::Partial(0));
		assert_eq!(runs.load(Ordering::Relaxed), 2, "the stale result was dropped");
	}
}
