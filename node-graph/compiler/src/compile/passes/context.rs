use crate::compile::context::{ContextFeatures, ContextUse};
use crate::ir::IrNodeId;

#[derive(Clone, Copy, Default)]
pub(crate) struct Analysis {
	pub(crate) features: ContextFeatures,
}

#[derive(Default)]
pub(crate) struct ContextAnalysis {
	analyses: Vec<Analysis>,
}

impl ContextAnalysis {
	pub(crate) fn clear(&mut self) {
		self.analyses.clear();
	}

	pub(crate) fn analysis(&self, node: IrNodeId) -> Analysis {
		self.analyses[node.index()]
	}

	pub(crate) fn record_value(&mut self, node: IrNodeId) {
		self.record(node, Analysis::default);
	}

	pub(crate) fn record_proto(&mut self, node: IrNodeId, context_use: ContextUse, inputs: &[IrNodeId]) {
		let combined = inputs.iter().fold(ContextFeatures::NONE, |combined, &input| combined.union(self.analysis(input).features));

		self.record(node, || Analysis {
			features: combined.without(context_use.binds).union(context_use.reads),
		});
	}

	fn record(&mut self, node: IrNodeId, analysis: impl FnOnce() -> Analysis) {
		if node.index() < self.analyses.len() {
			return;
		}

		debug_assert_eq!(node.index(), self.analyses.len(), "every IR node is analyzed when it is built");
		self.analyses.push(analysis());
	}
}
