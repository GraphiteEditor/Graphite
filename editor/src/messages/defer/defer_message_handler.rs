use crate::messages::prelude::*;

#[derive(ExtractField)]
pub struct DeferMessageContext<'a> {
	pub portfolio: &'a PortfolioMessageHandler,
}

#[derive(Debug, Default, ExtractField)]
pub struct DeferMessageHandler {
	after_graph_run: HashMap<DocumentId, Vec<(u64, Message)>>,
	after_viewport_resize: Vec<Message>,
	current_graph_submission_id: u64,
}

#[message_handler_data]
impl MessageHandler<DeferMessage, DeferMessageContext<'_>> for DeferMessageHandler {
	fn process_message(&mut self, message: DeferMessage, responses: &mut VecDeque<Message>, context: DeferMessageContext) {
		match message {
			DeferMessage::AfterGraphRun { mut messages } => {
				// Without a document there is nothing for them to act on
				let Some(document_id) = context.portfolio.active_document_id else { return };
				let after_graph_run = self.after_graph_run.entry(document_id).or_default();
				after_graph_run.extend(messages.drain(..).map(|m| (self.current_graph_submission_id, m)));
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			DeferMessage::AfterNavigationReady { messages } => {
				self.after_viewport_resize.extend_from_slice(&messages);
			}
			DeferMessage::SetGraphSubmissionIndex { execution_id } => {
				self.current_graph_submission_id = execution_id + 1;
			}
			DeferMessage::TriggerGraphRun { execution_id, document_id } => {
				let active_document_id = context.portfolio.active_document_id;
				self.after_graph_run.retain(|id, _| context.portfolio.documents.contains_key(id) || Some(*id) == active_document_id);

				// They act on the active document, so another document's wait until it renders while active again
				if Some(document_id) != active_document_id {
					return;
				}
				let after_graph_run = self.after_graph_run.entry(document_id).or_default();
				if after_graph_run.is_empty() {
					return;
				}
				// Find the index of the last message we can process
				let split = after_graph_run.partition_point(|&(id, _)| id <= execution_id);
				let elements = after_graph_run.drain(..split);
				for (_, message) in elements.rev() {
					responses.add_front(message);
				}
				if !after_graph_run.is_empty() {
					responses.add(PortfolioMessage::SubmitGraphRender { document_id, ignore_hash: false });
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

#[cfg(test)]
mod tests {
	use crate::messages::prelude::*;
	use crate::test_utils::{EditorTestUtils, capture_logged_errors};

	fn deferred_dialog() -> Message {
		DialogMessage::DisplayDialogError {
			title: "Deferred".into(),
			description: String::new(),
		}
		.into()
	}

	fn shows_dialog(responses: &[FrontendMessage]) -> bool {
		responses.iter().any(|message| matches!(message, FrontendMessage::DisplayDialog { .. }))
	}

	#[tokio::test]
	async fn a_late_render_of_another_document_leaves_its_deferred_actions_waiting() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.dispatch(DeferMessage::AfterGraphRun { messages: vec![deferred_dialog()] });
		editor.new_document().await;

		let responses = editor.dispatch(DeferMessage::TriggerGraphRun {
			execution_id: u64::MAX,
			document_id: first,
		});
		assert!(!shows_dialog(&responses), "the first document's action ran on the second");

		editor.dispatch(PortfolioMessage::SelectDocument { document_id: first });
		let responses = editor.dispatch(DeferMessage::TriggerGraphRun {
			execution_id: u64::MAX,
			document_id: first,
		});
		assert!(shows_dialog(&responses), "the action never ran once its document rendered again");
	}

	#[tokio::test]
	async fn actions_deferred_without_a_document_render_nothing() {
		let mut editor = EditorTestUtils::create();

		// Deferred past the submission that finishes next, so they would stay queued for another render
		let (_, errors) = capture_logged_errors(|| {
			editor.dispatch(DeferMessage::SetGraphSubmissionIndex { execution_id: 10 });
			editor.dispatch(DeferMessage::AfterGraphRun { messages: vec![deferred_dialog()] });
			editor.dispatch(DeferMessage::TriggerGraphRun {
				execution_id: 0,
				document_id: DocumentId(0),
			})
		});
		assert!(errors.iter().all(|error| !error.contains("non-existent document")), "{errors:?}");
	}
}
