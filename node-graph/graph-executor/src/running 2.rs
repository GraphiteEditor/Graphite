use std::cell::Cell;

thread_local! {
	static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// Whether a graph was still running on this thread when a panic or error stopped it, for whatever handles that to ask.
/// This also marks the graph as no longer running, since nothing else does where the stack isn't unwound, as in Wasm.
#[must_use]
pub fn stopped_while_running() -> bool {
	RUNNING.take()
}

/// Marks a graph as running on this thread until dropped.
pub(crate) struct Running {
	previous: bool,
}

impl Running {
	pub(crate) fn start() -> Self {
		Self { previous: RUNNING.replace(true) }
	}
}

impl Drop for Running {
	fn drop(&mut self) {
		RUNNING.set(self.previous);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_a_running_graph_can_be_stopped() {
		assert!(!stopped_while_running());

		let outer = Running::start();
		drop(Running::start());
		assert!(stopped_while_running(), "the outer graph still runs after the inner one ends");
		assert!(!stopped_while_running(), "a graph that was stopped no longer runs");

		drop(outer);
		assert!(!stopped_while_running());
	}
}
