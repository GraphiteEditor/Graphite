use crate::application::Environment;
use crate::messages::debug::utility_types::MessageLoggingVerbosity;
use crate::messages::defer::DeferMessageContext;
use crate::messages::dialog::DialogMessageContext;
use crate::messages::layout::layout_message_handler::LayoutMessageContext;
use crate::messages::layout::utility_types::menu_sections::MenuAvailability;
use crate::messages::portfolio::document_storage_io::DocumentStoreHandle;
use crate::messages::portfolio::utility_types::PanelType;
use crate::messages::preferences::preferences_message_handler::PreferencesMessageContext;
use crate::messages::prelude::*;
use crate::node_graph_executor::NodeGraphExecutor;
use graph_craft::application_io::resource::ResourceStorage;
use std::sync::Arc;

#[derive(Debug)]
pub struct Dispatcher {
	pub(crate) environment: Environment,
	message_queues: Vec<VecDeque<Message>>,
	pub responses: Vec<FrontendMessage>,
	pub frontend_update_messages: Vec<Message>,
	pub message_handlers: DispatcherMessageHandlers,
}

#[derive(Debug)]
pub struct DispatcherMessageHandlers {
	pub animation_message_handler: AnimationMessageHandler,
	app_window_message_handler: AppWindowMessageHandler,
	pub(crate) future_message_handler: FutureMessageHandler,
	broadcast_message_handler: BroadcastMessageHandler,
	clipboard_message_handler: ClipboardMessageHandler,
	pub(crate) color_picker_message_handler: ColorPickerMessageHandler,
	context_menu_message_handler: ContextMenuMessageHandler,
	debug_message_handler: DebugMessageHandler,
	defer_message_handler: DeferMessageHandler,
	dialog_message_handler: DialogMessageHandler,
	input_preprocessor_message_handler: InputPreprocessorMessageHandler,
	key_mapping_message_handler: KeyMappingMessageHandler,
	pub(crate) layout_message_handler: LayoutMessageHandler,
	menu_bar_message_handler: MenuBarMessageHandler,
	network_message_handler: NetworkMessageHandler,
	pub(crate) portfolio_message_handler: PortfolioMessageHandler,
	preferences_message_handler: PreferencesMessageHandler,
	pub(crate) resource_storage_message_handler: ResourceStorageMessageHandler,
	pub(crate) tool_message_handler: ToolMessageHandler,
	pub(crate) viewport_message_handler: ViewportMessageHandler,
}

impl DispatcherMessageHandlers {
	fn new(environment: Environment, executor: NodeGraphExecutor, document_store: DocumentStoreHandle, future_message_handler: FutureMessageHandler) -> Self {
		Self {
			animation_message_handler: Default::default(),
			app_window_message_handler: Default::default(),
			future_message_handler,
			broadcast_message_handler: Default::default(),
			clipboard_message_handler: Default::default(),
			color_picker_message_handler: Default::default(),
			context_menu_message_handler: Default::default(),
			debug_message_handler: Default::default(),
			defer_message_handler: Default::default(),
			dialog_message_handler: Default::default(),
			input_preprocessor_message_handler: Default::default(),
			key_mapping_message_handler: KeyMappingMessageHandler::new(environment),
			layout_message_handler: Default::default(),
			menu_bar_message_handler: Default::default(),
			network_message_handler: Default::default(),
			portfolio_message_handler: PortfolioMessageHandler::new(executor, document_store),
			preferences_message_handler: Default::default(),
			resource_storage_message_handler: Default::default(),
			tool_message_handler: Default::default(),
			viewport_message_handler: Default::default(),
		}
	}
}

