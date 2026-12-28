use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::layout::utility_types::math_expression::MathExpressionCompletions;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MathExpressionToken, MathExpressionTooltip};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MathExpressionAnalysis {
	pub source: String,
	pub tokens: Vec<MathExpressionToken>,
	pub tooltips: Vec<MathExpressionTooltip>,
	pub completions: Option<MathExpressionCompletions>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MathExpressionEvaluation {
	pub source: String,
	pub result: Option<String>,
}

#[derive(Default)]
pub(crate) struct MathExpressionStore {
	pub analyses: HashMap<u64, MathExpressionAnalysis>,
	pub evaluations: HashMap<u64, MathExpressionEvaluation>,
}

impl MathExpressionStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::UpdateMathExpressionAnalysis {
				widget_id,
				source,
				tokens,
				tooltips,
				completions,
			} => {
				self.analyses.insert(
					widget_id.0,
					MathExpressionAnalysis {
						source,
						tokens,
						tooltips,
						completions,
					},
				);
			}
			FrontendMessage::UpdateMathExpressionEvaluation { widget_id, source, result } => {
				self.evaluations.insert(widget_id.0, MathExpressionEvaluation { source, result });
			}
			message => return Some(message),
		}
		None
	}

	pub(crate) fn forget(&mut self, widget_id: u64) {
		self.analyses.remove(&widget_id);
		self.evaluations.remove(&widget_id);
	}
}
