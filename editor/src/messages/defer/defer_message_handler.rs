use crate::messages::prelude::*;

#[derive(ExtractField)]
pub struct DeferMessageContext<'a> {
	pub portfolio: &'a PortfolioMessageHandler,
}

#[derive(Debug, Default, ExtractField)]
pub struct DeferMessageHandler {
	/// Keyed by the document and the instance ID of its handler, so actions deferred by a handler that was replaced, like a read-only copy, never run on its replacement.
	after_graph_run: HashMap<(DocumentId, u64), Vec<(u64, Message)>>,
	after_viewport_resize: Vec<Message>,
	current_graph_submission_id: u64,
}

#[message_handler_data]
impl MessageHandler<DeferMessage, DeferMessageContext<'_>> for DeferMessageHandler {
	fn process_message(&mut self, message: DeferMessage, responses: &mut VecDeque<Message>, context: DeferMessageContext) {
		match message {
			DeferMessage::AfterGraphRun { mut messages } => {
				let after_graph_run = self.after_graph_run.entry(active_handler(context.portfolio)).or_default();
				after_graph_run.extend(messages.drain(..).map(|m| (self.current_graph_submission_id, m)));
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			DeferMessage::AfterNavigationReady { messages } => {
				self.after_viewport_resize.extend_from_slice(&messages);
			}
			DeferMessage::SetGraphSubmissionIndex { execution_id } => {
				self.current_graph_submission_id = execution_id + 1;
			}
			DeferMessage::TriggerGraphRun {
				execution_id,
				document_id,
				instance_id,
			} => {
				// Actions deferred before the document had a handler go to the first one that renders, while those of a replaced handler can no longer run
				let before_loading = self.after_graph_run.remove(&(document_id, NO_HANDLER)).unwrap_or_default();
				self.after_graph_run.retain(|&(id, instance), _| id != document_id || instance == instance_id);

				let after_graph_run = self.after_graph_run.entry((document_id, instance_id)).or_default();
				if !before_loading.is_empty() {
					// Earlier actions stay ahead of later ones of the same submission
					let later = std::mem::replace(after_graph_run, before_loading);
					after_graph_run.extend(later);
					after_graph_run.sort_by_key(|&(submission, _)| submission);
				}
				if after_graph_run.is_empty() {
					return;
				}
				// Find the index of the last message we can process
				let split = after_graph_run.partition_point(|&(id, _)| id <= execution_id);
				let elements = after_graph_run.drain(..split);
				for (_, message) in elements.rev() {
					responses.add_front(message);
				}
				// Only the active document's deferred actions can run, so rendering another just to reach them would be wasted
				if let Some(active) = context.portfolio.active_document_id
					&& self.after_graph_run.get(&active_handler(context.portfolio)).is_some_and(|messages| !messages.is_empty())
				{
					responses.add(PortfolioMessage::SubmitGraphRender {
						document_id: active,
						ignore_hash: false,
					});
				}
			}
			DeferMessage::TriggerNavigationReady => {
				for message in self.after_viewport_resize.drain(..).rev() {
					responses.add_front(message);
				}
			}
		}
	}

	advertise_actions!(DeferMessageDiscriminant;
	);
}

/// The instance ID standing in for a document not yet decoded, which handler instance IDs never use.
const NO_HANDLER: u64 = 0;

/// The active document and the instance ID of the handler shown for it.
fn active_handler(portfolio: &PortfolioMessageHandler) -> (DocumentId, u64) {
	let document_id = portfolio.active_document_id.unwrap_or(DocumentId(0));
	(document_id, portfolio.active_document().map_or(NO_HANDLER, |document| document.instance_id))
}