/// For optimization, these messages are deferred to the end of the outermost queue, where equal copies are dropped.
/// Each must only refresh a cache, a layout, the frontend, or a render from the current state, so one run at the end matches running every copy.
const SIDE_EFFECT_FREE_MESSAGES: &[MessageDiscriminant] = &[
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::DocumentStructureChanged)),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::NodeGraph(
		NodeGraphMessageDiscriminant::RunDocumentGraph,
	))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::NodeGraph(
		NodeGraphMessageDiscriminant::UpdateLayerPanel,
	))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::NodeGraph(
		NodeGraphMessageDiscriminant::UpdateLayersInView,
	))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::NodeGraph(
		NodeGraphMessageDiscriminant::SendSelectedNodes,
	))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::NodeGraph(
		NodeGraphMessageDiscriminant::UpdateGraphBarRight,
	))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::SubmitActiveGraphRender),
	MessageDiscriminant::MenuBar(MenuBarMessageDiscriminant::SendLayout),
	#[cfg(not(target_family = "wasm"))]
	MessageDiscriminant::Frontend(FrontendMessageDiscriminant::UpdateUIScale),
];
/// Since we don't need to update the frontend multiple times per frame,
/// we have a set of messages which we will buffer until the next frame is requested.
const FRONTEND_UPDATE_MESSAGES: &[MessageDiscriminant] = &[
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::Inspector(InspectorMessageDiscriminant::Refresh))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::UpdateDocumentWidgets),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::Overlays(OverlaysMessageDiscriminant::Draw))),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::RenderRulers)),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::RenderScrollbars)),
	MessageDiscriminant::Frontend(FrontendMessageDiscriminant::UpdateDocumentLayerStructure),
];
const DEBUG_MESSAGE_BLOCK_LIST: &[MessageDiscriminant] = &[
	MessageDiscriminant::Broadcast(BroadcastMessageDiscriminant::TriggerEvent(EventMessageDiscriminant::AnimationFrame)),
	MessageDiscriminant::Animation(AnimationMessageDiscriminant::IncrementFrameCounter),
	MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::AutoSaveAllDocuments),
	MessageDiscriminant::Tool(ToolMessageDiscriminant::SnappingTick),
	MessageDiscriminant::Tool(ToolMessageDiscriminant::Text(TextToolMessageDiscriminant::BlinkCaret)),
];
// TODO: Find a way to combine these with the list above. We use strings for now since these are the standard variant names used by multiple messages. But having these also type-checked would be best.
const DEBUG_MESSAGE_ENDING_BLOCK_LIST: &[&str] = &["PointerMove", "PointerOutsideViewport", "Overlays", "Draw", "CurrentTime", "Time"];

/// Whether a message from outside of the editor is something the user did, or tells when they did it, rather than a result.
fn is_input(message: &Message) -> bool {
	match message {
		// This answers a cut or copy that input may be held for
		Message::Clipboard(message) => !matches!(message, ClipboardMessage::ReadSelection { .. }),
		Message::InputPreprocessor(_) | Message::Layout(_) | Message::ColorPicker(_) | Message::ContextMenu(_) | Message::Tool(_) => true,
		Message::Portfolio(message) => matches!(
			message,
			PortfolioMessage::Document(_)
				| PortfolioMessage::Ingest(_)
				| PortfolioMessage::History(_)
				| PortfolioMessage::SelectDocument { .. }
				| PortfolioMessage::CloseDocumentWithConfirmation { .. }
		),
		_ => false,
	}
}

impl Dispatcher {
	pub fn new(
		environment: Environment,
		resource_storage: Arc<dyn ResourceStorage>,
		document_store: DocumentStoreHandle,
		executor: NodeGraphExecutor,
		future_message_handler: FutureMessageHandler,
	) -> Self {
		let mut s = Self {
			environment,
			message_queues: Vec::new(),
			responses: Vec::new(),
			frontend_update_messages: Vec::new(),
			message_handlers: DispatcherMessageHandlers::new(environment, executor, document_store, future_message_handler),
		};
		s.message_handlers.resource_storage_message_handler = ResourceStorageMessageHandler::new(resource_storage);
		s
	}

	// If the deepest queues (higher index in queues list) are now empty (after being popped from) then remove them
	fn cleanup_queues(&mut self, leave_last: bool) {
		while self.message_queues.last().filter(|queue| queue.is_empty()).is_some() {
			if leave_last && self.message_queues.len() == 1 {
				break;
			}
			self.message_queues.pop();
		}
	}

