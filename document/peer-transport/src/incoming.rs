use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll};

/// Where a transport's arrivals queue until it is polled.
pub(crate) trait ArrivalSource: Send + Sync {
	/// Ready with `true` once something waits to be polled, `false` once nothing more can arrive.
	fn poll_arrival(&self, cx: &mut Context<'_>) -> Poll<bool>;
}

/// A handle onto a transport's inbox, so the transport can be polled as packets arrive rather than once per frame, which
/// a hidden browser tab gets only about once a second.
#[derive(Clone)]
pub struct Incoming {
	source: Arc<dyn ArrivalSource>,
}

impl Incoming {
	pub(crate) fn new(source: Arc<impl ArrivalSource + 'static>) -> Self {
		Self { source }
	}

	/// Resolves to `true` once a packet is waiting, `false` once the transport has ended and nothing more can arrive.
	pub async fn wait(&self) -> bool {
		std::future::poll_fn(|cx| self.source.poll_arrival(cx)).await
	}
}

impl fmt::Debug for Incoming {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("Incoming").finish_non_exhaustive()
	}
}
