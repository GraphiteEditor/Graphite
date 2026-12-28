use super::document::utility_types::document_metadata::LayerNodeIdentifier;
use super::persistent_state::{PersistentStateMessage, PersistentStateMessageContext, PersistentStateMessageHandler};
use super::status_bar::StatusBarInfo;
use super::tab_sync::{TabPacket, TabRoom};
use super::utility_types::PanelType;
use crate::application::{Environment, generate_uuid};
use crate::consts::{DEFAULT_DOCUMENT_NAME, FILE_EXTENSION, LEGACY_FILE_EXTENSION};
use crate::messages::animation::TimingInformation;
use crate::messages::dialog::simple_dialogs;
use crate::messages::frontend::utility_types::{DocumentInfo, PersistedState, SessionStatus};
use crate::messages::input_mapper::utility_types::keyboard::{Key, KeysGroup, LabeledShortcut};
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::input_mapper::utility_types::misc::ActionShortcut;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::DocumentMessageContext;
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::graph_ui;
use crate::messages::portfolio::document_storage_io::{
	DocumentContents, DocumentStoreHandle, attach_container, close_stored_document, copy_guest_storage, list_stored_documents, load_legacy_document, load_stored_document,
	mark_stored_document_removed, open_document_file, open_guest_storage, open_takeover_container, remove_stored_document, remove_undecoded_document, wait_for_held_document,
};
use crate::messages::preferences::SelectionMode;
use crate::messages::prelude::*;
use crate::messages::resource_storage::ResourcesHandle;
use crate::messages::tool::common_functionality::edit_target::EditTarget;
use crate::messages::tool::utility_types::{HintData, ToolType};
use crate::messages::viewport::ToPhysical;
use crate::node_graph_executor::NodeGraphExecutor;
use document_container::AnyContainer;
use document_format::GsdV1;
use document_graph_storage::Declarations;
use glam::{DAffine2, DVec2};
use graph_craft::document::NodeId;
use graphene_std::renderer::Quad;
use peer_transport::SessionToken;
use std::path::{Path, PathBuf};
use std::vec;

#[derive(ExtractField)]
pub struct PortfolioMessageContext<'a> {
	pub environment: Environment,
	pub ipp: &'a InputPreprocessorMessageHandler,
	pub preferences: &'a PreferencesMessageHandler,
	pub animation: &'a AnimationMessageHandler,
	pub current_tool: &'a ToolType,
	pub tool_edit_target: &'a EditTarget,
	pub tools: &'a ToolMessageHandler,
	pub timing_information: TimingInformation,
	pub viewport: &'a ViewportMessageHandler,
	pub resource_storage: &'a ResourceStorageMessageHandler,
}

#[derive(Debug, ExtractField)]
pub struct PortfolioMessageHandler {
	pub documents: HashMap<DocumentId, DocumentMessageHandler>,
	loading_documents: HashMap<DocumentId, DocumentInfo>,
	document_ids: VecDeque<DocumentId>,
	pub(crate) active_document_id: Option<DocumentId>,
	pub(super) document_export: DocumentExportMessageHandler,
	failed_documents: FailedDocumentsMessageHandler,
	persistent_state: PersistentStateMessageHandler,
	pub fonts: FontsMessageHandler,
	ingest: IngestMessageHandler,
	history: HistoryMessageHandler,
	sync: SyncMessageHandler,
	pub executor: NodeGraphExecutor,
	pub selection_mode: SelectionMode,
	pub workspace: WorkspaceMessageHandler,
	document_store: DocumentStoreHandle,
	pending_opens: usize,
	restore_select: Option<DocumentId>,
	/// The stored document being decoded. Only one decodes at a time to bound memory.
	decoding: Option<DocumentId>,
	/// The document that would be to blame if the editor crashed now, from before it is decoded until its first render.
	opening_document: Option<DocumentId>,
	/// Documents that crashed the editor when opened, which stay closed until the user tries one again.
	crashed_documents: HashSet<DocumentId>,
	/// The document whose opening ended the previous session, until the user is told of it once the stored documents are listed.
	crashed_last_session: Option<DocumentId>,
	crash_log: Option<String>,
	/// Documents decoded after the selected one, such as shared ones whose sessions go on.
	queued_decodes: VecDeque<DocumentId>,
	store_unavailable: bool,
	/// Set when some documents are stored where they can't be listed, so the resources only they use look unused.
	keeps_unused_resources: bool,
	/// Files being opened into containers this tab already holds, which the store listing must not restore.
	opening_files: HashSet<DocumentId>,
	/// Documents another tab writes. Selecting one joins that tab's room, and it is taken over once that tab lets it go.
	written_elsewhere: HashSet<DocumentId>,
	joining: HashSet<DocumentId>,
	/// Whether a document changed, opened, failed to open, or closed since unused resources were last collected.
	resource_collection_due: bool,
	/// The persisted session's documents, kept aside until the store listing tells which of them this tab can open.
	/// The session isn't written back while this is `Some`, since this tab doesn't know its documents yet.
	restoring_documents: Option<Vec<DocumentInfo>>,
	tabs: Option<TabRoom>,
	/// Documents opened here that the other windows learn about once their storage is attached.
	unannounced: HashSet<DocumentId>,
	/// Documents whose storage failed to open, so their autosaves don't outlive the app.
	kept_in_memory: HashSet<DocumentId>,
	/// Closed documents, which a window that has not heard of the close yet may still list.
	closed: HashSet<DocumentId>,
	/// The saved flag of each tab as the other windows know it, so only a change is sent to them.
	shared_saved_flags: HashMap<DocumentId, bool>,
	shared_session_tokens: HashMap<DocumentId, Option<String>>,
	status_bar_info: StatusBarInfo,
	/// Documents renamed before they were decoded, with a stored name that is still the old one.
	renamed_while_loading: HashSet<DocumentId>,
}