	/// Add a message to a queue so that it can be executed.
	/// If `process_after_all_current` is set, all currently queued messages (including children) will be processed first.
	/// If not set, it (and its children) will be processed as soon as possible.
	pub fn schedule_execution(message_queues: &mut Vec<VecDeque<Message>>, process_after_all_current: bool, messages: impl IntoIterator<Item = Message>) {
		match message_queues.first_mut() {
			// If there are currently messages being processed and we are processing after them, add to the end of the first queue
			Some(queue) if process_after_all_current => queue.extend(messages),
			// In all other cases, make a new inner queue and add our message there
			_ => message_queues.push(VecDeque::from_iter(messages)),
		}
	}

	/// Handles a message from outside of the editor, unless it's input that has to wait for what was asked for before it to be rendered and carried out.
	pub fn receive_message(&mut self, message: Message) {
		if let Message::Batched { messages } = message {
			messages.into_iter().for_each(|message| self.receive_message(message));
			return;
		}

		if is_input(&message) && self.message_handlers.defer_message_handler.is_holding_input(&self.message_handlers.portfolio_message_handler) {
			self.message_handlers.defer_message_handler.hold_input(message);
		} else {
			self.handle_message(message, true);
		}

		while let Some(input) = self.message_handlers.defer_message_handler.next_input(&self.message_handlers.portfolio_message_handler) {
			// Tools go by what they last drew, which would have been after the input before this
			if let Some(index) = self.frontend_update_messages.iter().position(|message| *message == OverlaysMessage::Draw.into()) {
				let draw = self.frontend_update_messages.remove(index);
				self.handle_message(draw, true);
			}

			self.handle_message(input, true);
		}
	}

