use core_types::Ctx;
use core_types::list::Item;
use graphic_types::{Graphic, Vector};

/// Waits before passing the value through unchanged, imitating a slow node for testing how the editor handles content that takes time to finish.
#[node_macro::node(category("Debug", 1, 2))]
async fn delay<T: Clone + Send + Sync + 'static>(
	_: impl Ctx,
	/// The number, string, vector, or graphic to hold back and then pass through.
	#[implementations(f64, String, Vector, Graphic)]
	value: Item<T>,
	/// How long to wait each time the node runs. Negative values wait no time at all.
	#[default(1.)]
	#[unit(" sec")]
	seconds: Item<f64>,
) -> Item<T> {
	sleep(*seconds.element()).await;
	value
}

/// Deliberately crashes graph execution with a Rust panic, for testing how the editor recovers. While not set to fail, it passes the value through unchanged.
#[node_macro::node(category("Debug", 1, 3), name("Panic"))]
fn unwind<T>(
	_: impl Ctx,
	/// The number, string, vector, or graphic passed through while the node isn't set to fail.
	#[implementations(f64, String, Vector, Graphic)]
	value: Item<T>,
	/// Whether to panic when the node runs.
	fail: Item<bool>,
) -> Item<T> {
	if *fail.element() {
		panic!("panic");
	}
	value
}

#[cfg(not(target_family = "wasm"))]
async fn sleep(seconds: f64) {
	use std::sync::{Arc, Mutex};
	use std::task::{Poll, Waker};

	#[derive(Default)]
	struct Timer(Arc<Mutex<(bool, Option<Waker>)>>);

	impl Future for Timer {
		type Output = ();
		fn poll(self: std::pin::Pin<&mut Self>, context: &mut std::task::Context<'_>) -> Poll<()> {
			let mut state = self.0.lock().unwrap();
			if state.0 {
				return Poll::Ready(());
			}
			state.1 = Some(context.waker().clone());
			Poll::Pending
		}
	}

	let timer = Timer::default();
	let state = Arc::clone(&timer.0);
	std::thread::spawn(move || {
		std::thread::sleep(std::time::Duration::try_from_secs_f64(seconds.max(0.)).unwrap_or(std::time::Duration::MAX));
		let mut state = state.lock().unwrap();
		state.0 = true;
		if let Some(waker) = state.1.take() {
			waker.wake();
		}
	});
	timer.await
}

#[cfg(target_family = "wasm")]
async fn sleep(seconds: f64) {
	let promise = web_sys::js_sys::Promise::new(&mut |resolve, _| {
		let window = web_sys::window().expect("a window exists on the web");
		window
			.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, (seconds.max(0.) * 1000.) as i32)
			.expect("setTimeout accepts a function");
	});
	let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}