#[message_handler_data]
impl MessageHandler<PortfolioMessage, PortfolioMessageContext<'_>> for PortfolioMessageHandler {
	fn process_message(&mut self, message: PortfolioMessage, responses: &mut VecDeque<Message>, context: PortfolioMessageContext) {
		let PortfolioMessageContext {
			environment,
			ipp,
			preferences,
			animation,
			current_tool,
			tool_edit_target,
			tools,
			timing_information,
			viewport,
			resource_storage,
		} = context;

		// Tool messages are dropped while the active document is still loading, so nothing can wait on finishing the text then
		let typing_text = self.active_document().is_some() && tools.tool_state.tool_data.active_tool().uncommitted_text().is_some();

		match message {
			// Sub-messages
			PortfolioMessage::Document(message) => {
				if let Some(document_id) = self.active_document_id
					&& let Some(document) = self.documents.get_mut(&document_id)
				{
					let document_inputs = DocumentMessageContext {
						active_tools: Some(tools),
						document_id,
						environment,
						ipp,
						fonts: &self.fonts,
						executor: &mut self.executor,
						current_tool,
						tool_edit_target,
						preferences,
						viewport,
						resource_storage,
						data_panel_open: self.workspace.panel_layout.is_panel_visible(PanelType::Data) && !self.workspace.panel_layout.focus_document,
						layers_panel_open: self.workspace.panel_layout.is_panel_visible(PanelType::Layers) && !self.workspace.panel_layout.focus_document,
						inspector_open: self.workspace.panel_layout.is_panel_visible(PanelType::Inspector) && !self.workspace.panel_layout.focus_document,
					};
					document.process_message(message, responses, document_inputs);
					refresh_transaction_edited_nodes(document, true, responses);
				}
			}
			PortfolioMessage::PersistentState(message) => {
				if self.restoring_documents.is_some() && matches!(message, PersistentStateMessage::WriteState) {
					return;
				}

				let mut persisted_state = self.persisted_state_snapshot();
				// Closing a browser tab while it opens a document would look like a crash
				if environment.is_web() {
					persisted_state.opening_document = None;
				}
				let context = PersistentStateMessageContext { persisted_state };
				self.persistent_state.process_message(message, responses, context);
			}
			PortfolioMessage::DocumentExport(message) => {
				let active_document = self.active_document_id.and_then(|document_id| Some((document_id, self.documents.get(&document_id)?)));
				let context = DocumentExportMessageContext {
					active_document,
					executor: &mut self.executor,
					environment,
				};
				self.document_export.process_message(message, responses, context);
			}
			PortfolioMessage::FailedDocuments(message) => {
				let context = FailedDocumentsMessageContext { document_store: &self.document_store };
				self.failed_documents.process_message(message, responses, context);
			}
			PortfolioMessage::Fonts(message) => {
				let context = FontsMessageContext { current_time: ipp.time };
				self.fonts.process_message(message, responses, context);
			}
			PortfolioMessage::Ingest(message) => {
				let context = IngestMessageContext {
					document_open: self.active_document().is_some(),
				};
				self.ingest.process_message(message, responses, context);
			}
			PortfolioMessage::History(message) => {
				let context = HistoryMessageContext {
					documents: &mut self.documents,
					active_document_id: self.active_document_id,
					panel_open: self.workspace.panel_layout.is_panel_visible(PanelType::History) && !self.workspace.panel_layout.focus_document,
				};
				self.history.process_message(message, responses, context);
			}
			PortfolioMessage::Sync(message) => {
				if let SyncMessage::Join { token } = &message
					&& let Some(document_id) = self.document_in_session(token)
				{
					responses.add(PortfolioMessage::SelectDocument { document_id });
					return;
				}

				let context = SyncMessageContext {
					environment,
					documents: &mut self.documents,
					active_document_id: self.active_document_id,
					resource_storage,
					preferences,
					ipp,
					viewport,
					tools,
					document_store: &self.document_store,
				};
				self.sync.process_message(message, responses, context);
			}
			PortfolioMessage::Workspace(message) => {
				let context = WorkspaceMessageContext {
					has_active_document: self.active_document_id.is_some(),
					has_no_documents: self.document_ids.is_empty(),
				};
				self.workspace.process_message(message, responses, context);
				self.end_history_preview_without_panel(responses);
			}

			// Messages
			PortfolioMessage::Init => {
				// A frontend restarted after a crash doesn't know that the one before was asked for its selected text
				responses.add(DeferMessage::SelectionRead);

				// Tell frontend to load persistent preferences
				responses.add(FrontendMessage::TriggerLoadPreferences);

				let hold_tab = self.document_store.locks().hold_tab();
				responses.add(async {
					hold_tab.await;
					Message::NoOp
				});
				responses.add(PersistentStateMessage::ReadState);

				// Initialize the frontend with environment information
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::UpdatePlatform { platform: environment.into() });

				// Before loading any documents, initially prepare the welcome screen buttons layout
				responses.add(PortfolioMessage::RequestWelcomeScreenButtonsLayout);

				// Tell frontend to load documents passed in as launch arguments
				responses.add(FrontendMessage::TriggerOpenLaunchDocuments);

				// Display the menu bar at the top of the window
				responses.add(MenuBarMessage::SendLayout);

				// Send the initial workspace panel layout to the frontend
				responses.add(WorkspaceMessage::UpdatePanelsLayout);

				// Request status bar info layout
				responses.add(PortfolioMessage::RequestStatusBarInfoLayout);

				// Send shortcuts for widgets created in the frontend which need shortcut tooltips, labeled here since they bypass the layout system
				let shortcut = |keys: &[Key]| Some(ActionShortcut::Shortcut(LabeledShortcut::new(KeysGroup(keys.to_vec()), environment)));
				responses.add(FrontendMessage::SendShortcutFullscreen {
					shortcut: shortcut(&[Key::F11]),
					shortcut_mac: shortcut(&[Key::Control, Key::Command, Key::KeyF]),
				});
				responses.add(FrontendMessage::SendShortcutAltClick {
					shortcut: shortcut(&[Key::Alt, Key::MouseLeft]),
				});
				responses.add(FrontendMessage::SendShortcutShiftClick {
					shortcut: shortcut(&[Key::Shift, Key::MouseLeft]),
				});
				responses.add(FrontendMessage::SendShortcutClick {
					shortcut: shortcut(&[Key::MouseLeft]),
				});

				if let Some(document_id) = self.active_document_id {
					responses.add(PortfolioMessage::SelectDocument { document_id });
				}

				responses.add(DialogMessage::Redisplay);
			}
			PortfolioMessage::DocumentPassMessage { document_id, message } => {
				if let Some(document) = self.documents.get_mut(&document_id) {
					let document_inputs = DocumentMessageContext {
						active_tools: (self.active_document_id == Some(document_id)).then_some(tools),
						document_id,
						environment,
						ipp,
						fonts: &self.fonts,
						executor: &mut self.executor,
						current_tool,
						tool_edit_target,
						preferences,
						viewport,
						resource_storage,
						data_panel_open: self.workspace.panel_layout.is_panel_visible(PanelType::Data) && !self.workspace.panel_layout.focus_document,
						layers_panel_open: self.workspace.panel_layout.is_panel_visible(PanelType::Layers) && !self.workspace.panel_layout.focus_document,
						inspector_open: self.workspace.panel_layout.is_panel_visible(PanelType::Inspector) && !self.workspace.panel_layout.focus_document,
					};
					document.process_message(message, responses, document_inputs);
					refresh_transaction_edited_nodes(document, self.active_document_id == Some(document_id), responses);
				}
			}
			PortfolioMessage::AutoSaveActiveDocument => {
				if let Some(document_id) = self.active_document_id
					&& self.documents.contains_key(&document_id)
				{
					responses.add(PortfolioMessage::AutoSaveDocument { document_id });
				}
			}
			PortfolioMessage::AutoSaveAllDocuments => {
				for document_id in self.document_ids.iter() {
					if let Some(document) = self.documents.get_mut(document_id)
						&& document.with_current_state(|document| !document.is_auto_saved() || document.has_unsaved_view_settled())
					{
						responses.add(PortfolioMessage::AutoSaveDocument { document_id: *document_id });
					}
				}

				if self.resource_collection_due {
					responses.add(PortfolioMessage::GarbageCollectResources);
				}
			}
			PortfolioMessage::AutoSaveAllDocumentsThenRestart => {
				if typing_text {
					return finish_typing_before(PortfolioMessage::AutoSaveAllDocumentsThenRestart, responses);
				}
				responses.add(PortfolioMessage::AutoSaveAllDocuments);
				responses.add(PortfolioMessage::RestartIfAutoSaved);
			}
			PortfolioMessage::RestartIfAutoSaved => {
				let kept_in_memory = &self.kept_in_memory;
				let would_lose_changes = self.documents.iter_mut().any(|(document_id, document)| {
					let is_auto_saved = |document: &DocumentMessageHandler| document.is_auto_saved() && !kept_in_memory.contains(document_id);
					document.with_current_state(|document| !is_auto_saved(document) && !document.is_saved())
				});
				if would_lose_changes {
					responses.add(DialogMessage::RequestAutosaveNotWorkingDialog {
						description: "Save your documents before restarting, or their unsaved changes will be lost.".to_string(),
					});
					return;
				}

				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowRestart);
			}
			message @ (PortfolioMessage::AutoSaveDocument { document_id } | PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id }) => {
				// There's no later chance to keep the text being typed
				if matches!(message, PortfolioMessage::AutoSaveDocumentBeforeUnload { .. }) && self.active_document_id == Some(document_id) && typing_text {
					return finish_typing_before(PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id }, responses);
				}

				let Some(document) = self.documents.get_mut(&document_id) else { return };
				let Some(container) = document.container.clone() else { return };
				self.resource_collection_due = true;

				let is_unloading = matches!(message, PortfolioMessage::AutoSaveDocumentBeforeUnload { .. });
				document.with_current_state(|document| {
					let contents = DocumentContents::of(document);
					let contents_hash = contents.content_hash();
					if is_unloading && document.is_stored_as(contents_hash) {
						return;
					}

					match contents.write(&container) {
						Ok(()) => {
							document.commit_storage_snapshot(&resource_storage.resources_mut());
							document.set_auto_save_state(true);
							document.set_auto_saved_contents(contents_hash);
						}
						Err(error) => {
							document.set_auto_save_state(false);
							log::error!("Autosave of {document_id:?} failed: {error}");
							responses.add(DialogMessage::RequestAutosaveNotWorkingDialog {
								description: format!("Save your documents manually to avoid losing changes.\n\n{error}"),
							});
						}
					}
				});
				responses.add(PersistentStateMessage::WriteState);
			}
			PortfolioMessage::CancelNodeWork { node_path } => {
				self.executor.cancel_node_work(node_path);
			}
			PortfolioMessage::CloseActiveDocumentWithConfirmation => {
				if let Some(document_id) = self.active_document_id {
					responses.add(PortfolioMessage::CloseDocumentWithConfirmation { document_id });
				}
			}
			PortfolioMessage::CloseAllDocuments => {
				if self.active_document_id.is_some() {
					responses.add(EventMessage::ToolAbort);
					responses.add(ToolMessage::DeactivateTools);

					// Clear relevant UI layouts if there are no documents
					responses.add(InspectorMessage::Clear);
					responses.add(DocumentMessage::ClearLayersPanel);
					responses.add(DataPanelMessage::ClearLayout);
					HintData::clear_layout(responses);
				}

				for document_id in self.document_ids.iter().copied().collect::<Vec<_>>() {
					self.broadcast_tabs(&TabPacket::Closed(document_id));
					self.unannounced.remove(&document_id);
					self.closed.insert(document_id);
					self.close_storage(document_id, responses);
				}

				responses.add(PortfolioMessage::DestroyAllDocuments);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::CloseAllDocumentsWithConfirmation => {
				// Text being typed counts as an unsaved change
				if typing_text {
					return finish_typing_before(PortfolioMessage::CloseAllDocumentsWithConfirmation, responses);
				}

				if self.unsaved_document_names(None).is_empty() {
					responses.add(PortfolioMessage::CloseAllDocuments)
				} else {
					responses.add(DialogMessage::CloseAllDocumentsWithConfirmation)
				}
			}
			PortfolioMessage::CloseDocument { document_id } => {
				self.broadcast_tabs(&TabPacket::Closed(document_id));
				self.close_document(document_id, responses);
			}
			PortfolioMessage::CloseSavedDocument { document_id, tool_finished } => {
				let Some(document) = self.documents.get_mut(&document_id) else { return };
				if !document.with_current_state(|document| document.is_saved()) {
					return;
				}

				// Another window or person may hold work that hasn't arrived here, such as text being typed
				let is_ours_alone = document.storage().is_some_and(|gsd| !gsd.is_shared() && gsd.role().is_none());
				if !is_ours_alone {
					return;
				}

				// The tool may still write its work into the document, such as typed text, which then keeps it open
				if self.active_document_id == Some(document_id) && !tool_finished {
					responses.add(EventMessage::ToolAbort);
					responses.add(PortfolioMessage::CloseSavedDocument { document_id, tool_finished: true });
					return;
				}

				responses.add(PortfolioMessage::CloseDocument { document_id });
			}
			PortfolioMessage::CloseDocumentWithConfirmation { document_id } => {
				if self.active_document_id == Some(document_id) && typing_text {
					return finish_typing_before(PortfolioMessage::CloseDocumentWithConfirmation { document_id }, responses);
				}

				// The details also cover a document that's still loading, so its unsaved changes are asked about too
				let Some(details) = self.document_details(document_id) else { return };

				if details.is_saved {
					responses.add(EventMessage::ToolAbort);
					responses.add(PortfolioMessage::CloseDocument { document_id });
				} else {
					let dialog = simple_dialogs::CloseDocumentDialog {
						document_name: details.name,
						document_id,
						can_save: self.documents.contains_key(&document_id),
					};
					dialog.send_dialog_to_frontend(responses);
				}
			}
			PortfolioMessage::CloseOtherDocuments { document_id } => {
				if !self.document_ids.contains(&document_id) {
					return;
				}

				// Showing the one kept first leaves it showing as the others close around it
				responses.add(PortfolioMessage::SelectDocument { document_id });
				for &other in self.document_ids.iter().filter(|&&id| id != document_id) {
					responses.add(PortfolioMessage::CloseDocument { document_id: other });
				}
			}
			PortfolioMessage::CloseOtherDocumentsWithConfirmation { document_id } => {
				if typing_text {
					return finish_typing_before(PortfolioMessage::CloseOtherDocumentsWithConfirmation { document_id }, responses);
				}

				if self.unsaved_document_names(Some(document_id)).is_empty() {
					responses.add(PortfolioMessage::CloseOtherDocuments { document_id });
				} else {
					responses.add(DialogMessage::CloseOtherDocumentsWithConfirmation { document_id });
				}
			}
			PortfolioMessage::DeleteDocument { document_id } => {
				responses.add(DocumentExportMessage::DocumentClosed { document_id });

				// A context menu still open may act on the document being removed
				responses.add(ContextMenuMessage::Close);

				let Some(document_index) = self.document_ids.iter().position(|&id| id == document_id) else {
					return;
				};
				if let Some(mut document) = self.documents.remove(&document_id) {
					document.node_graph_handler.cancel_placing_node(responses);
				}
				self.loading_documents.remove(&document_id);
				self.crashed_documents.remove(&document_id);
				if self.opening_document == Some(document_id) {
					self.opening_document = None;
				}
				self.renamed_while_loading.remove(&document_id);
				self.document_ids.remove(document_index);
				self.resource_collection_due = true;
				if self.restore_select == Some(document_id) {
					self.restore_select = None;
				}

				if self.document_ids.is_empty() {
					self.active_document_id = None;
					responses.add(MenuBarMessage::SendLayout);
					responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
				} else if self.active_document_id.is_none() {
					self.select_after_load(responses);
				} else if self.active_document_id == Some(document_id) {
					// Move to the next tab, or the previous one if there is none
					let next = self.document_ids.range(document_index..);
					let previous = self.document_ids.range(..document_index).rev();
					match next.chain(previous).copied().find(|id| !self.crashed_documents.contains(id)) {
						Some(document_id) => responses.add(PortfolioMessage::SelectDocument { document_id }),
						None => {
							self.active_document_id = None;
							responses.add(MenuBarMessage::SendLayout);
							responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
						}
					}
				}
			}
			PortfolioMessage::DestroyAllDocuments => {
				if let Some(document) = self.active_document_mut() {
					document.node_graph_handler.cancel_placing_node(responses);
				}

				for document_id in self.document_ids() {
					responses.add(DocumentExportMessage::DocumentClosed { document_id });
				}

				// Empty the list of internal document data
				self.documents.clear();
				self.loading_documents.clear();
				self.renamed_while_loading.clear();
				self.written_elsewhere.clear();
				self.document_ids.clear();
				self.resource_collection_due = true;
				self.active_document_id = None;
				self.restore_select = None;
				self.opening_document = None;
				self.queued_decodes.clear();
				responses.add(MenuBarMessage::SendLayout);
				responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
				responses.add(PersistentStateMessage::WriteState);
			}
			PortfolioMessage::KeepUnusedResources => self.keeps_unused_resources = true,
			PortfolioMessage::GarbageCollectResources => {
				if !self.can_collect_resources() {
					return;
				}

				// Resources are shared across tabs and across documents this tab has not opened, so GC needs this to be the only tab and every stored document to be open in it
				let store = self.document_store.clone();
				let open = self.document_ids.iter().copied().collect::<HashSet<_>>();
				responses.add(async move {
					let all_open = store.list().await.is_ok_and(|keys| keys.into_iter().all(|key| open.contains(&DocumentId(key.0))));
					if all_open && !store.locks().other_tabs_open().await {
						PortfolioMessage::CollectResources.into()
					} else {
						Message::NoOp
					}
				});
			}
			PortfolioMessage::CollectResources => {
				if !self.can_collect_resources() {
					return;
				}
				self.resource_collection_due = false;

				let mut used_resources = HashSet::new();
				for document in self.documents.values_mut() {
					document.garbage_collect_resources();
					used_resources.extend(document.resources.registry.resolved().filter_map(|info| info.hash.cloned()));
					used_resources.extend(document.resource_gc_roots());
				}
				used_resources.extend(self.fonts.used_resources());
				responses.add(ResourceStorageMessage::GarbageCollect {
					used: Vec::from_iter(used_resources).into_boxed_slice(),
				});
			}
			PortfolioMessage::ResolveResources => {
				for document_id in self.document_ids.iter().copied().collect::<Vec<_>>() {
					responses.add(PortfolioMessage::ResolveDocumentResources { document_id });
				}
			}
			PortfolioMessage::ResolveDocumentResources { document_id } => {
				responses.add(PortfolioMessage::DocumentPassMessage {
					document_id,
					message: DocumentMessage::Resource(ResourceMessage::ResolveAll),
				});
			}
			PortfolioMessage::LoadPersistedState { state } => {
				if let Some(layout) = state.workspace_layout {
					self.workspace.panel_layout = layout;
					responses.add(WorkspaceMessage::UpdatePanelsLayout);

					// Refill panels whose content was lost when the layout load remounted their frontend components
					for group_id in self.workspace.panel_layout.root.all_group_ids() {
						if let Some(panel_type) = self.workspace.panel_layout.panel_group(group_id).and_then(|g| g.active_panel_type()) {
							WorkspaceMessageHandler::refresh_panel_content(panel_type, self.active_document_id.is_some(), self.document_ids.is_empty(), responses);
						}
					}
				}

				let PersistedState {
					documents,
					current_document,
					workspace_layout: _,
					opening_document,
					crashed_documents,
					crash_log,
				} = state;

				self.crashed_documents = crashed_documents.into_iter().chain(opening_document).collect();
				self.crash_log = crash_log;
				self.restoring_documents = Some(documents);
				self.crashed_last_session = opening_document;
				self.restore_select = current_document.filter(|id| !self.crashed_documents.contains(id));

				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				responses.add(list_stored_documents(self.document_store.clone()));
			}
			PortfolioMessage::StoredDocumentsListed { document_ids, held } => {
				// Without a listing this tab can't know its documents, so it keeps the session from being written
				let Some(stored) = document_ids else {
					self.store_unavailable = true;
					let unopened = match self.restoring_documents.as_deref() {
						Some([_, ..]) => "The documents left open last time couldn't be opened, though they may still be stored.\n\n",
						_ => "",
					};
					let (title, reason, closing) = if environment.is_web() {
						(
							"Documents won't be kept in this browser",
							"This browser isn't letting Graphite store files (as happens in a private window)",
							"the page is closed or reloaded",
						)
					} else {
						(
							"Documents won't be kept between sessions",
							"Graphite can't read the folder where it keeps open documents",
							"Graphite is closed",
						)
					};
					responses.add(DialogMessage::DisplayDialogError {
						title: title.to_string(),
						description: format!("{unopened}{reason}, so documents and their images and fonts won't be there after {closing}.\n\nSave your work as a file to keep it."),
					});
					return;
				};
				let restoring = self.restoring_documents.take().unwrap_or_default();
				let stored: HashSet<_> = stored.into_iter().filter(|id| !self.opening_files.contains(id)).collect();

				for info in restoring {
					if !self.document_ids.contains(&info.id) {
						self.document_ids.push_back(info.id);
						self.loading_documents.insert(info.id, info);
					}
				}

				// Session entries without stored content are dropped, and stored documents the session does not know are appended in ID order
				let listed: HashSet<_> = stored.iter().chain(&held).copied().collect();
				self.document_ids.retain(|id| listed.contains(id) || self.documents.contains_key(id));
				self.loading_documents.retain(|id, _| listed.contains(id));
				let mut unknown = listed.into_iter().filter(|id| !self.document_ids.contains(id)).collect::<Vec<_>>();
				unknown.sort();
				for document_id in unknown {
					self.document_ids.push_back(document_id);
					self.loading_documents.insert(
						document_id,
						DocumentInfo {
							id: document_id,
							name: String::new(),
							path: None,
							is_saved: false,
							session: None,
							session_token: None,
						},
					);
				}

				for &document_id in &held {
					self.written_elsewhere.insert(document_id);
					responses.add(wait_for_held_document(self.document_store.clone(), document_id));
				}

				// Only the selected and the shared documents are decoded now, the others once they are selected
				let is_shared = |id: &DocumentId| self.loading_documents.get(id).is_some_and(|info| info.session_token.is_some());
				let crashed = |id: &DocumentId| self.crashed_documents.contains(id);
				self.queued_decodes = self.document_ids.iter().copied().filter(|id| stored.contains(id) && is_shared(id) && !crashed(id)).collect();
				for &document_id in stored.iter().filter(|id| !self.queued_decodes.contains(id)) {
					self.document_store.locks().release(document_id);
				}

				if self.active_document().is_none() {
					self.select_after_load(responses);
				}
				self.decode_next(resource_storage.resources_mut(), responses);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);

				if let Some(document_id) = self.crashed_last_session.take().filter(|id| self.document_ids.contains(id)) {
					responses.add(PortfolioMessage::ShowCrashedDocumentDialog { document_id });
				}

				if self.tabs.is_none() {
					let tabs = TabRoom::new(self.document_store.rooms().join_tabs());
					responses.add(tabs.arrival());
					self.tabs = Some(tabs);
				}
			}
			PortfolioMessage::StoredDocumentLoaded {
				document_id,
				document,
				gsd,
				declarations,
				saved_state,
			} => {
				self.pending_opens = self.pending_opens.saturating_sub(1);
				self.resource_collection_due = true;
				if self.decoding == Some(document_id) {
					self.decoding = None;
				}
				// Only the document about to be shown can still crash as it renders
				if self.opening_document == Some(document_id) && (document.is_none() || self.restore_select != Some(document_id)) {
					self.opening_document = None;
				}
				let Some(info) = self.loading_documents.remove(&document_id) else {
					responses.add(close_stored_document(self.document_store.clone(), document_id, None));
					self.decode_next(resource_storage.resources_mut(), responses);
					return;
				};

				match document.map(|boxed| *boxed) {
					Some(mut document) => {
						if let Some(token) = info.session_token.clone()
							&& !self.written_elsewhere.contains(&document_id)
						{
							responses.add(SyncMessage::ResumeJoin { document_id, token });
						}

						// The legacy file carries no name, so a document the session does not know gets a fresh one.
						document.name = if info.name.trim().is_empty() {
							self.generate_new_document_name(Some(document_id))
						} else {
							info.name
						};
						document.path = current_document_path(document_id, info.path, responses);
						document.set_save_state(info.is_saved && saved_state.is_some_and(|saved_state| saved_state == document.saved_state_hash()));
						self.load_document(document, document_id, resource_storage.resources_mut(), responses);
						self.attach_storage(document_id, gsd, declarations, resource_storage, preferences, responses);

						if self.renamed_while_loading.remove(&document_id)
							&& let Some(document) = self.documents.get_mut(&document_id)
						{
							document.stage_name_attribute();
						}
					}
					None => {
						self.document_ids.retain(|id| *id != document_id);
						self.failed_documents.record_failure(document_id, info);
						if self.active_document_id == Some(document_id) {
							self.active_document_id = None;
						}
					}
				}

				// A document selected while it was loading waits in `restore_select` to be activated
				if self.restore_select.is_some() || self.active_document().is_none() {
					self.select_after_load(responses);
				}
				self.decode_next(resource_storage.resources_mut(), responses);
				if self.pending_opens == 0 {
					responses.add(FailedDocumentsMessage::ShowFailedToLoadDocumentsDialog);
				}
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::NewDocumentWithName { name } => {
				responses.add_front(PortfolioMessage::NewDocumentWithId {
					name,
					document_id: DocumentId(generate_uuid()),
				});
			}
			PortfolioMessage::NewDocumentWithId { name, document_id } => {
				let mut new_document = DocumentMessageHandler::default();
				new_document.name = self.resolve_document_name(name, None);

				responses.add(DocumentMessage::PTZUpdate);

				if self.active_document().is_some() {
					responses.add(DocumentMessage::EndWidgetTransaction);
					responses.add(EventMessage::ToolAbort);
					responses.add(NavigationMessage::CanvasPan { delta: (0., 0.).into() });
				}

				self.load_document(new_document, document_id, resource_storage.resources_mut(), responses);
				responses.add(PortfolioMessage::SelectDocument { document_id });
			}
			PortfolioMessage::OpenLegacyDocumentFile {
				document_name,
				document_path,
				document_serialized_content,
			} => {
				if let Some(path) = &document_path
					&& let Some(&document_id) = self.document_ids.iter().find(|&&id| self.document_details(id).is_some_and(|info| info.path.as_ref() == Some(path)))
				{
					responses.add(PortfolioMessage::SelectDocument { document_id });
					responses.add(AppWindowMessage::Focus);
					return;
				}

				let mut document = match load_legacy_document(document_serialized_content, &resource_storage.resources_mut()) {
					Ok(document) => document,
					Err(error) => {
						log::error!("{error}");
						let document_name = opened_document_name(document_name, document_path.as_deref());
						simple_dialogs::FailedToOpenDocumentDialog { document_name }.send_dialog_to_frontend(responses);
						return;
					}
				};
				let document_id = DocumentId(generate_uuid());
				document.set_save_state(true);
				document.name = self.resolve_document_name(opened_document_name(document_name, document_path.as_deref()), None);
				document.path = current_document_path(document_id, document_path, responses);

				self.load_document(document, document_id, resource_storage.resources_mut(), responses);
				responses.add(PortfolioMessage::SelectDocument { document_id });
				responses.add(AppWindowMessage::Focus);
			}
			PortfolioMessage::OpenDocumentFile {
				document_name,
				document_path,
				content,
				fresh_identity,
			} => {
				if let Some(path) = &document_path
					&& let Some(&document_id) = self.document_ids.iter().find(|&&id| self.document_details(id).is_some_and(|info| info.path.as_ref() == Some(path)))
				{
					responses.add(PortfolioMessage::SelectDocument { document_id });
					responses.add(AppWindowMessage::Focus);
					return;
				}

				let document_id = DocumentId(generate_uuid());

				// Suppress resource GC until the open completes
				self.pending_opens += 1;
				self.opening_files.insert(document_id);

				responses.add(open_document_file(
					self.document_store.clone(),
					document_id,
					document_name,
					document_path,
					content,
					fresh_identity,
					resource_storage.resources_mut(),
				));
			}
			PortfolioMessage::HeldDocumentFreed { document_id, available } => {
				let closed_meanwhile = !self.written_elsewhere.remove(&document_id);
				if closed_meanwhile {
					self.document_store.locks().release(document_id);
					return;
				}
				if !available {
					self.document_store.locks().release(document_id);
					responses.add(PortfolioMessage::DeleteDocument { document_id });
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
					return;
				}
				let joined = self.documents.contains_key(&document_id);
				let unsynced = self.documents.get(&document_id).and_then(|document| document.storage()).is_some_and(|gsd| !gsd.is_synced());
				if unsynced && let Some(info) = self.document_details(document_id) {
					self.documents.remove(&document_id);
					self.loading_documents.insert(document_id, info);
					if self.active_document_id == Some(document_id) {
						self.restore_select = Some(document_id);
					}
				}
				if self.documents.contains_key(&document_id) {
					responses.add(SyncMessage::Poll);
					responses.add(open_takeover_container(self.document_store.clone(), document_id));
					return;
				}

				let shared = self.loading_documents.get(&document_id).is_some_and(|info| info.session_token.is_some());
				if !joined && !shared && self.restore_select != Some(document_id) {
					self.document_store.locks().release(document_id);
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
					return;
				}
				self.queued_decodes.push_back(document_id);
				self.decode_next(resource_storage.resources_mut(), responses);
			}
			PortfolioMessage::StoredDocumentHeld { document_id } => {
				self.pending_opens = self.pending_opens.saturating_sub(1);
				if self.decoding == Some(document_id) {
					self.decoding = None;
				}
				if self.opening_document == Some(document_id) {
					self.opening_document = None;
				}
				if self.loading_documents.contains_key(&document_id) && self.written_elsewhere.insert(document_id) {
					responses.add(wait_for_held_document(self.document_store.clone(), document_id));
					if self.active_document_id == Some(document_id) {
						responses.add(PortfolioMessage::SelectDocument { document_id });
					}
				}
				self.decode_next(resource_storage.resources_mut(), responses);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::GuestJoinFailed { document_id } => {
				if !self.written_elsewhere.contains(&document_id) {
					return;
				}
				let Some(info) = self.document_details(document_id) else { return };
				self.documents.remove(&document_id);
				self.loading_documents.insert(document_id, info);
				if self.active_document_id == Some(document_id) {
					self.restore_select = Some(document_id);
					responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
				}

				responses.add(DialogMessage::DisplayDialogError {
					title: "The document's other window does not answer".into(),
					description: "Another window is editing this document but did not respond. Select its tab again to retry, or keep editing it in that window.".into(),
				});
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::GuestStorageOpened { document_id, container, gsd } => {
				self.joining.remove(&document_id);
				if !self.written_elsewhere.contains(&document_id) || self.documents.contains_key(&document_id) {
					return;
				}
				let (Some(container), Some(gsd)) = (container, gsd) else {
					Self::storage_error("The document open in another window could not be joined. Select its tab again to retry.".to_string(), responses);
					return;
				};
				let Some(info) = self.loading_documents.get(&document_id).cloned() else { return };

				let mut document = DocumentMessageHandler::default();
				document.name = if info.name.trim().is_empty() {
					self.generate_new_document_name(Some(document_id))
				} else {
					info.name
				};
				document.set_save_state(info.is_saved);
				document.container = Some(container);
				self.load_document(document, document_id, resource_storage.resources_mut(), responses);
				self.attach_storage(document_id, Some(gsd), Default::default(), resource_storage, preferences, responses);

				if self.restore_select == Some(document_id) {
					self.select_after_load(responses);
				}
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::TakeoverContainerOpened { document_id, container, stale_files } => {
				let Some(document) = self.documents.get_mut(&document_id) else {
					self.document_store.locks().release(document_id);
					return;
				};
				// A window that can't store the document lets another one try
				let failed = |responses: &mut VecDeque<Message>| {
					self.document_store.locks().release(document_id);
					Self::storage_error(
						"Another window closed a document open here, but it could not be stored, so it will not be autosaved.".to_string(),
						responses,
					);
				};
				let Some(stored) = container else {
					failed(responses);
					return;
				};
				let Some(AnyContainer::Memory(guest_storage)) = document.container.clone() else { return };
				if let Err(error) = copy_guest_storage(&guest_storage, &stored, &stale_files) {
					log::error!("Storing {document_id:?} after taking it over failed: {error}");
					failed(responses);
					return;
				}
				if let Some(gsd) = document.storage_mut() {
					gsd.rebind_working(stored.clone());
				}
				document.container = Some(stored);
				responses.add(SyncMessage::TookOver { document_id });
			}
			PortfolioMessage::DocumentFileLoaded {
				document_id,
				document_name,
				document_path,
				is_stored,
				document,
				gsd,
				declarations,
			} => {
				self.pending_opens = self.pending_opens.saturating_sub(1);
				self.opening_files.remove(&document_id);
				self.resource_collection_due = true;

				let Some(mut document) = document.map(|boxed| *boxed) else {
					let document_name = opened_document_name(document_name, document_path.as_deref());
					simple_dialogs::FailedToOpenDocumentDialog { document_name }.send_dialog_to_frontend(responses);
					responses.add(remove_stored_document(self.document_store.clone(), document_id));
					return;
				};
				document.set_save_state(true);
				document.name = self.resolve_document_name(opened_document_name(document_name, document_path.as_deref()), None);
				document.path = current_document_path(document_id, document_path, responses);

				self.load_document(document, document_id, resource_storage.resources_mut(), responses);
				if !is_stored {
					self.keep_document_in_memory(document_id, responses);
				}
				self.attach_storage(document_id, gsd, declarations, resource_storage, preferences, responses);
				responses.add(PortfolioMessage::SelectDocument { document_id });
			}
			PortfolioMessage::StorageAttached {
				document_id,
				is_stored,
				container,
				gsd,
				declarations,
			} => {
				let Some(document) = self.documents.get_mut(&document_id) else {
					// Closed while its storage was opening.
					responses.add(remove_stored_document(self.document_store.clone(), document_id));
					return;
				};
				let Some(container) = container else { return };
				document.container = Some(container);
				if !is_stored {
					self.keep_document_in_memory(document_id, responses);
				}
				self.attach_storage(document_id, gsd, declarations, resource_storage, preferences, responses);
				self.save_if_needed(document_id, responses);

				if let Some(document) = self.documents.get_mut(&document_id) {
					document.start_waiting_save(document_id, responses);
				}
			}
			PortfolioMessage::NextDocument => {
				if let Some(active_document_id) = self.active_document_id {
					let current_index = self.document_index(active_document_id);
					let following = self.document_ids.range(current_index + 1..).chain(self.document_ids.range(..=current_index));

					if let Some(&document_id) = following.into_iter().find(|id| !self.crashed_documents.contains(id)) {
						responses.add(PortfolioMessage::SelectDocument { document_id });
					}
				}
			}
			PortfolioMessage::PrevDocument => {
				if let Some(active_document_id) = self.active_document_id {
					let current_index = self.document_index(active_document_id);
					let preceding = self.document_ids.range(..current_index).rev().chain(self.document_ids.range(current_index..).rev());

					if let Some(&document_id) = preceding.into_iter().find(|id| !self.crashed_documents.contains(id)) {
						responses.add(PortfolioMessage::SelectDocument { document_id });
					}
				}
			}
			PortfolioMessage::CenterLayers { layers } => {
				if let Some(document) = self.active_document_mut() {
					let viewport_bounds_quad_pixels = Quad::from_box([DVec2::ZERO, viewport.size().into_dvec2()]); // In viewport pixel coordinates
					let viewport_center_pixels = viewport_bounds_quad_pixels.center(); // In viewport pixel coordinates

					let doc_to_viewport_transform = document.metadata().document_to_viewport;
					let viewport_to_doc_transform = doc_to_viewport_transform.inverse();

					let viewport_quad_doc_space = viewport_to_doc_transform * viewport_bounds_quad_pixels;

					let mut top_level_items_to_center: Vec<LayerNodeIdentifier> = Vec::new();
					let mut artboards_in_selection: Vec<LayerNodeIdentifier> = Vec::new();

					for &layer_id in &layers {
						if document.network_interface.is_artboard(&layer_id.to_node(), &document.node_graph_handler.network) {
							artboards_in_selection.push(layer_id);
						}
					}

					for &layer_id in &layers {
						let is_child_of_selected_artboard = artboards_in_selection.iter().any(|&artboard_id| {
							if layer_id == artboard_id {
								return false;
							}
							layer_id.ancestors(document.metadata()).any(|ancestor| ancestor == artboard_id)
						});

						if !is_child_of_selected_artboard {
							top_level_items_to_center.push(layer_id);
						}
					}

					if top_level_items_to_center.is_empty() {
						return;
					}

					let mut combined_min_doc = DVec2::MAX;
					let mut combined_max_doc = DVec2::MIN;
					let mut has_any_bounds = false;

					for &item_id in &top_level_items_to_center {
						if let Some(bounds_doc) = document.metadata().bounding_box_document(item_id) {
							combined_min_doc = combined_min_doc.min(bounds_doc[0]);
							combined_max_doc = combined_max_doc.max(bounds_doc[1]);
							has_any_bounds = true;
						}
					}

					if !has_any_bounds {
						return;
					}

					let combined_bounds_doc_quad = Quad::from_box([combined_min_doc, combined_max_doc]);

					if combined_bounds_doc_quad.intersects(viewport_quad_doc_space) {
						return;
					}

					let combined_center_doc = combined_bounds_doc_quad.center();
					let combined_center_viewport_pixels = doc_to_viewport_transform.transform_point2(combined_center_doc);
					let translation_viewport_pixels_rounded = (viewport_center_pixels - combined_center_viewport_pixels).round();

					let final_translation_offset_doc = viewport_to_doc_transform.transform_vector2(translation_viewport_pixels_rounded);

					if final_translation_offset_doc.abs_diff_eq(glam::DVec2::ZERO, 1e-9) {
						return;
					}

					for &item_id in &top_level_items_to_center {
						if document.network_interface.is_artboard(&item_id.to_node(), &document.node_graph_handler.network) {
							if let Some(bounds_doc) = document.metadata().bounding_box_document(item_id) {
								let current_artboard_origin_doc = bounds_doc[0];
								let dimensions_doc = bounds_doc[1] - bounds_doc[0];
								let new_artboard_origin_doc = current_artboard_origin_doc + final_translation_offset_doc;

								responses.add(GraphOperationMessage::ResizeArtboard {
									layer: item_id,
									location: new_artboard_origin_doc.round(),
									dimensions: dimensions_doc.round(),
								});
							}
						} else {
							let current_abs_doc_transform = document.metadata().transform_to_document(item_id);

							let new_abs_doc_transform = DAffine2 {
								matrix2: current_abs_doc_transform.matrix2,
								translation: current_abs_doc_transform.translation + final_translation_offset_doc,
							};

							let transform = doc_to_viewport_transform * new_abs_doc_transform;

							responses.add(GraphOperationMessage::TransformSet {
								layer: item_id,
								transform,
								transform_in: TransformIn::Viewport,
								skip_rerender: false,
							});
						}
					}

					responses.add(NodeGraphMessage::RunDocumentGraph);
				}
			}
			PortfolioMessage::ReorderDocument { document_id, new_index } => {
				if self.move_document(document_id, new_index, responses) {
					self.broadcast_tabs(&TabPacket::Moved { document_id, index: new_index });
				}
			}
			PortfolioMessage::TabsArrived => {
				let Some(tabs) = &mut self.tabs else { return };
				let packets = tabs.poll();
				responses.add(tabs.arrival());

				for packet in packets {
					match packet {
						TabPacket::Opened(info) => self.add_tab_from_elsewhere(info, responses),
						TabPacket::Closed(document_id) => {
							if self.document_ids.contains(&document_id) {
								self.close_document(document_id, responses);
							}
						}
						TabPacket::Moved { document_id, index } => {
							self.move_document(document_id, index, responses);
						}
						TabPacket::Saved { document_id, is_saved } => {
							self.shared_saved_flags.insert(document_id, is_saved);
							if let Some(document) = self.documents.get_mut(&document_id) {
								document.set_save_state(is_saved);
							} else if let Some(info) = self.loading_documents.get_mut(&document_id) {
								info.is_saved = is_saved;
							}
						}
						TabPacket::Session { document_id, session_token } => {
							if let Some(info) = self.loading_documents.get_mut(&document_id) {
								self.shared_session_tokens.insert(document_id, session_token.clone());
								info.session_token = session_token;
							}
						}
						TabPacket::Renamed { document_id, name } => {
							if let Some(document) = self.documents.get_mut(&document_id) {
								document.name = name;
								document.path = None;
							} else if let Some(info) = self.loading_documents.get_mut(&document_id) {
								info.name = name;
								info.path = None;
							}
						}
					}
				}
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
			}
			PortfolioMessage::RequestWelcomeScreenButtonsLayout => {
				let donate = "https://graphite.art/donate/";

				let table = LayoutGroup::table(
					vec![
						vec![
							TextButton::new("New Document")
								.icon("File")
								.flush(true)
								.tooltip_description("Starts a blank document, either an infinite canvas or one with a fixed size.")
								.on_commit(|_| DialogMessage::RequestNewDocumentDialog.into())
								.widget_instance(),
							ShortcutLabel::new(action_shortcut!(DialogMessageDiscriminant::RequestNewDocumentDialog)).widget_instance(),
						],
						vec![
							TextButton::new("Open Document")
								.icon("Folder")
								.flush(true)
								.tooltip_description("Opens Graphite documents, or raster and SVG images as new documents.")
								.on_commit(|_| IngestMessage::Open.into())
								.widget_instance(),
							ShortcutLabel::new(action_shortcut!(IngestMessageDiscriminant::Open)).widget_instance(),
						],
						vec![
							TextButton::new("Open Demo Artwork")
								.icon("Image")
								.flush(true)
								.tooltip_description("Picks from example documents made in Graphite, to explore how they are built.")
								.on_commit(|_| DialogMessage::RequestDemoArtworkDialog.into())
								.widget_instance(),
						],
						vec![
							TextButton::new("Support the Development Fund")
								.icon("Heart")
								.flush(true)
								.tooltip_description("Graphite is free and open source, made possible by donations from its community.")
								.on_commit(move |_| FrontendMessage::TriggerVisitLink { url: donate.to_string() }.into())
								.widget_instance(),
						],
					],
					true,
				);

				responses.add(LayoutMessage::DestroyLayout {
					layout_target: LayoutTarget::WelcomeScreenButtons,
				});
				responses.add(LayoutMessage::SendLayout {
					layout: Layout(vec![table]),
					layout_target: LayoutTarget::WelcomeScreenButtons,
				});
			}
			PortfolioMessage::RequestStatusBarInfoLayout => {
				let active_document = self.active_document_id.and_then(|document_id| Some((document_id, self.documents.get(&document_id)?)));
				self.status_bar_info.update(active_document, &self.executor, self.document_export.progress(), ipp.time, responses);
			}
			PortfolioMessage::ShowCrashedDocumentDialog { document_id } => {
				let Some(details) = self.document_details(document_id) else { return };
				let dialog = simple_dialogs::CrashedDocumentDialog {
					document: details,
					crash_log: self.crash_log.clone(),
					host: environment.host,
				};
				dialog.send_dialog_to_frontend(responses);
			}
			PortfolioMessage::OpenCrashedDocument { document_id } => {
				self.crashed_documents.remove(&document_id);
				responses.add(PortfolioMessage::SelectDocument { document_id });
			}
			PortfolioMessage::SelectDocument { document_id } => {
				if self.crashed_documents.contains(&document_id) {
					// The frontend highlights a clicked tab right away, so it goes back to the one that stays active
					responses.add(FrontendMessage::UpdateActiveDocument {
						document_id: self.active_document_id.unwrap_or(document_id),
					});
					responses.add(PortfolioMessage::ShowCrashedDocumentDialog { document_id });
					return;
				}

				let mut reveal = None;

				// What's under way in the document we are leaving can only end there: a gesture is canceled, and an option still being changed is kept as it is
				if self.active_document_id != Some(document_id)
					&& let Some(document) = self.active_document()
					&& (document.network_interface.has_widget_step() || (document.network_interface.has_gesture_step() && !document.is_graph_overlay_open()))
				{
					if document.network_interface.has_gesture_step() {
						responses.add(EventMessage::ToolAbort);
					}
					responses.add(DocumentMessage::FinishOpenTransaction);
					responses.add(PortfolioMessage::SelectDocument { document_id });
					return;
				}

				// The document we are leaving won't get the pointer up that ends a wire drag in its graph, so abort the drag there before switching
				if self.active_document_id != Some(document_id)
					&& let Some(document) = self.active_document_mut()
				{
					// The text goes in the document it was typed in
					if typing_text {
						return finish_typing_before(PortfolioMessage::SelectDocument { document_id }, responses);
					}
					document.node_graph_handler.graph_ui.stop_animations(responses);
					document.node_graph_handler.cancel_placing_node(responses);
					let wire_ended = document.end_node_graph_wire_in_progress(responses);
					if wire_ended {
						responses.add(DocumentMessage::AbortTransaction);
					}
					let network_path = document.selection_network_path().to_vec();
					if wire_ended || document.node_graph_handler.abort_node_drag(&mut document.network_interface, &network_path, responses) {
						responses.add(PortfolioMessage::SelectDocument { document_id });
						return;
					}
					reveal = Some(document.node_graph_handler.graph_ui.take_reveal(responses));
				}

				// A context menu still open was built for the document being left
				if self.active_document_id != Some(document_id) {
					responses.add(ContextMenuMessage::Close);
				}

				// Auto-save the document we are leaving
				let mut node_graph_open = false;
				if let Some(document) = self.active_document() {
					if !document.is_auto_saved() {
						responses.add(PortfolioMessage::AutoSaveDocument {
							// Safe to unwrap since we know that there is an active document
							document_id: self.active_document_id.unwrap(),
						});
					}
					node_graph_open = document.is_graph_overlay_open();
				}

				if self.loading_documents.contains_key(&document_id) {
					if self.written_elsewhere.contains(&document_id) && self.joining.insert(document_id) {
						responses.add(open_guest_storage(document_id, resource_storage.resources_mut()));
					}
					self.active_document_id = Some(document_id);
					self.restore_select = Some(document_id);
					self.decode_next(resource_storage.resources_mut(), responses);
					responses.add(MenuBarMessage::SendLayout);
					responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
					responses.add(FrontendMessage::UpdateActiveDocument { document_id });
					return;
				}

				if !self.documents.contains_key(&document_id) {
					warn!("Tried to read non existent document");
					return;
				}

				// Set the new active document ID
				self.active_document_id = Some(document_id);
				self.restore_select = None;
				self.opening_document = self.documents.get(&document_id).filter(|document| !document.is_loaded).map(|_| document_id);

				self.end_history_preview_without_panel(responses);

				responses.add(MenuBarMessage::SendLayout);
				responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
				responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				responses.add(FrontendMessage::UpdateActiveDocument { document_id });
				responses.add(ToolMessage::InitTools);
				responses.add(SyncMessage::RefreshPanel);
				responses.add(NodeGraphMessage::Init);
				responses.add(OverlaysMessage::Draw);
				responses.add(EventMessage::ToolAbort);
				responses.add(EventMessage::SelectionChanged);
				responses.add(NavigationMessage::CanvasPan { delta: (0., 0.).into() });
				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(DocumentMessage::GraphViewOverlay { open: node_graph_open });
				if node_graph_open {
					responses.add(NodeGraphMessage::UpdateGraphBarRight);
				} else {
					responses.add(PortfolioMessage::UpdateDocumentWidgets);
				}

				let Some(document) = self.documents.get_mut(&document_id) else {
					warn!("Tried to read non existent document");
					return;
				};
				if let Some(reveal) = reveal {
					document.node_graph_handler.graph_ui.continue_reveal(reveal, ipp.time as f64, responses);
				}
				if !document.is_loaded {
					document.is_loaded = true;
					responses.add(PortfolioMessage::ResolveDocumentResources { document_id });
					responses.add(PortfolioMessage::UpdateDocumentWidgets);
					responses.add(InspectorMessage::Clear);
				}
			}
			PortfolioMessage::RenameDocument { document_id, new_name } => {
				let new_name = self.resolve_document_name(new_name, Some(document_id));
				if self.document_details(document_id).is_none_or(|details| details.name == new_name) {
					return;
				}
				self.broadcast_tabs(&TabPacket::Renamed { document_id, name: new_name.clone() });

				// A document that isn't decoded yet takes its name from its details once it is
				if let Some(info) = self.loading_documents.get_mut(&document_id) {
					if info.name != new_name {
						info.name = new_name;
						info.path = None;
						info.is_saved = false;
						self.renamed_while_loading.insert(document_id);
						responses.add(PortfolioMessage::UpdateOpenDocumentsList);
					}
					return;
				}

				responses.add(PortfolioMessage::DocumentPassMessage {
					document_id,
					message: DocumentMessage::RenameDocument { new_name },
				});
			}
			PortfolioMessage::RenderOverlays { context } => {
				self.executor.submit_overlays(context);

				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WakeNodeRuntime);
			}
			PortfolioMessage::UpdateGraphUi { part } => {
				let Some(document) = self.active_document_id.and_then(|id| self.documents.get_mut(&id)) else {
					return;
				};
				let edited = graph_ui::edited_name(document);
				document.node_graph_handler.graph_ui.update_name_field(edited, responses);
				let builder = graph_ui::GraphUiSceneBuilder::of(document);
				if self.executor.update_graph_ui(|scene| builder.update(part, scene)) {
					responses.add(PortfolioMessage::SubmitActiveGraphRender);
				}
			}
			PortfolioMessage::SubmitActiveGraphRender => {
				if let Some(document_id) = self.active_document_id {
					responses.add(PortfolioMessage::SubmitGraphRender { document_id, ignore_hash: false });
				}
			}
			PortfolioMessage::UseNewCompiler { enabled } => {
				if self.executor.use_new_compiler(enabled) {
					responses.add(PortfolioMessage::SubmitActiveGraphRender);
				}
			}
			PortfolioMessage::SubmitGraphRender { document_id, ignore_hash } => {
				let node_to_inspect = self.node_to_inspect();

				let Some(document) = self.documents.get_mut(&document_id) else {
					log::error!("Tried to render non-existent document {:?}", document_id);
					return;
				};

				let graph_ui_config = graph_ui::config(document, viewport);
				if graph_ui_config.is_none() && document.resources.awaiting_resources() {
					return;
				}

				let document_to_viewport = document
					.navigation_handler
					.calculate_offset_transform(viewport.center_in_viewport_space().into(), &document.document_ptz);
				let pointer_position = document_to_viewport.inverse().transform_point2(ipp.mouse.position);

				let scale = viewport.scale();
				// Use exact physical dimensions from browser (via ResizeObserver's devicePixelContentBoxSize)
				let physical_resolution = viewport.size().to_physical().into_dvec2().round().as_uvec2();

				// TODO: Eventually remove this document upgrade code
				// A freshly-opened document with legacy gradients (whether newly decomposed or persisted from a save made before every bake landed) runs a
				// one-time measurement pre-pass instead of rendering, until every gradient's transform is baked into absolute space
				if !document.pending_gradient_bbox_bake.is_empty() && self.executor.drive_gradient_migration(document, document_id, physical_resolution, scale, responses) {
					return;
				}

				// While it's edited, the text is drawn by the Text tool
				let edited_text_node = tools.tool_state.tool_data.active_tool().uncommitted_text().and_then(|(text_node, _)| text_node);
				self.executor.hide_text(edited_text_node.filter(|_| self.active_document_id == Some(document_id)));

				let result = self.executor.submit_node_graph_evaluation(
					document,
					document_id,
					physical_resolution,
					scale,
					animation.timing_information(Some(document_id)),
					node_to_inspect,
					ignore_hash,
					pointer_position,
					graph_ui_config,
				);

				match result {
					Err(description) => {
						responses.add(DialogMessage::DisplayDialogError {
							title: "Unable to update node graph".to_string(),
							description,
						});
					}
					Ok(message) => responses.add_front(message),
				}
			}
			PortfolioMessage::SampleArtwork { sample } => {
				self.executor.submit_artwork_sample(sample);

				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WakeNodeRuntime);
			}
			PortfolioMessage::PollNodeGraphEvaluation => {
				let Some(document_id) = self.active_document_id else { return };
				let Some(active_document) = self.documents.get_mut(&document_id) else { return };

				let dropped_thumbnails = self.executor.poll_node_graph_evaluation(active_document, document_id, responses);

				// The runtime keeps the thumbnails of only the active document, rendering them all anew when another becomes active
				if !dropped_thumbnails.is_empty() {
					for (_, document) in self.documents.iter_mut().filter(|(id, _)| **id != document_id) {
						document.layers_in_view.forget_thumbnails_in_background(&dropped_thumbnails);
					}
				}

				if self.opening_document == Some(document_id) && self.executor.last_rendered_document() == Some(document_id) {
					self.opening_document = None;
					responses.add(PersistentStateMessage::WriteState);
				}
			}
			PortfolioMessage::SubmitInspectContextOverrides { overrides } => {
				self.executor.submit_inspect_context_overrides(overrides);
			}
			PortfolioMessage::SubmitThumbnailsInView => {
				if let Some(document_id) = self.active_document_id
					&& let Some(document) = self.documents.get(&document_id)
				{
					self.executor.submit_thumbnails_in_view(document, document_id);
				}
			}
			PortfolioMessage::SubmitClipboardSvg { id } => {
				let Some(document) = self.active_document_id.and_then(|document_id| self.documents.get(&document_id)) else {
					responses.add(ClipboardMessage::Rendered { id, svg: None });
					return;
				};
				let selected = document.partition_selection().layers;
				let mut layers = document.metadata().all_layers().filter(|layer| selected.contains(layer)).collect::<Vec<_>>();
				layers.reverse();
				responses.add(self.executor.submit_clipboard_svg(document, id, &layers));
			}
			PortfolioMessage::ToggleRulers => {
				if let Some(document) = self.active_document_mut() {
					document.rulers_visible = !document.rulers_visible;

					responses.add(DocumentMessage::RenderRulers);
					responses.add(MenuBarMessage::SendLayout);
				}
			}
			PortfolioMessage::UpdateDocumentWidgets => {
				if let Some(document) = self.active_document() {
					document.update_document_widgets(responses, animation.is_playing(self.active_document_id), timing_information.animation_time);
				}
			}
			PortfolioMessage::UpdateOpenDocumentsList => {
				// Send the list of document tab names
				let open_documents = self.document_ids.iter().filter_map(|id| self.document_details(*id)).collect::<Vec<_>>();
				self.share_tab_changes(&open_documents);
				let waits_for_decode = |id: &DocumentId| self.decoding == Some(*id) || (self.restore_select == Some(*id) && self.needs_decode(*id));
				let loading = |id: &DocumentId| self.loading_documents.contains_key(id) && (waits_for_decode(id) || self.joining.contains(id));
				let loading_documents = self.document_ids.iter().copied().filter(loading).collect();

				let no_open_documents = open_documents.is_empty();

				responses.add(FrontendMessage::UpdateOpenDocumentsList { open_documents, loading_documents });
				responses.add(PersistentStateMessage::WriteState);

				if no_open_documents {
					responses.add(PortfolioMessage::RequestWelcomeScreenButtonsLayout);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		let mut common = self.workspace.actions();
		common.extend(actions!(IngestMessageDiscriminant; Open));

		// Extend with actions that require an active document
		if let Some(document) = self.active_document() {
			common.extend(document.actions());
			common.extend(actions!(PortfolioMessageDiscriminant;
				CloseActiveDocumentWithConfirmation,
				CloseAllDocuments,
				CloseAllDocumentsWithConfirmation,
				NextDocument,
				PrevDocument,
			));
			// The rulers measure the artwork, so the node graph has none
			if !document.graph_view_overlay_open {
				common.extend(actions!(PortfolioMessageDiscriminant; ToggleRulers));
			}
			common.extend(actions!(IngestMessageDiscriminant; Import));
		}

		common
	}
}

impl PortfolioMessageHandler {
	/// Ends the active document's preview while the History panel is hidden, since the next edit would continue from it.
	fn end_history_preview_without_panel(&self, responses: &mut VecDeque<Message>) {
		let history_panel_shown = self.workspace.panel_layout.is_panel_visible(PanelType::History) && !self.workspace.panel_layout.focus_document;
		if !history_panel_shown && self.active_document().is_some_and(|document| document.previewed_history_step().is_some()) {
			responses.add(DocumentMessage::PreviewHistoryStep { rev: None });
		}
	}

	pub fn new(executor: NodeGraphExecutor, document_store: DocumentStoreHandle) -> Self {
		Self {
			documents: Default::default(),
			loading_documents: Default::default(),
			document_ids: Default::default(),
			active_document_id: Default::default(),
			document_export: Default::default(),
			failed_documents: Default::default(),
			persistent_state: Default::default(),
			fonts: Default::default(),
			ingest: Default::default(),
			history: Default::default(),
			sync: Default::default(),
			executor,
			selection_mode: Default::default(),
			workspace: Default::default(),
			document_store,
			pending_opens: Default::default(),
			restore_select: Default::default(),
			decoding: Default::default(),
			opening_document: Default::default(),
			crashed_documents: Default::default(),
			crashed_last_session: Default::default(),
			crash_log: Default::default(),
			queued_decodes: Default::default(),
			store_unavailable: Default::default(),
			keeps_unused_resources: Default::default(),
			opening_files: Default::default(),
			written_elsewhere: Default::default(),
			joining: Default::default(),
			resource_collection_due: true,
			restoring_documents: Default::default(),
			tabs: None,
			unannounced: Default::default(),
			kept_in_memory: Default::default(),
			closed: Default::default(),
			shared_saved_flags: Default::default(),
			shared_session_tokens: Default::default(),
			status_bar_info: Default::default(),
			renamed_while_loading: Default::default(),
		}
	}

	#[cfg(test)]
	pub(crate) fn document_store(&self) -> DocumentStoreHandle {
		self.document_store.clone()
	}

	#[cfg(test)]
	pub(crate) fn writes(&self, document_id: DocumentId) -> bool {
		self.documents.contains_key(&document_id) && !self.written_elsewhere.contains(&document_id)
	}

	#[cfg(test)]
	pub(crate) fn opening_files(&self) -> impl Iterator<Item = DocumentId> + '_ {
		self.opening_files.iter().copied()
	}

	pub fn document(&self, document_id: DocumentId) -> Option<&DocumentMessageHandler> {
		self.documents.get(&document_id)
	}

	pub fn document_mut(&mut self, document_id: DocumentId) -> Option<&mut DocumentMessageHandler> {
		self.documents.get_mut(&document_id)
	}

	pub fn active_document(&self) -> Option<&DocumentMessageHandler> {
		self.active_document_id.and_then(|id| self.document(id))
	}

	/// The open documents, in the order of their tabs.
	pub fn document_ids(&self) -> impl Iterator<Item = DocumentId> + '_ {
		self.document_ids.iter().copied()
	}

	pub fn active_document_mut(&mut self) -> Option<&mut DocumentMessageHandler> {
		self.active_document_id.and_then(|id| self.document_mut(id))
	}

	pub fn active_document_id(&self) -> Option<DocumentId> {
		self.active_document_id
	}

	/// The names of the open documents with unsaved changes, leaving out the one given.
	pub fn unsaved_document_names(&self, except: Option<DocumentId>) -> Vec<String> {
		self.document_ids
			.iter()
			.filter(|&&id| Some(id) != except)
			.filter_map(|id| self.document_details(*id))
			.filter(|details| !details.is_saved)
			.map(|details| details.name)
			.collect()
	}

	pub fn persisted_state_snapshot(&self) -> PersistedState {
		PersistedState {
			documents: self.document_ids.iter().filter_map(|id| self.document_details(*id)).collect(),
			current_document: self.active_document_id.or(self.restore_select),
			workspace_layout: Some(self.workspace.panel_layout.clone()),
			opening_document: self.opening_document,
			crashed_documents: self.document_ids.iter().copied().filter(|id| self.crashed_documents.contains(id)).collect(),
			crash_log: None,
		}
	}

	/// Resolves a proposed document name: if it's empty or only whitespace, falls back to the next
	/// available "Untitled Document {N}" via [`Self::generate_new_document_name`]. Otherwise trims surrounding
	/// whitespace and returns it. `exclude` is forwarded so a renaming document can skip its own current
	/// name when computing the fallback (preventing self-collision).
	pub fn resolve_document_name(&self, name: String, exclude: Option<DocumentId>) -> String {
		let trimmed = name.trim();
		if trimmed.is_empty() { self.generate_new_document_name(exclude) } else { trimmed.to_string() }
	}

	/// `exclude` lets a renaming caller skip its own current name so a document can rename back to
	/// its existing slot rather than colliding with itself and getting bumped to the next number.
	pub fn generate_new_document_name(&self, exclude: Option<DocumentId>) -> String {
		let untitled = DEFAULT_DOCUMENT_NAME;

		// Collect the numbers already used by existing default-named documents, skipping the excluded one
		let taken_numbers = self
			.document_ids
			.iter()
			.filter(|&&id| exclude != Some(id))
			.filter_map(|&id| self.document_details(id))
			.filter_map(|doc| {
				let rest = doc.name.strip_prefix(untitled)?.trim();
				if rest.is_empty() { Some(1) } else { rest.parse::<usize>().ok() }
			})
			.collect::<HashSet<usize>>();

		// Pick the lowest number not already in use (a match always exists since the range is unbounded)
		let new_number = (1..).find(|number| !taken_numbers.contains(number)).unwrap_or(1);

		// Return "Untitled Document" for the first, then "Untitled Document {N}" for subsequent ones
		if new_number == 1 { untitled.to_string() } else { format!("{untitled} {new_number}") }
	}

	fn load_document(&mut self, mut new_document: DocumentMessageHandler, document_id: DocumentId, resources: ResourcesHandle, responses: &mut VecDeque<Message>) {
		let is_new_document = !self.document_ids.contains(&document_id);
		if is_new_document {
			self.document_ids.push_back(document_id);
			self.unannounced.insert(document_id);
		}
		self.loading_documents.remove(&document_id);

		// A document restored in the background leaves the panels and tools of the one being edited alone
		let is_shown = is_new_document || self.active_document_id.is_none_or(|active| active == document_id);
		if is_shown {
			let layers_panel_open = self.workspace.panel_layout.is_panel_visible(PanelType::Layers) && !self.workspace.panel_layout.focus_document;
			new_document.update_layers_panel_control_bar_widgets(layers_panel_open, responses);
			new_document.update_layers_panel_bottom_bar_widgets(layers_panel_open, responses);
		}

		self.documents.insert(document_id, new_document);
		self.resource_collection_due = true;

		if is_shown {
			if self.active_document().is_some() {
				responses.add(EventMessage::ToolAbort);
				responses.add(ToolMessage::DeactivateTools);
			}

			// TODO: Remove this and find a way to fix the issue where creating a new document when the node graph is open causes the transform in the new document to be incorrect
			responses.add(DocumentMessage::GraphViewOverlay { open: false });
		}
		if is_new_document {
			responses.add(PortfolioMessage::UpdateOpenDocumentsList);
		}

		if self.documents[&document_id].container.is_none() {
			responses.add(attach_container(self.document_store.clone(), document_id, resources));
		} else {
			self.save_if_needed(document_id, responses);
		}
	}

	/// Installs the storage session and stages the current network so a session that fell behind the legacy
	/// document catches up. Identical content stages nothing.
	fn attach_storage(
		&mut self,
		document_id: DocumentId,
		gsd: Option<Box<GsdV1>>,
		declarations: Declarations,
		resource_storage: &ResourceStorageMessageHandler,
		preferences: &PreferencesMessageHandler,
		responses: &mut VecDeque<Message>,
	) {
		let local_guest = self.written_elsewhere.contains(&document_id);
		let Some(document) = self.documents.get_mut(&document_id) else { return };
		// The person at this device authors the working copy, whoever wrote it last
		let set_user = |gsd: &mut GsdV1| {
			let user = document_graph_storage::UserId(preferences.user_id);
			if gsd.session().user() != user
				&& let Err(error) = gsd.set_user(user, document_graph_storage::PeerId(generate_uuid()))
			{
				log::error!("Setting the user of {document_id:?} failed: {error}");
			}
		};
		match gsd {
			Some(mut gsd) => {
				set_user(&mut gsd);
				let resources = resource_storage.resources_mut();
				document.set_storage(*gsd, declarations, resources.storage());
				document.require_whole_document_stage();
				document.commit_storage_snapshot(&resources);
				document.retire_storage_interaction();
			}
			None => {
				let Some(storage) = document.storage_mut() else { return };
				set_user(storage);
			}
		}
		responses.add(SyncMessage::StorageMounted { document_id, local_guest });

		if self.unannounced.remove(&document_id)
			&& let Some(info) = self.document_details(document_id)
		{
			self.broadcast_tabs(&TabPacket::Opened(info));
		}
	}

	fn close_document(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if self.document_ids.len() == 1 && self.document_ids[0] == document_id {
			// Clear UI layouts that assume the existence of a document
			responses.add(InspectorMessage::Clear);
			responses.add(DocumentMessage::ClearLayersPanel);
			responses.add(DataPanelMessage::ClearLayout);
			HintData::clear_layout(responses);
		}

		// Deleting the document is delayed so the messages above are processed first
		responses.add(PortfolioMessage::DeleteDocument { document_id });
		self.unannounced.remove(&document_id);
		self.closed.insert(document_id);
		self.close_storage(document_id, responses);

		responses.add(PortfolioMessage::UpdateOpenDocumentsList);
	}

	/// Moves the tab of `document_id` to `new_index`, returning whether it moved.
	fn move_document(&mut self, document_id: DocumentId, new_index: usize, responses: &mut VecDeque<Message>) -> bool {
		let new_index = new_index.min(self.document_ids.len().saturating_sub(1));
		let Some(current_index) = self.document_ids.iter().position(|&id| id == document_id) else {
			return false;
		};
		if new_index == current_index {
			return false;
		}

		self.document_ids.remove(current_index);
		self.document_ids.insert(new_index, document_id);
		responses.add(PortfolioMessage::UpdateOpenDocumentsList);

		// Re-send the active document so the frontend recalculates the active tab index after reordering
		if let Some(active_document_id) = self.active_document_id {
			responses.add(FrontendMessage::UpdateActiveDocument { document_id: active_document_id });
		}
		true
	}

	/// Adds the tab of a document another window opened, which this window joins once it is selected.
	fn add_tab_from_elsewhere(&mut self, info: DocumentInfo, responses: &mut VecDeque<Message>) {
		let document_id = info.id;
		if self.document_ids.contains(&document_id) || self.closed.contains(&document_id) {
			return;
		}

		self.document_ids.push_back(document_id);
		self.loading_documents.insert(document_id, info);
		self.written_elsewhere.insert(document_id);
		responses.add(wait_for_held_document(self.document_store.clone(), document_id));
	}

	fn share_tab_changes(&mut self, open_documents: &[DocumentInfo]) {
		self.shared_saved_flags.retain(|id, _| self.document_ids.contains(id));
		self.shared_session_tokens.retain(|id, _| self.document_ids.contains(id));
		for info in open_documents {
			let previous = self.shared_saved_flags.insert(info.id, info.is_saved);
			if previous.is_some_and(|previous| previous != info.is_saved) {
				self.broadcast_tabs(&TabPacket::Saved {
					document_id: info.id,
					is_saved: info.is_saved,
				});
			}

			let previous = self.shared_session_tokens.insert(info.id, info.session_token.clone());
			if previous.is_some_and(|previous| previous != info.session_token) {
				self.broadcast_tabs(&TabPacket::Session {
					document_id: info.id,
					session_token: info.session_token.clone(),
				});
			}
		}
	}

	/// The tab of a document in the session of the link, in this window or another.
	fn document_in_session(&self, link: &str) -> Option<DocumentId> {
		let token = link.trim().parse::<SessionToken>().ok()?.to_string();
		self.document_ids
			.iter()
			.copied()
			.find(|&document_id| self.document_details(document_id).is_some_and(|info| info.session_token.as_deref() == Some(token.as_str())))
	}

	fn broadcast_tabs(&mut self, packet: &TabPacket) {
		if let Some(tabs) = &mut self.tabs {
			tabs.broadcast(packet);
		}
	}

	/// Removes the stored document, since closing it closes it in every window.
	fn close_storage(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if self.written_elsewhere.remove(&document_id) {
			self.document_store.locks().abandon_claim(document_id);
			return;
		}
		if self.loading_documents.contains_key(&document_id) && !self.documents.contains_key(&document_id) {
			// A running decode keeps the claim until it ends, then removes the document
			if self.decoding == Some(document_id) {
				responses.add(mark_stored_document_removed(self.document_store.clone(), document_id));
			} else {
				self.queued_decodes.retain(|&queued| queued != document_id);
				responses.add(remove_undecoded_document(self.document_store.clone(), document_id));
			}
			return;
		}
		let container = self.documents.get(&document_id).and_then(|document| document.container.clone());
		responses.add(close_stored_document(self.document_store.clone(), document_id, container));
	}

	/// The resources of documents that are not loaded yet are unknown, so GC waits for every load and for a successful store listing.
	/// Those of documents that failed to load stay unknown until they are discarded.
	fn can_collect_resources(&self) -> bool {
		self.persistent_state.loaded()
			&& self.pending_opens == 0
			&& self.loading_documents.is_empty()
			&& !self.failed_documents.has_failures()
			&& !self.store_unavailable
			&& !self.keeps_unused_resources
	}

	fn save_if_needed(&self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		if let Some(document) = self.documents.get(&document_id)
			&& document.container.is_some()
			&& !document.is_auto_saved()
		{
			responses.add(PortfolioMessage::AutoSaveDocument { document_id });
		}
	}

	/// Selects the restored document once it is loaded, or the first document when it failed or the session named none.
	fn select_after_load(&mut self, responses: &mut VecDeque<Message>) {
		let listed = |id: &DocumentId| self.document_ids.contains(id) && !self.crashed_documents.contains(id);
		let openable = |id: &DocumentId| listed(id) && (self.documents.contains_key(id) || self.joining.contains(id) || !self.written_elsewhere.contains(id));
		let target = self
			.restore_select
			.filter(openable)
			.or_else(|| self.document_ids.iter().copied().find(openable))
			.or_else(|| self.restore_select.filter(listed))
			.or_else(|| self.document_ids.iter().copied().find(listed));
		let Some(target) = target else {
			self.restore_select = None;
			return;
		};
		// Stays the session's selection until selecting the document clears it
		self.restore_select = Some(target);
		responses.add(PortfolioMessage::SelectDocument { document_id: target });
	}

	fn needs_decode(&self, document_id: DocumentId) -> bool {
		self.loading_documents.contains_key(&document_id) && !self.written_elsewhere.contains(&document_id) && !self.documents.contains_key(&document_id)
	}

	/// Decodes the selected document if it waits for that, otherwise the next queued one, unless a decode is running.
	fn decode_next(&mut self, resources: ResourcesHandle, responses: &mut VecDeque<Message>) {
		if self.decoding.is_some() {
			return;
		}
		let mut next = self.restore_select.filter(|&id| self.needs_decode(id));
		while next.is_none()
			&& let Some(document_id) = self.queued_decodes.pop_front()
		{
			next = Some(document_id).filter(|&id| self.needs_decode(id));
		}
		let Some(document_id) = next else { return };

		self.queued_decodes.retain(|&id| id != document_id);
		self.opening_document = Some(document_id);
		responses.add(PersistentStateMessage::WriteState);
		self.decoding = Some(document_id);
		self.pending_opens += 1;
		responses.add(load_stored_document(self.document_store.clone(), document_id, resources));
	}

	/// Leaves a document the store couldn't hold out of other windows, which can't take it over, and says it won't be kept.
	fn keep_document_in_memory(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		self.kept_in_memory.insert(document_id);
		self.unannounced.remove(&document_id);

		// When the stored documents couldn't be listed, the notice at startup already said documents won't be kept
		if !self.store_unavailable {
			Self::storage_error("The document's storage could not be opened, so it will not be autosaved.".to_string(), responses);
		}
	}

	fn storage_error(description: String, responses: &mut VecDeque<Message>) {
		responses.add(DialogMessage::DisplayDialogError {
			title: "Document storage failed".to_string(),
			description,
		});
	}
	/// Returns an iterator over the open documents in order.
	pub fn ordered_document_iterator(&self) -> impl Iterator<Item = &DocumentMessageHandler> {
		self.document_ids.iter().filter_map(|id| self.document(*id))
	}

	fn document_index(&self, document_id: DocumentId) -> usize {
		self.document_ids.iter().position(|id| id == &document_id).expect("Active document is missing from document ids")
	}

	fn document_details(&self, document_id: DocumentId) -> Option<DocumentInfo> {
		if let Some(document) = self.documents.get(&document_id) {
			Some(DocumentInfo {
				id: document_id,
				name: document.name.clone(),
				path: document.path.clone(),
				is_saved: document.is_saved(),
				session: document.storage().filter(|gsd| gsd.is_shared()).map(|gsd| match gsd.role() {
					Some(_) => SessionStatus::Connected,
					None => SessionStatus::Disconnected,
				}),
				session_token: self.sync.session_of(document_id, document.storage()).map(|token| token.to_string()),
			})
		} else {
			self.loading_documents.get(&document_id).cloned()
		}
	}

	/// Returns the full path from the root network to the selected node that should drive the Data panel.
	/// The last element is the node itself; preceding elements identify the nested subnetwork it lives in
	/// so the Data panel can introspect nodes inside subgraphs. An empty `Vec` signals "nothing to inspect".
	pub fn node_to_inspect(&self) -> Vec<NodeId> {
		// Skip if the Data panel is not open
		if !self.workspace.panel_layout.is_panel_visible(PanelType::Data) || self.workspace.panel_layout.focus_document {
			return Vec::new();
		}

		let Some(document) = self.active_document_id.and_then(|id| self.document(id)) else {
			return Vec::new();
		};
		let network_path = document.selection_network_path();
		let Some(selected_nodes) = document.network_interface.selected_nodes_in_nested_network(network_path) else {
			return Vec::new();
		};

		// Skip if there is not exactly one selected node
		let [node_id] = selected_nodes.0.as_slice() else {
			return Vec::new();
		};

		let mut path = network_path.to_vec();
		path.push(*node_id);
		path
	}
}