	pub fn handle_message<T: Into<Message>>(&mut self, message: T, process_after_all_current: bool) {
		let message = message.into();

		// If we are not maintaining the buffer, simply add to the current queue
		Self::schedule_execution(&mut self.message_queues, process_after_all_current, [message]);

		while let Some(message) = self.message_queues.last_mut().and_then(VecDeque::pop_front) {
			// Skip processing of this message if it will be processed later (at the end of the shallowest level queue)
			if FRONTEND_UPDATE_MESSAGES.contains(&message.to_discriminant()) {
				let already_in_queue = self.message_queues.first().is_some_and(|queue| queue.contains(&message));
				if already_in_queue {
					self.cleanup_queues(false);
					continue;
				} else if self.message_queues.len() > 1 {
					if !self.frontend_update_messages.contains(&message) {
						self.frontend_update_messages.push(message);
					}
					self.cleanup_queues(false);
					continue;
				}
			}
			if SIDE_EFFECT_FREE_MESSAGES.contains(&message.to_discriminant()) {
				let already_in_queue = self.message_queues.first().filter(|queue| queue.contains(&message)).is_some();
				if already_in_queue {
					self.log_deferred_message(&message, &self.message_queues, self.message_handlers.debug_message_handler.message_logging_verbosity);
					self.cleanup_queues(false);
					continue;
				} else if self.message_queues.len() > 1 {
					self.log_deferred_message(&message, &self.message_queues, self.message_handlers.debug_message_handler.message_logging_verbosity);
					self.cleanup_queues(true);
					self.message_queues[0].add(message);
					continue;
				}
			}

			// Print the message at a verbosity level of `info`
			self.log_message(&message, &self.message_queues, self.message_handlers.debug_message_handler.message_logging_verbosity);

			// Create a new queue for the child messages
			let mut queue = VecDeque::new();

			// Process the action by forwarding it to the relevant message handler, or saving the FrontendMessage to be sent to the frontend
			match message {
				Message::Animation(message) => {
					if let AnimationMessage::IncrementFrameCounter = &message {
						self.message_queues[0].extend(self.frontend_update_messages.drain(..));
					}
					let context = AnimationMessageContext {
						portfolio: &self.message_handlers.portfolio_message_handler,
					};
					self.message_handlers.animation_message_handler.process_message(message, &mut queue, context);
				}
				Message::AppWindow(message) => {
					self.message_handlers.app_window_message_handler.process_message(message, &mut queue, ());
				}
				Message::Future(message) => {
					self.message_handlers.future_message_handler.process_message(message, &mut queue, ());
				}
				Message::Broadcast(message) => self.message_handlers.broadcast_message_handler.process_message(message, &mut queue, ()),
				Message::Clipboard(message) => {
					let context = ClipboardMessageContext {
						portfolio: &mut self.message_handlers.portfolio_message_handler,
						current_tool: &self.message_handlers.tool_message_handler.tool_state.tool_data.active_tool_type,
						resource_storage: &self.message_handlers.resource_storage_message_handler,
					};
					self.message_handlers.clipboard_message_handler.process_message(message, &mut queue, context);
				}
				Message::ColorPicker(message) => {
					let context = ColorPickerMessageContext {
						input: &self.message_handlers.input_preprocessor_message_handler,
						viewport: &self.message_handlers.viewport_message_handler,
					};
					self.message_handlers.color_picker_message_handler.process_message(message, &mut queue, context);
				}
				Message::ContextMenu(message) => {
					let context = ContextMenuMessageContext {
						portfolio: &mut self.message_handlers.portfolio_message_handler,
					};
					self.message_handlers.context_menu_message_handler.process_message(message, &mut queue, context);
				}
				Message::Debug(message) => {
					self.message_handlers.debug_message_handler.process_message(message, &mut queue, ());
				}
				Message::Defer(message) => {
					let context = DeferMessageContext {
						portfolio: &self.message_handlers.portfolio_message_handler,
					};
					self.message_handlers.defer_message_handler.process_message(message, &mut queue, context);
				}
				Message::Dialog(message) => {
					let context = DialogMessageContext {
						environment: self.environment,
						portfolio: &self.message_handlers.portfolio_message_handler,
						preferences: &self.message_handlers.preferences_message_handler,
					};
					self.message_handlers.dialog_message_handler.process_message(message, &mut queue, context);
				}
				Message::Frontend(message) => {
					self.responses.push(message);
				}
				Message::InputPreprocessor(message) => {
					self.message_handlers.input_preprocessor_message_handler.process_message(
						message,
						&mut queue,
						InputPreprocessorMessageContext {
							environment: self.environment,
							viewport: &self.message_handlers.viewport_message_handler,
						},
					);
				}
				Message::KeyMapping(message) => {
					let input = &self.message_handlers.input_preprocessor_message_handler;
					let actions = self.collect_actions();

					self.message_handlers.key_mapping_message_handler.process_message(
						message,
						&mut queue,
						KeyMappingMessageContext {
							environment: self.environment,
							input,
							actions,
						},
					);
				}
				Message::Layout(message) => {
					let action_input_mapping = &|action_to_find: &MessageDiscriminant| self.message_handlers.key_mapping_message_handler.action_input_mapping(action_to_find, self.environment);
					let context = LayoutMessageContext {
						environment: self.environment,
						action_input_mapping,
					};

					self.message_handlers.layout_message_handler.process_message(message, &mut queue, context);
				}
				Message::Network(message) => {
					self.message_handlers.network_message_handler.process_message(message, &mut queue, NetworkMessageContext {});
				}
				Message::ResourceStorage(message) => {
					self.message_handlers
						.resource_storage_message_handler
						.process_message(message, &mut queue, ResourceStorageMessageContext {});
				}
				Message::Portfolio(message) => {
					self.message_handlers.portfolio_message_handler.process_message(
						message,
						&mut queue,
						PortfolioMessageContext {
							environment: self.environment,
							ipp: &self.message_handlers.input_preprocessor_message_handler,
							preferences: &self.message_handlers.preferences_message_handler,
							current_tool: &self.message_handlers.tool_message_handler.tool_state.tool_data.active_tool_type,
							tool_edit_target: &self.message_handlers.tool_message_handler.edit_target,
							tools: &self.message_handlers.tool_message_handler,
							timing_information: self
								.message_handlers
								.animation_message_handler
								.timing_information(self.message_handlers.portfolio_message_handler.active_document_id),
							animation: &self.message_handlers.animation_message_handler,
							viewport: &self.message_handlers.viewport_message_handler,
							resource_storage: &self.message_handlers.resource_storage_message_handler,
						},
					);
				}
				Message::MenuBar(message) => {
					let menu_bar_message_handler = &mut self.message_handlers.menu_bar_message_handler;

					menu_bar_message_handler.focus_document = self.message_handlers.portfolio_message_handler.workspace.panel_layout.focus_document;
					let layout = &self.message_handlers.portfolio_message_handler.workspace.panel_layout;
					menu_bar_message_handler.data_panel_open = layout.is_panel_present(PanelType::Data);
					menu_bar_message_handler.collaboration_panel_open = layout.is_panel_present(PanelType::Collaboration);
					menu_bar_message_handler.history_panel_open = layout.is_panel_present(PanelType::History);
					menu_bar_message_handler.layers_panel_open = layout.is_panel_present(PanelType::Layers);
					menu_bar_message_handler.inspector_open = layout.is_panel_present(PanelType::Inspector);
					menu_bar_message_handler.message_logging_verbosity = self.message_handlers.debug_message_handler.message_logging_verbosity;

					let portfolio = &mut self.message_handlers.portfolio_message_handler;
					menu_bar_message_handler.availability = MenuAvailability::new(portfolio);
					let active_document = portfolio.active_document_id.and_then(|document_id| portfolio.documents.get(&document_id));
					menu_bar_message_handler.canvas_tilted = active_document.is_some_and(|document| document.document_ptz.tilt() != 0.);
					menu_bar_message_handler.canvas_flipped = active_document.is_some_and(|document| document.document_ptz.flip);
					menu_bar_message_handler.rulers_visible = active_document.is_some_and(|document| document.rulers_visible);
					menu_bar_message_handler.guides_visible = active_document.is_some_and(|document| document.guides.settings.visible);
					menu_bar_message_handler.guides_locked = active_document.is_some_and(|document| document.guides.settings.locked);
					menu_bar_message_handler.has_guides = active_document.is_some_and(|document| !document.guides.lines.is_empty());

					menu_bar_message_handler.process_message(message, &mut queue, ());
				}
				Message::Preferences(message) => {
					let context = PreferencesMessageContext {
						tool_message_handler: &self.message_handlers.tool_message_handler,
					};

					self.message_handlers.preferences_message_handler.process_message(message, &mut queue, context);
				}
				Message::Tool(message) => {
					let Some(document_id) = self.message_handlers.portfolio_message_handler.active_document_id() else {
						warn!("Called ToolMessage without an active document.\nGot {message:?}");
						self.cleanup_queues(false);
						continue;
					};
					let Some(document) = self.message_handlers.portfolio_message_handler.documents.get_mut(&document_id) else {
						warn!("Called ToolMessage with an invalid active document.\nGot {message:?}");
						self.cleanup_queues(false);
						continue;
					};

					let context = ToolMessageContext {
						resource_storage: &self.message_handlers.resource_storage_message_handler,
						environment: self.environment,
						document_id,
						document,
						input: &self.message_handlers.input_preprocessor_message_handler,
						fonts: &self.message_handlers.portfolio_message_handler.fonts,
						node_graph: &self.message_handlers.portfolio_message_handler.executor,
						preferences: &self.message_handlers.preferences_message_handler,
						viewport: &self.message_handlers.viewport_message_handler,
					};

					self.message_handlers.tool_message_handler.process_message(message, &mut queue, context);
				}
				Message::Viewport(message) => {
					self.message_handlers.viewport_message_handler.process_message(message, &mut queue, ());
				}
				// Messages
				Message::Wake => {
					queue.add(PortfolioMessage::PollNodeGraphEvaluation);
					queue.add(FutureMessage::Drain);
				}
				Message::Batched { messages } => {
					messages.into_iter().for_each(|message| self.handle_message(message, false));
				}
				Message::NoOp => {}
			}

			// If there are child messages, append the queue to the list of queues
			if !queue.is_empty() {
				self.message_queues.push(queue);
			}

			self.cleanup_queues(false);
		}
	}

