use crate::messages::prelude::*;

#[derive(ExtractField)]
pub struct DeferMessageContext<'a> {
	pub portfolio: &'a PortfolioMessageHandler,
}

/// Messages that input is held until after.
#[derive(Debug)]
struct Awaited {
	document_id: DocumentId,
	/// The first graph run that they can be handled after.
	submission_id: u64,
	messages: Vec<Message>,
}

#[derive(Debug, Default, ExtractField)]
pub struct DeferMessageHandler {
	after_graph_run: HashMap<DocumentId, Vec<(u64, Message)>>,
	awaited: Option<Awaited>,
	/// Whether the frontend has yet to answer which text is selected.
	awaits_selection: bool,
	/// The input held for either of those, in the order it came.
	held_input: VecDeque<Message>,
	/// Messages waiting for navigation to be ready in the document that was active when they were deferred.
	after_navigation_ready: HashMap<DocumentId, Vec<Message>>,
	/// Whether the viewport has been ready for navigation since the editor started.
	navigation_ready: bool,
	current_graph_submission_id: u64,
}

#[message_handler_data]
impl MessageHandler<DeferMessage, DeferMessageContext<'_>> for DeferMessageHandler {
	fn process_message(&mut self, message: DeferMessage, responses: &mut VecDeque<Message>, context: DeferMessageContext) {
		match message {
			DeferMessage::AfterGraphRun { mut messages } => {
				let Some(document_id) = context.portfolio.active_document_id else { return };
				let after_graph_run = self.after_graph_run.entry(document_id).or_default();
				after_graph_run.extend(messages.drain(..).map(|m| (self.current_graph_submission_id, m)));
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			DeferMessage::AfterGraphRunHoldingInput { messages } => {
				let Some(document_id) = context.portfolio.active_document_id else { return };
				let awaited = self.awaited.take().filter(|awaited| awaited.document_id == document_id);
				let earlier = awaited.map(|awaited| awaited.messages).unwrap_or_default();
				self.awaited = Some(Awaited {
					document_id,
					submission_id: self.current_graph_submission_id,
					messages: earlier.into_iter().chain(messages).collect(),
				});
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			DeferMessage::HoldInputForSelection => self.awaits_selection = true,
			DeferMessage::SelectionRead => self.awaits_selection = false,
			DeferMessage::AfterNavigationReady { messages } => {
				let Some(document_id) = context.portfolio.active_document_id else { return };
				self.after_navigation_ready.entry(document_id).or_default().extend(messages);
			}
			DeferMessage::SetGraphSubmissionIndex { execution_id } => {
				self.current_graph_submission_id = execution_id + 1;
			}
			DeferMessage::TriggerGraphRun { execution_id, document_id } => {
				let active_document_id = context.portfolio.active_document_id;
				let is_open = |id: &DocumentId| context.portfolio.documents.contains_key(id) || Some(*id) == active_document_id;
				self.after_graph_run.retain(|id, _| is_open(id));
				self.after_navigation_ready.retain(|id, _| is_open(id));

				if Some(document_id) != active_document_id {
					return;
				}
				let is_due = |awaited: &mut Awaited| awaited.document_id == document_id && awaited.submission_id <= execution_id;
				let awaited = self.awaited.take_if(is_due).map(|awaited| awaited.messages).unwrap_or_default();

				let after_graph_run = self.after_graph_run.entry(document_id).or_default();
				if after_graph_run.is_empty() && awaited.is_empty() {
					// A document opened in the background, like all but the last of several opened at once, gets its navigation once it's shown and rendered
					if self.navigation_ready {
						self.release_after_navigation_ready(document_id, responses);
					}
					return;
				}
				// Find the index of the last message we can process
				let split = after_graph_run.partition_point(|&(id, _)| id <= execution_id);
				let elements = after_graph_run.drain(..split).map(|(_, message)| message).chain(awaited);
				for message in elements.rev() {
					responses.add_front(message);
				}
				if !after_graph_run.is_empty() || self.awaited.is_some() {
					responses.add(PortfolioMessage::SubmitGraphRender { document_id, ignore_hash: false });
				}
			}
			DeferMessage::TriggerNavigationReady => {
				self.navigation_ready = true;
				let Some(document_id) = context.portfolio.active_document_id else { return };
				self.release_after_navigation_ready(document_id, responses);
			}
		}
	}

	advertise_actions!(DeferMessageDiscriminant;
	);
}

impl DeferMessageHandler {
	fn release_after_navigation_ready(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let Some(messages) = self.after_navigation_ready.remove(&document_id) else { return };
		for message in messages.into_iter().rev() {
			responses.add_front(message);
		}
	}

	/// Whether input has to wait for something, which a render only is while it's on its way.
	pub fn is_holding_input(&self, portfolio: &PortfolioMessageHandler) -> bool {
		let is_coming = |awaited: &Awaited| portfolio.active_document_id() == Some(awaited.document_id) && portfolio.executor.is_rendering(awaited.document_id);
		self.awaits_selection || self.awaited.as_ref().is_some_and(is_coming)
	}

	pub fn hold_input(&mut self, mut input: Message) {
		// A move takes the place of the one before it, and tells where that was, unless another button was pressed or let go of between them
		let is_tick = |held: &Message| matches!(held, Message::InputPreprocessor(InputPreprocessorMessage::CurrentTime { .. }));
		let last = self.held_input.iter().rposition(|held| !is_tick(held));
		if let Message::InputPreprocessor(InputPreprocessorMessage::PointerMove {
			editor_mouse_state,
			modifier_keys,
			earlier,
		}) = &mut input
			&& let Some(index) = last
			&& let Message::InputPreprocessor(InputPreprocessorMessage::PointerMove {
				editor_mouse_state: passed,
				modifier_keys: keys_then,
				earlier: passed_earlier,
			}) = &mut self.held_input[index]
			&& modifier_keys == keys_then
			&& editor_mouse_state.mouse_keys == passed.mouse_keys
		{
			passed_earlier.push(*passed);
			passed_earlier.append(earlier);
			std::mem::swap(passed_earlier, earlier);
			self.held_input.remove(index);
		}

		self.held_input.push_back(input);
	}

	/// Gives the next of the held input once there's nothing left that it has to come after.
	pub fn next_input(&mut self, portfolio: &PortfolioMessageHandler) -> Option<Message> {
		if self.is_holding_input(portfolio) {
			return None;
		}
		let active_document_id = portfolio.active_document_id();

		// Input meant for a document that's no longer the one shown isn't for another, other than letting go of keys
		if self.awaited.take().is_some_and(|awaited| Some(awaited.document_id) != active_document_id) {
			self.held_input.retain(|input| matches!(input, Message::InputPreprocessor(InputPreprocessorMessage::KeyUp { .. })));
		}
		self.held_input.pop_front()
	}
}

#[cfg(test)]
mod tests {
	use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
	use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys};
	use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
	use crate::messages::prelude::*;
	use crate::test_utils::{EditorTestUtils, capture_logged_errors};
	use glam::DVec2;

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
	async fn navigation_deferred_by_a_background_document_waits_until_it_renders() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.dispatch(DeferMessage::AfterNavigationReady { messages: vec![deferred_dialog()] });
		editor.new_document().await;

		let responses = editor.dispatch(DeferMessage::TriggerNavigationReady);
		assert!(!shows_dialog(&responses), "the first document's navigation ran on the second");

		let mut responses = editor.dispatch(PortfolioMessage::SelectDocument { document_id: first });
		responses.extend(editor.dispatch(DeferMessage::TriggerGraphRun {
			execution_id: u64::MAX,
			document_id: first,
		}));
		assert!(shows_dialog(&responses), "the first document's navigation never ran once it was shown");
	}

	#[tokio::test]
	async fn actions_deferred_without_a_document_render_nothing() {
		let mut editor = EditorTestUtils::create();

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

	#[tokio::test]
	async fn what_is_done_after_a_cut_waits_until_it_is_known_whether_text_is_selected() {
		// Nothing is selected in a text field, or there's no text field
		for (answer, first_is_left) in [(Some(String::new()), true), (None, false)] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let mut squares = Vec::new();
			for left in [0., 200.] {
				editor.draw_rect(left, 0., left + 100., 100.).await;
				squares.push(editor.get_selected_layer().await.unwrap());
			}
			editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![squares[0].to_node()] }).await;

			// Another layer is selected before the frontend answers
			editor.editor.handle_message(ClipboardMessage::Cut);
			editor.editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![squares[1].to_node()] });
			editor.handle_message(ClipboardMessage::ReadSelection { content: answer.clone(), cut: true }).await;
			editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;

			let left: Vec<LayerNodeIdentifier> = editor.active_document().metadata().all_layers().collect();
			assert_eq!(left.contains(&squares[0]), first_is_left, "{answer:?}");
			assert!(left.contains(&squares[1]), "{answer:?}");
		}
	}

	#[tokio::test]
	async fn moves_held_together_become_one_through_every_place_they_passed() {
		let moved_with = |x: f64, mouse_keys: MouseKeys| InputPreprocessorMessage::PointerMove {
			editor_mouse_state: EditorPointerState {
				editor_position: DVec2::new(x, 0.),
				mouse_keys,
				..Default::default()
			},
			modifier_keys: ModifierKeys::empty(),
			earlier: Vec::new(),
		};
		let moved = |x: f64| moved_with(x, MouseKeys::empty());
		let mut held = DeferMessageHandler::default();
		for x in [1., 2., 3.] {
			held.hold_input(InputPreprocessorMessage::CurrentTime { timestamp: x as u64 }.into());
			held.hold_input(moved(x).into());
		}

		let Some(Message::InputPreprocessor(InputPreprocessorMessage::PointerMove { editor_mouse_state, earlier, .. })) = held.held_input.pop_back() else {
			panic!("the last thing held should be a move");
		};
		assert_eq!(editor_mouse_state.editor_position.x, 3.);
		assert_eq!(earlier.iter().map(|state| state.editor_position.x).collect::<Vec<_>>(), [1., 2.]);
		let is_move = |held: &Message| matches!(held, Message::InputPreprocessor(InputPreprocessorMessage::PointerMove { .. }));
		assert!(!held.held_input.iter().any(is_move));
		assert_eq!(held.held_input.len(), 3, "the times should still be told");

		// A browser tells of a second button only by a move
		let mut held = DeferMessageHandler::default();
		for mouse_keys in [MouseKeys::LEFT, MouseKeys::LEFT | MouseKeys::RIGHT, MouseKeys::LEFT] {
			held.hold_input(moved_with(1., mouse_keys).into());
		}
		assert_eq!(held.held_input.len(), 3);
	}
}