/// Puts the text being typed on the canvas into the document and then sends the message again.
fn finish_typing_before(message: PortfolioMessage, responses: &mut VecDeque<Message>) {
	responses.add(TextToolMessage::FinishEditing);
	responses.add(message);
}

/// Lets the Layers panel brighten the nodes an edit in progress, like a drag, has written to so far.
fn refresh_transaction_edited_nodes(document: &mut DocumentMessageHandler, is_active: bool, responses: &mut VecDeque<Message>) {
	if document.network_interface.update_transaction_edited_nodes() && is_active {
		responses.add(NodeGraphMessage::UpdateLayerPanel);
	}
}

/// The name an opened file gets: the given name, else the file stem of its path, else empty so the portfolio generates one.
/// The file that an opened document saves to. A legacy file is renamed first. Until then, or if it can't be, the document has no file and so asks where to save, as it does for a backup or an exported archive.
fn current_document_path(document_id: DocumentId, path: Option<PathBuf>, responses: &mut VecDeque<Message>) -> Option<PathBuf> {
	let path = path?;
	let has_extension = |expected| path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case(expected));

	if has_extension(LEGACY_FILE_EXTENSION) {
		let new_path = path.with_extension(FILE_EXTENSION);
		responses.add(FrontendMessage::TriggerRenameDocumentFile { document_id, path, new_path });
		return None;
	}
	has_extension(FILE_EXTENSION).then_some(path)
}

