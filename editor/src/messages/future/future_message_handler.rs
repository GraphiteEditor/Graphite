use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use dyn_any::WasmNotSend;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};

use crate::messages::prelude::*;
use crate::task::Spawner;

#[cfg(not(target_family = "wasm"))]
type InnerMessageFuture = Pin<Box<dyn Future<Output = Message> + Send + 'static>>;
#[cfg(target_family = "wasm")]
type InnerMessageFuture = Pin<Box<dyn Future<Output = Message> + 'static>>;

/// Invoked after a result is sent, to wake the platform event loop.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// One-shot async work whose result re-enters the dispatcher as a [`Message`].
/// Resolves to [`Message::NoOp`] if polled after the inner future has already been taken.
#[derive(Clone, Default)]
pub struct MessageFuture {
	inner: Arc<Mutex<Option<InnerMessageFuture>>>,
}

impl MessageFuture {
	// Web futures aren't `Send`, but the web is single-threaded, so sharing native's `Arc` is harmless
	#[cfg_attr(target_family = "wasm", allow(clippy::arc_with_non_send_sync))]
	pub fn new(future: impl Future<Output = Message> + WasmNotSend + 'static) -> Self {
		Self {
			inner: Arc::new(Mutex::new(Some(Box::pin(future)))),
		}
	}
}

impl IntoFuture for MessageFuture {
	type Output = Message;
	type IntoFuture = InnerMessageFuture;

	fn into_future(self) -> Self::IntoFuture {
		let taken = self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
		match taken {
			Some(future) => future,
			None => Box::pin(async { Message::NoOp }),
		}
	}
}

impl From<MessageFuture> for Message {
	fn from(future: MessageFuture) -> Self {
		FutureMessage::Await { future }.into()
	}
}

impl<T> From<T> for Message
where
	T: Future<Output = Message> + WasmNotSend + 'static,
{
	fn from(future: T) -> Self {
		MessageFuture::new(future).into()
	}
}

#[derive(ExtractField)]
pub struct FutureMessageHandler {
	spawner: Spawner,
	wake: Wake,
	results_sender: UnboundedSender<Message>,
	results_receiver: UnboundedReceiver<Message>,
}

impl FutureMessageHandler {
	/// Report intermediate progress through the same queue and wakeup as the final result.
	pub(crate) fn sender(&self) -> impl Fn(Message) + WasmNotSend + 'static {
		let results = self.results_sender.clone();
		let wake = self.wake.clone();
		move |message| {
			let _ = results.unbounded_send(message);
			wake();
		}
	}

	pub fn new(spawner: Spawner, wake: Wake) -> Self {
		let (results_sender, results_receiver) = unbounded();
		Self {
			spawner,
			wake,
			results_sender,
			results_receiver,
		}
	}
}

impl std::fmt::Debug for FutureMessageHandler {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("FutureMessageHandler").finish_non_exhaustive()
	}
}

#[message_handler_data]
impl MessageHandler<FutureMessage, ()> for FutureMessageHandler {
	fn process_message(&mut self, message: FutureMessage, responses: &mut VecDeque<Message>, _context: ()) {
		match message {
			FutureMessage::Await { future } => {
				let send = self.sender();
				self.spawner.spawn(Box::pin(async move { send(future.await) }));
			}
			FutureMessage::Drain => {
				while let Ok(message) = self.results_receiver.try_recv() {
					responses.push_back(message);
				}
			}
		}
	}

	advertise_actions!(FutureMessageDiscriminant;);
}