	pub fn collect_actions(&self) -> ActionList {
		// TODO: Reduce the number of heap allocations
		let mut list = Vec::new();
		list.extend(self.message_handlers.app_window_message_handler.actions());
		list.extend(self.message_handlers.clipboard_message_handler.actions());
		list.extend(self.message_handlers.dialog_message_handler.actions());
		let mut animation_actions = self.message_handlers.animation_message_handler.actions();
		// Left out during a snapping gesture, where Shift can be held while tapping or holding Space
		if self.message_handlers.tool_message_handler.snap_session.in_gesture() {
			let toggle_playback: MessageDiscriminant = AnimationMessageDiscriminant::ToggleLivePreview.into();
			animation_actions.iter_mut().for_each(|actions| actions.retain(|action| *action != toggle_playback));
		}
		list.extend(animation_actions);
		list.extend(self.message_handlers.input_preprocessor_message_handler.actions());
		list.extend(self.message_handlers.key_mapping_message_handler.actions());
		list.extend(self.message_handlers.debug_message_handler.actions());
		if self.message_handlers.color_picker_message_handler.is_sampling() {
			list.extend(self.message_handlers.color_picker_message_handler.actions());
		} else if let Some(document) = self.message_handlers.portfolio_message_handler.active_document()
			&& !document.graph_view_overlay_open
		{
			list.extend(self.message_handlers.tool_message_handler.actions_with_preferences(&self.message_handlers.preferences_message_handler));
		}
		list.extend(self.message_handlers.portfolio_message_handler.actions());

		// Sampling a color also takes the pointer from the graph laid over the viewport
		if self.message_handlers.color_picker_message_handler.is_sampling() {
			let of_graph = |action: &MessageDiscriminant| {
				matches!(
					action,
					MessageDiscriminant::Portfolio(PortfolioMessageDiscriminant::Document(DocumentMessageDiscriminant::NodeGraph(_)))
				)
			};
			for actions in &mut list {
				actions.retain(|action| !of_graph(action));
			}
		}

		list
	}

