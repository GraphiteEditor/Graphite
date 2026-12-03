use crate::sink::{GraphSink, SinkError};

pub trait GraphDelta {
	fn apply_to(self, sink: &mut impl GraphSink) -> Result<(), SinkError>;
}
