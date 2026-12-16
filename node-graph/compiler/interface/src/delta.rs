use crate::sink::{GraphSink, SinkError};

/// A graph edit that can be replayed into any [`GraphSink`].
pub trait GraphDelta {
	/// Writes this edit into `sink`.
	///
	/// # Errors
	/// The [`SinkError`] of the first sink call that fails.
	fn apply_to(self, sink: &mut (impl GraphSink + ?Sized)) -> Result<(), SinkError>;
}
