use core_types::list::Item;
use core_types::runtime::{Runtime, Slots};
use core_types::{CacheHash, Poll, SourceId};
use dyn_any::WasmNotSend;
use raster_types::{CPU, Raster};
use std::future::Future;
use std::hash::{DefaultHasher, Hasher};
use wgpu_executor::WgpuExecutor;

/// A node's images with their effects carried out, one for each image it reads, kept across its evaluations while tasks read the GPU's renders of them back.
/// Dropping the last clone of the slot cancels the readbacks still underway.
#[derive(Clone, Debug, Default)]
pub struct ReadbackSlot(Slots<Item<Raster<CPU>>>);

impl ReadbackSlot {
	/// The `image` with its effects carried out, pending while a task reads the GPU's render of it back. The task landing evaluates the node again through its `source`.
	pub fn poll(&self, image: &Item<Raster<CPU>>, executor: Option<&WgpuExecutor>, runtime: &dyn Runtime, source: SourceId) -> Poll<Item<Raster<CPU>>> {
		let executor = executor.cloned();
		self.poll_with(image, runtime, source, move |image| async move {
			match wgpu_executor::render_raster_effects(executor.as_ref(), image).await {
				Ok(image) => Poll::Final(image),
				Err(error) => Poll::error(error),
			}
		})
	}

	/// Like [`ReadbackSlot::poll`], reading the image back with `read_back` if it isn't already.
	fn poll_with<F>(&self, image: &Item<Raster<CPU>>, runtime: &dyn Runtime, source: SourceId, read_back: impl FnOnce(Item<Raster<CPU>>) -> F) -> Poll<Item<Raster<CPU>>>
	where
		F: Future<Output = Poll<Item<Raster<CPU>>>> + WasmNotSend + 'static,
	{
		let mut hasher = DefaultHasher::new();
		image.cache_hash(&mut hasher);

		let image = image.clone();
		self.0.resolve(hasher.finish(), runtime, source, None, move || read_back(image))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use core_types::runtime::{AsyncRuntime, Spawn, Task};
	use raster_types::Image;
	use std::pin::Pin;
	use std::sync::{Arc, Mutex};
	use std::task::{Context, Waker};

	/// Holds the spawned tasks until [`HeldTasks::run`] polls each once.
	#[derive(Default)]
	struct HeldTasks(Mutex<Vec<Task>>);

	impl Spawn for HeldTasks {
		fn spawn(&self, task: Task) {
			self.0.lock().unwrap().push(task);
		}
	}

	impl HeldTasks {
		/// Polls each held task once, telling how many there were.
		fn run(&self) -> usize {
			let tasks = std::mem::take(&mut *self.0.lock().unwrap());
			let count = tasks.len();
			for mut task in tasks {
				assert!(task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready(), "a readback was still underway");
			}
			count
		}
	}

	/// Pending on its first poll and ready on the next, as a readback that lands once the browser's event loop has run.
	struct YieldOnce(bool);

	impl Future for YieldOnce {
		type Output = ();
		fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> std::task::Poll<()> {
			if std::mem::replace(&mut self.0, true) {
				return std::task::Poll::Ready(());
			}
			std::task::Poll::Pending
		}
	}

	const SOURCE: SourceId = SourceId(7);

	/// Two images read back in turn each evaluation, as a node under Repeat reads one for each copy, each keep their readback until both land, after which they stay landed.
	#[test]
	fn readbacks_of_images_read_in_turn_each_land_and_settle() {
		let spawner = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		runtime.update_sources(&[SOURCE]);

		let slot = ReadbackSlot::default();
		let images = [Color::BLACK, Color::WHITE].map(|color| Item::new_from_element(Raster::new_cpu(Image::new(2, 2, color))));
		let deferred = |image: Item<Raster<CPU>>| async move {
			YieldOnce(false).await;
			Poll::Final(image)
		};
		let evaluate = || {
			runtime.begin_evaluation();
			images.iter().map(|image| slot.poll_with(image, &runtime, SOURCE, deferred)).collect::<Vec<_>>()
		};

		assert!(evaluate().iter().all(|state| matches!(state, Poll::Pending)));
		assert_eq!(spawner.run(), 2, "one readback for each image");
		for _ in 0..3 {
			let landed: Vec<_> = evaluate().into_iter().map(|state| if let Poll::Final(image) = state { Some(image) } else { None }).collect();
			assert_eq!(landed, images.iter().cloned().map(Some).collect::<Vec<_>>());
			assert_eq!(spawner.run(), 0, "a landed readback was started again");
		}
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 2)], "each landing evaluates the node again once");
	}
}