	/// Create the tree structure for logging the messages as a tree
	fn create_indents(queues: &[VecDeque<Message>]) -> String {
		String::from_iter(queues.iter().enumerate().skip(1).map(|(index, queue)| {
			if index == queues.len() - 1 {
				if queue.is_empty() { "└── " } else { "├── " }
			} else if queue.is_empty() {
				"   "
			} else {
				"│    "
			}
		}))
	}

	/// Logs a message that is about to be executed, either as a tree
	/// with a discriminant or the entire payload (depending on settings)
	fn log_message(&self, message: &Message, queues: &[VecDeque<Message>], message_logging_verbosity: MessageLoggingVerbosity) {
		let discriminant = MessageDiscriminant::from(message);
		let is_blocked =
			|discriminant| DEBUG_MESSAGE_BLOCK_LIST.contains(&discriminant) || DEBUG_MESSAGE_ENDING_BLOCK_LIST.iter().any(|blocked_name| discriminant.local_name().ends_with(blocked_name));
		let is_batch_all_blocked = if let Message::Batched { messages } = message {
			messages.iter().all(|message| is_blocked(MessageDiscriminant::from(message)))
		} else {
			false
		};

		if !is_blocked(discriminant) && !is_batch_all_blocked {
			match message_logging_verbosity {
				MessageLoggingVerbosity::Off => {}
				MessageLoggingVerbosity::Names => {
					info!("{}{:?}", Self::create_indents(queues), message.to_discriminant());
				}
				MessageLoggingVerbosity::Contents => {
					if !(matches!(message, Message::InputPreprocessor(_))) {
						info!("Message: {}{:?}", Self::create_indents(queues), message);
					}
				}
			}
		}
	}

	/// Logs into the tree that the message is in the side effect free messages and its execution will be deferred
	fn log_deferred_message(&self, message: &Message, queues: &[VecDeque<Message>], message_logging_verbosity: MessageLoggingVerbosity) {
		if let MessageLoggingVerbosity::Names = message_logging_verbosity {
			info!("{}Deferred \"{:?}\" because it's a SIDE_EFFECT_FREE_MESSAGE", Self::create_indents(queues), message.to_discriminant());
		}
	}
}