fn opened_document_name(name: Option<String>, path: Option<&Path>) -> String {
	name.filter(|name| !name.trim().is_empty())
		.or_else(|| path.and_then(Path::file_stem).map(|stem| stem.to_string_lossy().into_owned()))
		.unwrap_or_default()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::messages::portfolio::document_storage_io::document_key;
	use crate::test_utils::EditorTestUtils;

	#[tokio::test]
	async fn renaming_a_document_keeps_the_active_document_and_its_selection() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let background = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		let active = editor.portfolio_message_handler().active_document_id().unwrap();
		let selected = |editor: &EditorTestUtils| editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect::<Vec<_>>();
		let selected_before = selected(&editor);
		assert!(!selected_before.is_empty());

		for (document_id, new_name) in [(background, "Background"), (active, "Active")] {
			editor
				.handle_message(PortfolioMessage::RenameDocument {
					document_id,
					new_name: new_name.into(),
				})
				.await;
			assert_eq!(editor.portfolio_message_handler().document(document_id).unwrap().name, new_name);
			assert_eq!(editor.portfolio_message_handler().active_document_id(), Some(active));
			assert_eq!(selected(&editor), selected_before);
		}
	}

	#[tokio::test]
	async fn resources_stay_uncollected_while_a_stored_document_is_not_open() {
		use graph_craft::application_io::resource::ResourceStorage;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.handle_message(PersistentStateMessage::LoadState { state: PersistedState::default() }).await;
		let resources = editor.editor.dispatcher.message_handlers.resource_storage_message_handler.resources_mut();
		let unused = resources.store(b"unused");
		let store = editor.portfolio_message_handler().document_store();

		store.open(document_key(DocumentId(7))).await.unwrap();
		editor.handle_message(PortfolioMessage::GarbageCollectResources).await;
		assert!(resources.contains(&unused), "a document another tab may hold could use it");

		store.remove(document_key(DocumentId(7))).await.unwrap();
		editor.handle_message(PortfolioMessage::GarbageCollectResources).await;
		assert!(!resources.contains(&unused));
	}

	#[tokio::test]
	async fn unused_resources_are_collected_only_after_a_document_changes_or_fails_to_open() {
		use graph_craft::application_io::resource::ResourceStorage;

		async fn auto_save(editor: &mut EditorTestUtils) {
			editor.handle_message(PortfolioMessage::AutoSaveAllDocuments).await;
		}

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.handle_message(PersistentStateMessage::LoadState { state: PersistedState::default() }).await;

		// Saving a document's changes makes a collection due at the next autosave
		auto_save(&mut editor).await;
		auto_save(&mut editor).await;

		let resources = editor.editor.dispatcher.message_handlers.resource_storage_message_handler.resources_mut();
		let unused = resources.store(b"unused");
		auto_save(&mut editor).await;
		assert!(resources.contains(&unused), "nothing changed since the last collection");

		editor.draw_rect(0., 0., 100., 100.).await;
		auto_save(&mut editor).await;
		auto_save(&mut editor).await;
		assert!(!resources.contains(&unused), "the open document changed");

		// Opening an archive stores its resources before the document inside turns out to be unreadable
		let unused = resources.store(b"unused");
		editor
			.handle_message(PortfolioMessage::OpenDocumentFile {
				document_name: None,
				document_path: None,
				content: b"not an archive".to_vec(),
				fresh_identity: false,
			})
			.await;
		auto_save(&mut editor).await;
		assert!(!resources.contains(&unused), "a document failed to open");
	}

	#[tokio::test]
	async fn resources_stay_uncollected_until_documents_that_failed_to_load_are_discarded() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.handle_message(PersistentStateMessage::LoadState { state: PersistedState::default() }).await;
		assert!(editor.portfolio_message_handler().can_collect_resources());

		let info = DocumentInfo {
			id: DocumentId(7),
			name: String::new(),
			path: None,
			is_saved: true,
			session: None,
			session_token: None,
		};
		editor.portfolio_message_handler_mut().failed_documents.record_failure(info.id, info);
		assert!(!editor.portfolio_message_handler().can_collect_resources());

		editor.handle_message(FailedDocumentsMessage::DiscardFailedToLoadDocuments).await;
		assert!(editor.portfolio_message_handler().can_collect_resources());
	}
}