#[cfg(test)]
mod test {
	use crate::messages::portfolio::ingest::utility_types::{DataTransferItem, IngestAction};
	pub use crate::test_utils::test_prelude::*;

	#[tokio::test]
	async fn switching_documents_and_tools_does_not_add_event_listeners() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first_document = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.new_document().await;
		let second_document = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.select_tool(ToolType::Select).await;

		let listener_count = |editor: &EditorTestUtils| editor.editor.dispatcher.message_handlers.broadcast_message_handler.listener_count();
		let initial_listener_count = listener_count(&editor);

		for _ in 0..3 {
			for document_id in [first_document, second_document] {
				editor.handle_message(PortfolioMessage::SelectDocument { document_id }).await;
			}
			editor.select_tool(ToolType::Path).await;
			editor.select_tool(ToolType::Select).await;

			// Last, since a document switch would restore anything the graph's opening and closing drop
			editor.handle_message(DocumentMessage::GraphViewOverlayToggle).await;
			editor.handle_message(DocumentMessage::GraphViewOverlayToggle).await;
		}

		assert_eq!(listener_count(&editor), initial_listener_count);
	}

	#[tokio::test]
	/// This test will fail when you make changes to the underlying serialization format for a document.
	async fn check_if_demo_art_opens() {
		use crate::messages::layout::utility_types::widget_prelude::*;

		let print_problem_to_terminal_on_failure = |value: &String| {
			println!();
			println!("-------------------------------------------------");
			println!("Failed test due to receiving a DisplayDialogError while loading a Graphite demo file.");
			println!();
			println!("NOTE:");
			println!("Document upgrading isn't performed in tests like when opening in the actual editor.");
			println!("You may need to open and re-save a document in the editor to apply its migrations.");
			println!();
			println!("DisplayDialogError details:");
			println!();
			println!("Description:");
			println!("{value}");
			println!("-------------------------------------------------");
			println!();

			panic!()
		};

		let mut editor = EditorTestUtils::create();

		// UNCOMMENT THIS FOR RUNNING UNDER MIRI
		//
		// let files = [
		// 	include_bytes!("../../demo-artwork/changing-seasons.gsd"),
		// 	include_bytes!("../../demo-artwork/isometric-fountain.gsd"),
		// 	include_bytes!("../../demo-artwork/painted-dreams.gsd"),
		// 	include_bytes!("../../demo-artwork/procedural-string-lights.gsd"),
		// 	include_bytes!("../../demo-artwork/parametric-dunescape.gsd"),
		// 	include_bytes!("../../demo-artwork/red-dress.gsd"),
		// 	include_bytes!("../../demo-artwork/valley-of-spires.gsd"),
		// ];
		// for (id, data) in files.iter().enumerate() {
		// let document_name = format!("document {id}");

		for (document_name, _, file_name) in crate::messages::dialog::simple_dialogs::ARTWORK {
			let data = std::fs::read(format!("../demo-artwork/{file_name}")).unwrap();

			assert!(
				document_container::archive::ArchiveFormat::detect(&data).is_some(),
				"Demo artwork '{document_name}' is not a .gsd archive (remember to open and re-save it in Graphite)",
			);

			let responses = editor.dispatch(IngestMessage::Ingest {
				content: DataTransferItem::from_file(file_name.into(), None, data).into(),
				action: IngestAction::Open,
			});

			// Check if the graph renders
			if let Err(e) = editor.eval_graph_until_finished().await {
				print_problem_to_terminal_on_failure(&format!("Failed to evaluate the graph for document '{document_name}':\n{e}"));
			}

			for response in responses {
				// Check for the existence of the file format incompatibility warning dialog after opening the test file
				if let FrontendMessage::UpdateLayout {
					layout_target: LayoutTarget::DialogColumn1,
					diff,
				} = response
					&& let DiffUpdate::Layout(sub_layout) = &diff[0].new_value
					&& let LayoutGroup::Row(WidgetRow { widgets }) = &sub_layout.0[0]
					&& let Widget::TextLabel(TextLabel { value, .. }) = &*widgets[0].widget
				{
					print_problem_to_terminal_on_failure(value);
				}
			}
		}
	}
}
